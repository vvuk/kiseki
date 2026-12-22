// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sample streams of a session (`stream.open`).
//!
//! The command thread opens and closes a stream, in order with the
//! session's operations; that makes it the one thread that may move the
//! machine meanwhile ([`kiseki_machine::accel_live`]). A thread of the
//! stream's own takes the samples and puts them into the [`Lane`] of the
//! session's host. It never waits for the host: what the lane does not take
//! is dropped and counted. The session's end ends the stream first.

use super::*;
use kiseki_api::ext::{StreamBatch, StreamCloseResult, StreamOpenParams, StreamOpenResult};
use kiseki_machine::AccelRecordRequest;
use kiseki_machine::accel_live::{AccelLive, DRAIN, LiveSample, POLL};

/// Rows of one batch.
const BATCH_ROWS: usize = 512;
/// Bytes of samples that wait for a slow host: 2.5 s at 3200 Hz.
const LANE_MAX: usize = 256 * 1024;
/// Bytes of samples sent that the host has not yielded after. Far less than
/// a socket holds, so that sending them never blocks what comes behind.
const FLIGHT_MAX: usize = 48 * 1024;
/// The range without one asked for, g.
const RANGE: u8 = 16;

/// Batches on their way to a host, beside its other messages.
#[derive(Default)]
pub(super) struct Lane {
    items: VecDeque<Vec<u8>>,
    bytes: usize,
    /// Sent and not yielded after: the message's number and its size.
    flight: VecDeque<(u64, usize)>,
}

impl Lane {
    /// Take a batch, `false`: there is no room. The `last` always has it.
    fn offer(&mut self, b: Vec<u8>, last: bool) -> bool {
        if !last && self.bytes + b.len() > LANE_MAX {
            return false;
        }
        self.bytes += b.len();
        self.items.push_back(b);
        true
    }

    /// The next to send, if the host has read enough of the others.
    pub(super) fn next(&mut self) -> Option<Vec<u8>> {
        if self.flight.iter().map(|(_, n)| n).sum::<usize>() >= FLIGHT_MAX {
            return None;
        }
        let b = self.items.pop_front()?;
        self.bytes -= b.len();
        Some(b)
    }

    /// Message `n` was one of `len` bytes.
    pub(super) fn sent(&mut self, n: u64, len: usize) {
        self.flight.push_back((n, len));
    }

    /// The host has read every message up to `seen`.
    pub(super) fn read(&mut self, seen: u64) {
        while self.flight.pop_front_if(|(n, _)| *n <= seen).is_some() {}
    }

    fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }
}

/// What the thread of a stream is told.
pub(super) struct Ctl {
    stream: u64,
    /// The `stream.close` to answer.
    close: Option<u64>,
    /// Its session is over.
    over: bool,
}

/// The session of a stream is over: it stops, and sends nothing more.
pub(super) fn end(c: &Monitor<Ctl>) {
    c.lock().over = true;
    c.notify_all();
}

impl Held {
    /// `stream.open` or `stream.close`, on the command thread.
    pub(super) fn stream_call(&mut self, id: u64, call: Call) {
        let Some(owner) = self.with(|o| o.owner) else {
            return;
        };
        let method = call.method();
        let r = match call {
            Call::StreamOpen(p) => self.open(&p, owner).and_then(|r| to_value(&r)),
            Call::StreamClose(p) => {
                let ctl = self.with(|o| o.stream.take_if(|c| c.lock().stream == p.stream));
                match ctl.flatten() {
                    Some(c) => {
                        c.lock().close = Some(id);
                        c.notify_all();
                        // It answers. What follows finds the machine free.
                        self.join_stream();
                        return;
                    }
                    None => Err(ApiError::new(
                        ErrorCode::Refused,
                        format!("stream {} is not open", p.stream),
                    )),
                }
            }
            _ => return,
        };
        let r = r.map_err(|mut e| {
            e.message = format!("{method}: {}", e.message);
            e
        });
        self.s.respond(owner, Some(id), r);
    }

    fn open(
        &mut self,
        p: &StreamOpenParams,
        owner: ClientId,
    ) -> Result<StreamOpenResult, ApiError> {
        let s = self.s.clone();
        let refuse = |m: String| ApiError::new(ErrorCode::Refused, m);
        let out = self
            .host
            .clone()
            .ok_or_else(|| ApiError::new(ErrorCode::Forbidden, "only for a plugin's program"))?;
        let summary = s.quick_summary();
        if matches!(summary, Summary::Printing | Summary::Paused) {
            return Err(ApiError::state(summary, format!("not while {summary}")));
        }
        if let Some(Some(n)) = self.with(|o| o.stream.as_ref().map(|c| c.lock().stream)) {
            return Err(refuse(format!("stream {n} is open; close it first")));
        }
        let accel = p.source.strip_prefix("accelerometers.").ok_or_else(|| {
            refuse(format!(
                "source `{}`: only `accelerometers.<name>` can be sampled",
                p.source
            ))
        })?;
        let m = s
            .machine()
            .ok_or_else(|| ApiError::state(summary, "no machine".to_string()))?;
        let req = AccelRecordRequest {
            accel: accel.into(),
            rate_hz: p.rate.unwrap_or(m.config().resonance_test.sample_rate),
            range_g: p.range.unwrap_or(RANGE),
            seconds: p
                .seconds
                .unwrap_or(f64::from(kiseki_proto::ACCEL_STREAM_MAX_S)),
        };
        let live = m.accel_live(&req).map_err(|e| {
            let mut e = machine_error(&m, &e);
            // The checks are those of a recording.
            if let Some(t) = e.message.strip_prefix("accel record: ") {
                e.message = t.to_string();
            }
            e
        })?;
        let stream = s.last_stream.fetch_add(1, Ordering::SeqCst) + 1;
        let r = StreamOpenResult {
            stream,
            columns: ["time", "x", "y", "z"].map(String::from).to_vec(),
            units: ["s", "g", "g", "g"].map(String::from).to_vec(),
            rate: req.rate_hz,
            range: req.range_g,
            seconds: req.seconds,
            align_ms: live.at_open,
        };
        let ctl = Arc::new(Monitor::new(
            &s.clock,
            Ctl {
                stream,
                close: None,
                over: false,
            },
        ));
        let run = Run {
            s: s.clone(),
            m,
            live: Some(live),
            ctl: ctl.clone(),
            out,
            owner,
            stream,
            ends_at: s.clock.now() + Duration::from_secs_f64(req.seconds),
            batch: 0,
            figures: StreamCloseResult::default(),
        };
        // Dropped with its closure if there is no thread: that stops it.
        let thread = s
            .clock
            .spawn("daemon-stream", move || run.run())
            .map_err(|e| refuse(format!("no thread for it: {e}")))?;
        self.stream = Some(thread);
        // Ended meanwhile: `end` did not see it.
        let broken = self.with(|o| {
            o.stream = Some(ctl.clone());
            o.broken.is_some()
        });
        if broken != Some(false) {
            end(&ctl);
        }
        s.event(
            Level::Info,
            format!(
                "session {}: stream {stream} of {} opened",
                self.id, p.source
            ),
        );
        Ok(r)
    }

    fn join_stream(&mut self) {
        if let Some(j) = self.stream.take() {
            let _ = join_within(&self.s.clock, j, SHUTDOWN_JOIN_MAX);
        }
    }

    /// The session is over: so is its stream when this returns.
    pub(super) fn stream_over(&mut self) {
        if let Some(c) = self.with(|o| o.stream.take()).flatten() {
            end(&c);
            if let Some(out) = &self.host {
                out.lock().lane.clear();
            }
        }
        self.join_stream();
    }
}

/// The thread of a stream.
struct Run {
    s: Arc<Shared>,
    m: Arc<Machine>,
    /// Taken by nobody but the end.
    live: Option<AccelLive>,
    ctl: Arc<Monitor<Ctl>>,
    out: Arc<Monitor<Out>>,
    owner: ClientId,
    stream: u64,
    ends_at: Instant,
    batch: u64,
    figures: StreamCloseResult,
}

impl Drop for Run {
    /// Also when a panic ends the thread.
    fn drop(&mut self) {
        if let Some(l) = &mut self.live {
            l.stop(&self.m);
        }
        let open = self.ctl.lock().close.take();
        if let Some(id) = open {
            let e = ApiError::new(ErrorCode::Cancelled, "stream.close: its session ended");
            self.s.respond(self.owner, Some(id), Err(e));
        }
    }
}

impl Run {
    fn run(mut self) {
        // It is at work: the machine is not idle.
        let _busy = self.m.hold_busy();
        loop {
            let ended = self.figures.ended.is_some();
            let until = (!ended).then(|| self.s.clock.now() + POLL);
            let told = self
                .ctl
                .wait_until(until, |c| (c.over || c.close.is_some()).then_some(c.over));
            match told {
                Some(true) => return,
                Some(false) => break,
                None => {}
            }
            self.take();
            let now = self.s.clock.now();
            let why = self.live.as_ref().and_then(|l| l.ended().map(String::from));
            let limit = || (now >= self.ends_at).then(|| "its time limit".to_string());
            if let Some(why) = why.or_else(limit) {
                self.finish();
                self.figures.ended = Some(why);
            }
        }
        if self.figures.ended.is_none() {
            self.finish();
        }
        let l = self.live.as_ref().map(AccelLive::figures);
        let l = l.unwrap_or_default();
        self.figures.samples = l.samples;
        self.figures.gaps = l.gaps;
        self.figures.lost = l.lost;
        self.figures.overflows = l.overflows;
        self.figures.align_ms = l.align.map_or(0.0, |a| a.bound_ms);
        let id = self.ctl.lock().close.take();
        let r = to_value(&self.figures);
        self.s.respond(self.owner, id, r);
    }

    /// Stop it, and send the rest and the end.
    fn finish(&mut self) {
        if let Some(l) = &mut self.live {
            l.stop(&self.m);
        }
        self.s.clock.sleep(DRAIN);
        self.take();
        self.send(&[]);
    }

    fn take(&mut self) {
        let Some(l) = &mut self.live else { return };
        let rows = l.poll(&self.m);
        for r in rows.chunks(BATCH_ROWS) {
            self.send(r);
        }
    }

    /// One batch; without rows: the last.
    fn send(&mut self, rows: &[LiveSample]) {
        let t0 = self.s.t0;
        let b = StreamBatch {
            stream: self.stream,
            batch: self.batch,
            values: rows
                .iter()
                .flat_map(|r| [seconds(t0, r.at), r.g[0], r.g[1], r.g[2]])
                .collect(),
        };
        self.batch += 1;
        let last = rows.is_empty();
        let taken = self.out.lock().lane.offer(b.to_bytes(), last);
        self.out.notify_all();
        self.figures.batches += u64::from(!last);
        if !taken {
            self.figures.dropped_batches += 1;
            self.figures.dropped_samples += rows.len() as u64;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A host that does not read gets a bounded number of batches, then
    /// none until it has; what does not fit is refused, the end never.
    #[test]
    fn a_lane_is_bounded_and_waits_for_the_reader() {
        let mut l = Lane::default();
        let b = || vec![0; 16 * 1024];
        assert_eq!((0..20).filter(|_| l.offer(b(), false)).count(), 16);
        assert!(l.offer(Vec::new(), true));
        let mut n = 0;
        while let Some(b) = l.next() {
            n += 1;
            l.sent(n, b.len());
        }
        assert_eq!(n, 3);
        assert!(l.offer(b(), false));
        l.read(1);
        assert!(l.next().is_some());
        l.sent(4, 16 * 1024);
        assert!(l.next().is_none());
        l.read(4);
        assert!(l.next().is_some());
    }
}
