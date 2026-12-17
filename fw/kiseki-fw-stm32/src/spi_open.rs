// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A declared SPI bus that nothing in this image drives: opened (clocked,
//! configured, its pins taken) all the same, as the declaration asks (user
//! decision 2026-12-08; board.rs `open_spi_bus!`). Nothing is ever
//! transferred and no chip select is driven. The drivers are forgotten, not
//! dropped (dropping one releases its pins and clock).

use embassy_stm32::Peri;
use embassy_stm32::gpio::{Input, Level, Output, Pin, Pull, Speed};
use embassy_stm32::spi::{self, MisoPin, MosiPin, SckPin, Spi};

/// The peripheral on its pins, embassy's default settings (mode 0, 1 MHz).
#[cfg(not(chip_family = "f1"))]
#[allow(dead_code)] // one of the two per image
pub fn hardware<T: spi::Instance>(
    p: Peri<'static, T>,
    sck: Peri<'static, impl SckPin<T>>,
    miso: Peri<'static, impl MisoPin<T>>,
    mosi: Peri<'static, impl MosiPin<T>>,
) {
    core::mem::forget(Spi::new_blocking(
        p,
        sck,
        mosi,
        miso,
        spi::Config::default(),
    ));
}

/// [`hardware`] on the STM32F103: embassy-stm32's F1 pin traits carry the
/// AFIO remap as a second type parameter `A`, one for all three pins, so a
/// set that mixes remap settings does not compile (build.rs refuses it
/// first, `kiseki_fw_support::tables::STM32F103_SPI`). The driver writes
/// the remap (SPI1_REMAP) when it takes the pins.
#[cfg(chip_family = "f1")]
#[allow(dead_code)] // one of the two per image
pub fn hardware<T: spi::Instance, A>(
    p: Peri<'static, T>,
    sck: Peri<'static, impl SckPin<T, A>>,
    miso: Peri<'static, impl MisoPin<T, A>>,
    mosi: Peri<'static, impl MosiPin<T, A>>,
) {
    core::mem::forget(Spi::new_blocking(
        p,
        sck,
        mosi,
        miso,
        spi::Config::default(),
    ));
}

/// A bit-banged bus (`peripheral="none"`): SCK and MOSI outputs low, MISO an input with pull-up.
#[allow(dead_code)]
pub fn gpio(
    sck: Peri<'static, impl Pin>,
    miso: Peri<'static, impl Pin>,
    mosi: Peri<'static, impl Pin>,
) {
    core::mem::forget(Output::new(sck, Level::Low, Speed::Low));
    core::mem::forget(Output::new(mosi, Level::Low, Speed::Low));
    core::mem::forget(Input::new(miso, Pull::Up));
}
