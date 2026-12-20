// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The per-motor limit sites that ask the kinematics
//! (K-591), each
//! made to bind on the CoreXY simulator config and its value pinned
//! against a figure worked out here from the belts' shares (`a` = x + y,
//! `b` = x - y), not from the machine's map:
//!
//! - `limits` with no toolhead position (`force_move`: `const_share`),
//!   diagonals on the belts at the step cap;
//! - the `max-accel` row of the mixed-shaper axis caps (`shaped_limits`);
//! - the resonance excitation's `max-accel` share;
//! - the extruder term of a queued move's per-motor `max-accel`.
//!
//! Plain assertions, no golden digest: the goldens (`kin_golden`) pin the
//! output bit for bit, these that each site is the one that binds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, Drives, PrinterConfig, Role, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::sync::Arc;

/// Machine motor `i`'s motion ticks per second.
fn tick_rate(m: &Machine, i: usize) -> f64 {
    let name = m.position().motors[i].device.clone();
    let d = m
        .config()
        .devices
        .iter()
        .position(|d| d.name == name)
        .unwrap();
    m.with_devices(|devs, _| devs[d].clock.rate / f64::from(devs[d].info.caps.motion_tick_ticks))
}

/// The share of each stepper along toolhead direction `u` (unit), from
/// its role: `a` = x + y, `b` = x - y, `z` = z, the extruder none.
fn share(d: Drives, u: [f64; 3]) -> f64 {
    match d {
        Drives::Axis(Role::A) => (u[0] + u[1]).abs(),
        Drives::Axis(Role::B) => (u[0] - u[1]).abs(),
        Drives::Axis(Role::Z) => u[2].abs(),
        Drives::Extruder { .. } => 0.0,
        r => panic!("not a CoreXY role: {r:?}"),
    }
}

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs()
}

/// `force_move` plans with `limits(None, ..)`, the constant shares. With
/// one microstep per tick and X, Y at 230 mm/s (inside a belt's 237.5 mm/s
/// step limit, so bring-up accepts them) the belt with the larger share
/// binds on a diagonal: `b` on (50, -30) (share 8/sqrt(34), `a` only
/// 2/sqrt(34)). The planned duration is the profile at that cap, to 1e-6
/// (the clock-rate estimate).
///
/// A Z motor's cap never binds there: bring-up's step-rate check keeps
/// the Z limit within it, and a Z motor's share is `|u_z|` on every
/// linear config, so `v |u_z| <= V_z` already holds it.
#[test]
fn force_move_is_capped_by_the_constant_shares() {
    let mut cfg = config("corexy-4z-ebb36.kdl");
    cfg.axes[0].max_velocity = 230.0;
    cfg.axes[1].max_velocity = 230.0;
    let mut so = sim_opts([150.0, 150.0, 100.0]);
    so.max_steps_per_tick = Some(1);
    let (m, sim) = bring_up(&cfg, &so);
    let speed: f64 = 1000.0;
    for d in [[50.0f64, -30.0, 0.0], [-30.0, -50.0, 0.0]] {
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let u = d.map(|x| x / dist);
        let k = &cfg.kinematics;
        let mut v = speed.min(k.max_velocity);
        let mut a = k.max_accel;
        for ax in Axis::ALL {
            let s = u[ax.index()].abs();
            if s > 0.0 {
                v = v.min(cfg.axis(ax).max_velocity / s);
                a = a.min(cfg.axis(ax).max_accel / s);
            }
        }
        let axis_v = v;
        // `step_cap(1)` = 0.95 microsteps per tick, no planner margin.
        let mut binding = None;
        for (i, st) in cfg.steppers.iter().enumerate() {
            let sh = share(st.drives, u);
            if sh > 0.0 {
                let cap = 0.95 * tick_rate(&m, i) / (st.steps_per_mm() * sh);
                if cap < v {
                    v = cap;
                    binding = Some(st.drives);
                }
            }
        }
        let want_role = if d[0] * d[1] < 0.0 { Role::B } else { Role::A };
        assert_eq!(
            binding,
            Some(Drives::Axis(want_role)),
            "{d:?}: the step cap binds"
        );
        assert!(v < 0.9 * axis_v, "{d:?}: {v} vs {axis_v}");
        let prof = planner::plan(dist, v, a).unwrap();
        assert_eq!(prof.peak, v, "{d:?}: the move cruises at the cap");
        let r = m.force_move(d.map(Some), Some(speed)).unwrap();
        assert!(
            rel(r.duration, prof.duration()) < 1e-6,
            "{d:?}: duration {} s, want {} s (v {v} mm/s, a {a})",
            r.duration,
            prof.duration()
        );
    }
    let _ = m.shutdown();
    sim.stop();
}

/// Different X and Y shapers on a CoreXY: each belt mixes both axes, so
/// the axis acceleration caps are the configured ones scaled until
/// `|1| A_x + |1| A_y` is the belts' `max-accel`.
#[test]
fn mixed_shaper_accel_caps_follow_the_belt_max_accel() {
    let zv = |f| ShaperConfig {
        kind: ShaperKind::Zv,
        frequency: f,
        damping: 0.1,
    };
    let mut cfg = config("corexy-4z-ebb36.kdl");
    cfg.axes[0].input_shaper = Some(zv(40.0));
    cfg.axes[1].input_shaper = Some(zv(55.0));
    let ma = 1500.0;
    for s in cfg
        .steppers
        .iter_mut()
        .filter(|s| crate::common::role_moves(s.drives, Axis::X))
    {
        s.max_accel = Some(ma);
    }
    let k = &cfg.kinematics;
    let lim = [0, 1].map(|j| k.max_accel.min(cfg.axes[j].max_accel));
    let scale = ma / (lim[0] + lim[1]);
    assert!(scale < 0.9, "the belt max-accel binds: {scale}");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 20.0]));
    let l = m.shaped_limits();
    for (j, lj) in lim.into_iter().enumerate() {
        assert!(
            rel(l.axis_accel[j], lj * scale) < 1e-12,
            "axis {j}: {:?}, want {}",
            l.axis_accel,
            lj * scale
        );
    }
    assert!(l.axis_accel[2].is_infinite());
    let _ = m.shutdown();
    sim.stop();
}

/// The excitation along X moves each belt by the axis distance (share 1):
/// a belt `max-accel` below the sweep's peak acceleration refuses it, and
/// the motor acceleration named equals the sweep's.
#[test]
fn the_excitation_refuses_a_belt_max_accel_at_share_one() {
    for axis in [Axis::X, Axis::Y] {
        let mut cfg = config("corexy-accel-ebb36.kdl");
        for s in cfg
            .steppers
            .iter_mut()
            .filter(|s| crate::common::role_moves(s.drives, Axis::X))
        {
            s.max_accel = Some(1000.0);
        }
        let mut so = sim_opts([150.0, 150.0, 20.0]);
        so.plant = Some(Default::default());
        so.accel_spec = Some(Default::default());
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
        m.enable().unwrap();
        m.home(&[]).unwrap();
        m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
        let e = m
            .resonance_check(&MeasureRequest {
                axis: Some(axis),
                ..MeasureRequest::default()
            })
            .unwrap_err()
            .to_string();
        // "stepper `belt-a`: the sweep's P mm/s² is Q mm/s² of motor
        // travel, above its max-accel 1000: ..."
        let num = |after: &str| -> f64 {
            let i = e.find(after).unwrap_or_else(|| panic!("{e}")) + after.len();
            e[i..].split(' ').next().unwrap().parse().unwrap()
        };
        let (p, q) = (num("the sweep's "), num(" mm/s² is "));
        assert!(e.contains("above its max-accel 1000"), "{e}");
        assert!(p > 1000.0, "{e}");
        assert_eq!(q, p, "{axis:?}: share 1: {e}");
        let _ = m.shutdown();
        sim.stop();
    }
}

fn up_capture(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

/// A queued extrude-only move: the extruder stepper's `max-accel` (motor
/// mm/s² per mm/s² of filament: 1) is the move's acceleration.
#[test]
fn an_extruder_max_accel_caps_an_extrude_only_move() {
    let mut cfg = config("corexy-4z-ebb36.kdl");
    let e = cfg
        .steppers
        .iter()
        .position(|s| s.drives == Drives::Extruder { toolhead: 0 })
        .unwrap();
    cfg.steppers[e].max_accel = Some(7.0);
    let x = cfg.extruder().unwrap();
    assert!(x.max_only_accel > 100.0);
    let (m, sim) = up_capture(&cfg, &sim_opts([150.0, 150.0, 20.0]));
    m.take_captured_moves();
    let e0 = m.queued_pose().unwrap()[3];
    m.queue_move([None, None, None], Some(e0 + 2.0), 20.0)
        .unwrap();
    m.wait_idle().unwrap();
    let ms = m.take_captured_moves();
    assert_eq!(ms.len(), 1, "{ms:?}");
    assert_eq!(ms[0].accel, 7.0, "{ms:?}");
    let _ = m.shutdown();
    sim.stop();
}
