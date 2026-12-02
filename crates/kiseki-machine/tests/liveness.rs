// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-ah7s: a healthy session never times out now that reads (the plain
//! clock exchange among them) no longer restart a device's host-loss
//! timer: its lifeline is `kiseki/host/alive` (`docs/protocol.md` "Host
//! liveness"). Idle sessions with drivers enabled, nothing moving and no
//! heaters, held for 10 minutes of virtual time at the shortest timeout
//! (1 s) on every device: a USB mainboard with a CAN toolhead (point to
//! point and on a shared simulated CAN bus), a single USB board, and a
//! mainboard with a probe-only RP2040 (Eddy USB) device; with link jitter
//! and the slow up-links the simulator has.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

/// Insert `host-loss-timeout 1` (1 s, the minimum) into every device block.
fn with_1s(text: &str) -> String {
    let mut out = String::new();
    let mut in_dev = false;
    for l in text.lines() {
        if l.starts_with("device ") {
            in_dev = true;
        }
        if in_dev && l == "}" {
            out.push_str("    host-loss-timeout 1\n");
            in_dev = false;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

fn eddy_usb(text: &str) -> String {
    text.replace(
        "eddy-probe \"eddy\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {",
        "device \"eddy\" board=\"btt-eddy-usb\" {\n    link \"usb\" id=\"eddy-usb\"\n}\neddy-probe \"eddy\" sensor=\"eddy:LDC\" {\n    i2c-khz 100\n    i2c-internal-pull-ups #true",
    )
}

/// Bring up, enable, sit idle for 10 minutes; every device's drivers stay
/// as they were and nothing latched a fault.
fn idle_ten_minutes(name: &str, text: &str, so: SimOptions) {
    let cfg = config_text(name, &with_1s(text));
    assert!(
        cfg.devices
            .iter()
            .all(|d| d.host_loss_timeout == kiseki_config::HostLossTimeout::Millis(1_000)),
        "{name}"
    );
    let n = cfg.devices.len();
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let on: Vec<Vec<bool>> = (0..n).map(|i| sim.device(i).outputs().enabled).collect();
    assert!(on[0].iter().any(|e| *e), "{name}: nothing enabled");
    let t0 = m.clock().now();
    for _ in 0..600 {
        m.clock().sleep(Duration::from_secs(1));
        assert_eq!(m.state(), State::Ready, "{name}");
        for (i, want) in on.iter().enumerate() {
            assert_eq!(&sim.device(i).outputs().enabled, want, "{name}: device {i}");
        }
    }
    println!(
        "{name}: {n} device(s) held {:?} at a 1 s host-loss timeout",
        m.clock().elapsed(t0)
    );
    m.with_devices(|devs, _| {
        for d in devs.iter_mut() {
            assert_eq!(d.client.clear_fault().unwrap(), None, "{name}");
        }
    });
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn slow(so: &mut SimOptions) {
    // Up-links 6 ms and 40 ms (the slowest the eddy-probe tests use),
    // 100 us jitter each way (more and the clock model refuses moves), drifting clocks.
    so.delay_up = vec![Duration::from_millis(6), Duration::from_millis(40)];
    so.jitter = vec![Duration::from_micros(100)];
    so.drift_ppm = vec![150.0, -150.0];
}

#[test]
fn idle_usb_and_can_session_holds_ten_minutes() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    slow(&mut so);
    // A 40 ms up-link from this toolhead fails the bring-up's enable
    // with the default timeout as well: 6 ms here.
    so.delay_up = vec![Duration::from_millis(6)];
    idle_ten_minutes("liveness-corexy-p2p", &text, so);
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    so.can_bus = true;
    so.jitter = vec![Duration::from_micros(100)];
    idle_ten_minutes("liveness-corexy-canbus", &text, so);
}

#[test]
fn idle_single_usb_session_holds_ten_minutes() {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes("liveness-ender3", &text, so);
}

#[test]
fn idle_session_with_a_probe_only_rp2040_holds_ten_minutes() {
    let text = eddy_usb(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap(),
    );
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes("liveness-ender3-eddy-usb", &text, so);
}
