// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt with two Z motors and the eddy probe, on the simulator in
//! virtual time: the eddy Trident (`configs/sim/trident-eddy.kdl`) with its
//! rear Z motor removed, so its two front screws carry a line along X at Y
//! about -32.6, and the coil 20 mm behind the nozzle. It converges and
//! re-homes with the shifted reference; swapped pivots are undone; the
//! correction move keeps its load-time clearance with a bed sloped across
//! the pivot line up to the allowance, and a steeper measured slope is
//! refused before anything moves.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;

/// Nozzle points that span a plane: two on Y 80 (the coil at the homing
/// point's Y 100) and one 40 mm further back.
const PLANE: &str = "    point 10 80\n    point 290 80\n    point 150 120\n";
/// Nozzle points on one line along the pivots, the coil at the homing
/// point's Y: no reading sees a slope across the pivot line.
const LINE: &str = "    point 10 80\n    point 290 80\n";

/// The two-motor eddy Trident with `points` as its z-tilt points and
/// `edit` applied to the eddy file.
fn two(test: &str, points: &str, edit: impl Fn(String) -> String) -> Result<PrinterConfig, String> {
    let base = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replace(
            "z \"z-front-left\" \"z-rear\" \"z-front-right\"",
            "z \"z-front-left\" \"z-front-right\"",
        )
        .replace("    pivot \"z-rear\" 150.66 344.10\n", "");
    let (a, b) = base.split_once("stepper \"z-rear\"").unwrap();
    let base = format!("{a}{}", &b[b.find("}\n").unwrap() + 2..]);
    assert!(!base.contains("z-rear"));
    let stock = "    point 10 40\n    point 150 240\n    point 290 40\n";
    let eddy = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl")).unwrap();
    assert!(eddy.contains(stock));
    let eddy = edit(
        eddy.replace(
            "include \"../printers/trident-manta-ebb36.kdl\"",
            "include \"two.kdl\"",
        )
        .replace("    pivot \"z-rear\" 150.66 344.10\n", "")
        .replace(stock, points),
    );
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("ztilt-two-{test}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("two.kdl"), &base).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, &eddy).unwrap();
    let mut o = opts();
    o.board_dirs.push(root().join("configs/sim"));
    PrinterConfig::load(&f, &o)
        .map(kiseki_machine::sim::with_model_calibration)
        .map_err(|e| e.to_string())
}

fn so(tilt: [f64; 3]) -> SimOptions {
    SimOptions {
        bed_tilt: tilt,
        ..sim_opts([150.0, 150.0, 30.0])
    }
}

fn up(cfg: &PrinterConfig, tilt: [f64; 3]) -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(cfg, &so(tilt));
    m.home(&[]).unwrap();
    (m, sim)
}

fn gap_at(m: &Machine, sim: &SimPrinter, x: f64, y: f64, z: f64) -> f64 {
    m.move_to([Some(x), Some(y), Some(z)], 100.0).unwrap();
    sim.bed_gap().unwrap()
}

/// `z-front-left` minus `z-front-right` travel, mm.
fn rack(sim: &SimPrinter) -> f64 {
    let mm = sim.motor_mm();
    mm[2] - mm[3]
}

/// The correction move's load-time bound: the bed under the parked nozzle
/// at most `h` above the homing point's (`correction_height`).
fn bound(cfg: &PrinterConfig) -> f64 {
    let t = cfg.z_tilt.clone().unwrap();
    let p = cfg.eddy_probe.clone().unwrap();
    let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    t.correction_height(home, p.offset).0
}

/// A run with the lowest nozzle gap during each correction move (from the
/// pass before it to its `Corrected` event).
fn run_watched(
    m: &Machine,
    sim: &SimPrinter,
) -> (Result<ZTiltReport, MachineError>, Vec<ZTiltEvent>, f64) {
    let mut ev = Vec::new();
    let mut lowest = f64::INFINITY;
    let r = m.z_tilt_adjust(&mut |e| {
        println!("{e:?}");
        match e {
            ZTiltEvent::Probed { .. } => sim.reset_min_nozzle_gap(),
            ZTiltEvent::Corrected { .. } => lowest = lowest.min(sim.min_nozzle_gap()),
            _ => {}
        }
        ev.push(e.clone());
    });
    (r, ev, lowest)
}

#[test]
fn two_motor_eddy_loads_with_the_cross_slope_allowance() {
    let cfg = two("load", PLANE, |t| t).unwrap();
    let t = cfg.z_tilt.clone().unwrap();
    assert_eq!(t.pivots.len(), 2);
    assert_eq!(t.cross_slope_pct, 2.5);
    // Every place the nozzle parks is 20 mm from the homing point across
    // the pivot line (to within the line's slant): 0.5 mm of the bound is
    // the allowance's.
    let home = (150.0, 100.0);
    let p = cfg.eddy_probe.clone().unwrap();
    let mut no = t.clone();
    no.cross_slope_pct = 0.0;
    let (h, _) = t.correction_height(home, p.offset);
    let (h0, _) = no.correction_height(home, p.offset);
    assert!((h - h0 - 0.5).abs() < 0.01, "{h} {h0}");
    assert!(cfg.summary().contains("the points span a plane"));
    // The coil points of the stock Trident (Y 60, 260, 60) are up to
    // 140 mm across the pivot line from the homing point: the allowance
    // there is 3.5 mm, and scan-height 3 does not clear it.
    let e = two(
        "stock",
        "    point 10 40\n    point 150 240\n    point 290 40\n",
        |t| t,
    )
    .unwrap_err();
    assert!(e.contains("does not clear the correction move"), "{e}");
    assert!(
        e.contains("and a bed sloped up to 2.5 % across the line between the two pivots"),
        "{e}"
    );
}

/// The eddy path with two motors: levels along the pivot line, re-homes
/// with the shifted reference; logical Z is the gap everywhere.
fn converges(name: &str, pts: &str) {
    {
        let cfg = two(name, pts, |t| t).unwrap();
        // About 0.6 mm at each screw.
        let (m, sim) = up(&cfg, [0.0, 0.003, 0.0]);
        let (r, _, lowest) = run_watched(&m, &sim);
        let r = r.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(r.rounds >= 1 && r.rehome.is_some(), "{name}: {r:?}");
        assert_eq!(m.homed(), [true, true, true]);
        assert!(lowest >= 3.0 - bound(&cfg) - 1e-3, "{name}: {lowest}");
        for x in [10.0, 150.0, 290.0] {
            for y in [20.0, 120.0, 220.0] {
                let g = gap_at(&m, &sim, x, y, 2.0);
                assert!((g - 2.0).abs() < 0.03, "{name}: X{x} Y{y} {g}");
            }
        }
        drop(m);
        sim.stop();
    }
}

#[test]
fn two_motor_eddy_converges_plane_points() {
    converges("plane", PLANE);
}

#[test]
fn two_motor_eddy_converges_line_points() {
    converges("line", LINE);
}

/// Review findings 2 and 3 of K-917: a bed sloped across the pivot line.
/// Within the allowance the gantry is levelled along the line, the slope
/// across it stays, and the nozzle keeps the load-time clearance during
/// the correction move. Only across: nothing moves (it used to run every
/// round on the raw spread and end blaming the pivots).
#[test]
fn two_motor_eddy_cross_slope_within_the_allowance() {
    let cfg = two("cross", PLANE, |t| t).unwrap();
    let h = bound(&cfg);
    // The bed rises toward -Y (toward the nozzle, 20 mm in front of the
    // coil), and along X.
    let (m, sim) = up(&cfg, [0.0, -0.004, 0.02]);
    let (r, _, lowest) = run_watched(&m, &sim);
    let r = r.unwrap();
    assert!(r.rounds >= 1, "{r:?}");
    assert!(lowest >= 3.0 - h - 1e-3, "{lowest} vs scan-height 3 - {h}");
    assert!(lowest >= kiseki_config::ztilt::LIFT_MARGIN, "{lowest}");
    let a = gap_at(&m, &sim, 290.0, 120.0, 2.0) - gap_at(&m, &sim, 10.0, 120.0, 2.0);
    assert!(a.abs() < 0.03, "{a}");
    drop(m);
    sim.stop();
    let (m, sim) = up(&cfg, [0.0, 0.0, 0.002]);
    let rack0 = rack(&sim);
    let (r, ev, _) = run_watched(&m, &sim);
    let r = r.unwrap();
    assert_eq!(r.rounds, 0, "{r:?}");
    assert!(
        r.spreads[0] <= cfg.z_tilt.as_ref().unwrap().tolerance,
        "{r:?}"
    );
    assert!(!ev.iter().any(|e| matches!(e, ZTiltEvent::Corrected { .. })));
    assert!((rack(&sim) - rack0).abs() < 1e-9);
    assert_eq!(m.homed(), [true, true, true]);
    drop(m);
    sim.stop();
}

/// Review finding 2 of K-917: points that span a plane measure the slope
/// across the pivot line; past the allowance (guard-slope 2.5 %) the run
/// is refused before anything moves.
#[test]
fn two_motor_eddy_cross_slope_past_the_allowance_is_refused() {
    let cfg = two("steep", PLANE, |t| t).unwrap();
    let (m, sim) = up(&cfg, [0.0, 0.002, 0.03]);
    let rack0 = rack(&sim);
    let (r, ev, _) = run_watched(&m, &sim);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("the bed slopes 3.0")
            && s.contains(
                "% across the line between the two Z motors' pivots, more than the 2.5 %"
            ),
        "{s}"
    );
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert!(!ev.iter().any(|e| matches!(e, ZTiltEvent::Corrected { .. })));
    assert!((rack(&sim) - rack0).abs() < 1e-9);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

/// Review finding 2 of K-917, points on one line: the slope across the
/// pivot line is not measured, and the load-time bound assumes at most the
/// allowance. Up to it the nozzle keeps the clearance during the
/// correction move; past it (8 %, an assumption broken) the clearance
/// shrinks below the bound, which `docs/config.md` states.
fn line_points(s: f64, holds: bool) {
    let cfg = two("hidden", LINE, |t| t).unwrap();
    let h = bound(&cfg);
    assert!(
        cfg.summary()
            .contains("the points lie on one line along the pivots")
    );
    {
        let (m, sim) = up(&cfg, [0.0, -0.004, s]);
        let (r, _, lowest) = run_watched(&m, &sim);
        let r = r.unwrap_or_else(|e| panic!("cross {s}: {e}"));
        assert!(r.rounds >= 1, "{r:?}");
        println!(
            "cross {s}: lowest nozzle gap {lowest:.4}, bound {:.4}",
            3.0 - h
        );
        assert_eq!(lowest >= 3.0 - h - 1e-3, holds, "cross {s}: {lowest}");
        drop(m);
        sim.stop();
    }
}

#[test]
fn two_motor_eddy_line_points_within_the_allowance() {
    line_points(0.025, true);
}

#[test]
fn two_motor_eddy_line_points_past_the_allowance() {
    line_points(0.08, false);
}

/// Swapped pivots with the two-motor eddy path: the doubled tilt is
/// diverging, undone, Z stays homed.
#[test]
fn two_motor_eddy_swapped_pivots_are_undone() {
    let real = two("real", PLANE, |t| t).unwrap();
    let wrong = two("wrong", PLANE, |t| {
        t.replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" R",
        )
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" -52.12 -32.11",
        )
        .replace(" R\n", " 351.20 -33.17\n")
    })
    .unwrap();
    let (sim, links) = SimPrinter::spawn(&real, &so([0.0, 0.003, 0.0])).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let rack0 = rack(&sim);
    let (r, _, _) = run_watched(&m, &sim);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("diverging") && s.contains("undone"), "{s}");
    let us = 1.0 / spm(&real, Axis::Z);
    assert!((rack(&sim) - rack0).abs() < us / 2.0);
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}
