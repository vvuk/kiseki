// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer diagnostics in the state document (the `diagnostics` object,
//! the per-device, heater and fan flags) and the heater hold summary and
//! link counters of `gcode.batch` statistics, on the simulator in virtual
//! time. User decision 2026-12-03: diagnostics alone never cause a
//! `state` notification; `state.get` returns them as of the last look.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_api::{
    BatchResult, Call, GcodeBatchParams, GcodeRunParams, Notification, StateDoc, Summary, Topic,
    TopicsParams, text,
};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::oneshot::{self, Signals};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use kiseki_time::Clock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static DIRS: AtomicU32 = AtomicU32::new(0);

fn load(path: &Path) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            path,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

struct Rig {
    clock: Clock,
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    fn new(seed: u64, cfg: PrinterConfig, sim: SimOptions) -> Rig {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-diag-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            ..sim
        });
        let mut opts = DaemonOptions::new("diag", Ok(cfg), source, &dir);
        opts.retry = None;
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        Rig {
            clock,
            daemon: Some(daemon),
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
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

fn run(c: &LocalClient, line: &str) -> Vec<String> {
    let v = c
        .call(Call::GcodeRun(GcodeRunParams { line: line.into() }))
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    serde_json::from_value::<kiseki_api::OutputResult>(v)
        .unwrap()
        .output
}

fn batch(c: &LocalClient, lines: &[&str]) -> BatchResult {
    let v = c
        .call(Call::GcodeBatch(GcodeBatchParams {
            lines: lines.iter().map(|l| l.to_string()).collect(),
            stats: true,
        }))
        .unwrap();
    serde_json::from_value(v).unwrap()
}

/// The document without what the publisher ignores when it decides
/// whether to send (time, look age, diagnostics).
fn strip(d: &StateDoc) -> StateDoc {
    StateDoc {
        t_s: 0.0,
        machine_age_s: 0.0,
        diagnostics: None,
        ..d.clone()
    }
}

/// An idle machine whose only changing values are diagnostics (clock
/// uncertainty, clock samples) sends no `state` notification for them,
/// while `state.get` returns them fresh.
#[test]
fn diagnostics_alone_never_push_state_and_state_get_is_fresh() {
    let r = Rig::new(
        41,
        load(&root().join("configs/printers/ender3-skr-mini-test-fixture.kdl")),
        SimOptions::default(),
    );
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    run(&c, "M17");
    run(&c, "G28");
    c.call(Call::Subscribe(TopicsParams {
        topics: vec![Topic::State],
    }))
    .unwrap();
    // Let everything settle, then watch for 10 s of virtual time.
    r.sleep(2000);
    c.take_notifications();
    let d0 = c.state().unwrap();
    r.sleep(10_000);
    let notes = c.take_notifications();
    let d1 = c.state().unwrap();
    assert_eq!(d1.summary, Summary::Idle);

    // The diagnostics did change (fresh in state.get) ...
    let (g0, g1) = (
        d0.diagnostics.as_ref().unwrap(),
        d1.diagnostics.as_ref().unwrap(),
    );
    assert!(g1.clock_samples > g0.clock_samples, "{g0:?} -> {g1:?}");
    assert!(g1.devices[0].clock_samples > 0);
    assert!(g1.devices[0].link.received_messages > g0.devices[0].link.received_messages);
    // ... as of the last look, at most one period old.
    assert!(d1.machine_age_s <= 0.3, "{}", d1.machine_age_s);
    // Every state document sent differs from the one sent before it in
    // more than the diagnostics (here: the heaters' room temperature
    // creeping), and at most every period.
    let states: Vec<&StateDoc> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::State(s) => Some(&**s),
            _ => None,
        })
        .collect();
    let mut prev = d0.clone();
    for s in &states {
        assert_ne!(strip(&prev), strip(s), "a push for diagnostics alone");
        prev = (*s).clone();
    }
    assert!(states.len() <= 41, "{} state notifications", states.len());
    // With the heaters ignored as well, nothing but diagnostics changed.
    let calm = |d: &StateDoc| StateDoc {
        heaters: Vec::new(),
        ..strip(d)
    };
    assert_eq!(calm(&d0), calm(&d1));

    // A real change still pushes, with the diagnostics of that moment.
    run(&c, "G1 X50 F6000");
    r.sleep(1000);
    let notes = c.take_notifications();
    let pushed: Vec<&StateDoc> = notes
        .iter()
        .filter_map(|n| match n {
            Notification::State(s) => Some(&**s),
            _ => None,
        })
        .collect();
    assert!(!pushed.is_empty());
    let last = pushed.last().unwrap();
    let g = last.diagnostics.as_ref().unwrap();
    assert!((g.motor_position[0].unwrap() - 50.0).abs() < 0.01, "{g:?}");
    assert!((g.sim_toolhead.unwrap()[0] - 50.0).abs() < 0.01, "{g:?}");
    // Consecutive pushes differ in more than diagnostics.
    for w in pushed.windows(2) {
        assert_ne!(strip(w[0]), strip(w[1]));
    }
}

/// The Trident on a simulated CAN bus: two devices, a bed mesh in force,
/// the motor frame against the logical one, microsteps, the bus frames,
/// heater control modes and resolution, batch link counters, bus load
/// and the heater hold summary.
#[test]
fn trident_diagnostics_mesh_microsteps_can_bus_and_batch_stats() {
    let r = Rig::new(
        42,
        load(&root().join("configs/printers/trident-octopus-ebb36.kdl")),
        SimOptions {
            start: Some([150.0, 150.0, 20.0]),
            bed_tilt: [0.0, 0.002, -0.001],
            can_bus: true,
            ..SimOptions::default()
        },
    );
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    run(&c, "M17");
    run(&c, "G28");
    run(&c, "BED_MESH_CALIBRATE");
    run(&c, "G1 X60 Y200 Z1 F6000");
    run(&c, "M400");
    r.sleep(600);
    let d = c.state().unwrap();
    let m = d.machine.as_ref().unwrap();
    let g = d.diagnostics.as_ref().unwrap();
    assert_eq!(g.devices.len(), 2, "{g:?}");
    assert!(g.devices.iter().all(|x| x.clock_samples > 0
        && x.link.sent_messages > 0
        && x.link.received_messages > 0
        && x.link.sent_bytes > 0));
    assert!(m.devices.iter().all(|x| !x.drivers_unreleased));
    // Mesh: motor - logical = mesh x fade, and the same Z offset between
    // the motor-frame position and the logical one.
    let mc = g.mesh.as_ref().expect("a mesh in force");
    assert!(mc.mesh.abs() > 1e-4, "{mc:?}");
    assert!(((mc.motor_z - mc.logical_z) - mc.mesh * mc.fade).abs() < 1e-9);
    let dz = g.motor_position[2].unwrap() - m.position[2].unwrap();
    assert!((dz - mc.mesh * mc.fade).abs() < 1e-3, "{dz} vs {mc:?}");
    // Every motor in microsteps; the simulated toolhead where the motors are.
    assert!(g.motors.len() >= 4);
    assert!(g.motors.iter().any(|x| x.usteps != 0));
    let th = g.sim_toolhead.unwrap();
    // X and Y (the simulator's Z has its own origin: the bed's tilt and
    // height).
    for i in 0..2 {
        assert!(
            (th[i] - g.motor_position[i].unwrap()).abs() < 0.01,
            "{th:?} vs {:?}",
            g.motor_position
        );
    }
    let bus0 = g.can_bus.as_ref().expect("simulated CAN bus").frames;
    assert!(bus0 > 0);
    assert!(
        d.heaters.iter().all(|h| h.control.is_some()),
        "{:?}",
        d.heaters
    );
    assert!(g.heaters.iter().any(|h| h.c_per_code.is_some()), "{g:?}");
    // The verbose text.
    let t = text::diagnostics_text(&d);
    for want in [
        "motor position: X",
        "bed mesh at X",
        "usteps",
        "device tool: clock",
        "background clock samples",
        "simulated toolhead",
        "simulated CAN bus",
    ] {
        assert!(t.contains(want), "`{want}` not in\n{t}");
    }
    assert!(text::temps_detail_text(&d).contains("°C/ADC code"));

    // A batch: link counters over it, the bus load, the hold summary.
    let b = batch(
        &c,
        &[
            "M104 S60",
            "M109 S60",
            "G1 X100 Y100 F6000",
            "G1 X200 Y200",
            "G4 P3000",
        ],
    );
    assert!(b.failed.is_none(), "{:?}", b.failed);
    let st = b.stats.unwrap();
    assert_eq!(st.links.len(), 2);
    assert!(st.links.iter().all(|l| l.link.sent_messages > 0));
    let bus = st.can_bus.as_ref().unwrap();
    assert!(bus.frames > 0 && bus.bit_rate == 1_000_000);
    let load = bus.load.unwrap();
    assert!(load > 0.0 && load < 1.0, "{load}");
    let h = st.heaters.iter().find(|h| h.target == Some(60.0));
    let h = h.unwrap_or_else(|| panic!("no hold at 60 °C: {:?}", st.heaters));
    assert!(h.samples > 0 && h.min.unwrap() <= h.max.unwrap(), "{h:?}");
    let lines = text::batch_stats_lines(&st);
    assert!(
        lines.iter().any(|l| l.contains("held 60.0 °C within")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|l| l.starts_with("  link tool: sent")));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("% of classic CAN at 1000 kbit/s"))
    );

    // Mid-move, the mesh readout is for the motor position shown with it
    // (one snapshot of the live motor positions).
    run(&c, "G1 X60 Y200 Z12 F6000");
    run(&c, "M400");
    let cc = r.client();
    let mv = r
        .clock
        .spawn("move", move || {
            run(&cc, "G1 X250 Y50 Z2 F1500");
        })
        .unwrap();
    let mut moving = 0;
    for _ in 0..20 {
        r.sleep(100);
        let d = c.state().unwrap();
        let g = d.diagnostics.as_ref().unwrap();
        let mc = g.mesh.as_ref().unwrap();
        let p = g.motor_position.map(Option::unwrap);
        assert!(
            (mc.x - p[0]).abs() < 1e-9
                && (mc.y - p[1]).abs() < 1e-9
                && (mc.motor_z - p[2]).abs() < 1e-9,
            "readout {mc:?} vs motor position {p:?}"
        );
        if (p[0] - 60.0).abs() > 1.0 && (p[0] - 250.0).abs() > 1.0 {
            moving += 1;
        }
    }
    mv.join().unwrap();
    assert!(moving > 0, "no sample taken mid-move");
    run(&c, "M104 S0");
}

/// The heater hold summary covers only the run (a batch): a heater with
/// no target in it prints nothing, a settled target its own readings, a
/// target not reached says so, and a second batch does not inherit the
/// first's readings.
#[test]
fn hold_summary_is_per_batch() {
    let r = Rig::new(
        43,
        load(&root().join("configs/printers/ender3-skr-mini-test-fixture.kdl")),
        SimOptions::default(),
    );
    let c = r.client();
    oneshot::wait_ready(&c, &Signals::default()).unwrap();
    run(&c, "M17");
    let holds = |lines: &[&str]| {
        let b = batch(&c, lines);
        assert!(b.failed.is_none(), "{:?}", b.failed);
        let st = b.stats.unwrap();
        let text: Vec<String> = text::batch_stats_lines(&st)
            .into_iter()
            .filter(|l| l.contains("heater"))
            .collect();
        (st.heaters, text)
    };
    // No heater touched: no hold line at all.
    let (h, t) = holds(&["G4 P100"]);
    assert!(h.is_empty() && t.is_empty(), "{h:?} {t:?}");
    // One target settled.
    let (h, t) = holds(&["M109 S60", "G4 P2000"]);
    assert_eq!(h.len(), 1, "{h:?}");
    let first = h[0].samples;
    assert!(
        h[0].target == Some(60.0) && h[0].settled_now && first > 0,
        "{h:?}"
    );
    assert!(
        t[0].contains("held 60.0 °C within") && t[0].contains("target 60.0 °C"),
        "{t:?}"
    );
    // A second batch touching nothing new: only its own readings.
    let (h, _) = holds(&["G4 P500"]);
    assert_eq!(h.len(), 1, "{h:?}");
    assert!(
        h[0].target == Some(60.0) && h[0].samples > 0 && h[0].samples < first,
        "{h:?} vs {first}"
    );
    // A second target set and not settled: said plainly, with the hold of
    // the earlier one in this batch.
    let (h, t) = holds(&["G4 P500", "M104 S80", "G4 P200"]);
    assert_eq!(h.len(), 1, "{h:?}");
    assert!(!h[0].settled_now && h[0].target == Some(60.0), "{h:?}");
    assert!(
        t[0].contains("target 80.0 °C not reached by the end; now "),
        "{t:?}"
    );
    assert!(t[0].starts_with("  heater hotend: held 60.0 °C"), "{t:?}");
    for l in &t {
        println!("{l}");
    }
    run(&c, "M104 S0");
}
