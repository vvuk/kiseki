// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bullet firmware for STM32 boards.
//!
//! Brings up the clocks from the board file, a free-running device tick on
//! TIM2, the board's steppers and exposed output pins, the motion interrupt
//! (SysTick, `motion.rs`) and the board's USB link as a CDC-ACM serial device
//! carrying the Bullet stream framing to `bullet-fw-core`. The status LED
//! blinks at 1 Hz as a liveness sign until the host schedules a toggle on it;
//! defmt logs go over RTT.
#![no_std]
#![no_main]
#![forbid(unsafe_code)]

mod boot;
#[cfg(driver_bus)]
mod driver_bus;
mod hal;
mod motion;
mod panic;
mod usb_link;

use bullet_fw_core::{Config as CoreConfig, Device};
use bullet_proto::LinkKind;
use defmt::{error, info};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::join5;
use embassy_stm32::rcc::{
    Hse, HseMode, Hsi48Config, Pll, PllMul, PllPreDiv, PllRDiv, PllSource, Sysclk, mux,
};
use embassy_stm32::time::Hertz;
use embassy_stm32::{bind_interrupts, peripherals, usb};
use embassy_time::Timer;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};

mod board {
    include!(concat!(env!("OUT_DIR"), "/board.rs"));
}

bind_interrupts!(struct Irqs {
    USB_UCPD1_2 => usb::InterruptHandler<peripherals::USB>;
});

/// USB vendor id: pid.codes (0x1209). PLACEHOLDER: together with
/// [`USB_PID`] this is pid.codes' shared test id, for private testing only;
/// a real id is tracked by bean blt-pq1s.
const USB_VID: u16 = 0x1209;
/// USB product id: pid.codes test PID 0x0001. PLACEHOLDER, see [`USB_VID`].
const USB_PID: u16 = 0x0001;

/// 64 MHz SYSCLK from the PLL: source / M = 4 MHz, x32 = 128 MHz VCO, / 2.
///
/// USB needs 48 MHz within 0.25 %. It comes from HSI48 trimmed by the CRS
/// against the host's 1 kHz start-of-frame packets (the usual crystal-less
/// USB setup on the G0): the PLL cannot make 48 MHz with a 64 MHz SYSCLK
/// from this VCO, and HSI48 + CRS works on boards with or without a crystal.
fn rcc_config() -> embassy_stm32::rcc::Config {
    let mut rcc = embassy_stm32::rcc::Config::default();
    let source = match board::HSE_HZ {
        Some(hz) => {
            rcc.hse = Some(Hse {
                freq: Hertz(hz),
                mode: HseMode::Oscillator,
            });
            PllSource::HSE
        }
        None => PllSource::HSI,
    };
    rcc.pll = Some(Pll {
        source,
        prediv: PllPreDiv::from_bits(board::PLL_M - 1),
        mul: PllMul::MUL32,
        divp: None,
        divq: None,
        divr: Some(PllRDiv::DIV2),
    });
    rcc.sys = Sysclk::PLL1_R;
    rcc.hsi48 = Some(Hsi48Config {
        sync_from_usb: true,
    });
    rcc.mux.usbsel = mux::Usbsel::HSI48;
    rcc
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = embassy_stm32::Config::default();
    config.rcc = rcc_config();
    let p = embassy_stm32::init(config);
    // Safety first: heaters and fans driven inactive, `output`s (PS-ON)
    // explicitly hi-Z, before anything else runs. Until this line every pin
    // is in its reset state (analog, hi-Z).
    let held = board::hold_power_outputs!(p);
    let hiz = board::hiz_outputs!(p);
    let serial = embassy_stm32::uid::uid_hex();
    info!(
        "bullet-fw-stm32 {} on {} ({}), board hash {=u64:016x}, serial {}",
        env!("CARGO_PKG_VERSION"),
        board::BOARD_ID,
        board::CHIP,
        board::BOARD_HASH,
        serial
    );
    info!(
        "app at {=u32:#010x} (bootloader {}), link {}, clock {} 64 MHz, status LED {}",
        board::APP_ORIGIN,
        board::BOOTLOADER,
        board::LINK,
        if board::HSE_HZ.is_some() {
            "HSE ->"
        } else {
            "HSI ->"
        },
        board::STATUS_LED_PIN
    );

    let clock = hal::TickTimer::new(p.TIM2);
    info!(
        "device tick {} Hz on TIM2 (timer clock {} Hz)",
        hal::TICK_HZ,
        clock.clock_hz()
    );
    let hal = hal::BoardHal::new(
        clock,
        board::motor_pins!(p),
        board::out_pins!(p),
        board::separate_status_led!(p),
        board::inputs!(p),
        held,
        hiz,
    );
    info!(
        "held inactive {=[?]}, hi-Z {=[?]}, inputs {=[?]}",
        board::HELD_NAMES,
        board::HIZ_NAMES,
        board::INPUT_NAMES
    );
    info!(
        "motors {=[?]}, pins {=[?]} ({=[?]}), motion tick {} Hz ({} device ticks), max {} steps/s per motor",
        board::MOTOR_NAMES,
        board::PIN_NAMES,
        board::PIN_MCU,
        motion::MOTION_HZ,
        motion::MOTION_TICK_TICKS,
        bullet_fw_support::step::max_step_rate(motion::MOTION_HZ)
    );
    let device: motion::BulletDevice = Device::new(
        hal,
        CoreConfig {
            board_hash: board::BOARD_HASH,
            link: LinkKind::Usb,
            tick_rate_hz: hal::TICK_HZ,
            motion_tick_ticks: motion::MOTION_TICK_TICKS,
            max_segment_order: 3,
            max_message: usb_link::MAX_MESSAGE as u16,
            max_steps_per_tick: bullet_fw_support::step::MAX_STEPS_PER_TICK as u8,
        },
    );
    match cortex_m::Peripherals::take() {
        Some(cp) => motion::install(device, cp.SYST),
        // Nothing else takes the core peripherals; without SysTick there is
        // no motion tick, so do not install a device that cannot move.
        None => error!("core peripherals already taken: no motion interrupt"),
    }

    // USB device: CDC-ACM, strings identify the board; the MCU unique id is
    // the serial number (what the printer config's `link "usb" serial=`
    // matches).
    let (dp, dm) = board::usb_pins!(p);
    let driver = usb::Driver::new(p.USB, Irqs, dp, dm);
    let mut usb_config = embassy_usb::Config::new(USB_VID, USB_PID);
    usb_config.manufacturer = Some("Bullet");
    usb_config.product = Some("Bullet device");
    usb_config.serial_number = Some(serial);
    usb_config.max_power = 100;
    usb_config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 256];
    let mut control_buf = [0u8; 64];
    let mut state = State::new();
    let mut builder = embassy_usb::Builder::new(
        driver,
        usb_config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut [],
        &mut control_buf,
    );
    let class = CdcAcmClass::new(&mut builder, &mut state, usb_link::PACKET as u16);
    let mut usb = builder.build();
    let (tx, rx, ctl) = class.split_with_control();

    // Liveness blink, and every 10 s the longest motion tick (interrupt
    // body, in 125 ns device ticks; the tick period is 400).
    let blink = async {
        let mut n: u32 = 0;
        loop {
            let cost = motion::with_device(|d| {
                d.hal_mut().blink_status();
                d.hal_mut().take_tick_cost_max()
            });
            n = n.wrapping_add(1);
            if n.is_multiple_of(20) {
                info!(
                    "motion tick max cost {} device ticks (period {})",
                    cost.unwrap_or(0),
                    motion::MOTION_TICK_TICKS
                );
            }
            Timer::after_millis(500).await;
        }
    };

    // Driver register bus (TMC2209 UART), when the board has one.
    #[cfg(driver_bus)]
    let mut bus_tx_buf = [0u8; 16];
    #[cfg(driver_bus)]
    let mut bus_rx_buf = [0u8; 32];
    #[cfg(driver_bus)]
    let bus = async {
        let (periph, rx_pin, tx_pin) = board::driver_uart!(p);
        let mut cfg = embassy_stm32::usart::Config::default();
        cfg.baudrate = driver_bus::BAUD;
        match embassy_stm32::usart::BufferedUart::new(
            periph,
            rx_pin,
            tx_pin,
            &mut bus_tx_buf,
            &mut bus_rx_buf,
            board::DriverIrqs,
            cfg,
        ) {
            Ok(uart) => driver_bus::run(uart).await,
            // Every driver request is then answered with `Bus`.
            Err(_) => {
                error!("driver bus UART config failed");
                driver_bus::run_failed().await
            }
        }
    };
    #[cfg(not(driver_bus))]
    let bus = async {};

    join5(
        usb.run(),
        usb_link::rx_loop(rx, ctl, &motion::TX),
        usb_link::tx_loop(tx, &motion::TX),
        blink,
        bus,
    )
    .await;
}
