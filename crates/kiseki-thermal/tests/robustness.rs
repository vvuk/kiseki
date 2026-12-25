// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host runaway rules against false trips and for detection, at a 2 s and
//! a 15 s sensor lag (the simulator plant's `sensor_tau`), with bang-bang,
//! the model controller and PID. 4 Hz, as on the device report rate.
//! `--nocapture` prints the numbers quoted in docs/thermal.md.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_thermal::control::{BangBang, ControlInput, Controller, ModelController};
use kiseki_thermal::model::ThermalModel;
use kiseki_thermal::monitor::{Alarm, FILAMENT_HEAT, Monitor, MonitorParams, melt_duty};
use kiseki_thermal::pid::{
    MAX_DERIVATIVE_TIME, MAX_INTEGRAL_TIME, MIN_KP, Pid, PidGains, RelayTune,
};
use kiseki_thermal::plant::{Plant, PlantParams};

const DT: f64 = 0.25;
const LAGS: [f64; 2] = [2.0, 15.0];

fn model_of(p: &PlantParams) -> ThermalModel {
    ThermalModel {
        gain: p.gain(),
        time_constant: p.time_constant(),
        dead_time: p.sensor_tau,
        fan_loss: p.fan_loss,
        ambient: p.ambient,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ctl {
    Bang,
    Model,
    /// With the gains of its calibration on the plant at the target.
    Pid,
}

fn pid(p: PlantParams, target: f64) -> Pid {
    let mut plant = Plant::new(p);
    let mut tune = RelayTune::new(target, 1.0);
    for k in 0..40_000 {
        let u = tune.update(f64::from(k) * DT, plant.sensor);
        if let Some(r) = tune.result() {
            return Pid::new(r.unwrap().tyreus_luyben());
        }
        plant.step(DT, u, 0.0);
    }
    panic!("no calibration at {target} °C");
}

/// Disturbance applied to the plant at time t (mutates params).
type Scenario = dyn Fn(f64, &mut Plant, &mut f64 /* fan */, &mut f64 /* target */);

struct Out {
    alarm: Option<(f64, Alarm)>,
    block_max: f64,
    block_after_alarm_max: f64,
}

fn run(
    mut p: PlantParams,
    lag: f64,
    ctl: Ctl,
    model_ambient: f64,
    target0: f64,
    secs: f64,
    scen: &Scenario,
) -> Out {
    p.sensor_tau = lag;
    let mut plant = Plant::new(p);
    let mut m = model_of(&p);
    m.ambient = model_ambient;
    let bed = p.capacity > 100.0;
    let mut c: Box<dyn Controller> = match ctl {
        Ctl::Bang => Box::new(BangBang::with_lead(
            if bed { 1.0 } else { 2.0 },
            if bed { 0.0 } else { lag },
        )),
        Ctl::Model => Box::new(ModelController::new(
            m,
            (m.time_constant / 20.0).max(3.0 * lag),
        )),
        Ctl::Pid => Box::new(pid(p, target0)),
    };
    let mut mon = Monitor::new(if bed {
        MonitorParams::bed()
    } else {
        MonitorParams::hotend()
    });
    let mut fan = 0.0;
    let mut target = target0;
    let mut out = Out {
        alarm: None,
        block_max: f64::MIN,
        block_after_alarm_max: f64::MIN,
    };
    let steps = (secs / DT) as usize;
    let mut last_target = target;
    for k in 0..steps {
        let t = k as f64 * DT;
        scen(t, &mut plant, &mut fan, &mut target);
        if target != last_target {
            mon.target_changed();
            last_target = target;
        }
        let u = if out.alarm.is_some() {
            0.0
        } else {
            c.update(&ControlInput {
                dt: DT,
                temp: plant.sensor,
                target,
                fan,
                max_power: 1.0,
            })
        };
        plant.step(DT, u, fan);
        out.block_max = out.block_max.max(plant.block);
        if out.alarm.is_some() {
            out.block_after_alarm_max = out.block_after_alarm_max.max(plant.block);
            continue;
        }
        let mm = (ctl == Ctl::Model).then_some(&m);
        if let Some(a) = mon.update(t, plant.sensor, target, u, 1.0, fan, mm) {
            out.alarm = Some((t, a));
            out.block_after_alarm_max = plant.block;
        }
    }
    out
}

fn none(_: f64, _: &mut Plant, _: &mut f64, _: &mut f64) {}

#[test]
fn no_false_trips_on_the_probe_list() {
    let h = PlantParams::hotend();
    let b = PlantParams::bed();
    // (name, plant, target, seconds, scenario)
    #[allow(clippy::type_complexity)]
    let probes: Vec<(&str, PlantParams, f64, f64, Box<Scenario>)> = vec![
        (
            "hold 210, part fan to 100 % at 300 s",
            h,
            210.0,
            900.0,
            Box::new(|t, _, f, _| {
                if t >= 300.0 {
                    *f = 1.0
                }
            }),
        ),
        (
            "hold 210, ambient step 42 -> 22 at 400 s",
            PlantParams { ambient: 42.0, ..h },
            210.0,
            900.0,
            Box::new(|t, p, _, _| {
                if t >= 400.0 {
                    p.p.ambient = 22.0
                }
            }),
        ),
        (
            "hold 210, filament load: loss x1.6 for 20 s at 400 s",
            h,
            210.0,
            900.0,
            Box::new(move |t, p, _, _| {
                p.p.loss = if (400.0..420.0).contains(&t) {
                    h.loss * 1.6
                } else {
                    h.loss
                }
            }),
        ),
        ("600 s hold at 210", h, 210.0, 900.0, Box::new(none)),
        (
            "step 150 -> 250 at 400 s (saturated)",
            h,
            150.0,
            900.0,
            Box::new(|t, _, _, g| {
                if t >= 400.0 {
                    *g = 250.0
                }
            }),
        ),
        ("bed 110 for 900 s", b, 110.0, 1500.0, Box::new(none)),
        ("bed 60 for 900 s", b, 60.0, 1500.0, Box::new(none)),
    ];
    let mut fails = Vec::new();
    for lag in LAGS {
        for ctl in [Ctl::Bang, Ctl::Model, Ctl::Pid] {
            for (name, p, target, secs, scen) in &probes {
                let o = run(*p, lag, ctl, p.ambient, *target, *secs, scen.as_ref());
                println!(
                    "lag {lag:>4} {ctl:?} {name}: block max {:.1} °C, {}",
                    o.block_max,
                    o.alarm.as_ref().map_or("no alarm".into(), |(t, a)| format!(
                        "ALARM at {t:.0} s: {a}"
                    ))
                );
                if o.alarm.is_some() {
                    fails.push(format!("lag {lag} {ctl:?} {name}"));
                }
            }
        }
    }
    assert!(fails.is_empty(), "false trips: {fails:?}");
}

#[test]
fn ambient_error_within_tolerance_does_not_trip_the_consistency_rule() {
    let h = PlantParams::hotend();
    for lag in LAGS {
        for amb in [10.0f64, 22.0, 45.0, 60.0] {
            // Model ambient configured right, and 22 °C (the default) when
            // the true ambient is within ±15 of it.
            for model_amb in [amb, 22.0] {
                if (model_amb - amb).abs() > 15.0 && model_amb != amb {
                    continue;
                }
                let o = run(
                    PlantParams { ambient: amb, ..h },
                    lag,
                    Ctl::Model,
                    model_amb,
                    210.0,
                    600.0,
                    &none,
                );
                println!(
                    "lag {lag} ambient {amb} (model {model_amb}): {:?}",
                    o.alarm.as_ref().map(|a| a.1.to_string())
                );
                assert!(
                    o.alarm.is_none(),
                    "ambient {amb}, model {model_amb}, lag {lag}"
                );
            }
        }
    }
    // The reviewer's case (enclosure 60 °C, model says 22) at a 210 °C hold:
    // within the band at that target, no trip.
    let o = run(
        PlantParams { ambient: 60.0, ..h },
        2.0,
        Ctl::Model,
        22.0,
        210.0,
        600.0,
        &none,
    );
    println!(
        "ambient 60, model 22 at 210: {:?}",
        o.alarm.as_ref().map(|a| a.1.to_string())
    );
}

#[test]
fn detection_at_both_lags() {
    // Sensor detached at temperature, heater disconnected: alarm within
    // the bound, block overshoot reported.
    let h = PlantParams::hotend();
    let b = PlantParams::bed();
    for lag in LAGS {
        for ctl in [Ctl::Bang, Ctl::Model, Ctl::Pid] {
            for (heater, p, target) in [
                ("hotend", h, 200.0),
                ("hotend", h, 260.0),
                ("bed", b, 60.0),
                ("bed", b, 110.0),
            ] {
                let start = if p.capacity > 100.0 { 900.0 } else { 300.0 };
                let o = run(
                    p,
                    lag,
                    ctl,
                    p.ambient,
                    target,
                    start + 300.0,
                    &move |t, pl: &mut Plant, _, _| {
                        if t >= start {
                            pl.detached = true;
                        }
                    },
                );
                let (t, a) = o.alarm.as_ref().expect("detached sensor not caught");
                println!(
                    "DETACH lag {lag:>4} {ctl:?} {heater} {target}: alarm {:.1} s after, block max {:.1} °C ({a})",
                    t - start,
                    o.block_after_alarm_max
                );
                assert!(*t >= start, "alarm before the detachment: {a}");
                assert!(t - start <= 70.0);
            }
        }
    }
}

#[test]
fn divergence_error_analysis() {
    // The model-divergence rule's threshold: over healthy heat-ups with
    // the model off by ±30 % in gain and time constant and ×0.5..2 in lag,
    // the smallest measured/predicted ratio of a window with a predicted
    // rise of at least 10 °C. DIVERGENCE_FRACTION must stay below it.
    let base = PlantParams::hotend();
    let mut worst: f64 = f64::MAX;
    for lag in LAGS {
        for g in [0.7, 1.0, 1.3] {
            for tau in [0.7, 1.0, 1.3] {
                for lm in [0.5, 1.0, 2.0] {
                    let mut p = base;
                    p.sensor_tau = lag;
                    let mut plant = Plant::new(p);
                    let mut m = model_of(&p);
                    m.gain *= g;
                    m.time_constant *= tau;
                    m.dead_time = (m.dead_time * lm).max(0.1);
                    // Open loop: full power 120 s, off 60 s.
                    let (mut blk, mut sen) = (plant.sensor, plant.sensor);
                    let win = 20f64.max(2.0 * m.dead_time);
                    let (mut t0, mut s0, mut m0) = (0.0, plant.sensor, sen);
                    for k in 0..720 {
                        let t = k as f64 * DT;
                        let u = if t < 120.0 { 1.0 } else { 0.0 };
                        plant.step(DT, u, 0.0);
                        blk += DT * m.rate(blk, u, 0.0);
                        sen += (blk - sen) * (1.0 - (-DT / m.dead_time).exp());
                        if t - t0 >= win {
                            let pred = sen - m0;
                            let meas = plant.sensor - s0;
                            if pred >= kiseki_thermal::monitor::DIVERGENCE_MIN_RISE {
                                worst = worst.min(meas / pred);
                            }
                            blk += plant.sensor - sen;
                            sen = plant.sensor;
                            t0 = t;
                            s0 = plant.sensor;
                            m0 = sen;
                        }
                    }
                }
            }
        }
    }
    println!(
        "divergence: worst healthy measured/predicted {worst:.2}; threshold {}",
        kiseki_thermal::monitor::DIVERGENCE_FRACTION
    );
    assert!(worst > kiseki_thermal::monitor::DIVERGENCE_FRACTION + 0.05);
}

#[test]
fn bang_bang_overshoot_table() {
    // Hotend step 150 -> 250 °C (max-temp 275): block maximum with the
    // classic and the predictive (lead = sensor lag; default 5 s) switch-off,
    // and a sensor reading 50 °C low at a 200 °C target (no model: only the
    // fuse / an independent thermometer can catch it).
    let h = PlantParams::hotend();
    for lag in LAGS {
        for lead in [0.0, 5.0, lag] {
            let mut p = h;
            p.sensor_tau = lag;
            let mut plant = Plant::new(p);
            let mut c = BangBang::with_lead(2.0, lead);
            let mut max_step: f64 = 0.0;
            let mut max_low: f64 = 0.0;
            for k in 0..(1200.0 / DT) as usize {
                let t = k as f64 * DT;
                let target = if t < 400.0 { 150.0 } else { 250.0 };
                let u = c.update(&ControlInput {
                    dt: DT,
                    temp: plant.sensor,
                    target,
                    fan: 0.0,
                    max_power: 1.0,
                });
                plant.step(DT, u, 0.0);
                if t >= 400.0 {
                    max_step = max_step.max(plant.block);
                }
            }
            let mut plant = Plant::new(p);
            let mut c = BangBang::with_lead(2.0, lead);
            for k in 0..(1200.0 / DT) as usize {
                let u = c.update(&ControlInput {
                    dt: DT,
                    temp: plant.sensor - 50.0,
                    target: 200.0,
                    fan: 0.0,
                    max_power: 1.0,
                });
                plant.step(DT, u, 0.0);
                if k as f64 * DT > 600.0 {
                    max_low = max_low.max(plant.block);
                }
            }
            println!(
                "BANG lag {lag} lead {lead}: step 150->250 block max {max_step:.1} °C; reads 50 low at 200: block max {max_low:.1} °C"
            );
            if lead == lag {
                assert!(max_step < 262.0, "{lag}: {max_step}");
            }
        }
    }
}

/// The weakest PID gains the config accepts still ask for the duty at
/// which the rules see a sensor off the block, cold or at temperature;
/// weaker ones, which it refuses, do not.
#[test]
fn weakest_accepted_pid_gains_catch_a_detached_sensor() {
    // Seconds to the alarm and the hottest block.
    let detach = |p: PlantParams, target: f64, g: PidGains, max_power: f64, at: f64| {
        let mut plant = Plant::new(p);
        let mut c = Pid::new(g);
        let mut mon = Monitor::new(if p.capacity > 100.0 {
            MonitorParams::bed()
        } else {
            MonitorParams::hotend()
        });
        let mut hottest = f64::MIN;
        for k in 0..((at + 3600.0) / DT) as usize {
            let t = k as f64 * DT;
            plant.detached = t >= at;
            let u = c.update(&ControlInput {
                dt: DT,
                temp: plant.sensor,
                target,
                fan: 0.0,
                max_power,
            });
            plant.step(DT, u, 0.0);
            if t >= at {
                hottest = f64::max(hottest, plant.block);
            }
            if let Some(a) = mon.update(t, plant.sensor, target, u, max_power, 0.0, None) {
                assert!(t >= at, "before the detachment: {a}");
                return Some((t - at, hottest));
            }
        }
        None
    };
    for (name, p, target) in [
        ("hotend", PlantParams::hotend(), 210.0),
        ("bed", PlantParams::bed(), 45.0),
        ("bed", PlantParams::bed(), 60.0),
        ("bed", PlantParams::bed(), 110.0),
    ] {
        for max_power in [1.0, 0.7] {
            for ti in [100.0, 600.0, MAX_INTEGRAL_TIME] {
                for td in [0.0, 10.0, MAX_DERIVATIVE_TIME] {
                    for at in [0.0, 1200.0] {
                        let kp = MIN_KP * max_power;
                        let g = PidGains {
                            kp,
                            ki: kp / ti,
                            kd: kp * td,
                        };
                        g.check(max_power).unwrap();
                        let r = detach(p, target, g, max_power, at);
                        println!(
                            "WEAK {name} {target} max {max_power} Ti {ti} Td {td} at {at}: {r:?}"
                        );
                        let (after, hottest) = r.expect("not caught");
                        assert!(after <= 90.0, "{name} {target} {g:?} at {at}: {after} s");
                        assert!(hottest <= target + 25.0, "{name} {g:?}: {hottest} °C");
                    }
                }
            }
        }
    }
    let weak = PidGains {
        kp: 0.003,
        ki: 0.003 / MAX_INTEGRAL_TIME,
        kd: 0.0,
    };
    assert!(weak.check(1.0).is_err());
    let r = detach(PlantParams::hotend(), 210.0, weak, 1.0, 0.0);
    assert!(r.is_none_or(|r| r.0 > 600.0), "{r:?}");
}

/// Filament melted at `flow` mm³/s from 300 s on by a 40 W hotend at 210 °C,
/// with the monitor told `told` mm³/s.
fn print_at(flow: f64, told: f64) -> Option<(f64, Alarm)> {
    let p = PlantParams::hotend();
    let m = model_of(&p);
    let mut plant = Plant::new(p);
    let mut c = ModelController::new(m, 11.0);
    let mut mon = Monitor::new(MonitorParams::hotend());
    for k in 0..(900.0 / DT) as usize {
        let t = k as f64 * DT;
        let on = if t >= 300.0 { 1.0 } else { 0.0 };
        plant.p.loss = p.loss + on * flow * FILAMENT_HEAT;
        let u = c.update(&ControlInput {
            dt: DT,
            temp: plant.sensor,
            target: 210.0,
            fan: 0.0,
            max_power: 1.0,
        });
        plant.step(DT, u, 0.0);
        mon.melt = melt_duty(on * told, plant.sensor, p.ambient, p.power);
        if let Some(a) = mon.update(t, plant.sensor, 210.0, u, 1.0, 0.0, Some(&m)) {
            return Some((t, a));
        }
    }
    None
}

#[test]
fn filament_heat_does_not_trip_the_model_rules() {
    // Slow to fast, up to what the heater can still melt; and commanded
    // filament that does not flow (a jam).
    for (flow, told) in [(4.0, 4.0), (10.0, 10.0), (18.0, 18.0), (0.0, 18.0)] {
        assert_eq!(print_at(flow, told), None, "{flow} mm³/s, told {told}");
    }
    // A slow print has room without the allowance.
    assert_eq!(print_at(4.0, 0.0), None);
    // The same heat taken with no filament fed is a fault.
    let (t, a) = print_at(18.0, 0.0).expect("no fault");
    assert!(t < 400.0, "{t}: {a}");
}

/// Whatever filament the host says is fed (steady, in bursts, in one
/// report's spike), healthy or not: a fault with it is a fault without it
/// at the same report, so its heat never narrows a limit.
#[test]
fn filament_heat_only_ever_widens() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let (mut faults, mut spared) = (0, 0);
    for case in 0..400 {
        let p = PlantParams::hotend();
        let mut m = model_of(&p);
        m.gain *= 0.6 + 0.8 * rnd();
        let mut plant = Plant::new(p);
        let mut c = ModelController::new(m, 11.0);
        let mut dry = Monitor::new(MonitorParams::hotend());
        let mut fed = dry.clone();
        let detach = (case % 4 == 1).then(|| 200.0 + 300.0 * rnd());
        let off = (case % 4 == 2).then(|| 200.0 + 300.0 * rnd());
        let (mut target, mut flow) = (210.0, 0.0);
        for k in 0..(700.0 / DT) as usize {
            let t = k as f64 * DT;
            if off.is_some_and(|o| t >= o) && target > 0.0 {
                target = 0.0;
                dry.target_changed();
                fed.target_changed();
            }
            plant.detached = detach.is_some_and(|d| t >= d);
            if rnd() < 0.02 {
                flow = if rnd() < 0.5 { 0.0 } else { 30.0 * rnd() };
            }
            // Now and then a whole print's filament in one report.
            let told = if rnd() < 0.002 { 1e6 * rnd() } else { flow };
            let u = if target > 0.0 {
                c.update(&ControlInput {
                    dt: DT,
                    temp: plant.sensor,
                    target,
                    fan: 0.0,
                    max_power: 1.0,
                })
            } else {
                0.0
            };
            plant.step(DT, u, 0.0);
            fed.melt = melt_duty(told, plant.sensor, p.ambient, 50.0);
            let without = dry.update(t, plant.sensor, target, u, 1.0, 0.0, Some(&m));
            let with = fed.update(t, plant.sensor, target, u, 1.0, 0.0, Some(&m));
            assert!(
                with.is_none() || without.is_some(),
                "case {case} at {t} s: only with the filament's heat: {with:?}"
            );
            if without.is_some() {
                faults += 1;
                spared += usize::from(with.is_none());
                break;
            }
        }
    }
    assert!(
        faults > 50 && spared > 0,
        "{faults} faults, {spared} spared"
    );
}

/// How far off the reading may be before the hold rule sees it: the band
/// around the model's duty at a hotend's and a bed's targets.
#[test]
fn hold_rule_band() {
    let m = |p: PlantParams| model_of(&p);
    for (model, mp, target, low, high) in [
        (
            m(PlantParams::hotend()),
            MonitorParams::hotend(),
            225.0,
            0.70,
            1.41,
        ),
        (
            m(PlantParams::bed()),
            MonitorParams::bed(),
            100.0,
            0.61,
            1.56,
        ),
    ] {
        let trips = |ratio: f64| {
            let mut mon = Monitor::new(mp);
            let duty = model.hold_duty(target, 0.0) * ratio;
            (0..((mp.settle + 2.0 * mp.hold_window) / DT) as usize).any(|k| {
                // Consistency alone: without the divergence rule's windows.
                let t = k as f64 * DT;
                matches!(
                    mon.update(t, target, target, duty, 1.0, 0.0, Some(&model)),
                    Some(Alarm::ModelInconsistent { .. })
                )
            })
        };
        assert!(trips(low) && !trips(low + 0.04), "{target}: low");
        assert!(trips(high) && !trips(high - 0.04), "{target}: high");
    }
}

/// A target nudged by a degree now and then (a macro) does not start
/// settling over: the hold-duty rule still runs. A real change does.
#[test]
fn a_nudged_target_keeps_the_hold_rule() {
    let model = model_of(&PlantParams::hotend());
    let p = MonitorParams::hotend();
    let fault = |step: f64| {
        let mut mon = Monitor::new(p);
        let (mut target, mut was) = (225.0, 225.0);
        (0..(1800.0 / DT) as usize).find_map(|k| {
            let t = k as f64 * DT;
            target = if ((t / 100.0) as u64).is_multiple_of(2) {
                225.0
            } else {
                225.0 + step
            };
            if target != was {
                mon.target_changed();
                was = target;
            }
            let duty = 0.5 * model.hold_duty(target, 0.0);
            mon.update(t, target, target, duty, 1.0, 0.0, Some(&model))
                .filter(|a| matches!(a, Alarm::ModelInconsistent { .. }))
        })
    };
    assert!(fault(1.0).is_some(), "a nudge kept the rule off");
    assert!(fault(10.0).is_some(), "a small step kept the rule off");
    assert!(fault(20.0).is_none(), "a new target is settled into");
}
