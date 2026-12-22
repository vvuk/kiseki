// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A live accelerometer stream (`stream.open` of an accelerometer): samples
//! with their host time while they come, and the thread that opened it may
//! move the machine meanwhile.
//!
//! It starts at rest, as a recording does ([`crate::accel_record`]). While
//! it runs, plain moves and dwells of the opening thread are allowed and
//! everything else that needs the machine is refused: homing and probing,
//! which arm triggers (a trigger ends the device's stream), measurements,
//! and any other thread.
//!
//! **Time.** The device tells when it read a sample, not when the chip took
//! it, so the times come from a line through the reads
//! ([`AccelStream::fit_latest`]). A live stream has no end to fit to: the
//! line goes through the reads of the last seconds, and the first samples,
//! and those after a chip FIFO overflow, wait for [`SETTLE_S`] of them.
//!
//! **Rate.** On CAN a stream that nearly fills the bus makes the clock
//! model of its device too poor to move by, which would fault the machine
//! at the next moves; such a rate is refused.

use crate::accel_record::{AccelRecordRequest, Begun, RECORD_SILENT, Streaming, end_text};
use crate::measure::{AlignBound, align_bound, motion_clock};
use crate::{Machine, MachineError, State};
use kiseki_host::accel::{AccelStream, Nominal, raw_to_g};
use kiseki_host::clock::ClockModel;
use std::time::Instant;

/// How often [`AccelLive::poll`] is to be called.
pub const POLL: std::time::Duration = crate::accel_record::POLL;
/// Batches still on their way after the stop are waited for this long.
pub const DRAIN: std::time::Duration = crate::accel_record::DRAIN;
/// Samples wait until so many seconds of reads are there.
const SETTLE_S: u64 = 1;

/// One sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveSample {
    /// Its number in the stream, those lost on the way counted.
    pub index: u64,
    /// When the chip finished it.
    pub at: Instant,
    /// X, Y and Z of the chip, g.
    pub g: [f64; 3],
}

/// What a live stream has lost so far, and how well its times are known.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveFigures {
    /// Samples given out.
    pub samples: u64,
    /// Gaps in the samples' numbers.
    pub gaps: u64,
    /// Samples lost in them, and those of a chip that runs at a wrong rate.
    pub lost: u64,
    /// Overflows of the chip's FIFO; how much each lost is not known.
    pub overflows: u64,
    /// The worst alignment of a sample with the motion so far.
    pub align: Option<AlignBound>,
}

/// A running live stream. [`AccelLive::stop`] ends it.
#[derive(Debug)]
pub struct AccelLive {
    dev: usize,
    idx: u8,
    kind: kiseki_proto::AccelKind,
    range: kiseki_proto::AccelRange,
    /// Its device's name.
    pub device: String,
    stream: AccelStream,
    rate: u64,
    nominal: Nominal,
    /// Position in the stream's samples of the first not given out.
    next: usize,
    /// First index of the present stretch between overflows.
    stretch: u64,
    /// Overflows handled.
    seen_overflows: usize,
    last_batch: Instant,
    last_at: Option<Instant>,
    untimed: u64,
    figures: LiveFigures,
    /// About how well the times will be known, ms.
    pub at_open: f64,
    ended: Option<String>,
    stopped: bool,
}

impl Machine {
    /// Start a live stream; `req.seconds` is its limit. The calling thread
    /// may queue moves until [`AccelLive::stop`].
    pub fn accel_live(&self, req: &AccelRecordRequest) -> Result<AccelLive, MachineError> {
        let b: Begun = self.accel_begin(req, Some(std::thread::current().id()))?;
        let now = self.clock().now();
        let nominal = Nominal::new(b.tick_rate, f64::from(req.rate_hz));
        let mut live = AccelLive {
            dev: b.dev,
            idx: b.idx,
            kind: b.kind,
            range: b.range,
            device: b.device,
            stream: AccelStream::new(b.idx, b.near)
                .with_stream(b.sid)
                .with_nominal(nominal),
            rate: u64::from(req.rate_hz),
            nominal,
            next: 0,
            stretch: 0,
            seen_overflows: 0,
            last_batch: now,
            last_at: None,
            untimed: 0,
            figures: LiveFigures::default(),
            at_open: 0.0,
            ended: None,
            stopped: false,
        };
        // For a chip exactly at its nominal rate; most are met better.
        let half = nominal.period / 2.0;
        let g = self.inner.lock();
        let u = g.devs[b.dev].clock.uncertainty(now).as_secs_f64();
        let motion = motion_clock(&g, b.dev, now, |_| true);
        live.at_open = align_bound(&g, b.dev, [(0, half, u)], motion).bound_ms;
        drop(g);
        Ok(live)
    }
}

impl AccelLive {
    /// Take what has come; the samples whose time is known, in order. Call
    /// it every [`POLL`].
    pub fn poll(&mut self, m: &Machine) -> Vec<LiveSample> {
        let now = m.clock().now();
        let clock = {
            let g = &mut *m.inner.lock();
            if !self.stopped || self.ended.is_none() {
                for b in g.devs[self.dev].client.take_accel() {
                    self.last_batch = now;
                    let _ = self.stream.push(&b);
                }
            }
            if self.ended.is_none() && !self.stopped {
                self.ended = match (&g.state, self.stream.ended()) {
                    (_, Some(e)) => Some(end_text(e)),
                    (State::Connected | State::Configured | State::Ready, None) => (now
                        .saturating_duration_since(self.last_batch)
                        > RECORD_SILENT)
                        .then(|| {
                            format!(
                                "the accelerometer sent nothing for {} s (check its cable)",
                                RECORD_SILENT.as_secs()
                            )
                        }),
                    (s, None) => Some(format!("the machine left its state: it is {s}")),
                };
            }
            g.devs[self.dev].clock.clone()
        };
        // The rest is work without the machine.
        let over = self.stopped || self.ended.is_some();
        let mut out = Vec::new();
        let mut timed = Vec::new();
        // The stretches that an overflow has ended, then the present one.
        while let Some(&o) = self.stream.overflows().get(self.seen_overflows) {
            self.seen_overflows += 1;
            self.take(&clock, o, true, &mut out, &mut timed);
            self.stretch = o;
        }
        let to = self.stream.unsure().filter(|_| !over);
        self.take(&clock, to.unwrap_or(u64::MAX), over, &mut out, &mut timed);
        if !timed.is_empty() {
            let timed = timed
                .into_iter()
                .map(|(from, e, at)| (from, e, clock.uncertainty(at).as_secs_f64()));
            let g = m.inner.lock();
            let a = align_bound(
                &g,
                self.dev,
                timed,
                motion_clock(&g, self.dev, now, |_| true),
            );
            drop(g);
            let worst = &mut self.figures.align;
            if worst.as_ref().is_none_or(|b| a.bound_ms > b.bound_ms) {
                *worst = Some(a);
            }
        }
        out
    }

    /// Give a time to the samples before index `to` of the present stretch;
    /// `all`: no more reads of it come. `timed` gets the first and last with
    /// their error.
    fn take(
        &mut self,
        clock: &ClockModel,
        to: u64,
        all: bool,
        out: &mut Vec<LiveSample>,
        timed: &mut Vec<(u64, f64, Instant)>,
    ) {
        let rest = &self.stream.samples()[self.next..];
        let rest = &rest[..rest.partition_point(|s| s.index < to)];
        let (Some(oldest), Some(newest)) = (rest.first(), rest.last()) else {
            return;
        };
        let (oldest, newest) = (oldest.index, newest.index);
        if !all && newest < self.stretch + SETTLE_S * self.rate {
            return;
        }
        self.next += rest.len();
        let fit = self
            .stream
            .fit_latest(self.stretch, oldest, newest, &self.nominal);
        let Some(fit) = fit else {
            self.untimed += rest.len() as u64;
            return;
        };
        let first = out.len();
        for s in rest {
            let mut at = clock.instant_at(fit.tick_of(s.index));
            // A new line may lie a little before the last one.
            if let Some(l) = self.last_at {
                at = at.max(l + std::time::Duration::from_nanos(1));
            }
            self.last_at = Some(at);
            out.push(LiveSample {
                index: s.index,
                at,
                g: raw_to_g(self.kind, self.range, s.raw),
            });
        }
        self.figures.samples += (out.len() - first) as u64;
        let ends = [out.get(first), out.last()];
        timed.extend(
            ends.into_iter()
                .flatten()
                .map(|s| (self.stretch, fit.error, s.at)),
        );
    }

    /// Why it ended by itself.
    pub fn ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }

    /// Stop the sensor, and refuse nothing any more. What is still on its
    /// way arrives within [`DRAIN`]: poll once more after that. Again: does
    /// nothing.
    pub fn stop(&mut self, m: &Machine) {
        if !std::mem::replace(&mut self.stopped, true) {
            drop(Streaming {
                m,
                dev: self.dev,
                idx: self.idx,
            });
        }
    }

    /// What it has lost so far.
    pub fn figures(&self) -> LiveFigures {
        LiveFigures {
            gaps: self.stream.gaps().len() as u64,
            lost: self.stream.lost() + self.untimed,
            overflows: self.stream.overflows().len() as u64,
            ..self.figures.clone()
        }
    }
}
