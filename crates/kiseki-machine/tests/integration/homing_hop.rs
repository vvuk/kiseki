// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `homing { hop }` (`docs/host-architecture.md` "Homing", step 0): the
//! axis moves by the hop before any axis of a homing that includes it
//! moves; clamped to the limits when homed, blind when not; nothing for a
//! homing without the axis; a refusal still moves nothing. The default hop
//! of Z, which lifts an unhomed Z to its height above where it was found and
//! no further. Simulator, virtual time.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::InputSource;
use std::time::Duration;

const Z_RETRACT: &str =
    "        retract 2                   // ends at home-trigger-height + 2 mm\n";

/// `text` with `hop 5` in Z's homing block.
fn with_z_hop(text: &str) -> String {
    assert_eq!(
        text.matches(Z_RETRACT).count(),
        1,
        "fixture's Z retract line changed"
    );
    text.replace(Z_RETRACT, &format!("{Z_RETRACT}        hop 5\n"))
}

/// Run `f` (a homing) on a thread while sampling the simulated toolhead
/// every 10 ms of virtual time; the samples include the start and the end.
fn sampled<T: Send>(
    m: &Machine,
    sim: &SimPrinter,
    f: impl FnOnce() -> T + Send,
) -> (T, Vec<[f64; 3]>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut s = vec![sim.toolhead()];
    let done = AtomicBool::new(false);
    let r = std::thread::scope(|sc| {
        let h = m
            .clock()
            .spawn_scoped(sc, "home", || {
                let r = f();
                done.store(true, Ordering::SeqCst);
                r
            })
            .unwrap();
        // At most 1000 s of virtual time.
        for _ in 0..100_000 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            m.clock().sleep(Duration::from_millis(10));
            s.push(sim.toolhead());
        }
        h.join().unwrap()
    });
    s.push(sim.toolhead());
    (r, s)
}

/// The highest Z sampled before X or Y first moved by more than 0.01 mm.
fn z_before_xy_moved(s: &[[f64; 3]]) -> f64 {
    let (x0, y0) = (s[0][0], s[0][1]);
    s.iter()
        .take_while(|p| (p[0] - x0).abs() < 0.01 && (p[1] - y0).abs() < 0.01)
        .map(|p| p[2])
        .fold(f64::MIN, f64::max)
}

fn max_z(s: &[[f64; 3]]) -> f64 {
    s.iter().map(|p| p[2]).fold(f64::MIN, f64::max)
}

fn switch_hop(test: &str) -> PrinterConfig {
    let cfg = config_text(test, &with_z_hop(&ender_z_switch()));
    assert_eq!(cfg.axis(Axis::Z).homing.as_ref().unwrap().hop, 5.0);
    cfg
}

/// Unhomed Z: a blind 5 mm up before X and Y move; Z homes afterwards.
#[test]
fn an_unhomed_z_hops_blind_before_x_and_y_move() {
    let cfg = switch_hop("hop-blind");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let z = z_before_xy_moved(&s);
    assert!((z - 55.0).abs() < 0.02, "Z before X/Y moved: {z}");
    assert!((max_z(&s) - 55.0).abs() < 0.02, "hop only: {}", max_z(&s));
    drop(m);
    sim.stop();
}

/// Homed Z: a normal move to here + hop, then Z homes.
#[test]
fn a_homed_z_hops_by_the_hop() {
    let cfg = switch_hop("hop-homed");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(100.0)], 5.0).unwrap();
    m.wait_idle().unwrap();
    let (r, s) = sampled(&m, &sim, || m.home(&[Axis::Z]));
    r.unwrap();
    assert_eq!(m.homed(), [true; 3]);
    assert!((max_z(&s) - 105.0).abs() < 0.02, "{}", max_z(&s));
    drop(m);
    sim.stop();
}

/// Homed Z near the top: the hop stops at `position-max`.
#[test]
fn a_homed_z_hop_is_clamped_at_position_max() {
    let cfg = switch_hop("hop-clamp");
    let zmax = cfg.axis(Axis::Z).max;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(zmax - 2.0)], 5.0).unwrap();
    m.wait_idle().unwrap();
    let (r, s) = sampled(&m, &sim, || m.home(&[Axis::Z]));
    r.unwrap();
    let top = max_z(&s);
    assert!(
        top <= zmax + 1e-3 && top > zmax - 0.02,
        "top {top}, max {zmax}"
    );
    // At the top already: no move up at all.
    m.move_to([None, None, Some(zmax)], 5.0).unwrap();
    m.wait_idle().unwrap();
    let (r, s) = sampled(&m, &sim, || m.home(&[Axis::Z]));
    r.unwrap();
    assert!(max_z(&s) <= zmax + 1e-3, "{}", max_z(&s));
    drop(m);
    sim.stop();
}

/// A homing without Z does not hop Z.
#[test]
fn homing_x_alone_does_not_hop_z() {
    let cfg = switch_hop("hop-x-only");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let (r, s) = sampled(&m, &sim, || m.home(&[Axis::X, Axis::Y]));
    r.unwrap();
    assert!(s.iter().all(|p| (p[2] - 50.0).abs() < 1e-6), "Z moved");
    drop(m);
    sim.stop();
}

/// A failure after the hop moved: every axis unhomed, not a refusal.
#[test]
fn a_failure_after_the_hop_unhomes_every_axis() {
    let cfg = switch_hop("hop-fail");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    let x = usize::from(cfg.axis(Axis::X).endstop.as_ref().unwrap().index);
    sim.device(0).set_input(x, InputSource::Level(false));
    let z0 = sim.toolhead()[2];
    let mut moved = false;
    let e = m.home_moved(&[], &mut moved).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::X, .. }),
        "{e:?}"
    );
    assert!(moved);
    assert_eq!(m.homed(), [false; 3]);
    assert!((sim.toolhead()[2] - (z0 + 5.0)).abs() < 0.02);
    drop(m);
    sim.stop();
}

fn eddy_hop(test: &str) -> PrinterConfig {
    let t =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    config_text(test, &with_z_hop(&t))
}

/// Eddy-probe Z homing refused (X and Y not homed) before anything moved:
/// no hop either.
#[test]
fn a_refused_homing_does_not_hop() {
    let cfg = eddy_hop("hop-refused");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 1.0]));
    let before = sim.motor_steps();
    let mut moved = false;
    let e = m.home_moved(&[Axis::Z], &mut moved).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(!moved);
    assert_eq!(sim.motor_steps(), before);
    drop(m);
    sim.stop();
}

/// Eddy-probe Z: the nozzle near the bed, every axis unhomed: Z goes up
/// 5 mm before X and Y home, then Z homes on the eddy probe.
#[test]
fn an_eddy_probe_z_hops_before_x_and_y_home() {
    let cfg = eddy_hop("hop-eddy");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let z = z_before_xy_moved(&s);
    assert!((z - 5.3).abs() < 0.02, "Z before X/Y moved: {z}");
    drop(m);
    sim.stop();
}

/// The Sovol Zero config: its `hop 5` lifts the nozzle off the plate
/// before X and Y home.
#[test]
fn the_sovol_zero_hops_z_before_x_and_y_home() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(root().join("configs/printers/sovol-zero.kdl"), &opts()).unwrap(),
    );
    assert_eq!(cfg.axis(Axis::Z).homing.as_ref().unwrap().hop, 5.0);
    let (m, sim) = bring_up(&cfg, &sim_opts([70.0, 70.0, 0.3]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let z = z_before_xy_moved(&s);
    assert!((z - 5.3).abs() < 0.02, "Z before X/Y moved: {z}");
    drop(m);
    sim.stop();
}

/// The switch-Z Ender with its Z homing `xy-position` back, and `extra`
/// lines in Z's homing block.
fn switch_xy(test: &str, extra: &str) -> PrinterConfig {
    let t = ender_z_switch();
    let z = "        second-speed 1\n";
    assert_eq!(t.matches(z).count(), 1, "fixture's Z homing changed");
    config_text(
        test,
        &t.replace(z, &format!("{z}        xy-position 117.5 117.5\n{extra}")),
    )
}

/// How long X/Y moved during `home(&[Z])` from where X and Y homed, s (10
/// ms samples), and the distance of the move.
fn xy_move_time(cfg: &PrinterConfig) -> (f64, f64) {
    let (m, sim) = bring_up(cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let (r, s) = sampled(&m, &sim, || m.home(&[Axis::Z]));
    r.unwrap();
    let (x0, y0) = (s[0][0], s[0][1]);
    let start = s
        .iter()
        .position(|p| (p[0] - x0).abs() > 1e-6 || (p[1] - y0).abs() > 1e-6)
        .unwrap();
    let end = s
        .iter()
        .position(|p| (p[0] - 117.5).abs() < 1e-6 && (p[1] - 117.5).abs() < 1e-6)
        .unwrap();
    drop(m);
    sim.stop();
    // The first moving sample is up to 10 ms after the start.
    (
        (end - start) as f64 * 0.01 + 0.005,
        (117.5 - x0).hypot(117.5 - y0),
    )
}

/// The move to Z's `xy-position` runs at `xy-speed` (default: the slower
/// X/Y homing speed, here 50 mm/s) with the X/Y homing acceleration, not
/// at the kinematics' 200 mm/s.
#[test]
fn the_move_to_the_z_xy_position_runs_at_its_xy_speed() {
    for (name, extra, v) in [
        ("xy-default", "", 50.0),
        ("xy-20", "        xy-speed 20\n", 20.0),
    ] {
        let cfg = switch_xy(name, extra);
        let h = cfg.axis(Axis::Z).homing.clone().unwrap();
        assert_eq!(h.xy_speed, v);
        let a = h.xy_accel;
        let (t, d) = xy_move_time(&cfg);
        // A trapezoid: d / v + v / a.
        let want = d / v + v / a;
        println!("{name}: {d:.2} mm in {t:.3} s, want {want:.3} s (accel {a})");
        assert!((t - want).abs() < 0.02, "{name}: {t} s, want {want} s");
    }
}

/// Hops on X and Z, the nozzle low: Z's hop completes before X moves (the
/// nozzle is lifted before any X/Y motion).
#[test]
fn the_z_hop_runs_before_the_x_hop() {
    let mut cfg = switch_hop("hop-order");
    cfg.axes[0].homing.as_mut().unwrap().hop = 5.0;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let x0 = s[0][0];
    let first_x = s.iter().position(|p| (p[0] - x0).abs() > 0.01).unwrap();
    assert!(
        s[first_x][2] > 5.3 - 0.02,
        "Z when X first moved: {}",
        s[first_x][2]
    );
    drop(m);
    sim.stop();
}

/// A later axis refused after Y's own hop (the only motion so far): the
/// message does not talk about "an earlier axis".
#[test]
fn a_refusal_after_the_hop_says_the_homing_had_moved() {
    let mut cfg = no_z_hop(config_text("hop-later-refused", &ender_z_switch()));
    cfg.axes[1].homing.as_mut().unwrap().hop = 5.0;
    cfg.axes[2].homing.as_mut().unwrap().speed = 0.001;
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[Axis::X]).unwrap();
    let mut moved = false;
    let e = m.home_moved(&[Axis::Y, Axis::Z], &mut moved).unwrap_err();
    println!("{e}");
    assert!(moved);
    match &e {
        MachineError::Homing { axis: Axis::Z, msg } => {
            assert!(msg.contains("after this homing had moved"), "{msg}");
            assert!(!msg.contains("earlier axis"), "{msg}");
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(m.homed(), [false; 3]);
    drop(m);
    sim.stop();
}

// ------------------------------------------------------- the default hop

/// The switch-Z Ender with no `hop` written.
fn default_hop(test: &str) -> PrinterConfig {
    let cfg = config_text(test, &ender_z_switch());
    let h = cfg.axis(Axis::Z).homing.as_ref().unwrap();
    assert_eq!((h.hop, h.hop_set), (5.0, false));
    cfg
}

/// With no `hop` written Z goes up 5 mm before X and Y move, unhomed and
/// homed; with `hop 0` it does not.
#[test]
fn z_hops_5_mm_by_default_and_not_with_hop_0() {
    let zero = ender_z_switch().replace(Z_RETRACT, &format!("{Z_RETRACT}        hop 0\n"));
    for (cfg, hop) in [
        (default_hop("hop-default"), 5.0),
        (config_text("hop-zero", &zero), 0.0),
    ] {
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
        let (r, s) = sampled(&m, &sim, || m.home(&[]));
        r.unwrap();
        let z = z_before_xy_moved(&s);
        assert!((z - 50.0 - hop).abs() < 0.02, "hop {hop}: {z}");
        assert!((max_z(&s) - 50.0 - hop).abs() < 0.02);
        m.move_to([None, None, Some(100.0)], 5.0).unwrap();
        m.wait_idle().unwrap();
        let (r, s) = sampled(&m, &sim, || m.home(&[]));
        r.unwrap();
        assert!((max_z(&s) - 100.0 - hop).abs() < 0.02, "{}", max_z(&s));
        drop(m);
        sim.stop();
    }
}

/// Homing failed again and again, also with the motors released in
/// between: an unhomed Z goes up 5 mm once. A written hop lifts it every
/// time.
#[test]
fn failed_homings_lift_an_unhomed_z_by_the_default_hop_once() {
    for (cfg, written) in [
        (default_hop("hop-once"), false),
        (switch_hop("hop-every-time"), true),
    ] {
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
        // X's endstop never triggers.
        let x = usize::from(cfg.axis(Axis::X).endstop.as_ref().unwrap().index);
        sim.device(0).set_input(x, InputSource::Level(false));
        for k in 1..=4 {
            m.home(&[]).unwrap_err();
            let want = 50.0 + 5.0 * if written { f64::from(k) } else { 1.0 };
            let z = sim.toolhead()[2];
            assert!((z - want).abs() < 0.02, "written {written}, {k}: {z}");
            if k == 2 {
                m.disable().unwrap();
            }
        }
        drop(m);
        sim.stop();
    }
}

/// Once Z has homed, an unhomed Z hops again.
#[test]
fn a_homed_z_starts_the_default_hop_afresh() {
    let cfg = default_hop("hop-afresh");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(100.0)], 5.0).unwrap();
    m.disable().unwrap();
    assert_eq!(m.homed(), [false; 3]);
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert!((max_z(&s) - 105.0).abs() < 0.02, "{}", max_z(&s));
    drop(m);
    sim.stop();
}

/// Cut short on the way up, the next homing goes the rest of the way.
#[test]
fn a_default_hop_cut_short_is_finished_by_the_next_homing() {
    let cfg = default_hop("hop-cut");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    let r = abort_when(&m, || sim.toolhead()[2] > 52.0, || m.home(&[]));
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    let z = sim.toolhead()[2];
    assert!(z > 51.9 && z < 54.0, "{z}");
    m.recover().unwrap();
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert!((max_z(&s) - 55.0).abs() < 0.02, "{}", max_z(&s));
    drop(m);
    sim.stop();
}

/// Run `f` and abort the machine once `when` holds.
fn abort_when<R>(m: &Machine, when: impl Fn() -> bool + Sync, f: impl FnOnce() -> R) -> R {
    std::thread::scope(|sc| {
        let h = m
            .clock()
            .spawn_scoped(sc, "abort", || {
                for _ in 0..600_000 {
                    if when() {
                        m.abort();
                        return;
                    }
                    m.clock().sleep(Duration::from_millis(1));
                }
                panic!("it never happened");
            })
            .unwrap();
        let r = f();
        h.join().unwrap();
        r
    })
}

/// Z homing toward `max`: no hop.
#[test]
fn a_z_that_homes_to_max_does_not_hop() {
    let text = ender_z_switch();
    let at = text.find("axis \"z\"").unwrap();
    let (head, z) = text.split_at(at);
    assert!(z.contains("direction \"min\""));
    let cfg = config_text(
        "hop-max",
        &format!(
            "{head}{}",
            z.replacen("direction \"min\"", "direction \"max\"", 1)
        ),
    );
    let h = cfg.axis(Axis::Z).homing.as_ref().unwrap();
    assert_eq!((h.direction, h.hop), (kiseki_config::Direction::Max, 0.0));
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 200.0]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert!((z_before_xy_moved(&s) - 200.0).abs() < 1e-6);
    drop(m);
    sim.stop();
}

/// A Z travel of 8 mm: half of it.
#[test]
fn a_short_z_travel_hops_by_half_of_it() {
    let text = ender_z_switch();
    let at = text.find("axis \"z\"").unwrap();
    let (head, z) = text.split_at(at);
    assert!(z.contains("position-max 250"));
    let cfg = config_text(
        "hop-short",
        &format!(
            "{head}{}",
            z.replacen("position-max 250", "position-max 8", 1)
        ),
    );
    let travel = cfg.axis(Axis::Z).max - cfg.axis(Axis::Z).min;
    let hop = cfg.axis(Axis::Z).homing.as_ref().unwrap().hop;
    assert_eq!(hop, travel / 2.0);
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 1.0]));
    let (r, s) = sampled(&m, &sim, || m.home(&[]));
    r.unwrap();
    assert!((max_z(&s) - 1.0 - hop).abs() < 0.02, "{}", max_z(&s));
    drop(m);
    sim.stop();
}

/// The travel guard's blind lift and the default hop count each for
/// itself: an unhomed Z goes up by one of each, however often homing fails.
#[test]
fn the_guards_lift_and_the_default_hop_come_once_each() {
    let cfg = config("ender3-skr-mini-eddy.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 10.0, 3.0]));
    // The bed rises 0.1 x bed Y, toward the homing point.
    sim.set_bed_tilt([0.0, 0.0, -0.1]);
    let z0 = sim.toolhead()[2];
    for k in 1..=3 {
        let e = m.home(&[]).unwrap_err();
        println!("{k}: {e}");
        assert!(e.to_string().contains("travel guard"), "{e}");
        assert_eq!(e.to_string().contains("Z lifted by 4 mm"), k == 1, "{e}");
        let up = sim.toolhead()[2] - z0;
        assert!((up - 9.0).abs() < 0.02, "{k}: up {up}");
    }
    drop(m);
    sim.stop();
}

/// A load cell's homing aborted with the nozzle on the bed, then a recover
/// and `G28`: Z goes up before X and Y move, on a printer that had homed
/// and on one whose first homing this was (its default hop is used, but Z
/// has come down again since).
#[test]
fn a_nozzle_a_load_cell_homing_left_on_the_bed_is_not_dragged() {
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    let cfg =
        PrinterConfig::load(root().join("configs/sim/sovol-sv06-ace-load-cell.kdl"), &o).unwrap();
    for homed in [true, false] {
        let (m, sim) = bring_up(
            &cfg,
            &SimOptions {
                load_cell_spec: Some(kiseki_sim::SimLoadCellSpec::default()),
                ..sim_opts([60.0, 80.0, 1.0])
            },
        );
        if homed {
            m.home(&[]).unwrap();
        }
        let r = abort_when(&m, || sim.bed_gap().unwrap() < -0.02, || m.home(&[]));
        println!("{homed}: {r:?}");
        assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
        m.recover().unwrap();
        assert!(sim.bed_gap().unwrap() < 0.0, "the nozzle is on the bed");
        let (r, s) = sampled(&m, &sim, || m.home(&[]));
        r.unwrap();
        let up = z_before_xy_moved(&s) - s[0][2];
        println!("Z up {up} mm before X and Y");
        assert!(up > 3.9, "{homed}: up {up}");
        drop(m);
        sim.stop();
    }
}

// ------------------------------- the bound of an approach after the hop

/// The switch-Z Ender with `retract` and `extra` in Z's homing block.
fn switch_retract(test: &str, retract: f64, extra: &str) -> PrinterConfig {
    let t = ender_z_switch();
    assert_eq!(t.matches(Z_RETRACT).count(), 1);
    config_text(
        test,
        &t.replace(Z_RETRACT, &format!("        retract {retract}\n{extra}")),
    )
}

/// The switch-Z Ender homing Z to `min` by StallGuard.
fn sensorless_z() -> PrinterConfig {
    let t = ender_z_switch()
        .replace("jumper \"Z-DIAG\" off", "jumper \"Z-DIAG\" on")
        .replace(
            "endstop \"main:Z-STOP\" trigger=\"high\"",
            "endstop stall=\"stepper-z\" threshold=60",
        );
    let i = t.find("axis \"z\"").unwrap();
    let (head, z) = t.split_at(i);
    let z = z
        .replacen("        second-speed 1\n", "", 1)
        .replacen("speed 5 ", "speed 8 ", 1)
        .replacen("max-velocity 5", "max-velocity 10", 1);
    config_text("hop-sensorless", &format!("{head}{z}"))
}

fn load_cell_z() -> PrinterConfig {
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    PrinterConfig::load(root().join("configs/sim/sovol-sv06-ace-load-cell.kdl"), &o).unwrap()
}

fn written_hop(mut cfg: PrinterConfig) -> PrinterConfig {
    let h = cfg.axes[2].homing.as_mut().unwrap();
    (h.hop, h.hop_set) = (5.0, true);
    cfg
}

/// Z unhomed, 0.5 mm less than the bound without a hop above where its
/// endstop triggers: it homes with no hop, the default one and a written
/// one, for every kind of endstop. So does the homing after one that failed
/// on X with Z already up.
#[test]
fn z_homes_with_a_hop_from_as_high_as_without_one() {
    let mut bad = Vec::new();
    for (name, mut cfg) in [
        ("switch", switch_retract("hop-reach", 2.0, "")),
        ("eddy", config("ender3-skr-mini-test-fixture.kdl")),
        ("sensorless", sensorless_z()),
        ("load cell", load_cell_z()),
    ] {
        // A short axis: the bound is what matters, not the way.
        cfg.axes[2].max = 40.0;
        let z = cfg.axis(Axis::Z);
        let retract = z.homing.as_ref().unwrap().retract;
        let bound = z.max - z.min + 2.0 * retract;
        // The eddy probe's bound ends at the bed's trigger height, 2 mm up.
        let start = z.max;
        let at = if name == "eddy" { 2.0 } else { 0.0 };
        let bed_z = start - (bound - 0.5) - at;
        let load_cell = name == "load cell";
        for (hop, cfg) in [
            ("0", no_z_hop(cfg.clone())),
            ("default", cfg.clone()),
            ("written", written_hop(cfg.clone())),
        ] {
            for fail_first in [false, true] {
                // A written hop goes up every time: from higher than any
                // homing without one would start.
                if fail_first && hop == "written" {
                    continue;
                }
                let so = SimOptions {
                    bed_z,
                    load_cell_spec: load_cell.then(kiseki_sim::SimLoadCellSpec::default),
                    ..sim_opts([100.0, 100.0, start])
                };
                let (m, sim) = bring_up(&cfg, &so);
                if fail_first {
                    fail_on_x(&m, &sim);
                }
                let r = m.home(&[]);
                if let Err(e) = r {
                    bad.push(format!("{name}, hop {hop}, {fail_first}: {e}"));
                }
                drop(m);
                sim.stop();
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A `G28` cut short by an abort once X moves, then a recover.
fn fail_on_x(m: &Machine, sim: &SimPrinter) {
    let x0 = sim.toolhead()[0];
    let r = abort_when(m, || (sim.toolhead()[0] - x0).abs() > 1.0, || m.home(&[]));
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    m.recover().unwrap();
}

/// A switch that never triggers: the approach ends exactly the bound below
/// where Z stood before the hop, no lower, at the first homing and at one
/// after a homing that failed with Z up.
#[test]
fn an_approach_after_a_hop_ends_no_lower_than_without_one() {
    for (hop, cfg) in [
        ("0", no_z_hop(switch_retract("hop-low-0", 2.0, ""))),
        ("default", switch_retract("hop-low-default", 2.0, "")),
        (
            "written",
            switch_retract("hop-low-written", 2.0, "        hop 5\n"),
        ),
    ] {
        let mut cfg = cfg;
        cfg.axes[2].max = 40.0;
        for fail_first in [false, true] {
            let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 30.0]));
            if fail_first {
                fail_on_x(&m, &sim);
            }
            let z = usize::from(cfg.axis(Axis::Z).endstop.as_ref().unwrap().index);
            sim.device(0).set_input(z, InputSource::Level(false));
            let e = m.home(&[]).unwrap_err();
            assert!(e.to_string().contains("did not trigger"), "{e}");
            // A written hop had lifted it once before.
            let before = if fail_first && hop == "written" {
                35.0
            } else {
                30.0
            };
            let low = sim.toolhead()[2];
            assert!(
                (low - (before - 44.0)).abs() < 0.02,
                "{hop}, {fail_first}: {low}"
            );
            drop(m);
            sim.stop();
        }
    }
}

/// The end of a print: Z at `position-max`, the motors released, `G28`.
#[test]
fn z_homes_from_position_max_after_the_motors_were_released() {
    for retract in [1.0, 2.0] {
        let cfg = switch_retract("hop-parked", retract, "");
        let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
        m.home(&[]).unwrap();
        m.move_to([None, None, Some(250.0)], 50.0).unwrap();
        m.wait_idle().unwrap();
        m.disable().unwrap();
        m.home(&[]).unwrap();
        assert_eq!(m.homed(), [true; 3]);
        drop(m);
        sim.stop();
    }
}

/// `home-max-approach` counts from where Z stood before the hop: what homes
/// with no hop homes with one, and what does not does not.
#[test]
fn home_max_approach_counts_from_below_the_hop() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.eddy_probe.as_mut().unwrap().max_approach = Some(10.0);
    for (start, homes) in [(4.0, true), (8.0, true), (11.0, true), (13.0, false)] {
        for cfg in [no_z_hop(cfg.clone()), cfg.clone()] {
            let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, start]));
            let r = m.home(&[]);
            assert_eq!(r.is_ok(), homes, "from {start}: {r:?}");
            if let Err(e) = r {
                assert!((sim.toolhead()[2] - (start - 10.0)).abs() < 0.02, "{e}");
            }
            drop(m);
            sim.stop();
        }
    }
}

/// A homed printer whose homing fails on X with Z up: its hop counts too,
/// and the next homing does not lift the now unhomed Z again.
#[test]
fn the_hop_of_a_homed_z_counts_as_the_first() {
    let cfg = default_hop("hop-homed-first");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 50.0]));
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(50.0)], 5.0).unwrap();
    m.wait_idle().unwrap();
    let x = usize::from(cfg.axis(Axis::X).endstop.as_ref().unwrap().index);
    sim.device(0).set_input(x, InputSource::Level(false));
    for _ in 0..3 {
        m.home(&[]).unwrap_err();
        let z = sim.toolhead()[2];
        assert!((z - 55.0).abs() < 0.02, "{z}");
    }
    drop(m);
    sim.stop();
}
