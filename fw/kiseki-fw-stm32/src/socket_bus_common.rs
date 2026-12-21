// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the driver-line modules share (the image's `socket_bus*.rs`): the
//! transaction logic that is the same on every chip. The register
//! choreography (timers, DMA programming, the release order) stays in the
//! chip's module with its reference-manual citations; here are the baud
//! rate and transmit capacity, the timer-tick conversion, the transmit
//! buffer fill, the two bounded waits, and the capture decode. The waits
//! end on the count, not the clock: a preemption between the count read
//! and the time read must not fail a transfer that finished during it, so
//! on a timeout the count is read once more and decides.

use crate::hal::{TICK_HZ, TickTimer};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_time::{Duration, Timer};
use kiseki_fw_core::tmc_uart;
use kiseki_fw_support::sw_uart::{self, Timing};
use kiseki_proto::DriverError;

/// Line baud rate, every line and chip, as on the board driver bus
/// (`driver_bus::BAUD`). PROPOSED: the board bus's 115200 (datasheet
/// range 9000 .. fCLK/16, p. 18); hardware test queue.
pub const BAUD: u32 = 115_200;

/// Transmit words: the longest datagram (a write), with the recovery idle
/// and the trailing level ([`sw_uart::tx_len`]).
pub const TX_CAP: usize = sw_uart::tx_len(tmc_uart::WRITE_LEN);

/// A reply's length for `op`: a read waits for one, a write gets none.
pub fn reply_len(op: tmc_uart::Op) -> usize {
    match op {
        tmc_uart::Op::Read { .. } => tmc_uart::REPLY_LEN,
        tmc_uart::Op::Write { .. } => 0,
    }
}

/// Timer-clock ticks at `clk` Hz to device ticks (rounded up).
pub fn device_ticks(clk: u32, ticks: u32) -> u32 {
    let clk = u64::from(clk.max(1));
    let d = (u64::from(ticks) * u64::from(TICK_HZ)).div_ceil(clk);
    u32::try_from(d).unwrap_or(u32::MAX)
}

/// Fill `buf` with the datagram's BSRR words, one per transmit level (set
/// = high, reset = low: an atomic write that touches only pin `n`), and
/// `hold` more high words on a driven line. Returns the word count
/// ([`sw_uart::tx_len_held`]); words past `buf` are not written (the
/// caller checks the count against its capacity).
pub fn fill_tx(buf: &[AtomicU32], n: u8, tx: &[u8], hold: u32) -> usize {
    let (set, reset) = (1u32 << n, 1u32 << (n + 16));
    let mut k = 0usize;
    sw_uart::tx_levels_held(tx, hold, |high| {
        if let Some(w) = buf.get(k) {
            w.store(if high { set } else { reset }, Ordering::Relaxed);
        }
        k = k.saturating_add(1);
    })
}

/// Busy-wait (interrupts enabled) until the transmit count is at most
/// `last` words, bounded at `limit` device ticks from `t0`. True: sent.
pub fn tx_wait(t0: u32, limit: u32, last: u16, left: impl Fn() -> u16) -> bool {
    loop {
        if left() <= last {
            return true;
        }
        if TickTimer::now_raw().wrapping_sub(t0) > limit {
            break;
        }
    }
    // The timeout ran out, but a preemption between the count read and
    // the time read may have hidden the end: the count decides.
    left() <= last
}

/// Wait for the capture (count 0) without blocking the executor: sleep
/// until `total` device ticks after `t0`, then poll, yielding, bounded at
/// twice `total`. True: the capture is complete.
pub async fn capture_wait(t0: u32, total: u32, left: impl Fn() -> u16) -> bool {
    let elapsed = TickTimer::now_raw().wrapping_sub(t0);
    let rest_us = u64::from(total.saturating_sub(elapsed)) * 1_000_000 / u64::from(TICK_HZ);
    Timer::after(Duration::from_micros(rest_us)).await;
    loop {
        if left() == 0 {
            return true;
        }
        if TickTimer::now_raw().wrapping_sub(t0) > total.saturating_mul(2) {
            // As in `tx_wait`: the count decides after a timeout.
            return left() == 0;
        }
        embassy_futures::yield_now().await;
    }
}

/// Decode a 16-per-bit capture (one sample per `t.sample` timer ticks)
/// and answer the job: the echo check and, for a read, the reply.
/// `released_at` is the release time of a driven line
/// ([`sw_uart::decode_released`], the F4); `None` decodes a line released
/// right after the request ([`sw_uart::decode`]). The F103CB's one-per-bit
/// resync capture has its own decoder (`sw_uart::resync`), so an F103CB
/// image (the low-density `socket_bus_f1.rs`) never calls this.
#[cfg_attr(
    all(
        chip_family = "f1",
        not(any(feature = "stm32f103re", feature = "stm32f103ve"))
    ),
    allow(dead_code)
)]
pub fn decode_capture(
    t: &Timing,
    samples: usize,
    levels: impl Iterator<Item = bool>,
    released_at: Option<u32>,
    tx: &[u8],
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    let (first, edges) = sw_uart::sample_edges(levels, t.sample);
    let end = t
        .sample
        .saturating_mul(u32::try_from(samples).unwrap_or(u32::MAX));
    let mut reply = [0u8; tmc_uart::REPLY_LEN];
    let rx: &mut [u8] = match op {
        tmc_uart::Op::Read { .. } => &mut reply,
        tmc_uart::Op::Write { .. } => &mut [],
    };
    match released_at {
        None => sw_uart::decode(t, 0, end, first, edges, tx, rx)?,
        Some(at) => sw_uart::decode_released(t, 0, end, first, edges, tx, rx, at)?,
    }
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => tmc_uart::parse_reply(reg, &reply),
    }
}
