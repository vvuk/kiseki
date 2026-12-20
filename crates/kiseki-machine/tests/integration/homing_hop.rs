// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `homing { hop }` (`docs/host-architecture.md` "Homing", step 0): the
//! axis moves by the hop before any axis of a homing that includes it
//! moves; clamped to the limits when homed, blind when not; nothing for a
//! homing without the axis; a refusal still moves nothing. Simulator,
//! virtual time.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::SimPrinter;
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
    let mut cfg = config_text("hop-later-refused", &ender_z_switch());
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
