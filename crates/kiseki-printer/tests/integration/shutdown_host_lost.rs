// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Whether a daemon's normal stop leaves a `HostLost` fault on the board
//! (hwtests 224 and 228, slice 6 fix round of ksk-s4w3). A daemon that
//! enabled the motors, moved and heated, then shut down normally, turns
//! the heaters off and releases every driver before it lets go of the
//! link; the device's host-loss timer then expires on an idle board and
//! latches nothing (fw-core raises `HostLost` only when something was
//! moving, enabled or heating). The control case, the same board left by
//! a host that died energised, does latch it, so the read is sound.
//! The boards persist across hosts ([`Reattach`]), as real boards do.
//! Virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, GcodeRunParams, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{Reattach, SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineLink, MachineOptions};
use kiseki_printer::{Daemon, DaemonOptions, LinkSource, Links};
use kiseki_proto::FaultCode;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

/// The fault the board holds now, read by a fresh host link.
fn held_fault(ports: &Mutex<Vec<Reattach>>) -> Option<kiseki_proto::Fault> {
    let MachineLink::Virtual(l) = ports.lock().unwrap()[0].link() else {
        unreachable!()
    };
    let mut q = kiseki_host::Client::new(l);
    q.identify().unwrap();
    q.clear_fault().unwrap()
}

fn spawn(
    clock: &kiseki_time::Clock,
    cfg: &PrinterConfig,
) -> (SimPrinter, Arc<Mutex<Vec<Reattach>>>) {
    let so = SimOptions {
        clock: Some(clock.clone()),
        seed: 5,
        start: Some([100.0, 100.0, 10.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(cfg, &so).unwrap();
    let ports = Arc::new(Mutex::new(
        links
            .into_iter()
            .map(|l| Reattach::new(l).unwrap())
            .collect::<Vec<_>>(),
    ));
    (sim, ports)
}

#[test]
fn a_normal_daemon_stop_leaves_no_host_lost() {
    kiseki_link::owner::private_lock_dir_for_tests();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("printer-shutdown-hostlost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = config();
    let clock = kiseki_time::World::new(5);
    let (sim, ports) = spawn(&clock, &cfg);
    let source: LinkSource = {
        let ports = ports.clone();
        Box::new(move |_, _| {
            Ok(Links {
                links: ports
                    .lock()
                    .unwrap()
                    .iter_mut()
                    .map(Reattach::link)
                    .collect(),
                notes: Vec::new(),
                on_close: None,
                sim: None,
            })
        })
    };
    let opts = DaemonOptions::new("ender3", Ok(cfg.clone()), source, &dir);
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    let d = c
        .wait_state(Duration::from_secs(30), |d| {
            d.summary != Summary::Connecting
        })
        .expect("bring-up");
    assert_eq!(d.summary, Summary::Idle, "{d:?}");
    for line in ["M17", "G28 X", "G91", "G1 X5 F600", "M104 S200", "M140 S60"] {
        c.call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
            .unwrap();
    }
    clock.sleep(Duration::from_millis(500));
    assert!(sim.device(0).outputs().enabled.iter().any(|e| *e));
    assert!(
        sim.device(0)
            .thermal()
            .lock()
            .unwrap()
            .heater_on
            .iter()
            .any(|h| *h)
    );
    // The normal stop (what SIGTERM/SIGINT run).
    daemon.shutdown();
    // Well past the board's host-loss timeout.
    clock.sleep(Duration::from_secs(12));
    assert!(!sim.device(0).outputs().enabled.iter().any(|e| *e));
    let f = held_fault(&ports);
    assert!(f.is_none(), "a normal stop left {f:?}");

    // Control: a host that dies with the drivers enabled leaves HostLost.
    let links = ports
        .lock()
        .unwrap()
        .iter_mut()
        .map(Reattach::link)
        .collect();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    for p in ports.lock().unwrap().iter() {
        p.sever();
    }
    let _ = clock.spawn_daemon("dead-host-drop", move || drop(m));
    clock.sleep(Duration::from_secs(12));
    let f = held_fault(&ports).expect("a dead host's HostLost");
    assert_eq!(f.code, FaultCode::HostLost, "{f:?}");
    sim.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
