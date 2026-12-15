// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss timeout from the printer config, and a healthy host never
//! tripping it: idle, during a long dwell (a sleep outside the machine,
//! like G4) and during a long homing move, on every device including the
//! one the operation does not involve.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, HostLossTimeout};
use kiseki_machine::*;
use kiseki_proto::HostTimeout;
use std::time::Duration;

/// The CoreXY example with a 1 s (the minimum) host-loss timeout on both
/// devices.
fn cfg_1s() -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "id=\"corexy-tool\"\n}",
            "id=\"corexy-tool\"\n    host-loss-timeout 1\n}",
        )
        .replace(
            "id=\"corexy-main\"\n}",
            "id=\"corexy-main\"\n    host-loss-timeout 1\n}",
        );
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
    let cfg = cfg_1s();
    let so = sim_opts([100.0, 150.0, 10.0]);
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
    m.clock().sleep(Duration::from_millis(3_500));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(enables(&sim, n), on);
    // A dwell (G4 sleeps outside the machine lock).
    let g = kiseki_gcode_free_dwell(m.clock(), Duration::from_millis(3_500));
    assert!(g >= Duration::from_millis(3_500));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(enables(&sim, n), on);
    // A long homing move on X (local trigger on `main`): ~3.3 s of fast
    // approach while the `tool` device takes no part.
    let t0 = m.clock().now();
    m.home(&[Axis::X]).unwrap();
    let took = m.clock().elapsed(t0);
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
fn kiseki_gcode_free_dwell(clk: &kiseki_time::Clock, d: Duration) -> Duration {
    let t0 = clk.now();
    clk.sleep(d);
    clk.elapsed(t0)
}

/// The CoreXY example with `timeout` (a KDL value: seconds or `"off"`) as
/// the CAN tool's host-loss timeout; `None`: the default.
fn cfg_tool_timeout(timeout: Option<&str>) -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let text = match timeout {
        Some(t) => text.replace(
            "id=\"corexy-tool\"\n}",
            &format!("id=\"corexy-tool\"\n    host-loss-timeout {t}\n}}"),
        ),
        None => text,
    };
    config_text("host-loss-can", &text)
}

/// K-638: the CAN bring-up's busy wait covers the timeout the devices are
/// running, which the previous session set: the larger of the previous
/// config's longest and the new one's, plus the margin.
#[test]
fn can_busy_wait_covers_the_previous_sessions_timeout() {
    use kiseki_machine::devices::{discovery_options, longest_host_loss};
    let s = Duration::from_secs;
    let old = cfg_tool_timeout(Some("10"));
    let new = cfg_tool_timeout(Some("5"));
    assert_eq!(longest_host_loss(&old, "can0"), Some(s(10)));
    assert_eq!(longest_host_loss(&new, "can0"), Some(s(5)));
    assert_eq!(longest_host_loss(&new, "can1"), None);
    assert_eq!(
        longest_host_loss(&cfg_tool_timeout(None), "can0"),
        Some(s(5))
    );
    // A reload 10 s -> 5 s waits for 10 s (+ 2 s), not 5 s (+ 2 s).
    let prev = longest_host_loss(&old, "can0");
    assert_eq!(discovery_options(&new, "can0", prev).busy_wait, s(12));
    // Unknown (a restart): the new config's.
    assert_eq!(discovery_options(&new, "can0", None).busy_wait, s(7));
    // Shorter before: the new config's.
    assert_eq!(discovery_options(&old, "can0", Some(s(3))).busy_wait, s(12));
    // `off` before or now: no finite bound (counts as nothing; the
    // default 5 s + 2 s apply and the refusal tells to force).
    let off = cfg_tool_timeout(Some("\"off\""));
    assert_eq!(discovery_options(&off, "can0", None).busy_wait, s(7));
}
