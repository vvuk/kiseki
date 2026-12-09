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
use kiseki_machine::telemetry::{INTERVAL, Listen, Tap, TapOptions};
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
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([280.0, 270.0, 6.0]);
    let (m, sim) = bring_up(&cfg, &so);
    let m = Arc::new(m);
    let tap = sock.map(|sock| {
        Tap::start(
            &m,
            TapOptions {
                listen: vec![Listen::Unix(sock.to_path_buf())],
                source: "test".into(),
                interval: INTERVAL,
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
        assert!(!sock.unwrap().exists(), "socket removed at stop");
    }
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
    Outcome {
        plan,
        fine,
        min_buffered,
        records,
    }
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
