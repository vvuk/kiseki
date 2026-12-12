// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Telemetry tap on a simulated printer in virtual time: a client gets the
//! hello and snapshots that describe the motion, and a run with the tap on
//! and a client attached is deterministic (two runs, identical motion
//! statistics, queue measurements, sync checkpoints and final position),
//! and agrees with a run without a tap on everything the plan decides.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;

use common::*;
use kiseki_machine::telemetry::{FeedItem, INTERVAL, Listen, Sink, Tap, TapOptions};
use kiseki_telemetry::Record;
use std::io::Read;
use std::sync::Arc;

/// What a run produced: plan-level numbers, and the finer measurements
/// (queue minima, sync checkpoints) that depend on how events interleave.
struct Outcome {
    plan: String,
    fine: String,
    min_buffered: Vec<f64>,
    records: Vec<Record>,
}

/// `sock`: run with the tap on and a client attached; `None`: the machine
/// is built without ever constructing a tap.
fn scenario(sock: Option<&std::path::Path>) -> Outcome {
    scenario_with(sock, None).0
}

/// [`scenario`] with an in-process sink instead of (or next to) the
/// socket: also returns what the sink received.
fn scenario_with(
    sock: Option<&std::path::Path>,
    sink: Option<(Sink, std::sync::mpsc::Receiver<FeedItem>)>,
) -> (Outcome, Vec<FeedItem>) {
    let (sink, rx) = match sink {
        Some((s, r)) => (Some(s), Some(r)),
        None => (None, None),
    };
    let tapped = sock.is_some() || sink.is_some();
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([280.0, 270.0, 6.0]);
    let (m, sim) = bring_up(&cfg, &so);
    let m = Arc::new(m);
    let tap = tapped.then(|| {
        Tap::start(
            &m,
            TapOptions {
                listen: sock
                    .map(|p| Listen::Unix(p.to_path_buf()))
                    .into_iter()
                    .collect(),
                source: "test".into(),
                interval: INTERVAL,
                sink,
            },
        )
        .unwrap()
    });
    let mut c = sock.map(|sock| {
        let c = std::os::unix::net::UnixStream::connect(sock).unwrap();
        c.set_nonblocking(true).unwrap();
        c
    });
    m.home(&[]).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    let mut drain = |buf: &mut Vec<u8>| {
        let Some(c) = c.as_mut() else { return };
        while let Ok(n) = c.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    };
    for i in 0..20 {
        let x = if i % 2 == 0 { 50.0 } else { 200.0 };
        m.queue_move(
            [Some(x), Some(50.0 + 5.0 * f64::from(i)), Some(5.0)],
            None,
            150.0,
        )
        .unwrap();
        drain(&mut buf);
    }
    m.wait_idle().unwrap();
    m.clock().sleep(INTERVAL * 3);
    drain(&mut buf);
    if let Some(t) = tap {
        t.stop();
        if let Some(sock) = sock {
            assert!(!sock.exists(), "socket removed at stop");
        }
    }
    let items: Vec<FeedItem> = rx.map(|r| r.try_iter().collect()).unwrap_or_default();
    let st = m.motion_stats();
    let plan = format!(
        "moves {} segs {:?} merged {} generated {} pos {:?}",
        st.moves,
        st.per_device,
        st.merged,
        st.generated,
        m.position()
    );
    let ticks: Vec<_> = st.sync.iter().map(|(d, t, _)| (*d, *t)).collect();
    let fine = format!(
        "{plan} min_buffered {:?} below {:?} worst_end {:?} sync {ticks:?} faults {:?}",
        st.min_buffered, st.below_guarantee, st.worst_end_error, st.last_fault
    );
    let records = String::from_utf8(buf)
        .unwrap()
        .lines()
        .map(|l| Record::from_line(l).unwrap())
        .collect();
    let min_buffered = st.min_buffered.clone();
    drop(m);
    sim.stop();
    (
        Outcome {
            plan,
            fine,
            min_buffered,
            records,
        },
        items,
    )
}

#[test]
fn tap_streams_and_stays_deterministic() {
    let dir = std::env::temp_dir().join(format!("kiseki-tap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = scenario(Some(&dir.join("a.sock")));
    let recs = &a.records;
    let Some(Record::Hello(h)) = recs.first() else {
        panic!("first record is not a hello: {:?}", recs.first());
    };
    assert_eq!(h.format, kiseki_telemetry::FORMAT);
    assert_eq!(h.devices.len(), 2);
    assert!(h.virtual_time);
    let snaps: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            Record::Snap(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(snaps.len() > 20, "{} snapshots", snaps.len());
    assert!(snaps.windows(2).all(|w| w[1].seq > w[0].seq));
    assert!(
        snaps
            .iter()
            .any(|s| s.motion.speed_mm_s.unwrap_or(0.0) > 50.0),
        "no snapshot saw the toolhead moving"
    );
    // No speed from a position that bring-up or homing set: none while no
    // axis is homed, and none above the moves' 150 mm/s (the first snapshot
    // used to read the jump to the start position as a speed).
    for s in &snaps {
        if s.motion.toolhead_mm.iter().all(Option::is_none) {
            assert_eq!(s.motion.speed_mm_s, None, "seq {}", s.seq);
        }
        assert!(
            s.motion.speed_mm_s.unwrap_or(0.0) <= 151.0,
            "seq {}: {:?} mm/s",
            s.seq,
            s.motion.speed_mm_s
        );
    }
    assert!(
        snaps.iter().any(|s| s.devices[0]
            .motors
            .iter()
            .any(|m| m.outstanding.unwrap_or(0) > 0)),
        "no outstanding segments seen"
    );
    assert!(snaps.iter().any(|s| s.devices[0].queued_s.is_some()));
    assert!(recs.iter().any(|r| matches!(r, Record::Event(_))));
    // The tap measured its own lock hold and never reports a clock
    // uncertainty before the model has samples.
    assert!(
        snaps
            .iter()
            .all(|s| s.tap.hold_us >= 0.0 && s.tap.clients == 1)
    );
    assert!(snaps.iter().any(|s| s.tap.hold_max_us > 0.0));
    for s in &snaps {
        for d in &s.devices {
            assert_eq!(d.clock.uncertainty_us.is_none(), d.clock.samples < 2);
        }
    }
    let b = scenario(Some(&dir.join("b.sock")));
    assert_eq!(
        a.fine, b.fine,
        "a run with the tap attached is not deterministic"
    );
    // Without a tap (never constructed): the same run, twice, bit-identical
    // in everything; and the plan is the tapped run's plan.
    let n1 = scenario(None);
    let n2 = scenario(None);
    assert_eq!(n1.fine, n2.fine, "an untapped run is not deterministic");
    assert_eq!(n1.plan, a.plan, "the tap changed the plan");
    // The sampler's lock takes zero virtual time but can reorder events at
    // the same instant: queue minima agree within a millisecond.
    for (x, y) in n1.min_buffered.iter().zip(&a.min_buffered) {
        assert!((x - y).abs() < 1e-3, "min_buffered {x} vs {y}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fault that happens while nobody is connected is in the ring a late
/// client gets after the hello.
#[test]
fn a_late_client_sees_a_fault_from_before_it_connected() {
    let dir = std::env::temp_dir().join(format!("kiseki-tap-late-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("late.sock");
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([280.0, 270.0, 6.0]);
    let (m, sim) = bring_up(&cfg, &so);
    let m = Arc::new(m);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![Listen::Unix(sock.clone())],
            source: "test".into(),
            interval: INTERVAL,
            sink: None,
        },
    )
    .unwrap();
    m.clock().sleep(INTERVAL * 12);
    m.halt("test fault");
    m.clock().sleep(INTERVAL * 30);
    let mut c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    c.set_nonblocking(true).unwrap();
    m.clock().sleep(INTERVAL * 4);
    let mut buf = Vec::new();
    let _ = c.read_to_end(&mut buf);
    tap.stop();
    let recs: Vec<Record> = String::from_utf8(buf)
        .unwrap()
        .lines()
        .map(|l| Record::from_line(l).unwrap())
        .collect();
    assert!(matches!(recs.first(), Some(Record::Hello(_))));
    let evs: Vec<_> = recs
        .iter()
        .filter_map(|r| match r {
            Record::Event(e) => Some(e),
            _ => None,
        })
        .collect();
    assert!(
        evs.iter()
            .any(|e| e.level == "fault" && e.message.contains("faulted")),
        "no fault event for the late client: {evs:?}"
    );
    // Events come before the first snapshot: they explain the state.
    let first_snap = recs.iter().position(|r| matches!(r, Record::Snap(_)));
    let last_ev = recs.iter().rposition(|r| matches!(r, Record::Event(_)));
    assert!(first_snap.is_none_or(|s| last_ev.is_some_and(|e| e < s)));
    drop(m);
    sim.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A printer that homes only X and Y (Z never homed) still reports a speed
/// while it moves in X and Y, and no snapshot reads the jump of a position
/// that homing set as a speed.
#[test]
fn speed_is_reported_with_z_unhomed() {
    let dir = std::env::temp_dir().join(format!("kiseki-tap-xy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("t.sock");
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    let m = Arc::new(m);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![Listen::Unix(sock.clone())],
            source: "test".into(),
            interval: INTERVAL,
            sink: None,
        },
    )
    .unwrap();
    let mut c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    c.set_nonblocking(true).unwrap();
    m.home(&[kiseki_config::Axis::X, kiseki_config::Axis::Y])
        .unwrap();
    for i in 0..6 {
        let x = if i % 2 == 0 { 50.0 } else { 200.0 };
        m.queue_move([Some(x), Some(100.0), None], None, 100.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    m.clock().sleep(INTERVAL * 3);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    while let Ok(n) = c.read(&mut chunk) {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    tap.stop();
    let snaps: Vec<_> = String::from_utf8(buf)
        .unwrap()
        .lines()
        .filter_map(|l| match Record::from_line(l).unwrap() {
            Record::Snap(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(
        snaps.iter().any(|s| s.motion.toolhead_mm[2].is_none()
            && s.motion.speed_mm_s.unwrap_or(0.0) > 50.0),
        "no speed with Z unhomed"
    );
    for s in &snaps {
        assert!(
            s.motion.speed_mm_s.unwrap_or(0.0) <= 101.0,
            "seq {}: {:?} mm/s",
            s.seq,
            s.motion.speed_mm_s
        );
    }
    drop(m);
    sim.stop();
}

/// The sink is a client that is always connected: hello first, then the
/// same records the socket gets, each with its line; two runs with a sink
/// are identical, and a run with a sink plans like an untapped one.
#[test]
fn a_sink_gets_the_stream_and_keeps_the_run_deterministic() {
    let (a, items) = scenario_with(None, Some(Sink::channel_with(10_000)));
    assert!(matches!(
        items.first().map(|i| &i.record),
        Some(Record::Hello(_))
    ));
    for i in &items {
        assert_eq!(i.record.to_line(), *i.line);
    }
    let snaps: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.record {
            Record::Snap(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(snaps.len() > 20, "{} snapshots", snaps.len());
    assert!(
        snaps.windows(2).all(|w| w[1].seq == w[0].seq + 1),
        "no gaps"
    );
    assert!(items.iter().any(|i| matches!(i.record, Record::Event(_))));
    let (b, _) = scenario_with(None, Some(Sink::channel_with(10_000)));
    assert_eq!(a.fine, b.fine, "a run with a sink is not deterministic");
    let n = scenario(None);
    assert_eq!(n.plan, a.plan, "the sink changed the plan");
    for (x, y) in n.min_buffered.iter().zip(&a.min_buffered) {
        assert!((x - y).abs() < 1e-3, "min_buffered {x} vs {y}");
    }
}

/// A channel nobody reads in time fills; the sampler never waits for it:
/// snapshots are dropped (`seq` gaps), the run finishes, and what does
/// arrive is the hello first, then records in time order.
#[test]
fn a_full_sink_drops_snapshots_and_never_blocks() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    let m = Arc::new(m);
    let (sink, rx) = Sink::channel_with(8);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![],
            source: "test".into(),
            interval: INTERVAL,
            sink: Some(sink),
        },
    )
    .unwrap();
    m.home(&[]).unwrap();
    // Read only now and then: far more ticks pass than the channel holds.
    let mut items: Vec<FeedItem> = Vec::new();
    for round in 0..3 {
        m.queue_move(
            [Some(50.0 + 100.0 * f64::from(round)), Some(60.0), Some(5.0)],
            None,
            150.0,
        )
        .unwrap();
        m.wait_idle().unwrap();
        m.clock().sleep(INTERVAL * 30);
        let got: Vec<FeedItem> = rx.try_iter().collect();
        assert!(got.len() <= 8, "the channel holds what fits");
        items.extend(got);
    }
    tap.stop();
    drop(m);
    sim.stop();
    assert!(matches!(items[0].record, Record::Hello(_)));
    assert_eq!(
        items
            .iter()
            .filter(|i| matches!(i.record, Record::Hello(_)))
            .count(),
        1
    );
    let seqs: Vec<u64> = items
        .iter()
        .filter_map(|i| match &i.record {
            Record::Snap(s) => Some(s.seq),
            _ => None,
        })
        .collect();
    assert!(seqs.windows(2).all(|w| w[1] > w[0]), "{seqs:?}");
    assert!(
        seqs.windows(2).any(|w| w[1] > w[0] + 1),
        "snapshots were dropped: {seqs:?}"
    );
    // Events (some from homing) keep their order.
    let ev: Vec<f64> = items
        .iter()
        .filter_map(|i| match &i.record {
            Record::Event(e) => Some(e.t_s),
            _ => None,
        })
        .collect();
    assert!(ev.windows(2).all(|w| w[1] >= w[0]), "{ev:?}");
    // And a stuck sink does not change the plan.
    let (a, _) = scenario_with(None, Some(Sink::channel_with(2)));
    let n = scenario(None);
    assert_eq!(n.plan, a.plan, "a stuck sink changed the plan");
}

/// A sink whose receiver is gone is removed: the tap carries on (a socket
/// client still gets every snapshot) and `detach` hands back no sink.
#[test]
fn a_gone_receiver_removes_the_sink() {
    let dir = std::env::temp_dir().join(format!("kiseki-tap-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("g.sock");
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    let m = Arc::new(m);
    let (sink, rx) = Sink::channel_with(8);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![Listen::Unix(sock.clone())],
            source: "test".into(),
            interval: INTERVAL,
            sink: Some(sink),
        },
    )
    .unwrap();
    let mut client = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    client.set_nonblocking(true).unwrap();
    let mut got = Vec::new();
    let mut read = |got: &mut Vec<u8>| {
        let mut chunk = [0u8; 65536];
        while let Ok(n) = client.read(&mut chunk) {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&chunk[..n]);
        }
    };
    let max_seq = |got: &[u8]| {
        String::from_utf8_lossy(got)
            .lines()
            .filter_map(|l| match Record::from_line(l) {
                Ok(Record::Snap(s)) => Some(s.seq),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    };
    m.clock().sleep(INTERVAL * 6);
    assert!(rx.try_iter().count() > 0, "the sink was fed");
    read(&mut got);
    let before = max_seq(&got);
    assert!(before > 0);
    drop(rx);
    m.clock().sleep(INTERVAL * 20);
    read(&mut got);
    assert!(
        max_seq(&got) >= before + 10,
        "the client kept getting snapshots"
    );
    let bound = tap.detach().expect("detached");
    assert!(!bound.has_sink(), "the sink went with its receiver");
    // Started again: nothing to send to, so the tap is back to watching.
    let tap = bound.start(&m).unwrap();
    m.clock().sleep(INTERVAL * 6);
    tap.stop();
    drop(m);
    sim.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// `detach` keeps a live sink for the next machine: the new start sends a
/// new hello first and `seq` starts at 1 again.
#[test]
fn the_sink_survives_detach_and_start_with_a_new_hello() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 270.0, 6.0]));
    let m = Arc::new(m);
    let (sink, rx) = Sink::channel_with(10_000);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![],
            source: "test".into(),
            interval: INTERVAL,
            sink: Some(sink),
        },
    )
    .unwrap();
    m.clock().sleep(INTERVAL * 6);
    let bound = tap.detach().expect("detached");
    assert!(bound.has_sink(), "a live sink is kept");
    let first: Vec<FeedItem> = rx.try_iter().collect();
    assert!(matches!(first[0].record, Record::Hello(_)));
    let last_seq = first
        .iter()
        .rev()
        .find_map(|i| match &i.record {
            Record::Snap(s) => Some(s.seq),
            _ => None,
        })
        .unwrap();
    assert!(last_seq >= 5);
    let tap = bound.start(&m).unwrap();
    m.clock().sleep(INTERVAL * 6);
    tap.stop();
    let second: Vec<FeedItem> = rx.try_iter().collect();
    assert!(matches!(second[0].record, Record::Hello(_)));
    let first_snap = second.iter().find_map(|i| match &i.record {
        Record::Snap(s) => Some(s.seq),
        _ => None,
    });
    assert_eq!(first_snap, Some(1));
    drop(m);
    sim.stop();
}
