// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Accelerometer stream on the host: batches to indexed samples with
//! timestamps (`docs/resonance-measurement-proposal.md` 3.4).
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
//! * the batches that flagged a chip FIFO overflow (samples lost in the chip
//!   before any index was given: the indices show nothing, the flag does);
//! * the read times of the batches whose read emptied the FIFO
//!   (`left == 0`, review F18), from which [`AccelStream::fit`] gives the
//!   real sample period and the tick of every sample.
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

use kiseki_proto::{AccelBatch, AccelKind, AccelRange, AccelStatus, extend_tick};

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
    /// Bound on the error of [`AccelFit::tick_of`] (device ticks): one
    /// sample period (a read that emptied the FIFO came at most a period
    /// plus its read time after the newest sample) plus the fit's residual
    /// spread over every read it used (up to two nominal periods: reads
    /// further above the line are left out as late). Converting to host
    /// time adds the device clock model's uncertainty
    /// (`ClockModel::uncertainty`).
    pub error: f64,
    /// The residual spread above the line over the reads used, ticks (the
    /// part of [`AccelFit::error`] beyond one period).
    pub spread: f64,
    /// Reads left out of the slope as late (more than two nominal periods
    /// above the line).
    pub late: usize,
}

/// One read of a fit ([`AccelStream::fit_range_reads`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitRead {
    /// Index of the newest sample at the read.
    pub index: u64,
    /// Extended device tick of the read.
    pub tick: u64,
    /// Ticks above the fitted line (`tick - AccelFit::tick_of(index)`; at
    /// least 0).
    pub residual: f64,
    /// Left out of the slope as late.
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
    /// (index of the newest sample at the read, extended read tick) of
    /// every batch with `left == 0`.
    reads: Vec<(u64, u64)>,
    overflows: Vec<u64>,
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
            if b.left == 0 {
                self.reads.push((first + n as u64 - 1, tick));
            }
        }
        if b.status == AccelStatus::Overflow {
            self.overflows.push(first);
        }
        if b.status.terminal() {
            self.end = Some(AccelEnd::Device(b.status));
        }
        Ok(())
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

    /// First index of every batch that flagged a chip FIFO overflow.
    pub fn overflows(&self) -> &[u64] {
        &self.overflows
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

    /// Fit `tick = t0 + period x index` to the reads that emptied the FIFO,
    /// given the nominal period (device ticks per sample) as a sanity
    /// bound: least squares for the slope, then the line moved down to the
    /// earliest read (each such read comes after its newest sample, by up
    /// to a period plus the read time; late polls only add delay), with
    /// reads more than two nominal periods above the line left out of the
    /// slope (late polls). `None` with fewer than two usable reads or a
    /// slope more than 10 % off nominal.
    pub fn fit(&self, nominal_period: f64) -> Option<AccelFit> {
        self.fit_range(0, u64::MAX, nominal_period)
    }

    /// [`AccelStream::fit`] over the reads of the samples with an index in
    /// `lo..hi` only: a stretch between two chip FIFO overflows
    /// ([`AccelStream::overflows`]), whose indices no longer follow one line
    /// across the overflow (samples were lost before any index was given).
    pub fn fit_range(&self, lo: u64, hi: u64, nominal_period: f64) -> Option<AccelFit> {
        self.fit_range_reads(lo, hi, nominal_period).map(|(f, _)| f)
    }

    /// [`AccelStream::fit_range`] with every read of the range: its
    /// residual from the fitted line and whether it was left out as late.
    pub fn fit_range_reads(
        &self,
        lo: u64,
        hi: u64,
        nominal_period: f64,
    ) -> Option<(AccelFit, Vec<FitRead>)> {
        let reads: Vec<(u64, u64)> = self
            .reads
            .iter()
            .copied()
            .filter(|&(k, _)| k >= lo && k < hi)
            .collect();
        let pts: Vec<(f64, f64)> = reads.iter().map(|&(k, t)| (k as f64, t as f64)).collect();
        // The reads the slope uses: every one at first, the late ones left
        // out over up to three passes.
        let mut keep = vec![true; pts.len()];
        let used = |keep: &[bool]| -> Vec<(f64, f64)> {
            pts.iter()
                .zip(keep)
                .filter(|(_, k)| **k)
                .map(|(p, _)| *p)
                .collect()
        };
        let mut line = None;
        for _ in 0..3 {
            let use_ = used(&keep);
            if use_.len() < 2 {
                return None;
            }
            let (a, p) = lsq(&use_)?;
            line = Some((a, p));
            let mut changed = false;
            for (i, &(k, t)) in pts.iter().enumerate() {
                if keep[i] && t - (a + p * k) > 2.0 * nominal_period {
                    keep[i] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let (_, p) = line?;
        if p.is_nan() || p <= 0.0 || (p / nominal_period - 1.0).abs() > 0.1 {
            return None;
        }
        // Lowest residual over every read: the read closest after its sample.
        let t0 = pts
            .iter()
            .map(|&(k, t)| t - p * k)
            .fold(f64::INFINITY, f64::min);
        let spread = used(&keep)
            .iter()
            .map(|&(k, t)| t - p * k - t0)
            .fold(0.0f64, f64::max);
        let n_used = keep.iter().filter(|k| **k).count();
        let out = reads
            .iter()
            .zip(&keep)
            .map(|(&(k, t), &kept)| FitRead {
                index: k,
                tick: t,
                residual: t as f64 - p * k as f64 - t0,
                late: !kept,
            })
            .collect();
        Some((
            AccelFit {
                t0,
                period: p,
                reads: n_used,
                error: p + spread,
                spread,
                late: reads.len() - n_used,
            },
            out,
        ))
    }

    /// The newest read tick (extended) seen, to extend a later stream's.
    pub fn last_tick(&self) -> Option<u64> {
        self.last_tick
    }

    /// Ticks of the batches (for diagnostics): the reads used by the fit.
    pub fn reads(&self) -> &[(u64, u64)] {
        &self.reads
    }
}

/// Least squares `t = a + p k`.
fn lsq(pts: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = pts.len() as f64;
    let mk = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let mt = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for &(k, t) in pts {
        sxy += (k - mk) * (t - mt);
        sxx += (k - mk) * (k - mk);
    }
    if sxx <= 0.0 {
        return None;
    }
    let p = sxy / sxx;
    Some((mt - p * mk, p))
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
            while avail < n_samples && taken(avail) <= t_poll {
                avail += 1;
            }
            let n = avail.saturating_sub(next);
            for j in 0..n {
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

    #[test]
    fn the_fit_finds_the_real_rate_of_a_sensor_off_nominal() {
        for err in [0.007, -0.01, 0.0] {
            let period = NOM / (1.0 + err);
            // 20 s of samples, polls every 5 ms, 2 µs reads, ticks near the
            // u32 wrap.
            let start = 0xFFF0_0000u64;
            let b = stream_batches(32_000, period, 50_000.0, 20.0, start, |_| 0.0);
            let mut s = AccelStream::new(0, start);
            for x in &b {
                s.push(x).unwrap();
            }
            assert_eq!(s.samples().len(), 32_000);
            assert!(s.gaps().is_empty());
            let f = s.fit(NOM).unwrap();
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
                assert!(f.tick_of(k) >= truth - 1.0, "never before the sample");
            }
            assert!(f.error <= 2.0 * period);
            assert!((f.rate_hz(10e6) - 1600.0 * (1.0 + err)).abs() < 0.1);
        }
    }

    #[test]
    fn late_polls_do_not_bend_the_fit() {
        let period = NOM / 1.007;
        // Every 7th poll 12 ms late (FIFO near full, still no overflow).
        let b = stream_batches(16_000, period, 50_000.0, 20.0, 1000, |i| {
            if i % 7 == 3 { 120_000.0 } else { 0.0 }
        });
        let mut s = AccelStream::new(0, 1000);
        for x in &b {
            s.push(x).unwrap();
        }
        let f = s.fit(NOM).unwrap();
        assert!((f.period / period - 1.0).abs() < 1e-5);
        let truth = 1000.0 + period * 8001.0;
        assert!((f.tick_of(8000) - truth).abs() <= f.error);
        // The reads with their residuals: the late ones flagged and
        // counted, the earliest on the line, the spread the largest
        // residual of those used.
        let (g, reads) = s.fit_range_reads(0, u64::MAX, NOM).unwrap();
        assert_eq!(g, f);
        assert_eq!(reads.len(), s.reads().len());
        assert_eq!(reads.len(), f.reads + f.late);
        assert!(f.late > 0, "{f:?}");
        assert_eq!(reads.iter().filter(|r| r.late).count(), f.late);
        let min = reads.iter().map(|r| r.residual).fold(f64::MAX, f64::min);
        assert!(min.abs() < 1e-6, "{min}");
        let max_used = reads
            .iter()
            .filter(|r| !r.late)
            .map(|r| r.residual)
            .fold(0.0, f64::max);
        assert!((max_used - f.spread).abs() < 1e-6);
        assert!((f.error - f.period - f.spread).abs() < 1e-6);
        for r in reads.iter().filter(|r| r.late) {
            assert!(r.residual > 2.0 * NOM, "{r:?}");
        }
    }

    #[test]
    fn lost_and_duplicate_batches_are_counted_never_reordered() {
        let b = stream_batches(800, NOM, 50_000.0, 20.0, 0, |_| 0.0);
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
        let b = stream_batches(70_000, NOM, 50_000.0, 20.0, 0, |_| 0.0);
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
        assert!(s.fit(NOM).is_none(), "one read is not a fit");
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
    /// error, and (`straight`: a constant rate) never before the sample was
    /// taken. A drifting rate bends the truth away from any line, so the
    /// line moved down to the lowest read can pass under it elsewhere; the
    /// stated error still covers that (the spread holds the bend).
    fn check_fit(
        s: &AccelStream,
        taken: impl Fn(u64) -> f64,
        straight: bool,
        what: &str,
    ) -> AccelFit {
        let f = s.fit(NOM).unwrap();
        let mut worst = 0.0f64;
        for x in s.samples() {
            let truth = taken(x.index);
            let e = f.tick_of(x.index) - truth;
            worst = worst.max(e.abs());
            assert!(e.abs() <= f.error, "{what} {}: {e} > {}", x.index, f.error);
            assert!(
                !straight || e >= -1.0,
                "{what} {}: before the sample ({e})",
                x.index
            );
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
            let b = stream_batches_at(16_000, at, 50_000.0, 20.0, start, |_| 0.0);
            let mut s = AccelStream::new(0, start);
            for x in &b {
                s.push(x).unwrap();
            }
            let f = check_fit(&s, at, true, &format!("{err}"));
            assert!((f.period / period - 1.0).abs() < 1e-5);
        }
        // The longest stream the device runs (ACCEL_STREAM_MAX_S, 120 s) at
        // 1600 Hz with the chip's rate drifting by 20 ppm over it (a few
        // kelvin), and late polls: the line bends by
        // about 20e-6 x 192000 / 8 = 0.5 period at most from its best
        // straight fit, which the stated error (period + spread) covers.
        let period = NOM / 1.007;
        let n = 192_000u64;
        let drift = 20e-6;
        let at = |k: u64| {
            let x = k as f64;
            1000.0 + period * ((x + 1.0) + drift * x * x / (2.0 * n as f64))
        };
        let b = stream_batches_at(n, at, 50_000.0, 20.0, 1000, |i| {
            if i % 11 == 5 { 100_000.0 } else { 0.0 }
        });
        let mut s = AccelStream::new(0, 1000);
        for x in &b {
            s.push(x).unwrap();
        }
        assert_eq!(s.samples().len() as u64, n);
        let f = check_fit(&s, at, false, "drift");
        assert!(f.error <= 3.0 * period, "{}", f.error);
    }

    #[test]
    fn a_refused_empty_batch_records_no_gap() {
        // Review F5 (experiment E1).
        let b = stream_batches(64, NOM, 50_000.0, 20.0, 0, |_| 0.0);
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
        let b = stream_batches(800, NOM, 50_000.0, 20.0, 0, |_| 0.0);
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
