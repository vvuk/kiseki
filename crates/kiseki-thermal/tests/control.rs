// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Controllers, identification and monitor on the simulated plant (pure
//! maths, 4 Hz control as on the device report rate). Run with
//! `--nocapture` for the numbers quoted in docs/thermal.md.
#![allow(clippy::unwrap_used, clippy::panic)]

use kiseki_thermal::control::{BangBang, ControlInput, Controller, ModelController};
use kiseki_thermal::model::{Sample, ThermalModel, fit};
use kiseki_thermal::monitor::{Alarm, Monitor, MonitorParams};
use kiseki_thermal::pid::{Pid, PidGains, RelayResult, RelayTune};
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

struct Run {
    /// (time, sensor temperature) per step.
    trace: Vec<(f64, f64)>,
}

impl Run {
    fn overshoot(&self, target: f64) -> f64 {
        self.trace
            .iter()
            .map(|p| p.1 - target)
            .fold(f64::MIN, f64::max)
    }
    /// First time within `band` of the target and staying there.
    fn settle(&self, target: f64, band: f64) -> Option<f64> {
        let mut t = None;
        for &(time, v) in &self.trace {
            if (v - target).abs() <= band {
                t.get_or_insert(time);
            } else {
                t = None;
            }
        }
        t
    }
    /// Peak-to-peak after `from` s.
    fn ripple(&self, from: f64) -> (f64, f64) {
        let v = self.trace.iter().filter(|p| p.0 >= from).map(|p| p.1);
        let lo = v.clone().fold(f64::MAX, f64::min);
        let hi = v.fold(f64::MIN, f64::max);
        (lo, hi)
    }
}

/// Run `c` on `p` for `secs` with target `target`; `fan(t)` gives the fan.
fn simulate(
    p: PlantParams,
    c: &mut dyn Controller,
    target: f64,
    secs: f64,
    fan: impl Fn(f64) -> f64,
) -> Run {
    let mut plant = Plant::new(p);
    let mut n = Noise(0x9E37_79B9_7F4A_7C15);
    let mut trace = Vec::new();
    let steps = (secs / DT) as usize;
    for k in 0..steps {
        let t = k as f64 * DT;
        let meas = plant.sensor + n.next(0.1);
        let f = fan(t);
        let u = c.update(&ControlInput {
            dt: DT,
            temp: meas,
            target,
            fan: f,
            max_power: 1.0,
        });
        plant.step(DT, u, f);
        trace.push((t, plant.sensor));
    }
    Run { trace }
}

fn true_model(p: PlantParams) -> ThermalModel {
    ThermalModel {
        gain: p.gain(),
        time_constant: p.time_constant(),
        dead_time: p.sensor_tau,
        fan_loss: p.fan_loss,
        ambient: p.ambient,
    }
}

#[test]
fn bang_bang_holds_its_band() {
    let p = PlantParams::hotend();
    let mut bb = BangBang::new(2.0);
    let r = simulate(p, &mut bb, 210.0, 400.0, |_| 0.0);
    let (lo, hi) = r.ripple(200.0);
    println!(
        "hotend bang-bang h=2: overshoot {:.1} °C, band after 200 s {lo:.1}..{hi:.1} °C",
        r.overshoot(210.0)
    );
    // Hysteresis plus the sensor-lag overshoot on both sides.
    assert!(lo > 200.0 && hi < 222.0, "{lo} {hi}");
}

#[test]
fn model_controller_beats_bang_bang_and_is_robust() {
    let p = PlantParams::hotend();
    let target = 210.0;
    let mut bb = BangBang::new(2.0);
    let rb = simulate(p, &mut bb, target, 400.0, |_| 0.0);
    let mut mc = ModelController::new(true_model(p), 10.0);
    let rm = simulate(p, &mut mc, target, 400.0, |_| 0.0);
    let (blo, bhi) = rb.ripple(200.0);
    let (mlo, mhi) = rm.ripple(200.0);
    println!(
        "hotend 210 °C: bang-bang overshoot {:.1}, ripple {:.1}; model overshoot {:.2}, ripple {:.2}, settle ±1 °C at {:.0} s",
        rb.overshoot(target),
        bhi - blo,
        rm.overshoot(target),
        mhi - mlo,
        rm.settle(target, 1.0).unwrap_or(f64::NAN)
    );
    assert!(rm.overshoot(target) < 2.0);
    assert!(mhi - mlo < 1.0);
    assert!(mhi - mlo < (bhi - blo) / 4.0);
    let settle = rm.settle(target, 1.0).unwrap();
    assert!(settle < 120.0, "{settle}");

    // ±30 % model mismatch in gain and time constant (dead time ±50 %).
    for (g, tau, dead) in [
        (1.3, 1.3, 1.5),
        (0.7, 0.7, 0.5),
        (1.3, 0.7, 1.0),
        (0.7, 1.3, 1.0),
    ] {
        let mut m = true_model(p);
        m.gain *= g;
        m.time_constant *= tau;
        m.dead_time *= dead;
        let mut mc = ModelController::new(m, 10.0);
        let r = simulate(p, &mut mc, target, 600.0, |_| 0.0);
        let (lo, hi) = r.ripple(400.0);
        println!(
            "  mismatch gain x{g} tau x{tau} dead x{dead}: overshoot {:.2} °C, settle ±1 °C at {:.0} s, after 400 s {lo:.2}..{hi:.2}",
            r.overshoot(target),
            r.settle(target, 1.0).unwrap_or(f64::NAN)
        );
        assert!(r.overshoot(target) < 6.0, "{g} {tau}");
        assert!(
            lo > target - 1.0 && hi < target + 1.0,
            "{g} {tau}: {lo} {hi}"
        );
    }
}

#[test]
fn part_fan_switching_on() {
    let p = PlantParams::hotend();
    let target = 210.0;
    let fan = |t: f64| if t >= 300.0 { 1.0 } else { 0.0 };
    let mut mc = ModelController::new(true_model(p), 10.0);
    let rm = simulate(p, &mut mc, target, 600.0, fan);
    let dip_m = rm
        .trace
        .iter()
        .filter(|x| x.0 >= 300.0)
        .map(|x| target - x.1)
        .fold(f64::MIN, f64::max);
    // Without the fan term in the model (integral only).
    let mut m = true_model(p);
    m.fan_loss = 0.0;
    let mut mc0 = ModelController::new(m, 10.0);
    let r0 = simulate(p, &mut mc0, target, 600.0, fan);
    let dip_0 = r0
        .trace
        .iter()
        .filter(|x| x.0 >= 300.0)
        .map(|x| target - x.1)
        .fold(f64::MIN, f64::max);
    let mut bb = BangBang::new(2.0);
    let rb = simulate(p, &mut bb, target, 600.0, fan);
    let (blo, _) = rb.ripple(320.0);
    let (lo, hi) = rm.ripple(400.0);
    println!(
        "part fan on at 300 s: model with fan term dips {dip_m:.2} °C, without {dip_0:.2} °C; bang-bang low {blo:.1}; model after 400 s {lo:.2}..{hi:.2}"
    );
    assert!(dip_m < 1.0, "{dip_m}");
    assert!(dip_0 < 6.0, "{dip_0}");
    assert!(lo > target - 1.0 && hi < target + 1.0);
}

#[test]
fn bed_model_controller() {
    let p = PlantParams::bed();
    let mut mc = ModelController::new(true_model(p), 30.0);
    let r = simulate(p, &mut mc, 60.0, 900.0, |_| 0.0);
    let mut bb = BangBang::new(1.0);
    let rb = simulate(p, &mut bb, 60.0, 900.0, |_| 0.0);
    println!(
        "bed 60 °C: model overshoot {:.2}, settle ±0.5 at {:.0} s; bang-bang overshoot {:.2}",
        r.overshoot(60.0),
        r.settle(60.0, 0.5).unwrap_or(f64::NAN),
        rb.overshoot(60.0)
    );
    assert!(r.overshoot(60.0) < 1.0);
}

/// A calibration run as the machine performs it: heat at full power to
/// 60 % of the way, coast, then hold with bang-bang fan off, then fan on.
fn calibration(p: PlantParams, target: f64) -> (Vec<Sample>, f64) {
    let mut plant = Plant::new(p);
    let mut n = Noise(7);
    let amb = plant.sensor;
    let level = amb + 0.6 * (target - amb);
    let mut s = Vec::new();
    let mut t: f64 = 0.0;
    let mut phase = 0;
    let mut phase_t: f64 = 0.0;
    let mut heat_time: f64 = 0.0;
    let mut bb = BangBang::new(1.0);
    loop {
        let meas = plant.sensor + n.next(0.1);
        let (u, f) = match phase {
            0 => {
                if meas >= level {
                    phase = 1;
                    heat_time = t;
                    phase_t = t;
                }
                (1.0, 0.0)
            }
            1 => {
                if t - phase_t >= heat_time * 0.5 {
                    phase = 2;
                    phase_t = t;
                }
                (0.0, 0.0)
            }
            2 | 3 => {
                let f = if phase == 3 { 1.0 } else { 0.0 };
                if t - phase_t >= heat_time.max(60.0) {
                    phase += 1;
                    phase_t = t;
                }
                let u = bb.update(&ControlInput {
                    dt: DT,
                    temp: meas,
                    target: level,
                    fan: f,
                    max_power: 1.0,
                });
                (u, f)
            }
            _ => break,
        };
        s.push(Sample {
            t,
            temp: meas,
            u,
            fan: f,
        });
        plant.step(DT, u, f);
        t += DT;
    }
    (s, amb)
}

#[test]
fn identification_recovers_the_plant() {
    for (p, target, name) in [
        (PlantParams::hotend(), 220.0, "hotend"),
        (PlantParams::bed(), 70.0, "bed"),
    ] {
        let (s, amb) = calibration(p, target);
        let f = fit(&s, amb, 10.0).unwrap();
        let m = f.model;
        println!(
            "{name} fit ({:.0} s of data): gain {:.0} (true {:.0}), tau {:.0} s (true {:.0}), dead {:.2} s (sensor lag {:.1}), fan-loss {:.2} (true {:.2}), rms {:.3} °C/s",
            s.last().unwrap().t,
            m.gain,
            p.gain(),
            m.time_constant,
            p.time_constant(),
            m.dead_time,
            p.sensor_tau,
            m.fan_loss,
            p.fan_loss,
            f.rms
        );
        assert!((m.gain / p.gain() - 1.0).abs() < 0.15, "{name} gain");
        assert!(
            (m.time_constant / p.time_constant() - 1.0).abs() < 0.2,
            "{name} tau"
        );
        assert!(m.dead_time <= 2.0 * p.sensor_tau + 0.5);
        // And the fitted model controls well.
        let mut mc = ModelController::new(m, if name == "bed" { 30.0 } else { 10.0 });
        let r = simulate(p, &mut mc, target, 900.0, |_| 0.0);
        println!(
            "  {name} with the fitted model: overshoot {:.2} °C",
            r.overshoot(target)
        );
        assert!(r.overshoot(target) < 3.0);
    }
}

#[test]
fn monitor_catches_runaway_and_stuck_heater() {
    let p = PlantParams::hotend();
    let model = true_model(p);
    // Detached sensor during heat-up at full power.
    let mut plant = Plant::new(p);
    plant.detached = true;
    let mut mon = Monitor::new(MonitorParams::hotend());
    let mut found = None;
    for k in 0..400 {
        let t = k as f64 * DT;
        plant.step(DT, 1.0, 0.0);
        if let Some(a) = mon.update(t, plant.sensor, 210.0, 1.0, 1.0, 0.0, Some(&model)) {
            found = Some((t, a));
            break;
        }
    }
    let (t, a) = found.unwrap();
    println!("detached sensor: {a} at {t:.1} s");
    assert!(t <= 21.0);
    assert!(matches!(
        a,
        Alarm::NotHeating { .. } | Alarm::ModelDivergence { .. }
    ));
    // Heater stuck on while commanded off.
    let mut plant = Plant::new(p);
    let mut mon = Monitor::new(MonitorParams::hotend());
    let mut found = None;
    for k in 0..800 {
        let t = k as f64 * DT;
        plant.step(DT, 1.0, 0.0);
        if let Some(a) = mon.update(t, plant.sensor, 0.0, 0.0, 1.0, 0.0, None) {
            found = Some((t, a, plant.sensor));
            break;
        }
    }
    let (t, a, temp) = found.unwrap();
    println!("stuck-on heater: {a} at {t:.1} s, {temp:.0} °C");
    assert!(matches!(a, Alarm::StuckOn { .. }));
    assert!(t <= 30.0);
    // A healthy heat-up and hold raises nothing (true and ±15 % model: a
    // calibrated model; beyond ±20 % the consistency rule asks for a
    // recalibration).
    for g in [1.0, 1.15, 0.87] {
        let mut m = model;
        m.gain *= g;
        let mut plant = Plant::new(p);
        let mut mon = Monitor::new(MonitorParams::hotend());
        let mut mc = ModelController::new(m, 10.0);
        for k in 0..2400 {
            let t = k as f64 * DT;
            let f = if t > 300.0 { 1.0 } else { 0.0 };
            let u = mc.update(&ControlInput {
                dt: DT,
                temp: plant.sensor,
                target: 210.0,
                fan: f,
                max_power: 1.0,
            });
            plant.step(DT, u, f);
            assert_eq!(
                mon.update(t, plant.sensor, 210.0, u, 1.0, f, Some(&m)),
                None,
                "{g} at {t}"
            );
        }
    }
}

/// An idle heater warmed from outside (a hot bed under the hotend, a
/// heated chamber) is not "stuck on" (ksk-mxbp): the rule looks for a rise
/// of `stuck_rise` within a sliding `stuck_grace` window, not a rise since
/// the minimum. Harsh case: the surroundings step from 22 to 60 °C at
/// once, so the idle block climbs with its own time constant (hotend
/// 3.4 °C per 20 s at first, bed 0.6 °C per 60 s); real passive warming
/// is slower. 30 min, sensor noise ±0.5 °C, with and without a model.
#[test]
fn monitor_ignores_an_idle_heater_warmed_from_outside() {
    for (name, p, mp) in [
        ("hotend", PlantParams::hotend(), MonitorParams::hotend()),
        ("bed", PlantParams::bed(), MonitorParams::bed()),
    ] {
        let model = true_model(p);
        for with_model in [false, true] {
            let mut plant = Plant::new(p);
            plant.p.ambient = 60.0;
            let mut mon = Monitor::new(mp);
            let mut noise = Noise(0x5eed_1234);
            for k in 0..(1800.0 / DT) as usize {
                let t = k as f64 * DT;
                plant.step(DT, 0.0, 0.0);
                let r = plant.sensor + noise.next(0.5);
                let m = with_model.then_some(&model);
                assert_eq!(
                    mon.update(t, r, 0.0, 0.0, 1.0, 0.0, m),
                    None,
                    "{name} (model {with_model}) at {t} s, {r:.1} °C"
                );
            }
            println!(
                "{name} warmed from outside: {:.1} °C after 30 min, no alarm",
                plant.sensor
            );
            assert!(plant.sensor > 50.0, "{name}: {}", plant.sensor);
        }
    }
}

/// The stuck-on rule's reach with the defaults: a steady climb with duty 0
/// faults when it is faster than `stuck_rise` / `stuck_grace` (hotend
/// 0.5 °C/s, bed 10 °C/min) and not when it is clearly slower; the time to
/// the fault is at most twice the grace. The rate rule alone: the climb
/// starts at 30 °C with no target, and the passive ceiling is lifted out of
/// the way (above it a slower climb faults too, `tests/stuck_on.rs`).
#[test]
fn monitor_stuck_rule_rate_threshold() {
    for (name, mp) in [
        ("hotend", MonitorParams::hotend()),
        ("bed", MonitorParams::bed()),
    ] {
        let mp = MonitorParams {
            passive_ceiling: f64::INFINITY,
            ..mp
        };
        let limit = mp.stuck_rise / mp.stuck_grace;
        for (factor, faults) in [(1.1, true), (2.0, true), (10.0, true), (0.8, false)] {
            let rate = limit * factor;
            let mut mon = Monitor::new(mp);
            let mut found = None;
            for k in 0..(20.0 * mp.stuck_grace / DT) as usize {
                let t = k as f64 * DT;
                if mon
                    .update(t, 30.0 + rate * t, 0.0, 0.0, 1.0, 0.0, None)
                    .is_some()
                {
                    found = Some(t);
                    break;
                }
            }
            println!("{name}: climb {rate:.3} °C/s -> {found:?}");
            assert_eq!(found.is_some(), faults, "{name} at {rate} °C/s");
            if let Some(t) = found {
                assert!(t <= 2.0 * mp.stuck_grace + DT, "{name}: {t}");
            }
        }
    }
}

#[test]
fn identification_exact_on_a_first_order_plant() {
    let mut p = PlantParams::hotend();
    p.sensor_tau = 0.05;
    let (s, amb) = calibration(p, 220.0);
    let m = fit(&s, amb, 10.0).unwrap().model;
    println!(
        "first-order plant fit: gain {:.0} (true {:.0}), tau {:.0} (true {:.0}), fan {:.2}",
        m.gain,
        p.gain(),
        m.time_constant,
        p.time_constant(),
        m.fan_loss
    );
}

/// The PID calibration on a plant, from `start` °C.
fn relay(p: PlantParams, target: f64, max_power: f64, start: f64) -> RelayResult {
    let seed = 0x9E37_79B9_7F4A_7C15;
    noisy_relay(p, target, max_power, start, 0.1, seed).unwrap()
}

/// The same with sensor noise of ± `noise` °C.
fn noisy_relay(
    p: PlantParams,
    target: f64,
    max_power: f64,
    start: f64,
    noise: f64,
    seed: u64,
) -> Result<RelayResult, String> {
    let mut plant = Plant::new(p);
    (plant.block, plant.sensor) = (start, start);
    let mut n = Noise(seed);
    let mut tune = RelayTune::new(target, max_power);
    for k in 0..40_000 {
        let u = tune.update(f64::from(k) * DT, plant.sensor + n.next(noise));
        if let Some(r) = tune.result() {
            return r;
        }
        plant.step(DT, u, 0.0);
    }
    panic!("no result at {target} °C");
}

/// The calibration's gains on hotends and beds, a lagging sensor included:
/// Tyreus-Luyben hardly overshoots, Ziegler-Nichols more, and both hold.
#[test]
fn pid_gains_from_the_relay_hold_without_overshoot() {
    let lagging = PlantParams {
        sensor_tau: 8.0,
        ..PlantParams::hotend()
    };
    for (name, p, target) in [
        ("hotend", PlantParams::hotend(), 210.0),
        ("hotend", PlantParams::hotend(), 280.0),
        ("lagging hotend", lagging, 210.0),
        ("bed", PlantParams::bed(), 60.0),
        ("bed", PlantParams::bed(), 110.0),
    ] {
        let m = relay(p, target, 1.0, p.ambient);
        let run = |g: PidGains| {
            let mut c = Pid::new(g);
            let r = simulate(p, &mut c, target, 1500.0, |t| {
                if t < 1200.0 { 0.0 } else { 1.0 }
            });
            let hold = r.trace.iter().filter(|p| (900.0..1200.0).contains(&p.0));
            let off = hold.map(|p| (p.1 - target).abs()).fold(0.0, f64::max);
            let dip = target - r.ripple(1200.0).0;
            (r.overshoot(target), off, dip)
        };
        let (tl, zn) = (run(m.tyreus_luyben()), run(m.ziegler_nichols()));
        println!(
            "{name} {target} °C, PID: period {:.1} s, swing {:.1} °C; overshoot, hold ±, fan dip: Tyreus-Luyben {:.2} {:.2} {:.2}, Ziegler-Nichols {:.2} {:.2} {:.2}",
            m.period, m.swing, tl.0, tl.1, tl.2, zn.0, zn.1, zn.2
        );
        assert!(tl.0 < 0.5 && tl.0 < zn.0, "{name} {target}: {tl:?} {zn:?}");
        assert!(tl.1 < 0.3 && zn.1 < 0.3, "{name} {target}: {tl:?} {zn:?}");
        assert!(tl.2 < 2.0, "{name} {target}: {tl:?}");
    }
}

/// The result depends neither on where the run starts (cold, above the
/// target) nor, as gains, on a power limit.
#[test]
fn relay_result_does_not_depend_on_start_or_power_limit() {
    let p = PlantParams::hotend();
    let kp = |power, start| relay(p, 210.0, power, start).tyreus_luyben().kp;
    let cold = kp(1.0, 22.0);
    for k in [kp(1.0, 240.0), kp(0.7, 22.0)] {
        assert!((k / cold - 1.0).abs() < 0.25, "{k} {cold}");
    }
}

#[test]
fn relay_gives_up_on_an_uneven_oscillation() {
    let mut tune = RelayTune::new(100.0, 1.0);
    // Ramps between 98 and 102 °C, in cycles of 20 and 40 s in turn.
    let mut t = 0.0;
    let r = (0..60).find_map(|k| {
        let half = if k % 4 < 2 { 40 } else { 80 };
        for step in 1..=half {
            let part = 4.0 * f64::from(step) / f64::from(half);
            t += DT;
            tune.update(
                t,
                if k % 2 == 0 {
                    98.0 + part
                } else {
                    102.0 - part
                },
            );
        }
        tune.result()
    });
    assert!(r.unwrap().unwrap_err().contains("even oscillation"));
}

/// The integral neither winds up on a long climb nor leaves 0..max_power,
/// a new target gives no derivative kick, and a NaN reading shows in
/// `healthy`.
#[test]
fn pid_integral_and_derivative() {
    let gains = PidGains {
        kp: 0.1,
        ki: 0.01,
        kd: 1.0,
    };
    let mut c = Pid::new(gains);
    let at = |temp, target| ControlInput {
        dt: DT,
        temp,
        target,
        fan: 0.0,
        max_power: 0.8,
    };
    for _ in 0..4000 {
        assert_eq!(c.update(&at(20.0, 200.0)), 0.8);
    }
    assert_eq!(c.update(&at(20.0, 20.0)), 0.0, "wound up");
    assert!((c.update(&at(20.0, 21.0)) - 0.1).abs() < 1e-9, "kick");
    c.update(&at(f64::NAN, 21.0));
    assert!(!c.healthy());
    c.reset();
    assert!(c.healthy());
}

/// Noise wider than the relay's band gives an error or the right gains,
/// never the noise's own period.
#[test]
fn relay_does_not_take_noise_for_the_oscillation() {
    let mut refused = 0;
    for (p, target) in [(PlantParams::hotend(), 210.0), (PlantParams::bed(), 60.0)] {
        let quiet = relay(p, target, 1.0, p.ambient);
        for noise in [0.2, 0.5, 0.7, 1.0, 1.5, 2.0, 3.0] {
            for seed in 1..=20 {
                match noisy_relay(p, target, 1.0, p.ambient, noise, seed * 7919) {
                    Ok(r) => assert!(
                        r.period > quiet.period / 2.5,
                        "{target} °C, noise {noise}, seed {seed}: {r:?} against {quiet:?}"
                    ),
                    Err(e) => {
                        assert!(noise > 0.3, "noise {noise}: {e}");
                        refused += 1;
                    }
                }
            }
        }
    }
    println!("noise: {refused} of 280 runs refused");
    assert!(refused > 0);
}

/// A heater that swings too widely for PID gets an error, not gains the
/// config refuses.
#[test]
fn relay_refuses_a_heater_too_sluggish_for_pid() {
    let p = PlantParams {
        power: 200.0,
        sensor_tau: 60.0,
        ..PlantParams::hotend()
    };
    let e = noisy_relay(p, 200.0, 1.0, p.ambient, 0.1, 7).unwrap_err();
    assert!(e.contains("use the model calibration"), "{e}");
}
