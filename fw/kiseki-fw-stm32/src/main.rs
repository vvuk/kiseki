// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki firmware for STM32 boards.
//!
//! Brings up the clocks from the board file, a free-running device tick on
//! TIM2, the board's steppers and exposed output pins, the motion interrupt
//! (SysTick, `motion.rs`) and the board's link chosen at build time
//! (`KISEKI_LINK`): USB as a CDC-ACM serial device carrying the Kiseki
//! stream framing (`usb_link.rs`), or CAN, the FDCAN in classic mode
//! carrying the Kiseki CAN framing and discovery (`can_link.rs`); only the
//! chosen link is compiled in. A supervisor task
//! (`status.rs`) feeds the independent watchdog and shows the device state
//! on the status LED; defmt logs go over RTT.
#![no_std]
#![no_main]
// `deny`, not `forbid`: the one exception is the HardFault/default
// exception handler in panic.rs (user decision 2026-11-27), whose
// signature the runtime requires to be `unsafe fn`.
#![deny(unsafe_code)]

mod adc;
mod boot;
#[cfg(link_can)]
mod can_link;
#[cfg(driver_bus)]
mod driver_bus;
#[cfg(link_can)]
mod entropy;
mod hal;
mod motion;
mod outbox;
mod panic;
#[cfg(probe_bus)]
mod probe;
mod status;
#[cfg(link_usb)]
mod usb_link;

use defmt::{error, info};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::join::{join, join4};
use embassy_stm32::rcc::{
    Hse, HseMode, Hsi48Config, Pll, PllMul, PllPreDiv, PllRDiv, PllSource, Sysclk, mux,
};
use embassy_stm32::time::Hertz;
use kiseki_fw_core::{Config as CoreConfig, Device, DeviceIdentity};

mod board {
    include!(concat!(env!("OUT_DIR"), "/board.rs"));
}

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
    // CAN: the FDCAN kernel clock straight from the crystal (build.rs
    // requires one and derives the bit timing from it).
    #[cfg(link_can)]
    {
        rcc.mux.fdcansel = mux::Fdcansel::HSE;
    }
    rcc
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    // Power outputs and driver enables inactive first, before anything
    // that can hang (hal.rs); then the watchdog (LSI, independent of the
    // clocks being set up next), so a hang in init resets too.
    hal::safe_outputs_early();
    if board::WATCHDOG {
        status::start_watchdog();
    }
    let mut config = embassy_stm32::Config::default();
    config.rcc = rcc_config();
    let p = embassy_stm32::init(config);
    // Reset flags first (read and cleared; reported by kiseki/system/info).
    let reset_cause = status::take_reset_cause();
    if board::WATCHDOG {
        status::feed();
    }
    // Safety first: heaters and fans driven inactive, `output`s (PS-ON)
    // explicitly hi-Z, before anything else runs. Until this line every pin
    // is in its reset state (analog, hi-Z).
    let held = board::hold_power_outputs!(p);
    let hiz = board::hiz_outputs!(p);
    info!(
        "kiseki-fw-stm32 {} on {} ({}), board hash {=u64:016x}, UID {}",
        env!("CARGO_PKG_VERSION"),
        board::BOARD_ID,
        board::CHIP,
        board::BOARD_HASH,
        embassy_stm32::uid::uid_hex()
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
        "reset cause {}, watchdog {}",
        defmt::Debug2Format(&reset_cause),
        if board::WATCHDOG {
            "IWDG 500 ms"
        } else {
            "off (KISEKI_WATCHDOG=off)"
        }
    );
    info!(
        "device tick {} Hz on TIM2 (timer clock {} Hz)",
        hal::TICK_HZ,
        clock.clock_hz()
    );
    let hal = hal::BoardHal::new(
        clock,
        board::motor_pins!(p),
        board::out_pins!(p),
        board::status_led!(p),
        board::inputs!(p),
        held,
        hiz,
    );
    // The device id: USB serial number and identify (see kiseki_proto::identity).
    let device_id = hal.device_id();
    info!(
        "device id {} ({})",
        device_id.as_str(),
        if board::DEVICE_ID_OVERRIDE.is_some() {
            "KISEKI_DEVICE_ID"
        } else {
            "from the UID"
        }
    );
    info!(
        "heaters then fans (inactive until fw-core drives them) {=[?]}, hi-Z {=[?]}, inputs {=[?]}, ADC {=[?]}",
        board::HELD_NAMES,
        board::HIZ_NAMES,
        board::INPUT_NAMES,
        board::ADC_NAMES
    );
    info!(
        "motors {=[?]}, pins {=[?]} ({=[?]}), motion tick {} Hz ({} device ticks), max {} steps/s per motor",
        board::MOTOR_NAMES,
        board::PIN_NAMES,
        board::PIN_MCU,
        motion::MOTION_HZ,
        motion::MOTION_TICK_TICKS,
        kiseki_fw_support::step::max_step_rate(motion::MOTION_HZ)
    );
    // ADC1: the CAN nonce takes its noise first, then thermistor sampling.
    #[cfg_attr(not(link_can), allow(unused_mut))]
    let mut adc1 = embassy_stm32::adc::Adc::new(p.ADC1);
    #[cfg(link_can)]
    let nonce = {
        let (n, lsi) = entropy::nonce(&mut adc1, &embassy_stm32::uid::uid());
        info!("CAN nonce {=u32:08x} ({} LSI captures)", n, lsi);
        n
    };
    let device: motion::KisekiDevice = Device::new(
        hal,
        CoreConfig {
            board_hash: board::BOARD_HASH,
            link: link::KIND,
            tick_rate_hz: hal::TICK_HZ,
            motion_tick_ticks: motion::MOTION_TICK_TICKS,
            max_segment_order: 3,
            max_message: link::MAX_MESSAGE as u16,
            max_steps_per_tick: kiseki_fw_support::step::MAX_STEPS_PER_TICK as u8,
            bootloader: board::BOOTLOADER_KIND,
            reset_cause,
            watchdog: board::WATCHDOG,
        },
    );
    // CAN: the port, with the state-free identity reply set before the
    // device moves into the motion interrupt's lock.
    #[cfg(link_can)]
    let port = {
        let key = kiseki_proto::identity::discovery_key(&embassy_stm32::uid::uid(), &device_id);
        let mut port = kiseki_fw_core::can_port::CanPort::new(key, nonce);
        let mut buf = [0u8; kiseki_fw_core::can_node::IDENTITY_MSG_MAX];
        let n = kiseki_fw_core::can_node::identity_reply(&device.identity(), &mut buf);
        port.set_identity(buf.get(..n).unwrap_or(&[]));
        info!("CAN discovery key {=u64:012x}", key);
        embassy_sync::blocking_mutex::Mutex::<embassy_sync::blocking_mutex::raw::NoopRawMutex, _>::new(
            core::cell::RefCell::new(port),
        )
    };
    match cortex_m::Peripherals::take() {
        Some(cp) => motion::install(device, cp.SYST),
        // Nothing else takes the core peripherals; without SysTick there is
        // no motion tick, so do not install a device that cannot move.
        None => error!("core peripherals already taken: no motion interrupt"),
    }

    // The link (only the chosen one is compiled in).
    #[cfg(link_usb)]
    let link_task = {
        let (dp, dm) = board::usb_pins!(p);
        usb_link::run(p.USB, dp, dm, &device_id)
    };
    #[cfg(link_can)]
    let link_task = {
        let (periph, rx_pin, tx_pin) = board::can_parts!(p);
        let can = embassy_stm32::can::CanConfigurator::new(periph, rx_pin, tx_pin, board::CanIrqs);
        can_link::run(can, &port)
    };

    // Watchdog feed, status LED patterns, reboot into the bootloader after
    // `kiseki/bootloader/enter`, and every 10 s the longest motion tick.
    if board::WATCHDOG {
        status::feed();
    }
    let supervisor = status::run(board::WATCHDOG);

    // Driver register bus (TMC2209 UART), when the board has one.
    #[cfg(driver_bus)]
    let mut bus_tx_buf = [0u8; 16];
    #[cfg(driver_bus)]
    let mut bus_rx_buf = [0u8; 32];
    #[cfg(driver_bus)]
    let bus = async {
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
        #[cfg(any(
            driver_bus_wiring = "half_duplex_rx",
            driver_bus_wiring = "half_duplex_tx"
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
        match uart {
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

    // Thermistor sampling (adc.rs).
    let adc_task = adc::run(adc1, board::adc_pins!(p));

    // Eddy probe sampling (probe.rs), when the build has a probe bus.
    #[cfg(probe_bus)]
    let probe_task = probe::run(board::probe_parts!(p));
    #[cfg(not(probe_bus))]
    let probe_task = async {};

    join(join4(link_task, supervisor, bus, adc_task), probe_task).await;
}
