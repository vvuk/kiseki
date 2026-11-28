// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Telemetry tap on a simulated printer in virtual time: a client gets the
//! hello and snapshots that describe the motion, and a run with the tap on
//! and a client attached is deterministic (two runs, identical motion
//! statistics and final position).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;

use common::*;
use kiseki_machine::telemetry::{INTERVAL, Listen, Tap, TapOptions};
use kiseki_telemetry::Record;
use std::io::Read;
use std::sync::Arc;

fn scenario(sock: &std::path::Path) -> (String, Vec<Record>) {
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([280.0, 270.0, 6.0]);
    let (m, sim) = bring_up(&cfg, &so);
    let m = Arc::new(m);
    let tap = Tap::start(
        &m,
        TapOptions {
            listen: vec![Listen::Unix(sock.to_path_buf())],
            source: "test".into(),
            interval: INTERVAL,
        },
    )
    .unwrap();
    let mut c = std::os::unix::net::UnixStream::connect(sock).unwrap();
    c.set_nonblocking(true).unwrap();
    m.home(&[]).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 65536];
    let mut drain = |buf: &mut Vec<u8>| {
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
    tap.stop();
    assert!(!sock.exists(), "socket removed at stop");
    let st = m.motion_stats();
    let summary = format!(
        "moves {} segs {:?} merged {} generated {} pos {:?}",
        st.moves,
        st.per_device,
        st.merged,
        st.generated,
        m.position()
    );
    let recs = String::from_utf8(buf)
        .unwrap()
        .lines()
        .map(|l| Record::from_line(l).unwrap())
        .collect();
    drop(m);
    sim.stop();
    (summary, recs)
}

#[test]
fn tap_streams_and_stays_deterministic() {
    let dir = std::env::temp_dir().join(format!("kiseki-tap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, recs) = scenario(&dir.join("a.sock"));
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
    assert!(
        snaps.iter().any(|s| s.devices[0]
            .motors
            .iter()
            .any(|m| m.outstanding.unwrap_or(0) > 0)),
        "no outstanding segments seen"
    );
    assert!(snaps.iter().any(|s| s.devices[0].queued_s.is_some()));
    assert!(recs.iter().any(|r| matches!(r, Record::Event(_))));
    let (b, _) = scenario(&dir.join("b.sock"));
    assert_eq!(a, b, "a run with the tap attached is not deterministic");
    let _ = std::fs::remove_dir_all(&dir);
}
