// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Segments, or the answers to them, lost on the way between the host and
//! a device while a run streams (`docs/protocol.md` "Lost segments"), on
//! the simulator in virtual time.
//!
//! Every run that ends well has compared each motor's position with the
//! host's bit for bit (`Inner::run_done`); [`settle`] compares the steps
//! the simulated pins played as well.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{
    EndpointId, Enqueue, EnqueueEnd, EnqueueError, EnqueueResult, EnqueueSegment, Fault, FaultCode,
    FaultSource, HostAliveEp, Position, Severity, StartStream, StreamStart, WireKey,
};
use kiseki_sim::{RequestFate, SimStepOutput, SimTimedSpec};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ENDER: &str = "ender3-skr-mini-test-fixture.kdl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Mid,
    End,
}

/// A segment request as it reaches the device (before its fate).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Req {
    kind: Kind,
    motor: u8,
    seq: u8,
    /// A start that is its stream's end as well.
    whole: bool,
}

fn request(key: WireKey, body: &[u8]) -> Option<Req> {
    let mid = |kind| {
        let s: EnqueueSegment = kiseki_proto::decode(body).unwrap();
        Req {
            kind,
            motor: s.motor,
            seq: s.seq,
            whole: false,
        }
    };
    if key == StartStream::REQ_ID {
        let s: StreamStart = kiseki_proto::decode(body).unwrap();
        Some(Req {
            kind: Kind::Start,
            motor: s.motor,
            seq: s.seq,
            whole: s.end,
        })
    } else if key == Enqueue::REQ_ID {
        Some(mid(Kind::Mid))
    } else if key == EnqueueEnd::REQ_ID {
        Some(mid(Kind::End))
    } else {
        None
    }
}

type Log = Arc<Mutex<Vec<Req>>>;

/// `fate` decides on every segment request to device `d`; the log has all.
fn on_segments(
    sim: &SimPrinter,
    d: usize,
    mut fate: impl FnMut(Req) -> RequestFate + Send + 'static,
) -> Log {
    let log = Log::default();
    let l = log.clone();
    sim.device(d).hook_requests(Some(Box::new(move |key, body| {
        let Some(r) = request(key, body) else {
            return RequestFate::Pass;
        };
        l.lock().unwrap().push(r);
        fate(r)
    })));
    log
}

fn lose_if(lost: bool) -> RequestFate {
    if lost {
        RequestFate::Lose
    } else {
        RequestFate::Pass
    }
}

/// Homed, standing at Z 5; links with 4 ms each way, so that several
/// requests are under way at any time.
fn ready() -> (Arc<Machine>, SimPrinter) {
    ready_with(SimOptions {
        delay: vec![Duration::from_millis(4)],
        ..sim_opts([100.0, 100.0, 20.0])
    })
}

fn ready_with(so: SimOptions) -> (Arc<Machine>, SimPrinter) {
    let (m, sim) = bring_up(&config(ENDER), &so);
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(5.0)], 5.0).unwrap();
    m.take_warnings();
    (Arc::new(m), sim)
}

/// `n` moves of a zigzag in which X, Y and E move.
fn zigzag(m: &Machine, n: u32) -> Result<(), MachineError> {
    let mut e = m.queued_pose().unwrap()[3];
    for i in 0..n {
        let x = 60.0 + 20.0 * f64::from(i % 2);
        e += 0.5;
        let y = 30.0 + f64::from(i % 100);
        m.queue_move([Some(x), Some(y), None], Some(e), 150.0)?;
    }
    m.wait_idle()
}

/// `n` chords of small circles: a segment every few milliseconds.
fn circles(m: &Machine, n: u32) -> Result<(), MachineError> {
    for i in 0..n {
        let a = f64::from(i) * 0.05;
        let (x, y) = (60.0 + 5.0 * a.cos(), 60.0 + 5.0 * a.sin());
        m.queue_move([Some(x), Some(y), None], None, 100.0)?;
    }
    m.wait_idle()
}

/// The motors stand where the host has them.
fn settle(m: &Machine, sim: &SimPrinter) {
    assert_eq!(m.state(), State::Ready);
    m.clock().sleep(Duration::from_millis(100));
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host");
}

/// The warnings of the lost segments so far; the machine is idle.
fn warnings(m: &Machine) -> Vec<String> {
    m.clock().sleep(Duration::from_secs(1));
    let mut w = m.take_warnings();
    w.retain(|w| w.contains("lost on the link"));
    w
}

/// One request lost with several behind it: the device refuses those, and
/// each goes out again once.
#[test]
fn a_lost_segment_and_what_followed_go_out_again_once() {
    let (m, sim) = ready();
    let mut done = false;
    let log = on_segments(&sim, 0, move |r| {
        let hit = !done && r.motor == 0 && r.seq == 20;
        done |= hit;
        lose_if(hit)
    });
    zigzag(&m, 40).unwrap();
    settle(&m, &sim);
    let log = log.lock().unwrap().clone();
    let x: Vec<u8> = log.iter().filter(|r| r.motor == 0).map(|r| r.seq).collect();
    // 0 to 20, some more that were refused, then all from 20 on in order.
    let back = x.iter().rposition(|s| *s == 20).unwrap();
    let behind = back - 21;
    assert!(
        behind >= 1,
        "requests were under way behind the lost one: {x:?}"
    );
    let first: Vec<u8> = (0..=20 + behind as u8).collect();
    assert_eq!(x[..back], first);
    assert!(x[back..].iter().zip(20u8..).all(|(a, b)| *a == b), "{x:?}");
    let st = m.motion_stats();
    assert_eq!(st.lost_segments, 1);
    assert_eq!(st.resent_segments, behind as u64 + 1);
    let w = warnings(&m);
    assert_eq!(w.len(), 1, "{w:?}");
    let want = format!(
        "segment 20 or its answer was lost on the link\n  segments sent again: {}",
        behind + 1
    );
    assert!(w[0].contains(&want), "{}", w[0]);
    assert!(w[0].contains("device line errors: overrun 0"), "{}", w[0]);
}

/// While it catches up a stream has one request unanswered at most.
#[test]
fn segments_go_out_again_one_at_a_time() {
    let (m, sim) = ready();
    let clk = m.clock().clone();
    let times = Arc::new(Mutex::new(Vec::new()));
    let t = times.clone();
    let mut done = false;
    on_segments(&sim, 0, move |r| {
        if r.motor == 0 {
            t.lock().unwrap().push((r.seq, clk.now()));
        }
        let hit = !done && r.motor == 0 && r.seq == 20;
        done |= hit;
        lose_if(hit)
    });
    zigzag(&m, 40).unwrap();
    settle(&m, &sim);
    let t = times.lock().unwrap().clone();
    let back = t.iter().rposition(|x| x.0 == 20).unwrap();
    let n = m.motion_stats().resent_segments as usize;
    assert!(n >= 3, "{n}");
    for w in t[back..back + n].windows(2) {
        // A round trip of the link apart.
        let gap = w[1].1 - w[0].1;
        assert!(gap >= Duration::from_millis(8), "{:?}: {gap:?}", w[0].0);
    }
}

/// The least queued motion counts what the device has, not what was sent
/// and lost: an outage of 100 ms takes it below the guarantee.
#[test]
fn a_loss_lowers_the_least_queued_motion() {
    let least = |outage: u64| {
        let (m, sim) = ready();
        let clk = m.clock().clone();
        let mut start = None;
        on_segments(&sim, 0, move |r| {
            // Among the circles: the way to them has few segments.
            let now = clk.now();
            let from = *start.get_or_insert(now) + Duration::from_millis(1500);
            let end = from + Duration::from_millis(outage);
            lose_if(r.motor == 0 && (from..end).contains(&now))
        });
        circles(&m, 600).unwrap();
        settle(&m, &sim);
        let st = m.motion_stats();
        assert_eq!(st.lost_segments > 0, outage > 0);
        (st.min_buffered[0], st.below_guarantee[0])
    };
    let (clean, below) = least(0);
    assert!(clean >= 0.1 && below == 0.0, "{clean} {below}");
    let (lossy, below) = least(100);
    println!("least queued {clean:.4} s, with the outage {lossy:.4} s");
    assert!(
        (0.0..0.1).contains(&lossy) && below > 0.0,
        "{lossy} {below}"
    );
}

/// Neither the resend nor what was made meanwhile goes out as a burst: with
/// many segments held back by a long loss, at most three requests of the
/// motor arrive within a round trip until it has caught up.
#[test]
fn no_burst_after_a_resend() {
    let (m, sim) = ready();
    let clk = m.clock().clone();
    let times = Arc::new(Mutex::new(Vec::new()));
    let (t, c) = (times.clone(), clk.clone());
    let mut from = None;
    on_segments(&sim, 0, move |r| {
        if r.motor != 0 {
            return RequestFate::Pass;
        }
        let now = c.now();
        if r.seq == 20 {
            from.get_or_insert(now);
        }
        // Nothing of the motor for 100 ms.
        let lost = from.is_some_and(|f| now - f < Duration::from_millis(100));
        if !lost && from.is_some() {
            t.lock().unwrap().push(now);
        }
        lose_if(lost)
    });
    circles(&m, 1500).unwrap();
    settle(&m, &sim);
    let t = times.lock().unwrap().clone();
    let resent = m.motion_stats().resent_segments;
    // The 100 ms after the first that arrived again.
    let n = t
        .iter()
        .take_while(|x| **x - t[0] < Duration::from_millis(100))
        .count();
    let most = (0..n)
        .map(|i| {
            t[i..n]
                .iter()
                .take_while(|x| **x - t[i] < Duration::from_millis(7))
                .count()
        })
        .max();
    println!("{resent} sent again, {n} arrived in 100 ms, at most {most:?} together");
    assert!(n > 12 && most <= Some(3), "{n} {most:?}");
}

/// Several requests in a row are lost, those of every motor among them.
#[test]
fn consecutive_requests_lost() {
    for run in [2, 3, 12] {
        let (m, sim) = ready();
        let mut n = 0;
        on_segments(&sim, 0, move |_| {
            n += 1;
            lose_if((60..60 + run).contains(&n))
        });
        zigzag(&m, 40).unwrap();
        settle(&m, &sim);
        assert!(m.motion_stats().lost_segments >= 1);
    }
}

/// Losses that come again every few dozen messages, one or two at a time,
/// over a long print: it goes on, and the log is not flooded.
#[test]
fn losses_that_repeat() {
    for (every, run) in [(40, 1), (25, 2), (13, 1)] {
        let (m, sim) = ready();
        let mut n = 0;
        on_segments(&sim, 0, move |_| {
            n += 1;
            lose_if(n % every < run)
        });
        let t0 = m.clock().now();
        zigzag(&m, 300).unwrap();
        settle(&m, &sim);
        let took = m.clock().elapsed(t0);
        let st = m.motion_stats();
        assert!(st.lost_segments > 20, "{st:?}");
        let w = warnings(&m);
        let most = 2 + took.as_secs() / 10;
        assert!(!w.is_empty() && w.len() as u64 <= most, "{took:?}: {w:#?}");
    }
}

/// The same where every request can be lost: clock samples and position
/// reads among them.
#[test]
fn losses_that_repeat_among_all_requests() {
    let (m, sim) = ready();
    let (reads, mut n) = (Arc::new(Mutex::new(0)), 0);
    let r = reads.clone();
    sim.device(0).hook_requests(Some(Box::new(move |key, _| {
        n += 1;
        // The first position read, before the run, whatever its number.
        let mut r = r.lock().unwrap();
        let read = key == Position::REQ_ID;
        let lost = n % 31 == 0 || read && *r == 0;
        *r += u32::from(lost && read);
        lose_if(lost)
    })));
    zigzag(&m, 300).unwrap();
    sim.device(0).hook_requests(None);
    settle(&m, &sim);
    assert!(m.motion_stats().lost_segments > 20);
    assert!(*reads.lock().unwrap() >= 1);
}

/// The last segment is lost: nothing follows that would show it. Alone, or
/// with the ones before it.
#[test]
fn the_last_segments_lost() {
    for tail in [false, true] {
        let (m, sim) = ready();
        let mut lost = Vec::new();
        on_segments(&sim, 0, move |r| {
            let hit = (r.kind == Kind::End || tail && r.kind == Kind::Mid && r.seq > 25)
                && !lost.contains(&(r.motor, r.seq));
            if hit {
                lost.push((r.motor, r.seq));
            }
            lose_if(hit)
        });
        zigzag(&m, 12).unwrap();
        settle(&m, &sim);
        assert!(m.motion_stats().lost_segments >= 3);
    }
}

/// The answer is lost, not the request: the device refuses what it has, and
/// nothing is played twice. In the middle and at the end, where the stream
/// is closed.
#[test]
fn answers_lost() {
    for kind in [Kind::Mid, Kind::End] {
        let (m, sim) = ready();
        let mut lost = Vec::new();
        on_segments(&sim, 0, move |r| {
            let hit = r.kind == kind && (kind == Kind::End || r.seq % 16 == 9);
            if hit && !lost.contains(&(r.motor, r.seq)) {
                lost.push((r.motor, r.seq));
                return RequestFate::LoseReply;
            }
            RequestFate::Pass
        });
        zigzag(&m, 40).unwrap();
        settle(&m, &sim);
        let st = m.motion_stats();
        // Another motor's answer or the time limit shows that one is
        // missing; what goes out again is refused.
        assert!(st.resent_segments >= 3, "{}", st.resent_segments);
    }
}

/// The segment sent again is lost as well, five times over; and its
/// answers.
#[test]
fn the_resend_lost() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        let (m, sim) = ready();
        let mut left = 6;
        on_segments(&sim, 0, move |r| {
            if r.motor == 0 && r.seq == 20 && left > 0 {
                left -= 1;
                return if left == 5 {
                    RequestFate::Lose
                } else {
                    fate.clone()
                };
            }
            RequestFate::Pass
        });
        zigzag(&m, 40).unwrap();
        settle(&m, &sim);
        // One loss, however often it is tried.
        assert_eq!(m.motion_stats().lost_segments, 1);
    }
}

/// Losses around the wrap of the 8-bit number, of requests and of answers.
#[test]
fn the_sequence_number_wraps() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        let (m, sim) = ready();
        let mut lost = Vec::new();
        let mut seen = 0;
        let log = on_segments(&sim, 0, move |r| {
            seen += usize::from(r.motor == 0);
            let near = seen > 100 && (r.seq >= 253 || r.seq <= 2);
            if near && !lost.contains(&(r.motor, r.seq)) {
                lost.push((r.motor, r.seq));
                return fate.clone();
            }
            RequestFate::Pass
        });
        zigzag(&m, 250).unwrap();
        settle(&m, &sim);
        let log = log.lock().unwrap();
        assert!(log.iter().filter(|r| r.motor == 0).count() > 300);
        if m.motion_stats().resent_segments == 0 {
            // Only answers lost, each with a later one behind it.
            assert_eq!(m.motion_stats().lost_segments, 0);
        }
    }
}

/// A lost start is sent again before its time comes; so is one of which
/// only the answer was lost. Every motor's, or the first one's alone.
#[test]
fn starts_lost() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        for all in [false, true] {
            let (m, sim) = ready();
            let mut lost = Vec::new();
            let f = fate.clone();
            on_segments(&sim, 0, move |r| {
                if r.kind == Kind::Start && (all || lost.is_empty()) && !lost.contains(&r.motor) {
                    lost.push(r.motor);
                    return f.clone();
                }
                RequestFate::Pass
            });
            zigzag(&m, 40).unwrap();
            settle(&m, &sim);
            assert!(m.motion_stats().resent_segments >= 1);
        }
    }
}

/// Streams of one segment: the start is the end.
#[test]
fn a_whole_stream_in_a_start_lost() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        let (m, sim) = ready();
        let mut lost = Vec::new();
        let f = fate.clone();
        let log = on_segments(&sim, 0, move |r| {
            if r.whole && !lost.contains(&r.motor) {
                lost.push(r.motor);
                return f.clone();
            }
            RequestFate::Pass
        });
        m.queue_dwell(Duration::from_millis(50)).ok();
        m.move_to([Some(101.0), None, None], 100.0).unwrap();
        settle(&m, &sim);
        println!("{:?}", log.lock().unwrap());
    }
}

/// A start that never arrives: the run ends, with the cause, and no motor
/// goes far without the others.
#[test]
fn a_start_that_never_arrives() {
    let (m, sim) = ready();
    on_segments(&sim, 0, move |r| {
        lose_if(r.kind == Kind::Start && r.motor == 1)
    });
    let e = zigzag(&m, 40).unwrap_err().to_string();
    assert!(
        e.contains("segment 0 of stepper") && e.contains("lost on the link"),
        "{e}"
    );
    sim.device(0).hook_requests(None);
    m.recover().unwrap();
    m.home(&[]).unwrap();
    zigzag(&m, 12).unwrap();
    settle(&m, &sim);
}

/// Segment requests stop arriving, or the whole link goes silent: the
/// device runs dry and stops by itself, and the host ends the run in
/// bounded time and names the cause.
#[test]
fn a_link_that_loses_everything() {
    for whole in [false, true] {
        let (m, sim) = ready();
        let clk = m.clock().clone();
        let since = Arc::new(Mutex::new(None));
        let (s, c) = (since.clone(), clk.clone());
        let mut n = 0;
        sim.device(0).hook_requests(Some(Box::new(move |key, body| {
            let seg = request(key, body).is_some();
            n += usize::from(seg);
            if n < 80 || !(whole || seg) {
                return RequestFate::Pass;
            }
            s.lock().unwrap().get_or_insert(c.now());
            RequestFate::Lose
        })));
        let e = zigzag(&m, 60).unwrap_err().to_string();
        let took = clk.elapsed(since.lock().unwrap().unwrap());
        assert!(took < Duration::from_millis(1500), "{took:?}");
        assert!(e.contains("lost on the link"), "whole {whole}: {e}");
        if !whole {
            assert!(e.contains("QueueUnderrun"), "{e}");
        }
        // The device stopped by itself: nothing moves any more.
        clk.sleep(Duration::from_millis(300));
        let at = sim.motor_steps();
        clk.sleep(Duration::from_millis(500));
        assert_eq!(sim.motor_steps(), at);
        sim.device(0).hook_requests(None);
        m.recover().unwrap();
        m.home(&[]).unwrap();
        zigzag(&m, 12).unwrap();
        settle(&m, &sim);
    }
}

/// Every stream in `log` begins with its start, number 0, and what follows
/// in it is numbered from 1: nothing of a stream that ended enters the next.
fn streams_are_whole(log: &[Req], motor: u8) {
    let mut next = None;
    for r in log.iter().filter(|r| r.motor == motor) {
        if r.kind == Kind::Start {
            assert_eq!(r.seq, 0);
            next = Some(1u8);
        } else {
            let n = next.expect("a segment before any start");
            // Numbers go up by one, or back when segments go out again.
            assert!(r.seq <= n, "motor {motor}: {} after {n}: {log:?}", r.seq);
            next = Some(n.max(r.seq + 1));
        }
    }
}

/// A halt, a graceful stop and a device fault while a lost segment is being
/// sent again: nothing goes out after it, and the next run is clean.
#[test]
fn stops_while_a_resend_is_pending() {
    for how in ["halt", "stop", "fault"] {
        let (m, sim) = ready();
        let clk = m.clock().clone();
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let o = open.clone();
        let hit = Arc::new(Mutex::new(None));
        let (h, c) = (hit.clone(), clk.clone());
        let log = on_segments(&sim, 0, move |r| {
            let lost = r.motor == 0
                && r.kind != Kind::Start
                && r.seq >= 20
                && !o.load(std::sync::atomic::Ordering::Relaxed);
            if lost {
                h.lock().unwrap().get_or_insert(c.now());
            }
            lose_if(lost)
        });
        let (m2, c2) = (m.clone(), clk.clone());
        let print = clk
            .spawn("print", move || (zigzag(&m2, 60), c2.now()))
            .unwrap();
        while hit.lock().unwrap().is_none() {
            clk.sleep(Duration::from_millis(1));
        }
        // Tried a few times by now.
        clk.sleep(Duration::from_millis(40));
        assert!(m.motion_stats().resent_segments >= 1);
        match how {
            "halt" => m.halt("test"),
            "stop" => {
                open.store(true, std::sync::atomic::Ordering::Relaxed);
                m.stop_motion("test").unwrap();
            }
            _ => sim.device(0).inject_fault(
                Fault {
                    source: FaultSource::System,
                    code: FaultCode::InternalError,
                    severity: Severity::StopMotion,
                    tick: 0,
                    detail: 0,
                },
                false,
            ),
        }
        let (r, _) = print.join().unwrap();
        open.store(true, std::sync::atomic::Ordering::Relaxed);
        if how == "stop" {
            assert_eq!(m.state(), State::Ready, "{r:?}");
        } else {
            r.unwrap_err();
            clk.sleep(Duration::from_millis(50));
            let n = log.lock().unwrap().len();
            clk.sleep(Duration::from_millis(500));
            assert_eq!(
                log.lock().unwrap().len(),
                n,
                "{how}: sent into a stopped stream"
            );
            m.recover().unwrap();
            m.home(&[]).unwrap();
        }
        settle(&m, &sim);
        zigzag(&m, 12).unwrap();
        settle(&m, &sim);
        let log = log.lock().unwrap();
        for motor in 0..4 {
            streams_are_whole(&log, motor);
        }
    }
}

/// The link goes silent while a lost segment is being sent again: the
/// device stops by itself, and at its host-loss timeout it lets the motors
/// go and switches the heater off.
#[test]
fn a_host_lost_during_a_resend() {
    let (m, sim) = ready();
    let clk = m.clock().clone();
    m.set_temperature("hotend", 200.0).unwrap();
    clk.sleep(Duration::from_secs(3));
    let heating = |sim: &SimPrinter| {
        let t = sim.device(0).thermal();
        let t = t.lock().unwrap();
        t.heater_on.iter().any(|on| *on)
    };
    assert!(heating(&sim));
    let silent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hit = Arc::new(Mutex::new(None));
    let (s, h, c) = (silent.clone(), hit.clone(), clk.clone());
    sim.device(0).hook_requests(Some(Box::new(move |key, body| {
        let mut gap = s.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(r) = request(key, body)
            && r.motor == 0
            && r.kind != Kind::Start
            && r.seq >= 20
        {
            h.lock().unwrap().get_or_insert(c.now());
            gap = true;
        }
        lose_if(gap)
    })));
    let m2 = m.clone();
    let print = clk.spawn("print", move || zigzag(&m2, 60)).unwrap();
    while hit.lock().unwrap().is_none() {
        clk.sleep(Duration::from_millis(1));
    }
    clk.sleep(Duration::from_millis(25));
    assert!(m.motion_stats().resent_segments >= 1);
    silent.store(true, std::sync::atomic::Ordering::Relaxed);
    let t0 = clk.now();
    let (mut last, mut moved, mut heated) = (sim.motor_steps(), t0, t0);
    let mut released = None;
    while clk.elapsed(t0) < Duration::from_secs(8) {
        clk.sleep(Duration::from_millis(5));
        let now = sim.motor_steps();
        if now != last {
            (last, moved) = (now, clk.now());
        }
        if heating(&sim) {
            heated = clk.now();
        }
        if released.is_none() && sim.device(0).outputs().enabled.iter().all(|e| !e) {
            released = Some(clk.elapsed(t0));
        }
    }
    let e = print.join().unwrap().unwrap_err().to_string();
    let (moved, heated) = (moved - t0, heated - t0);
    println!("moved for {moved:?}, heated for {heated:?}, released after {released:?}: {e}");
    assert!(e.contains("lost on the link"), "{e}");
    assert!(moved < Duration::from_secs(2), "{moved:?}");
    // A duty holds for 2 s.
    assert!(heated < Duration::from_millis(2100), "{heated:?}");
    assert!(released.is_some());
}

/// Firmware that still stops on a gap: a clean fault that says what to do.
#[test]
fn firmware_that_faults_on_a_gap() {
    let (m, sim) = ready();
    let fault = sim.device(0).fault_injector();
    let mut n = 0;
    on_segments(&sim, 0, move |r| {
        if r.motor != 0 || r.kind == Kind::Start || r.seq < 20 || n > 1 {
            return RequestFate::Pass;
        }
        n += 1;
        if n == 1 {
            return RequestFate::Lose;
        }
        let e = EnqueueError::SequenceGap {
            expected: 20,
            got: r.seq,
        };
        fault.inject(
            Fault {
                source: FaultSource::Motor(0),
                code: FaultCode::SequenceGap,
                severity: Severity::StopMotion,
                tick: 0,
                detail: 20 << 16 | u32::from(r.seq),
            },
            false,
        );
        RequestFate::answer(&EnqueueResult::Err(e))
    });
    let e = zigzag(&m, 40).unwrap_err().to_string();
    assert!(
        e.contains("SequenceGap") && e.contains("flash the device"),
        "{e}"
    );
    let w = warnings(&m).join("\n");
    assert!(w.contains("device line errors"), "{w}");
}

/// A joined motor group is one stream, its leader's.
#[test]
fn a_joined_group() {
    let text =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let cfg = config_text("resend-group", &text);
    let (m, sim) = bring_up(
        &cfg,
        &SimOptions {
            step_output: SimStepOutput::PreciseRing(SimTimedSpec::H7),
            motor_groups: true,
            ..sim_opts([150.0, 150.0, 50.0])
        },
    );
    assert!(m.motor_groups()[0].joined);
    m.home(&[]).unwrap();
    m.move_to([Some(120.0), Some(140.0), Some(20.0)], 100.0)
        .unwrap();
    let mut n = 0;
    on_segments(&sim, 0, move |r| {
        n += 1;
        lose_if(n % 5 == 0 || r.kind == Kind::End && n % 2 == 0)
    });
    for i in 0..40 {
        let z = 20.0 + 2.0 * f64::from(i % 2);
        let x = 120.0 + f64::from(i);
        m.queue_move([Some(x), None, Some(z)], None, 20.0).unwrap();
    }
    m.wait_idle().unwrap();
    settle(&m, &sim);
    assert!(m.motion_stats().lost_segments > 5);
}

/// Frames of segments lost on a CAN bus with the toolhead on it, single
/// ones and a few in a row.
#[test]
fn frames_lost_on_the_bus() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "link \"can\" interface=\"can0\" id=\"corexy-tool\"",
            "link \"can\" sim=#true",
        )
        .replace("link \"usb\" path=", "link \"usb\" sim=#true //");
    let cfg = config_text("resend-bus", &text);
    for (every, run) in [(40, 1), (70, 5)] {
        let mut so = sim_opts([150.0, 150.0, 10.0]);
        so.can_bus = true;
        let (m, sim) = bring_up(&cfg, &so);
        m.set_extrusion_guard(Arc::new(AllowExtrusion));
        m.home(&[]).unwrap();
        m.move_to([Some(150.0), Some(150.0), Some(5.0)], 100.0)
            .unwrap();
        let mut n = 0;
        let bus = sim.can_bus().unwrap().clone();
        // Full frames to the node (its first id is even, the second is its
        // own): parts of segments. Other requests are shorter.
        bus.set_fault(Some(Box::new(move |f, _, _| {
            if f.bytes().len() < 8 || f.id % 2 != 0 {
                return true;
            }
            n += 1;
            n % every >= run
        })));
        zigzag(&m, 200).unwrap();
        bus.set_fault(None);
        settle(&m, &sim);
        assert!(m.motion_stats().lost_segments > 2);
    }
}

/// Clock samples: the request lost, its answer lost, two in a row, while
/// the machine stands idle and while a run streams. The machine goes on.
#[test]
fn a_lost_clock_sample() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        for (every, run) in [(5, 1), (7, 2)] {
            let (m, sim) = ready();
            let (f, mut n) = (fate.clone(), 0);
            sim.device(0).hook_requests(Some(Box::new(move |key, _| {
                if key != HostAliveEp::REQ_ID {
                    return RequestFate::Pass;
                }
                n += 1;
                if n % every < run {
                    f.clone()
                } else {
                    RequestFate::Pass
                }
            })));
            m.clock().sleep(Duration::from_secs(5));
            assert_eq!(m.state(), State::Ready);
            zigzag(&m, 40).unwrap();
            settle(&m, &sim);
        }
    }
}

/// A device that answers no clock sample any more: found within the
/// interval of the samples and the wait of one request, as with a single
/// try.
#[test]
fn a_device_that_answers_no_clock_sample() {
    for streaming in [false, true] {
        let (m, sim) = ready();
        let clk = m.clock().clone();
        let first = Arc::new(Mutex::new(None));
        let (f, c) = (first.clone(), clk.clone());
        let t0 = clk.now();
        sim.device(0).hook_requests(Some(Box::new(move |key, _| {
            if key != HostAliveEp::REQ_ID || c.now() - t0 < Duration::from_secs(1) {
                return RequestFate::Pass;
            }
            f.lock().unwrap().get_or_insert(c.now());
            RequestFate::Lose
        })));
        if streaming {
            zigzag(&m, 40).unwrap_err();
        } else {
            while m.state() == State::Ready {
                clk.sleep(Duration::from_millis(1));
            }
        }
        let took = clk.elapsed(first.lock().unwrap().unwrap());
        println!("streaming {streaming}: {took:?}");
        // The answers to the halt and the counters may add to it.
        assert!(took < Duration::from_millis(100 + 500 + 60), "{took:?}");
        let State::Faulted(r) = m.state() else {
            panic!("{:?}", m.state())
        };
        assert!(r.contains("stopped answering"), "{r}");
    }
}

/// Position reads: the request lost, its answer lost, two in a row; in
/// runs with a stop between them (read before and after each) and in a
/// homing. The machine goes on, and every position is exact.
#[test]
fn a_lost_position_read() {
    for fate in [RequestFate::Lose, RequestFate::LoseReply] {
        for (every, run) in [(2, 1), (3, 2)] {
            let (m, sim) = ready();
            let hits = Arc::new(Mutex::new(0));
            let (f, h, mut n) = (fate.clone(), hits.clone(), 0);
            sim.device(0).hook_requests(Some(Box::new(move |key, _| {
                if key != Position::REQ_ID {
                    return RequestFate::Pass;
                }
                n += 1;
                if n % every < run {
                    *h.lock().unwrap() += 1;
                    f.clone()
                } else {
                    RequestFate::Pass
                }
            })));
            for _ in 0..4 {
                zigzag(&m, 3).unwrap();
                settle(&m, &sim);
            }
            let runs = *hits.lock().unwrap();
            assert!(runs >= 10, "{runs}");
            m.home(&[]).unwrap();
            settle(&m, &sim);
            assert!(*hits.lock().unwrap() > runs);
            zigzag(&m, 3).unwrap();
            settle(&m, &sim);
        }
    }
}

/// A device that answers no position read any more is found in the time of
/// one request.
#[test]
fn a_device_that_answers_no_position_read() {
    let (m, sim) = ready();
    let clk = m.clock().clone();
    let first = Arc::new(Mutex::new(None));
    let (f, c) = (first.clone(), clk.clone());
    sim.device(0).hook_requests(Some(Box::new(move |key, _| {
        if key != Position::REQ_ID {
            return RequestFate::Pass;
        }
        f.lock().unwrap().get_or_insert(c.now());
        RequestFate::Lose
    })));
    let e = zigzag(&m, 3).unwrap_err().to_string();
    let took = clk.elapsed(first.lock().unwrap().unwrap());
    println!("{took:?}: {e}");
    assert!(took < Duration::from_millis(500 + 60), "{took:?}");
    assert!(e.contains("timeout waiting for kiseki/motion/pos"), "{e}");
}

/// Many short runs, each with position reads before and after it, on a link
/// that loses 1 % of all requests and 1 % of all answers.
#[test]
fn many_short_runs_on_a_lossy_link() {
    for seed in 1..=2u64 {
        let (m, sim) = ready();
        let lost = Arc::new(Mutex::new((0, 0)));
        let l = lost.clone();
        let mut x = seed * 0x9E37_79B9;
        sim.device(0).hook_requests(Some(Box::new(move |key, _| {
            // xorshift64
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let at = x % 100;
            if at < 2 {
                let mut l = l.lock().unwrap();
                l.0 += 1;
                l.1 += u32::from(key == Position::REQ_ID);
            }
            match at {
                0 => RequestFate::Lose,
                1 => RequestFate::LoseReply,
                _ => RequestFate::Pass,
            }
        })));
        for _ in 0..40 {
            zigzag(&m, 4).unwrap();
        }
        settle(&m, &sim);
        let (all, reads) = *lost.lock().unwrap();
        println!("seed {seed}: {all} lost, {reads} of them position reads");
        assert!(reads >= 3, "{reads} of {all}");
    }
}

/// Completions are not reported, so the host reads positions in the middle
/// of a run to know them, and it may keep little motion queued. Two tries
/// in a row are lost, again and again: no queue runs dry.
#[test]
fn position_reads_lost_in_the_middle_of_a_run() {
    let mut o = MachineOptions::default();
    o.queue.test_window = Some(24);
    let (sim, links) = SimPrinter::spawn(&config(ENDER), &sim_opts([100.0, 100.0, 20.0])).unwrap();
    let m = Machine::start(config(ENDER), links, o).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(60.0), Some(60.0), Some(5.0)], 50.0)
        .unwrap();
    m.take_warnings();
    sim.device(0).lose_credits(true);
    let lost = Arc::new(Mutex::new(0));
    let (l, mut running, mut n) = (lost.clone(), false, 0);
    sim.device(0).hook_requests(Some(Box::new(move |key, _| {
        running |= key == StartStream::REQ_ID;
        running &= key != EnqueueEnd::REQ_ID;
        if key != Position::REQ_ID || !running {
            return RequestFate::Pass;
        }
        n += 1;
        let mut l = l.lock().unwrap();
        let lose = n % 5 < 2 && *l < 20;
        *l += u32::from(lose);
        lose_if(lose)
    })));
    // Short, uneven zigzags: many segments.
    let (mut x, mut y) = (60.0, 60.0);
    for i in 0..500u32 {
        x += 0.15 * (f64::from(i * 37 % 101) / 50.0 - 1.0);
        y += if i % 2 == 0 { 0.15 } else { -0.15 };
        m.queue_move([Some(x), Some(y), None], None, 200.0).unwrap();
    }
    m.wait_idle().unwrap();
    sim.device(0).hook_requests(None);
    settle(&m, &sim);
    let lost = *lost.lock().unwrap();
    let least = m.motion_stats().min_buffered[0];
    println!("{lost} position reads lost, least queued {least:.4} s");
    assert_eq!(lost, 20);
    // No segment was lost; the reads have their warnings all the same, 10 s
    // apart, and every try sent again is in one.
    m.clock().sleep(Duration::from_secs(11));
    let w = m.take_warnings();
    let counts = w
        .iter()
        .filter_map(|w| w.split_once("position reads sent again: "))
        .map(|(_, n)| n.lines().next().unwrap().parse::<u32>().unwrap());
    assert_eq!(counts.sum::<u32>(), lost, "{w:#?}");
    assert!(!w.iter().any(|w| w.contains("segments sent again")));
}
