// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build's I2C bus as a device-driver-facing type (`KISEKI_PROBE`,
//! `board::PROBE_BUS`; generic logic and its tests are in
//! `kiseki_fw_support::i2c`).
//!
//! [`Bus`] owns the hardware setup (embassy-stm32 async driver, DMA +
//! interrupts, the build's clock and pull-ups: `board::PROBE_BUILT.mode`,
//! 400 kHz without internal pull-ups unless `KISEKI_PROBE_KHZ` /
//! `KISEKI_PROBE_PULLUPS` say otherwise) and offers the 16-bit register read and write a
//! chip driver borrows. Every await on the bus is one of those two calls,
//! each wrapped in `embassy_time::with_timeout` of
//! `bus::transaction_timeout_us` of the build's clock, so an async DMA wait that never completes is
//! cut off too; embassy's `Config::timeout` (same value) bounds its own
//! busy waits on BUSY/START inside a transfer. A timed-out transfer is a
//! failure like any other ([`Failed`]); the owner then drops the [`Bus`],
//! clears the lines ([`clear_bus`]) and builds it again.

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::gpio::{Flex, Pull, Speed};
use embassy_stm32::i2c::{self, I2c};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::{DMA1_CH1, DMA1_CH2};
use embassy_stm32::time::Hertz;
use embassy_time::{Duration, with_timeout};
use kiseki_fw_support::i2c as bus;

/// A bus transfer failed (`nack`: no acknowledge).
pub struct Failed {
    pub nack: bool,
}

impl From<i2c::Error> for Failed {
    fn from(e: i2c::Error) -> Self {
        Self {
            nack: matches!(e, i2c::Error::Nack),
        }
    }
}

/// (I2C, SCL, SDA, TX DMA, RX DMA), from `board::probe_parts!`.
pub type Parts = (
    Peri<'static, board::ProbeI2c>,
    Peri<'static, board::ProbeScl>,
    Peri<'static, board::ProbeSda>,
    Peri<'static, DMA1_CH1>,
    Peri<'static, DMA1_CH2>,
);

/// The build's bus clock, kHz.
const KHZ: u16 = board::PROBE_BUILT.mode.khz;

fn deadline() -> Duration {
    Duration::from_micros(u64::from(bus::transaction_timeout_us(KHZ)))
}

/// The hardware bus, master mode.
pub struct Bus<'a>(I2c<'a, Async, i2c::Master>);

impl<'a> Bus<'a> {
    /// Set the peripheral up at the build's clock, with the MCU's
    /// internal pull-ups on SCL and SDA when the build asks for them
    /// (about 40 kOhm, DS13560 Rev 6 p. 93: only for a slow bus whose
    /// boards have none, `docs/eddy-probe.md` "Firmware").
    pub fn new(
        periph: Peri<'a, board::ProbeI2c>,
        scl: Peri<'a, board::ProbeScl>,
        sda: Peri<'a, board::ProbeSda>,
        tx: Peri<'a, DMA1_CH1>,
        rx: Peri<'a, DMA1_CH2>,
    ) -> Self {
        let mut c = i2c::Config::default();
        c.frequency = Hertz(u32::from(KHZ) * 1_000);
        c.timeout = deadline();
        c.scl_pullup = board::PROBE_BUILT.mode.internal_pull_ups;
        c.sda_pullup = board::PROBE_BUILT.mode.internal_pull_ups;
        Self(I2c::new(periph, scl, sda, tx, rx, board::ProbeIrqs, c))
    }

    /// Read register `r` of the device at `addr` (16 bits, MSB first).
    pub async fn read16(&mut self, addr: u8, r: u8) -> Result<u16, Failed> {
        let mut b = [0u8; 2];
        with_timeout(deadline(), self.0.write_read(addr, &[r], &mut b))
            .await
            .map_err(|_| Failed { nack: false })??;
        Ok(bus::read_value(b))
    }

    /// Write register `r` of the device at `addr` (16 bits, MSB first).
    pub async fn write16(&mut self, addr: u8, r: u8, v: u16) -> Result<(), Failed> {
        with_timeout(deadline(), self.0.write(addr, &bus::write_frame(r, v)))
            .await
            .map_err(|_| Failed { nack: false })??;
        Ok(())
    }
}

/// GPIO view of the two lines for `bus::recover`.
struct Lines<'a> {
    scl: Flex<'a>,
    sda: Flex<'a>,
}

impl bus::OpenDrainPair for Lines<'_> {
    fn scl(&mut self, release: bool) {
        if release {
            self.scl.set_high();
        } else {
            self.scl.set_low();
        }
    }
    fn sda(&mut self, release: bool) {
        if release {
            self.sda.set_high();
        } else {
            self.sda.set_low();
        }
    }
    fn scl_high(&self) -> bool {
        self.scl.is_high()
    }
    fn sda_high(&self) -> bool {
        self.sda.is_high()
    }
    fn half_bit(&mut self) {
        // >= 5 µs at 64 MHz (interrupts only lengthen it).
        cortex_m::asm::delay(330);
    }
}

/// Clear a stuck bus with GPIO (up to 9 SCL clocks until SDA is released,
/// then a STOP, ~110 µs of busy wait). The peripheral must not be built.
pub fn clear_bus(scl: Peri<'_, board::ProbeScl>, sda: Peri<'_, board::ProbeSda>) -> bus::Recovery {
    let mut l = Lines {
        scl: Flex::new(scl),
        sda: Flex::new(sda),
    };
    // Open drain, released, with the weak internal pull-up in parallel
    // with the bus's own.
    l.scl.set_high();
    l.sda.set_high();
    l.scl.set_as_input_output_pull(Speed::Low, Pull::Up);
    l.sda.set_as_input_output_pull(Speed::Low, Pull::Up);
    bus::recover(&mut l)
}
