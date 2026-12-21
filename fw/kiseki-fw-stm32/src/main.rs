// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki firmware for STM32 boards.
//!
//! Brings up the clocks from the board file, a free-running device tick on
//! TIM2, the board's steppers and exposed output pins, the motion interrupt
//! (SysTick, `motion.rs`) and the board's link chosen at build time
//! (`link`): USB as a CDC-ACM serial device carrying the Kiseki
//! stream framing (`usb_link.rs`), a USART carrying the same framing
//! (`uart_link.rs`, F4 only), or CAN, the FDCAN in classic mode or
//! the F1's bxCAN carrying the Kiseki CAN framing and discovery
//! (`can_link.rs`); only the
//! chosen link is compiled in. A supervisor task
//! (`status.rs`) feeds the independent watchdog and shows the device state
//! on the status LED; defmt logs go over RTT.
#![no_std]
#![no_main]
// `deny`, not `forbid`: each `unsafe` use is allowed on its own item and
// listed in the `unsafe` register in docs/decisions.md (the exception
// handlers in panic.rs, the defmt logger and ring in logger.rs, the
// step-event players in step_events.rs and precise_ring.rs, the chip priority switches in
// chip/g0.rs, chip/h7.rs, chip/f1.rs and chip/f4.rs, the RAM copy in ramtext.rs, and the
// CAN bridge's CCU register and interrupt unmask in can_bridge.rs).
#![deny(unsafe_code)]

// The STM32F103's USB device and bxCAN share one packet SRAM (RM0008 Rev
// 21, section 23.2, p. 622): an F1 image carries one of them. build.rs and
// the config refuse the combination first
// (`kiseki_board::build_target::usb_can_refusal`); this is the last guard.
#[cfg(all(chip_family = "f1", link_usb, any(link_can, can_bridge)))]
compile_error!(
    "STM32F103: USB and CAN in one image: the USB device and the bxCAN share one 512-byte packet SRAM and cannot be used at the same time (RM0008 Rev 21, section 23.2); build one link"
);

#[cfg(accelerometer)]
mod accel;
mod adc;
mod boot;
#[cfg(can_bridge)]
mod can_bridge;
#[cfg(link_can)]
mod can_link;
mod chip;
#[cfg(driver_uart)]
mod driver_bus;
#[cfg(driver_spi)]
mod driver_spi;
mod drivers;
#[cfg(link_can)]
mod entropy;
mod hal;
#[cfg(eddy_probe_bus)]
mod i2c_bus;
#[cfg(eddy_probe_bus)]
mod ldc1612;
#[cfg(load_cell)]
mod load_cell;
// The defmt logger over RTT, only with logging on (`cfg(log)`, build.rs;
// off by default on boards of 128 KiB flash or less, fw/README.md
// "Logging"). Off: no logger, no RTT control block; the panic and fault
// handlers keep their safe-state order and drop only the message.
#[cfg(log)]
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
mod outbox;
mod panic;
#[cfg(step_precise_dma)]
mod precise_dma;
#[cfg(step_precise_ring)]
mod precise_ring;
#[cfg(step_precise_ring)]
use precise_ring as step_irq;
#[cfg(tick_in_ram)]
mod ramtext;
mod sites;
#[cfg(all(driver_lines, chip_family = "h7"))]
mod socket_bus;
// The F103CB: one line on PA12 (TIM1, DMA1); the high-density F103s:
// any number (TIM6/TIM7, DMA2).
#[cfg(all(
    driver_lines,
    chip_family = "f1",
    not(any(feature = "stm32f103re", feature = "stm32f103ve"))
))]
#[path = "socket_bus_f1.rs"]
mod socket_bus;
#[cfg(all(driver_lines, any(feature = "stm32f103re", feature = "stm32f103ve")))]
#[path = "socket_bus_f1hd.rs"]
mod socket_bus;
#[cfg(all(driver_lines, chip_family = "f4"))]
#[path = "socket_bus_f4.rs"]
mod socket_bus;
#[cfg(accelerometer)]
mod spi_bus;
#[cfg(spi_open)]
mod spi_open;
mod status;
#[cfg(step_precise_interrupt)]
mod step_events;
/// The G0's timed step output behind the TIM2 step event interrupt
/// (`cfg(step_event_irq)`): `step_events` (precise-interrupt) or
/// `precise_ring` (precise-ring), the same interface to `hal.rs`,
/// `motion.rs` and `chip/g0.rs`.
#[cfg(step_precise_interrupt)]
use step_events as step_irq;
#[cfg(link_uart)]
mod uart_link;
#[cfg(link_usb)]
mod usb_link;

use defmt::{error, info};
use embassy_executor::Spawner;
use embassy_futures::join::{join, join4};
use kiseki_fw_core::{Config as CoreConfig, DeviceIdentity};
use kiseki_fw_support::boot_check;

mod board {
    include!(concat!(env!("OUT_DIR"), "/board.rs"));
}

/// The build hash as image metadata: a static the host's `ks-fw
/// flash --elf` finds by name in the ELF's symbol table and reads, so a
/// prebuilt image is checked against the config it is flashed for before any
/// board is touched (`docs/user/05-flashing.md`, "Flashing a prebuilt
/// image"). Read through `black_box` below so it stays in flash, no `unsafe`.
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

/// The chosen link's kind, receive limit and "session open" (status LED).
#[cfg(link_usb)]
mod link {
    pub const KIND: kiseki_proto::LinkKind = kiseki_proto::LinkKind::Usb;
    pub const MAX_MESSAGE: usize = crate::usb_link::MAX_MESSAGE;
    pub use crate::usb_link::session_open;
}
#[cfg(link_can)]
mod link {
    pub const KIND: kiseki_proto::LinkKind = kiseki_proto::LinkKind::Can;
    pub const MAX_MESSAGE: usize = crate::can_link::MAX_MESSAGE;
    pub use crate::can_link::session_open;
}
#[cfg(link_uart)]
mod link {
    pub const KIND: kiseki_proto::LinkKind = kiseki_proto::LinkKind::Uart;
    pub const MAX_MESSAGE: usize = crate::uart_link::MAX_MESSAGE;
    pub use crate::uart_link::session_open;
}

/// Run `f`, a part of the synchronous boot, in a frame of its own: not
/// inlined, so its locals (the board halves, the boot checks, the log
/// arguments, fw-core's contexts while `motion::install` builds them) are
/// neither in the main task's poll frame nor kept in the task's future
/// (K-615: the boot under the poll frame overflowed the F103's stack;
/// fw/README.md "Boot stack"). The closures take only the peripherals they
/// use.
#[inline(never)]
fn boot_step<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// The board halves get a boot step of their own (inside the second):
/// the motion half grows with the motor count (on the six-motor SV08
/// main board the halves and the logging before them take 1.7 KiB in one
/// frame, over the STM32F103's frame budget, `fw/check-stack-frames.sh`).
/// Not with one motor: the step boundary costs about 350 bytes of flash,
/// which the one-motor F103 toolhead images at their size budget cannot
/// spare, and their frame fits without it (fw/README.md "Boot stack").
const SPLIT_HALVES: bool = split_halves(board::MOTOR_COUNT);

/// [`SPLIT_HALVES`] for `motors` (a function: with the board's count a
/// constant, a bare comparison is always true or false for clippy).
const fn split_halves(motors: usize) -> bool {
    motors > 1
}

/// One poll of the main task's tasks (the async block after the boot), in
/// a frame of its own: not inlined into the main task's poll, so that the
/// tasks' frame is not above the boot steps (K-615).
#[inline(never)]
fn poll_tasks<F: core::future::Future<Output = ()>>(
    f: core::pin::Pin<&mut F>,
    cx: &mut core::task::Context<'_>,
) -> core::task::Poll<()> {
    f.poll(cx)
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    // The synchronous boot in two steps (`boot_step`), in this order, then
    // the tasks in an async block of their own, so that their poll frame
    // is not under the boot and the boot's locals are not in their state.
    let (p, cp, ram_ok, watchdog, crystal, checks_before, reset_cause) = boot_step(|| {
        // Power outputs and driver enables inactive first, before anything
        // that can hang (hal.rs); then the watchdog (LSI, independent of the
        // clocks being set up next), so a hang in init resets too.
        // Bench boot-stage marker (`boot-marker`; nothing otherwise):
        // high at the first statement, low once the outputs are safe, high
        // after embassy init, low after the power outputs are held, high
        // after the PWM timers are set up (fw/README.md "Boot-stage marker").
        hal::boot_marker(true);
        hal::safe_outputs_early();
        hal::boot_marker(false);
        // `tick-in-ram`: the tick's code into RAM before anything can run it.
        // If it does not verify, no motion tick and no watchdog (the
        // supervisor feeds it only while the tick runs): the device stays up
        // locked out, reachable on its link.
        #[cfg(tick_in_ram)]
        let ram_code = ramtext::init();
        #[cfg(not(tick_in_ram))]
        let ram_code: Result<(), boot_check::Fail> = Ok(());
        let ram_ok = ram_code.is_ok();
        let watchdog = board::WATCHDOG && ram_ok;
        if watchdog {
            status::start_watchdog();
        }
        // Chip checks before the clocks are set up (H723: the crystal against
        // the HSI, before the PLL is configured from it). A failure initialises
        // from a crystal-free clock tree with the same derived clocks and runs
        // locked out with the link up (below).
        let pre_init = chip::before_init();
        #[cfg(feature = "boot-crystal-test")]
        let pre_init = pre_init.and(Err(boot_check::Fail::new(
            kiseki_proto::boot_check::CRYSTAL_BEFORE,
            0,
            "boot-crystal-test: crystal check before init faked as failed",
        )));
        let crystal = pre_init.is_ok();
        #[cfg(link_can)]
        can_link::FALLBACK_CLOCK.store(!crystal, core::sync::atomic::Ordering::Relaxed);
        let mut config = embassy_stm32::Config::default();
        config.rcc = if crystal {
            chip::rcc_config()
        } else {
            chip::fallback_rcc_config()
        };
        chip::hal_interrupt_config(&mut config);
        let p = embassy_stm32::init(config);
        hal::boot_marker(true);
        // Nothing else takes the core peripherals.
        let mut cp = cortex_m::Peripherals::take();
        // Interrupt priorities (`kiseki_fw_support::irq_prio`): SysTick at the
        // top, every NVIC line below it. Before SysTick starts and before any
        // driver but embassy's time driver has unmasked a line (chip module).
        // A failed check (or no core peripherals to run it) does not stop the
        // boot: the device is locked out below and the link still comes up.
        if let Some(cp) = cp.as_mut() {
            chip::set_interrupt_priorities(cp);
        }
        // Reset flags first (read and cleared; reported by kiseki/system/info).
        let reset_cause = status::take_reset_cause();
        if watchdog {
            status::feed();
        }
        (
            p,
            cp,
            ram_ok,
            watchdog,
            crystal,
            (pre_init, ram_code),
            reset_cause,
        )
    });
    let (
        device_id,
        thermistors,
        nonce,
        link_up,
        prio_ok,
        checks,
        nvic,
        driver_cs,
        driver_lines,
        _parked_cs,
        _idle_comm_pins,
    ) = boot_step(move || {
        let (pre_init, ram_code) = checks_before;
        let mut cp = cp;
        // Safety first: heaters and PWM outputs driven inactive, `output`s (PS-ON)
        // explicitly hi-Z, before anything else runs. Until this line every pin
        // but the early safe ones (`hal::safe_outputs_early`) is in its reset
        // state (G0/H7: analog, hi-Z; F1: floating input, the JTAG pins
        // released to the GPIO before that, `chip::release_jtag_pins`; F4:
        // floating input, the debug pins PA13, PA15 and PB4 pulled up and
        // PA14 pulled down).
        let held = board::hold_power_outputs!(p);
        let hiz = board::hiz_outputs!(p);
        // The stepper drivers' pins (drivers.rs), before any driver traffic and
        // held for the life of the image: SPI chip selects push-pull high (a
        // socket module's comm pin included), lines inputs with pull-up or
        // driven high (`idle="driven"`), comm pins without a driver entry
        // inputs with pull-up, unused soldered SPI drivers' chip selects
        // high.
        #[cfg(driver_spi)]
        let driver_cs = board::driver_cs!(p);
        #[cfg(driver_lines)]
        let driver_lines = board::driver_lines!(p);
        let _parked_cs = board::parked_cs!(p);
        let _idle_comm_pins = board::idle_comm_pins!(p);
        hal::boot_marker(false);
        info!(
            "kiseki-fw-stm32 {} on {} ({}, opt-level {}), board hash {=u64:016x}, UID {}",
            env!("CARGO_PKG_VERSION"),
            board::BOARD_ID,
            board::CHIP,
            board::OPT_LEVEL,
            board::BOARD_HASH,
            embassy_stm32::uid::uid_hex()
        );
        info!(
            "app at {=u32:#010x} (bootloader {}), link {}, clock {} {}, status LED {}",
            board::APP_ORIGIN,
            board::BOOTLOADER,
            board::LINK,
            if board::HSE_HZ.is_some() && crystal {
                "HSE ->"
            } else {
                "HSI ->"
            },
            chip::CLOCK_DESC,
            board::STATUS_LED_PIN
        );

        let clock = hal::TickTimer::new(p.TIM2);
        // Boot checks after init: the device tick's timer clock, then the chip
        // (H723: caches, crystal against the HSI, the USB supply). No failure
        // stops the boot (`kiseki_fw_support::boot_check`): the device is
        // locked out (`BootCheck`, the first failure) once it exists, and the
        // link comes up unless it cannot run (no USB supply).
        let tick_clock = boot_check::tick_clock(clock.clock_hz(), chip::TIM2_CLOCK_HZ);
        #[cfg(feature = "boot-tick-clock-test")]
        let tick_clock = tick_clock.and(Err(boot_check::Fail::new(
            kiseki_proto::boot_check::TICK_CLOCK,
            clock.clock_hz() / 1000,
            "boot-tick-clock-test: TIM2 clock check faked as failed",
        )));
        let [after_crystal, usb_supply] = match cp.as_mut() {
            Some(cp) => chip::after_init(cp, &clock, crystal),
            None => [Ok(()), Ok(())],
        };
        #[cfg(feature = "boot-after-test")]
        let after_crystal = after_crystal.and(Err(boot_check::Fail::new(
            kiseki_proto::boot_check::CRYSTAL_AFTER,
            0,
            "boot-after-test: crystal check after init faked as failed",
        )));
        #[cfg(feature = "boot-usb-supply-test")]
        let usb_supply = usb_supply.and(Err(boot_check::Fail::new(
            kiseki_proto::boot_check::USB_SUPPLY,
            0,
            "boot-usb-supply-test: USB supply check faked as failed",
        )));
        #[cfg(tick_in_ram)]
        if ram_code.is_ok() {
            info!(
                "tick-in-ram: {} bytes of tick code run from SRAM",
                ramtext::bytes()
            );
        }
        let checks = [pre_init, tick_clock, after_crystal, usb_supply, ram_code];
        for f in checks.iter().filter_map(|r| r.err()) {
            error!(
                "boot check failed: {} (BootCheck detail {=u32:#010x})",
                f.why,
                f.detail()
            );
        }
        let boot = boot_check::decide(&checks);
        // The link runs unless a check left it no way to (no USB supply), or
        // the clock tree has no USB clock (the F1's fallback tree).
        #[cfg(link_usb)]
        let link_up = boot.link && chip::usb_clock_ok();
        #[cfg(not(link_usb))]
        let link_up = boot.link;
        if boot.lock_out.is_some() {
            status::BOOT_CHECK.store(true, core::sync::atomic::Ordering::Relaxed);
            error!(
                "BootCheck latched: motion, enables and heating refused until reset; link {}",
                if link_up {
                    "up"
                } else {
                    "not possible (stays down; LED only)"
                }
            );
        }
        let prio = cp.as_ref().map(|cp| chip::read_priorities(&cp.NVIC));
        let prio_ok = status::check_priorities("boot", prio.as_ref());
        info!(
            "reset cause {}, watchdog {}",
            &reset_cause,
            if watchdog {
                "IWDG 500 ms"
            } else {
                "off (watchdog \"off\")"
            }
        );
        #[cfg(feature = "bench-stream")]
        defmt::warn!(
            "BENCH IMAGE (bench-stream): driver enables held inactive, no driver bus, heater and PWM output pins never written; streams step STEP/DIR for measurement only"
        );
        info!(
            "device tick {} Hz on TIM2 (timer clock {} Hz)",
            hal::TICK_HZ,
            clock.clock_hz()
        );
        // The board in two halves (`hal.rs`): the motion interrupt's and
        // thread mode's; the input slots are configured by the link half and
        // read by the motion half.
        let inputs = board::inputs!(p);
        // Hardware-PWM outputs (`board::HW_PWM`): timers set up at 0 % before
        // the pins move to them; a bench-stream image has none.
        let pwm_period = board::hw_pwm_init!(p);
        hal::boot_marker(true);
        info!(
            "hardware PWM per PWM output (timer, channel, AF, Hz; None: software, 100 Hz on the thermal chore) {=[?]}, counts per period {=[?]}",
            board::HW_PWM,
            pwm_period
        );
        // precise-dma: TIM5, TIM8 and DMA1 streams 0..4 taken and set up
        // (stopped); the first motion tick arms playback.
        #[cfg(step_precise_dma)]
        let _ = precise_dma::take(
            p.TIM5,
            p.TIM8,
            (p.DMA1_CH0, p.DMA1_CH1, p.DMA1_CH2, p.DMA1_CH3, p.DMA1_CH4),
        );
        // The board's halves, fw-core's contexts and the motion interrupt:
        // on a board with more than one motor in a frame of their own
        // (`SPLIT_HALVES`). A macro, not a closure, so that the inline
        // path compiles as plain statements (a closure there costs flash).
        macro_rules! halves {
            () => {{
            let hal = hal::BoardHal::new(
                clock,
                board::motor_pins!(p),
                board::out_pins!(p),
                &inputs,
                held,
                pwm_period,
            );
            #[cfg_attr(not(neopixel), allow(unused_mut))]
            let mut link_hal =
                hal::BoardLink::new(board::status_led!(p), inputs, hal.heater_pins(), hiz);
            // Addressable LED chain (`board::NEOPIXEL`): the timer runs with the
            // line low before the pin moves to it.
            #[cfg(neopixel)]
            {
                link_hal.set_leds(board::neopixel_init!(p));
                info!(
                    "neopixel (timer, channel, complementary, pin, AF) {}",
                    board::NEOPIXEL
                );
            }
            // The device id: USB serial number and identify (see kiseki_proto::identity).
            let device_id = link_hal.device_id();
            info!(
                "device id {} ({})",
                device_id.as_str(),
                if board::DEVICE_ID_CHIP_SUFFIX {
                    "`device-id` + chip suffix"
                } else if board::DEVICE_ID_OVERRIDE.is_some() {
                    "`device-id`"
                } else {
                    "from the UID"
                }
            );
            info!(
                "heaters then PWM outputs (inactive until fw-core drives them) {=[?]}, hi-Z {=[?]}, inputs {=[?]}, ADC {=[?]}",
                board::HELD_NAMES,
                board::HIZ_NAMES,
                board::INPUT_NAMES,
                board::ADC_NAMES
            );
            info!(
                "motors {=[?]} (unused, held safe: {=[?]}) on STEP ports {=[?]}, pins {=[?]} ({=[?]}), motion tick {} Hz ({} device ticks), max {} steps/tick = {} steps/s per motor",
                board::MOTOR_NAMES,
                board::MOTORS_PARKED,
                board::STEP_PORTS,
                board::PIN_NAMES,
                board::PIN_MCU,
                motion::MOTION_HZ,
                motion::MOTION_TICK_TICKS,
                board::MAX_STEPS_PER_TICK,
                kiseki_fw_support::step::max_step_rate(
                    motion::MOTION_HZ,
                    board::MAX_STEPS_PER_TICK
                )
            );
            // Thermistor ADC: the CAN nonce takes its noise first, then sampling.
            let (adc_periph, adc_pins) = board::adc_parts!(p);
            #[cfg_attr(not(link_can), allow(unused_mut))]
            let mut thermistors = chip::Thermistors::new(adc_periph, adc_pins);
            #[cfg(link_can)]
            let nonce = {
                let (n, lsi) = entropy::nonce(thermistors.adc_mut(), &embassy_stm32::uid::uid());
                info!("CAN nonce {=u32:08x} ({} LSI captures)", n, lsi);
                n
            };
            let cfg = CoreConfig {
                board_hash: *core::hint::black_box(&IMAGE_BUILD_HASH),
                link: link::KIND,
                tick_rate_hz: hal::TICK_HZ,
                motion_tick_ticks: motion::MOTION_TICK_TICKS,
                max_segment_order: 3,
                max_message: link::MAX_MESSAGE as u16,
                max_steps_per_tick: board::MAX_STEPS_PER_TICK as u8,
                bootloader: board::BOOTLOADER_KIND,
                reset_cause,
                watchdog,
                bench: cfg!(feature = "bench-stream"),
            };
            // Boot lock-outs, latched in order: a failed boot check is the root
            // cause, latched last, so it is the fault the device holds.
            let lock_outs = [
                (!prio_ok).then(|| status::priority_fault(prio.as_ref())),
                boot.lock_out.map(|f| status::boot_fault(&f)),
            ];
            // The NVIC goes to the supervisor for the re-check after start.
            let mut nvic = None;
            match cp.take() {
                Some(cp) => {
                    // fw-core's state split into the motion interrupt's context and
                    // thread mode's (`motion.rs`). A tick whose code did not verify
                    // in RAM is never started (its vector points there): the
                    // contexts are stored, locked out, for the link, and thread
                    // mode runs M's intake itself.
                    motion::install(hal, link_hal, cfg, &lock_outs, cp.SYST, ram_ok);
                    nvic = Some(cp.NVIC);
                }
                // Nothing else takes the core peripherals; without SysTick there is
                // no motion tick, so do not install a device that cannot move.
                // The halves are forgotten, not dropped (no drop code in the image).
                None => {
                    core::mem::forget((hal, link_hal));
                    error!("core peripherals already taken: no motion interrupt");
                }
            }
            #[cfg(not(link_can))]
            let nonce = ();
            (device_id, thermistors, nonce, nvic)
            }};
        }
        let (device_id, thermistors, nonce, nvic) = if SPLIT_HALVES {
            boot_step(move || halves!())
        } else {
            halves!()
        };
        // What the tasks need; `()` where the build has no such part.
        #[cfg(not(driver_spi))]
        let driver_cs = ();
        #[cfg(not(driver_lines))]
        let driver_lines = ();
        (
            device_id,
            thermistors,
            nonce,
            link_up,
            prio_ok,
            checks,
            nvic,
            driver_cs,
            driver_lines,
            _parked_cs,
            _idle_comm_pins,
        )
    });
    // Each is used by some builds only.
    let _ = (
        &nonce,
        &link_up,
        &prio_ok,
        &checks,
        &driver_cs,
        &driver_lines,
    );
    // The tasks take the device id by reference to a static: captured by
    // value (21 bytes copied in), it made the compiler assemble the whole
    // tasks future on this frame and copy it into the task's state (2.5
    // KiB on the F103 USB image, over its frame budget; 3 KiB on the SKR;
    // K-615 follow-up, fw/README.md "The tasks' future"). Capture no
    // array or struct by value here.
    static DEVICE_ID: static_cell::StaticCell<kiseki_proto::DeviceId> =
        static_cell::StaticCell::new();
    let device_id: &'static kiseki_proto::DeviceId = DEVICE_ID.init(device_id);
    // The driver lines likewise, by reference to a static: the array
    // captured by value made the compiler assemble the tasks future on
    // this frame (3.1 KiB on the six-line SV08 main board).
    #[cfg(driver_lines)]
    static DRIVER_LINES: static_cell::StaticCell<[Option<drivers::Line>; board::MOTOR_COUNT]> =
        static_cell::StaticCell::new();
    #[cfg(driver_lines)]
    let driver_lines: &'static mut [Option<drivers::Line>; board::MOTOR_COUNT] =
        DRIVER_LINES.init(driver_lines);
    // Polled through `poll_tasks`, so that the tasks' poll, and its
    // frame, is not inlined into the main task's, above the boot.
    let mut tasks = core::pin::pin!(async move {
        // CAN: the port, with the state-free identity reply.
        #[cfg(link_can)]
        let port = {
            let key = kiseki_proto::identity::discovery_key(&embassy_stm32::uid::uid(), device_id);
            let mut port = kiseki_fw_core::can_port::CanPort::new(key, nonce);
            let mut buf = [0u8; kiseki_fw_core::can_node::IDENTITY_MSG_MAX];
            let n = motion::with_link(|l| {
                kiseki_fw_core::can_node::identity_reply(&l.ctx.identity(&l.hal), &mut buf)
            })
            .unwrap_or(0);
            port.set_identity(buf.get(..n).unwrap_or(&[]));
            info!("CAN discovery key {=u64:012x}", key);
            embassy_sync::blocking_mutex::Mutex::<embassy_sync::blocking_mutex::raw::NoopRawMutex, _>::new(
                core::cell::RefCell::new(port),
            )
        };

        // The link (only the chosen one is compiled in).
        // USB: not started without its supply (embassy's driver would wait
        // for it forever); the device then runs locked out, reachable by the
        // LED only, and the watchdog stays fed.
        // The USB-to-CAN bridge (`cfg(can_bridge)`): FDCAN1 off the bus until
        // the host's MODE start; locked out (MODE start refused) when a crystal
        // check failed, since the crystal is its kernel clock.
        #[cfg(can_bridge)]
        let bridge = {
            let (periph, rx, tx) = board::bridge_parts!(p);
            let crystal_ok = matches!(checks, [Ok(()), _, Ok(()), ..]);
            // `prio_ok`: the priorities were set (core peripherals present) and
            // read back as right, so FDCAN1_IT0 may be unmasked.
            core::cell::RefCell::new(can_bridge::Bridge::new(
                periph,
                rx,
                tx,
                !crystal_ok,
                prio_ok,
            ))
        };
        #[cfg(link_usb)]
        let link_task = {
            let (periph, dp, dm) = board::usb_parts!(p);
            let up = link_up;
            #[cfg(can_bridge)]
            let bridge = &bridge;
            async move {
                if up {
                    usb_link::run(
                        periph,
                        dp,
                        dm,
                        device_id,
                        #[cfg(can_bridge)]
                        bridge,
                    )
                    .await;
                } else {
                    core::future::pending::<()>().await;
                }
            }
        };
        // CAN (G0: FDCAN, F1: bxCAN): every boot check leaves its link
        // runnable (G0: FDCAN from the crystal, which no G0 check fails; F1:
        // the bxCAN on APB1, with its own timing on the fallback tree;
        // `Fail::link_ok`).
        #[cfg(link_can)]
        let link_task = {
            let (periph, rx_pin, tx_pin) = board::can_parts!(p);
            can_link::set_can_priorities();
            #[cfg(not(can_bxcan))]
            let can =
                embassy_stm32::can::CanConfigurator::new(periph, rx_pin, tx_pin, board::CanIrqs);
            #[cfg(can_bxcan)]
            let can = embassy_stm32::can::Can::new(periph, rx_pin, tx_pin, board::CanIrqs);
            can_link::run(can, &port)
        };
        // UART (F4): a USART with DMA; every boot check leaves it runnable
        // (on the crystal-free fallback tree its baud rate is only as good
        // as the HSI: fw/README.md "UART link").
        #[cfg(link_uart)]
        let link_task = {
            // The device id goes out in identify only (no USB serial number).
            let _ = device_id;
            let (periph, rx_pin, tx_pin, tx_dma, rx_dma) = board::uart_link_parts!(p);
            uart_link::run(periph, rx_pin, tx_pin, tx_dma, rx_dma)
        };

        // Watchdog feed, status LED patterns, reboot into the bootloader after
        // `kiseki/bootloader/enter`, and every 10 s the longest motion tick.
        if watchdog {
            status::feed();
        }
        let supervisor = status::run(watchdog, nvic);

        // The UART driver bus (TMC2209), when the driver table routes a driver
        // to it.
        #[cfg(driver_uart)]
        let mut bus_tx_buf = [0u8; 16];
        #[cfg(driver_uart)]
        let mut bus_rx_buf = [0u8; 32];
        #[cfg(driver_uart)]
        let uart = {
            let mut cfg = embassy_stm32::usart::Config::default();
            cfg.baudrate = driver_bus::BAUD;
            #[cfg(driver_bus_wiring = "resistor")]
            let uart = {
                let (periph, rx_pin, tx_pin) = board::driver_uart!(p);
                embassy_stm32::usart::BufferedUart::new(
                    periph,
                    rx_pin,
                    tx_pin,
                    &mut bus_tx_buf,
                    &mut bus_rx_buf,
                    board::DriverIrqs,
                    cfg,
                )
            };
            // Single wire: half duplex (CR3.HDSEL), the pin open drain with the
            // internal pull-up (RM0444, USART single-wire half-duplex: TX is
            // released when idle and must be open drain), own bytes read back
            // so the echo check works as on the resistor wiring.
            #[cfg(all(
                not(chip_family = "f1"),
                any(
                    driver_bus_wiring = "half_duplex_rx",
                    driver_bus_wiring = "half_duplex_tx"
                )
            ))]
            let uart = {
                let (periph, pin) = board::driver_uart!(p);
                cfg.tx_config = embassy_stm32::usart::OutputConfig::OpenDrainPullUp;
                #[cfg(driver_bus_wiring = "half_duplex_rx")]
                let new = embassy_stm32::usart::BufferedUart::new_half_duplex_on_rx;
                #[cfg(driver_bus_wiring = "half_duplex_tx")]
                let new = embassy_stm32::usart::BufferedUart::new_half_duplex;
                new(
                    periph,
                    pin,
                    board::DriverIrqs,
                    &mut bus_tx_buf,
                    &mut bus_rx_buf,
                    cfg,
                    embassy_stm32::usart::HalfDuplexReadback::Readback,
                )
            };
            // The F103's single wire on the USART's TX pin: built half
            // duplex, then sent in normal mode and switched to half duplex
            // only for a reply, the pin switched by `F1HalfDuplex`
            // (driver_bus.rs), which also sends the bytes itself.
            #[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
            let uart = {
                let (periph, pin) = board::driver_uart!(p);
                cfg.tx_config = embassy_stm32::usart::OutputConfig::PushPull;
                embassy_stm32::usart::BufferedUart::new_half_duplex(
                    periph,
                    pin,
                    board::DriverIrqs,
                    &mut bus_tx_buf,
                    &mut bus_rx_buf,
                    cfg,
                    embassy_stm32::usart::HalfDuplexReadback::Readback,
                )
                .map(driver_bus::F1HalfDuplex::new)
            };
            // Every job on the bus is then answered with `Bus`.
            if uart.is_err() {
                error!("driver bus UART config failed");
            }
            uart.ok()
        };
        // A declared SPI bus nothing here drives.
        #[cfg(spi_open)]
        {
            board::open_spi_bus!(p);
            defmt::info!("SPI bus {=str} open, no device", board::OPEN_SPI_BUS);
        }
        // The one driver task (drivers.rs): every transport the table uses.
        #[cfg(drivers)]
        let bus = drivers::run(drivers::Transports {
            #[cfg(driver_uart)]
            uart,
            #[cfg(all(driver_lines, chip_family = "h7"))]
            line_hw: socket_bus::Hw::new(p.TIM6, p.TIM7, p.DMA2_CH0, p.DMA2_CH1),
            #[cfg(all(
                driver_lines,
                chip_family = "f1",
                not(any(feature = "stm32f103re", feature = "stm32f103ve"))
            ))]
            line_hw: socket_bus::Hw::new(p.TIM1, p.DMA1_CH6, p.DMA1_CH2),
            #[cfg(all(driver_lines, any(feature = "stm32f103re", feature = "stm32f103ve")))]
            line_hw: socket_bus::Hw::new(p.TIM6, p.TIM7, p.DMA2_CH3, p.DMA2_CH4),
            #[cfg(all(driver_lines, chip_family = "f4"))]
            line_hw: socket_bus::Hw::new(p.TIM1, p.TIM8, p.DMA2_CH5, p.DMA2_CH1),
            #[cfg(driver_lines)]
            lines: driver_lines,
            #[cfg(driver_spi)]
            spi: board::driver_spi_bus!(p),
            #[cfg(driver_spi)]
            cs: driver_cs,
            #[cfg(not(driver_uart))]
            _d: core::marker::PhantomData,
        });
        #[cfg(not(drivers))]
        let bus = async {};

        // Thermistor sampling (adc.rs).
        let adc_task = adc::run(thermistors);

        // The F103 image with both sensors: I2C2 and SPI2 share DMA1 channels
        // 4 and 5, one sensor at a time (K-553; i2c_bus.rs, spi_bus.rs).
        #[cfg(shared_sensor_dma)]
        let sensor_dma = board::sensor_dma!(p);
        // Eddy probe sampling (ldc1612.rs), when the build has an eddy probe bus.
        #[cfg(all(eddy_probe_bus, not(shared_sensor_dma)))]
        let eddy_probe_task = ldc1612::run(board::eddy_probe_parts!(p));
        #[cfg(shared_sensor_dma)]
        let eddy_probe_task = ldc1612::run(board::eddy_probe_parts!(p, &sensor_dma));
        #[cfg(not(eddy_probe_bus))]
        let eddy_probe_task = async {};
        // Accelerometer sampling (accel.rs), when the build has one
        // (`accelerometer`).
        #[cfg(all(accelerometer, not(shared_sensor_dma)))]
        let eddy_probe_task = join(eddy_probe_task, accel::run(board::accel_parts!(p)));
        #[cfg(shared_sensor_dma)]
        let eddy_probe_task = join(
            eddy_probe_task,
            accel::run(board::accel_parts!(p), &sensor_dma),
        );

        // Load-cell reading (load_cell.rs), when the build has one
        // (`load-cell`).
        #[cfg(load_cell)]
        let eddy_probe_task = join(eddy_probe_task, load_cell::run(board::load_cell_parts!(p)));

        // Addressable LED chain: frame sequencing (neopixel.rs), with the
        // link work when the image has a chain.
        #[cfg(neopixel)]
        let link_work = join(motion::link_work(), neopixel::run());
        #[cfg(not(neopixel))]
        let link_work = motion::link_work();

        join(
            join4(link_task, supervisor, bus, adc_task),
            join(eddy_probe_task, link_work),
        )
        .await;
    });
    core::future::poll_fn(|cx| poll_tasks(tasks.as_mut(), cx)).await;
    // The tasks never end. Should they, the main task waits forever
    // rather than returning, so that nothing here is ever dropped (no drop
    // code for the tasks in the image).
    match core::future::pending::<core::convert::Infallible>().await {}
}
