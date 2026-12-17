// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The TMC2209 single-wire UART bus (`uart-bus` with mode
//! `"single-wire-resistor"` in the board file).
//!
//! Electrical: the MCU's TX joins the drivers' shared PDN_UART line through
//! a resistor (SKR Mini E3 V3.0: 100R + 1K), RX taps the line (100R). This
//! is the datasheet's figure 4.1 (TMC2209 datasheet Rev. 1.08, p. 20). So
//! the USART runs in ordinary full-duplex mode: TX idles high through the
//! resistor, a replying driver overrides it, and RX receives **every byte we
//! transmit** as well as the reply ("all transmitted data also is received
//! by the RXD input", section 4.4, p. 21). Each transaction therefore reads
//! back its own bytes first and compares them ([`tmc_uart::check_echo`]):
//! a missing or wrong echo is a wiring fault or a collision (`BadEcho`).
//!
//! Timing (chapter 4, pp. 18-19): 8N1 at [`BAUD`] (datasheet range 9000 ..
//! fCLK/16 = 750 kBaud at 12 MHz); bytes of one datagram go out back to
//! back from the interrupt-driven TX buffer (a pause above 63 bit times
//! would reset the driver's receiver); before each datagram the line is
//! left idle for [`tmc_uart::RECOVERY_BITS`] bit times, the recovery time
//! the datasheet requires after an error, so a failed transaction never
//! spoils the next. The reply comes SENDDELAY after the request (8 to 120
//! bit times); [`tmc_uart::read_timeout_us`] covers the longest.
//!
//! The datagram exchange itself is shared with the RP2040
//! (`kiseki_fw_core::tmc_uart_bus::transact`, generic over `embedded-io-async`).
//!
//! Concurrency: the one driver task (`drivers.rs`) takes a job from fw-core
//! (`LinkCtx::take_driver_job`, a few microseconds under the link lock),
//! runs [`transact`] **without** the lock, then hands the result back
//! (`LinkCtx::finish_driver_job`, under the lock), which sends the reply.
//! The motion interrupt is never blocked by the bus. The UART's
//! own interrupt is masked while the device lock is held (critical
//! section); a motion tick costs well under one byte time (87 us at 115200),
//! so the RX register does not overrun; if it did, the transaction fails
//! with `Bus` and the host retries.

use embassy_stm32::usart::BufferedUart;
use kiseki_fw_core::{tmc_uart, tmc_uart_bus};
use kiseki_proto::DriverError;

/// Bus baud rate. PROPOSED: well inside the datasheet range, with margin
/// for the RC of the series resistors and the line; hardware test queue.
pub const BAUD: u32 = 115_200;

/// One datagram, its echo and (for a read) the reply.
/// Not an `async fn`: the shared future is returned as it is, so the
/// driver task's state is the transaction's alone.
pub fn transact<'a>(
    uart: &'a mut BufferedUart<'_>,
    address: u8,
    op: tmc_uart::Op,
) -> impl core::future::Future<Output = Result<u32, DriverError>> + 'a {
    tmc_uart_bus::transact::<_, BAUD>(uart, address, op)
}
