// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host "stuck on" rules (rate, above target, passive ceiling) against
//! shorted heater switches on simulated plants, and against the cases that
//! must not fault (ksk-mxbp, review of 2026-12-06). 4 Hz, sensor noise
//! ±0.1 °C. A short is applied to the plant (`max(u, frac)`) while the
//! monitor sees the commanded duty, as on the printer. Run with
//! `--nocapture` for the detection times quoted in docs/thermal.md.
#![allow(clippy::unwrap_used, clippy::panic)]

use kiseki_thermal::control::{BangBang, ControlInput, Controller};
use kiseki_thermal::monitor::{Alarm, Monitor, MonitorParams};
use kiseki_thermal::plant::{Plant, PlantParams};

const DT: f64 = 0.25;

/// Deterministic noise in [-a, a].
struct Noise(u64);
impl Noise {
    fn next(&mut self, a: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * a
    }
}

/// An Ender-like 24 V bed: 220 W, 680 J/K, 2.32 W/K: full-power
/// equilibrium about 117 °C, time constant 293 s (0 -> 60 °C in about
/// 2.5 min), below the Ender config's `max-temp` 120.
fn ender_bed() -> PlantParams {
    PlantParams {
        power: 220.0,
        capacity: 680.0,
        loss: 2.32,
        fan_loss: 0.05,
        sensor_tau: 5.0,
        ambient: 22.0,
        ..PlantParams::bed()
    }
}

/// A large, weak 24 V bed: 250 W, 1500 J/K, 2.4 W/K: equilibrium about
/// 126 °C, time constant 625 s.
fn big_bed() -> PlantParams {
    PlantParams {
        power: 250.0,
        capacity: 1500.0,
        loss: 2.4,
        fan_loss: 0.05,
        sensor_tau: 10.0,
        ambient: 22.0,
        ..PlantParams::bed()
    }
}

#[derive(Clone, Copy)]
struct Case {
    p: PlantParams,
    mp: MonitorParams,
    /// Bang-bang hysteresis.
    hyst: f64,
    target: f64,
    /// Target set to 0 at this time.
    t_off: Option<f64>,
    /// Short from this time on.
    t_short: f64,
    /// Fraction of full power the shorted switch passes.
    frac: f64,
    /// Run this long after the short.
    run: f64,
}

/// (seconds after the short, sensor °C) of the first alarm, and the alarm.
fn run(c: Case) -> Option<(f64, f64, Alarm)> {
    run_with(c, &|t| match c.t_off {
        Some(o) if t >= o => 0.0,
        _ => c.target,
    })
}

/// As `run`, with the target at time `t` given by `target_at`
/// (`target_changed` called on every change, as the heater layer does).
fn run_with(c: Case, target_at: &dyn Fn(f64) -> f64) -> Option<(f64, f64, Alarm)> {
    let mut plant = Plant::new(c.p);
    let mut ctl = BangBang::new(c.hyst);
    let mut mon = Monitor::new(c.mp);
    let mut n = Noise(0x1234_5678_9abc_def1);
    let mut last_target = target_at(0.0);
    for k in 0.. {
        let t = k as f64 * DT;
        if t > c.t_short + c.run {
            return None;
        }
        let target = target_at(t);
        if target != last_target {
            mon.target_changed();
            last_target = target;
        }
        let r = plant.sensor + n.next(0.1);
        let u = if target > 0.0 {
            ctl.update(&ControlInput {
                dt: DT,
                temp: r,
                target,
                fan: 0.0,
                max_power: 1.0,
            })
        } else {
            0.0
        };
        let applied = if t >= c.t_short { u.max(c.frac) } else { u };
        plant.step(DT, applied, 0.0);
        if let Some(a) = mon.update(t, r, target, u, 1.0, 0.0, None) {
            assert!(
                t >= c.t_short,
                "alarm before the short at {t} s ({r:.1} °C): {a}"
            );
            return Some((t - c.t_short, plant.sensor, a));
        }
    }
    None
}

fn bed_case(p: PlantParams) -> Case {
    Case {
        p,
        mp: MonitorParams::bed(),
        hyst: 1.0,
        target: 0.0,
        t_off: None,
        t_short: 100.0,
        frac: 1.0,
        run: 3600.0,
    }
}

fn hotend_case() -> Case {
    Case {
        p: PlantParams::hotend(),
        mp: MonitorParams::hotend(),
        hyst: 2.0,
        target: 0.0,
        t_off: None,
        t_short: 100.0,
        frac: 1.0,
        run: 3600.0,
    }
}

/// Every row of the review's matrix: a `StuckOn` within the stated bound
/// (seconds after the short). The bounds are the measured times rounded up
/// with some headroom; docs/thermal.md quotes the measured ones.
#[test]
fn every_short_of_the_matrix_is_reported() {
    let ender = bed_case(ender_bed());
    let big = bed_case(big_bed());
    let he = hotend_case();
    let mut rows: Vec<(String, Case, f64)> = vec![
        ("ender bed, cold idle short".into(), ender, 60.0),
        ("big bed, cold idle short".into(), big, 600.0),
    ];
    for (tgt, bound) in [(60.0, 180.0), (80.0, 240.0), (100.0, 600.0)] {
        let held = Case {
            target: tgt,
            t_short: 1500.0,
            ..ender
        };
        rows.push((format!("ender bed, short at hold {tgt}"), held, bound));
    }
    rows.push((
        "ender bed, hold 100, off, short 30 s later".into(),
        Case {
            target: 100.0,
            t_off: Some(1500.0),
            t_short: 1530.0,
            ..ender
        },
        300.0,
    ));
    for (tgt, bound) in [(60.0, 300.0), (80.0, 300.0)] {
        let held = Case {
            target: tgt,
            t_short: 2500.0,
            ..big
        };
        rows.push((format!("big bed, short at hold {tgt}"), held, bound));
    }
    for (frac, bound) in [(0.5, 150.0), (0.45, 150.0), (0.4, 400.0)] {
        rows.push((
            format!("hotend, hold 240, short {frac}"),
            Case {
                target: 240.0,
                t_short: 400.0,
                frac,
                ..he
            },
            bound,
        ));
        rows.push((
            format!("hotend, off from 250, short {frac} 5 s later"),
            Case {
                target: 250.0,
                t_off: Some(400.0),
                t_short: 405.0,
                frac,
                ..he
            },
            bound,
        ));
    }
    rows.push((
        "12 W hotend, short at hold 150".into(),
        Case {
            p: PlantParams {
                power: 12.0,
                ..PlantParams::hotend()
            },
            target: 150.0,
            t_short: 1500.0,
            ..he
        },
        120.0,
    ));
    let mut missed = Vec::new();
    for (name, c, bound) in rows {
        match run(c) {
            Some((dt, temp, a)) => {
                println!("{name}: {a} after {dt:.0} s at {temp:.0} °C (bound {bound} s)");
                assert!(matches!(a, Alarm::StuckOn { .. }), "{name}: {a}");
                if dt > bound {
                    missed.push(format!("{name}: {dt:.0} s > {bound} s"));
                }
            }
            None => {
                println!("{name}: NOT reported");
                missed.push(format!("{name}: not reported"));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// With the passive ceiling raised as far as the config allows (an
/// enclosure: `max-temp` 120 - `stuck-rise` = 110 °C for the bed, 265 °C
/// for the hotend at `max-temp` 275), a short while holding a target is
/// still reported, by the above-target rule, in the same time.
#[test]
fn held_shorts_are_reported_with_the_ceiling_raised() {
    let bed = |p, target, t_short| Case {
        mp: MonitorParams {
            passive_ceiling: 110.0,
            ..MonitorParams::bed()
        },
        target,
        t_short,
        ..bed_case(p)
    };
    let he = |frac, target| Case {
        mp: MonitorParams {
            passive_ceiling: 265.0,
            ..MonitorParams::hotend()
        },
        target,
        t_short: 400.0,
        frac,
        ..hotend_case()
    };
    for (name, c, bound) in [
        ("ender bed, hold 60", bed(ender_bed(), 60.0, 1500.0), 180.0),
        (
            "ender bed, hold 100",
            bed(ender_bed(), 100.0, 1500.0),
            600.0,
        ),
        ("big bed, hold 60", bed(big_bed(), 60.0, 2500.0), 300.0),
        ("hotend, hold 240, short 0.45", he(0.45, 240.0), 150.0),
        ("hotend, hold 150, short 0.4", he(0.4, 150.0), 150.0),
    ] {
        let (dt, temp, a) = run(c).unwrap_or_else(|| panic!("{name}: not reported"));
        println!("ceiling raised, {name}: {a} after {dt:.0} s at {temp:.0} °C");
        assert!(
            matches!(a, Alarm::StuckOn { .. }) && dt <= bound,
            "{name}: {dt}"
        );
    }
}

/// A full short of an idle hotend is caught by the rate rule at every
/// accepted `stuck-grace` (the config refuses below 10 s; review finding
/// 2: 0 to 2 s switched the rule off).
#[test]
fn smallest_accepted_stuck_grace_still_catches_a_cold_short() {
    for g in [10.0, 20.0, 60.0] {
        let c = Case {
            mp: MonitorParams {
                stuck_grace: g,
                ..MonitorParams::hotend()
            },
            ..hotend_case()
        };
        let (dt, temp, a) = run(c).unwrap_or_else(|| panic!("stuck-grace {g}: not reported"));
        println!("stuck-grace {g}: {a} after {dt:.0} s at {temp:.0} °C");
        assert!(dt <= 2.0 * g + 10.0, "stuck-grace {g}: {dt}");
    }
}

/// Holding by bang-bang for an hour, at bed and hotend temperatures (noise
/// ±0.3 °C, hysteresis 0.5 to 4 °C), with
/// the overshoot after each switch-off: no alarm. Then switched off and
/// cooling: no alarm. A target lowered on a hot heater (it cools far above
/// the new target for minutes): no alarm.
#[test]
fn holding_overshoot_and_lowered_targets_never_fault() {
    let mut cases = Vec::new();
    for p in [ender_bed(), big_bed(), PlantParams::bed()] {
        // Targets these beds reach without a "not heating" fault (the
        // Ender-like bed's full-power equilibrium is 117 °C).
        for tgt in [60.0, 90.0] {
            cases.push((format!("bed hold {tgt}"), bed_case(p), tgt, None));
        }
        cases.push(("bed 90 -> 50".to_string(), bed_case(p), 90.0, Some(50.0)));
        cases.push(("bed 90 -> 0".to_string(), bed_case(p), 90.0, Some(0.0)));
    }
    for tgt in [150.0, 200.0, 240.0, 270.0] {
        cases.push((format!("hotend hold {tgt}"), hotend_case(), tgt, None));
    }
    cases.push((
        "hotend 260 -> 180".into(),
        hotend_case(),
        260.0,
        Some(180.0),
    ));
    cases.push(("hotend 250 -> 0".into(), hotend_case(), 250.0, Some(0.0)));
    for (name, c, tgt, then) in cases {
        for hyst in [0.5, c.hyst, 4.0] {
            let mut plant = Plant::new(c.p);
            let mut ctl = BangBang::new(hyst);
            let mut mon = Monitor::new(c.mp);
            let mut n = Noise(0x0bad_cafe_f00d);
            let mut target = tgt;
            for k in 0..(5400.0 / DT) as usize {
                let t = k as f64 * DT;
                if let Some(lower) = then
                    && t >= 3600.0
                    && target != lower
                {
                    target = lower;
                    mon.target_changed();
                }
                let r = plant.sensor + n.next(0.3);
                let u = if target > 0.0 {
                    ctl.update(&ControlInput {
                        dt: DT,
                        temp: r,
                        target,
                        fan: 0.0,
                        max_power: 1.0,
                    })
                } else {
                    0.0
                };
                plant.step(DT, u, 0.0);
                assert_eq!(
                    mon.update(t, r, target, u, 1.0, 0.0, None),
                    None,
                    "{name}, hysteresis {hyst}, at {t} s, {r:.1} °C"
                );
            }
        }
    }
}

/// Below the passive ceiling only the rate rule applies: an idle hotend
/// warmed from outside to just under the ceiling does not fault; the same
/// warming past the ceiling does (the ceiling is configurable for an
/// enclosure). A low target set on the warmed hotend counts from the
/// temperature at the change.
#[test]
fn passive_ceiling_bounds_outside_warming() {
    for (ambient, faults) in [(70.0, false), (90.0, true)] {
        let mut plant = Plant::new(PlantParams::hotend());
        plant.p.ambient = ambient;
        let mut mon = Monitor::new(MonitorParams::hotend());
        let mut found = None;
        for k in 0..(3600.0 / DT) as usize {
            let t = k as f64 * DT;
            plant.step(DT, 0.0, 0.0);
            if let Some(a) = mon.update(t, plant.sensor, 0.0, 0.0, 1.0, 0.0, None) {
                found = Some((t, plant.sensor, a));
                break;
            }
        }
        println!("idle hotend in {ambient} °C surroundings: {found:?}");
        assert_eq!(found.is_some(), faults, "ambient {ambient}: {found:?}");
        if let Some((_, temp, _)) = found {
            assert!(temp > MonitorParams::hotend().passive_ceiling);
        }
    }
    // Hotend warmed to about 52 °C from outside, then a 40 °C target: the
    // block stays above the target, duty 0, no fault (the minimum restarts
    // at the change).
    let mut plant = Plant::new(PlantParams::hotend());
    plant.p.ambient = 55.0;
    let mut mon = Monitor::new(MonitorParams::hotend());
    let mut target = 0.0;
    for k in 0..(3600.0 / DT) as usize {
        let t = k as f64 * DT;
        if t >= 1200.0 && target == 0.0 {
            target = 40.0;
            mon.target_changed();
        }
        plant.step(DT, 0.0, 0.0);
        assert_eq!(
            mon.update(t, plant.sensor, target, 0.0, 1.0, 0.0, None),
            None,
            "at {t} s, {:.1} °C",
            plant.sensor
        );
    }
}

/// A short that began while holding, then the target changed before the
/// short was reported: the print ends (`M140 S0` / `M104 S0`), a cool-down
/// ramp, a target set again and again. Every target change restarts the
/// above-target rule's minimum, but not the passive-ceiling rule's, so
/// each is still reported in about the unperturbed time (delta review of
/// ksk-mxbp, finding 1: one switch-off used to hide the short for good).
#[test]
fn target_changes_after_a_short_do_not_hide_it() {
    let ender = bed_case(ender_bed());
    let he = hotend_case();
    type Row = (String, Case, Box<dyn Fn(f64) -> f64>, f64);
    let mut rows: Vec<Row> = Vec::new();
    for d in [30.0, 120.0, 200.0, 300.0, 400.0, 480.0] {
        let off = 1500.0 + d;
        rows.push((
            format!("ender bed, short at hold 100, target 0 at +{d} s"),
            Case {
                target: 100.0,
                t_short: 1500.0,
                ..ender
            },
            Box::new(move |t| if t < off { 100.0 } else { 0.0 }),
            600.0,
        ));
    }
    for d in [120.0, 200.0] {
        let off = 400.0 + d;
        rows.push((
            format!("hotend, short 0.4 at hold 240, target 0 at +{d} s"),
            Case {
                target: 240.0,
                t_short: 400.0,
                frac: 0.4,
                ..he
            },
            Box::new(move |t| if t < off { 240.0 } else { 0.0 }),
            400.0,
        ));
    }
    for start in [0.0, 120.0, 300.0] {
        // 5 °C every 30 s down to 50, then off.
        let r0 = 1500.0 + start;
        rows.push((
            format!("ender bed, short at hold 100, cool-down ramp from +{start} s"),
            Case {
                target: 100.0,
                t_short: 1500.0,
                ..ender
            },
            Box::new(move |t| {
                if t < r0 {
                    return 100.0;
                }
                let v = 100.0 - ((t - r0) / 30.0).floor() * 5.0;
                if v < 50.0 { 0.0 } else { v }
            }),
            600.0,
        ));
    }
    for period in [5.0, 10.0, 30.0, 60.0] {
        rows.push((
            format!("ender bed, short at hold 80, target 80/81 every {period} s"),
            Case {
                target: 80.0,
                t_short: 1500.0,
                ..ender
            },
            Box::new(move |t| {
                if t >= 1500.0 && ((t / period) as i64) % 2 == 1 {
                    81.0
                } else {
                    80.0
                }
            }),
            300.0,
        ));
    }
    for period in [2.0, 10.0, 40.0, 80.0] {
        rows.push((
            format!("hotend, short 0.45 at hold 240, target 240/241 every {period} s"),
            Case {
                target: 240.0,
                t_short: 400.0,
                frac: 0.45,
                ..he
            },
            Box::new(move |t| {
                if t >= 400.0 && ((t / period) as i64) % 2 == 1 {
                    241.0
                } else {
                    240.0
                }
            }),
            150.0,
        ));
    }
    for every in [5.0, 10.0, 20.0] {
        rows.push((
            format!("hotend, short 0.45 at hold 240, target down 1 °C every {every} s"),
            Case {
                target: 240.0,
                t_short: 400.0,
                frac: 0.45,
                ..he
            },
            Box::new(move |t| {
                if t < 400.0 {
                    240.0
                } else {
                    (240.0 - ((t - 400.0) / every).floor()).max(150.0)
                }
            }),
            150.0,
        ));
    }
    let mut missed = Vec::new();
    for (name, c, target_at, bound) in rows {
        match run_with(c, &*target_at) {
            Some((dt, temp, a)) => {
                println!("{name}: {a} after {dt:.0} s at {temp:.0} °C (bound {bound} s)");
                assert!(matches!(a, Alarm::StuckOn { .. }), "{name}: {a}");
                if dt > bound {
                    missed.push(format!("{name}: {dt:.0} s > {bound} s"));
                }
            }
            None => {
                println!("{name}: NOT reported");
                missed.push(format!("{name}: not reported"));
            }
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}
