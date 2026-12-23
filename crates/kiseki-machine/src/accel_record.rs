// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A raw accelerometer recording at rest (`accel.record`, K-635): one
//! named accelerometer configured at a given rate and range, its stream
//! recorded for a given time, nothing moved. For the hardware tests of a
//! sensor and its link: the samples with their summary (per-axis mean and
//! noise, the raw words' low bits, gaps, overflows, batch statuses), the
//! sample times ([`AccelStream::times`]) over the whole stream and per
//! stretch between FIFO overflows, and every device clock model's
//! uncertainty over the recording.
//!
//! Allowed in every state with the devices up (motors released or
//! enabled), never during a resonance measurement or with motion queued.
//! While it streams [`Inner::recording`] is set and every motion command
//! (and a resonance measurement) is refused, as during a measurement.
//! The stream is stopped on every exit; the device ends it on its own at
//! its time limit should the stop not get through.

use crate::machine::Inner;
use crate::measure::{AlignBound, ClockTrack, align_bound};
use crate::{Machine, MachineError, State};
use kiseki_host::accel::{AccelEnd, AccelFit, AccelGap, AccelStream, FitRead, Nominal, raw_to_g};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate, AccelStatus};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How often the recording takes the batches and reads the clock models.
pub(crate) const POLL: Duration = Duration::from_millis(50);
/// A stream that sends nothing for this long has stopped: the recording
/// ends.
pub const RECORD_SILENT: Duration = Duration::from_secs(2);
/// Batches still arriving after the stop are taken for this long.
pub(crate) const DRAIN: Duration = Duration::from_millis(100);

/// What a recording is asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct AccelRecordRequest {
    /// The accelerometer's config name.
    pub accel: String,
    /// Output data rate, Hz: 800, 1600 or 3200.
    pub rate_hz: u16,
    /// Range, ±g: 2, 4, 8 or 16.
    pub range_g: u8,
    /// How long to record, s (above 0, at most the device's stream limit
    /// [`kiseki_proto::ACCEL_STREAM_MAX_S`]).
    pub seconds: f64,
}

/// Per-axis figures of the samples.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AxisStats {
    /// Mean, g.
    pub mean_g: [f64; 3],
    /// RMS about the mean (the noise at rest), g.
    pub rms_g: [f64; 3],
    /// Low bits zero in every raw word (16 when every word is 0): a
    /// left-justified 14-bit chip shows 2.
    pub low_zero_bits: [u8; 3],
    /// Lowest and highest raw word.
    pub raw_min: [i16; 3],
    /// Highest raw word.
    pub raw_max: [i16; 3],
}

/// The fit of one stretch of indices between chip FIFO overflows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordStretch {
    /// First index (0, or the first after an overflow).
    pub from: u64,
    /// One past the last index (`None`: to the end of the stream).
    pub to: Option<u64>,
    /// Samples in it.
    pub samples: u64,
    /// The fit (`None`: no read, or the chip more than 12 % off nominal).
    pub fit: Option<AccelFit>,
}

/// One sample with its device tick from its stretch's fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordedSample {
    /// Index since the stream started.
    pub index: u64,
    /// Device tick (extended, fractional) from its stretch's fit; `None`
    /// when the stretch had no fit.
    pub tick: Option<f64>,
    /// X, Y, Z raw as the chip gave them.
    pub raw: [i16; 3],
}

/// One batch's read, against its stretch's fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordedRead {
    /// Index of the newest sample in the FIFO at its poll.
    pub index: u64,
    /// Extended device tick of the read.
    pub tick: u64,
    /// Ticks from that sample to the poll ([`FitRead::residual`]; `None`:
    /// no fit).
    pub residual: Option<f64>,
    /// Left out of its stretch's fit as late.
    pub late: bool,
}

/// One device clock model's uncertainty over the recording.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockSpan {
    /// The device's name.
    pub device: String,
    /// It carries the accelerometer.
    pub accel: bool,
    /// At the stream's start.
    pub start: Duration,
    /// At its end.
    pub end: Duration,
    /// The largest seen (every 50 ms).
    pub max: Duration,
    /// When that was, s after the start.
    pub max_at_s: f64,
}

/// A finished recording.
#[derive(Debug, Clone, PartialEq)]
pub struct AccelRecording {
    /// The accelerometer's config name.
    pub accel: String,
    /// Its device's name.
    pub device: String,
    /// The chip configured.
    pub kind: AccelKind,
    /// The chip id as it answered the configuration.
    pub chip_id: u8,
    /// Nominal rate, Hz.
    pub rate_hz: u16,
    /// Range, ±g.
    pub range_g: u8,
    /// Asked, s.
    pub seconds_asked: f64,
    /// Recorded (host time from the start to the stop), s.
    pub seconds: f64,
    /// The device's tick rate, Hz.
    pub tick_rate_hz: f64,
    /// How the recording ended.
    pub end: String,
    /// Batches taken.
    pub batches: u64,
    /// Batches by status (`Ok`, `Overflow`, ...), only those seen.
    pub statuses: Vec<(String, u64)>,
    /// Batches refused (duplicate, stale, another stream).
    pub refused: u64,
    /// Every gap in the indices.
    pub gaps: Vec<AccelGap>,
    /// The first sample after every chip FIFO overflow.
    pub overflows: Vec<u64>,
    /// The samples' figures.
    pub stats: AxisStats,
    /// The fit over the whole stream: with overflows one line through all of
    /// it, else its one stretch's.
    pub whole: Option<AccelFit>,
    /// The fit per stretch between overflows (one stretch without any).
    pub stretches: Vec<RecordStretch>,
    /// Every sample.
    pub samples: Vec<RecordedSample>,
    /// Every read the fits use.
    pub reads: Vec<RecordedRead>,
    /// Every device's clock model (the accelerometer's first).
    pub clocks: Vec<ClockSpan>,
    /// The alignment bound `resonance.measure` would use, by the clock
    /// models as they were while the samples came.
    pub align: AlignBound,
}

impl AccelRecording {
    /// Samples missing in the gaps.
    pub fn lost(&self) -> u64 {
        self.gaps.iter().map(|g| g.count).sum()
    }

    /// Of those, dropped by the device itself.
    pub fn device_dropped(&self) -> u64 {
        self.gaps.iter().map(|g| g.device_dropped).sum()
    }
}

fn rate_of(hz: u16) -> Option<AccelRate> {
    [AccelRate::Hz800, AccelRate::Hz1600, AccelRate::Hz3200]
        .into_iter()
        .find(|r| r.hz() == hz)
}

fn range_of(g: u8) -> Option<AccelRange> {
    [
        AccelRange::G2,
        AccelRange::G4,
        AccelRange::G8,
        AccelRange::G16,
    ]
    .into_iter()
    .find(|r| r.g() == g)
}

fn status_slot(s: AccelStatus) -> usize {
    match s {
        AccelStatus::Ok => 0,
        AccelStatus::Overflow => 1,
        AccelStatus::Bus => 2,
        AccelStatus::NotConfigured => 3,
        AccelStatus::TimeLimit => 4,
        AccelStatus::TriggerArmed => 5,
    }
}

const STATUS_NAMES: [&str; 6] = [
    "ok",
    "overflow",
    "bus error",
    "not configured",
    "time limit",
    "trigger armed",
];

/// The per-axis figures of `samples` (raw counts of `kind` at `range`).
pub fn axis_stats(kind: AccelKind, range: AccelRange, samples: &[RecordedSample]) -> AxisStats {
    let mut st = AxisStats::default();
    if samples.is_empty() {
        return st;
    }
    let n = samples.len() as f64;
    let mut sum = [0.0f64; 3];
    let mut or = [0u16; 3];
    st.raw_min = [i16::MAX; 3];
    st.raw_max = [i16::MIN; 3];
    for s in samples {
        let g = raw_to_g(kind, range, s.raw);
        for a in 0..3 {
            sum[a] += g[a];
            or[a] |= s.raw[a] as u16;
            st.raw_min[a] = st.raw_min[a].min(s.raw[a]);
            st.raw_max[a] = st.raw_max[a].max(s.raw[a]);
        }
    }
    st.mean_g = sum.map(|v| v / n);
    let mut sq = [0.0f64; 3];
    for s in samples {
        let g = raw_to_g(kind, range, s.raw);
        for a in 0..3 {
            sq[a] += (g[a] - st.mean_g[a]).powi(2);
        }
    }
    st.rms_g = sq.map(|v| (v / n).sqrt());
    st.low_zero_bits = or.map(|v| v.trailing_zeros().min(16) as u8);
    st
}

/// The fits, the timed samples and the reads of a stream, and for every
/// sample with a time: its stretch's first index, how far its tick can be
/// off, and the tick.
#[allow(clippy::type_complexity)]
fn timing(
    stream: &AccelStream,
    nominal: &Nominal,
) -> (
    Option<AccelFit>,
    Vec<RecordStretch>,
    Vec<RecordedSample>,
    Vec<RecordedRead>,
    Vec<(u64, f64, f64)>,
) {
    let mut bounds = vec![0u64];
    bounds.extend(stream.overflows().iter().copied().filter(|&o| o > 0));
    bounds.push(u64::MAX);
    let mut stretches = Vec::new();
    let mut samples = Vec::with_capacity(stream.samples().len());
    let mut reads = Vec::new();
    let mut timed = Vec::with_capacity(stream.samples().len());
    for w in bounds.windows(2) {
        let (lo, hi) = (w[0], w[1]);
        let times = stream.times(lo, hi, nominal);
        let fit = times.as_ref().map(|(t, _)| t.fit);
        let mut n = 0u64;
        for s in stream
            .samples()
            .iter()
            .filter(|s| s.index >= lo && s.index < hi)
        {
            n += 1;
            let at = times.as_ref().map(|(t, _)| t.at(s.index));
            timed.extend(at.map(|(tick, error)| (lo, error, tick)));
            samples.push(RecordedSample {
                index: s.index,
                tick: at.map(|a| a.0),
                raw: s.raw,
            });
        }
        match times {
            Some((_, rs)) => reads.extend(rs.iter().map(|r: &FitRead| RecordedRead {
                index: r.index,
                tick: r.tick,
                residual: Some(r.residual),
                late: r.late,
            })),
            None => {
                let rs = stream.reads(lo, hi).into_iter();
                reads.extend(rs.map(|(index, tick)| RecordedRead {
                    index,
                    tick,
                    residual: None,
                    late: false,
                }));
            }
        }
        stretches.push(RecordStretch {
            from: lo,
            to: (hi != u64::MAX).then_some(hi),
            samples: n,
            fit,
        });
    }
    let whole = match stretches.as_slice() {
        [one] => one.fit,
        _ => stream.fit(nominal),
    };
    (whole, stretches, samples, reads, timed)
}

pub(crate) fn end_text(e: AccelEnd) -> String {
    match e {
        AccelEnd::Device(AccelStatus::TimeLimit) => {
            "the device ended the stream at its time limit".into()
        }
        AccelEnd::Device(AccelStatus::Bus) => {
            "the accelerometer reported a bus error (the device stopped the stream)".into()
        }
        AccelEnd::Device(AccelStatus::NotConfigured) => {
            "the accelerometer lost its configuration (device reset?)".into()
        }
        AccelEnd::Device(AccelStatus::TriggerArmed) => {
            "a trigger armed on the device ended the stream".into()
        }
        AccelEnd::Device(s) => format!("the stream ended ({s:?})"),
        AccelEnd::NewStream => {
            "the device started another stream (it rebooted?): the recording ends there".into()
        }
    }
}

/// Batches taken, by status, and when the last arrived.
struct Tally {
    batches: u64,
    statuses: [u64; 6],
    last_batch: std::time::Instant,
}

/// Stops the stream on every exit.
pub(crate) struct Streaming<'a> {
    pub m: &'a Machine,
    pub dev: usize,
    pub idx: u8,
}

/// A stream that was started ([`Machine::accel_begin`]).
pub(crate) struct Begun {
    pub dev: usize,
    pub idx: u8,
    pub kind: AccelKind,
    pub range: AccelRange,
    pub device: String,
    pub chip_id: u8,
    pub sid: u8,
    pub near: u64,
    pub tick_rate: f64,
}

impl Drop for Streaming<'_> {
    fn drop(&mut self) {
        // Best effort: the device ends the stream at its own time limit.
        let mut g = self.m.inner.lock();
        g.recording = false;
        let live = g.streaming.take().is_some();
        let c = &mut g.devs[self.dev].client;
        if live {
            // Moves may run: waiting for the answer, or for one that is
            // lost, would hold the machine from them.
            let _ = c.send_accel_stop(self.idx);
        } else {
            let _ = c.accel_stop(self.idx);
        }
    }
}

impl Inner {
    /// Whether a recording may start now; the accelerometer's index in the
    /// config.
    fn accel_record_check(&self, req: &AccelRecordRequest) -> Result<usize, MachineError> {
        match &self.state {
            State::Connected | State::Configured | State::Ready => {}
            State::Faulted(r) => return Err(MachineError::Faulted(r.clone())),
            s => {
                return Err(MachineError::State {
                    op: "record the accelerometer",
                    state: s.clone(),
                });
            }
        }
        if self.measuring {
            return Err(MachineError::Refused(
                "accel record: a resonance measurement is running".into(),
            ));
        }
        if self.recording || self.streaming.is_some() {
            return Err(MachineError::Refused(
                "accel record: another recording is running".into(),
            ));
        }
        if self.engine.active() || !self.queue.lock().pending.is_empty() || !self.queue.lock().idle
        {
            return Err(MachineError::Refused(
                "accel record: motion is queued (a recording runs at rest: wait for the moves to finish)"
                    .into(),
            ));
        }
        let acc = self
            .cfg
            .accelerometers
            .iter()
            .position(|a| a.name == req.accel)
            .ok_or_else(|| {
                let names: Vec<&str> = self
                    .cfg
                    .accelerometers
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect();
                MachineError::Refused(if names.is_empty() {
                    format!(
                        "accel record: no accelerometer `{}`: the config has none",
                        req.accel
                    )
                } else {
                    format!(
                        "accel record: no accelerometer `{}` in the config (it has: {})",
                        req.accel,
                        names.join(", ")
                    )
                })
            })?;
        let max = f64::from(kiseki_proto::ACCEL_STREAM_MAX_S);
        if !(req.seconds.is_finite() && req.seconds > 0.0 && req.seconds <= max) {
            return Err(MachineError::Refused(format!(
                "accel record: {} s: give a duration above 0 and at most the stream's {max:.0} s limit",
                req.seconds
            )));
        }
        Ok(acc)
    }
}

impl Machine {
    /// Configure and start accelerometer `req.accel`, at rest. `live`: the
    /// thread that may move the machine while it streams (`None`: nobody).
    /// Ended by dropping a [`Streaming`].
    pub(crate) fn accel_begin(
        &self,
        req: &AccelRecordRequest,
        live: Option<std::thread::ThreadId>,
    ) -> Result<Begun, MachineError> {
        let rate = rate_of(req.rate_hz).ok_or_else(|| {
            MachineError::Refused(format!(
                "accel record: rate {} Hz: give 800, 1600 or 3200",
                req.rate_hz
            ))
        })?;
        let range = range_of(req.range_g).ok_or_else(|| {
            MachineError::Refused(format!(
                "accel record: range {} g: give 2, 4, 8 or 16",
                req.range_g
            ))
        })?;
        let mut g = self.inner.lock();
        let acc = g.accel_record_check(req)?;
        // A rate the chip lacks is the device's to refuse (below); one its
        // bit-banged bus is too slow for the device does not know.
        let a = &g.cfg.accelerometers[acc];
        if a.kind.has_rate(rate)
            && let Some(why) = a.rate_refusal(rate)
        {
            return Err(MachineError::Refused(format!(
                "accel record: {} Hz: accelerometer `{}` {why}",
                req.rate_hz, a.name
            )));
        }
        if live.is_some()
            && let Err((br, best)) = g.can_rate_fits(acc, req.rate_hz)
        {
            let instead = match best {
                Some(r) => format!("{r} Hz fits"),
                None => "none is known to fit".into(),
            };
            return Err(MachineError::Refused(format!(
                "accel record: at {} Hz the stream leaves too little of device `{}`'s {} kbit/s CAN bus to move meanwhile; {instead}",
                req.rate_hz,
                g.cfg.devices[g.cfg.accelerometers[acc].device].name,
                br / 1000
            )));
        }
        g.begin_op()?;
        let (dev, idx, kind) = {
            let a = &g.cfg.accelerometers[acc];
            (a.device, a.index, a.kind)
        };
        let device = g.cfg.devices[dev].name.clone();
        let what = format!(
            "accelerometer `{}` ({}, {} Hz, ±{} g) on device `{device}`",
            req.accel,
            kind.name(),
            req.rate_hz,
            req.range_g
        );
        let id = g.devs[dev]
            .client
            .configure_accel(&AccelConfig {
                accel: idx,
                kind,
                rate,
                range,
            })
            .map_err(|e| {
                let hint = if kind.has_rate(rate) {
                    String::new()
                } else {
                    format!(" (the {} has no {} Hz rate)", kind.name(), req.rate_hz)
                };
                MachineError::Refused(format!("{what}: refused: {e}{hint}"))
            })?;
        let near = g.devs[dev].clock.tick_at(self.clock().now());
        let dev_s = (req.seconds.ceil() as u16)
            .saturating_add(1)
            .min(kiseki_proto::ACCEL_STREAM_MAX_S);
        let sid = g.devs[dev]
            .client
            .accel_start(idx, dev_s)
            .map_err(|e| MachineError::Refused(format!("{what}: start refused: {e}")))?;
        let tick_rate = f64::from(g.devs[dev].info.caps.tick_rate_hz.max(1));
        // From here motion is refused until the stream is stopped
        // ([`Streaming`] clears it), or left to the thread named.
        match live {
            None => g.recording = true,
            Some(t) => g.streaming = Some(t),
        }
        Ok(Begun {
            dev,
            idx,
            kind,
            range,
            device,
            chip_id: id.devid,
            sid,
            near,
            tick_rate,
        })
    }

    /// Record accelerometer `req.accel` at rest (`accel.record`): configure
    /// it at the rate and range asked, stream for `req.seconds`, stop, and
    /// return every sample with the summary (see the module). Nothing
    /// moves. `progress` is called about once a second with the seconds
    /// recorded, without the machine's lock held (a caller may call
    /// [`Machine::abort`] there). A configuration or start the device
    /// refuses is `Err` naming the device's reason; once streaming, every
    /// end (the time asked, an abort, the device ending the stream, a
    /// silent sensor, the machine leaving its state) returns what was
    /// recorded with how it ended.
    pub fn accel_record(
        &self,
        req: &AccelRecordRequest,
        progress: &mut dyn FnMut(f64),
    ) -> Result<AccelRecording, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        let clock = self.clock().clone();
        let Begun {
            dev,
            idx,
            kind,
            range,
            device,
            chip_id,
            sid,
            near,
            tick_rate,
        } = self.accel_begin(req, None)?;
        let streaming = Streaming { m: self, dev, idx };
        let nominal = Nominal::new(tick_rate, f64::from(req.rate_hz));
        let mut stream = AccelStream::new(idx, near)
            .with_stream(sid)
            .with_nominal(nominal);
        let mut tally = Tally {
            batches: 0,
            statuses: [0; 6],
            last_batch: clock.now(),
        };
        let mut clocks: Vec<ClockSpan> = Vec::new();
        let mut track = ClockTrack::new(dev);
        let start = clock.now();
        let end_at = start + Duration::from_secs_f64(req.seconds);
        let mut said = 0u64;
        let take = |g: &mut Inner, stream: &mut AccelStream, t: &mut Tally| {
            let got = g.devs[dev].client.take_accel();
            if !got.is_empty() {
                t.last_batch = clock.now();
            }
            for b in got {
                if stream.push(&b).is_ok() {
                    t.batches += 1;
                    t.statuses[status_slot(b.status)] += 1;
                }
            }
        };
        let mut sample_clocks = |g: &Inner, clocks: &mut Vec<ClockSpan>| {
            let now = clock.now();
            track.mark(g, now, true);
            let mut order: Vec<usize> = vec![dev];
            order.extend((0..g.devs.len()).filter(|&d| d != dev));
            for (i, d) in order.into_iter().enumerate() {
                let u = g.devs[d].clock.uncertainty(now);
                match clocks.get_mut(i) {
                    Some(c) => {
                        c.end = u;
                        if u > c.max {
                            c.max = u;
                            c.max_at_s = now.saturating_duration_since(start).as_secs_f64();
                        }
                    }
                    None => clocks.push(ClockSpan {
                        device: g.cfg.devices[d].name.clone(),
                        accel: d == dev,
                        start: u,
                        end: u,
                        max: u,
                        max_at_s: 0.0,
                    }),
                }
            }
        };
        sample_clocks(&self.inner.lock(), &mut clocks);
        let cap = (req.seconds / POLL.as_secs_f64()) as usize + 100;
        let mut end = None;
        for _ in 0..cap {
            let now = clock.now();
            if now >= end_at {
                break;
            }
            clock.sleep(POLL.min(end_at - now));
            let mut g = self.inner.lock();
            take(&mut g, &mut stream, &mut tally);
            sample_clocks(&g, &mut clocks);
            if let Some(e) = stream.ended() {
                end = Some(end_text(e));
                break;
            }
            match &g.state {
                State::Connected | State::Configured | State::Ready => {}
                s => {
                    end = Some(format!("the machine left its state: it is {s}"));
                    break;
                }
            }
            if g.abort.load(Ordering::SeqCst) {
                end = Some("aborted".into());
                break;
            }
            if clock.elapsed(tally.last_batch) > RECORD_SILENT {
                end = Some(format!(
                    "the accelerometer sent nothing for {} s (check its cable)",
                    RECORD_SILENT.as_secs()
                ));
                break;
            }
            drop(g);
            let done = clock.now().saturating_duration_since(start).as_secs();
            if done > said {
                said = done;
                progress(done as f64);
            }
        }
        let stopped = clock.now();
        drop(streaming);
        // The batches already on their way after the stop.
        if stream.ended().is_none() {
            clock.sleep(DRAIN);
            let mut g = self.inner.lock();
            take(&mut g, &mut stream, &mut tally);
            sample_clocks(&g, &mut clocks);
        }
        track.look_back(&self.inner.lock().devs[dev].clock);
        let end = end.unwrap_or_else(|| {
            match stream.ended() {
                // The device's limit reached while draining.
                Some(e) => end_text(e),
                None => format!("stopped after the {} s asked", req.seconds),
            }
        });
        let (whole, stretches, samples, reads, timed) = timing(&stream, &nominal);
        // The bound `resonance.measure` would get from these samples.
        let align = {
            let timed = timed
                .into_iter()
                .filter_map(|(from, error, tick)| Some((from, error, track.at(tick)?.1)));
            let motion = track.motion.clone();
            align_bound(&self.inner.lock(), dev, timed, motion)
        };
        Ok(AccelRecording {
            accel: req.accel.clone(),
            device,
            kind,
            chip_id,
            rate_hz: req.rate_hz,
            range_g: req.range_g,
            seconds_asked: req.seconds,
            seconds: stopped.saturating_duration_since(start).as_secs_f64(),
            tick_rate_hz: tick_rate,
            end,
            batches: tally.batches,
            statuses: tally
                .statuses
                .iter()
                .zip(STATUS_NAMES)
                .filter(|(n, _)| **n > 0)
                .map(|(n, s)| (s.to_string(), *n))
                .collect(),
            refused: stream.refused().len() as u64,
            gaps: stream.gaps().to_vec(),
            overflows: stream.overflows().to_vec(),
            stats: axis_stats(kind, range, &samples),
            whole,
            stretches,
            samples,
            reads,
            clocks,
            align,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_of_known_samples() {
        let s: Vec<RecordedSample> = [[4i16, -8, 1000], [-4, 8, 1004], [0, 0, 996]]
            .into_iter()
            .enumerate()
            .map(|(i, raw)| RecordedSample {
                index: i as u64,
                tick: None,
                raw: [raw[0] * 4, raw[1] * 4, raw[2] * 4],
            })
            .collect();
        let st = axis_stats(AccelKind::Lis2dw12, AccelRange::G2, &s);
        let lsb = AccelKind::Lis2dw12.g_per_lsb(AccelRange::G2);
        assert!(st.mean_g[0].abs() < 1e-12);
        assert!((st.mean_g[2] - 4000.0 * lsb).abs() < 1e-9);
        // rms about the mean: sqrt((16+16+0)/3) * 4 LSB.
        let want = (32.0f64 / 3.0).sqrt() * 4.0 * lsb;
        assert!((st.rms_g[0] - want).abs() < 1e-12, "{st:?}");
        assert_eq!(st.low_zero_bits, [4, 5, 4]);
        assert_eq!(st.raw_min[1], -32);
        assert_eq!(st.raw_max[2], 4016);
        assert_eq!(
            axis_stats(AccelKind::Adxl345, AccelRange::G16, &[]),
            AxisStats::default()
        );
    }

    #[test]
    fn rates_and_ranges_map() {
        assert_eq!(rate_of(3200), Some(AccelRate::Hz3200));
        assert_eq!(rate_of(400), None);
        assert_eq!(range_of(8), Some(AccelRange::G8));
        assert_eq!(range_of(3), None);
    }
}
