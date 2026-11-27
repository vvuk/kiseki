// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss timeout from the printer config, and a healthy host never
//! tripping it: idle, during a long dwell (a sleep outside the machine,
//! like G4) and during a long homing move, on every device including the
//! one the operation does not involve.
// Real-time test (see docs/development.md, "Time in tests").
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::{Axis, HostLossTimeout};
use kiseki_machine::*;
use kiseki_proto::HostTimeout;
use std::time::{Duration, Instant};

/// The CoreXY example with a 1 s (the minimum) host-loss timeout on both
/// devices.
fn cfg_1s() -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("printers/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace("node-id=1\n}", "node-id=1\n    host-loss-timeout 1\n}")
        .replace("-if00\"\n}", "-if00\"\n    host-loss-timeout 1\n}");
    let cfg = config_text("host-loss", &text);
    assert!(
        cfg.devices
            .iter()
            .all(|d| d.host_loss_timeout == HostLossTimeout::Millis(1_000))
    );
    cfg
}

/// Driver enable state of every motor of every device.
fn enables(sim: &kiseki_machine::sim::SimPrinter, n: usize) -> Vec<Vec<bool>> {
    (0..n).map(|i| sim.device(i).outputs().enabled).collect()
}

#[test]
fn healthy_host_never_trips_the_timeout() {
    let _s = serial();
    let cfg = cfg_1s();
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    so.time_scale = 1.0;
    let (m, sim) = bring_up(&cfg, &so);
    // Bring-up applied and verified the setting.
    m.with_devices(|devs, _| {
        for d in devs.iter_mut() {
            assert_eq!(
                d.client.host_timeout(None).unwrap(),
                HostTimeout::Millis(1_000)
            );
        }
    });
    let n = cfg.devices.len();
    let on = enables(&sim, n);
    // The six configured steppers on `main` are energised.
    assert_eq!(on[0].iter().filter(|e| **e).count(), 6, "{on:?}");
    // Idle (only the clock service talks) for 3.5x the timeout.
    std::thread::sleep(Duration::from_millis(3_500));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(enables(&sim, n), on);
    // A dwell (G4 sleeps outside the machine lock).
    let g = kiseki_gcode_free_dwell(Duration::from_millis(3_500));
    assert!(g >= Duration::from_millis(3_500));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(enables(&sim, n), on);
    // A long homing move on X (local trigger on `main`): ~3.3 s of fast
    // approach while the `tool` device takes no part.
    let t0 = Instant::now();
    m.home(&[Axis::X]).unwrap();
    let took = t0.elapsed();
    println!("homing X took {took:?}");
    assert!(took > Duration::from_secs(3), "{took:?}");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(enables(&sim, n), on);
    // No device latched anything (in particular no HostLost).
    m.with_devices(|devs, _| {
        for d in devs.iter_mut() {
            let f = d.client.clear_fault().unwrap();
            assert!(f.is_none(), "{f:?}");
        }
    });
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The dwell as `kiseki-gcode` runs G4: a plain sleep on the caller's
/// thread, the machine idle.
fn kiseki_gcode_free_dwell(d: Duration) -> Duration {
    let t0 = Instant::now();
    std::thread::sleep(d);
    t0.elapsed()
}
