// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Real time on purpose (see docs/development.md, "Time in tests"): the
//! printer behind ptys (serial framing, real reader/writer threads, real
//! clock sync). This binary holds only real-time tests and runs them one
//! at a time, so no virtual world competes with them for the CPU. Like a
//! real caller they retry an operation the clock policy refused ("try
//! again"); the limit itself is not loosened.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{FaultCode, HostTimeout};
use std::sync::Mutex;
use std::time::Duration;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Run `op` again (at most 3 times) when the clock policy refused it.
fn retry<T>(what: &str, mut op: impl FnMut() -> Result<T, MachineError>) -> T {
    for attempt in 1..=3 {
        match op() {
            Ok(v) => return v,
            Err(e) if attempt < 3 && e.to_string().contains("try again") => {
                println!("{what}: {e}; retrying");
            }
            Err(e) => panic!("{what}: {e}"),
        }
    }
    unreachable!()
}

#[test]
fn real_time_home_and_move_over_ptys() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let so = SimOptions {
        pty: true,
        start: Some([30.0, 25.0, 4.0]),
        ..SimOptions::default()
    };
    assert!(so.clock.is_none());
    let (m, sim) = bring_up(&cfg, &so);
    assert!(!m.clock().is_virtual());
    retry("home", || m.home(&[]));
    assert_eq!(m.homed(), [true; 3]);
    for t in [[50.0, 50.0, 5.0], [120.0, 80.0, 6.0]] {
        retry("move", || {
            m.move_to([Some(t[0]), Some(t[1]), Some(t[2])], 40.0)
        });
        let host = m.position().toolhead.map(Option::unwrap);
        let phys = sim.toolhead();
        for a in Axis::ALL {
            let i = a.index();
            // One microstep plus the stated reference uncertainty (well
            // below 0.01 mm on a local endstop).
            assert!(
                (host[i] - t[i]).abs() < 0.01,
                "{a}: host {} vs {}",
                host[i],
                t[i]
            );
            assert!(
                (phys[i] - host[i]).abs() < 0.02,
                "{a}: physical {} vs host {}",
                phys[i],
                host[i]
            );
        }
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

fn latch_host_lost_unseen(m: &Machine) {
    m.with_devices(|devs, _| {
        let c = &mut devs[0].client;
        c.host_timeout(Some(HostTimeout::Millis(1_000))).unwrap();
        m.clock().sleep(Duration::from_millis(1_600));
        c.pump(Duration::from_millis(20)).unwrap();
        c.drain_events();
    });
}

#[test]
fn fault_from_an_earlier_session_is_reported_and_cleared_at_connect() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let _s = serial();
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let so = SimOptions {
        pty: true,
        time_scale: 1.0,
        start: Some([20.0, 20.0, 3.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let path = sim.pty_path(0).unwrap().to_string();
    // Session 1 ends with HostLost latched on the device.
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    retry("enable", || m.enable());
    latch_host_lost_unseen(&m);
    assert!(m.cleared_faults().is_empty());
    drop(m);
    // Session 2: reported, cleared, bring-up and enable work.
    let link = kiseki_link::serial::SerialLink::open(&path).unwrap();
    let m = Machine::start(
        cfg,
        vec![MachineLink::Serial(link)],
        MachineOptions::default(),
    )
    .unwrap();
    let c = m.cleared_faults();
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].fault.code, FaultCode::HostLost);
    let msg = c[0].to_string();
    println!("{msg}");
    assert!(msg.contains("HostLost") && msg.contains("previous session"));
    retry("enable", || m.enable());
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
