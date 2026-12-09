// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build's accelerometer SPI bus as the shared accelerometer task's
//! `SpiDevice` (`KISEKI_ACCELEROMETER`, on the bus `KISEKI_SPI_BUS` names, `board::ACCEL_BUS`; the task and
//! its tests are `kiseki_fw_support::accel_task`).
//!
//! [`open`] builds the embassy-stm32 async SPI master once (DMA for both
//! directions, no SPI interrupt), mode 3 at the fastest clock the SPI's
//! divider makes at or below the chip's `SPI_HZ` (`board::AccelChip`,
//! 4 MHz for both chips; `kiseki_fw_support::accel_chip::spi_clock_at_most`):
//! STM32G0B1, the 64 MHz bus clock / 16 = 4 MHz; STM32F103, SPI2 on APB1
//! (DS5792 Rev 13, Table 20, p. 56; RM0008 Rev 21, section 7.3.8, SPI2EN,
//! p. 116) at 36 MHz / 16 = 2.25 MHz, on the 64 MHz fallback tree 32 MHz /
//! 8 = 4 MHz. Chip
//! select as a push-pull GPIO, high (idle) from the start. The DMA
//! channels are `board.rs`'s (`kiseki_fw_support::tables::accelerometer_render`).
//! On the F1 the pins' AFIO remap is embassy's (SPI2 has one pin set). [`Dev`] drives
//! chip select low for one transaction and high again when it ends, also
//! when the transaction future is dropped mid-flight (the task's timeout):
//! the guard's `Drop` releases it, and the next transfer starts from a
//! disabled peripheral (embassy's `transfer_inner` clears SPE and flushes
//! the receive FIFO before it starts).
//!
//! Only `TransferInPlace` is served (the task uses nothing else); any other
//! operation is refused with `ErrorKind::Other`, which the task treats as
//! a bus error.

use crate::board;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::spi::{self, Spi};
use embassy_stm32::time::Hertz;
use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::accel_task::spi::{ErrorKind, ErrorType, Operation, SpiDevice};

/// The SPI master and its chip-select line.
pub struct Dev {
    spi: Spi<'static, Async, spi::mode::Master>,
    cs: Output<'static>,
}

/// Chip select back high when dropped (end of the transaction, or the
/// transaction future dropped by a timeout).
struct Deselect<'a>(&'a mut Output<'static>);

impl Drop for Deselect<'_> {
    fn drop(&mut self) {
        self.0.set_high();
    }
}

impl ErrorType for Dev {
    type Error = ErrorKind;
}

impl SpiDevice for Dev {
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let Dev { spi, cs } = self;
        cs.set_low();
        let _cs = Deselect(cs);
        for op in ops.iter_mut() {
            match op {
                Operation::TransferInPlace(buf) => spi
                    .transfer_in_place(buf)
                    .await
                    .map_err(|_| ErrorKind::Other)?,
                _ => return Err(ErrorKind::Other),
            }
        }
        Ok(())
    }
}

/// Build the bus from `board::accel_parts!` (once, at task start).
pub fn open(p: board::AccelParts) -> Dev {
    let mut c = spi::Config::default();
    c.mode = spi::MODE_3;
    // The SPI's kernel clock (its APB clock), as embassy computes the
    // divider from it.
    let hz = kiseki_fw_support::accel_chip::spi_clock_at_most(
        embassy_stm32::rcc::frequency::<board::AccelSpi>().0,
        board::AccelChip::SPI_HZ,
    );
    defmt::info!("{}: SPI clock {=u32} Hz", board::AccelChip::NAME, hz);
    c.frequency = Hertz(hz);
    // CPOL = 1, CPHA = 1 (ADXL345 Rev. 0 p. 8; LIS2DW12 DS11811 Rev 9
    // p. 29), the constants the chip modules' tests check; the clock under
    // the chip's maximum.
    const _: () = assert!(
        board::AccelChip::SPI_CPOL_IDLE_HIGH
            && board::AccelChip::SPI_CPHA_SECOND_EDGE
            && board::AccelChip::SPI_HZ <= board::AccelChip::SPI_MAX_HZ
    );
    let cs = Output::new(p.cs, Level::High, Speed::VeryHigh);
    let spi = Spi::new(
        p.spi,
        p.sck,
        p.mosi,
        p.miso,
        p.tx,
        p.rx,
        board::AccelIrqs,
        c,
    );
    Dev { spi, cs }
}
