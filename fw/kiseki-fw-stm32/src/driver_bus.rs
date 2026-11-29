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
//! Concurrency: this is an Embassy task in thread mode. It takes a job from
//! the device (`Device::take_driver_job`, a few microseconds under the
//! device lock), runs the UART I/O **without** the lock, then hands the
//! result back (`Device::finish_driver_job`, under the lock), which sends
//! the reply. The motion interrupt is never blocked by the bus. The UART's
//! own interrupt is masked while the device lock is held (critical
//! section); a motion tick costs well under one byte time (87 us at 115200),
//! so the RX register does not overrun; if it did, the transaction fails
//! with `Bus` and the host retries.

use crate::motion;
use crate::outbox::ChannelOutbox;
use defmt::{debug, info};
use embassy_stm32::usart::BufferedUart;
use embassy_time::{Duration, Instant, Timer, with_deadline};
use embedded_io_async::{Read, ReadReady, Write};
use kiseki_fw_core::tmc_uart;
use kiseki_proto::DriverError;

/// Bus baud rate. PROPOSED: well inside the datasheet range, with margin
/// for the RC of the series resistors and the line; hardware test queue.
pub const BAUD: u32 = 115_200;

/// How often the task looks for a job while idle. A request then waits at
/// most this long before its datagram starts.
const POLL: Duration = Duration::from_micros(500);

/// Without a working UART: answer every driver request with `Bus`, so the
/// host sees an error instead of `Busy` forever.
pub async fn run_failed() -> ! {
    loop {
        if let Some(Some(_)) =
            motion::with_link_at(crate::sites::Site::DriverBus, |l| l.ctx.take_driver_job())
        {
            // A session end cancelled the job: finishing it is then a no-op.
            let _ = crate::outbox::wait_room(&motion::TX).await;
            motion::with_link_at(crate::sites::Site::DriverBus, |l| {
                let mut out = ChannelOutbox::new(&motion::TX);
                l.ctx
                    .finish_driver_job(&l.hal, Err(DriverError::Bus), &mut out);
            });
        }
        Timer::after(POLL).await;
    }
}

/// Run the bus forever.
pub async fn run(mut uart: BufferedUart<'_>) -> ! {
    info!("driver bus {} at {} baud", crate::board::DRIVER_BUS, BAUD);
    loop {
        let Some(job) =
            motion::with_link_at(crate::sites::Site::DriverBus, |l| l.ctx.take_driver_job())
                .flatten()
        else {
            Timer::after(POLL).await;
            continue;
        };
        let r = transact(&mut uart, job.driver.address, job.op()).await;
        if let Err(e) = r {
            debug!("driver bus: motor {} reg {:#x}: {}", job.motor, job.reg, &e);
        }
        // A session end cancelled the job: finishing it is then a no-op.
        let _ = crate::outbox::wait_room(&motion::TX).await;
        motion::with_link_at(crate::sites::Site::DriverBus, |l| {
            let mut out = ChannelOutbox::new(&motion::TX);
            l.ctx.finish_driver_job(&l.hal, r, &mut out);
        });
    }
}

/// One datagram, its echo and (for a read) the reply.
async fn transact(
    uart: &mut BufferedUart<'_>,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    let d = tmc_uart::build(address, op)?;
    let sent = d.bytes();
    // Idle line for the recovery time, then discard whatever arrived
    // (late replies, noise) so the echo starts at our first byte.
    Timer::after_micros(u64::from(tmc_uart::bits_to_us(
        tmc_uart::RECOVERY_BITS,
        BAUD,
    )))
    .await;
    // Bounded: the RX buffer is 32 bytes, so 4 reads of 16 empty it; a
    // line that keeps chattering fails the echo check below instead.
    let mut junk = [0u8; 16];
    for _ in 0..4 {
        if !uart.read_ready().unwrap_or(false) || uart.read(&mut junk).await.is_err() {
            break;
        }
    }
    let (reply_len, timeout_us) = match op {
        tmc_uart::Op::Read { .. } => (tmc_uart::REPLY_LEN, tmc_uart::read_timeout_us(BAUD)),
        tmc_uart::Op::Write { .. } => (0, tmc_uart::write_timeout_us(BAUD)),
    };
    let deadline = Instant::now() + Duration::from_micros(u64::from(timeout_us));
    uart.write_all(sent).await.map_err(|_| DriverError::Bus)?;
    let mut buf = [0u8; tmc_uart::WRITE_LEN + tmc_uart::REPLY_LEN];
    let want = sent.len().saturating_add(reply_len).min(buf.len());
    let mut got = 0usize;
    while got < want {
        let Some(dst) = buf.get_mut(got..want) else {
            break;
        };
        match with_deadline(deadline, uart.read(dst)).await {
            Ok(Ok(n)) => got = got.saturating_add(n),
            Ok(Err(_)) => return Err(DriverError::Bus),
            Err(_) => break,
        }
    }
    let echo = buf.get(..got.min(sent.len())).unwrap_or(&[]);
    tmc_uart::check_echo(sent, echo)?;
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => {
            if got < want {
                return Err(DriverError::NoReply);
            }
            let reply: [u8; tmc_uart::REPLY_LEN] = buf
                .get(sent.len()..want)
                .and_then(|r| r.try_into().ok())
                .ok_or(DriverError::NoReply)?;
            tmc_uart::parse_reply(reg, &reply)
        }
    }
}
