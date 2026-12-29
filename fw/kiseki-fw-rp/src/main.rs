// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki firmware for RP-series boards (RP2040): a main board (BTT SKR
//! Pico V1.0: motors, drivers, heaters, fans, thermistors, inputs, the
//! RGB LED chain) or a probe-only device (BTT Eddy USB: an LDC1612 on
//! I2C), whatever the board file has.
//!
//! Brings up the clocks (12 MHz crystal, 125 MHz system clock), the
//! device tick (the system timer, 1 MHz), fw-core's contexts (the motion
//! interrupt on core 1's SysTick runs the motors' burst output, the probe
//! trigger check and housekeeping, `motion.rs`, `core1.rs`; core 0 runs
//! everything else), the link (USB CDC-ACM with the Kiseki stream framing,
//! `usb_link.rs`, or CAN by PIO, `can_link.rs`), the driver bus task
//! (`drivers.rs`; on a UART, or by PIO on a driver's own line,
//! `pio_line.rs`), the eddy probe sampling task (`ldc1612.rs`), the
//! thermistor ADC task (`adc.rs`, shared source), the LED chain
//! (`neopixel.rs`) and the supervisor (`status.rs`: watchdog, LED, reboot
//! into the ROM's USB bootloader). defmt logs go over RTT through the
//! STM32 image's logger (`logger.rs`, shared source), from core 0 only.
//! `docs/rp2040.md` has the design.
#![no_std]
#![no_main]
// `deny`, not `forbid`: the exceptions, each allowed on its item and listed
// in docs/decisions.md, are the shared defmt logger's (logger.rs), the
// NVIC priority writes below, the atomic PIO `CTRL` stores (pio_ctrl.rs),
// the boot and fault assembly (ramimage.rs,
// panic.rs) and core 1's pinning and doorbell interrupt (core1.rs).
#![deny(unsafe_code)]

// Shared source with the STM32 image (`logger.rs`, `outbox.rs`,
// `adc.rs`); `dropped_total` (its statistics line) has no user here.
#[cfg(accelerometer)]
#[path = "../../kiseki-fw-stm32/src/accel.rs"]
mod accel;
#[cfg(adc)]
#[path = "../../kiseki-fw-stm32/src/adc.rs"]
mod adc;
#[cfg(link_can)]
mod can_link;
#[cfg(link_can)]
#[path = "../../kiseki-fw-stm32/src/can_link_common.rs"]
mod can_link_common;
mod core1;
#[cfg(any(driver_uart, driver_line))]
mod drivers;
mod hal;
#[cfg(inputs)]
mod inputs;
#[cfg(eddy_probe_bus)]
mod ldc1612;
// Only with logging on (`cfg(log)`, build.rs; on by default here, the
// board has more than 128 KiB flash).
#[cfg(log)]
#[allow(dead_code)]
#[path = "../../kiseki-fw-stm32/src/logger.rs"]
mod logger;
#[cfg(not(log))]
mod logger {
    /// Logging off: there is no logger to take, the message is dropped.
    pub fn enter_panic() -> bool {
        false
    }
}
mod motion;
#[cfg(neopixel)]
mod neopixel;
#[path = "../../kiseki-fw-stm32/src/outbox.rs"]
mod outbox;
mod panic;
#[cfg(any(driver_line, neopixel, step_precise_pio))]
mod pio_ctrl;
#[cfg(driver_line)]
mod pio_line;
#[cfg(step_precise_pio)]
mod pio_step;
#[cfg(power)]
mod power;
mod ramimage;
#[cfg(rtd)]
#[path = "../../kiseki-fw-stm32/src/rtd.rs"]
mod rtd;
mod safe;
// The accelerometer's bit-banged bus, when it has the wires alone.
#[cfg(accel_spi_gpio)]
#[path = "../../kiseki-fw-stm32/src/soft_spi_bus.rs"]
mod spi_bus;
mod status;
#[cfg(motors)]
mod stepper;
#[cfg(feature = "bench-stream")]
mod tick_stats;
// The other link's crate is no part of the image.
#[cfg(link_can)]
use embassy_usb as _;
#[cfg(link_usb)]
use rp_pio_can as _;
#[cfg(link_usb)]
mod usb_link;
#[cfg(link_usb)]
#[path = "../../kiseki-fw-stm32/src/usb_link_common.rs"]
mod usb_link_common;

#[cfg(link_can)]
use can_link as link;
use defmt::info;
use embassy_executor::Spawner;
use embassy_futures::join::join4;
use embassy_rp::gpio::{Level, Output};
use kiseki_fw_core::Config as CoreConfig;
#[cfg(link_usb)]
use usb_link as link;

mod board {
    include!(concat!(env!("OUT_DIR"), "/board.rs"));
}

/// What the shared logger and ADC task need from a chip module.
mod chip {
    /// Core clock (the logger's panic wait).
    #[cfg(any(log, rtd, accelerometer))]
    pub const SYSCLK_HZ: u32 = crate::board::SYSCLK_HZ;

    /// The thermistor inputs on the RP2040's ADC (12-bit, ADC_AVDD as the
    /// reference; datasheet 4.9). One-shot conversions (2 µs each at the
    /// 48 MHz ADC clock, 4.9.2.1), a short busy wait in the ADC task.
    #[cfg(adc)]
    pub struct Thermistors {
        pub adc: embassy_rp::adc::Adc<'static, embassy_rp::adc::Blocking>,
        pub ch: [embassy_rp::adc::Channel<'static>; crate::board::ADC_COUNT],
    }

    #[cfg(adc)]
    impl Thermistors {
        /// Convert channel `i` (12 bits), `None` on an ADC error.
        pub fn read(&mut self, i: usize) -> Option<u16> {
            let ch = self.ch.get_mut(i)?;
            self.adc.blocking_read(ch).ok()
        }
    }
}

/// The status LED (the board's first `led`).
pub struct Led {
    pin: Output<'static>,
    active_low: bool,
}

impl Led {
    /// Light it or not.
    pub fn set(&mut self, on: bool) {
        if on != self.active_low {
            self.pin.set_high();
        } else {
            self.pin.set_low();
        }
    }
}

/// The build hash as image metadata: a static the host's `ks-fw
/// flash --elf` finds by name in the ELF's symbol table and reads, so a
/// prebuilt image is checked against the config it is flashed for before any
/// board is touched (`docs/user/05-flashing.md`, "Flashing a prebuilt
/// image"). Read through `black_box` below so the static stays in the
/// image (it is in the SRAM copy; the host finds it by address), no `unsafe`.
static IMAGE_BUILD_HASH: u64 = board::BOARD_HASH;

// The identify reply's 64-byte bound (`kiseki_proto::identity::
// IDENTITY_REPLY_MAX`) counts the build hash as at most 9 varint bytes: its
// 6 reserved top bits are zero (K-475 review finding 6).
const _: () = assert!(board::BOARD_HASH >> 58 == 0);

/// The image id (`kiseki_proto::ImageId`, K-475): `ImageId::UNSTAMPED` as
/// linked; `ks-fw build` then writes the id of the image's loadable bytes
/// into its initial value, in the ELF (`kiseki_flash::image::stamp_image_id`),
/// and the device reports it in identify. Not a constant: a `static` of
/// constant bytes may share them with an equal constant (the stamp would
/// then change that one too) or be folded into its readers; an atomic
/// lives in `.data`, its own 4 bytes copied from flash at boot, and is read
/// through `black_box` (`DeviceIdentity::image_id` in `hal.rs`) so the load
/// stays. 4 bytes of RAM; no `unsafe`.
static IMAGE_ID: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(kiseki_proto::ImageId::UNSTAMPED.get());

/// NVIC priority bits on the Cortex-M0+ (RP2040 datasheet 2.3.2: the two
/// most significant bits of each 8-bit field, four levels).
const PRIO_BITS: u8 = 2;

/// Core 0's NVIC lines at the HAL level (`kiseki_fw_support::irq_prio`),
/// and the CAN controller's above them in an image with a CAN link.
/// The motion interrupt is core 1's SysTick at its reset priority 0, the
/// highest, alone on core 1 (`core1.rs`).
fn set_interrupt_priorities(cp: &mut cortex_m::Peripherals) {
    use kiseki_fw_support::irq_prio::{HAL, RP2040_CAN, encode};
    let can = embassy_rp::pac::Interrupt::PIO1_IRQ_1 as usize;
    for (i, ipr) in cp.NVIC.ipr.iter().enumerate() {
        // Four lines a word, the lowest in the lowest byte.
        let word = [0, 1, 2, 3].map(|b| {
            let above = cfg!(link_can) && 4 * i + b == can;
            encode(if above { RP2040_CAN } else { HAL }, PRIO_BITS)
        });
        let word = u32::from_le_bytes(word);
        // SAFETY: a plain store to an NVIC priority register (word access,
        // ARMv6-M); a priority change cannot break memory safety. Lines
        // embassy-rp's init already enabled (the time driver's TIMER_IRQ_0)
        // change priority while not active (main runs in thread mode).
        // Every lock in this firmware is a PRIMASK critical section (plus
        // a hardware spinlock), none relies on priorities.
        #[allow(unsafe_code)]
        unsafe {
            ipr.write(word)
        };
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let config =
        embassy_rp::config::Config::new(embassy_rp::clocks::ClockConfig::crystal(board::XOSC_HZ));
    let p = embassy_rp::init(config);
    // `init` reset IO_BANK0 and PADS_BANK0: the safe pins back to SIO at
    // their safe levels (ramimage.rs, safe.rs).
    safe::after_init();
    // The third timeout in a row without a host: to Katapult, from here.
    #[cfg(behind_katapult)]
    status::stop_crash_loop();
    // Behind Katapult the watchdog is armed here, so that a crash or hang
    // in what follows restarts the chip and counts.
    #[cfg(behind_katapult)]
    let (wd, reset_cause, wdsel_check) = {
        let mut wd = embassy_rp::watchdog::Watchdog::new(p.WATCHDOG);
        let reset_cause = status::reset_cause(&wd);
        let wdsel_check = if board::WATCHDOG {
            status::start_watchdog(&mut wd).map(Some)
        } else {
            Ok(None)
        };
        (wd, reset_cause, wdsel_check)
    };
    // The motor pins: taken from the peripherals for good (nothing else
    // can claim them), driven through SIO only; DIR and the mirror pins
    // become outputs here, before the motion interrupt starts.
    // precise-pio: its set-up's boot check (`pio_step::init`).
    #[cfg(step_precise_pio)]
    let pio_check;
    #[cfg(driver_line)]
    let driver_line;
    #[cfg(motors)]
    {
        board::motor_pins!(p);
        stepper::init();
        // The driver's own line, before the step output's set-up: they
        // can share a PIO block (`pio_line.rs`).
        #[cfg(driver_line)]
        {
            driver_line = pio_line::Regs::new(board::driver_line_pin!(p));
        }
        // precise-pio: STEP and DIR move to PIO0 at their
        // levels; the first motion tick starts the state machines.
        #[cfg(step_precise_pio)]
        {
            pio_check = pio_step::init(p.PIO0);
        }
        // Bench images: the exact halt's self-test on the part, before
        // core 1 starts (`pio_halt_test.rs`; read by `ks-device
        // halt-test`).
        // Not when the set-up's check failed: the machines then never run.
        #[cfg(all(step_precise_pio, feature = "bench-stream"))]
        if pio_check.is_ok() {
            pio_step::halt_test::run();
        }
    }
    #[cfg(behind_katapult)]
    status::feed_start_up();
    // The heater and fan gates and their PWM slices, and the input pins,
    // the same way: the fans' slices start at compare 0 before their pins
    // leave SIO; the inputs are released (no pull) until the host
    // configures them.
    #[cfg(power)]
    {
        board::power_pins!(p);
        power::init();
    }
    #[cfg(inputs)]
    {
        board::input_pins!(p);
        inputs::init();
    }
    let mut cp = cortex_m::Peripherals::take();
    if let Some(cp) = cp.as_mut() {
        set_interrupt_priorities(cp);
    }
    #[cfg(not(behind_katapult))]
    let mut wd = embassy_rp::watchdog::Watchdog::new(p.WATCHDOG);
    #[cfg(not(behind_katapult))]
    let reset_cause = status::reset_cause(&wd);
    // Boot checks: a failure locks the device out with its link up
    // (`kiseki_fw_support::boot_check`).
    // The SysTick reload (motion.rs) and the step pulse waits (cycle
    // counted) assume this system clock: a different one locks out.
    let sys = embassy_rp::clocks::clk_sys_freq();
    let clock_check = if sys == board::SYSCLK_HZ {
        Ok(())
    } else {
        Err(kiseki_fw_support::boot_check::Fail::new(
            kiseki_proto::boot_check::TICK_CLOCK,
            sys / 1000,
            "system clock differs from the build's: motion tick and step pulse timing wrong",
        ))
    };
    // The watchdog, armed before the motion interrupt; its reset must
    // reset the pads too (PSM WDSEL read back, status.rs).
    #[cfg(not(behind_katapult))]
    let wdsel_check = if board::WATCHDOG {
        status::start_watchdog(&mut wd).map(Some)
    } else {
        Ok(None)
    };
    if let Ok(Some(w)) = wdsel_check {
        info!("watchdog armed, PSM WDSEL {=u32:#07x}", w);
    }
    if let Err(w) = wdsel_check {
        defmt::error!(
            "PSM WDSEL {=u32:#07x} does not select RESETS: a watchdog reset would leave the pins driven; locked out",
            w
        );
    }

    // The flash chip's 64-bit unique id: the device id (USB serial number,
    // identify). Read once with nothing else running.
    let mut uid = [0u8; 8];
    {
        let mut flash = embassy_rp::flash::Flash::<
            _,
            embassy_rp::flash::Blocking,
            { board::FLASH_KIB as usize * 1024 },
        >::new_blocking(p.FLASH);
        if flash.blocking_unique_id(&mut uid).is_err() {
            // All zeros: a chip-suffixed id then ends in `-none`
            // (kiseki_proto::identity::uid_hash_is_informative).
            defmt::warn!("flash unique id not readable: device id from zeros");
        }
    }
    #[cfg_attr(not(step_precise_pio), allow(unused_mut))]
    let mut hal = hal::MotionHal::new(uid);
    // precise-pio: a failed set-up check keeps the output off for good
    // (the gate `Off` before core 1 starts: it never arms).
    #[cfg(step_precise_pio)]
    if pio_check.is_err() {
        hal.steps.refuse();
    }
    #[cfg_attr(not(neopixel), allow(unused_mut))]
    let mut link_hal = hal::LinkHal::new(uid);
    // The LED chain: PIO1 state machine 0 and DMA channel 0, the data pin
    // moved from SIO (low) to PIO1 (low) once the state machine runs.
    #[cfg(neopixel)]
    {
        let (pio, dma, pin) = board::neopixel_parts!(p);
        let chain = kiseki_fw_support::neopixel::Timing::for_pio(board::SYSCLK_HZ)
            .and_then(|t| {
                let c = neopixel::Chain::new(t, board::NEOPIXEL_PIN, pio, dma, pin);
                if c.is_some() {
                    info!(
                        "neopixel `{=str}` on GPIO{=u8}: PIO1 SM0, clock divider {=u32}, {=u16} cycles per bit (0: {=u8}, 1: {=u8} high), DMA channel 0, up to {=usize} bytes per frame",
                        board::NEOPIXEL_NAME,
                        board::NEOPIXEL_PIN,
                        t.pio_div(),
                        t.period,
                        t.t0h,
                        t.t1h,
                        kiseki_fw_core::MAX_LED_BYTES
                    );
                }
                c
            });
        if chain.is_none() {
            defmt::error!(
                "neopixel `{=str}`: no PIO program for a {=u32} Hz system clock: no chain",
                board::NEOPIXEL_NAME,
                board::SYSCLK_HZ
            );
        }
        link_hal.set_leds(neopixel::port(), chain);
    }
    #[cfg(accelerometer)]
    link_hal.set_accel();
    let device_id = kiseki_fw_core::DeviceIdentity::device_id(&link_hal);
    info!(
        "kiseki-fw-rp {} on {} ({}, opt-level {}), board hash {=u64:016x}, device id {} ({}){}",
        env!("CARGO_PKG_VERSION"),
        board::BOARD_ID,
        board::CHIP,
        board::OPT_LEVEL,
        board::BOARD_HASH,
        device_id.as_str(),
        if board::DEVICE_ID_CHIP_SUFFIX {
            "`device-id` + chip suffix"
        } else if board::DEVICE_ID_OVERRIDE.is_some() {
            "`device-id`"
        } else {
            "from the flash unique id"
        },
        if board::PLACEHOLDER {
            " (PLACEHOLDER BOARD FILE: test image)"
        } else {
            ""
        }
    );
    info!(
        "image in SRAM: {} bytes of code and read-only data; safe levels high {=u32:#010x} low {=u32:#010x}",
        ramimage::bytes(),
        board::SAFE_HIGH,
        board::SAFE_LOW
    );
    info!(
        "status LED {}, device tick {} Hz (system timer), motion tick {} Hz ({} device ticks), reset cause {}, watchdog {}",
        board::STATUS_LED_PIN,
        hal::TICK_HZ,
        motion::MOTION_HZ,
        motion::MOTION_TICK_TICKS,
        &reset_cause,
        board::WATCHDOG
    );

    #[cfg(step_precise_pio)]
    info!(
        "motors {=[?]}: precise-pio output (PIO0 state machine per motor, run words), at most {} steps per tick",
        board::MOTOR_NAMES,
        board::MAX_STEPS_PER_TICK,
    );
    #[cfg(all(motors, not(step_precise_pio)))]
    info!(
        "motors {=[?]}: burst output, at most {} steps per tick, STEP high/low and DIR setup {} wait iterations ({} ns at least), driver bus {}",
        board::MOTOR_NAMES,
        board::MAX_STEPS_PER_TICK,
        stepper::TIMING.high_ticks,
        kiseki_fw_support::step::cycles_ns(
            kiseki_fw_support::step::cycle_loop_min_cycles(stepper::TIMING.high_ticks),
            board::SYSCLK_HZ
        ),
        cfg!(any(driver_uart, driver_line))
    );
    #[cfg(power)]
    info!(
        "heaters {=[?]} (software PWM), PWM outputs {=[?]} (hardware PWM on {} slices), heat without watchdog {}",
        board::HEATER_NAMES,
        board::PWM_OUTPUT_NAMES,
        board::PWM_SLICES.len(),
        board::HEAT_WITHOUT_WATCHDOG
    );
    #[cfg(inputs)]
    info!("inputs {=[?]}", board::INPUT_NAMES);
    if board::MOTORS_ONLY {
        defmt::warn!(
            "motors-only bench image: not driven (gates and LED data held at their safe levels) or not read (inputs): {=str}",
            board::HELD_OFF
        );
    }
    #[cfg(feature = "bench-stream")]
    defmt::warn!(
        "BENCH IMAGE (bench-stream): driver enables held inactive, no driver register traffic, STEP and DIR written for measurement only; tick statistics on kiseki/system/timing"
    );

    let cfg = CoreConfig {
        board_hash: *core::hint::black_box(&IMAGE_BUILD_HASH),
        link: if cfg!(link_can) {
            kiseki_proto::LinkKind::Can
        } else {
            kiseki_proto::LinkKind::Usb
        },
        tick_rate_hz: hal::TICK_HZ,
        motion_tick_ticks: motion::MOTION_TICK_TICKS,
        max_segment_order: 3,
        max_message: link::MAX_MESSAGE as u16,
        max_steps_per_tick: board::MAX_STEPS_PER_TICK as u8,
        // The RP2040's mask ROM always holds the USB bootloader. From a
        // CAN link it is not entered: it has USB only, so the board would
        // be off the bus until a power cycle, with CAN TX undriven.
        bootloader: if cfg!(behind_katapult) {
            kiseki_proto::BootloaderKind::Katapult
        } else if cfg!(link_can) {
            kiseki_proto::BootloaderKind::None
        } else {
            kiseki_proto::BootloaderKind::RomUsb
        },
        reset_cause,
        watchdog: board::WATCHDOG,
        bench: cfg!(feature = "bench-stream"),
    };
    #[cfg(step_precise_pio)]
    let boot = kiseki_fw_support::boot_check::decide(&[clock_check, pio_check]);
    #[cfg(not(step_precise_pio))]
    let boot = kiseki_fw_support::boot_check::decide(&[clock_check]);
    if let Some(f) = boot.lock_out {
        defmt::error!("boot check failed: {=str}; locked out", f.why);
    }
    let lock_outs = [
        boot.lock_out.map(|f| kiseki_proto::Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::BootCheck,
            severity: kiseki_proto::Severity::Shutdown,
            tick: hal::TickTimer::now_raw(),
            detail: f.detail(),
        }),
        wdsel_check.err().map(|w| kiseki_proto::Fault {
            source: kiseki_proto::FaultSource::System,
            code: kiseki_proto::FaultCode::InternalError,
            severity: kiseki_proto::Severity::Shutdown,
            tick: hal::TickTimer::now_raw(),
            // WDSEL bits 0..15: every bit that decides whether the pads
            // are reset (bits 0-3); bit 16 (PROC1) does not.
            detail: kiseki_proto::INTERNAL_WATCHDOG_SCOPE | (w & 0xFFFF),
        }),
    ];
    // The motion state installed here (core 0), then core 1 started on
    // it: from its first tick it is core 1's alone. No core 1, no motion
    // tick: the supervisor then latches `MotionStalled` and stops feeding
    // the watchdog (`status.rs`).
    match cp.take() {
        Some(cp) => {
            if motion::install(hal, link_hal, cfg, &lock_outs) {
                let parts = core1::Core1Parts {
                    syst: cp.SYST,
                    nvic: cp.NVIC,
                };
                if core1::launch(p.CORE1, parts) {
                    info!(
                        "core 1 started: motion tick, {=usize}-byte stack",
                        core1::STACK_BYTES
                    );
                }
            }
        }
        None => defmt::error!("core peripherals already taken: no motion interrupt"),
    }

    #[cfg(status_led)]
    let led = Some(Led {
        pin: Output::new(board::status_led_pin!(p), Level::Low),
        active_low: board::STATUS_LED_ACTIVE_LOW,
    });
    #[cfg(not(status_led))]
    let led: Option<Led> = None;
    let _ = Level::Low;

    #[cfg(link_usb)]
    let link_task = usb_link::run(p.USB, &device_id);
    #[cfg(link_can)]
    let link_task = {
        let (pio, rx, tx, dma) = board::can_parts!(p);
        can_link::run(pio, rx, tx, dma, &uid, &device_id)
    };
    // The last feed before the supervisor's own, which comes one period
    // after it starts.
    #[cfg(behind_katapult)]
    status::feed_start_up();
    let supervisor = status::run(wd, board::WATCHDOG, led);
    #[cfg(eddy_probe_bus)]
    let eddy_probe_task = {
        let (i2c, scl, sda) = board::eddy_probe_parts!(p);
        ldc1612::run(ldc1612::Port {
            i2c,
            scl,
            sda,
            irqs: board::EddyProbeIrqs,
        })
    };
    #[cfg(not(eddy_probe_bus))]
    let eddy_probe_task = core::future::pending::<()>();
    #[cfg(adc)]
    let adc_task = {
        let (a, ch) = board::adc_parts!(p);
        adc::run(chip::Thermistors {
            adc: embassy_rp::adc::Adc::new_blocking(a, embassy_rp::adc::Config::default()),
            ch,
        })
    };
    #[cfg(not(adc))]
    let adc_task = core::future::pending::<()>();
    // RTD converters (rtd.rs), beside it.
    #[cfg(all(rtd, not(accel_on_rtd_bus)))]
    let adc_task = embassy_futures::join::join(adc_task, rtd::run(board::rtd_pins!(p)));
    // The accelerometer on their wires with them.
    #[cfg(accel_on_rtd_bus)]
    let adc_task =
        embassy_futures::join::join(adc_task, rtd::run(board::rtd_pins!(p), board::accel_cs!(p)));
    // Accelerometer sampling (accel.rs) on wires of its own.
    #[cfg(accel_spi_gpio)]
    let adc_task = embassy_futures::join::join(adc_task, accel::run(board::accel_parts!(p)));
    // The LED chain's frame sequencing (neopixel.rs), beside the ADC task.
    #[cfg(neopixel)]
    let adc_task = embassy_futures::join::join(adc_task, neopixel::run());
    #[cfg(any(driver_uart, driver_line))]
    {
        #[cfg(driver_uart)]
        let driver_task = {
            let (u, tx, rx) = board::driver_uart_parts!(p);
            drivers::run(u, tx, rx, board::DriverUartIrqs)
        };
        #[cfg(driver_line)]
        let driver_task = drivers::run_line(driver_line);
        embassy_futures::join::join3(
            join4(link_task, supervisor, eddy_probe_task, motion::link_work()),
            adc_task,
            driver_task,
        )
        .await;
    }
    #[cfg(not(any(driver_uart, driver_line)))]
    embassy_futures::join::join(
        join4(link_task, supervisor, eddy_probe_task, motion::link_work()),
        adc_task,
    )
    .await;
}
