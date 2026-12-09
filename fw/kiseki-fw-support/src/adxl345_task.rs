// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The ADXL345 sampling task: the shared accelerometer task
//! ([`crate::accel_task`]) with the ADXL345's chip description
//! ([`crate::adxl345::Adxl345`]). What the task does for this chip
//! (`docs/resonance-measurement-proposal.md` "As built: slice 5"):
//!
//! * at start: standby (POWER_CTL 0);
//! * a configuration job: DEVID (0xE5), then standby, interrupt outputs
//!   off, BW_RATE, DATA_FORMAT and the FIFO in bypass, then BW_RATE and
//!   DATA_FORMAT read back; the chip stays in standby;
//! * a stream start: the configuration again, stream mode, measurement
//!   mode, then INT_ENABLE, BW_RATE, DATA_FORMAT, FIFO_CTL and POWER_CTL
//!   read back; polls of FIFO_STATUS and every entry it counts; a count of
//!   32 or more reports `Overflow`; at least 5 µs (Rev. 0 p. 13) between an
//!   entry read and the next FIFO or FIFO_STATUS read;
//! * a stall check: DEVID, then POWER_CTL and BW_RATE (a chip back in its
//!   reset state: standby, 100 Hz, is `NotConfigured`).
//!
//! Its tests (`adxl345_task_tests`) run the shared task against a
//! register-level ADXL345.

pub use crate::accel_task::{
    AccelLink, IDLE_POLL_US, Run, STALL_ENTRIES, STALL_POLLS, TRANSFER_TIMEOUT_US, next_poll, spi,
};

use crate::adxl345::Adxl345;
use embedded_hal_async::spi::SpiDevice;

/// The ADXL345 sampling task (never returns).
pub async fn run<S: SpiDevice, L: AccelLink>(spi: &mut S, link: &mut L) -> ! {
    crate::accel_task::run::<Adxl345, S, L>(spi, link).await
}

// What the tests take from here (`use super::*`).
#[cfg(test)]
use {
    crate::adxl345 as chip,
    embassy_time::{Duration, Instant, Timer},
    embedded_hal_async::spi::Operation,
    kiseki_proto::{
        AccelChipId, AccelConfig, AccelConfigResult, AccelError, AccelRate, AccelStatus,
        adxl345 as dev,
    },
};

#[cfg(test)]
#[path = "adxl345_task_tests.rs"]
mod tests;
