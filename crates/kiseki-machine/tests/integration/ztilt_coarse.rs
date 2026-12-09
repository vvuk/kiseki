// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt coarse steps (`docs/ztilt-coarse-level-proposal.md`, slice 1,
//! ksk-kejx), in virtual time, with both probe kinds: the eddy fixture
//! `configs/sim/trident-eddy.kdl` and the switch Trident
//! `configs/printers/trident-manta-ebb36.kdl`, each also with the real
//! Trident's limits (`max-correction 2`, `max-total-correction 4`,
//! `max-skew 4`). A bed needing more than `max-correction` within the caps
//! converges through coarse steps, the hand-over re-homing and the normal
//! rounds; the bands beyond one round's window on both sides; refusals
//! before any Z motor moves with the screw turns; mis-declared pivots
//! caught after one step and undone; pivots a little off converge; a pass
//! failing after a step undone; an abort or a device halt during a coarse
//! move; a normal round's undo after the hand-over keeps the coarse steps.
//!
//! Three pivots: with corrections summing to zero, the largest need at one
//! screw is at most two thirds of `max-skew` (the other two share its
//! opposite), so the beds here need about 1.3 times `max-correction` (with
//! `max-correction 0.5` on the fixture: two coarse steps).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn eddy(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl")).unwrap();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-ztc-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, edit(text)).unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

fn switch(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let text =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    config_text(&format!("ztc-{test}"), &edit(text))
}

/// The eddy fixture with the real Trident's limits.
fn real_limits(t: String) -> String {
    t.replace("max-correction 1\n", "max-correction 2\n")
        .replace("max-total-correction 2\n", "max-total-correction 4\n")
        .replace("max-skew 2\n", "max-skew 4\n")
}

fn swap_left_right(t: String) -> String {
    let out = t
        .replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" RIGHT",
        )
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" -52.12 -32.11",
        )
        .replace("RIGHT", "351.20 -33.17");
    assert_ne!(out, t);
    out
}

fn pivots(cfg: &PrinterConfig) -> Vec<(f64, f64)> {
    cfg.z_tilt
        .as_ref()
        .unwrap()
        .pivots
        .iter()
        .map(|p| (p.1, p.2))
        .collect()
}

fn centred(cfg: &PrinterConfig) -> Vec<(f64, f64)> {
    let c = cfg.z_tilt.as_ref().unwrap().pivot_centre();
    pivots(cfg).iter().map(|p| (p.0 - c.0, p.1 - c.1)).collect()
}

/// The screw corrections for a bed-height gradient `g`.
fn need_of(cfg: &PrinterConfig, g: (f64, f64)) -> Vec<f64> {
    centred(cfg).iter().map(|a| g.0 * a.0 + g.1 * a.1).collect()
}

/// The direction from the pivots' centre toward pivot `i` (0 front-left,
/// 1 rear, 2 front-right): the bed rising that way needs `N` at that screw
/// and about `-N/2` at the other two, the largest need `max-skew` allows.
fn toward(cfg: &PrinterConfig, i: usize) -> (f64, f64) {
    let a = centred(cfg)[i];
    let l = a.0.hypot(a.1);
    (a.0 / l, a.1 / l)
}

/// The bed tilt (`SimOptions::bed_tilt`: a larger gap a lower bed) whose
/// height rises along direction `u` with `need` mm at the worst screw.
fn tilt_needing(cfg: &PrinterConfig, u: (f64, f64), need: f64) -> [f64; 3] {
    let c = need_of(cfg, u);
    let s = need / c.iter().map(|v| v.abs()).fold(0.0, f64::max);
    [0.0, -s * u.0, -s * u.1]
}

/// The gradient within the caps (fresh motors) that raises the bed at
/// some coil point the most above the bed at `home`, and that rise.
fn cap_vertex(cfg: &PrinterConfig, home: (f64, f64)) -> ((f64, f64), f64) {
    let t = cfg.z_tilt.as_ref().unwrap();
    let off = cfg.probe_xy_offset();
    let mut best = ((0.0, 0.0), 0.0);
    for k in 0..36_000 {
        let th = k as f64 / 36_000.0 * std::f64::consts::TAU;
        let u = (th.cos(), th.sin());
        let c = need_of(cfg, u);
        let maxc = c.iter().map(|v| v.abs()).fold(0.0, f64::max);
        let spread =
            c.iter().cloned().fold(f64::MIN, f64::max) - c.iter().cloned().fold(f64::MAX, f64::min);
        let s = (t.max_total_correction / maxc).min(t.max_skew / spread);
        for p in &t.points {
            let q = (p.0 + off.0, p.1 + off.1);
            let rise = s * (u.0 * (q.0 - home.0) + u.1 * (q.1 - home.1));
            if rise > best.1 {
                best = ((s * u.0, s * u.1), rise);
            }
        }
    }
    best
}

#[derive(Default)]
struct Seen {
    ev: Vec<ZTiltEvent>,
    /// Lowest nozzle gap during each coarse step (its parking, its move).
    coarse_low: Vec<f64>,
    /// Virtual time of each coarse step from the end of the pass before it
    /// to the end of the pass after it.
    step_time: Vec<Duration>,
}

/// Run Z tilt; track the lowest nozzle gap from the end of each pass
/// before a coarse step to the step's end (parking and move) and the
/// virtual time of each step with its pass. `hook` sees every event.
fn run_with(
    m: &Machine,
    sim: &SimPrinter,
    hook: &mut dyn FnMut(&ZTiltEvent),
) -> (Result<ZTiltReport, MachineError>, Seen) {
    let mut seen = Seen::default();
    let mut pass_end = m.clock().now();
    let mut stepping = false;
    sim.reset_min_nozzle_gap();
    let r = m.z_tilt_adjust(&mut |e| {
        println!("{e:?}");
        match e {
            ZTiltEvent::Probed { .. } => {
                if stepping {
                    seen.step_time.push(m.clock().elapsed(pass_end));
                    stepping = false;
                }
                pass_end = m.clock().now();
                sim.reset_min_nozzle_gap();
            }
            ZTiltEvent::CoarseCorrected { .. } => {
                seen.coarse_low.push(sim.min_nozzle_gap());
                stepping = true;
            }
            _ => {}
        }
        hook(e);
        seen.ev.push(e.clone());
    });
    (r, seen)
}

fn run(m: &Machine, sim: &SimPrinter) -> (Result<ZTiltReport, MachineError>, Seen) {
    run_with(m, sim, &mut |_| {})
}

fn count(ev: &[ZTiltEvent], f: impl Fn(&ZTiltEvent) -> bool) -> usize {
    ev.iter().filter(|e| f(e)).count()
}

fn coarse_steps(ev: &[ZTiltEvent]) -> usize {
    count(ev, |e| matches!(e, ZTiltEvent::CoarseCorrected { .. }))
}

fn residuals(ev: &[ZTiltEvent]) -> Vec<f64> {
    ev.iter()
        .filter_map(|e| match e {
            ZTiltEvent::CoarseChecked { residual, .. } => Some(*residual),
            _ => None,
        })
        .collect()
}

fn handover(ev: &[ZTiltEvent]) -> Option<f64> {
    ev.iter().find_map(|e| match e {
        ZTiltEvent::CoarseHandover {
            rehome_correction, ..
        } => Some(*rehome_correction),
        _ => None,
    })
}

/// The Z motors' steps relative to the rear one (left, right).
fn rel_steps(v: &[i64]) -> [i64; 2] {
    [v[2] - v[3], v[4] - v[3]]
}

fn up(cfg: &PrinterConfig, tilt: [f64; 3]) -> (Machine, SimPrinter) {
    let so = kiseki_machine::sim::SimOptions {
        bed_tilt: tilt,
        ..sim_opts([150.0, 150.0, 30.0])
    };
    let (m, sim) = bring_up(cfg, &so);
    m.home(&[]).unwrap();
    (m, sim)
}

/// The machine believes `wrong`; the simulated printer is `real`.
fn up_believing(
    real: &PrinterConfig,
    wrong: PrinterConfig,
    tilt: [f64; 3],
) -> (Machine, SimPrinter) {
    let so = kiseki_machine::sim::SimOptions {
        bed_tilt: tilt,
        ..sim_opts([150.0, 150.0, 30.0])
    };
    let (sim, links) = SimPrinter::spawn(real, &so).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

/// Physical gap under the probe (the coil, or the switch probe at the
/// nozzle) with the nozzle at the config's points, at Z `z`.
fn point_gaps(cfg: &PrinterConfig, m: &Machine, sim: &SimPrinter, z: f64) -> Vec<f64> {
    cfg.z_tilt
        .as_ref()
        .unwrap()
        .points
        .iter()
        .map(|&(x, y)| {
            m.move_to([Some(x), Some(y), Some(z)], 100.0).unwrap();
            sim.bed_gap().unwrap()
        })
        .collect()
}

fn spread(v: &[f64]) -> f64 {
    v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min)
}

/// What every converging case asserts: coarse steps taken as expected,
/// each predicted within 0.01 mm, the hand-over re-homing correcting less
/// than 0.01 mm, normal rounds to the tolerance, the nozzle at least the
/// parking margin less a little clear of the bed during every coarse
/// step, the true spread at the points within the tolerance, Z homed.
fn assert_converged(
    cfg: &PrinterConfig,
    m: &Machine,
    sim: &SimPrinter,
    r: Result<ZTiltReport, MachineError>,
    seen: &Seen,
    steps: usize,
) {
    let t = cfg.z_tilt.as_ref().unwrap();
    let r = r.unwrap();
    println!(
        "{r:?}\nlowest nozzle gap per coarse step {:?}, virtual time per step with its pass {:?}",
        seen.coarse_low, seen.step_time
    );
    assert_eq!(coarse_steps(&seen.ev), steps, "{r:?}");
    assert_eq!(r.coarse_steps, steps);
    let res = residuals(&seen.ev);
    assert_eq!(res.len(), steps);
    assert!(res.iter().all(|v| *v < 0.01), "{res:?}");
    let h = handover(&seen.ev).unwrap();
    assert!(h.abs() < 0.01, "hand-over re-homing correction {h}");
    assert!(*r.spreads.last().unwrap() <= t.tolerance);
    assert!(r.rehome.is_some());
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    assert!(m.guard_stop().is_none(), "{:?}", m.guard_stop());
    // The parking: the nozzle over the pivots' centre at least LIFT_MARGIN
    // above the bed (less the fit's noise) while the motors move.
    for low in &seen.coarse_low {
        assert!(*low > 0.95, "lowest nozzle gap during a coarse step {low}");
    }
    for (k, (_, d)) in r.total.iter().enumerate() {
        assert!(d.abs() <= t.max_total_correction + 1e-9, "{k} {d}");
    }
    let g = point_gaps(cfg, m, sim, 3.0);
    assert!(spread(&g) <= t.tolerance, "{g:?}");
}

/// Eddy fixture with `max-correction 0.5`: a bed needing 1.3 mm at a screw
/// (within max-total-correction 2 and max-skew 2): two coarse steps (0.5
/// each), the hand-over, normal rounds to the tolerance. Before coarse
/// steps this was "more than max-correction".
#[test]
fn eddy_need_over_max_correction_converges() {
    let cfg = eddy("converge", |t| {
        t.replace("max-correction 1\n", "max-correction 0.5\n")
    });
    let tilt = tilt_needing(&cfg, toward(&cfg, 1), 1.3);
    let (m, sim) = up(&cfg, tilt);
    let (r, seen) = run(&m, &sim);
    assert_converged(&cfg, &m, &sim, r, &seen, 2);
    m.shutdown().unwrap();
    sim.stop();
}

/// The real limits on the eddy fixture: a bed needing 2.6 mm at a screw
/// (1.3 x max-correction 2): one coarse step.
#[test]
fn eddy_real_limits_need_over_max_correction_converges() {
    let cfg = eddy("converge-real", real_limits);
    let tilt = tilt_needing(&cfg, (0.0, 1.0), 2.6);
    let (m, sim) = up(&cfg, tilt);
    let (r, seen) = run(&m, &sim);
    assert_converged(&cfg, &m, &sim, r, &seen, 1);
    m.shutdown().unwrap();
    sim.stop();
}

/// Real limits, eddy: a coil point's bed 1.6 mm above (and, mirrored,
/// below) the homing point's: beyond one round's window `D` 1.39, within
/// `D_cap` 1.70. Read in range (no guard stop), coarse step, converges.
#[test]
fn eddy_near_and_far_side_bands() {
    let cfg = eddy("band", real_limits);
    let home = (150.0, 100.0);
    let t = cfg.z_tilt.as_ref().unwrap();
    let off = cfg.probe_xy_offset();
    assert!((t.probe_depth(home, off) - 1.39).abs() < 0.01);
    let (g, d_cap) = cap_vertex(&cfg, home);
    assert!((d_cap - t.cap_depth(home, off)).abs() < 0.01, "{d_cap}");
    let k = 1.6 / d_cap;
    for (side, sign) in [("near", 1.0), ("far", -1.0)] {
        let gg = (sign * k * g.0, sign * k * g.1);
        let need = need_of(&cfg, gg);
        println!("{side} side: need at the screws {need:?}");
        assert!(need.iter().any(|v| v.abs() > t.max_correction));
        let (m, sim) = up(&cfg, [0.0, -gg.0, -gg.1]);
        let (r, seen) = run(&m, &sim);
        // The first pass read the point 1.6 mm off the homing point's bed.
        let ZTiltEvent::Probed { points, .. } = &seen.ev[0] else {
            panic!("{:?}", seen.ev[0]);
        };
        let far = points.iter().map(|p| p.z * sign).fold(f64::MIN, f64::max);
        assert!((far - 1.6).abs() < 0.02, "{side}: {points:?}");
        assert_converged(&cfg, &m, &sim, r, &seen, 1);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Real limits, eddy: front-left up, front-right down (the bed rising
/// toward the front-left screw), 2.5 mm at that screw.
#[test]
fn eddy_both_sides() {
    let cfg = eddy("both", real_limits);
    let tilt = tilt_needing(&cfg, toward(&cfg, 0), 2.5);
    let (m, sim) = up(&cfg, tilt);
    let (r, seen) = run(&m, &sim);
    let ZTiltEvent::Probed { points, .. } = &seen.ev[0] else {
        panic!();
    };
    assert!(points[0].z > 0.5 && points[2].z < -0.5, "{points:?}");
    assert_converged(&cfg, &m, &sim, r, &seen, 1);
    m.shutdown().unwrap();
    sim.stop();
}

/// The switch Trident as configured (the real limits): 2.6 mm at a screw,
/// one coarse step; and with `max-correction 1.2`, two.
#[test]
fn switch_need_over_max_correction_converges() {
    for (name, m_corr, steps) in [("real", None, 1), ("small", Some("1.2"), 2)] {
        let cfg = switch(&format!("converge-{name}"), |t| match m_corr {
            Some(v) => t.replace("max-correction 2 ", &format!("max-correction {v} ")),
            None => t,
        });
        let tilt = tilt_needing(&cfg, toward(&cfg, 1), 2.6);
        let (m, sim) = up(&cfg, tilt);
        let (r, seen) = run(&m, &sim);
        assert!(seen.ev.iter().all(|e| match e {
            ZTiltEvent::Probed { points, .. } => points.iter().all(|p| p.kind == ProbeKind::Switch),
            _ => true,
        }));
        assert_converged(&cfg, &m, &sim, r, &seen, steps);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Beyond the caps, refused before any Z motor moves with the turn by hand
/// per screw, Z homed, Ready: max-skew (a readable plane whose need spreads
/// 1.2 x max-skew) and max-total-correction (`max-total-correction 1.2`).
/// (A bed beyond the reading window, a guard stop, is
/// `ztilt_eddy.rs` `a_racking_beyond_the_config_stops_cleanly...`.)
#[test]
fn beyond_caps_refused_before_moving() {
    for (name, edit, need, cap) in [
        (
            "skew",
            (|t: String| t) as fn(String) -> String,
            0.8,
            "more than max-skew 2 allows",
        ),
        (
            "total",
            |t: String| t.replace("max-total-correction 2\n", "max-total-correction 1.2\n"),
            1.3,
            "more than max-total-correction 1.2 allows",
        ),
    ] {
        let cfg = eddy(&format!("caps-{name}"), edit);
        // Skew: the need spread over the screws: 2.4 = 1.2 x max-skew.
        let tilt = if name == "skew" {
            let c = need_of(&cfg, (1.0, 0.0));
            let s = 2.4 / spread(&c);
            [0.0, -s, 0.0]
        } else {
            tilt_needing(&cfg, (1.0, 0.0), need)
        };
        let (m, sim) = up(&cfg, tilt);
        let before = sim.motor_steps();
        let (r, seen) = run(&m, &sim);
        let s = r.unwrap_err().to_string();
        println!("{s}");
        assert!(
            s.contains("refused before moving") && s.contains(cap),
            "{s}"
        );
        assert!(s.contains("turn the screws by hand"), "{s}");
        assert!(
            s.contains("`z-front-left` raise the bed there")
                || s.contains("`z-front-left` lower the bed there"),
            "{s}"
        );
        assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
        assert_eq!(coarse_steps(&seen.ev), 0);
        assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
        assert_eq!(m.homed(), [true, true, true]);
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Left and right pivots swapped in what the machine believes: the first
/// coarse step moves the bed unlike the prediction, the check fails, the
/// step is undone exactly (whole microsteps), Z homed, the pivot message.
/// The nozzle stays clear over the pivots' centre during the wrong step
/// (the swapped set has the same centre). Both probe kinds; with the eddy
/// probe at the real limits the grown tilt meets the travel guard on the
/// way to the first point instead (at 50 mm/s after a coarse step, so X
/// and Y stay homed): undone the same way, with the pivot hint.
#[test]
fn swapped_pivots_in_a_coarse_step() {
    for kind in ["eddy", "eddy-real", "switch"] {
        let (real, wrong, need) = match kind {
            "eddy" => (
                eddy("swap-real", |t| t),
                eddy("swap-wrong", swap_left_right),
                1.2,
            ),
            "eddy-real" => (
                eddy("swap-real-limits", real_limits),
                eddy("swap-wrong-limits", |t| swap_left_right(real_limits(t))),
                2.4,
            ),
            _ => (
                switch("swap-real", |t| t),
                switch("swap-wrong", swap_left_right),
                2.4,
            ),
        };
        // Toward the front-left screw: swapping left and right matters.
        let tilt = tilt_needing(&real, toward(&real, 0), need);
        let (m, sim) = up_believing(&real, wrong, tilt);
        let before = sim.motor_steps();
        let (r, seen) = run(&m, &sim);
        let s = r.unwrap_err().to_string();
        println!("{kind}: {s}\nlowest nozzle gap {:?}", seen.coarse_low);
        if kind == "eddy-real" {
            assert!(s.contains("travel stopped by the eddy travel guard"), "{s}");
            assert!(!s.contains("no longer homed"), "{s}");
            assert!(m.guard_stop().is_some());
        } else {
            assert!(s.contains("coarse step 1") && s.contains("predict"), "{s}");
            let res = residuals(&seen.ev);
            assert!(res[0] > 0.5, "{res:?}");
        }
        assert!(
            s.contains("pivots are probably mis-declared") || s.contains("pivots are mis-declared"),
            "{s}"
        );
        assert!(s.contains("every correction of this run was undone"), "{s}");
        assert!(s.contains("Z stays homed"), "{s}");
        assert_eq!(coarse_steps(&seen.ev), 1);
        assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
        assert_eq!(m.homed(), [true, true, true]);
        assert_eq!(m.state(), State::Ready);
        assert!(seen.coarse_low[0] > 0.95, "{:?}", seen.coarse_low);
        // From the last pass through the undo's park and move (the eddy
        // real limits: from the step, its pass stopped by the guard at
        // its height, 0.8 mm, then the undo).
        let low = sim.min_nozzle_gap();
        println!("{kind}: lowest nozzle gap through the undo {low:.3}");
        if kind == "eddy-real" {
            assert!(low > 0.75, "{low}");
        } else {
            assert!(low > 0.95, "{low}");
        }
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// The rear pivot declared 25 mm off: each step is predicted within the
/// check's limit and the run converges.
#[test]
fn pivots_25mm_off_converge() {
    for kind in ["eddy", "switch"] {
        let off = |t: String| {
            t.replace(
                "pivot \"z-rear\" 150.66 344.10",
                "pivot \"z-rear\" 150.66 319.10",
            )
        };
        let (real, wrong) = if kind == "eddy" {
            (
                eddy("off25-real", real_limits),
                eddy("off25-wrong", |t| off(real_limits(t))),
            )
        } else {
            (switch("off25-real", |t| t), switch("off25-wrong", off))
        };
        let tilt = tilt_needing(&real, (0.0, 1.0), 2.4);
        let (m, sim) = up_believing(&real, wrong, tilt);
        let (r, seen) = run(&m, &sim);
        let r = r.unwrap();
        let res = residuals(&seen.ev);
        println!("{kind}: {r:?}\nresiduals {res:?}");
        assert!(r.coarse_steps >= 1);
        assert!(res.iter().all(|v| *v > 0.01), "{res:?}");
        assert!(*r.spreads.last().unwrap() <= real.z_tilt.as_ref().unwrap().tolerance);
        assert_eq!(m.homed(), [true, true, true]);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// A pass failing after a coarse step (the bed knocked beyond the reading
/// window: what a tilt grown by mis-declared pivots looks like): the run's
/// corrections are undone exactly with the toolhead parked, the pivots are
/// mentioned, Z stays homed.
#[test]
fn a_pass_failing_after_a_coarse_step_is_undone() {
    let cfg = eddy("fail-after", real_limits);
    let tilt = tilt_needing(&cfg, (0.0, 1.0), 2.4);
    let (m, sim) = up(&cfg, tilt);
    let before = sim.motor_steps();
    let (r, seen) = run_with(&m, &sim, &mut |e| {
        if matches!(e, ZTiltEvent::CoarseCorrected { step: 1, .. }) {
            sim.set_bed_tilt([0.0, 0.0, 0.03]);
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("pivots are mis-declared"), "{s}");
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(coarse_steps(&seen.ev), 1);
    assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// After the hand-over a normal round's undo undoes only the corrections
/// since the re-homing (the Z reference stays valid) and keeps the coarse
/// steps' corrections; Z stays homed.
#[test]
fn an_undo_after_the_hand_over_keeps_the_coarse_steps() {
    let cfg = eddy("undo-after-handover", real_limits);
    let tilt = tilt_needing(&cfg, (0.0, 1.0), 2.4);
    let (m, sim) = up(&cfg, tilt);
    let mut at_handover = None;
    let (r, seen) = run_with(&m, &sim, &mut |e| match e {
        ZTiltEvent::CoarseHandover { .. } => at_handover = Some(sim.motor_steps()),
        ZTiltEvent::Corrected { round: 1, .. } => sim.set_bed_tilt([0.0, 0.0, 0.03]),
        _ => {}
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("every correction since the coarse steps' re-homing was undone"),
        "{s}"
    );
    assert!(
        s.contains("the coarse steps' corrections (z-front-left"),
        "{s}"
    );
    assert!(s.contains("Z stays homed"), "{s}");
    assert_eq!(coarse_steps(&seen.ev), 1);
    assert_eq!(
        rel_steps(&at_handover.unwrap()),
        rel_steps(&sim.motor_steps())
    );
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// An abort, or a device halted, during a coarse correction move: the
/// racking is unknown, the message lists the corrections, Z is not homed,
/// and the next run is refused until the motors are released.
#[test]
fn abort_or_halt_mid_coarse_move() {
    for how in ["abort", "halt"] {
        let cfg = eddy(&format!("mid-{how}"), real_limits);
        let tilt = tilt_needing(&cfg, (0.0, 1.0), 2.4);
        let (m, sim) = up(&cfg, tilt);
        let start = rel_steps(&sim.motor_steps());
        let fired = AtomicBool::new(false);
        let (mr, simr, fr) = (&m, &sim, &fired);
        let r = std::thread::scope(|s| {
            let mut h = None;
            let r = m.z_tilt_adjust(&mut |e| {
                // After the first pass: wait until the Z motors move against
                // each other (the coarse move itself, not the parking).
                if matches!(
                    e,
                    ZTiltEvent::Probed {
                        round: 0,
                        coarse_step: None,
                        ..
                    }
                ) && h.is_none()
                {
                    h = Some(
                        m.clock()
                            .spawn_scoped(s, "stop", move || {
                                for _ in 0..60_000 {
                                    if rel_steps(&simr.motor_steps()) != start {
                                        mr.clock().sleep(Duration::from_millis(20));
                                        fr.store(true, Ordering::SeqCst);
                                        if how == "abort" {
                                            mr.abort();
                                        } else {
                                            simr.device(0).halt_device();
                                        }
                                        return;
                                    }
                                    mr.clock().sleep(Duration::from_millis(1));
                                }
                                panic!("the coarse move never started");
                            })
                            .unwrap(),
                    );
                }
            });
            if let Some(h) = h {
                h.join().unwrap();
            }
            r
        });
        assert!(fired.load(Ordering::SeqCst));
        let e = r.unwrap_err();
        let s = e.to_string();
        println!("{how}: {s}");
        assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
        assert!(
            s.contains("stopped part way") && s.contains("stay applied"),
            "{s}"
        );
        assert!(!m.homed()[2]);
        m.recover().unwrap();
        m.home(&[]).unwrap();
        let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err().to_string();
        assert!(e.contains("unknown") && e.contains("M84"), "{e}");
        drop(m);
        sim.stop();
    }
}

/// `coarse #false`: the refusals of a run without coarse steps, in their
/// old order and words, plus the turn by hand at each screw (user,
/// 2026-12-07): a bed beyond both max-correction and max-total-correction
/// is refused for max-correction (checked first), "(level it by hand
/// first)", then the screw turns; nothing moved.
#[test]
fn coarse_off() {
    for (name, total, need) in [("plain", None, 2.4), ("both", Some("1.2"), 1.3)] {
        let off = eddy(&format!("off-{name}"), |t| {
            let t = if name == "plain" {
                real_limits(t)
            } else {
                t.replace(
                    "max-total-correction 2\n",
                    &format!("max-total-correction {}\n", total.unwrap()),
                )
            };
            t.replace("\n    max-skew ", "\n    coarse #false\n    max-skew ")
        });
        assert!(off.z_tilt.as_ref().unwrap().coarse_off.is_some());
        let tilt = tilt_needing(&off, toward(&off, 1), need);
        let (m, sim) = up(&off, tilt);
        let before = sim.motor_steps();
        let (r, seen) = run(&m, &sim);
        let s = r.unwrap_err().to_string();
        println!("{s}");
        let mc = off.z_tilt.as_ref().unwrap().max_correction;
        assert!(
            s.contains(&format!(
                "more than max-correction {mc}: likely a geometry or wiring error (pivots, probe-offset, a motor's direction), or a bed far off level (level it by hand first); with the motors released (M84) turn the screws by hand: `z-front-left` raise the bed there by about "
            )),
            "{s}"
        );
        assert!(
            s.contains("`z-rear` lower the bed there by about")
                && s.contains(
                    ", then home (G28) and run again; nothing was corrected, Z stays homed"
                ),
            "{s}"
        );
        assert!(!s.contains("coarse"), "{s}");
        assert_eq!(coarse_steps(&seen.ev), 0);
        assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
        assert_eq!(m.homed(), [true, true, true]);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Review finding 1: a bed that keeps needing a little more after each
/// step (each check passes: 0.06 mm against a limit of 0.095) reaches
/// max-total-correction part way through the coarse steps. The run undoes
/// its steps with the toolhead parked and ends where it started, Z homed,
/// instead of leaving the steps applied.
#[test]
fn a_cap_reached_during_the_coarse_steps_is_undone() {
    let cfg = eddy("drift", |t| {
        t.replace("max-correction 1\n", "max-correction 0.3\n")
            .replace("max-total-correction 2\n", "max-total-correction 1.3\n")
    });
    let u = toward(&cfg, 1);
    let (m, sim) = up(&cfg, tilt_needing(&cfg, u, 1.2));
    let before = sim.motor_steps();
    let mut k = 0usize;
    let (r, seen) = run_with(&m, &sim, &mut |e| {
        if let ZTiltEvent::CoarseCorrected { .. } = e {
            k += 1;
            sim.set_bed_tilt(tilt_needing(&cfg, u, 1.2 + 0.06 * k as f64));
        }
    });
    let low = sim.min_nozzle_gap();
    let s = r.unwrap_err().to_string();
    println!("{s}\nlowest nozzle gap after the last pass {low:.3}");
    assert!(coarse_steps(&seen.ev) >= 2);
    let res = residuals(&seen.ev);
    assert!(res.iter().all(|r| *r < 0.095), "{res:?}");
    assert!(
        s.contains("coarse step(s):") && s.contains("more than max-total-correction 1.3"),
        "{s}"
    );
    assert!(s.contains("did not follow the steps"), "{s}");
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    assert!(low > 0.95, "{low}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Delta review D1: a bed whose need drifts past max-skew after a coarse
/// step (`max-correction 0.3`, `max-skew 1.55`, 1.0 mm at the rear screw,
/// +0.06 mm per step): the step is undone and the message says what the
/// steps would have done, not to release the motors; Z homed; the racking
/// is back where it started, so a second run is not refused as unknown.
#[test]
fn a_skew_cap_reached_after_a_step_says_what_happened() {
    let cfg = eddy("drift-skew", |t| {
        t.replace("max-correction 1\n", "max-correction 0.3\n")
            .replace("max-skew 2\n", "max-skew 1.55\n")
    });
    let u = toward(&cfg, 1);
    let (m, sim) = up(&cfg, tilt_needing(&cfg, u, 1.0));
    let before = sim.motor_steps();
    let mut k = 0usize;
    let (r, seen) = run_with(&m, &sim, &mut |e| {
        if let ZTiltEvent::CoarseCorrected { .. } = e {
            k += 1;
            sim.set_bed_tilt(tilt_needing(&cfg, u, 1.0 + 0.06 * k as f64));
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(coarse_steps(&seen.ev) >= 1);
    assert!(
        s.contains("coarse step(s): the steps would take the Z motors")
            && s.contains("mm apart, more than max-skew 1.55"),
        "{s}"
    );
    assert!(!s.contains("M84") && !s.contains("walking"), "{s}");
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
    assert_eq!(m.homed(), [true, true, true]);
    // The racking is known and back at the start: a bed within one round
    // levels without a release.
    sim.set_bed_tilt(tilt_needing(&cfg, u, 0.25));
    let (r, _) = run(&m, &sim);
    r.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// The step-count limit (user, 2026-12-07): steps that change direction
/// never reach max-total-correction, so the step cap ends the phase. The
/// switch Trident with `max-correction 0.5`, `max-total-correction 1.5`
/// (cap ceil(1.5 / 0.5) + 1 = 4 steps) and `sample-tolerance 0.3` (the
/// check's limit 0.725 mm lets the bed move about 0.4 mm at a point between
/// passes): after each step the bed is moved so that the rear screw needs
/// 0.6 mm the other way. After four steps the run undoes them with the
/// toolhead parked; the motors stand as at the start, Z homed.
#[test]
fn the_step_cap_undoes_steps_that_change_direction() {
    let cfg = switch("step-cap", |t| {
        t.replace("max-correction 2 ", "max-correction 0.5 ")
            .replace("max-total-correction 4 ", "max-total-correction 1.5 ")
            .replace("sample-tolerance 0.02 ", "sample-tolerance 0.3 ")
            .replace("tolerance 0.025 ", "tolerance 0.3 ")
    });
    let t = cfg.z_tilt.clone().unwrap();
    assert_eq!((t.max_correction, t.max_total_correction), (0.5, 1.5));
    assert_eq!(cfg.probing.sample_tolerance, 0.3);
    let u = toward(&cfg, 1);
    let g = t.pivot_centre();
    // The bed needing `need` at the rear screw, level at the pivots'
    // centre (so a change moves the points as little as it can).
    let bed = |need: f64| {
        let b = tilt_needing(&cfg, u, need);
        [-(b[1] * g.0 + b[2] * g.1), b[1], b[2]]
    };
    let (m, sim) = up(&cfg, bed(0.6));
    let before = sim.motor_steps();
    let mut rear_total = 0.0;
    let mut target: f64 = 0.6;
    let (r, seen) = run_with(&m, &sim, &mut |e| {
        if let ZTiltEvent::CoarseCorrected { corrections, .. } = e {
            rear_total += corrections[1].1;
            target = -target;
            // What the plane needs is the bed's need less what moved.
            sim.set_bed_tilt(bed(target + rear_total));
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}\nresiduals {:?}", residuals(&seen.ev));
    assert_eq!(coarse_steps(&seen.ev), 4);
    let signs: Vec<f64> = seen
        .ev
        .iter()
        .filter_map(|e| match e {
            ZTiltEvent::CoarseCorrected { corrections, .. } => Some(corrections[1].1.signum()),
            _ => None,
        })
        .collect();
    assert_eq!(signs, [1.0, -1.0, 1.0, -1.0]);
    assert!(
        s.contains(
            "after 4 coarse steps (at most ceil(max-total-correction / max-correction) + 1 = 4)"
        ),
        "{s}"
    );
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(rel_steps(&before), rel_steps(&sim.motor_steps()));
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Review finding 3: a device halted during the hand-over re-homing faults
/// once, with the corrections listed once and Z not homed.
#[test]
fn a_fault_in_the_hand_over_rehoming_is_reported_once() {
    let cfg = eddy("handover-halt", real_limits);
    let tilt = tilt_needing(&cfg, toward(&cfg, 1), 2.4);
    let (m, sim) = up(&cfg, tilt);
    let simr = &sim;
    let mr = &m;
    let r = std::thread::scope(|s| {
        let mut h = None;
        let r = m.z_tilt_adjust(&mut |e| {
            // The check passed: the hand-over re-homing comes next.
            if matches!(e, ZTiltEvent::CoarseChecked { .. }) && h.is_none() {
                h = Some(
                    m.clock()
                        .spawn_scoped(s, "halt", move || {
                            // Halt while Z moves (the homing's approach):
                            // a halt with nothing queued loses nothing.
                            let z0 = simr.motor_steps()[3];
                            for _ in 0..60_000 {
                                if simr.motor_steps()[3] != z0 {
                                    mr.clock().sleep(Duration::from_millis(20));
                                    simr.device(0).halt_device();
                                    return;
                                }
                                mr.clock().sleep(Duration::from_millis(1));
                            }
                            panic!("Z never moved");
                        })
                        .unwrap(),
                );
            }
        });
        if let Some(h) = h {
            h.join().unwrap();
        }
        r
    });
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{s}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(s.contains("re-homing Z failed"), "{s}");
    assert_eq!(s.matches("z-front-left").count(), 1, "{s}");
    assert!(!s.contains("applied before the fault stay applied"), "{s}");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

#[test]
fn the_step_cap() {
    use kiseki_machine::ztilt::coarse_step_cap;
    assert_eq!(coarse_step_cap(2.0, 1.0), 3);
    assert_eq!(coarse_step_cap(4.0, 2.0), 3);
    assert_eq!(coarse_step_cap(2.0, 0.5), 5);
    assert_eq!(coarse_step_cap(4.0, 1.2), 5);
    let cfg = switch("cap", |t| t);
    assert_eq!(cfg.axis(Axis::Z).max, 250.0);
}
