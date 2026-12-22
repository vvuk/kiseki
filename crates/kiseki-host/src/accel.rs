// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Accelerometer stream on the host: batches to indexed samples with
//! timestamps.
//!
//! [`AccelStream`] takes the [`AccelBatch`]es of one stream in arrival order
//! and keeps:
//!
//! * every sample with its index since the stream started (the wire's
//!   wrapping `u16` extended to `u64`), never reordered or duplicated: a
//!   batch that is not newer than the last one taken (a duplicate, or one
//!   older than it) is refused and counted;
//! * every gap, with where it is and how many samples the device itself
//!   dropped in it ([`AccelBatch::dropped`]; the rest was lost on the link);
//! * where the chip's FIFO overflowed (samples lost in the chip before any
//!   index was given: the indices show nothing, the batch's flag does, and
//!   with that batch lost too, the time that passed);
//! * every batch's read, from which [`AccelStream::fit`] gives the real
//!   sample period and the tick of every sample (`accel_fit`).
//!
//! Gaps longer than half the index space (32768 samples, about 10 s at
//! 3200 Hz) cannot be told from a stale batch and are refused as one.
//!
//! Every batch carries its stream's id ([`AccelBatch::stream`]), which the
//! host chose at the start ([`crate::Client::accel_start`] returns it; a new
//! one at every start). The assembler takes only batches of its stream:
//! the id given ([`AccelStream::with_stream`]) or else the first batch's. A
//! batch of another stream whose read tick is later than every batch taken
//! is a new stream on the device (a restart the host did not see, or a
//! device reboot with a stream started again): the stream ends there
//! ([`AccelEnd::NewStream`]); one with an older or equal tick (or before
//! any batch was taken) is only refused ([`AccelRefused::OtherStream`]).
//! Nothing of another stream is ever spliced on, whatever its index
//! (delta review D4: telling streams apart by index and tick alone failed
//! once the old stream had passed half the index space). Within one
//! stream a batch whose index goes back is a duplicate or late copy and
//! is refused. [`crate::Client::accel_start`] also drops every batch of an
//! earlier stream, so a stream the host starts never sees one.

pub use crate::accel_fit::Nominal;
use crate::accel_fit::{self, MOST, Read};
use kiseki_proto::{AccelBatch, AccelKind, AccelRange, AccelStatus, extend_tick};

/// Seconds of reads that one line is put through where the chip's rate may
/// drift: the window that leaves least open.
const WINDOWS_S: [f64; 3] = [4.0, 2.0, 1.0];
/// How fast a chip's rate may drift, part per second: over `s` seconds its
/// samples leave the best straight line by a sixteenth of this times `s²`.
/// A LIS2DW12 at rest was seen to change by 4e-4 within 2 s.
const DRIFT: f64 = 2e-4;
/// Seconds between two knots of [`AccelTimes`], at most the shortest window.
const KNOT_S: f64 = 1.0;

/// One sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelSample {
    /// Index since the stream started.
    pub index: u64,
    /// X, Y, Z raw counts as the chip gave them.
    pub raw: [i16; 3],
}

/// A gap in the indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelGap {
    /// First missing index.
    pub at: u64,
    /// Samples missing.
    pub count: u64,
    /// Of those, dropped by the device for want of a buffer (the rest were
    /// lost on the link); saturates at 255 per batch on the wire.
    pub device_dropped: u64,
}

/// Why a batch was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccelRefused {
    /// Its first index is not after the last sample taken: a duplicate, or
    /// an older batch.
    NotNewer,
    /// Another accelerometer's batch.
    OtherAccel,
    /// The stream ended (a terminal status, or a new stream) before it.
    Ended,
    /// Another stream's batch with a newer tick: a new stream on the
    /// device. The stream ends ([`AccelEnd::NewStream`]).
    NewStream,
    /// Another stream's batch, not newer than the stream's last (or before
    /// any was taken): a stale one.
    OtherStream,
}

/// Why a stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccelEnd {
    /// The device ended it with this terminal status (bus error, chip not
    /// configured, its time limit, a trigger armed).
    Device(AccelStatus),
    /// A batch of a new stream arrived (see the module): nothing after it
    /// is taken.
    NewStream,
}

/// The sample timing fitted from the stream's reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccelFit {
    /// Device tick (extended) of sample 0.
    pub t0: f64,
    /// Device ticks per sample (the real rate, from the chip's oscillator).
    pub period: f64,
    /// Reads the fit used.
    pub reads: usize,
    /// How far [`AccelFit::tick_of`] can be from the tick at which the chip
    /// finished a sample (device ticks), over the samples it was asked for:
    /// how far apart the lines are that the reads allow. The chip's own
    /// filter is not in it, nor is the device clock model's uncertainty
    /// (`ClockModel::uncertainty`), which host time adds.
    pub error: f64,
    /// The longest that the newest sample of a poll had waited for it,
    /// ticks: about a period.
    pub spread: f64,
    /// Reads left out as late: the device did something else between
    /// counting the FIFO's entries and reading them.
    pub late: usize,
    /// Ticks that reading one FIFO entry takes.
    pub read: f64,
}

/// One read of a fit ([`AccelStream::fit_range_reads`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitRead {
    /// Index of the newest sample in the FIFO at the read's poll.
    pub index: u64,
    /// Extended device tick of the read.
    pub tick: u64,
    /// Ticks from that sample ([`AccelFit::tick_of`]) to the poll: 0 to a
    /// period, give or take [`AccelFit::error`].
    pub residual: f64,
    /// Left out as late ([`AccelFit::late`]).
    pub late: bool,
}

impl AccelFit {
    /// Device tick (extended, fractional) at which sample `index` was taken.
    pub fn tick_of(&self, index: u64) -> f64 {
        self.t0 + self.period * index as f64
    }

    /// Samples per second given the device's tick rate.
    pub fn rate_hz(&self, tick_rate_hz: f64) -> f64 {
        tick_rate_hz / self.period
    }
}

/// When the chip took the samples of a stretch ([`AccelStream::times`]):
/// straight from knot to knot, each knot by the reads around it, so a rate
/// that wanders is followed.
#[derive(Debug, Clone, PartialEq)]
pub struct AccelTimes {
    /// Index, device tick and how far that can be off, ticks. Two at least.
    knots: Vec<(u64, f64, f64)>,
    /// Device ticks per second.
    second: f64,
    /// The whole stretch: its mean period, the largest error of a sample.
    pub fit: AccelFit,
}

impl AccelTimes {
    /// Device tick (extended, fractional) at which sample `index` was taken,
    /// and how far it can be off, ticks.
    pub fn at(&self, index: u64) -> (f64, f64) {
        let i = self.knots.partition_point(|k| k.0 <= index);
        let i = i.clamp(1, self.knots.len() - 1);
        let ((ka, ta, ea), (kb, tb, eb)) = (self.knots[i - 1], self.knots[i]);
        let part = (index as f64 - ka as f64) / (kb as f64 - ka as f64);
        let span = tb - ta;
        let bend = DRIFT / 8.0 * span * span / self.second;
        (ta + span * part, ea.max(eb) + bend)
    }
}

/// The samples of one stream (see the module).
#[derive(Debug, Clone, Default)]
pub struct AccelStream {
    accel: u8,
    samples: Vec<AccelSample>,
    gaps: Vec<AccelGap>,
    /// Index (extended) the next batch should start at.
    next: Option<u64>,
    /// Last extended tick (to extend the next).
    last_tick: Option<u64>,
    /// Every batch's read.
    reads: Vec<Read>,
    overflows: Vec<u64>,
    nominal: Option<Nominal>,
    /// The first sample after batches were lost on the link, until the next
    /// read tells whether a FIFO overflow was reported in one of them.
    unsure: Option<u64>,
    refused: Vec<(u16, AccelRefused)>,
    end: Option<AccelEnd>,
    /// Extended read tick of the newest batch taken.
    newest: Option<u64>,
    /// The stream's id: given, or the first batch's.
    stream: Option<u8>,
}

impl AccelStream {
    /// A stream of accelerometer `accel`; `near` is a device tick close to
    /// the stream's start (within 2^31 ticks) to extend its 32-bit ticks.
    pub fn new(accel: u8, near: u64) -> Self {
        Self {
            accel,
            last_tick: Some(near),
            ..Self::default()
        }
    }

    /// Take only batches of stream `id` (the id
    /// [`crate::Client::accel_start`] returned); without it the first
    /// batch's id is the stream's.
    pub fn with_stream(mut self, id: u8) -> Self {
        self.stream = Some(id);
        self
    }

    /// The chip's nominal rate: with it, an overflow whose batch was lost on
    /// the link is found by the time that passed.
    pub fn with_nominal(mut self, n: Nominal) -> Self {
        self.nominal = Some(n);
        self
    }

    /// Take one batch (arrival order). `Err` says why it was not taken; the
    /// stream is unchanged then.
    pub fn push(&mut self, b: &AccelBatch) -> Result<(), AccelRefused> {
        let r = self.push_inner(b);
        if let Err(e) = r {
            self.refused.push((b.first, e));
        }
        r
    }

    fn push_inner(&mut self, b: &AccelBatch) -> Result<(), AccelRefused> {
        if b.accel != self.accel {
            return Err(AccelRefused::OtherAccel);
        }
        if self.end.is_some() {
            return Err(AccelRefused::Ended);
        }
        // An empty batch that does not end the stream carries nothing: it
        // is refused before any gap is recorded (review F5).
        if b.count == 0 && !b.status.terminal() {
            return Err(AccelRefused::NotNewer);
        }
        let b_tick = b.read_tick();
        if self.stream.is_some_and(|id| id != b.stream) {
            let tick = self
                .last_tick
                .map_or(u64::from(b_tick), |n| extend_tick(b_tick, n));
            if self.newest.is_some_and(|t| tick > t) {
                self.end = Some(AccelEnd::NewStream);
                return Err(AccelRefused::NewStream);
            }
            return Err(AccelRefused::OtherStream);
        }
        let gaps = self.gaps.len();
        let first = match self.next {
            None => u64::from(b.first),
            Some(next) => {
                let d = b.first.wrapping_sub(next as u16) as i16;
                if d < 0 {
                    return Err(AccelRefused::NotNewer);
                }
                let first = next + d as u64;
                if d > 0 {
                    self.gaps.push(AccelGap {
                        at: next,
                        count: d as u64,
                        device_dropped: u64::from(b.dropped).min(d as u64),
                    });
                }
                first
            }
        };
        if self.next.is_none() && first > 0 {
            self.gaps.push(AccelGap {
                at: 0,
                count: first,
                device_dropped: u64::from(b.dropped).min(first),
            });
        }
        let lost = self.gaps.get(gaps).copied();
        let n = usize::from(b.count).min(kiseki_proto::ACCEL_BATCH_LEN);
        for i in 0..n {
            if let Some(raw) = b.sample(i) {
                self.samples.push(AccelSample {
                    index: first + i as u64,
                    raw,
                });
            }
        }
        self.next = Some(first + n as u64);
        self.stream = Some(b.stream);
        let tick = match self.last_tick {
            Some(near) => extend_tick(b_tick, near),
            None => u64::from(b_tick),
        };
        if n > 0 {
            self.last_tick = Some(tick);
            self.newest = Some(tick);
            self.read(b, first, first + n as u64 - 1, tick, lost);
        }
        if b.status.terminal() {
            self.end = Some(AccelEnd::Device(b.status));
        }
        Ok(())
    }

    /// Note batch `b`'s read: its samples are `first..=last`, and `lost` is
    /// the gap before them.
    fn read(&mut self, b: &AccelBatch, first: u64, last: u64, tick: u64, lost: Option<AccelGap>) {
        let mut r = Read {
            last,
            left: b.left,
            tick,
            // Where its poll began is not known.
            poll: ((last + u64::from(b.left) + 1).saturating_sub(MOST), last),
        };
        // The poll before it read all that it had counted.
        let after = self
            .reads
            .last()
            .filter(|_| lost.is_none())
            .map(|p| (p.newest() + 1, p.newest() == r.newest(), p.poll));
        match after {
            Some((_, true, poll)) => r.poll = poll,
            Some((next, ..)) => r.poll = (next, next),
            None => {}
        }
        if b.status == AccelStatus::Overflow {
            // The batch may have begun before the overflow. A full FIFO is
            // 32 entries, or 33 with those in the chip's output registers.
            let full = (r.newest() + 1).saturating_sub(MOST - 1);
            let from = match after {
                Some((next, ..)) if next + 1 >= full => next,
                _ => full,
            };
            let from = from.clamp(first, last);
            if lost.is_none() {
                r.poll = (from, from);
            }
            self.overflows.push(from);
            self.unsure = None;
        } else if lost.is_some_and(|g| g.count > g.device_dropped) && self.nominal.is_some() {
            self.unsure.get_or_insert(first);
        } else if let Some(at) = self.unsure
            && lost.is_none()
            && r.poll.0 == r.poll.1
        {
            self.unsure = None;
            if self.jumped(at, &r) {
                self.overflows.push(at);
            }
        }
        self.reads.push(r);
    }

    /// Whether the chip lost samples just before sample `at`: `r`, a read
    /// after it, came too late for the line of the reads before.
    fn jumped(&self, at: u64, r: &Read) -> bool {
        let Some(n) = &self.nominal else {
            return false;
        };
        let back = (2e6 * n.us / n.period) as u64;
        let from = self.overflows.last().copied().unwrap_or(0);
        let reads = self.reads_in(from.max(at.saturating_sub(back)), at);
        let k = r.newest();
        let Some((f, _)) = accel_fit::fit(reads, n, k, k, 0.0) else {
            return false;
        };
        let waited = r.tick as f64 - (r.last - r.poll.0) as f64 * f.read - f.tick_of(k);
        waited > 1.1 * f.period + f.error
    }

    /// Every sample taken, in index order.
    pub fn samples(&self) -> &[AccelSample] {
        &self.samples
    }

    /// Every gap, in order.
    pub fn gaps(&self) -> &[AccelGap] {
        &self.gaps
    }

    /// Samples missing in all gaps.
    pub fn lost(&self) -> u64 {
        self.gaps.iter().map(|g| g.count).sum()
    }

    /// The first sample after every overflow of the chip's FIFO: from it on
    /// the samples follow another line.
    pub fn overflows(&self) -> &[u64] {
        &self.overflows
    }

    /// The samples from this one on may follow another line than those
    /// before: batches were lost, and the next one will tell.
    pub fn unsure(&self) -> Option<u64> {
        self.unsure
    }

    /// Batches refused (their `first` and why).
    pub fn refused(&self) -> &[(u16, AccelRefused)] {
        &self.refused
    }

    /// Why the stream ended: the device's terminal status, or a new
    /// stream seen. `None` while it may go on.
    pub fn ended(&self) -> Option<AccelEnd> {
        self.end
    }

    /// Fit `tick = t0 + period x index` to every read (`accel_fit`), given
    /// the chip's nominal rate. `None` without a read, or when the chip runs
    /// more than 12 % off nominal.
    pub fn fit(&self, nominal: &Nominal) -> Option<AccelFit> {
        self.fit_range(0, u64::MAX, nominal)
    }

    /// [`AccelStream::fit`] over the samples with an index in `lo..hi` only:
    /// a stretch between two chip FIFO overflows
    /// ([`AccelStream::overflows`]), whose indices no longer follow one line
    /// across the overflow (samples were lost before any index was given).
    pub fn fit_range(&self, lo: u64, hi: u64, nominal: &Nominal) -> Option<AccelFit> {
        self.fit_range_reads(lo, hi, nominal).map(|(f, _)| f)
    }

    /// [`AccelStream::fit_range`] with every read of the range against the
    /// line.
    pub fn fit_range_reads(
        &self,
        lo: u64,
        hi: u64,
        nominal: &Nominal,
    ) -> Option<(AccelFit, Vec<FitRead>)> {
        let reads = self.reads_in(lo, hi);
        let first = (reads.first()?.last + 1).saturating_sub(kiseki_proto::ACCEL_BATCH_LEN as u64);
        accel_fit::fit(reads, nominal, first.max(lo), reads.last()?.last, 0.0)
    }

    /// When the samples with an index in `lo..hi` were taken (a stretch as
    /// for [`AccelStream::fit_range`]), with every read: lines through the
    /// reads of a few seconds, joined. One line through all of them would
    /// not do even where it seems to fit: close to the nominal rate the
    /// reads leave so much open that they do not show a drift.
    pub fn times(&self, lo: u64, hi: u64, nominal: &Nominal) -> Option<(AccelTimes, Vec<FitRead>)> {
        let all = self.reads_in(lo, hi);
        let batch = kiseki_proto::ACCEL_BATCH_LEN as u64;
        let first = (all.first()?.last + 1).saturating_sub(batch).max(lo);
        let last = all.last()?.last.max(first + 1);
        let second = 1e6 * nominal.us;
        let n = ((last - first) as f64 * nominal.period / (KNOT_S * second)).ceil() as u64;
        let n = n.max(1);
        let at = |i: u64| first + (last - first) * i / n;
        let mut knots = Vec::new();
        let mut reads: Vec<FitRead> = Vec::new();
        let (mut spread, mut read) = (0.0f64, 0.0);
        for i in 0..=n {
            let k = at(i);
            let best = self.best_window(nominal, k, k, |len| {
                // Around the knot, all of it inside the stretch.
                let from = k.saturating_sub(len / 2);
                let from = from.min((last + 1).saturating_sub(len)).max(lo);
                (from, (from + len + 1).min(last + 1))
            });
            let Some((f, from, rs)) = best else {
                // No read near it. The ends have one: no line goes through.
                if i == 0 || i == n {
                    return None;
                }
                continue;
            };
            knots.push((k, f.tick_of(k), f.error));
            spread = spread.max(f.spread);
            read = f.read;
            // Each read once, by the knot next to it.
            let a = if i == 0 { 0 } else { at(i - 1).midpoint(k) };
            let b = if i == n {
                u64::MAX
            } else {
                k.midpoint(at(i + 1))
            };
            let near = self.reads[from..].iter().zip(rs);
            reads.extend(
                near.filter(|(r, _)| (a..b).contains(&r.last))
                    .map(|(_, r)| r),
            );
        }
        let (a, b) = (*knots.first()?, *knots.last()?);
        let period = (b.1 - a.1) / (b.0 - a.0) as f64;
        let late = reads.iter().filter(|r| r.late).count();
        let mut t = AccelTimes {
            knots,
            second,
            fit: AccelFit {
                t0: a.1 - period * a.0 as f64,
                period,
                reads: reads.len() - late,
                error: 0.0,
                spread,
                late,
                read,
            },
        };
        let errors = t.knots.iter().map(|k| t.at(k.0).1);
        t.fit.error = errors.fold(0.0, f64::max);
        Some((t, reads))
    }

    /// The line that is best for the newest samples, `from..=to`, by the
    /// reads of the last seconds (no line holds for long when the chip's
    /// rate drifts), none of them before sample `lo`.
    pub fn fit_latest(&self, lo: u64, from: u64, to: u64, nominal: &Nominal) -> Option<AccelFit> {
        self.best_window(nominal, from, to, |len| {
            (lo.max(to.saturating_sub(len)).min(from), to + 1)
        })
        .map(|b| b.0)
    }

    /// The line for the samples `from..=to` that leaves least open, over the
    /// windows [`WINDOWS_S`]: `window` gives the samples of one so many
    /// samples long. With the place of its first read, and its reads.
    fn best_window(
        &self,
        nominal: &Nominal,
        from: u64,
        to: u64,
        window: impl Fn(u64) -> (u64, u64),
    ) -> Option<(AccelFit, usize, Vec<FitRead>)> {
        let second = 1e6 * nominal.us;
        let mut best: Option<(AccelFit, usize, Vec<FitRead>)> = None;
        for s in WINDOWS_S {
            let (lo, hi) = window((s * second / nominal.period) as u64);
            // What the samples asked for may have made longer.
            let s = s.max((hi - lo) as f64 * nominal.period / second);
            let bend = DRIFT * s * s / 16.0 * second;
            if let Some((f, reads)) = accel_fit::fit(self.reads_in(lo, hi), nominal, from, to, bend)
                && best.as_ref().is_none_or(|b| f.error < b.0.error)
            {
                best = Some((f, self.reads.partition_point(|r| r.last < lo), reads));
            }
        }
        best
    }

    fn reads_in(&self, lo: u64, hi: u64) -> &[Read] {
        let at = |k| self.reads.partition_point(|r| r.last < k);
        let (a, b) = (at(lo), at(hi));
        self.reads.get(a..b.max(a)).unwrap_or_default()
    }

    /// The reads of the samples in `lo..hi`: the newest sample in the FIFO
    /// at the poll, and the read's tick.
    pub fn reads(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
        let r = self.reads_in(lo, hi).iter();
        r.map(|r| (r.newest(), r.tick)).collect()
    }

    /// The newest read tick (extended) seen, to extend a later stream's.
    pub fn last_tick(&self) -> Option<u64> {
        self.last_tick
    }
}

/// Raw counts of chip `kind` at `range` to g ([`AccelKind::g_per_lsb`]:
/// the ADXL345's full-resolution scale, datasheet Rev. 0 page 3; the
/// LIS2DW12's high-performance sensitivity, DS11811 Rev 9 Table 3 p. 6,
/// over the left-justified 16-bit word).
pub fn raw_to_g(kind: AccelKind, range: AccelRange, raw: [i16; 3]) -> [f64; 3] {
    let s = kind.g_per_lsb(range);
    raw.map(|v| f64::from(v) * s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_proto::{ACCEL_BATCH_LEN, ACCEL_SAMPLE_BYTES};

    /// Batches of a sensor at `period` ticks per sample, polled every
    /// `poll` ticks (each poll drains the FIFO, one read per entry taking
    /// `read` ticks), starting at tick `start`; `late` delays some polls.
    fn stream_batches(
        n_samples: u64,
        period: f64,
        poll: f64,
        read: f64,
        start: u64,
        late: impl Fn(u64) -> f64,
    ) -> Vec<AccelBatch> {
        stream_batches_at(
            n_samples,
            |k| start as f64 + period * (k + 1) as f64,
            poll,
            read,
            start,
            late,
        )
    }

    /// As [`stream_batches`] with sample `k` taken at tick `taken(k)`
    /// (increasing).
    fn stream_batches_at(
        n_samples: u64,
        taken: impl Fn(u64) -> f64,
        poll: f64,
        read: f64,
        start: u64,
        late: impl Fn(u64) -> f64,
    ) -> Vec<AccelBatch> {
        let mut out = Vec::new();
        let mut avail = 0u64;
        let mut cur: Vec<(u16, u8, u64)> = Vec::new(); // (x, left, tick)
        let mut first = 0u64;
        let mut next = 0u64; // next sample not yet read
        let mut poll_i = 0u64;
        while next < n_samples {
            let t_poll = start as f64 + poll * (poll_i + 1) as f64 + late(poll_i);
            poll_i += 1;
            // Samples taken by t_poll.
            while taken(avail) <= t_poll {
                avail += 1;
            }
            let n = avail.saturating_sub(next);
            // Those after the last batch asked for are not given.
            for j in 0..n.min(n_samples - next) {
                let t_read = t_poll + read * j as f64;
                let left = (n - 1 - j) as u8;
                if cur.is_empty() {
                    first = next;
                }
                cur.push(((next & 0x7FFF) as u16, left, t_read as u64));
                next += 1;
                if cur.len() == ACCEL_BATCH_LEN {
                    let mut data = [[0u8; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN];
                    for (i, c) in cur.iter().enumerate() {
                        let b = c.0.to_le_bytes();
                        data[i] = [b[0], b[1], 0, 0, 0, 0];
                    }
                    let last = cur[ACCEL_BATCH_LEN - 1];
                    out.push(AccelBatch {
                        accel: 0,
                        stream: 1,
                        first: first as u16,
                        dropped: 0,
                        left: last.1,
                        status: AccelStatus::Ok,
                        tick: (last.2 as u32).to_le_bytes(),
                        count: 8,
                        data,
                    });
                    cur.clear();
                }
            }
        }
        out
    }

    /// 10 MHz ticks; 1600 Hz nominal = 6250 ticks.
    const NOM: f64 = 6250.0;

    fn nom() -> Nominal {
        Nominal::new(10e6, 1600.0)
    }

    #[test]
    fn the_fit_finds_the_real_rate_of_a_sensor_off_nominal() {
        for err in [0.007, -0.01, 0.0] {
            let period = NOM / (1.0 + err);
            // 20 s of samples, polls every 5 ms, 20 µs reads, ticks near the
            // u32 wrap.
            let start = 0xFFF0_0000u64;
            let b = stream_batches(32_000, period, 50_000.0, 200.0, start, |_| 0.0);
            let mut s = AccelStream::new(0, start);
            for x in &b {
                s.push(x).unwrap();
            }
            assert_eq!(s.samples().len(), 32_000);
            assert!(s.gaps().is_empty());
            let f = s.fit(&nom()).unwrap();
            assert!(
                (f.period / period - 1.0).abs() < 1e-5,
                "{err}: {}",
                f.period
            );
            // Every sample's tick within the stated error of the truth.
            for k in [0u64, 1000, 31_999] {
                let truth = start as f64 + period * (k + 1) as f64;
                let e = (f.tick_of(k) - truth).abs();
                assert!(e <= f.error, "{err} {k}: {e} > {}", f.error);
            }
            // Half a period where the polls always meet the same phase.
            let most = if err == 0.0 { 0.9 } else { 0.1 };
            assert!(f.error <= most * period, "{err}: {f:?}");
            assert!((f.rate_hz(10e6) - 1600.0 * (1.0 + err)).abs() < 0.1);
        }
    }

    #[test]
    fn late_polls_and_held_up_reads_do_not_bend_the_fit() {
        let period = NOM / 1.007;
        // Every 7th poll 12 ms late (FIFO near full, still no overflow).
        let mut b = stream_batches(16_000, period, 50_000.0, 200.0, 1000, |i| {
            if i % 7 == 3 { 120_000.0 } else { 0.0 }
        });
        // Something held the device up for 1 ms after its poll had counted.
        for x in b.iter_mut().step_by(97) {
            x.tick = (x.read_tick() + 10_000).to_le_bytes();
        }
        let mut s = AccelStream::new(0, 1000);
        for x in &b {
            s.push(x).unwrap();
        }
        let f = check_fit(&s, |k| 1000.0 + period * (k + 1) as f64, "late");
        assert!((f.period / period - 1.0).abs() < 2e-5, "{f:?}");
        assert!(f.error < 0.1 * period, "{f:?}");
        assert!((f.read - 200.0).abs() < 51.0, "{f:?}");
        let (g, reads) = s.fit_range_reads(0, u64::MAX, &nom()).unwrap();
        assert_eq!(g, f);
        assert_eq!(reads.len(), b.len());
        assert_eq!(reads.len(), f.reads + f.late);
        assert_eq!(reads.iter().filter(|r| r.late).count(), f.late);
        assert!((21..=30).contains(&f.late), "{f:?}");
        for r in &reads {
            assert!(r.late || r.residual < 1.1 * period, "{r:?}");
            assert!(r.residual > -f.error, "{r:?}");
        }
    }

    /// Samples lost in an overflow, inside a batch: the line after it begins
    /// at the right sample, also when the batch that told of it is lost.
    #[test]
    fn an_overflow_starts_a_line_at_the_first_sample_after_it() {
        let period = NOM / 1.0003;
        let all = |k: u64| 1000.0 + period * (k + 1) as f64;
        for lost_batch in [false, true] {
            let before = 8_004u64;
            let lost = 41u64;
            let at = |k: u64| if k < before { all(k) } else { all(k + lost) };
            let mut b = stream_batches_at(24_000, at, 50_000.0, 200.0, 1000, |_| 0.0);
            let hit = b
                .iter()
                .position(|x| u64::from(x.first) + 7 >= before)
                .unwrap();
            assert!(u64::from(b[hit].first) < before, "a mixed batch");
            b[hit].status = AccelStatus::Overflow;
            if lost_batch {
                b.remove(hit);
            }
            let mut s = AccelStream::new(0, 1000).with_nominal(nom());
            for x in &b {
                s.push(x).unwrap();
            }
            let o = s.overflows()[0];
            assert_eq!(s.overflows().len(), 1, "{:?}", s.overflows());
            if lost_batch {
                assert_eq!((s.lost(), s.unsure()), (8, None));
                assert_eq!(o, u64::from(b[hit].first));
            } else {
                assert_eq!(s.lost(), 0);
                assert!(o >= u64::from(b[hit].first) && o <= before, "{o}");
            }
            for (lo, hi) in [(0, o), (before.max(o), u64::MAX)] {
                let f = s.fit_range(lo, hi, &nom()).unwrap();
                for x in s.samples().iter().filter(|x| x.index >= lo && x.index < hi) {
                    let e = f.tick_of(x.index) - at(x.index);
                    assert!(e.abs() <= f.error && e.abs() < 0.5 * period, "{e} {f:?}");
                }
            }
        }
    }

    #[test]
    fn lost_and_duplicate_batches_are_counted_never_reordered() {
        let b = stream_batches(800, NOM, 50_000.0, 200.0, 0, |_| 0.0);
        let mut s = AccelStream::new(0, 0);
        s.push(&b[0]).unwrap();
        s.push(&b[1]).unwrap();
        // A duplicate and an older batch are refused.
        assert_eq!(s.push(&b[1]), Err(AccelRefused::NotNewer));
        assert_eq!(s.push(&b[0]), Err(AccelRefused::NotNewer));
        // b[2], b[3] lost on the link; b[4] says the device dropped 3 more.
        let mut b4 = b[4];
        b4.dropped = 3;
        s.push(&b4).unwrap();
        assert_eq!(
            s.gaps(),
            [AccelGap {
                at: 16,
                count: 16,
                device_dropped: 3
            }]
        );
        // The late copy of a lost batch is refused (no reordering).
        assert_eq!(s.push(&b[2]), Err(AccelRefused::NotNewer));
        for x in &b[5..] {
            s.push(x).unwrap();
        }
        let idx: Vec<u64> = s.samples().iter().map(|x| x.index).collect();
        assert!(idx.windows(2).all(|w| w[0] < w[1]), "strictly increasing");
        assert_eq!(s.samples().len(), 800 - 16);
        assert_eq!(s.lost(), 16);
        assert_eq!(s.refused().len(), 3);
        // Values follow their index.
        assert!(s.samples().iter().all(|x| x.raw[0] as u64 == x.index));
        // Other accelerometer refused.
        let mut o = b[99];
        o.accel = 1;
        assert_eq!(s.push(&o), Err(AccelRefused::OtherAccel));
    }

    #[test]
    fn indices_extend_across_the_u16_wrap_and_overflow_and_end_are_kept() {
        let b = stream_batches(70_000, NOM, 50_000.0, 200.0, 0, |_| 0.0);
        let mut s = AccelStream::new(0, 0);
        for x in &b {
            s.push(x).unwrap();
        }
        assert_eq!(s.samples().last().unwrap().index, 69_999);
        assert!(s.gaps().is_empty());
        let mut s = AccelStream::new(0, 0);
        let mut ov = b[2];
        ov.status = AccelStatus::Overflow;
        s.push(&b[0]).unwrap();
        s.push(&b[1]).unwrap();
        s.push(&ov).unwrap();
        assert_eq!(s.overflows(), [16]);
        let mut end = b[3];
        end.status = AccelStatus::Bus;
        end.count = 0;
        s.push(&end).unwrap();
        assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::Bus)));
        assert_eq!(s.push(&b[4]), Err(AccelRefused::Ended));
        assert_eq!(s.samples().len(), 24);
        // An empty non-terminal batch is refused.
        let mut s = AccelStream::new(0, 0);
        let mut e = b[0];
        e.count = 0;
        assert_eq!(s.push(&e), Err(AccelRefused::NotNewer));
        // A stream whose first batch is late starts with a gap from 0.
        let mut s = AccelStream::new(0, 0);
        s.push(&b[3]).unwrap();
        assert_eq!(s.gaps()[0].at, 0);
        assert_eq!(s.gaps()[0].count, 24);
        // One read tells little more than its own instant.
        let f = s.fit(&nom()).unwrap();
        assert!(f.error > 0.5 * NOM && f.error < 3.5 * NOM, "{f:?}");
        assert!(AccelStream::new(0, 0).fit(&nom()).is_none());
        let (a, r16) = (AccelKind::Adxl345, AccelRange::G16);
        assert_eq!(raw_to_g(a, r16, [256, -256, 0])[0], 256.0 * 0.0039);
        // Full resolution: the same scale in every range.
        assert_eq!(raw_to_g(a, AccelRange::G2, [256, 0, 0])[0], 256.0 * 0.0039);
        // LIS2DW12: 1.952 mg per 14-bit digit at ±16 g, a quarter of it per
        // LSB of the left-justified word; 0.244 mg per digit at ±2 g.
        let l = AccelKind::Lis2dw12;
        assert!((raw_to_g(l, r16, [4, 0, 0])[0] - 0.001952).abs() < 1e-12);
        assert!((raw_to_g(l, AccelRange::G2, [4, 0, 0])[0] - 0.000244).abs() < 1e-12);
        // Full scale: 8191 digits at ±16 g is just under 16 g.
        let fs = raw_to_g(l, r16, [8191 << 2, 0, 0])[0];
        assert!(fs > 15.98 && fs < 16.0, "{fs}");
    }

    /// Every sample's fitted tick against the truth: inside the stated
    /// error.
    fn check_fit(s: &AccelStream, taken: impl Fn(u64) -> f64, what: &str) -> AccelFit {
        let f = s.fit(&nom()).unwrap();
        let mut worst = 0.0f64;
        for x in s.samples() {
            let truth = taken(x.index);
            let e = f.tick_of(x.index) - truth;
            worst = worst.max(e.abs());
            assert!(e.abs() <= f.error, "{what} {}: {e} > {}", x.index, f.error);
        }
        println!("{what}: worst {worst:.0} ticks, bound {:.0}", f.error);
        f
    }

    #[test]
    fn the_fit_holds_at_two_percent_off_nominal_and_over_a_long_drifting_stream() {
        // ±2 % (twice the builder's cases), near the u32 tick wrap.
        for err in [0.02, -0.02] {
            let period = NOM / (1.0 + err);
            let start = 0xFFF0_0000u64;
            let at = |k: u64| start as f64 + period * (k + 1) as f64;
            let b = stream_batches_at(16_000, at, 50_000.0, 200.0, start, |_| 0.0);
            let mut s = AccelStream::new(0, start);
            for x in &b {
                s.push(x).unwrap();
            }
            let f = check_fit(&s, at, &format!("{err}"));
            assert!((f.period / period - 1.0).abs() < 1e-5);
        }
        // The longest stream the device runs (ACCEL_STREAM_MAX_S, 120 s) at
        // 1600 Hz with the chip's rate drifting by 20 ppm over it (a few
        // kelvin), and late polls: the line bends by
        // about 20e-6 x 192000 / 8 = 0.5 period at most from a straight
        // line, which the stated error covers.
        let period = NOM / 1.007;
        let n = 192_000u64;
        let drift = 20e-6;
        let at = |k: u64| {
            let x = k as f64;
            1000.0 + period * ((x + 1.0) + drift * x * x / (2.0 * n as f64))
        };
        let b = stream_batches_at(n, at, 50_000.0, 200.0, 1000, |i| {
            if i % 11 == 5 { 100_000.0 } else { 0.0 }
        });
        let mut s = AccelStream::new(0, 1000);
        for x in &b {
            s.push(x).unwrap();
        }
        assert_eq!(s.samples().len() as u64, n);
        let f = check_fit(&s, at, "drift");
        assert!(f.error <= 1.0 * period, "{}", f.error);
    }

    /// A stream timed while it runs, by a chip whose rate drifts by 0.12 %
    /// over the 120 s: each second's samples by the reads up to its end.
    #[test]
    fn a_live_fit_follows_a_drifting_rate() {
        for (err, drift) in [
            (0.0, 1.2e-3),
            (-0.03, 1.2e-3),
            (0.007, -1.2e-3),
            (0.0, -1e-4),
        ] {
            let n = 192_000u64;
            let period = NOM / (1.0 + err);
            let at = |k: u64| {
                let x = (k + 1) as f64;
                1000.0 + period * (x + drift * x * x / (2.0 * n as f64))
            };
            let mut s = AccelStream::new(0, 1000);
            for x in &stream_batches_at(n, at, 50_000.0, 200.0, 1000, |_| 0.0) {
                s.push(x).unwrap();
            }
            let (mut worst, mut bound) = (0.0f64, 0.0f64);
            for from in (0..n).step_by(1600) {
                let to = from + 1599;
                let f = s.fit_latest(0, from, to, &nom()).unwrap();
                for k in [from, from + 800, to] {
                    let e = (f.tick_of(k) - at(k)).abs();
                    assert!(e <= f.error, "{err} {drift} {k}: {e} {f:?}");
                    worst = worst.max(e);
                }
                bound = bound.max(f.error);
            }
            println!("live drift {err} {drift}: worst {worst:.0} ticks, bound {bound:.0}");
            // Half a period, and what the reads' own time leaves open.
            assert!(worst < 0.8 * NOM, "{err} {drift}: {worst}");
        }
    }

    /// The rate of a LIS2DW12 at rest over 65 s, measured on a Sovol Zero:
    /// ppm of the period in each 2 s, a swing of 380 ppm among them. No line
    /// holds, and the joined ones stay inside their stated error, at the
    /// chip's own rate and close to the nominal one.
    #[test]
    fn times_follow_a_rate_that_wanders() {
        const PPM: [i32; 32] = [
            85, -5, 245, 210, 120, 155, 110, 220, 195, 245, 250, 205, 245, -135, -205, -245, -215,
            -150, -230, -120, -90, -45, -90, -145, -50, -100, -55, -110, -10, -40, -145, -90,
        ];
        for err in [-0.0063, 0.0, 0.0003, 0.02] {
            let n = 102_000u64;
            let mut at = vec![1000.0];
            for k in 1..n + 200 {
                let ppm = PPM[(k as usize / 3200).min(PPM.len() - 1)];
                at.push(at[k as usize - 1] + NOM / (1.0 + err) * (1.0 + f64::from(ppm) * 1e-6));
            }
            let taken = |k: u64| at[k as usize];
            let b = stream_batches_at(n, taken, 50_000.0, 200.0, 1000, |i| {
                if i % 11 == 5 { 100_000.0 } else { 0.0 }
            });
            let mut s = AccelStream::new(0, 1000);
            for x in &b {
                s.push(x).unwrap();
            }
            let line = s.fit(&nom()).unwrap();
            let (t, reads) = s.times(0, u64::MAX, &nom()).unwrap();
            assert_eq!(reads.len(), b.len(), "every read once");
            assert!(reads.windows(2).all(|w| w[0].tick < w[1].tick));
            assert_eq!(reads.len(), t.fit.reads + t.fit.late);
            let mut worst = 0.0f64;
            for x in s.samples() {
                let (tick, error) = t.at(x.index);
                let e = (tick - taken(x.index)).abs();
                assert!(e <= error, "{err} {}: {e} > {error}", x.index);
                assert!(error <= t.fit.error + 1e-6);
                worst = worst.max(e);
            }
            println!(
                "{err}: one line {:.0} ticks, joined {:.0}, worst {worst:.0}",
                line.error, t.fit.error
            );
            assert!(line.error > 3.0 * NOM, "{err}: {line:?}");
            assert!(t.fit.error < NOM, "{err}: {:?}", t.fit);
        }
    }

    /// The rate goes up and down as fast as is allowed for, at rates where
    /// the reads leave much open and one line would seem to fit them well.
    #[test]
    fn times_hold_their_error_at_the_fastest_drift() {
        for (hz, err) in [800.0, 1600.0, 3200.0]
            .into_iter()
            .flat_map(|hz| [0.0, 1e-4, -3e-4, -0.0063].map(|e| (hz, e)))
        {
            let nom = Nominal::new(10e6, hz);
            let (mut worst, mut bound) = (0.0f64, 0.0f64);
            for (ramp_s, phase) in [2.0, 4.0, 8.0]
                .into_iter()
                .flat_map(|r| [0.0, 0.3, 0.6, 0.9].map(|p| (r, p)))
            {
                let n = (24.0 * hz) as u64;
                let mut at = vec![1000.0 + phase * nom.period];
                for k in 1..n + 200 {
                    let x = (k as f64 / hz / ramp_s + phase * 2.0).rem_euclid(2.0);
                    let drift = DRIFT * ramp_s * (x.min(2.0 - x) - 0.5);
                    at.push(at[k as usize - 1] + nom.period / (1.0 + err) * (1.0 + drift));
                }
                let taken = |k: u64| at[k as usize];
                let poll = 8.0 * nom.period;
                let mut s = AccelStream::new(0, 1000);
                for x in &stream_batches_at(n, taken, poll, 200.0, 1000, |_| 0.0) {
                    s.push(x).unwrap();
                }
                let (t, _) = s.times(0, u64::MAX, &nom).unwrap();
                for x in s.samples() {
                    let (tick, error) = t.at(x.index);
                    let e = (tick - taken(x.index)).abs();
                    assert!(
                        e <= error,
                        "{hz} Hz {err} ramp {ramp_s} s phase {phase}, sample {}: {e} > {error}",
                        x.index
                    );
                    worst = worst.max(e);
                }
                bound = bound.max(t.fit.error);
            }
            println!("{hz} Hz {err}: worst {worst:.0} ticks, bound {bound:.0}");
            assert!(bound < 0.5 * nom.period + 3500.0, "{hz} {err}: {bound}");
        }
    }

    /// A steady chip has its mean rate and a small error, a stretch of one
    /// batch or a few too.
    #[test]
    fn times_of_a_steady_rate_and_of_short_stretches() {
        for (n, err) in [(64_000, 0.007), (64_000, 0.0), (8, 0.007), (400, -0.01)] {
            let period = NOM / (1.0 + err);
            let taken = |k: u64| 1000.0 + period * (k + 1) as f64;
            let mut s = AccelStream::new(0, 1000);
            for x in &stream_batches(n, period, 50_000.0, 200.0, 1000, |_| 0.0) {
                s.push(x).unwrap();
            }
            let (t, reads) = s.times(0, u64::MAX, &nom()).unwrap();
            assert_eq!(reads.len() as u64, n / 8);
            for k in 0..n {
                let (tick, error) = t.at(k);
                assert!((tick - taken(k)).abs() <= error, "{n} {err} {k}");
            }
            if n > 1000 {
                assert!((t.fit.period / period - 1.0).abs() < 2e-5, "{:?}", t.fit);
                assert!(t.fit.error < NOM, "{:?}", t.fit);
            }
        }
        let none = AccelStream::new(0, 0);
        assert!(none.times(0, u64::MAX, &nom()).is_none());
    }

    /// The samples of a poll that came seconds late are timed live over more
    /// than the window's length.
    #[test]
    fn a_live_fit_holds_after_a_poll_seconds_late() {
        for (err, gap) in [(0.0, 3.0), (-0.0063, 3.0), (0.0, 3.9), (-0.0063, 3.9)] {
            let n = 24_000u64;
            let at = |k: u64| {
                let x = (k + 1) as f64;
                1000.0 + NOM / (1.0 + err) * (x + DRIFT / 1600.0 * x * x / 2.0)
            };
            let mut s = AccelStream::new(0, 1000);
            for x in &stream_batches_at(n, at, 50_000.0, 200.0, 1000, |_| 0.0) {
                s.push(x).unwrap();
            }
            let from = n - 1 - (gap * 1600.0) as u64;
            let f = s.fit_latest(0, from, n - 1, &nom()).unwrap();
            for k in from..n {
                let e = (f.tick_of(k) - at(k)).abs();
                assert!(e <= f.error, "{err} {gap} {k}: {e} {f:?}");
            }
        }
    }

    #[test]
    fn a_refused_empty_batch_records_no_gap() {
        // Review F5 (experiment E1).
        let b = stream_batches(64, NOM, 50_000.0, 200.0, 0, |_| 0.0);
        let mut s = AccelStream::new(0, 0);
        s.push(&b[0]).unwrap();
        let mut e = b[2];
        e.count = 0;
        assert_eq!(s.push(&e), Err(AccelRefused::NotNewer));
        assert!(s.gaps().is_empty(), "unchanged: {:?}", s.gaps());
        s.push(&b[2]).unwrap();
        assert_eq!(s.lost(), 8, "only 8..16 is missing");
        assert_eq!(s.gaps().len(), 1);
    }

    #[test]
    fn a_new_stream_ends_the_old_one_and_is_never_spliced() {
        // A device that started a new stream mid-stream (another id,
        // indices from 0 again, ticks going on): the stream ends at its
        // first batch.
        let b = stream_batches(800, NOM, 50_000.0, 200.0, 0, |_| 0.0);
        let mut s = AccelStream::new(0, 0);
        for x in &b[..50] {
            s.push(x).unwrap();
        }
        let next = |x: &AccelBatch| AccelBatch {
            stream: 2,
            tick: (x.read_tick() + 10_000_000).to_le_bytes(),
            ..*x
        };
        // A duplicate of the newest batch, or a late copy, is only refused.
        assert_eq!(s.push(&b[49]), Err(AccelRefused::NotNewer));
        assert_eq!(s.push(&b[10]), Err(AccelRefused::NotNewer));
        assert_eq!(s.ended(), None);
        assert_eq!(s.push(&next(&b[0])), Err(AccelRefused::NewStream));
        assert_eq!(s.ended(), Some(AccelEnd::NewStream));
        for x in &b[1..60] {
            assert_eq!(s.push(&next(x)), Err(AccelRefused::Ended));
        }
        assert_eq!(s.samples().len(), 400, "nothing of the new stream taken");
        assert!(s.samples().iter().all(|x| x.raw[0] as u64 == x.index));
        // Experiment E2 at this level: a stale batch of an earlier stream
        // (id 1, index 4000) taken first by an assembler that was not told
        // its id, then the new stream's: the new stream ends it. Told the
        // id, the assembler refuses the stale one and takes the new stream.
        // The client drops such stale batches at a start
        // (`Client::accel_start`), so a started stream never sees this.
        let mut s = AccelStream::new(0, 0);
        let mut stale = b[0];
        stale.first = 4000;
        s.push(&stale).unwrap();
        assert_eq!(s.push(&next(&b[0])), Err(AccelRefused::NewStream));
        assert_eq!(s.ended(), Some(AccelEnd::NewStream));
        let mut s = AccelStream::new(0, 0).with_stream(2);
        assert_eq!(s.push(&stale), Err(AccelRefused::OtherStream));
        s.push(&next(&b[0])).unwrap();
        assert_eq!(s.samples()[0].index, 0);
        assert!(s.gaps().is_empty());
    }

    /// A batch of stream `stream` at `first` read at `tick` (3200 Hz at
    /// 10 MHz: 25 000 ticks per batch).
    fn batch(stream: u8, first: u16, tick: u32) -> AccelBatch {
        AccelBatch {
            accel: 0,
            stream,
            first,
            dropped: 0,
            left: 0,
            status: AccelStatus::Ok,
            tick: tick.to_le_bytes(),
            count: 8,
            data: [[0; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN],
        }
    }

    #[test]
    fn a_restart_or_a_reboot_is_told_apart_at_every_phase_of_the_index_space() {
        // Delta review D4: a stream of `old` batches (8 samples each, ticks
        // 25 000 apart from near the u32 wrap), then a new stream (another
        // id) whose first batch has index 0 (a restart: its tick follows;
        // a reboot: the tick restarted, older or, across the tick wrap,
        // newer). Every phase of the 65 536-sample index space, the half
        // (4096 batches) and the full wrap (8192) exactly and around them,
        // and well past them (a 120 s stream at 3200 Hz is 48 000 batches).
        let mut phases: Vec<u32> = (1..64).map(|k| k * 128 + 3).collect();
        for p in [
            4095, 4096, 4097, 8191, 8192, 8193, 12_288, 16_384, 24_576, 48_000,
        ] {
            phases.push(p);
        }
        for told in [false, true] {
            for &old in &phases {
                let tick0 = 0xFFF0_0000u32;
                let tick_of = |i: u32| tick0.wrapping_add(i.wrapping_mul(25_000));
                let fresh = || {
                    let s = AccelStream::new(0, u64::from(tick0));
                    if told { s.with_stream(1) } else { s }
                };
                let mut s = fresh();
                for i in 0..old {
                    s.push(&batch(1, (i * 8) as u16, tick_of(i))).unwrap();
                }
                let n = s.samples().len();
                assert_eq!(n as u32, old * 8);
                assert!(s.gaps().is_empty(), "{old}: the old stream wraps whole");
                // A restart: the new stream's first batch one batch later
                // (the same index a continuation would have at the full
                // wrap) and at any index.
                for (first, after) in [(0u16, 1u32), ((old * 8) as u16, 1), (12_345, 3)] {
                    let mut t = s.clone();
                    let r = t.push(&batch(2, first, tick_of(old - 1 + after)));
                    assert_eq!(r, Err(AccelRefused::NewStream), "{old} {first}");
                    assert_eq!(t.ended(), Some(AccelEnd::NewStream));
                    assert_eq!(t.samples().len(), n, "nothing spliced");
                }
                // A reboot with the device tick restarted: older-looking
                // ticks are refused, never taken; the stream goes on.
                let mut t = s.clone();
                let r = t.push(&batch(2, 0, tick_of(old - 1).wrapping_sub(1_000_000)));
                assert_eq!(r, Err(AccelRefused::OtherStream), "{old}");
                assert_eq!((t.ended(), t.samples().len()), (None, n));
                // The old stream's own next batch is still a continuation,
                // across the wrap too.
                t.push(&batch(1, (old * 8) as u16, tick_of(old))).unwrap();
                assert!(t.gaps().is_empty(), "{old}");
                assert_eq!(t.samples().last().unwrap().index, u64::from(old) * 8 + 7);
            }
        }
    }
}
