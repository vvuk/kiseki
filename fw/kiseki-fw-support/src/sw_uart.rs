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

/// A driven line (one the board pulls down, held high by the MCU between
/// transfers; `fw/kiseki-fw-stm32/src/socket_bus_f4.rs`): bit times it
/// stays driven high after the end of a read request's last stop bit, as
/// extra trailing levels ([`tx_levels_held`]). Its release follows once
/// the transmit stream has written the last of them.
pub const HOLD_BITS: u32 = 1;

/// A driven line: the latest release, in bit times after the end of our
/// last stop bit, that still leaves the module's reply alone. The TMC2209
/// sends its first reply byte SENDDELAY after the request, at least 8 bit
/// times (SENDDELAY 0..1; the reset value; datasheet Rev. 1.09 p. 19 and
/// NODECONF, p. 24); 6 leaves 2 bit times of margin. A later release
/// fails the read (`Bus`): the MCU may have driven the line high while
/// the module sent its start bit.
pub const RELEASE_LIMIT_BITS: u32 = 6;

/// A driven line: the earliest time, in bit times after the end of our
/// last stop bit, at which the MCU drives the line again after a read.
/// The module may drive it until then: the longest SENDDELAY (15 x 8 = 120
/// bit times, p. 24), an 8-byte reply back to back (80) and its switch-off
/// four bit times after its last stop bit (p. 20), plus 4 of margin.
pub const REDRIVE_BITS: u32 = 120 + 80 + 4 + 4;

/// A driven line: samples after the release from which the line's level
/// is the module's or the board's pull-down, no longer ours: the release
/// lands within the sample after the last one taken before it, and the
/// line falls within one sample (under 0.54 us measured on the Sovol SV06
/// ACE; a sample is 0.54 us at 115 200 baud), plus one of margin.
pub const RELEASE_SETTLE_SAMPLES: u32 = 3;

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

/// [`tx_len`] plus `hold` trailing high levels.
pub const fn tx_len_held(n: usize, hold: u32) -> usize {
    tx_len(n).saturating_add(hold as usize)
}

/// [`tx_levels`], then `hold` more high levels: a driven line stays driven
/// high for `hold` bit times after the end of the last stop bit, and the
/// stream's count reaching 0 marks their end. Returns the count
/// ([`tx_len_held`]).
pub fn tx_levels_held(tx: &[u8], hold: u32, mut put: impl FnMut(bool)) -> usize {
    let mut n = tx_levels(tx, &mut put);
    for _ in 0..hold {
        put(true);
        n = n.saturating_add(1);
    }
    n
}

/// Whether a driven line released at `released_at` (ticks after the
/// timers' start) was released too late for a read of `n` request bytes:
/// more than [`RELEASE_LIMIT_BITS`] after the nominal end of the last stop
/// bit ([`tx_ticks`]).
pub const fn release_late(t: &Timing, n: usize, released_at: u32) -> bool {
    released_at > tx_ticks(t, n).saturating_add(t.bits(RELEASE_LIMIT_BITS))
}

/// Ticks after the timers' start from which a driven line may be driven
/// again after a read of `n` request bytes ([`REDRIVE_BITS`] after the
/// nominal end of the last stop bit).
pub const fn redrive_ticks(t: &Timing, n: usize) -> u32 {
    tx_ticks(t, n).saturating_add(t.bits(REDRIVE_BITS))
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

    /// The first time in `from ..= to` at which the line is high: `from`
    /// itself if it is high then, else the first rising edge.
    fn first_high(&mut self, from: u32, to: u32) -> Option<u32> {
        if self.level_at(from) {
            return Some(from);
        }
        while let Some(e) = self.edges.peek().copied() {
            let rel = e.t.wrapping_sub(self.start);
            if rel > to {
                return None;
            }
            self.level = e.high;
            self.edges.next();
            if e.high {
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
    decode_inner(t, start, end, initial_high, edges, tx, rx, None)
}

/// [`decode`] for a driven line (held high by the MCU between transfers
/// on a board that pulls it down), released at `released_at` (ticks after
/// `start`: the time of the last sample taken while the MCU still drove
/// the line; `end` for a write, which is never released).
///
/// On top of [`decode`]'s checks: every sample from the last stop bit's
/// centre up to the release reads high (our stop bit and the
/// [`HOLD_BITS`] after it held: else `BadEcho`); for a read, the release
/// came at most [`RELEASE_LIMIT_BITS`] after the end of the last stop bit
/// (else `Bus`). The reply is looked for from
/// [`RELEASE_SETTLE_SAMPLES`] after the release on, and only after the
/// line has gone high (the module driving it idle before its
/// start bit), so the fall at the release, onto the board's pull-down, is
/// not taken for a start bit. The reply's first start edge must still come
/// within [`REPLY_START_BITS`] of the end of our last stop bit.
#[allow(clippy::too_many_arguments)]
pub fn decode_released(
    t: &Timing,
    start: u32,
    end: u32,
    initial_high: bool,
    edges: impl Iterator<Item = Edge>,
    tx: &[u8],
    rx: &mut [u8],
    released_at: u32,
) -> Result<(), DriverError> {
    decode_inner(
        t,
        start,
        end,
        initial_high,
        edges,
        tx,
        rx,
        Some(released_at),
    )
}

#[allow(clippy::too_many_arguments)]
fn decode_inner(
    t: &Timing,
    start: u32,
    end: u32,
    initial_high: bool,
    edges: impl Iterator<Item = Edge>,
    tx: &[u8],
    rx: &mut [u8],
    released_at: Option<u32>,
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
    // `from`: the last stop bit's centre. The end of our last stop bit:
    let stop_end = from.saturating_add(t.half_bits(1));
    from = stop_end;
    window = t.bits(REPLY_START_BITS);
    if let Some(rel) = released_at {
        // Held high from the stop bit's centre to the release (at least to
        // the end of the stop bit, whatever `rel` says).
        let held_to = rel.max(stop_end).min(end);
        if c.first_low(stop_end.saturating_sub(t.half_bits(1)), held_to)
            .is_some()
        {
            return Err(DriverError::BadEcho);
        }
        if !rx.is_empty() {
            if rel > stop_end.saturating_add(t.bits(RELEASE_LIMIT_BITS)) {
                return Err(DriverError::Bus);
            }
            // The module drives the line high before its start bit. The
            // line is ours up to `rel`, may still be in the sample after
            // it, and has fallen onto the pull-down within one more.
            let settled = rel
                .max(stop_end)
                .saturating_add(t.sample.saturating_mul(RELEASE_SETTLE_SAMPLES));
            let to = stop_end.saturating_add(window);
            let Some(high) = c.first_high(settled, to.min(end)) else {
                return Err(DriverError::NoReply);
            };
            window = to.saturating_sub(high);
            from = high;
        }
    }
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
