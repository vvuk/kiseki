// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Single-wire UART for a driver module socket's dedicated line (BTT
//! Octopus H723, Manta M8P V2.0: `comm-pin` per socket, the module's
//! PDN_UART), timed by hardware: the host-testable half.
//!
//! Most comm pins have no U(S)ART and no timer channel, and EXTI edges
//! cannot be timestamped without an interrupt (`docs/tmc2209.md` "Socket
//! lines"), so the firmware moves the line with two timer-paced DMA
//! streams and no CPU timing at all (`fw/kiseki-fw-stm32/src/socket_bus.rs`):
//!
//! * **transmit**: one GPIO BSRR word per bit time ([`tx_levels`]): the
//!   recovery idle, the frames and one trailing high level whose transfer
//!   marks the end of the last stop bit;
//! * **receive**: the port's input register sampled [`OVERSAMPLE`] times
//!   per bit for the whole transaction, our own transmission included
//!   (the echo check), into a buffer; afterwards [`sample_edges`] turns
//!   the samples into edge times and [`decode`] turns those into bytes or
//!   an error.
//!
//! Both timers run from one kernel clock and start together, so the
//! decoder works in that clock's ticks ([`Timing`]). It re-synchronises on
//! every start edge and samples each bit at its nominal centre from it,
//! exactly as the masked bit-banged receiver it replaces did; the same
//! checks apply (start bit still low at its centre, stop bit high, reply
//! inside its window, every transmitted byte read back unchanged), and the
//! codec's CRC and field checks come on top in the firmware. A corrupted
//! read is an error, never data.
//!
//! The device does not retry; the host may (as on the board driver bus).
//!
//! The STM32F103 builds a variant with one timer at the bit rate and the
//! hardware re-synchronising on the line's falling edges: [`resync`].

use kiseki_proto::DriverError;

pub mod resync;

/// Idle (driven high) before a datagram: the datasheet's recovery time
/// after an error, so a failed transaction never spoils the next (TMC2209
/// datasheet Rev. 1.09 section 4.2, p. 18).
pub const RECOVERY_BITS: u32 = 12;

/// How long after our last stop bit the reply's start bit may come. The
/// TMC2209 replies SENDDELAY after the request (SLAVECONF: 0..1 = 8, 2..3 =
/// 3 x 8 bit times, p. 24); the host sets 2 (24 bit times). 40 covers
/// SENDDELAY <= 3 with 16 bit times of margin.
pub const REPLY_START_BITS: u32 = 40;

/// Longest pause between bytes (from the stop-bit sample to the next start
/// edge). The chip sends the reply's bytes back to back (the next start
/// edge is half a bit after the sample), and so does our transmit DMA;
/// this bounds a broken reply.
pub const BYTE_GAP_BITS: u32 = 4;

/// Receive samples per bit time (nominal; the sample period is rounded to
/// whole timer ticks, [`Timing::for_clock`]).
pub const OVERSAMPLE: u32 = 16;

/// Slack for the first transmitted start edge, in bit times: it comes
/// after the recovery idle plus one timer period (the first DMA request
/// is the first update event after the timer starts); the two timers start
/// a few CPU cycles apart.
pub const LEAD_BITS: u32 = 2;

/// Line timing in ticks of the timers' kernel clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Transmit bit period (the transmit timer's period).
    pub bit: u32,
    /// Receive sample period (the sampling timer's period).
    pub sample: u32,
}

impl Timing {
    /// Periods for `baud` from a timer kernel clock of `clk_hz`, each
    /// rounded to the nearest tick. `None` when they would not fit a 16-bit
    /// basic timer, or the sample period would be under 2 ticks or far
    /// from [`OVERSAMPLE`] samples per bit (more than one sample off).
    pub const fn for_clock(clk_hz: u32, baud: u32) -> Option<Self> {
        if baud == 0 {
            return None;
        }
        // u32 inputs: none of these overflow a u64; the divisors are >= 1.
        let clk = clk_hz as u64;
        let b = baud as u64;
        let Some(bit) = clk.saturating_add(b / 2).checked_div(b) else {
            return None;
        };
        let per = b.saturating_mul(OVERSAMPLE as u64);
        let Some(sample) = clk.saturating_add(per / 2).checked_div(per) else {
            return None;
        };
        if bit > 65_536 || sample < 2 || sample > 65_536 {
            return None;
        }
        // bit / sample within OVERSAMPLE +- 1.
        let lo = sample.saturating_mul((OVERSAMPLE as u64).saturating_sub(1));
        let hi = sample.saturating_mul((OVERSAMPLE as u64).saturating_add(1));
        if bit < lo || bit > hi {
            return None;
        }
        Some(Self {
            bit: bit as u32,
            sample: sample as u32,
        })
    }

    /// Ticks for `half` half-bit times, rounded to the nearest tick.
    pub const fn half_bits(&self, half: u32) -> u32 {
        let t = (half as u64)
            .saturating_mul(self.bit as u64)
            .saturating_add(1)
            / 2;
        if t > u32::MAX as u64 {
            u32::MAX
        } else {
            t as u32
        }
    }

    /// Ticks for `bits` bit times.
    pub const fn bits(&self, bits: u32) -> u32 {
        self.half_bits(bits.saturating_mul(2))
    }
}

/// Transmit levels (one per bit time) for a datagram of `n` bytes:
/// [`RECOVERY_BITS`] of idle, `10 n` frame bits and one trailing high.
pub const fn tx_len(n: usize) -> usize {
    (RECOVERY_BITS as usize)
        .saturating_add(n.saturating_mul(10))
        .saturating_add(1)
}

/// Calls `put` with each transmit level in order (`true` = high), as
/// [`tx_len`] counts them: the recovery idle, each byte as 8N1 (start bit
/// 0, data LSB first, stop bit 1), then the trailing high. The DMA writes
/// level `k` at the `k + 1`-th timer update, so the trailing one lands
/// exactly at the end of the last stop bit and the stream's count reaching
/// 0 means the datagram is out. Returns the count.
pub fn tx_levels(tx: &[u8], mut put: impl FnMut(bool)) -> usize {
    let mut n = 0usize;
    for _ in 0..RECOVERY_BITS {
        put(true);
        n = n.saturating_add(1);
    }
    for &b in tx {
        let frame: u16 = 0x200 | (u16::from(b) << 1);
        for i in 0u32..10 {
            put(frame.wrapping_shr(i) & 1 != 0);
            n = n.saturating_add(1);
        }
    }
    put(true);
    n.saturating_add(1)
}

/// Ticks from the timers' start until the transmit stream has written its
/// last level (`tx_len(n)` updates).
pub const fn tx_ticks(t: &Timing, n: usize) -> u32 {
    let len = tx_len(n);
    let len = if len > u32::MAX as usize {
        u32::MAX
    } else {
        len as u32
    };
    t.bit.saturating_mul(len)
}

/// Bit times the capture must cover for `tx_n` bytes sent and `rx_n`
/// bytes expected: the transmission, then the reply window and every reply
/// byte at its longest gap (a write: one bit after the trailing level).
pub const fn capture_bits(tx_n: usize, rx_n: usize) -> u32 {
    let tx = tx_len(tx_n);
    let tx = if tx > u32::MAX as usize {
        u32::MAX
    } else {
        tx as u32
    };
    let rx = if rx_n > (u32::MAX / 32) as usize {
        u32::MAX / 32
    } else {
        rx_n as u32
    };
    let after = if rx == 0 {
        1
    } else {
        REPLY_START_BITS.saturating_add(rx.saturating_mul(10 + BYTE_GAP_BITS))
    };
    // One timer period before the first level, LEAD_BITS of slack.
    tx.saturating_add(1)
        .saturating_add(LEAD_BITS)
        .saturating_add(after)
}

/// Samples to capture for `tx_n` bytes sent and `rx_n` expected at `t`.
pub const fn rx_samples(t: &Timing, tx_n: usize, rx_n: usize) -> usize {
    let ticks = t.bits(capture_bits(tx_n, rx_n)) as u64;
    let s = if t.sample == 0 { 1 } else { t.sample as u64 };
    let n = ticks.div_ceil(s).saturating_add(1);
    if n > usize::MAX as u64 {
        usize::MAX
    } else {
        n as usize
    }
}

/// An upper bound of [`rx_samples`] for any [`Timing`] that
/// [`Timing::for_clock`] accepts (at most `OVERSAMPLE + 1` samples per
/// bit, plus rounding): the size of a static capture buffer.
pub const fn rx_samples_bound(tx_n: usize, rx_n: usize) -> usize {
    (capture_bits(tx_n, rx_n) as usize)
        .saturating_add(1)
        .saturating_mul(OVERSAMPLE as usize + 1)
        .saturating_add(2)
}

/// A level change on the line at `t` (ticks, wrapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    /// Time of the change.
    pub t: u32,
    /// Level after the change.
    pub high: bool,
}

/// The edges in a capture of `samples` (`true` = high) taken every
/// `period` ticks from time 0, sample `k` at `(k + 1) period` (the first
/// DMA request is one period after the timer starts). A change between
/// samples `k - 1` and `k` is placed half way between them, `(k + 1/2)
/// period`: the unbiased estimate, at most half a period off. Returns the
/// level of the first sample and the edges.
pub fn sample_edges<I: IntoIterator<Item = bool>>(
    samples: I,
    period: u32,
) -> (bool, impl Iterator<Item = Edge>) {
    let mut it = samples.into_iter().enumerate().peekable();
    let first = it.peek().is_some_and(|&(_, l)| l);
    let mut level = first;
    let edges = it.filter_map(move |(k, l)| {
        if l == level {
            return None;
        }
        level = l;
        let k = u32::try_from(k).unwrap_or(u32::MAX);
        let t = k
            .wrapping_mul(period)
            .wrapping_add(period.wrapping_add(1) / 2);
        Some(Edge { t, high: l })
    });
    (first, edges)
}

/// The line's level over time from its edges, queried at non-decreasing
/// times relative to `start` (wrapping).
struct Cursor<I: Iterator<Item = Edge>> {
    edges: core::iter::Peekable<I>,
    start: u32,
    level: bool,
}

impl<I: Iterator<Item = Edge>> Cursor<I> {
    /// Apply every edge at or before `rel`.
    fn advance(&mut self, rel: u32) {
        while let Some(e) = self.edges.peek() {
            if e.t.wrapping_sub(self.start) > rel {
                break;
            }
            self.level = e.high;
            self.edges.next();
        }
    }

    fn level_at(&mut self, rel: u32) -> bool {
        self.advance(rel);
        self.level
    }

    /// The first time in `from ..= to` at which the line is low: `from`
    /// itself if it is low then, else the first falling edge.
    fn first_low(&mut self, from: u32, to: u32) -> Option<u32> {
        if !self.level_at(from) {
            return Some(from);
        }
        while let Some(e) = self.edges.peek().copied() {
            let rel = e.t.wrapping_sub(self.start);
            if rel > to {
                return None;
            }
            self.level = e.high;
            self.edges.next();
            if !e.high {
                return Some(rel);
            }
        }
        None
    }
}

/// One 8N1 byte whose start edge comes in `from ..= from + window`, all
/// sample points before `end`. Returns the byte and its stop-bit sample.
fn byte<I: Iterator<Item = Edge>>(
    c: &mut Cursor<I>,
    t: &Timing,
    from: u32,
    window: u32,
    end: u32,
) -> Result<(u8, u32), DriverError> {
    let to = from.saturating_add(window);
    let Some(t0) = c.first_low(from, to.min(end)) else {
        // Nothing in the window (or the capture ended first).
        return Err(DriverError::NoReply);
    };
    let at = |half: u32| t0.checked_add(t.half_bits(half)).filter(|&x| x < end);
    let mid_start = at(1).ok_or(DriverError::NoReply)?;
    if c.level_at(mid_start) {
        // A glitch, not a start bit.
        return Err(DriverError::Bus);
    }
    let mut b = 0u8;
    for k in 0u32..8 {
        let s = at(k.saturating_mul(2).saturating_add(3)).ok_or(DriverError::NoReply)?;
        if c.level_at(s) {
            b |= 1u8.wrapping_shl(k);
        }
    }
    let stop = at(19).ok_or(DriverError::NoReply)?;
    if !c.level_at(stop) {
        // Framing error: stop bit low.
        return Err(DriverError::Bus);
    }
    Ok((b, stop))
}

/// Decode one captured transaction: the line was at `initial_high` at
/// `start` (the timers' start, ticks wrapping), changed at `edges` (time
/// order) and was captured until `start + end`.
///
/// First every byte of `tx` must read back unchanged (our own
/// transmission, its first start edge within [`RECOVERY_BITS`] + 1 +
/// [`LEAD_BITS`] bit times, the others back to back): any difference or
/// framing fault is `BadEcho`. Then exactly `rx.len()` bytes (none for a
/// write): the first start edge within [`REPLY_START_BITS`] of the end of
/// our last stop bit, each next within [`BYTE_GAP_BITS`] of the previous
/// stop bit.
///
/// Errors: `BadEcho`; `NoReply` (no start bit in the window, or the reply
/// or the capture stopped early); `Bus` (a framing error or a glitch start
/// bit); `Bus` for an empty `tx`.
pub fn decode(
    t: &Timing,
    start: u32,
    end: u32,
    initial_high: bool,
    edges: impl Iterator<Item = Edge>,
    tx: &[u8],
    rx: &mut [u8],
) -> Result<(), DriverError> {
    if tx.is_empty() {
        return Err(DriverError::Bus);
    }
    let mut c = Cursor {
        edges: edges.peekable(),
        start,
        level: initial_high,
    };
    let mut from = 0u32;
    let mut window = t.bits(RECOVERY_BITS.saturating_add(1).saturating_add(LEAD_BITS));
    for &want in tx {
        match byte(&mut c, t, from, window, end) {
            Ok((got, stop)) if got == want => from = stop,
            _ => return Err(DriverError::BadEcho),
        }
        window = t.bits(BYTE_GAP_BITS);
    }
    // From the end of our last stop bit.
    from = from.saturating_add(t.half_bits(1));
    window = t.bits(REPLY_START_BITS);
    for slot in rx.iter_mut() {
        let (b, stop) = byte(&mut c, t, from, window, end)?;
        *slot = b;
        from = stop;
        window = t.bits(BYTE_GAP_BITS);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
