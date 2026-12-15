// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-qung, review finding 1, through the daemon: its bring-up fails
//! after the mainboard was started (the toolhead is locked out) and is
//! retried every 2 s; the boards persist across the retries
//! ([`Reattach`]), as real boards do. The mainboard, left with every
//! driver enabled and the bed heating by a host that died, is released
//! and its heater off by the first failed attempt, and stays so; its
//! host-loss timeout is never changed. Virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::Summary;
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{Reattach, SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineLink, MachineOptions};
use kiseki_printer::{Daemon, DaemonOptions, LinkSource, Links};
use kiseki_proto::{HOST_TIMEOUT_DEFAULT_MS, HostTimeout};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The simulator's CoreXY printer with the toolhead on USB.
fn config(dir: &Path) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            r#"link "can" interface="can0" id="corexy-tool""#,
            r#"link "usb" id="corexy-tool""#,
        );
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

#[test]
fn a_retried_failing_bring_up_keeps_a_dead_hosts_board_released() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let dir = std::env::temp_dir().join(format!("kiseki-printer-failed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = config(&dir);
    let clock = kiseki_time::World::new(17);
    let so = SimOptions {
        clock: Some(clock.clone()),
        seed: 17,
        start: Some([150.0, 150.0, 10.0]),
        ..SimOptions::default()
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let ports: Arc<Mutex<Vec<Reattach>>> = Arc::new(Mutex::new(
        links
            .into_iter()
            .map(|l| Reattach::new(l).unwrap())
            .collect(),
    ));
    let relink = |p: &Mutex<Vec<Reattach>>| -> Vec<MachineLink> {
        p.lock().unwrap().iter_mut().map(Reattach::link).collect()
    };
    let main_enabled = || sim.device(0).outputs().enabled.iter().any(|e| *e);
    let main_heating = || {
        let th = sim.device(0).thermal();
        th.lock().unwrap().heater_on.iter().any(|h| *h)
    };
    // The host that dies with main energised and the bed heating.
    let m = Machine::start(cfg.clone(), relink(&ports), MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.set_temperature("bed", 100.0).unwrap();
    clock.sleep(Duration::from_millis(500));
    assert!(main_enabled() && main_heating());
    for p in ports.lock().unwrap().iter() {
        p.sever();
    }
    let died = clock.now();
    let _ = clock.spawn_daemon("dead-host-drop", move || drop(m));
    sim.device(1).inject_tick_overrun();
    // The daemon, with a source that reattaches the same boards.
    let attempts = Arc::new(AtomicU32::new(0));
    let source: LinkSource = {
        let (ports, attempts) = (ports.clone(), attempts.clone());
        Box::new(move |_, _| {
            attempts.fetch_add(1, Ordering::SeqCst);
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
    let opts = DaemonOptions::new("corexy-usb-tool", Ok(cfg), source, &dir);
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let c = daemon.handle().client();
    let (mut first_fail, mut released, mut heater_off) = (None, None, None);
    while clock.elapsed(died) < Duration::from_secs(60) {
        clock.sleep(Duration::from_millis(10));
        let at = clock.elapsed(died);
        if first_fail.is_none() {
            let d = c.state().unwrap();
            if d.summary == Summary::NoDevice {
                let e = d.last_error.unwrap();
                assert!(e.contains("device `tool` is locked out"), "{e}");
                assert!(!e.contains("making the devices"), "cleanup failed: {e}");
                first_fail = Some(at);
            }
        }
        if main_enabled() {
            assert!(released.is_none(), "re-enabled at {at:?}");
        } else {
            released.get_or_insert(at);
        }
        if main_heating() {
            assert!(heater_off.is_none(), "heater on again at {at:?}");
        } else {
            heater_off.get_or_insert(at);
        }
    }
    let n = attempts.load(Ordering::SeqCst);
    println!(
        "{n} attempts; first failure seen {first_fail:?}, released {released:?}, heater off {heater_off:?} (from the host's death)"
    );
    let first = first_fail.expect("a failed bring-up");
    // Every 2 s after the previous attempt ended (each takes about 0.2 s).
    assert!(n >= 27, "{n} attempts in 60 s");
    // Released and off by the time the first failure is published (the
    // state is sampled every 10 ms), long before main's own 5 s timeout.
    assert!(released.unwrap() <= first, "{released:?} {first:?}");
    assert!(heater_off.unwrap() <= first, "{heater_off:?} {first:?}");
    assert!(first < Duration::from_secs(1), "{first:?}");
    daemon.shutdown();
    // Main's host-loss timeout is still the dead host's (the config's
    // would have been set only after a whole bring-up).
    let MachineLink::Virtual(l) = ports.lock().unwrap()[0].link() else {
        unreachable!()
    };
    let mut q = kiseki_host::Client::new(l);
    q.identify().unwrap();
    assert_eq!(
        q.host_timeout(None).unwrap(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    drop(q);
    sim.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
