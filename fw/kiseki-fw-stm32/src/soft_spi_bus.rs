// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The accelerometer's SPI bus bit-banged on GPIO pins
//! (`cfg(accel_spi_gpio)`: a board `spi-bus` written `peripheral="none"`,
//! for pins no SPI peripheral has), in place of `spi_bus.rs`. The master
//! and the device are `kiseki_fw_support::soft_spi`'s, host-tested; this
//! file only opens the pins and waits.
//!
//! No DMA, no interrupt: the core clocks every bit in thread mode, and
//! other tasks run between transactions. SCK runs at the chip's `SPI_HZ`
//! at most (4 MHz, half a period of 125 ns: over the LIS2DW12's 50 ns
//! output delay, DS11811 Rev 9 p. 9, and the ADXL345's 95 ns, Rev. 0 p. 8),
//! and in practice slower: the busy wait runs a loop iteration of 3 to 5
//! cycles per cycle asked (`load_cell.rs`). `fw/README.md`
//! "Accelerometer" has the CPU cost.

use crate::board;
use crate::hal::cycles;
use embassy_stm32::gpio::{Input, Level, Output, Pull, Speed};
use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::soft_spi::{DelayNs, SoftSpi, SoftSpiDevice, half_period_ns};

/// Half an SCK period, ns.
const HALF_NS: u32 = half_period_ns(board::AccelChip::SPI_HZ);
const HALF_CYCLES: u32 = cycles(HALF_NS);

// The master is mode 3 only, and no faster than the chip allows.
const _: () = assert!(
    board::AccelChip::SPI_CPOL_IDLE_HIGH
        && board::AccelChip::SPI_CPHA_SECOND_EDGE
        && board::AccelChip::SPI_HZ <= board::AccelChip::SPI_MAX_HZ
);

/// A busy wait of at least the time asked. The bus asks for [`HALF_NS`]
/// twice a bit: its cycles are a constant, not a division each time.
pub struct Wait;

impl DelayNs for Wait {
    fn delay_ns(&mut self, ns: u32) {
        cortex_m::asm::delay(if ns == HALF_NS {
            HALF_CYCLES
        } else {
            cycles(ns)
        });
    }
}

/// The accelerometer's SPI device.
pub type Dev =
    SoftSpiDevice<Output<'static>, Output<'static>, Input<'static>, Output<'static>, Wait>;

/// Open the pins of `board::accel_parts!` (once, at task start): chip
/// select and SCK high (idle in mode 3), MISO with its pull-up (no chip
/// reads all ones: `NoChip`).
pub fn open(p: board::AccelParts) -> Dev {
    let cs = Output::new(p.cs, Level::High, Speed::Medium);
    let sck = Output::new(p.sck, Level::High, Speed::Medium);
    let mosi = Output::new(p.mosi, Level::Low, Speed::Medium);
    let miso = Input::new(p.miso, Pull::Up);
    SoftSpiDevice::new(SoftSpi::new(sck, mosi, miso, Wait, HALF_NS), cs)
}
