// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bullet firmware for STM32 boards: boot scaffold.
//!
//! Brings up the clocks from the board file, logs over defmt/RTT and blinks
//! the status LED at 1 Hz. USB, the protocol and motion come later.
#![no_std]
#![no_main]

use defmt::info;
use embassy_executor::Spawner;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::rcc::{Hse, HseMode, Pll, PllMul, PllPreDiv, PllRDiv, PllSource, Sysclk};
use embassy_stm32::time::Hertz;
use embassy_time::Timer;
use {bullet_fw_core as _, defmt_rtt as _, panic_probe as _};

mod board {
    include!(concat!(env!("OUT_DIR"), "/board.rs"));
}

/// 64 MHz SYSCLK from the PLL: source / M = 4 MHz, x32 = 128 MHz VCO, / 2.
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
    rcc
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = embassy_stm32::Config::default();
    config.rcc = rcc_config();
    let p = embassy_stm32::init(config);
    info!(
        "bullet-fw-stm32 {} on {} ({}), board hash {=u64:016x}",
        env!("CARGO_PKG_VERSION"),
        board::BOARD_ID,
        board::CHIP,
        board::BOARD_HASH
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

    let off = if board::STATUS_LED_ACTIVE_LOW {
        Level::High
    } else {
        Level::Low
    };
    let mut led = Output::new(board::status_led_pin!(p), off, Speed::Low);
    let mut n: u32 = 0;
    loop {
        led.toggle();
        Timer::after_millis(500).await;
        led.toggle();
        Timer::after_millis(500).await;
        n = n.wrapping_add(1);
        info!("alive {}", n);
    }
}
