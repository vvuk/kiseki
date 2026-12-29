// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Segment streaming under device credit, and the bit-exact position mirror.

use crate::clock::ClockModel;
use crate::{Client, Event, HostError};
use kiseki_link::BlockingLink;
use kiseki_motion_eval::{
    RawPosition, Segment, d1_frac_bits, d2_frac_bits, d3_frac_bits, end_state, state_after,
    validate,
};
use kiseki_proto::*;
use std::time::Duration;

/// Convert polynomial coefficients (derivatives, in microsteps and motion
/// ticks: `p(t) = v t + a t²/2 + j t³/6`) into wire forward differences,
/// rounding to the wire grid for this duration (see `kiseki-motion-eval`).
/// Planning is host-only, so floats are fine here: the rounded integers are
/// what both sides then evaluate exactly.
pub fn segment_from_poly(v: f64, a: f64, j: f64, duration: u32) -> WireSegment {
    let scale = |bits: u32| f64::from(2u32).powi(bits as i32);
    WireSegment {
        duration,
        d1: ((v + a / 2.0 + j / 6.0) * scale(d1_frac_bits(duration))).round() as i64,
        d2: ((a + j) * scale(d2_frac_bits(duration))).round() as i64,
        d3: (j * scale(d3_frac_bits(duration))).round() as i64,
    }
}

fn to_seg(w: &WireSegment) -> Segment {
    Segment {
        duration: w.duration,
        d1: w.d1,
        d2: w.d2,
        d3: w.d3,
    }
}

/// Host copy of one motor stream, evaluated with the shared evaluator.
#[derive(Debug, Clone)]
pub struct Mirror {
    start_position: RawPosition,
    segs: Vec<Segment>,
    /// (stream tick at segment start, position at segment start)
    starts: Vec<(u64, RawPosition)>,
    tail_ticks: u64,
    tail_position: RawPosition,
    tail_d1: i64,
}

impl Mirror {
    /// New stream starting at `position` (device position before the stream).
    pub fn new(position: RawPosition) -> Self {
        Self {
            start_position: position,
            segs: Vec::new(),
            starts: Vec::new(),
            tail_ticks: 0,
            tail_position: position,
            tail_d1: 0,
        }
    }

    /// Append a segment exactly as the device will.
    pub fn push(&mut self, w: &WireSegment) -> Result<(), HostError> {
        let seg = to_seg(w);
        validate(self.tail_position, &seg).map_err(|e| HostError::Invalid(format!("{e:?}")))?;
        let end = end_state(self.tail_position, &seg)
            .map_err(|e| HostError::Invalid(format!("{e:?}")))?;
        self.starts.push((self.tail_ticks, self.tail_position));
        self.segs.push(seg);
        self.tail_ticks += u64::from(seg.duration);
        self.tail_position = end.position;
        self.tail_d1 = end.d1;
        Ok(())
    }

    /// Position after `stream_ticks` samples of the stream.
    pub fn position_at(&self, stream_ticks: u64) -> Option<RawPosition> {
        if stream_ticks == 0 {
            return Some(self.start_position);
        }
        if stream_ticks > self.tail_ticks {
            return None;
        }
        let i = self
            .starts
            .partition_point(|(t, _)| *t < stream_ticks)
            .checked_sub(1)?;
        let (t0, p0) = *self.starts.get(i)?;
        let seg = self.segs.get(i)?;
        state_after(p0, seg, (stream_ticks - t0) as u32)
            .ok()
            .map(|s| s.position)
    }

    /// Stream ticks at which `k` segments have completed (the tail for
    /// `k >= len`).
    pub fn ticks_after(&self, k: usize) -> u64 {
        self.starts.get(k).map_or(self.tail_ticks, |(t, _)| *t)
    }

    /// Number of segments fully completed after `stream_ticks` samples.
    pub fn completed_at(&self, stream_ticks: u64) -> usize {
        // Segment i ends where segment i + 1 starts; the last one ends at
        // the tail.
        let later = self.starts.get(1..).unwrap_or_default();
        let n = later.partition_point(|(t, _)| *t <= stream_ticks);
        if n == later.len() && !self.segs.is_empty() && self.tail_ticks <= stream_ticks {
            n + 1
        } else {
            n
        }
    }

    /// Every segment, with the stream tick and the position it starts at.
    pub fn segments(&self) -> impl Iterator<Item = (u64, RawPosition, &Segment)> {
        let starts = self.starts.iter().zip(&self.segs);
        starts.map(|(&(t, p), s)| (t, p, s))
    }

    /// Total stream length in motion ticks.
    pub fn total_ticks(&self) -> u64 {
        self.tail_ticks
    }

    /// End position.
    pub fn end_position(&self) -> RawPosition {
        self.tail_position
    }

    /// Next per-tick delta after the last segment (nonzero = would underrun).
    pub fn end_d1(&self) -> i64 {
        self.tail_d1
    }
}

/// Segment that decelerates linearly from `v` microsteps/tick to rest over
/// `duration` ticks, built on the wire grid so that the next per-tick delta
/// after it is within half a d1 quantum (at most 2^-17) of zero, inside
/// `END_D1_TOLERANCE`. Use it as the end segment of a stream. In the
/// discrete model the delta of sample k is `d1 + k·d2`; d2 is rounded first
/// and d1 is then chosen as `-duration·d2` on d1's grid.
pub fn decel_to_rest(v: f64, duration: u32) -> WireSegment {
    let n = duration.max(1);
    let f2 = d2_frac_bits(n);
    // Deltas run from v (k = 0) down to ~0 at k = n: d2 ≈ -v/n.
    let d2 = (-v / f64::from(n) * f64::from(2u32).powi(f2 as i32)).round() as i64;
    // d1 + n·d2 == 0 at the internal scale, rounded to the d1 grid.
    let shift = f2 - d1_frac_bits(n);
    let nd2 = i128::from(n) * i128::from(d2);
    let half = if shift == 0 { 0 } else { 1i128 << (shift - 1) };
    let d1 = -((nd2 + half) >> shift);
    WireSegment {
        duration: n,
        d1: d1 as i64,
        d2,
        d3: 0,
    }
}

/// Liveness timing of one stream, from [`Streamer::timing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamTiming {
    /// How far past a report's predicted time to probe.
    pub slack: Duration,
    /// Stall timeout.
    pub stall: Duration,
    /// Time until the stream starts.
    pub lead: Duration,
}

/// Outcome of a streamed motion.
#[derive(Debug, Clone)]
pub struct StreamReport {
    /// Segments sent.
    pub sent: usize,
    /// Highest number of segments observed in flight/queued.
    pub max_outstanding: usize,
    /// Position checks performed during/after the stream.
    pub checks: usize,
    /// Credit wake-ups received for this motor during the stream.
    pub credits: usize,
    /// Position probes made because no progress was reported.
    pub probes: usize,
    /// Final device report.
    pub final_report: PositionReport,
}

/// Streams segments for one motor, never exceeding the device credit.
#[derive(Debug)]
pub struct Streamer {
    /// Motor.
    pub motor: u8,
    depth: usize,
    /// Next sequence number.
    pub next_seq: u8,
    /// Flag the last segment as the end of the stream (default). With
    /// `false` the device faults with an underrun when the queue runs dry.
    pub terminate: bool,
    /// Override: give up with [`HostError::Stalled`] if the device's stream
    /// does not advance for this long once it should have started. `None`
    /// (default) derives it, see [`Streamer::timing`].
    pub stall_timeout: Option<Duration>,
    /// Clock model of the device: turns motion ticks and the start lead
    /// into wall time.
    pub clock: ClockModel,
    /// Stream mirror.
    pub mirror: Mirror,
    /// Device tick at stream start.
    pub start_tick: Tick,
    /// Device ticks per motion tick.
    pub motion_tick_ticks: u32,
}

/// Extends the device's wrapping 8-bit completion count. Reports arrive at
/// least every `depth / 2` completions (acks or Credit wake-ups), so the
/// wrapping difference between consecutive reports is unambiguous.
#[derive(Debug, Clone, Copy)]
struct Completions {
    last: u8,
    total: usize,
}

impl Completions {
    /// Returns whether the count advanced.
    fn observe(&mut self, c: u8) -> bool {
        let d = c.wrapping_sub(self.last) as i8;
        if d > 0 {
            self.total += d as usize;
            self.last = c;
        }
        d > 0
    }

    /// Completions learned another way (position probe).
    fn raise_to(&mut self, total: usize) {
        if total > self.total {
            let d = total - self.total;
            self.last = self.last.wrapping_add(d as u8);
            self.total = total;
        }
    }
}

impl Streamer {
    /// New streamer; `position` is the device's current position.
    pub fn new(
        motor: u8,
        caps: &Capabilities,
        clock: &ClockModel,
        next_seq: u8,
        position: RawPosition,
        start_tick: Tick,
    ) -> Self {
        Self {
            motor,
            depth: usize::from(caps.queue_depth),
            next_seq,
            terminate: true,
            stall_timeout: None,
            clock: clock.clone(),
            mirror: Mirror::new(position),
            start_tick,
            motion_tick_ticks: caps.motion_tick_ticks,
        }
    }

    /// Liveness timing for streaming `segs` (see [`StreamTiming`]).
    ///
    /// The device sends a Credit at least every `depth/2` completions, and
    /// after a lost Credit the queue still holds `depth/2` segments, which
    /// take at least `window` (the shortest run time of `depth/2`
    /// consecutive segments) to drain. The host predicts the device's stream
    /// tick from the clock model and probes once it is `slack` = `window/4`
    /// (5 ms..1 s) past the point where the next report was due (the
    /// completion of segment `done + depth/2`, or the stream end). A lost
    /// Credit thus costs one probe with ~3/4 `window` to spare, and nothing
    /// is probed early. Stall: 5 `window` (at least 200 ms) without the
    /// stream tick advancing, counted from the start instant, so a long
    /// start lead is never a stall.
    pub fn timing(&self, segs: &[WireSegment]) -> StreamTiming {
        let rate = self.clock.rate.max(1.0);
        let tick_s = f64::from(self.motion_tick_ticks.max(1)) / rate;
        let half = (self.depth / 2).max(1);
        let durs: Vec<u64> = segs.iter().map(|w| u64::from(w.duration)).collect();
        let window = if durs.len() <= half {
            durs.iter().sum::<u64>()
        } else {
            durs.windows(half)
                .map(|w| w.iter().sum::<u64>())
                .min()
                .unwrap_or(0)
        };
        let secs = |f: f64| Duration::from_secs_f64((f * window as f64 * tick_s).clamp(0.005, 1.0));
        let stall = self
            .stall_timeout
            .unwrap_or_else(|| (secs(5.0)).max(Duration::from_millis(200)));
        let now = self.clock.tick_now() as u32;
        let ahead = tick_diff(self.start_tick, now).max(0);
        StreamTiming {
            slack: secs(0.25),
            stall,
            lead: Duration::from_secs_f64(f64::from(ahead) / rate),
        }
    }

    /// The start tick on the clock model's extended (u64, non-wrapping)
    /// time line. Only the lead (start - now, well under 2^31 ticks) goes
    /// through a wrapping difference.
    fn start_extended(&self) -> i128 {
        let now = self.clock.tick_now();
        i128::from(now) + i128::from(tick_diff(self.start_tick, now as u32))
    }

    /// Predicted device stream tick now, from the extended start tick (so
    /// streams longer than 2^31 device ticks stay correct).
    fn predicted_stream_tick(&self, start_ext: i128) -> i128 {
        let elapsed = i128::from(self.clock.tick_now()) - start_ext;
        elapsed / i128::from(self.motion_tick_ticks.max(1))
    }

    /// Send all `segs`, respecting credit; every `check_every` segments, ask
    /// the device for its position and verify it bit-exactly against the
    /// mirror. Waits for the stream to finish and verifies the end state.
    pub fn run<L: BlockingLink>(
        &mut self,
        c: &mut Client<L>,
        segs: &[WireSegment],
        check_every: usize,
    ) -> Result<StreamReport, HostError>
    where
        L::Error: std::fmt::Debug,
    {
        let Some((first, rest)) = segs.split_first() else {
            return Err(HostError::Invalid("empty stream".into()));
        };
        let terminate = self.terminate;
        let end_flag = move |last: bool| terminate && last;
        self.mirror.push(first)?;
        let ack = c
            .request::<StartStream>(&StreamStart {
                motor: self.motor,
                seq: self.next_seq,
                start: self.start_tick,
                end: end_flag(rest.is_empty()),
                segment: *first,
            })?
            .map_err(|e| match e {
                EnqueueError::DriverUnconfigured => HostError::NotConfigured(self.motor),
                e => HostError::Enqueue(e),
            })?;
        self.next_seq = self.next_seq.wrapping_add(1);
        let queued_at_base =
            self.depth
                .checked_sub(usize::from(ack.free))
                .ok_or(HostError::Protocol(format!(
                    "device reports {} free slots but advertised depth {}",
                    ack.free, self.depth
                )))?;
        let mut completed = Completions {
            last: ack.completed,
            total: 0,
        };
        let mut sent_after = 0usize;
        let mut acked_after = 0usize;
        let mut max_out = queued_at_base;
        let mut checks = 0usize;
        let mut credits = 0usize;
        let mut probes = 0usize;
        let timing = self.timing(segs);
        let slack_ticks = (timing.slack.as_secs_f64() * self.clock.rate.max(1.0)
            / f64::from(self.motion_tick_ticks.max(1))) as i64;
        let half = (self.depth / 2).max(1);
        let mut force_probe = false;
        let mut force_probe_err = false;
        let clk = c.clock().clone();
        let mut last_probe = clk.now();
        let mut last_alive = clk.now();
        let start_ext = self.start_extended();
        // A stall is counted from the start instant.
        let mut last_advance = clk.now() + timing.lead;
        let mut last_stream_ticks = 0u32;
        let total = segs.len();
        let mut it = rest.iter().peekable();
        let mut pending = it.next();
        loop {
            // Credit as the device has granted it.
            let done = completed.total;
            let outstanding = (queued_at_base + sent_after).saturating_sub(done);
            max_out = max_out.max(outstanding);
            if outstanding < self.depth
                && let Some(w) = pending
            {
                self.mirror.push(w)?;
                let body = EnqueueSegment {
                    motor: self.motor,
                    seq: self.next_seq,
                    segment: *w,
                };
                if end_flag(it.peek().is_none()) {
                    c.send_request::<EnqueueEnd>(&body)?;
                } else {
                    c.send_request::<Enqueue>(&body)?;
                }
                self.next_seq = self.next_seq.wrapping_add(1);
                sent_after += 1;
                pending = it.next();
                if check_every > 0 && sent_after.is_multiple_of(check_every) {
                    self.check(c)?;
                    checks += 1;
                }
                continue;
            }
            if clk.elapsed(last_alive) >= crate::HOST_ALIVE_INTERVAL {
                // Keep the device's host-loss timer fed during long
                // segments (no enqueue or probe may be due for seconds).
                c.send_alive()?;
                last_alive = clk.now();
            }
            c.pump(if pending.is_some() {
                Duration::from_micros(200)
            } else {
                Duration::from_millis(2)
            })?;
            for ev in c.drain_events() {
                match ev {
                    Event::Fault(f) => return Err(HostError::Fault(f)),
                    Event::Credit(cr) if cr.motor == self.motor => {
                        credits += 1;
                        completed.observe(cr.completed);
                    }
                    Event::Response { key, body, .. }
                        if key == Enqueue::RESP_ID || key == EnqueueEnd::RESP_ID =>
                    {
                        let r: EnqueueResult =
                            decode(&body).map_err(|_| HostError::Decode("EnqueueResult"))?;
                        let a = match r {
                            Ok(a) => a,
                            // The device went idle under us (halted
                            // elsewhere?): find out before failing.
                            Err(EnqueueError::BadStart) => {
                                force_probe = true;
                                force_probe_err = true;
                                continue;
                            }
                            Err(e) => return Err(HostError::Enqueue(e)),
                        };
                        acked_after += 1;
                        completed.observe(a.completed);
                    }
                    // A wire error reply to one of the stream's requests (an
                    // enqueue the device could not decode): that segment is
                    // not queued and the next would be refused as a
                    // SequenceGap. This streamer sends nothing again: it stops.
                    Event::Response { key, body, .. } if key == ERROR_KEY => {
                        let e = decode(&body).map_err(|_| HostError::Decode("WireError"))?;
                        return Err(HostError::Wire(e));
                    }
                    _ => {}
                }
            }
            let done = completed.total;
            if pending.is_none() && acked_after == sent_after && done == total {
                break;
            }
            // Next report is due when segment `done + depth/2` (or the last
            // sent one) completes.
            let idx = (done + half).min(1 + sent_after);
            let due_tick = i128::from(self.mirror.ticks_after(idx)) + i128::from(slack_ticks);
            let due = force_probe
                || (self.predicted_stream_tick(start_ext) >= due_tick
                    && clk.elapsed(last_probe) >= timing.slack);
            if !due {
                continue;
            }
            force_probe = false;
            last_probe = clk.now();
            // Stalled on reports: ask the device. The mirror maps its stream
            // tick to completed segments exactly.
            let r = self.check(c)?;
            probes += 1;
            if r.stream_ticks != last_stream_ticks {
                last_stream_ticks = r.stream_ticks;
                last_advance = clk.now();
            }
            completed.raise_to(self.mirror.completed_at(u64::from(r.stream_ticks)));
            let done = completed.total;
            if !r.moving {
                if pending.is_none() && done == total {
                    break; // finished; a final Credit or ack was lost
                }
                // A stop we did not ask for (halt elsewhere, or a fault we
                // missed): report it rather than wait.
                for ev in c.drain_events() {
                    if let Event::Fault(f) = ev {
                        return Err(HostError::Fault(f));
                    }
                }
                return Err(HostError::StreamStopped {
                    completed: done,
                    total,
                });
            }
            if force_probe_err {
                // BadStart while the device is still moving: a real
                // protocol error.
                return Err(HostError::Enqueue(EnqueueError::BadStart));
            }
            if clk.now() >= last_advance + timing.stall {
                return Err(HostError::Stalled {
                    stream_ticks: r.stream_ticks,
                });
            }
        }
        let final_report = self.check(c)?;
        checks += 1;
        Ok(StreamReport {
            sent: 1 + sent_after,
            max_outstanding: max_out,
            checks,
            credits,
            probes,
            final_report,
        })
    }

    /// Ask the device for its position and compare bit-exactly with the mirror.
    pub fn check<L: BlockingLink>(&mut self, c: &mut Client<L>) -> Result<PositionReport, HostError>
    where
        L::Error: std::fmt::Debug,
    {
        let r = c
            .request::<Position>(&GetPosition { motor: self.motor })?
            .map_err(|e| HostError::Invalid(format!("{e:?}")))?;
        let mirror = self
            .mirror
            .position_at(u64::from(r.stream_ticks))
            .ok_or_else(|| {
                HostError::Invalid(format!(
                    "device stream tick {} beyond mirror",
                    r.stream_ticks
                ))
            })?;
        if mirror != r.position {
            return Err(HostError::PositionMismatch {
                device: r.position,
                mirror,
                stream_ticks: r.stream_ticks,
            });
        }
        if r.stream_ticks > 0 {
            let expect_tick = self
                .start_tick
                .wrapping_add((r.stream_ticks - 1).wrapping_mul(self.motion_tick_ticks));
            if r.tick != expect_tick && r.moving {
                return Err(HostError::Invalid(format!(
                    "sample tick {} != expected {}",
                    r.tick, expect_tick
                )));
            }
        }
        Ok(r)
    }
}

/// Wait until a fault arrives (or timeout), returning it.
pub fn wait_fault<L: BlockingLink>(c: &mut Client<L>, timeout: Duration) -> Result<Fault, HostError>
where
    L::Error: std::fmt::Debug,
{
    let deadline = c.clock().now() + timeout;
    loop {
        for ev in c.drain_events() {
            if let Event::Fault(f) = ev {
                return Ok(f);
            }
        }
        if c.clock().now() >= deadline {
            return Err(HostError::Timeout("fault"));
        }
        c.pump(Duration::from_millis(2))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poly_constant_velocity() {
        let w = segment_from_poly(0.5, 0.0, 0.0, 10);
        assert_eq!(w.d1, (1 << d1_frac_bits(10)) / 2);
        assert_eq!((w.d2, w.d3), (0, 0));
    }

    #[test]
    fn misreported_free_slots_is_typed_error() {
        use kiseki_link::mem::link_pair;
        let (host, mut dev) = link_pair(255);
        let mut c = Client::new(host);
        c.seq = 0; // deterministic: the next request uses seq 1
        // Pre-load the device's (bogus) ack for request seq 1: 100 free of 16.
        let mut buf = [0u8; 255];
        let ack: EnqueueResult = Ok(EnqueueAck {
            free: 100,
            completed: 0,
        });
        let n = encode(&mut buf, StartStream::RESP_ID, 1, &ack).unwrap();
        kiseki_link::Link::send(&mut dev, &buf[..n]).unwrap();
        let caps = Capabilities {
            tick_rate_hz: 1,
            motion_tick_ticks: 1,
            max_segment_order: 3,
            motors: 1,
            queue_depth: 16,
            pins: 0,
            pin_schedule_depth: 0,
            sensors: 0,
            inputs: 0,
            groups: 0,
            max_message: 255,
            max_steps_per_tick: 8,
            unavailable_motors: 0,
            sensor_dma_shared: false,
            step_both_edges: false,
        };
        let clock = crate::clock::ClockModel::new(1, &kiseki_time::Clock::real());
        let mut st = Streamer::new(0, &caps, &clock, 0, 0, 0);
        let seg = WireSegment {
            duration: 1,
            d1: 0,
            d2: 0,
            d3: 0,
        };
        match st.run(&mut c, &[seg, seg], 0) {
            Err(HostError::Protocol(_)) => {}
            other => panic!("expected protocol error, got {other:?}"),
        }
    }

    #[test]
    fn mirror_positions() {
        let wire_one = 1i64 << d1_frac_bits(10);
        const ONE: i128 = kiseki_motion_eval::ONE as i128;
        let mut m = Mirror::new(0);
        m.push(&WireSegment {
            duration: 10,
            d1: wire_one,
            d2: 0,
            d3: 0,
        })
        .unwrap();
        m.push(&WireSegment {
            duration: 10,
            d1: 2 * wire_one,
            d2: 0,
            d3: 0,
        })
        .unwrap();
        assert_eq!(m.position_at(0), Some(0));
        assert_eq!(m.position_at(5), Some(5 * ONE));
        assert_eq!(m.position_at(10), Some(10 * ONE));
        assert_eq!(m.position_at(11), Some(12 * ONE));
        assert_eq!(m.position_at(20), Some(30 * ONE));
        assert_eq!(m.position_at(21), None);
    }

    #[test]
    fn decel_to_rest_ends_within_tolerance() {
        use kiseki_motion_eval::{D1_LIMIT, END_D1_TOLERANCE, ONE, ends_at_rest};
        let mut worst = 0u64;
        let mut cases = 0;
        let mut durations: Vec<u32> = (1..=300).collect();
        let mut d = 301u32;
        while d < kiseki_motion_eval::MAX_DURATION {
            durations.push(d);
            durations.push((d * 2 - 1).min(kiseki_motion_eval::MAX_DURATION));
            d = d * 3 / 2 + 7;
        }
        for &n in &durations {
            for &v in &[
                0.001, 0.0137, 0.25, 0.5, 1.0, 3.3, 7.0, 12.5, 25.0, 40.0, 64.0, 100.0, 126.0,
            ] {
                for sign in [1.0, -1.0] {
                    let v = sign * v;
                    let w = decel_to_rest(v, n);
                    let seg = to_seg(&w);
                    let start = 1i128 << 70;
                    // Long fast segments can exceed the position range;
                    // those are not valid moves anyway.
                    let end = match end_state(start, &seg) {
                        Ok(e) => e,
                        // Long fast moves can leave the position range
                        // (2^30 µsteps); those are not valid moves anyway.
                        Err(kiseki_motion_eval::EvalError::PositionRange) => continue,
                        Err(e) => panic!("n {n} v {v}: {e:?}"),
                    };
                    assert!(ends_at_rest(&end), "n {n} v {v}: end d1 {}", end.d1);
                    worst = worst.max(end.d1.unsigned_abs());
                    // Starts at (about) v.
                    let (d1, _, _) = seg.internal().unwrap();
                    let v0 = d1 as f64 / ONE as f64;
                    assert!(
                        (v0 - v).abs() <= v.abs() / f64::from(n) + 1e-4,
                        "n {n} v {v} v0 {v0}"
                    );
                    assert!(d1.unsigned_abs() <= D1_LIMIT as u64);
                    cases += 1;
                }
            }
        }
        assert!(cases > 5000);
        // One d1 quantum (2^-32 µstep/tick = 2^23 raw) at most.
        // Half a d1 quantum at most: 2^-17 µstep/tick at the 16-bit floor.
        assert!(worst <= 1 << (55 - 17), "worst residual {worst}");
        assert!(worst < END_D1_TOLERANCE as u64);
    }

    #[test]
    fn completed_at_counts_finished_segments() {
        let mut m = Mirror::new(0);
        for d in [10, 5, 1] {
            m.push(&WireSegment {
                duration: d,
                d1: 0,
                d2: 0,
                d3: 0,
            })
            .unwrap();
        }
        assert_eq!(m.completed_at(0), 0);
        assert_eq!(m.completed_at(9), 0);
        assert_eq!(m.completed_at(10), 1);
        assert_eq!(m.completed_at(15), 2);
        assert_eq!(m.completed_at(16), 3);
    }

    #[test]
    fn identify_rejects_queue_depth_below_two() {
        use kiseki_link::mem::link_pair;
        for (depth, ok) in [
            (0u16, false),
            (1, false),
            (2, true),
            (127, true),
            (128, false),
        ] {
            let (host, mut dev) = link_pair(255);
            let mut c = Client::new(host);
            c.seq = 0; // deterministic: the next request uses seq 1
            let info = DeviceInfo {
                schema_hash: SCHEMA_HASH,
                protocol_version: PROTOCOL_VERSION,
                board_hash: 0,
                link: LinkKind::Virtual,
                caps: Capabilities {
                    tick_rate_hz: 1,
                    motion_tick_ticks: 1,
                    max_segment_order: 3,
                    motors: 1,
                    queue_depth: depth,
                    pins: 0,
                    pin_schedule_depth: 0,
                    sensors: 0,
                    inputs: 0,
                    groups: 0,
                    max_message: 255,
                    max_steps_per_tick: 8,
                    unavailable_motors: 0,
                    sensor_dma_shared: false,
                    step_both_edges: false,
                },
                uid_hash: 0,
            };
            let mut buf = [0u8; 255];
            let id = Identity {
                protocol_version: PROTOCOL_VERSION,
                schema_hash: SCHEMA_HASH,
                build_hash: 0,
                device_id: DeviceId::new("t").unwrap(),
                firmware: FirmwareVersion::default(),
                image_id: kiseki_proto::ImageId::NONE,
            };
            let n = encode(&mut buf, Identify::RESP_ID, 1, &id).unwrap();
            kiseki_link::Link::send(&mut dev, &buf[..n]).unwrap();
            let n = encode(&mut buf, Describe::RESP_ID, 2, &info).unwrap();
            kiseki_link::Link::send(&mut dev, &buf[..n]).unwrap();
            // The reply is pre-loaded, so skip the drain that would discard it.
            match c.identify_no_drain() {
                Ok(_) => assert!(ok, "depth {depth} accepted"),
                Err(HostError::QueueDepth(d)) => {
                    assert!(!ok);
                    assert_eq!(d, depth);
                }
                Err(e) => panic!("depth {depth}: {e:?}"),
            }
        }
    }
}
