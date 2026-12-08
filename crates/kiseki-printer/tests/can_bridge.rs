// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon with a mainboard as the CAN adapter (`bridge "can"`,
//! docs/can-bridge-proposal.md "The daemon while `can0` is down or absent")
//! in virtual time: an interface that never appears leaves the daemon in
//! `no-device` with the cause; the interface vanishing with the mainboard
//! faults the session with the toolhead's link lost; a reconnect (the
//! machine restart) brings it back once the interface is there again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{Call, StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimBridgeNet, SimOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bridged(test: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replacen(
            "    link \"usb\" id=\"trident-manta\"\n",
            "    link \"usb\" id=\"trident-manta\"\n    bridge \"can\" interface=\"can0\"\n",
            1,
        );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("printer-bridge-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let cfg = PrinterConfig::load(
        &f,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(cfg.devices[0].bridge.is_some());
    kiseki_machine::sim::with_model_calibration(cfg)
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    sim: SimSlot,
    dir: PathBuf,
}

impl Rig {
    fn new(test: &str, seed: u64, net: SimBridgeNet) -> Rig {
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("printer-bridge-state-{test}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            can_bus: true,
            bridge_net: net,
            start: Some([150.0, 150.0, 10.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new("trident-bridge", Ok(bridged(test)), source, &dir);
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            sim,
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

#[test]
fn the_bridge_interface_vanishing_faults_and_a_reconnect_brings_it_back() {
    let r = Rig::new("vanish", 31, SimBridgeNet::default());
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::Idle);
    // The Manta resets: the bridge's interface goes with it.
    r.sim.lock().unwrap().as_ref().unwrap().unplug_device(0);
    let d = wait(&c, 10, |d| d.summary == Summary::Faulted);
    let m = d.machine.as_ref().unwrap();
    println!("{:?}", m.reason);
    assert!(
        m.reason.as_deref().unwrap().contains("`tool` link lost"),
        "{m:?}"
    );
    assert!(m.devices[1].link_failed.is_some(), "{m:?}");
    // The existing recovery: restart the machine (a reconnect), a new
    // bring-up that finds the new interface.
    let t0 = r.clock.now();
    c.call(Call::SessionReconnect).unwrap();
    let d = wait(&c, 30, |d| d.summary == Summary::Idle);
    println!(
        "reconnect: {:.1} s of virtual time",
        r.clock.elapsed(t0).as_secs_f64()
    );
    assert!(d.last_error.is_none(), "{d:?}");
}

#[test]
fn a_bridge_interface_that_never_appears_leaves_the_daemon_without_a_device() {
    let r = Rig::new(
        "absent",
        32,
        SimBridgeNet {
            appears_after: None,
            ..SimBridgeNet::default()
        },
    );
    let c = r.client();
    let d = wait(&c, 30, |d| d.summary == Summary::NoDevice);
    let e = d.last_error.unwrap();
    println!("{e}");
    assert!(
        e.contains("CAN interface `can0`, the bridge of device `main`")
            && e.contains("did not appear within 5 s"),
        "{e}"
    );
}
