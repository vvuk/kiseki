// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The model calibration on simulated heaters, with and without metal
//! around the block that soaks up heat, and a print with its result. Run
//! with `--nocapture` for the numbers quoted in docs/thermal.md.
#![allow(clippy::unwrap_used, clippy::panic)]

use kiseki_thermal::control::{ControlInput, Controller, ModelController};
use kiseki_thermal::model::{Sample, ThermalModel};
use kiseki_thermal::monitor::{Alarm, FILAMENT_HEAT, Monitor, MonitorParams, melt_duty};
use kiseki_thermal::plant::{Plant, PlantParams};
use kiseki_thermal::tune::{Drive, ModelTune, Tuned};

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

fn params(p: &PlantParams) -> MonitorParams {
    if p.capacity > 100.0 {
        MonitorParams::bed()
    } else {
        MonitorParams::hotend()
    }
}

struct Run {
    result: Result<Tuned, String>,
    seconds: f64,
    /// Highest reading and block temperature.
    max: f64,
    block: f64,
}

/// Calibrate `p` at `target` from a reading of `start` taken for ambient;
/// `disturb(t, plant, fan)` changes the plant and gives the fan's effect.
fn calibrate_with(
    p: PlantParams,
    target: f64,
    fan: bool,
    start: f64,
    disturb: &dyn Fn(f64, &mut Plant, f64) -> f64,
) -> Run {
    calibrate_reading(p, target, fan, start, disturb, &|_| 1.0)
}

/// As [`calibrate_with`], with a sensor that reads `contact(t)` of its rise.
fn calibrate_reading(
    p: PlantParams,
    target: f64,
    fan: bool,
    start: f64,
    disturb: &dyn Fn(f64, &mut Plant, f64) -> f64,
    contact: &dyn Fn(f64) -> f64,
) -> Run {
    let mut plant = Plant::new(p);
    (plant.block, plant.sensor, plant.soak) = (start, start, start);
    let mut noise = Noise(7);
    let mut tune = ModelTune::new(target, start, 1.0, fan, params(&p));
    // As on the machine: the rules that need no target and no model.
    let mut mon = Monitor::new(params(&p));
    let mut d = Drive {
        duty: 0.0,
        fan: 0.0,
    };
    let (mut max, mut block) = (f64::MIN, f64::MIN);
    for k in 0..40_000 {
        let t = f64::from(k) * DT;
        let f = d.fan;
        let s = Sample {
            t,
            temp: p.ambient + contact(t) * (plant.sensor - p.ambient) + noise.next(0.1),
            u: d.duty,
            fan: f,
        };
        let alarm = mon.update(t, s.temp, 0.0, s.u, 1.0, f, None);
        let done = match (tune.update(s), alarm) {
            (Ok(next), None) => {
                d = next;
                tune.result()
            }
            (Err(e), _) => Some(Err(e)),
            (_, Some(a)) => Some(Err(a.to_string())),
        };
        if let Some(result) = done {
            return Run {
                result,
                seconds: t,
                max,
                block,
            };
        }
        let f = disturb(t, &mut plant, d.fan);
        plant.step(DT, d.duty, f);
        max = max.max(plant.sensor);
        block = block.max(plant.block);
    }
    panic!("the calibration does not end");
}

fn calibrate(p: PlantParams, target: f64) -> Run {
    calibrate_with(p, target, true, p.ambient, &|_, _, f| f)
}

/// The duty that really holds `t`, still air.
fn true_duty(p: &PlantParams, t: f64) -> f64 {
    let rise = t - p.ambient;
    rise * p.loss * (1.0 + p.loss_rise * rise) / p.power
}

/// A loss per °C that grows by 14 % (`rise` 0.002) or 18 % (0.003) from 150
/// to 235 °C.
fn radiating(loss_rise: f64) -> PlantParams {
    PlantParams {
        loss: 0.032 / (1.0 + 127.0 * loss_rise),
        loss_rise,
        ..PlantParams::fast_hotend()
    }
}

#[test]
fn calibration_recovers_the_heater_soak_or_not() {
    let fast = PlantParams::fast_hotend();
    let hot = PlantParams::hotend();
    let bed = PlantParams::bed();
    let lag = |p, sensor_tau| PlantParams { sensor_tau, ..p };
    // (name, plant, target, error of gain and time constant, of the fan
    // loss, minutes)
    for (name, p, target, off, fan_off, minutes) in [
        ("fast hotend", fast, 235.0, 0.05, 0.05, 16.0),
        ("fast hotend", fast, 250.0, 0.05, 0.05, 16.0),
        ("fast hotend", fast, 60.0, 0.07, 0.08, 16.0),
        (
            "fast hotend, 3 s lag",
            lag(fast, 3.0),
            235.0,
            0.08,
            0.05,
            17.0,
        ),
        (
            "fast hotend, 6 J/K soak",
            PlantParams {
                soak_capacity: 6.0,
                ..fast
            },
            235.0,
            0.08,
            0.08,
            24.0,
        ),
        ("40 W hotend", hot, 220.0, 0.05, 0.05, 10.0),
        (
            "40 W hotend, 15 s lag",
            lag(hot, 15.0),
            220.0,
            0.05,
            0.05,
            16.0,
        ),
        ("bed", bed, 60.0, 0.05, 0.05, 21.0),
        ("bed", bed, 100.0, 0.05, 0.05, 25.0),
        (
            "bed, 200 J/K soak",
            PlantParams {
                soak_capacity: 200.0,
                soak_conductance: 0.5,
                ..bed
            },
            100.0,
            0.1,
            0.1,
            43.0,
        ),
    ] {
        let r = calibrate(p, target);
        let m = r.result.unwrap().fit.model;
        println!(
            "{name} at {target}: {:.0} s, gain {:.0} ({:.0}), time-constant {:.0} ({:.0}), dead-time {:.2} ({}), fan-loss {:.2} ({}), overshoot {:.1}",
            r.seconds,
            m.gain,
            p.gain(),
            m.time_constant,
            p.time_constant(),
            m.dead_time,
            p.sensor_tau,
            m.fan_loss,
            p.fan_loss,
            r.max - target
        );
        assert!((m.gain / p.gain() - 1.0).abs() < off, "{name} gain");
        assert!(
            (m.time_constant / p.time_constant() - 1.0).abs() < off,
            "{name} time constant"
        );
        assert!((m.fan_loss - p.fan_loss).abs() < fan_off, "{name} fan");
        assert!(m.dead_time <= p.sensor_tau && m.dead_time >= 0.4 * p.sensor_tau);
        assert!(r.seconds < 60.0 * minutes, "{name} took {} s", r.seconds);
        assert!(r.max < target + 2.0 && r.block < target + 5.0, "{name}");
    }
}

/// One gain, from two temperatures, is within about 10 % at both where the
/// loss per °C grows with the temperature.
#[test]
fn one_gain_holds_at_two_temperatures() {
    for (rise, off) in [(0.002, 0.1), (0.003, 0.13)] {
        let p = radiating(rise);
        for target in [225.0, 250.0] {
            let m = calibrate(p, target).result.unwrap().fit.model;
            for t in [150.0, target] {
                let r = m.hold_duty(t, 0.0) / true_duty(&p, t);
                println!("rise {rise}, calibrated at {target}: {r:.3} of the duty at {t} °C");
                assert!((r - 1.0).abs() < off, "{r}");
            }
        }
    }
}

struct Printed {
    alarm: Option<(f64, Alarm)>,
    warning: Option<(f64, Alarm)>,
    /// Lowest and highest reading less the target, 60 s after each target.
    off: (f64, f64),
    /// Hottest the block got.
    block: f64,
}

/// Run `p` with model `m` for `secs`: `plan(t)` gives target, fan and flow
/// in mm³/s; `sensor(t, reading)` what the host is told.
fn drive(
    p: PlantParams,
    m: ThermalModel,
    secs: f64,
    plan: &dyn Fn(f64) -> (f64, f64, f64),
    sensor: &dyn Fn(f64, &mut Plant) -> f64,
) -> Printed {
    let mut plant = Plant::new(p);
    let mut noise = Noise(9);
    let mut mon = Monitor::new(params(&p));
    let mut c = ModelController::new(m, (m.time_constant / 20.0).max(3.0 * m.dead_time));
    let (mut last, mut since) = (0.0, 0.0);
    let mut out = Printed {
        alarm: None,
        warning: None,
        off: (0.0, 0.0),
        block: f64::MIN,
    };
    for k in 0..(secs / DT) as usize {
        let t = k as f64 * DT;
        let (target, fan, flow) = plan(t);
        if target != last {
            mon.target_changed();
            (last, since) = (target, t);
        }
        let temp = sensor(t, &mut plant) + noise.next(0.1);
        let u = c.update(&ControlInput {
            dt: DT,
            temp,
            target,
            fan,
            max_power: 1.0,
        });
        // The filament's heat, on top of the loss.
        let rise = plant.block - p.ambient;
        let melt = flow * FILAMENT_HEAT * rise * DT / p.capacity;
        plant.block -= melt;
        plant.step(DT, u, fan);
        out.block = out.block.max(plant.block);
        if t - since > 100.0 {
            out.off.0 = out.off.0.min(temp - target);
            out.off.1 = out.off.1.max(temp - target);
        }
        mon.melt = melt_duty(flow, temp, m.ambient, p.power);
        out.alarm = mon
            .update(t, temp, target, u, 1.0, fan, Some(&m))
            .map(|a| (t, a));
        if let Some(a) = mon.warning.take() {
            out.warning.get_or_insert((t, a));
        }
        if out.alarm.is_some() {
            break;
        }
    }
    out
}

fn healthy(_: f64, p: &mut Plant) -> f64 {
    p.sensor
}

/// Preheat at 150 °C with the fan off, 235 °C, then the part fan and
/// filament, up and down again: with the heater's own calibration no
/// warning and no fault, on hotends that soak up heat or not.
#[test]
fn a_print_on_its_own_calibration_is_quiet() {
    let fast = PlantParams::fast_hotend();
    for p in [
        fast,
        PlantParams {
            soak_capacity: 0.0,
            ..fast
        },
        PlantParams {
            soak_capacity: 6.0,
            ..fast
        },
        PlantParams {
            sensor_tau: 3.0,
            ..fast
        },
        radiating(0.002),
        radiating(0.003),
        PlantParams::hotend(),
    ] {
        let m = calibrate(p, 235.0).result.unwrap().fit.model;
        for flow in [5.0, 10.0] {
            let r = drive(
                p,
                m,
                3600.0,
                &|t| match t {
                    _ if t < 420.0 => (150.0, 0.0, 0.0),
                    _ if t < 540.0 => (235.0, 0.0, 0.0),
                    _ if t < 1800.0 => (235.0, 0.69, flow),
                    // A step down, the fan still on, and up again.
                    _ if t < 2400.0 => (150.0, 0.69, 0.0),
                    _ => (250.0, 0.0, 0.0),
                },
                &healthy,
            );
            println!("{flow} mm³/s: {:.1}..{:.1} °C off", r.off.0, r.off.1);
            assert!(r.alarm.is_none(), "{p:?} {flow}: {:?}", r.alarm);
            assert!(r.warning.is_none(), "{p:?} {flow}: {:?}", r.warning);
            assert!(r.off.0 > -7.0 && r.off.1 < 4.0, "{:?}", r.off);
        }
    }
}

/// A bed that soaks up heat, up and down.
#[test]
fn a_soaking_bed_is_quiet() {
    let p = PlantParams {
        soak_capacity: 200.0,
        soak_conductance: 0.5,
        ..PlantParams::bed()
    };
    let m = calibrate(p, 100.0).result.unwrap().fit.model;
    let plan = |t: f64| match t {
        _ if t < 3000.0 => (100.0, 0.0, 0.0),
        _ if t < 6000.0 => (60.0, 0.0, 0.0),
        _ => (110.0, 0.0, 0.0),
    };
    let r = drive(p, m, 9000.0, &plan, &healthy);
    assert!(r.alarm.is_none() && r.warning.is_none(), "{:?}", r.alarm);
}

/// Settling hides no lost sensor and no lost heater, whenever it happens,
/// and a sensor that reads low is found when settling is over.
#[test]
fn settling_does_not_hide_a_failure() {
    let p = PlantParams::fast_hotend();
    let m = calibrate(p, 235.0).result.unwrap().fit.model;
    let hold = |_: f64| (235.0, 0.0, 0.0);
    for at in (60..420).step_by(15) {
        let at = f64::from(at);
        let lost = |t: f64, p: &mut Plant| {
            if t >= at {
                // In air a thermistor cools slowly.
                p.detached = true;
                p.p.sensor_tau = 15.0;
            }
            p.sensor
        };
        let (t, a) = drive(p, m, at + 300.0, &hold, &lost).alarm.unwrap();
        assert!(t >= at && t - at < 15.0, "detached at {at}, {t}: {a}");
        let cold = |t: f64, p: &mut Plant| {
            if t >= at {
                p.p.power = 0.0;
            }
            p.sensor
        };
        let (t, a) = drive(p, m, at + 300.0, &hold, &cold).alarm.unwrap();
        assert!(t >= at && t - at < 60.0, "no heat at {at}, {t}: {a}");
    }
    // Low from the start, and from the middle of a print.
    for (from, by) in [(0.0, 420.0), (1200.0, 1200.0 + 130.0)] {
        let low = |t: f64, p: &mut Plant| {
            let f = if t >= from { 0.6 } else { 1.0 };
            p.p.ambient + f * (p.sensor - p.p.ambient)
        };
        let (t, a) = drive(p, m, 2400.0, &hold, &low).alarm.unwrap();
        println!("reads 40 % low from {from} s: {t} s, {a}");
        assert!(t >= from && t < by, "{t}: {a}");
    }
}

fn refused(r: Run) -> String {
    match r.result {
        Ok(t) => panic!("accepted: {t:?}"),
        Err(e) => {
            println!("{:.0} s, block {:.0} °C: {e}", r.seconds, r.block);
            e
        }
    }
}

/// What is not a steady, plausible run is an error, or says so.
#[test]
fn a_run_that_makes_no_sense_is_refused() {
    let p = PlantParams::fast_hotend();
    let amb = p.ambient;
    // The fan never ran.
    let t = calibrate_with(p, 235.0, true, amb, &|_, _, _| 0.0);
    let t = t.result.unwrap();
    assert_eq!(t.fit.model.fan_loss, 0.0);
    assert!(t.notes.iter().any(|n| n.contains("the fan made no")));
    // The part fan ran from the start, and stops for the fan's hold.
    let e = refused(calibrate_with(p, 235.0, true, amb, &|_, _, f| 1.0 - f));
    assert!(e.contains("less duty with the fan at full"), "{e}");
    // A draught that comes and goes.
    let e = refused(calibrate_with(p, 235.0, false, amb, &|t, _, _| {
        if t % 80.0 < 40.0 { 0.0 } else { 0.5 }
    }));
    assert!(e.contains("a draught?"), "{e}");
    // The room is much colder than the reading at the start.
    let e = refused(calibrate_with(p, 100.0, false, 50.0, &|_, _, _| 0.0));
    assert!(e.contains("still warm at the start"), "{e}");
    // The sensor comes off in a hold.
    for at in [100.0, 300.0, 600.0] {
        let r = calibrate_with(p, 235.0, true, amb, &|t, p, f| {
            if t >= at {
                p.detached = true;
                p.p.sensor_tau = 15.0;
            }
            f
        });
        println!("detached at {at}: ended after {:.1} s", r.seconds - at);
        assert!(r.seconds - at < 10.0 && r.block < 260.0, "{}", r.block);
        let e = refused(r);
        assert!(e.contains("fell") || e.contains("rose"), "{e}");
    }
    // Too weak to hold the target with the fan.
    let weak = PlantParams { power: 12.0, ..p };
    let e = refused(calibrate(weak, 235.0));
    assert!(e.contains("too little power"), "{e}");
}

/// The fraction of the rise a sensor working loose from `from` over `over`
/// seconds still reads, down to `to`.
fn loosening(t: f64, from: f64, over: f64, to: f64) -> f64 {
    1.0 - (1.0 - to) * ((t - from) / over).clamp(0.0, 1.0)
}

/// A sensor that works loose slowly while the heater settles: the reading
/// stays at the target, but the heat the model misses grows.
#[test]
fn settling_does_not_hide_a_sensor_working_loose() {
    let fast = PlantParams::fast_hotend();
    // (heater, what the sensor ends at, from, hottest block)
    for (p, to, from, most) in [
        (PlantParams::hotend(), 0.6, 60.0, 345.0),
        (PlantParams::hotend(), 0.5, 200.0, 265.0),
        (fast, 0.4, 60.0, 320.0),
        (fast, 0.3, 60.0, 295.0),
    ] {
        let m = calibrate(p, 235.0).result.unwrap().fit.model;
        let loose = |t: f64, plant: &mut Plant| {
            let q = loosening(t, from, 240.0, to);
            plant.p.ambient + q * (plant.sensor - plant.p.ambient)
        };
        let r = drive(p, m, 1800.0, &|_| (235.0, 0.0, 0.0), &loose);
        println!("to {to} from {from} s: block {:.0}, {:?}", r.block, r.alarm);
        assert!(r.alarm.is_some(), "no fault");
        assert!(r.block < most, "block {:.0}", r.block);
    }
}

/// Nor does a target that moves by a few degrees again and again.
#[test]
fn a_moving_target_does_not_hide_a_sensor_working_loose() {
    for (p, most) in [
        (PlantParams::hotend(), 400.0),
        (PlantParams::fast_hotend(), 380.0),
    ] {
        let m = calibrate(p, 235.0).result.unwrap().fit.model;
        for from in [40.0, 190.0, 340.0] {
            let loose = |t: f64, plant: &mut Plant| {
                let q = loosening(t, from, 600.0, 0.5);
                plant.p.ambient + q * (plant.sensor - plant.p.ambient)
            };
            let plan = |t: f64| {
                let up = (t / 100.0) as u64 % 2 == 1;
                (if up { 241.0 } else { 235.0 }, 0.0, 0.0)
            };
            let r = drive(p, m, 2400.0, &plan, &loose);
            println!("from {from} s: block {:.0}, {:?}", r.block, r.alarm);
            assert!(r.alarm.is_some(), "from {from}: no fault");
            assert!(r.block < most, "from {from}: block {:.0}", r.block);
        }
    }
}

/// A temperature per layer, a few degrees apart, on a healthy heater.
#[test]
fn small_target_steps_are_quiet() {
    let p = PlantParams {
        soak_capacity: 6.0,
        ..PlantParams::fast_hotend()
    };
    let m = calibrate(p, 215.0).result.unwrap().fit.model;
    for d in [-15.0, -10.0, -5.0, 5.0, 10.0, 15.0] {
        for start in [60.0, 150.0, 400.0] {
            let plan = |t: f64| {
                let other = t >= start && (((t - start) / 47.0) as u64).is_multiple_of(2);
                (215.0 + if other { d } else { 0.0 }, 0.5, 6.0)
            };
            let r = drive(p, m, 1200.0, &plan, &healthy);
            assert!(r.alarm.is_none(), "{d} from {start} s: {:?}", r.alarm);
        }
    }
}

/// A target lowered soon after it was reached: the reading falls, and that
/// is no fault.
#[test]
fn a_step_down_while_settling_is_quiet() {
    let p = PlantParams {
        soak_capacity: 6.0,
        ..PlantParams::fast_hotend()
    };
    let mut m = calibrate(p, 215.0).result.unwrap().fit.model;
    m.gain *= 1.07;
    m.time_constant *= 1.07;
    for k in 0..30 {
        let at = 30.0 + 2.0 * f64::from(k);
        let plan = |t: f64| (if t < at { 215.0 } else { 195.0 }, 0.0, 0.0);
        let r = drive(p, m, at + 300.0, &plan, &healthy);
        assert!(r.alarm.is_none(), "step at {at}: {:?}", r.alarm);
    }
}

/// The same during a calibration, where no rule uses a model: the duty of a
/// hold rises. Whenever it starts, the block stays below `most`.
#[test]
fn a_sensor_working_loose_ends_the_calibration() {
    let fast = PlantParams::fast_hotend();
    for (p, target, to, over, most) in [
        (fast, 235.0, 0.4, 240.0, 380.0),
        (fast, 235.0, 0.6, 240.0, 330.0),
        (fast, 285.0, 0.4, 240.0, 460.0),
        (PlantParams::hotend(), 235.0, 0.6, 240.0, 335.0),
    ] {
        let mut worst: f64 = 0.0;
        for k in 0..40 {
            let from = 1.0 + 18.0 * f64::from(k);
            worst = worst.max(loose_run(p, target, to, from, over).block);
        }
        println!("to {to} at {target}: hottest block {worst:.0}");
        assert!(worst < most, "to {to} at {target}: {worst:.0}");
    }
}

fn loose_run(p: PlantParams, target: f64, to: f64, from: f64, over: f64) -> Run {
    calibrate_reading(p, target, true, p.ambient, &|_, _, f| f, &|t| {
        loosening(t, from, over, to)
    })
}

/// And around the climb to the target, where the loss can be over before the
/// hold there takes its first duty: faster ramps, starts in fine steps.
#[test]
fn a_sensor_working_loose_in_the_climb_to_the_target_ends_the_calibration() {
    let fast = PlantParams::fast_hotend();
    for (p, target, to, most) in [
        (fast, 235.0, 0.4, 380.0),
        (fast, 285.0, 0.5, 460.0),
        (PlantParams::hotend(), 235.0, 0.5, 335.0),
    ] {
        let healthy = calibrate(p, target).seconds;
        let mut worst = (0.0_f64, 0.0, 0.0);
        for over in [30.0, 60.0, 90.0, 120.0, 240.0] {
            let mut from = 0.4 * healthy;
            while from < healthy {
                let block = loose_run(p, target, to, from, over).block;
                if block > worst.0 {
                    worst = (block, from, over);
                }
                from += 6.0;
            }
        }
        println!("to {to} at {target}: hottest block, from, over: {worst:.0?}");
        assert!(worst.0 < most, "to {to} at {target}: {worst:.0?}");
    }
}

/// Metal that soaks up heat slowly: the holds go on until what is left of it
/// is small, or the result says that it is not.
#[test]
fn a_slow_soak_is_not_taken_for_loss() {
    let fast = PlantParams::fast_hotend();
    let bed = PlantParams::bed();
    for (p, target, soak, tau) in [
        (fast, 235.0, 6.0, 240.0),
        (fast, 235.0, 6.0, 480.0),
        (fast, 235.0, 6.0, 900.0),
        (bed, 100.0, 400.0, 900.0),
    ] {
        let p = PlantParams {
            soak_capacity: soak,
            soak_conductance: soak / tau,
            ..p
        };
        let r = calibrate(p, target);
        let t = r.result.unwrap();
        let off = t.fit.model.gain / p.gain() - 1.0;
        println!(
            "tau {tau}: {:.0} s, gain {off:+.3}, {:?}",
            r.seconds, t.notes
        );
        assert!(off.abs() < 0.13, "tau {tau}: {off}");
    }
}

/// A strong fan on a slow sensor: the fan comes on gently enough.
#[test]
fn a_strong_fan_does_not_look_like_a_lost_sensor() {
    let (mut n, mut refused) = (0, Vec::new());
    for lag in [2.0, 5.0, 8.0] {
        for fan_loss in [1.0, 2.0] {
            for loss in [0.03, 0.05] {
                for capacity in [5.0, 10.0] {
                    let p = PlantParams {
                        sensor_tau: lag,
                        fan_loss,
                        loss,
                        capacity,
                        power: 60.0,
                        soak_capacity: 3.0,
                        ..PlantParams::fast_hotend()
                    };
                    n += 1;
                    if let Err(e) = calibrate(p, 250.0).result {
                        refused.push((lag, fan_loss, loss, capacity, e));
                    }
                }
            }
        }
    }
    assert!(refused.is_empty(), "{} of {n}: {refused:#?}", refused.len());
}

/// A start too warm to be the room is saved with a note.
#[test]
fn a_warm_start_is_said() {
    let p = PlantParams::fast_hotend();
    let r = calibrate_with(p, 235.0, true, 43.0, &|_, _, f| f);
    let t = r.result.unwrap();
    assert!(
        t.notes.iter().any(|n| n.contains("bed off")),
        "{:?}",
        t.notes
    );
}

/// What a healthy print does while the heater still settles at its target
/// is no fault: the part fan coming on and changing, filament starting, a
/// second target, air warmed by the bed, the nozzle near the bed.
#[test]
fn healthy_events_while_settling_are_quiet() {
    let fast = PlantParams::fast_hotend();
    for p in [
        fast,
        PlantParams {
            soak_capacity: 6.0,
            ..fast
        },
        PlantParams::hotend(),
    ] {
        let m = calibrate(p, 235.0).result.unwrap().fit.model;
        // Seconds after the start, the target reached within a minute.
        for at in [40.0, 60.0, 90.0, 150.0, 250.0] {
            for event in 0..7 {
                let plan = |t: f64| {
                    let on = t >= at;
                    match event {
                        0 => (235.0, if on { 1.0 } else { 0.0 }, 0.0),
                        1 => (235.0, if on && t % 20.0 < 10.0 { 0.8 } else { 0.3 }, 0.0),
                        2 => (235.0, 0.0, if on { 10.0 } else { 0.0 }),
                        3 => (if on { 260.0 } else { 235.0 }, 0.0, 0.0),
                        4 => (if on { 210.0 } else { 235.0 }, 0.69, 5.0),
                        _ => (235.0, 0.0, 0.0),
                    }
                };
                let around = |t: f64, plant: &mut Plant| {
                    let ramp = ((t - at) / 120.0).clamp(0.0, 1.0);
                    match event {
                        // The bed warms the air.
                        5 => plant.p.ambient = p.ambient + 30.0 * ramp,
                        // The nozzle comes down to the bed: less loss.
                        6 if t >= at => plant.p.loss = 0.8 * p.loss,
                        _ => {}
                    }
                    plant.sensor
                };
                let r = drive(p, m, 900.0, &plan, &around);
                assert!(
                    r.alarm.is_none(),
                    "{p:?} event {event} at {at}: {:?}",
                    r.alarm
                );
            }
        }
    }
}
