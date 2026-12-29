// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared helpers for the machine tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs
)]

use kiseki_config::{Axis, LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn opts() -> LoadOptions {
    LoadOptions {
        // Helper tests write temporary configs: bare ids found via `--board-dir`.
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    }
}

pub fn config(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root()
                .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                    "configs/sim"
                } else {
                    "configs/printers"
                })
                .join(name),
            &opts(),
        )
        .unwrap(),
    )
}

/// An example printer without its `neopixel` nodes: for a test that pins a
/// recorded wire stream, whose request boundaries move with the bring-up
/// traffic (the LED chain adds a few round trips at connect).
pub fn config_without_neopixels(test: &str, name: &str) -> PrinterConfig {
    let text = std::fs::read_to_string(
        root()
            .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                "configs/sim"
            } else {
                "configs/printers"
            })
            .join(name),
    )
    .unwrap();
    let mut out = String::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.starts_with("neopixel ") {
            skipping = !line.trim_end().ends_with('}');
            continue;
        }
        if skipping {
            skipping = line != "}";
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    assert!(!out.contains("\nneopixel "), "a neopixel node is left");
    config_text(test, &out)
}

/// A config from text, written next to the example printers' boards.
pub fn config_text(test: &str, text: &str) -> PrinterConfig {
    // Unique per call: tests reuse names and nextest runs them in parallel
    // processes, so a shared file could be read while another rewrites it.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("machine-{test}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, text).unwrap();
    let mut o = opts();
    o.board_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

pub fn sim_opts(start: [f64; 3]) -> SimOptions {
    SimOptions {
        // Each test its own virtual-time world (created on the test thread).
        clock: Some(kiseki_time::World::new(1)),
        start: Some(start),
        delay: vec![Duration::from_micros(300), Duration::from_micros(800)],
        ..SimOptions::default()
    }
}

/// `cfg` with `hop 0` for Z: for a test of what comes after the hop, which
/// chooses the height that starts from. The hop has its own tests
/// (`homing_hop.rs`).
#[must_use]
pub fn no_z_hop(mut cfg: PrinterConfig) -> PrinterConfig {
    let h = cfg.axes[Axis::Z.index()].homing.as_mut().unwrap();
    (h.hop, h.hop_set) = (0.0, true);
    cfg
}

pub fn bring_up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    (m, sim)
}

/// Which way `axis` homes: -1 toward min, +1 toward max. The simulator's
/// endstop (or stall obstacle) is at that end only.
pub fn homing_sign(cfg: &PrinterConfig, axis: Axis) -> f64 {
    match cfg.axis(axis).homing.as_ref().unwrap().direction {
        kiseki_config::Direction::Min => -1.0,
        kiseki_config::Direction::Max => 1.0,
    }
}

/// Where the toolhead ends up on `axis` after homing: the homing position
/// less the retract.
pub fn retracted(cfg: &PrinterConfig, axis: Axis) -> f64 {
    let h = cfg.axis(axis).homing.as_ref().unwrap();
    h.position - homing_sign(cfg, axis) * h.retract
}

pub fn spm(cfg: &PrinterConfig, axis: Axis) -> f64 {
    cfg.steppers
        .iter()
        .find(|s| role_moves(s.drives, axis))
        .unwrap()
        .steps_per_mm()
}

/// The Ender 3 example with its Z homing on the Z-STOP switch instead of
/// the eddy probe (two approaches, no `xy-position`), for the tests of
/// switch homing. Without the `bed-mesh` (it needs Z homing at an
/// `xy-position`).
pub fn ender_z_switch() -> String {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let i = t.find("\nbed-mesh {").unwrap();
    let j = i + t[i..].find("\n}\n").unwrap() + 3;
    let t = format!("{}{}", &t[..i], &t[j..]);
    assert!(t.contains("endstop eddy-probe=\"eddy\"") && t.contains("xy-position 117.5 117.5"));
    assert!(
        t.contains("    scan-height 2.5 "),
        "fixture's scan-height changed"
    );
    t.replace(
        "endstop eddy-probe=\"eddy\"",
        "endstop \"main:Z-STOP\" trigger=\"high\"",
    )
    .replace("xy-position 117.5 117.5", "second-speed 1")
    // A switch Z endstop: the probing height is `lift`.
    .replace("    scan-height 2.5 ", "    lift 2.5 ")
    .replace(
        "home-trigger-height 2",
        "home-trigger-height 2\n    calibration-xy 117.5 117.5",
    )
}

/// `cfg` with every source of periodic COUNTING traffic removed, and the
/// shortest host-loss timeout (1 s) on every device (ksk-ah7s): no heaters,
/// temperature sensors, fans or LEDs (the thermal pass sends `heater/set`
/// and `pwm/set` every cycle, LED writes go out on change, and all of them
/// count as host traffic at the device), so the only thing that restarts a
/// device's host-loss timer in an idle or waiting session is the lifeline
/// (`kiseki/host/alive`). A test that holds drivers on such a config for
/// longer than the timeout depends on the lifeline.
pub fn bare(mut cfg: PrinterConfig) -> PrinterConfig {
    cfg.heaters.clear();
    cfg.sensors.clear();
    cfg.fans.clear();
    cfg.leds.clear();
    cfg.neopixels.clear();
    for d in &mut cfg.devices {
        d.host_loss_timeout = kiseki_config::HostLossTimeout::Millis(1_000);
    }
    cfg
}

/// `so` recording, per device, every restart of the host-loss timer.
pub fn recording(mut so: SimOptions) -> SimOptions {
    so.record_host_heard = true;
    so
}

/// The most a healthy session may leave a device without a counting
/// message: the lifeline period (250 ms, a literal on purpose: it is the
/// rule's number, a changed `LIFELINE_MAX_PERIOD` must not move it) plus what
/// the links add on device `i` (both directions and the jitter), and one
/// pass of the machine's 20 ms service loop (the periods are checked at
/// its ticks, so the Faulted service's 250 ms lands at 260 ms).
pub fn lifeline_bound(so: &SimOptions, i: usize) -> Duration {
    let pick = |v: &Vec<Duration>| v.get(i % v.len().max(1)).copied().unwrap_or_default();
    let down = pick(&so.delay);
    let up = if so.delay_up.is_empty() {
        down
    } else {
        pick(&so.delay_up)
    };
    Duration::from_millis(250) + Duration::from_millis(20) + down + up + 2 * pick(&so.jitter)
}

/// Assert, on the device side, that device `i` of `sim` was never left
/// longer than [`lifeline_bound`] without a message that restarted its
/// host-loss timer since log entry `from` (see
/// `SimHandle::host_heard_max_gap`); returns the measured gap.
pub fn assert_lifeline_gap(
    what: &str,
    sim: &SimPrinter,
    so: &SimOptions,
    i: usize,
    from: usize,
) -> Duration {
    assert_lifeline_gap_within(what, sim, so, i, from, Duration::ZERO)
}

/// As [`assert_lifeline_gap`] with `extra` more allowed: for a run that
/// has a blocking operation boundary (a homing's setup and read-back send
/// the devices outside the move nothing).
pub fn assert_lifeline_gap_within(
    what: &str,
    sim: &SimPrinter,
    so: &SimOptions,
    i: usize,
    from: usize,
    extra: Duration,
) -> Duration {
    let (gap, n) = sim
        .device(i)
        .host_heard_max_gap(from)
        .unwrap_or_else(|| panic!("{what}: device {i}: nothing logged"));
    let bound = lifeline_bound(so, i) + extra;
    println!("{what}: device {i}: {n} restarts, longest gap {gap:?} (bound {bound:?})");
    assert!(gap <= bound, "{what}: device {i}: gap {gap:?} > {bound:?}");
    gap
}

/// Whether a stepper of `role` moves `axis` (test fixture: the linear
/// kinds' row pattern, written out here; the machine asks the kinematics).
pub fn role_moves(d: kiseki_config::Drives, axis: Axis) -> bool {
    use kiseki_config::Role;
    matches!(
        (d.role(), axis),
        (Some(Role::X | Role::A | Role::B), Axis::X)
            | (Some(Role::Y | Role::A | Role::B), Axis::Y)
            | (Some(Role::Z), Axis::Z)
    )
}
