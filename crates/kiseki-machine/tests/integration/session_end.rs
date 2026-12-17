// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `Machine::shutdown_report`: how every device took the session's end,
//! on the simulator. A device whose link failed is reported as such (by
//! its own link state, whatever any other device's error was); a device
//! whose link works but does not answer is reported as not confirming,
//! even when another device's link failed first.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{Reattach, SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn trident() -> PrinterConfig {
    PrinterConfig::load(
        root().join("configs/sim/trident-chamber-heat.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap()
}

fn start(seed: u64) -> (SimPrinter, Vec<Reattach>, Machine) {
    let cfg = trident();
    let so = SimOptions {
        clock: Some(kiseki_time::World::new(seed)),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (sim, ports, m)
}

/// Every device answers: every one confirmed, with its motors counted.
#[test]
fn a_session_end_every_device_answers_is_confirmed() {
    let (_sim, _ports, m) = start(5);
    let r = m.shutdown_report().unwrap();
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(DeviceEnd::confirmed), "{r:?}");
    let motors: Vec<(&str, usize)> = r.iter().map(|d| (d.device.as_str(), d.motors)).collect();
    assert_eq!(motors, [("main", 5), ("tool", 1)]);
    // Already shut down: nothing is sent, nothing confirmed now.
    assert!(m.shutdown_report().is_none());
    assert!(m.shutdown().is_ok());
}

/// The toolhead's link fails and the mainboard stops answering (its link
/// still works): the toolhead is reported gone, and the mainboard's
/// unconfirmed releases are reported too, not hidden behind the other
/// device's link error.
#[test]
fn a_failed_link_does_not_hide_a_device_that_did_not_answer() {
    let (sim, ports, m) = start(6);
    let clk = m.clock().clone();
    let tool = m.config().device_index("tool").unwrap();
    let main = m.config().device_index("main").unwrap();
    ports[tool].sever();
    let mut seen = false;
    for _ in 0..200 {
        if m.status().devices[tool].link_failed.is_some() {
            seen = true;
            break;
        }
        clk.sleep(Duration::from_millis(20));
    }
    assert!(seen, "the severed link is seen within 4 s");
    sim.device(main).mute(true);
    let r = m.shutdown_report().unwrap();
    let t = &r[tool];
    assert!(t.link_failed.is_some() && !t.confirmed(), "{t:?}");
    assert_eq!(t.motors, 1);
    let b = &r[main];
    assert!(b.link_failed.is_none() && !b.confirmed(), "{b:?}");
    assert_eq!(
        b.unconfirmed
            .iter()
            .filter(|u| u.contains("release not confirmed"))
            .count(),
        5,
        "{b:?}"
    );
    assert!(b.release_error.is_some());
}
