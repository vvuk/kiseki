// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A wire error reply to an Enqueue in the middle of a stream (the device
//! could not decode the request: the segment was not queued) ends the
//! stream with that error: the host reports the device's error, sends
//! nothing more for that motor after the reply, and does not run on into
//! a SequenceGap (requests already in flight when the reply arrives are
//! refused as gaps by the device; the host does not report those). Simulated device in virtual time; the error is real (one
//! Enqueue's body is truncated on the way to the device).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::{Streamer, decel_to_rest, segment_from_poly};
use kiseki_host::{Client, Event, HostError, World, clock::ClockModel};
use kiseki_link::canlink::CanLink;
use kiseki_link::vlink::can_pair;
use kiseki_link::{BlockingLink, Link};
use kiseki_proto::*;
use kiseki_sim::{SimConfig, spawn_virtual};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What crossed the wrapper, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// An Enqueue/EnqueueEnd request sent intact: (motor, seq).
    Sent(u8, u8),
    /// The one sent with its body cut to a byte.
    Cut(u8, u8),
    /// An error reply (ERROR_KEY) received.
    ErrorReply,
}

/// Link wrapper: truncates the body of the `cut_at`-th Enqueue request
/// (counted from 1) to one byte, and logs every enqueue and error reply.
struct Cutter<L> {
    inner: L,
    cut_at: usize,
    n: usize,
    log: Arc<Mutex<Vec<Seen>>>,
}

impl<L: Link> Cutter<L> {
    fn note_rx(&self, buf: &[u8], r: &Option<usize>) {
        if let Some(n) = *r
            && let Ok((h, _)) = split(&buf[..n])
            && key_matches(&h.key, ERROR_KEY)
        {
            self.log.lock().unwrap().push(Seen::ErrorReply);
        }
    }
}

impl<L: Link> Link for Cutter<L> {
    type Error = L::Error;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
        if let Ok((h, body)) = split(msg)
            && (key_matches(&h.key, Enqueue::REQ_ID) || key_matches(&h.key, EnqueueEnd::REQ_ID))
            && let Ok(e) = decode::<EnqueueSegment>(body)
        {
            self.n += 1;
            if self.n == self.cut_at {
                self.log.lock().unwrap().push(Seen::Cut(e.motor, e.seq));
                let keep = msg.len() - body.len() + 1;
                return self.inner.send(&msg[..keep]);
            }
            self.log.lock().unwrap().push(Seen::Sent(e.motor, e.seq));
        }
        self.inner.send(msg)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        let r = self.inner.try_recv(buf)?;
        self.note_rx(buf, &r);
        Ok(r)
    }
}

impl<L: BlockingLink> BlockingLink for Cutter<L> {
    fn clock(&self) -> kiseki_time::Clock {
        self.inner.clock()
    }
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, Self::Error> {
        let r = self.inner.recv_timeout(buf, timeout)?;
        self.note_rx(buf, &r);
        Ok(r)
    }
}

/// Constant-velocity cruise between a ramp up and a ramp down.
fn plan(n: usize) -> Vec<WireSegment> {
    let mut out = vec![segment_from_poly(0.0, 0.01, 0.0, 30)];
    for _ in 0..n {
        out.push(segment_from_poly(0.3, 0.0, 0.0, 30));
    }
    out.push(decel_to_rest(0.3, 30));
    out
}

#[test]
fn error_reply_to_an_enqueue_ends_the_stream() {
    let world = World::new(11);
    let (h, d) = can_pair(&world, 4);
    let sim = spawn_virtual(
        CanLink::with_clock(d, 0x101, 0x100, world.clone()),
        SimConfig::default(),
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    // Well past the queue depth: the cut one goes out in steady state.
    let link = Cutter {
        inner: CanLink::with_clock(h, 0x100, 0x101, world),
        cut_at: 100,
        n: 0,
        log: log.clone(),
    };
    let mut c = Client::new(link);
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    c.enable_motor(0, true).unwrap();
    let clk = c.clock().clone();
    let mut clock = ClockModel::new(caps.tick_rate_hz, &clk);
    for _ in 0..10 {
        let (t0, tick, t1) = c.clock_sample().unwrap();
        clock.add(t0, tick, t1);
        clk.sleep(Duration::from_millis(5));
    }
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        0,
        clock.tick_in(Duration::from_millis(60)),
    );
    let segs = plan(300);
    let r = st.run(&mut c, &segs, 0);
    // Reported with the device's own error, not a later SequenceGap.
    assert!(
        matches!(r, Err(HostError::Wire(WireError::DeserFailed))),
        "{r:?}"
    );
    // Whatever was still in flight drains; nothing new goes out.
    c.pump(Duration::from_millis(200)).unwrap();
    let late = c.drain_events();
    let log = log.lock().unwrap().clone();
    let cut = log
        .iter()
        .position(|s| matches!(s, Seen::Cut(..)))
        .expect("an enqueue was cut");
    let Seen::Cut(m, seq) = log[cut] else {
        unreachable!()
    };
    assert_eq!(m, 0);
    let reply = cut
        + log[cut..]
            .iter()
            .position(|s| *s == Seen::ErrorReply)
            .expect("the device answered with an error reply");
    // Nothing for the motor after the error reply reached the host.
    assert!(
        !log[reply..].iter().any(|s| matches!(s, Seen::Sent(0, _))),
        "sent after the error reply: {:?}",
        &log[reply..]
    );
    // Requests already pipelined behind the cut one (sent before the reply
    // came back: credit for completed segments keeps arriving) are the only
    // ones the device can refuse as a gap. They are bounded by the credit
    // window (the queue depth); the host reports the first error, the
    // device's own, and none of the later refusals.
    let pipelined = log[cut..reply]
        .iter()
        .filter(|s| matches!(s, Seen::Sent(0, _)))
        .count();
    assert!(
        pipelined < usize::from(caps.queue_depth),
        "{:?}",
        &log[cut..reply]
    );
    assert!(seq > 0);
    // The stream did not run on: far fewer segments sent than planned.
    let sent = log.iter().filter(|s| matches!(s, Seen::Sent(..))).count();
    assert!(sent < segs.len() - 100, "{sent}");
    // After the run ended, the only SequenceGap refusals are those of the
    // pipelined requests: none for anything the host sent later.
    let gaps = late
        .iter()
        .filter(|e| match e {
            Event::Response { key, body, .. }
                if key_matches(key, Enqueue::RESP_ID) || key_matches(key, EnqueueEnd::RESP_ID) =>
            {
                matches!(
                    decode::<EnqueueResult>(body),
                    Ok(Err(EnqueueError::SequenceGap { .. }))
                )
            }
            _ => false,
        })
        .count();
    assert!(gaps <= pipelined, "{gaps} gaps, {pipelined} pipelined");
    drop(c);
    sim.stop().unwrap();
}
