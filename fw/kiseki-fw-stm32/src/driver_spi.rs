// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The SPI driver register bus (TMC5160; ksk-fu66, ksk-4jik): one job =
//! two 40-bit datagrams (`kiseki_fw_core::tmc_spi`), each with the
//! driver's chip select low, on the board's driver SPI bus (board.rs
//! `driver_spi_bus!`).
//!
//! The bus is a hardware SPI peripheral (embassy's blocking `Spi`, no DMA,
//! no interrupt) or the bit-banged master on plain GPIO pins
//! (`kiseki_fw_support::soft_spi::SoftSpi`, a board `spi-bus` written
//! `gpio sck= miso= mosi=`). Both implement `embedded_hal` 1.0 `SpiBus`,
//! and [`transact`] runs a job on either the same way: chip select, the
//! datagrams, chip select high for `CS_HIGH_NS` after each. Chip-independent:
//! only embassy-stm32 GPIO and SPI types, no registers.
//!
//! Mode 3, MSB first, at most 1 MHz on both (TMC5160 datasheet Rev. 1.17
//! p. 25: mode 3, at most 4 MHz on its internal clock): the peripheral at
//! exactly 1 MHz (its 64 MHz kernel clock / 64; asserted at build time
//! from embassy's divider choice, checked again at start-up, see
//! [`Bus::hardware`]); the bit-banged master with
//! a half period of at least 500 ns ([`CycleDelay`]: cycles of the core
//! clock, a lower bound whatever interrupts add). A job takes thread mode
//! for its two datagrams (about 0.1 ms in hardware, up to about 0.2 ms
//! bit-banged); it masks nothing, so the motion tick preempts it like any
//! thread-mode code and only stretches a clock phase. It never runs from
//! the motion interrupt: the jobs come from the one driver task
//! (`drivers.rs`), like the UART bus's and the lines'. The chip selects
//! are push-pull outputs held high from boot (`board::driver_cs!`: a
//! soldered driver's `cs=` or a socket module's comm pin, user decision
//! 2026-12-08).

use embassy_stm32::Peri;
use embassy_stm32::gpio::Pull;
#[cfg(not(driver_spi_hw))]
use embassy_stm32::gpio::{Input, Level, Output, Pin, Speed};
#[cfg(driver_spi_hw)]
use embassy_stm32::{
    mode::Blocking,
    spi::{self, MisoPin, MosiPin, SckPin, Spi},
    time::Hertz,
};
use kiseki_fw_core::tmc_spi;
#[cfg(not(driver_spi_hw))]
use kiseki_fw_support::soft_spi::SoftSpi;
use kiseki_fw_support::soft_spi::{self, DelayNs, OutputPin};
use kiseki_proto::DriverError;

/// Hardware SPI clock, Hz: requested, and the most the bus may run at.
#[cfg(driver_spi_hw)]
pub const SPI_HZ: u32 = 1_000_000;

/// The SCK embassy's divider gives on this chip's SPI kernel clock
/// (`chip::SPI_KERNEL_HZ`: per_ck = HSI 64 MHz on the H723, PCLK 64 MHz on
/// the G0B1): exactly [`SPI_HZ`]; at most it, or the build fails.
#[cfg(driver_spi_hw)]
const HW_SCK_HZ: u32 = match soft_spi::embassy_spi_hz(crate::chip::SPI_KERNEL_HZ, SPI_HZ) {
    Some(hz) => hz,
    None => panic!("driver SPI: kernel clock below SPI_HZ"),
};
#[cfg(driver_spi_hw)]
const _: () = assert!(
    HW_SCK_HZ <= SPI_HZ,
    "driver SPI: the hardware SCK would exceed SPI_HZ"
);

/// A busy wait of at least the requested time in core clock cycles.
pub struct CycleDelay;

impl DelayNs for CycleDelay {
    fn delay_ns(&mut self, ns: u32) {
        let mhz = crate::chip::SYSCLK_HZ / 1_000_000;
        let cycles = ns.saturating_mul(mhz).div_ceil(1_000).max(1);
        cortex_m::asm::delay(cycles);
    }
}

/// The driver SPI bus (one kind per image: `cfg(driver_spi_hw)` for a
/// hardware peripheral, else bit-banged).
pub enum Bus {
    /// A hardware SPI peripheral.
    #[cfg(driver_spi_hw)]
    Hardware(Spi<'static, Blocking, spi::mode::Master>),
    /// A hardware SPI peripheral whose clock came out above [`SPI_HZ`] at
    /// start-up (the kernel clock is not the one asserted at build time):
    /// out of service, every job fails (`DriverError::Bus`), so no SPI
    /// driver is ever configured and every such motor stays gated.
    #[cfg(driver_spi_hw)]
    Refused,
    /// Bit-banged on GPIO pins.
    #[cfg(not(driver_spi_hw))]
    Gpio(SoftSpi<Output<'static>, Output<'static>, Input<'static>, CycleDelay>),
}

impl Bus {
    /// The peripheral `p` on its pins, mode 3 at [`SPI_HZ`], MISO with
    /// the pin's pull-up (no chip driving it reads all ones: `NoReply`, as
    /// on the bit-banged bus). The clock the peripheral reports is checked
    /// against [`SPI_HZ`] (the build already asserts it from the kernel
    /// clock): above it, the bus is [`Bus::Refused`].
    #[cfg(driver_spi_hw)]
    pub fn hardware<T: spi::Instance>(
        p: Peri<'static, T>,
        sck: Peri<'static, impl SckPin<T>>,
        miso: Peri<'static, impl MisoPin<T>>,
        mosi: Peri<'static, impl MosiPin<T>>,
    ) -> Self {
        let mut c = spi::Config::default();
        c.mode = spi::MODE_3;
        c.frequency = Hertz(SPI_HZ);
        c.miso_pull = Pull::Up;
        let s = Spi::new_blocking(p, sck, mosi, miso, c);
        let hz = s.get_current_config().frequency.0;
        if hz > SPI_HZ || hz != HW_SCK_HZ {
            defmt::error!(
                "driver SPI: SCK {} Hz, expected {} (at most {}): bus out of service",
                hz,
                HW_SCK_HZ,
                SPI_HZ
            );
            return Bus::Refused;
        }
        Bus::Hardware(s)
    }

    /// Bit-banged on plain pins: SCK and MOSI push-pull (SCK high: idle in
    /// mode 3), MISO an input with pull-up (no chip reads all ones:
    /// `NoReply`).
    #[cfg(not(driver_spi_hw))]
    pub fn gpio(
        sck: Peri<'static, impl Pin>,
        miso: Peri<'static, impl Pin>,
        mosi: Peri<'static, impl Pin>,
    ) -> Self {
        let sck = Output::new(sck, Level::High, Speed::Medium);
        let mosi = Output::new(mosi, Level::Low, Speed::Medium);
        let miso = Input::new(miso, Pull::Up);
        Bus::Gpio(SoftSpi::new(
            sck,
            mosi,
            miso,
            CycleDelay,
            soft_spi::HALF_PERIOD_NS,
        ))
    }

    /// For the log.
    pub fn describe() -> &'static str {
        crate::board::DRIVER_SPI_BUS
    }
}

/// One job on the bus with `cs` as the chip select.
pub fn transact(
    bus: &mut Bus,
    cs: &mut impl OutputPin,
    op: tmc_spi::Op,
) -> Result<u32, DriverError> {
    let out = tmc_spi::plan(op)?;
    let mut d = CycleDelay;
    let back = match bus {
        #[cfg(driver_spi_hw)]
        Bus::Hardware(s) => soft_spi::datagrams(s, cs, &mut d, out),
        #[cfg(driver_spi_hw)]
        Bus::Refused => return Err(DriverError::Bus),
        #[cfg(not(driver_spi_hw))]
        Bus::Gpio(s) => soft_spi::datagrams(s, cs, &mut d, out),
    }
    .map_err(|_| DriverError::Bus)?;
    let [_, second] = back;
    tmc_spi::finish(op, &second).map(|r| r.value)
}
