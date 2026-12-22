// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `/dev/spidevB.C` as the sampling task's SPI device. The kernel's
//! chip-select C is low for one transfer.

use kiseki_fw_support::accel_chip::AccelChip;
use kiseki_fw_support::accel_task::spi::{ErrorKind, ErrorType, Operation, SpiDevice};
use spidev::{SpiModeFlags, Spidev, SpidevOptions, SpidevTransfer};
use std::path::Path;

/// An open spidev node, set up for one chip.
pub struct SpidevDevice(Spidev);

impl SpidevDevice {
    /// Open `path` for chip `C`: its mode, its clock (the kernel's driver
    /// picks the fastest it has at or below it), 8-bit words.
    pub fn open<C: AccelChip>(path: &Path) -> std::io::Result<Self> {
        let mut d = Spidev::open(path)?;
        let mut mode = SpiModeFlags::empty();
        mode.set(SpiModeFlags::SPI_CPOL, C::SPI_CPOL_IDLE_HIGH);
        mode.set(SpiModeFlags::SPI_CPHA, C::SPI_CPHA_SECOND_EDGE);
        d.configure(
            &SpidevOptions::new()
                .bits_per_word(8)
                .max_speed_hz(C::SPI_HZ)
                .lsb_first(false)
                .mode(mode)
                .build(),
        )?;
        Ok(Self(d))
    }
}

impl ErrorType for SpidevDevice {
    type Error = ErrorKind;
}

impl SpiDevice for SpidevDevice {
    /// One in-place transfer, the only transaction the sampling task makes
    /// ([`ErrorKind::Other`] for any other). Blocks the calling thread.
    async fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), ErrorKind> {
        let [Operation::TransferInPlace(buf)] = ops else {
            return Err(ErrorKind::Other);
        };
        let tx = buf.to_vec();
        self.0
            .transfer(&mut SpidevTransfer::read_write(&tx, buf))
            .map_err(|_| ErrorKind::Other)
    }
}
