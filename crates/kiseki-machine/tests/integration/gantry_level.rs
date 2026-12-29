// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Quad gantry levelling on the simulated Sovol SV08 (four Z motors, each
//! carrying its own corner), in virtual time: tilt and twist, the rounds,
//! wrong wiring and how near the nozzle comes to the bed with it, and the
//! failure paths.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use crate::motor_groups::{Script, refuse};
use common::*;
use kiseki_config::PrinterConfig;
use kiseki_config::gantry_level::CORNERS;
use kiseki_machine::CorrectionLimit;
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{EndpointId, MotorGroupError, MotorGroupSetEp};
use std::time::Duration;

/// The probe triggers this far above the bed.
const TRIGGER: f64 = 2.0;

/// The SV08 with a probe 25 mm behind the nozzle that triggers 2 mm above
/// the bed, and `edits` applied.
pub(crate) fn cfg(test: &str, edits: &[(&str, &str)]) -> PrinterConfig {
    let mut t =
        std::fs::read_to_string(root().join("configs/sim/sovol-sv08-burst-groups.kdl")).unwrap();
    for (a, b) in [
        ("position 0\n        speed 8", "position 2\n        speed 8"),
        ("probe-offset x=0 y=0", "probe-offset x=0 y=25"),
    ]
    .iter()
    .chain(edits)
    {
        assert!(t.contains(a), "{a}");
        t = t.replacen(a, b, 1);
    }
    config_text(test, &t)
}

fn sim(corners: [f64; 4]) -> SimOptions {
    SimOptions {
        motor_groups: true,
        gantry_corners: corners,
        ..sim_opts([175.0, 150.0, 12.0])
    }
}

/// A machine on `c` driving the printer `real` really is, homed, with the
/// nozzle's gap to the bed tracked from here on.
fn up(c: &PrinterConfig, real: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(real, so).unwrap();
    let m = Machine::start(c.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    sim.reset_min_nozzle_gap();
    (m, sim)
}

type Outcome = (
    Result<GantryLevelReport, MachineError>,
    Vec<GantryLevelEvent>,
);

fn run_with(m: &Machine, p: &GantryLevelParams) -> Outcome {
    let mut ev = Vec::new();
    let r = m.quad_gantry_level(p, &mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    println!("{r:?}");
    (r, ev)
}

fn run(m: &Machine) -> Outcome {
    run_with(m, &GantryLevelParams::default())
}

/// How high each corner of the gantry really is over a flat bed, less the
/// mean of the four.
fn corners(c: &PrinterConfig, sim: &SimPrinter, start: [f64; 4]) -> [f64; 4] {
    let mm = sim.motor_mm();
    let q = c.gantry_level.as_ref().unwrap();
    let h: [f64; 4] = std::array::from_fn(|i| mm[q.motors[i]] + start[i]);
    let mean = h.iter().sum::<f64>() / 4.0;
    h.map(|v| v - mean)
}

fn corrections(ev: &[GantryLevelEvent]) -> usize {
    ev.iter()
        .filter(|e| matches!(e, GantryLevelEvent::Corrected { .. }))
        .count()
}

/// The nozzle's gap at a probe point is `TRIGGER` less the bed's slope over
/// the probe's offset, and the stop's overshoot. Nothing else may come
/// nearer.
fn assert_clear(sim: &SimPrinter, what: &str) -> f64 {
    let g = sim.min_nozzle_gap();
    println!("smallest gap, {what}: {g:.3} mm");
    assert!(g > TRIGGER - 0.6, "{what}: the nozzle came to {g} mm");
    g
}

/// Runs, and holds nozzle and probe to `least` above the bed in every
/// travel and in every move of the motors apart (corrections, the undo).
/// Descents are left out: they end lower than any of these.
fn moves_clear(m: &Machine, sim: &SimPrinter, p: &GantryLevelParams, least: f64) -> Outcome {
    sim.take_least_gaps();
    let out = run_with(m, p);
    let g = sim.take_least_gaps();
    println!("least gaps (nozzle, probe): {g:.3?}");
    for (what, (nozzle, probe)) in [("travel", g.travel), ("motors apart", g.apart)] {
        assert!(
            nozzle >= least && probe >= least,
            "{what}: {g:?}, {least} wanted"
        );
    }
    out
}

fn end(m: Machine, sim: SimPrinter) {
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn a_tilted_gantry_is_levelled_and_z_is_right() {
    let c = cfg("qgl-tilt", &[]);
    let start = [0.4, 0.1, -0.4, -0.1];
    let (m, sim) = up(&c, &c, &sim(start));
    let (r, ev) = run(&m);
    let r = r.unwrap();
    assert_eq!((r.rounds, corrections(&ev)), (1, 1));
    // A corner that starts high comes down by as much: the sign.
    for (i, t) in r.total.iter().enumerate() {
        assert_eq!(
            (t.0, t.1.as_str()),
            (CORNERS[i], ["z1", "z2", "z3", "z4"][i])
        );
        assert!((t.2 + start[i]).abs() < 0.01, "{t:?}");
    }
    assert!(corners(&c, &sim, start).iter().all(|h| h.abs() < 0.01));
    assert_eq!(m.homed(), [true; 3]);
    for (x, y) in [(5.0, 5.0), (175.0, 175.0), (340.0, 10.0), (20.0, 340.0)] {
        m.move_to([Some(x), Some(y), Some(3.0)], 100.0).unwrap();
        let g = sim.nozzle_gap().unwrap();
        assert!((g - 3.0).abs() < 0.03, "X{x} Y{y}: {g}");
    }
    assert_clear(&sim, "tilt");
    end(m, sim);
}

/// Opposite corners up and down: the best plane through this is level, so
/// a plane fit would leave all of it.
#[test]
fn a_twisted_gantry_is_levelled() {
    let c = cfg("qgl-twist", &[]);
    let start = [0.5, -0.5, 0.5, -0.5];
    let (m, sim) = up(&c, &c, &sim(start));
    let (r, _) = run(&m);
    assert_eq!(r.unwrap().rounds, 1);
    assert!(corners(&c, &sim, start).iter().all(|h| h.abs() < 0.01));
    assert_clear(&sim, "twist");
    end(m, sim);
}

#[test]
fn a_large_tilt_and_twist_take_several_scaled_rounds() {
    let c = cfg("qgl-both", &[]);
    let start = [3.1, -1.2, 0.6, -2.5];
    let (m, sim) = up(&c, &c, &sim(start));
    let (r, ev) = run(&m);
    let r = r.unwrap();
    // The largest need is 3.1 mm, and a round moves a corner by 1.
    assert_eq!(r.rounds, 4);
    for e in &ev {
        if let GantryLevelEvent::Corrected {
            round,
            scale,
            limit,
            corrections,
        } = e
        {
            assert_eq!(*scale < 1.0, *round < 4, "{e:?}");
            let why = (*round < 4).then_some(CorrectionLimit::MaxCorrection);
            assert_eq!(*limit, why, "{e:?}");
            // All four by the same share of their need.
            assert!(corrections.iter().all(|c| c.2.abs() < 1.01), "{e:?}");
            assert!(corrections.iter().map(|c| c.2).sum::<f64>().abs() < 0.02);
        }
    }
    assert!(corners(&c, &sim, start).iter().all(|h| h.abs() < 0.015));
    assert_eq!(m.homed(), [true; 3]);
    assert_clear(&sim, "tilt and twist");
    end(m, sim);
}

/// A bed that is itself twisted: the gantry follows it.
#[test]
fn the_gantry_follows_a_twisted_bed() {
    let c = cfg("qgl-bed", &[]);
    let so = SimOptions {
        bed_surface: BedSurface {
            centre: (175.0, 175.0),
            radius: 185.0,
            twist: 0.4,
            ..BedSurface::default()
        },
        ..sim([0.0; 4])
    };
    let (m, sim) = up(&c, &c, &so);
    let (r, _) = run(&m);
    r.unwrap();
    let h = corners(&c, &sim, [0.0; 4]);
    // The bed is 0.4 mm lower front left and back right.
    for (h, want) in h.iter().zip([-0.4, 0.4, -0.4, 0.4]) {
        assert!((h - want).abs() < 0.02, "{h} {want}");
    }
    end(m, sim);
}

#[test]
fn a_level_gantry_is_only_homed_again() {
    let c = cfg("qgl-level", &[]);
    let (m, sim) = up(&c, &c, &sim([0.0; 4]));
    m.probe_point(100.0, 100.0).unwrap();
    assert!(m.status().last_probe.is_some());
    let (r, ev) = run(&m);
    let r = r.unwrap();
    assert_eq!((r.rounds, corrections(&ev)), (0, 0));
    assert!(m.status().last_probe.is_none(), "Z was homed again");
    assert!(r.rehome.correction.abs() < 0.01, "{:?}", r.rehome);
    end(m, sim);
}

/// The probe 40 mm right of the nozzle cannot reach X 15: the left points
/// move to X 40, and the heights are still those of the corners.
#[test]
fn clamped_points_solve_at_the_corners() {
    let c = cfg(
        "qgl-clamp",
        &[("probe-offset x=0 y=25", "probe-offset x=40 y=-25")],
    );
    let start = [0.6, -0.3, 0.1, -0.4];
    let (m, sim) = up(&c, &c, &sim(start));
    let (r, ev) = run(&m);
    assert_eq!(r.unwrap().rounds, 1);
    let GantryLevelEvent::Probed { points, .. } = &ev[0] else {
        panic!("{ev:?}")
    };
    assert_eq!(points[0].probe, (40.0, 15.0));
    assert_eq!(points[0].nozzle, (0.0, 40.0));
    assert_eq!(points[1].probe, (40.0, 325.0));
    assert!(corners(&c, &sim, start).iter().all(|h| h.abs() < 0.015));
    end(m, sim);
}

/// The motors of two corners exchanged in the config: found at the first
/// reading that shows it and undone exactly, with the nozzle clear of the
/// bed throughout.
fn swapped(a: usize, b: usize, start: [f64; 4]) {
    let real = cfg("qgl-swap-real", &[]);
    let line = |corner: usize, motor: usize| format!("{} \"z{}\"", CORNERS[corner], motor + 1);
    let wrong = cfg(
        "qgl-swap",
        &[(&line(a, a), &line(a, b)), (&line(b, b), &line(b, a))],
    );
    let what = format!("{} and {} swapped, {start:?}", CORNERS[a], CORNERS[b]);
    let (m, sim) = up(&wrong, &real, &sim(start));
    let before = corners(&real, &sim, start);
    let (r, ev) = moves_clear(&m, &sim, &Default::default(), TRIGGER + 0.99);
    assert_clear(&sim, &what);
    if start[a] == start[b] {
        // Both corners need the same: nothing goes wrong.
        r.unwrap();
        return end(m, sim);
    }
    let s = r.unwrap_err().to_string();
    assert!(
        s.contains("undone") && s.contains("Z stays homed"),
        "{what}: {s}"
    );
    // The pair is named, by itself or among what else fits.
    let pair = |x: usize, y: usize| {
        format!(
            "`z{}` ({}) and `z{}` ({}) are exchanged",
            y + 1,
            CORNERS[x],
            x + 1,
            CORNERS[y]
        )
    };
    assert!(s.contains(&pair(a.min(b), a.max(b))), "{what}: {s}");
    assert!(s.contains("STEPPER_BUZZ STEPPER="), "{what}: {s}");
    assert_eq!(corrections(&ev), 1, "{what}");
    let after = corners(&real, &sim, start);
    assert!(
        before.iter().zip(after).all(|(x, y)| (x - y).abs() < 1e-9),
        "{what}: {before:?} {after:?}"
    );
    assert_eq!((m.homed(), m.state()), ([true; 3], State::Ready));
    end(m, sim);
}

const MIXED: [f64; 4] = [-1.0, 3.0, -2.5, 0.5];

#[test]
fn adjacent_motors_swapped_left() {
    swapped(0, 1, [3.0, -3.0, 3.0, -3.0]);
}

#[test]
fn adjacent_motors_swapped_back() {
    swapped(1, 2, MIXED);
}

#[test]
fn adjacent_motors_swapped_right() {
    swapped(2, 3, [3.0, -3.0, 3.0, -3.0]);
}

#[test]
fn adjacent_motors_swapped_front() {
    swapped(3, 0, MIXED);
}

#[test]
fn diagonal_motors_swapped_front_left() {
    swapped(0, 2, [2.5, 2.5, -2.5, -2.5]);
}

#[test]
fn diagonal_motors_swapped_back_left() {
    swapped(1, 3, MIXED);
}

#[test]
fn swapped_motors_that_need_the_same_do_no_harm() {
    swapped(0, 1, [2.5, 2.5, -2.5, -2.5]);
}

/// A motor that takes its corrections the wrong way.
fn reversed_correction(which: [usize; 2]) {
    let c = cfg("qgl-reverse", &[]);
    let start = [3.0, -2.0, 1.5, -2.5];
    for i in which {
        let (m, sim) = up(&c, &c, &sim(start));
        sim.reverse_gantry_corrections(i);
        let (r, ev) = run(&m);
        assert_clear(&sim, &format!("{} reversed", CORNERS[i]));
        let s = r.unwrap_err().to_string();
        let who = format!("`z{}` ({}) turns the wrong way", i + 1, CORNERS[i]);
        assert!(s.contains("undone") && s.contains(&who), "{s}");
        assert_eq!(corrections(&ev), 1);
        assert_eq!(m.homed(), [true; 3]);
        end(m, sim);
    }
}

#[test]
fn a_reversed_correction_on_the_left_is_undone() {
    reversed_correction([0, 1]);
}

#[test]
fn a_reversed_correction_on_the_right_is_undone() {
    reversed_correction([2, 3]);
}

/// The undo refused by the device: nothing moved, so the corrections stay,
/// and Z is unhomed.
#[test]
fn a_refused_undo_leaves_z_unhomed() {
    let c = cfg("qgl-undo-refused", &[]);
    let (m, sim) = up(&c, &c, &sim(MIXED));
    sim.reverse_gantry_corrections(0);
    let mut script = None;
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if matches!(e, GantryLevelEvent::Corrected { .. }) {
            // The next split of the motor group is the undo's.
            script = Some(Script::install(
                &sim,
                vec![(MotorGroupSetEp::REQ_ID, vec![refuse(MotorGroupError::Busy)])],
            ));
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(script.unwrap().used_up());
    assert!(
        s.contains("FAILED") && s.contains("the corrections stay applied"),
        "{s}"
    );
    assert!(s.contains("Z is no longer homed"), "{s}");
    assert_eq!((m.homed(), m.state()), ([true, true, false], State::Ready));
    end(m, sim);
}

/// The join of the motor group refused after the undo's move: the
/// corrections are back, and the message says that.
#[test]
fn a_join_refused_after_the_undo_says_the_corrections_were_taken_back() {
    let c = cfg("qgl-undo-join", &[]);
    let (m, sim) = up(&c, &c, &sim(MIXED));
    let before = corners(&c, &sim, MIXED);
    sim.reverse_gantry_corrections(0);
    let mut script = None;
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if matches!(e, GantryLevelEvent::Corrected { .. }) {
            script = Some(Script::install(
                &sim,
                vec![(
                    MotorGroupSetEp::REQ_ID,
                    vec![
                        kiseki_sim::RequestFate::Pass,
                        refuse(MotorGroupError::Mismatch),
                    ],
                )],
            ));
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(script.unwrap().used_up());
    assert!(
        s.contains("FAILED") && s.contains("the corrections were taken back before that"),
        "{s}"
    );
    assert!(!s.contains("stay applied"), "{s}");
    let after = corners(&c, &sim, MIXED);
    assert!(before.iter().zip(after).all(|(a, b)| (a - b).abs() < 1e-9));
    end(m, sim);
}

/// The undo stopped part way: what remains is unknown, the message says
/// so, and the next run is refused until the motors have been released.
#[test]
fn an_undo_stopped_part_way_says_so() {
    let c = cfg("qgl-undo-abort", &[]);
    let (m, sim) = up(&c, &c, &sim(MIXED));
    sim.reverse_gantry_corrections(0);
    let (m_, sim_) = (&m, &sim);
    let apart = || {
        let mm = sim_.motor_mm();
        let q = c.gantry_level.as_ref().unwrap();
        mm[q.motors[1]] - mm[q.motors[2]]
    };
    let r = std::thread::scope(|s| {
        let mut aborter = None;
        let r = m.quad_gantry_level(&Default::default(), &mut |e| {
            if matches!(e, GantryLevelEvent::Corrected { .. }) {
                let corrected = apart();
                let apart = &apart;
                aborter = Some(
                    m.clock()
                        .spawn_scoped(s, "aborter", move || {
                            // Until the motors move apart again: the undo.
                            for _ in 0..20_000 {
                                m_.clock().sleep(Duration::from_millis(5));
                                if (apart() - corrected).abs() > 0.1 {
                                    return m_.abort();
                                }
                            }
                            panic!("no undo");
                        })
                        .unwrap(),
                );
            }
        });
        aborter.unwrap().join().unwrap();
        r
    });
    let Err(MachineError::Faulted(s)) = r else {
        panic!("{r:?}")
    };
    println!("{s}");
    assert!(
        s.contains("FAILED") && s.contains("stopped part way"),
        "{s}"
    );
    assert!(
        s.contains("unknown") && s.contains("Z is no longer homed"),
        "{s}"
    );
    assert_eq!(m.homed(), [false; 3]);
    m.recover().unwrap();
    m.home(&[]).unwrap();
    let e = run(&m).0.unwrap_err().to_string();
    assert!(e.contains("refused") && e.contains("M84"), "{e}");
    end(m, sim);
}

const TEN: GantryLevelParams = GantryLevelParams {
    tolerance: None,
    retries: None,
    max_correction: Some(10.0),
    travel_height: None,
    method: None,
};

/// The first correction starts from `travel-height`: with a large step and
/// the bed already high there, Z has to go up first.
#[test]
fn z_goes_up_before_a_large_correction() {
    let real = cfg("qgl-raise-real", &[]);
    let mut wrong = real.clone();
    wrong.gantry_level.as_mut().unwrap().motors.swap(2, 3);
    let (m, sim) = up(&wrong, &real, &sim([4.0, -4.0, 4.0, -4.0]));
    let (r, _) = moves_clear(&m, &sim, &TEN, TRIGGER + 0.99);
    assert!(r.unwrap_err().to_string().contains("undone"));
    end(m, sim);
}

/// The undo of several corrections raises the bed by all of them at a
/// corner that has long been low.
#[test]
fn z_goes_up_before_the_undo_of_several_corrections() {
    let c = cfg("qgl-raise-undo", &[]);
    let start = [4.0, -4.0, 4.0, -4.0];
    let (m, sim) = up(&c, &c, &sim(start));
    let before = corners(&c, &sim, start);
    sim.take_least_gaps();
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if let GantryLevelEvent::Corrected { round: 4, .. } = e {
            sim.set_bed_tilt([-0.5, 0.0, 0.0]);
        }
    });
    let g = sim.take_least_gaps();
    println!("{g:?}");
    let s = r.unwrap_err().to_string();
    assert!(s.contains("undone"), "{s}");
    let after = corners(&c, &sim, start);
    assert!(before.iter().zip(after).all(|(a, b)| (a - b).abs() < 1e-9));
    // The bed came up by half a millimetre that no motor explains.
    for v in [g.travel.0, g.travel.1, g.apart.0, g.apart.1] {
        assert!(v >= TRIGGER + 0.99 - 0.5, "{g:?}");
    }
    end(m, sim);
}

/// Points beyond the gantry's corners: a wrong motor moves the bed there by
/// more than its own step.
#[test]
fn the_heights_hold_beyond_the_gantry() {
    let small = [
        ("gantry-min -10 -10", "gantry-min 70 70"),
        ("gantry-max 360 360", "gantry-max 280 280"),
    ];
    let real = cfg("qgl-beyond-real", &small);
    for (a, b) in [(0, 1), (1, 2), (2, 3)] {
        let mut wrong = real.clone();
        wrong.gantry_level.as_mut().unwrap().motors.swap(a, b);
        let (m, sim) = up(&wrong, &real, &sim([1.0, -1.0, 1.0, -1.0]));
        let (r, _) = moves_clear(&m, &sim, &Default::default(), TRIGGER + 0.99);
        assert!(r.unwrap_err().to_string().contains("undone"));
        end(m, sim);
    }
}

/// Travels between points that are not in line with the axes run over the
/// bulge of a twisted bed, and still keep the whole gap.
#[test]
fn slanted_travels_clear_a_twisted_bed() {
    let points = "point 15 100\n    point 120 335\n    point 335 250\n    point 230 30";
    let c = cfg("qgl-bulge", &[("margin 15", points)]);
    for start in [[2.4, -2.4, 2.4, -2.4], [-2.4, 2.4, -2.4, 2.4]] {
        let (m, sim) = up(&c, &c, &sim(start));
        let mut n = 0;
        sim.take_least_gaps();
        let r = m.quad_gantry_level(&Default::default(), &mut |e| match e {
            GantryLevelEvent::Corrected { .. } => {
                n += 1;
                sim.take_least_gaps();
            }
            GantryLevelEvent::Probed { round, .. } if *round > 0 => {
                let g = sim.take_least_gaps().travel;
                println!("pass {round}: {g:.3?}");
                // `lift` is 5, and so is what a correction of 1 mm asks.
                assert!(g.0 > 4.95 && g.1 > 4.95, "{round}: {g:?}");
            }
            GantryLevelEvent::Probed { .. } => {}
        });
        r.unwrap();
        assert!(n >= 2);
        end(m, sim);
    }
}

/// Homed away from the centre the corrections change the bed there, and the
/// reference moves with them before Z is homed again.
#[test]
fn the_reference_follows_the_corrections_at_the_homing_point() {
    let c = cfg("qgl-shift", &[("xy-position 175 175", "xy-position 60 60")]);
    for start in [[2.0, 0.0, -2.0, 0.0], [-2.0, 0.0, 2.0, 0.0]] {
        let (m, sim) = up(&c, &c, &sim(start));
        let r = run(&m).0.unwrap();
        assert!(r.rehome.correction.abs() < 0.02, "{:?}", r.rehome);
        assert!(r.total[0].2.abs() > 1.9, "{:?}", r.total);
        end(m, sim);
    }
}

/// A probe that triggers low, on a gantry as far out of level as its
/// `max-depth` allows: it triggers before the nozzle is at the bed, also
/// with two motors exchanged.
#[test]
fn a_low_trigger_height_limits_how_far_out_a_gantry_may_be() {
    let low = |test: &str, offset: &str| {
        cfg(
            test,
            &[
                (
                    "position 2\n        speed 8",
                    "position 0.5\n        speed 8",
                ),
                ("probe-offset x=0 y=25", offset),
            ],
        )
    };
    // How far each corner is out, as a part of `max-depth`.
    let left_up = [1.0, 1.0, -1.0, -1.0];
    let mut shrunk = false;
    for (k, (offset, out)) in [
        ("probe-offset x=-40 y=0", left_up),
        ("probe-offset x=-40 y=0", left_up.map(|v: f64| -v)),
        ("probe-offset x=0 y=25", [1.0, -1.0, -1.0, 1.0]),
    ]
    .into_iter()
    .enumerate()
    {
        let c = low(&format!("qgl-low-{k}"), offset);
        let d = c.gantry_level.as_ref().unwrap().max_depth;
        assert!((1.0..5.0).contains(&d), "{offset}: {d}");
        let start = out.map(|v| v * d);
        let (m, s) = up(&c, &c, &sim(start));
        let (r, ev) = run(&m);
        r.unwrap();
        // Shrunk for the descents, not only for `max-correction`.
        shrunk |= ev.iter().any(|e| {
            matches!(e, GantryLevelEvent::Corrected { limit, .. }
                if *limit == Some(CorrectionLimit::NozzleClear))
        });
        let g = s.min_nozzle_gap();
        println!("{offset}, {start:?}: {g:.3} mm");
        assert!(g > 0.05, "{offset}, {start:?}: {g}");
        end(m, s);
    }
    assert!(shrunk);
    let c = low("qgl-low-swapped", "probe-offset x=-40 y=0");
    let d = c.gantry_level.as_ref().unwrap().max_depth;
    let mut wrong = c.clone();
    wrong.gantry_level.as_mut().unwrap().motors.swap(1, 2);
    let (m, s) = up(&wrong, &c, &sim([-0.5 * d, d, -d, 0.5 * d]));
    run(&m).0.unwrap_err();
    assert!(s.min_nozzle_gap() > 0.0, "{}", s.min_nozzle_gap());
    end(m, s);
    // The left side 4.5 mm low, the right as much high.
    let c = low("qgl-low-far", "probe-offset x=-40 y=0");
    let (m, s) = up(&c, &c, &sim([4.5, 4.5, -4.5, -4.5]));
    let e = run(&m).0.unwrap_err().to_string();
    assert!(e.contains("did not trigger"), "{e}");
    assert!(s.min_nozzle_gap() > 0.0, "{}", s.min_nozzle_gap());
    end(m, s);
}

/// Without a `position` the config loads, to measure the trigger height
/// with, and a run is refused before anything moves.
#[test]
fn a_run_needs_the_trigger_height() {
    let c = cfg("qgl-unset", &[("position 2\n        speed 8", "speed 8")]);
    let (m, sim) = up(&c, &c, &sim([0.0; 4]));
    let (r, ev) = run(&m);
    let e = r.unwrap_err().to_string();
    assert!(e.contains("refused") && e.contains("set `position`"), "{e}");
    assert_eq!((ev.len(), m.homed()), (0, [true; 3]));
    end(m, sim);
}

/// What is not a motor's fault does not blame one: the probe stuck on after
/// a correction.
#[test]
fn a_stuck_probe_after_a_correction_blames_no_motor() {
    let c = cfg("qgl-stuck", &[]);
    let (m, sim) = up(&c, &c, &sim([0.5, -0.5, 0.5, -0.5]));
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if matches!(e, GantryLevelEvent::Corrected { .. }) {
            sim.set_bed_tilt([-4.0, 0.0, 0.0]);
        }
    });
    let s = r.unwrap_err().to_string();
    assert!(
        s.contains("reads triggered at Z") && s.contains("undone"),
        "{s}"
    );
    assert!(!s.contains("motor"), "{s}");
    // Heights in messages are rounded.
    let digits = |w: &str| {
        w.split('.')
            .nth(1)
            .map_or(0, |d| d.chars().take_while(char::is_ascii_digit).count())
    };
    assert!(s.split_whitespace().all(|w| digits(w) <= 4), "{s}");
    end(m, sim);
}

#[test]
fn retries_used_up_is_an_error_that_leaves_z_unhomed() {
    let c = cfg("qgl-retries", &[]);
    let start = [2.5, -0.4, 0.4, -2.5];
    let (m, sim) = up(&c, &c, &sim(start));
    let p = GantryLevelParams {
        retries: Some(2),
        max_correction: Some(1.3),
        ..Default::default()
    };
    // Two rounds of 1.3 mm do for 2.5 mm, but the bed tilts after the
    // second, by less than the check of a reading would notice.
    let r = m.quad_gantry_level(&p, &mut |e| {
        if let GantryLevelEvent::Corrected { round: 2, .. } = e {
            sim.set_bed_tilt([0.0, 0.0005, 0.0]);
        }
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("not level after 2 corrections"), "{s}");
    for (i, n) in ["z1", "z2", "z3", "z4"].iter().enumerate() {
        assert!(s.contains(&format!("{} ({n}) ", CORNERS[i])), "{s}");
    }
    assert!(
        s.contains("remaining error") && s.contains("stay applied"),
        "{s}"
    );
    assert_eq!((m.homed(), m.state()), ([true, true, false], State::Ready));
    end(m, sim);
}

#[test]
fn a_need_out_of_reach_is_refused_before_correcting() {
    let c = cfg("qgl-reach", &[]);
    let start = [2.5, -2.5, 2.5, -2.5];
    let (m, sim) = up(&c, &c, &sim(start));
    let before = corners(&c, &sim, start);
    let p = GantryLevelParams {
        retries: Some(2),
        ..Default::default()
    };
    let (r, ev) = run_with(&m, &p);
    let s = r.unwrap_err().to_string();
    assert!(s.contains("corrects a corner by at most 2 mm"), "{s}");
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert_eq!(corrections(&ev), 0);
    assert_eq!(corners(&c, &sim, start), before);
    assert_eq!(m.homed(), [true; 3]);
    // Further than max-depth below: the first pass does not find the bed.
    // `max-depth` is counted from the trigger position.
    let deep = [6.0, -3.0, -3.0, 0.0];
    end(m, sim);
    let (m, sim) = up(&c, &c, &self::sim(deep));
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    assert!(
        s.contains("did not trigger") && s.contains("(down to -3.00)"),
        "{s}"
    );
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    end(m, sim);
}

#[test]
fn parameters_hold_for_one_run_and_are_checked() {
    let c = cfg("qgl-params", &[]);
    let start = [0.8, -0.8, 0.8, -0.8];
    let (m, sim) = up(&c, &c, &sim(start));
    let bad = |p: GantryLevelParams, want: &str| {
        let s = run_with(&m, &p).0.unwrap_err().to_string();
        assert!(s.contains("refused") && s.contains(want), "{s}");
    };
    let d = GantryLevelParams::default();
    bad(
        GantryLevelParams {
            tolerance: Some(0.01),
            ..d
        },
        "below the probing sample-tolerance",
    );
    bad(
        GantryLevelParams {
            travel_height: Some(7.5),
            ..d
        },
        "only 5.5 mm above the probe's trigger position 2",
    );
    bad(
        GantryLevelParams {
            travel_height: Some(335.0),
            ..d
        },
        "above position-max 340",
    );
    let (r, ev) = run_with(
        &m,
        &GantryLevelParams {
            max_correction: Some(0.4),
            travel_height: Some(12.0),
            ..d
        },
    );
    assert_eq!(r.unwrap().rounds, 2, "{ev:?}");
    // A tolerance wide enough for what is there corrects nothing.
    sim.set_bed_tilt([0.0, 0.002, 0.0]);
    let (r, _) = run_with(
        &m,
        &GantryLevelParams {
            tolerance: Some(0.9),
            ..d
        },
    );
    assert_eq!(r.unwrap().rounds, 0);
    end(m, sim);
}

#[test]
fn an_abort_after_a_correction_says_what_stays() {
    let c = cfg("qgl-abort", &[]);
    let start = [0.5, -0.5, 0.5, -0.5];
    let (m, sim) = up(&c, &c, &sim(start));
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if matches!(e, GantryLevelEvent::Corrected { .. }) {
            m.abort();
        }
    });
    let Err(MachineError::Faulted(s)) = r else {
        panic!("{r:?}")
    };
    println!("{s}");
    assert!(
        s.contains("abort") && s.contains("stay applied (front-left (z1) -0.5"),
        "{s}"
    );
    assert_eq!(m.homed(), [false; 3]);
    // The corrections hold until the motors are released.
    assert!(corners(&c, &sim, start).iter().all(|h| h.abs() < 0.01));
    end(m, sim);
}

#[test]
fn an_abort_before_a_correction_faults() {
    let c = cfg("qgl-abort-first", &[]);
    let (m, sim) = up(&c, &c, &sim([0.5, -0.5, 0.5, -0.5]));
    let r = m.quad_gantry_level(&Default::default(), &mut |e| {
        if matches!(e, GantryLevelEvent::Probed { .. }) {
            m.abort();
        }
    });
    let Err(MachineError::Faulted(s)) = r else {
        panic!("{r:?}")
    };
    assert!(
        s.contains("quad-gantry-level: aborted") && !s.contains("stay applied"),
        "{s}"
    );
    end(m, sim);
}

#[test]
fn it_needs_every_axis_homed_and_a_machine_at_rest() {
    let c = cfg("qgl-homed", &[]);
    let (sim, links) = SimPrinter::spawn(&c, &sim([0.0; 4])).unwrap();
    let m = Machine::start(c.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let e = run(&m).0.unwrap_err();
    assert!(
        matches!(&e, MachineError::NotHomed { axes } if axes == "XYZ"),
        "{e:?}"
    );
    m.home(&[]).unwrap();
    m.queue_move([Some(20.0), Some(20.0), Some(20.0)], None, 50.0)
        .unwrap();
    let s = run(&m).0.unwrap_err().to_string();
    assert!(s.contains("level the gantry"), "{s}");
    m.wait_idle().unwrap();
    end(m, sim);
}
