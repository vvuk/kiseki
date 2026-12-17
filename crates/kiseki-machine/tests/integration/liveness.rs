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
//!
//! Two variants of each: the example config as it is (heaters, fans, LEDs:
//! their periodic `heater/set` and `pwm/set` COUNT as host traffic at the
//! device and would keep it alive on their own, so these prove nothing
//! about the lifeline), and a bare config (`common::bare`: no heaters,
//! temperature sensors, fans, LEDs or neopixels, so nothing but
//! `kiseki/host/alive` can restart the timer: review finding 1). Every
//! test also asserts on the DEVICE side, from the instants the simulator
//! logged each restart of the host-loss timer, that no device was left
//! longer than 250 ms plus link delay without a counting message: the
//! property is measured, not inferred from "no HostLost".
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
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
        "eddy-probe \"eddy\" bus=\"probe\" {",
        "device \"eddy-usb\" board=\"btt-eddy-usb\" {\n    link \"usb\" id=\"eddy-usb\"\n}\ni2c-bus \"ldc\" from=\"eddy-usb:LDC-I2C-BUS\" {\n    speed-khz 100\n    internal-pull-ups #true\n}\neddy-probe \"eddy\" from=\"eddy-usb:LDC\" bus=\"ldc\" {",
    )
}

/// Bring up, enable, sit idle for 10 minutes; every device's drivers stay
/// as they were and nothing latched a fault.
fn idle_ten_minutes(name: &str, text: &str, so: SimOptions) {
    let cfg = config_text(name, &with_1s(text));
    idle_ten_minutes_cfg(name, cfg, so);
}

fn idle_ten_minutes_cfg(name: &str, cfg: kiseki_config::PrinterConfig, so: SimOptions) {
    let so = recording(so);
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
    let from: Vec<usize> = (0..n).map(|i| sim.device(i).host_heard_len()).collect();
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
    for (i, f) in from.iter().enumerate() {
        assert_lifeline_gap(name, &sim, &so, i, *f);
    }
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
    // 6 ms here (a 40 ms up-link failed the enable before ksk-6kxy;
    // `slow_uplink.rs` covers that).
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
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes("liveness-ender3", &text, so);
}

#[test]
fn idle_session_with_a_probe_only_rp2040_holds_ten_minutes() {
    let text = eddy_usb(
        &std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap(),
    );
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes("liveness-ender3-eddy-usb", &text, so);
}

// ---- bare configs: only the lifeline can hold the drivers ----

fn ender3_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

#[test]
fn bare_idle_usb_and_can_session_holds_ten_minutes() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let cfg = bare(config_text("liveness-bare-corexy", &text));
    assert!(cfg.heaters.is_empty() && cfg.fans.is_empty() && cfg.devices.len() == 2);
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    so.delay_up = vec![Duration::from_millis(6)];
    so.jitter = vec![Duration::from_micros(100)];
    so.drift_ppm = vec![150.0, -150.0];
    idle_ten_minutes_cfg("liveness-bare-corexy-p2p", cfg.clone(), so);
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    so.can_bus = true;
    so.jitter = vec![Duration::from_micros(100)];
    idle_ten_minutes_cfg("liveness-bare-corexy-canbus", cfg, so);
}

#[test]
fn bare_idle_single_usb_session_holds_ten_minutes() {
    let cfg = bare(config_text("liveness-bare-ender3", &ender3_text()));
    assert!(cfg.heaters.is_empty() && cfg.fans.is_empty() && cfg.leds.is_empty());
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes_cfg("liveness-bare-ender3", cfg, so);
}

#[test]
fn bare_idle_session_with_a_probe_only_rp2040_holds_ten_minutes() {
    let cfg = bare(config_text(
        "liveness-bare-ender3-eddy",
        &eddy_usb(&ender3_text()),
    ));
    assert_eq!(cfg.devices.len(), 2);
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    slow(&mut so);
    idle_ten_minutes_cfg("liveness-bare-ender3-eddy-usb", cfg, so);
}

/// Review finding 2 (ksk-ah7s): a Faulted machine with
/// `faulted-release-timeout off` holds its drivers (a belted Z drops when
/// released) and only the Faulted liveness service (`Inner::liveness`,
/// `send_alive`) keeps the 1 s host-loss timer fed: bare config, so no
/// thermal pass sends anything that counts. Ten minutes of virtual time.
#[test]
fn bare_faulted_machine_holds_the_drivers_ten_minutes() {
    let mut cfg = bare(config_text("liveness-bare-faulted", &ender3_text()));
    cfg.machine.faulted_release = None;
    let so = recording(sim_opts([20.0, 20.0, 3.0]));
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[kiseki_config::Axis::X]).unwrap();
    // Fault by aborting a move: this leaves the drivers enabled.
    std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(200.0), None, None], 20.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(300));
        m.abort();
        assert!(h.join().unwrap().is_err());
    });
    assert!(matches!(m.state(), State::Faulted(_)));
    let on = sim.device(0).outputs().enabled;
    assert!(on.iter().take(3).all(|e| *e), "{on:?}");
    assert!(m.status().release_in.is_none(), "a release is scheduled");
    let from = sim.device(0).host_heard_len();
    for k in 0..600 {
        m.clock().sleep(Duration::from_secs(1));
        assert_eq!(sim.device(0).outputs().enabled, on, "released at {k} s");
        assert!(
            matches!(m.state(), State::Faulted(_)),
            "left Faulted at {k} s"
        );
    }
    assert_lifeline_gap("bare-faulted", &sim, &so, 0, from);
    m.with_devices(|devs, _| {
        let f = devs[0].client.clear_fault().unwrap();
        assert!(
            f.is_none_or(|f| f.code != kiseki_proto::FaultCode::HostLost),
            "{f:?}"
        );
    });
    drop(m);
    sim.stop();
}

/// Homing waits on a bare config at the shortest timeout: the trigger
/// wait (`kiseki-host` `trigger.rs`, `send_alive` to every device, also
/// those not in the move) is the only thing feeding the timers during
/// the ~3.3 s fast approach of X (a local trigger on `main`; the toolhead
/// device takes no part).
#[test]
fn bare_long_homing_wait_keeps_every_device_fed() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let cfg = bare(config_text("liveness-bare-homing", &text));
    let so = recording(sim_opts([100.0, 150.0, 10.0]));
    let (m, sim) = bring_up(&cfg, &so);
    let n = cfg.devices.len();
    let on: Vec<Vec<bool>> = (0..n).map(|i| sim.device(i).outputs().enabled).collect();
    let from: Vec<usize> = (0..n).map(|i| sim.device(i).host_heard_len()).collect();
    let t0 = m.clock().now();
    m.home(&[kiseki_config::Axis::X]).unwrap();
    let took = m.clock().elapsed(t0);
    assert!(took > Duration::from_secs(3), "{took:?}");
    for (i, want) in on.iter().enumerate() {
        assert_eq!(&sim.device(i).outputs().enabled, want, "device {i}");
        // A homing has blocking boundaries (setup before the wait,
        // read-back and the next phase after it) in which a device outside
        // the move is sent nothing: measured up to 296 ms, 46 ms over the
        // 250 ms period, still under a third of the 1 s timeout.
        assert_lifeline_gap_within(
            "bare-homing",
            &sim,
            &so,
            i,
            from[i],
            Duration::from_millis(50),
        );
    }
    m.with_devices(|devs, _| {
        for d in devs.iter_mut() {
            assert_eq!(d.client.clear_fault().unwrap(), None);
        }
    });
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// The eddy probe's checked approach (Z homing by probe, 1 mm steps with a
/// wait between them, `stall.rs`/`eddy_probe.rs` wait loops that call
/// `service`): bare config, 1 s timeout; the homing of all axes takes
/// several timeouts and no device is left unfed.
#[test]
fn bare_probe_homing_keeps_every_device_fed() {
    let cfg = bare(config_text("liveness-bare-probe-homing", &ender3_text()));
    assert!(cfg.eddy_probe.is_some());
    let so = recording(sim_opts([100.0, 100.0, 10.0]));
    let (m, sim) = bring_up(&cfg, &so);
    let on = sim.device(0).outputs().enabled;
    let from = sim.device(0).host_heard_len();
    let t0 = m.clock().now();
    m.home(&[
        kiseki_config::Axis::X,
        kiseki_config::Axis::Y,
        kiseki_config::Axis::Z,
    ])
    .unwrap();
    let took = m.clock().elapsed(t0);
    println!("bare-probe-homing: homing X, Y and Z took {took:?}");
    assert!(took > Duration::from_secs(3), "{took:?}");
    assert_eq!(sim.device(0).outputs().enabled, on);
    assert_lifeline_gap("bare-probe-homing", &sim, &so, 0, from);
    m.with_devices(|devs, _| assert_eq!(devs[0].client.clear_fault().unwrap(), None));
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
