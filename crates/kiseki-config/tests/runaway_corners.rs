// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The runaway bounds (K-402) against simulated plants. The rate bound of
//! "not heating" and of the device rule is walked along its whole line:
//! every rise of the key's range in steps (0.25 °C to 4 °C, then 1 °C) at
//! the shortest window the config accepts for it, the host and the device
//! rule each, so a bound too loose anywhere along it fails. The other keys
//! sit at their strictest accepted values (narrowest band and shortest
//! hold time, the stuck-on pairs at 10 °C/min, the lowest ceiling and
//! jump). No rule may fire on a healthy heater (heat-up, hold, a part fan
//! switching on, cool-down: five plants, two targets each, bang-bang ±2,
//! ±10, model control and PID with both rules' gains) or on an idle one (an enclosure warming
//! 1 °C/min, a nozzle warmed 10 °C by the bed, a 35 °C room with the
//! nozzle warmed 10 or 15 °C by the bed), and the rules still fire on what
//! they are for.
//!
//! What this shows is that these scenarios do not fault, not that no
//! printer can: the plants are first-order with a first-order sensor lag,
//! the noise is ±0.1 °C uniform from one fixed seed, there is no ADC
//! quantisation (a 12-bit code on a 100k NTC above 250 °C is 0.5-1 °C),
//! the device's rate, jump and runaway rules are emulated in °C (the
//! device converts `device-rise` at the least sensitive point and `jump`
//! at the most sensitive one, so in °C it is never stricter than this),
//! and the surroundings have a few fixed shapes. 4 reports/s.
#![allow(clippy::unwrap_used, clippy::panic)]

use kiseki_config::thermal::{
    HOLD_HYSTERESIS_MARGIN, HOLD_LIVE_ABOVE, MODEL_MAX_S_PER_C, RUNAWAY_BOUNDS, STUCK_MAX_S_PER_C,
    heating_max_rise, heating_min_window,
};
use kiseki_thermal::control::{BangBang, ControlInput, Controller, ModelController};
use kiseki_thermal::model::ThermalModel;
use kiseki_thermal::monitor::{Alarm, Monitor, MonitorParams};
use kiseki_thermal::pid::{Pid, RelayResult, RelayTune};
use kiseki_thermal::plant::{Plant, PlantParams};

const DT: f64 = 0.25;

/// Ambient temperature over time, °C.
type Surroundings = Box<dyn Fn(f64) -> f64>;

fn bound(key: &str) -> (f64, f64) {
    let b = RUNAWAY_BOUNDS.iter().find(|b| b.0 == key).unwrap();
    (b.1, b.2)
}

struct Noise(u64);
impl Noise {
    fn next(&mut self, a: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * a
    }
}

/// Ender-like bed (kiseki-thermal tests/stuck_on.rs): equilibrium 117 °C.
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

/// A large, weak bed (tests/stuck_on.rs): equilibrium 126 °C, 10 s lag.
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

/// The default numbers.
fn defaults(bed: bool) -> Corner {
    let m = if bed {
        MonitorParams::bed()
    } else {
        MonitorParams::hotend()
    };
    Corner {
        heating: (m.heating_rise, m.heating_window),
        device: (2.0, m.heating_window * 1.5),
        hold: (m.hold_band, m.hold_time),
        stuck: (m.stuck_rise, m.stuck_grace),
        ceiling: m.passive_ceiling,
        jump: 20.0,
    }
}

/// A small, fast hotend: 50 W, 6 J/K (time constant 90 s, 8 °C/s from
/// cold), 1 s sensor lag.
fn small_hotend() -> PlantParams {
    PlantParams {
        power: 50.0,
        capacity: 6.0,
        loss: 0.067,
        fan_loss: 0.5,
        sensor_tau: 1.0,
        ambient: 22.0,
        ..PlantParams::bed()
    }
}

/// The device rules in °C: runaway window (duty >= 90 %), jump.
struct Device {
    window: f64,
    rise: f64,
    jump: f64,
    w: Option<(f64, f64)>,
    prev: Option<f64>,
}
impl Device {
    fn update(&mut self, t: f64, temp: f64, duty: f64) -> Option<String> {
        if let Some(p) = self.prev.replace(temp)
            && (temp - p).abs() > self.jump
        {
            return Some(format!("SensorJump {p:.2} -> {temp:.2}"));
        }
        if duty >= 0.9 {
            match self.w {
                None => self.w = Some((t, temp)),
                Some((t0, r)) => {
                    if temp >= r + self.rise {
                        self.w = Some((t, temp));
                    } else if t - t0 >= self.window {
                        return Some(format!("HeatingStalled at {temp:.2}"));
                    }
                }
            }
        } else {
            self.w = None;
        }
        None
    }
}

/// The runaway numbers of one run.
#[derive(Clone, Copy, Debug)]
struct Corner {
    heating: (f64, f64),
    device: (f64, f64),
    hold: (f64, f64),
    stuck: (f64, f64),
    ceiling: f64,
    jump: f64,
}

fn params(c: Corner, bed: bool) -> MonitorParams {
    let base = if bed {
        MonitorParams::bed()
    } else {
        MonitorParams::hotend()
    };
    MonitorParams {
        heating_rise: c.heating.0,
        heating_window: c.heating.1,
        hold_band: c.hold.0,
        hold_time: c.hold.1,
        stuck_rise: c.stuck.0,
        stuck_grace: c.stuck.1,
        passive_ceiling: c.ceiling,
        ..base
    }
}

/// The rate bound's line for the rise key `rk` with window key `wk`:
/// every rise of `rk`'s range in steps (0.25 °C up to 4 °C, then 1 °C,
/// and the range's end) with the shortest window accepted for it, as long
/// as that window is within `wk`'s range.
fn bound_line(bed: bool, rk: &str, wk: &str) -> Vec<(f64, f64)> {
    let (rise_lo, rise_hi) = bound(rk);
    let (win_lo, win_hi) = bound(wk);
    let mut rises = Vec::new();
    let mut r = rise_lo;
    while r <= rise_hi + 1e-9 {
        rises.push(r);
        r += if r < 4.0 { 0.25 } else { 1.0 };
    }
    rises.push(rise_hi.min(heating_max_rise(bed, win_hi)));
    let mut out: Vec<(f64, f64)> = rises
        .into_iter()
        .map(|r| (r, heating_min_window(bed, r).max(win_lo)))
        .filter(|&(_, w)| w <= win_hi + 1e-9)
        .collect();
    out.dedup();
    out
}

/// The strictest accepted values for a heater of the kind and bang-bang
/// hysteresis given: the narrowest band and shortest hold time, the
/// stuck-on pairs at 10 °C/min, the lowest ceiling and jump; the rates at
/// the defaults (the rate line is walked separately, [`rate_runs`]).
fn corners(bed: bool, hyst: f64) -> Vec<Corner> {
    let (band_lo, _) = bound("hold-band");
    let band = band_lo.max(hyst + HOLD_HYSTERESIS_MARGIN);
    let (time_lo, _) = bound("hold-time");
    let (srise_lo, srise_hi) = bound("stuck-rise");
    let (grace_lo, grace_hi) = bound("stuck-grace");
    let stuck = [
        (srise_lo, grace_lo),
        (srise_lo, srise_lo * STUCK_MAX_S_PER_C),
        (srise_hi, (srise_hi * STUCK_MAX_S_PER_C).min(grace_hi)),
    ];
    let d = defaults(bed);
    stuck
        .into_iter()
        .map(|stuck| Corner {
            hold: (band, time_lo),
            stuck,
            ceiling: bound("passive-ceiling").0,
            jump: bound("jump").0,
            ..d
        })
        .collect()
}

/// Every point of both rate lines, the other rule at its default, with
/// the strictest band, hold time, stuck-on pair (10 °C in 10 s), ceiling
/// and jump.
fn rate_runs(bed: bool, hyst: f64) -> Vec<Corner> {
    let base = corners(bed, hyst)[0];
    let mut out: Vec<Corner> = bound_line(bed, "heating-rise", "heating-window")
        .into_iter()
        .map(|heating| Corner { heating, ..base })
        .collect();
    out.extend(
        bound_line(bed, "device-rise", "device-window")
            .into_iter()
            .map(|device| Corner { device, ..base }),
    );
    out
}

/// The PID calibration of a plant at `target`.
fn relay(p: PlantParams, target: f64) -> RelayResult {
    let mut plant = Plant::new(p);
    let mut n = Noise(0x9e37_79b9_7f4a_7c15);
    let mut tune = RelayTune::new(target, 1.0);
    for k in 0..(4.0 * 3600.0 / DT) as usize {
        let u = tune.update(k as f64 * DT, plant.sensor + n.next(0.1));
        if let Some(r) = tune.result() {
            return r.unwrap();
        }
        plant.step(DT, u, 0.0);
    }
    panic!("no result at {target} °C");
}

/// A healthy heater: heat from cold to `target`, hold 15 min, the part fan
/// on at full after 5 min of hold, target 0 and cool for 20 min.
fn healthy(
    p: PlantParams,
    c: Corner,
    bed: bool,
    ctl: &mut dyn Controller,
    model: Option<&ThermalModel>,
    target: f64,
) -> Option<String> {
    let mut plant = Plant::new(p);
    let mut mon = Monitor::new(params(c, bed));
    let mut dev = Device {
        window: c.device.1,
        rise: c.device.0,
        jump: c.jump,
        w: None,
        prev: None,
    };
    let mut n = Noise(0x9e37_79b9_7f4a_7c15);
    let mut reached: Option<f64> = None;
    let mut tgt = target;
    for k in 0..(4.0 * 3600.0 / DT) as usize {
        let t = k as f64 * DT;
        let r = plant.sensor + n.next(0.1);
        if reached.is_none() && r >= target - 1.0 {
            reached = Some(t);
        }
        let fan = match reached {
            Some(t0) if t - t0 >= 300.0 => 1.0,
            _ => 0.0,
        };
        if reached.is_some_and(|t0| t - t0 >= 900.0) && tgt > 0.0 {
            tgt = 0.0;
            mon.target_changed();
        }
        if reached.is_some_and(|t0| t - t0 >= 2100.0) {
            return None;
        }
        let u = if tgt > 0.0 {
            ctl.update(&ControlInput {
                dt: DT,
                temp: r,
                target: tgt,
                fan,
                max_power: 1.0,
            })
        } else {
            0.0
        };
        plant.step(DT, u, fan);
        if let Some(a) = mon.update(t, r, tgt, u, 1.0, fan, model) {
            return Some(format!("host {a} at {t} s, {r:.1} °C"));
        }
        if let Some(a) = dev.update(t, r, u) {
            return Some(format!("device {a} at {t} s"));
        }
    }
    Some("never reached the target".into())
}

/// An idle heater (target 0, duty 0) whose surroundings follow
/// `ambient(t)` for 2 h.
fn idle(
    p: PlantParams,
    c: Corner,
    bed: bool,
    model: Option<&ThermalModel>,
    ambient: &dyn Fn(f64) -> f64,
) -> Option<String> {
    let mut plant = Plant::new(p);
    let mut mon = Monitor::new(params(c, bed));
    let mut n = Noise(0x1234_5678_9abc_def1);
    for k in 0..(7200.0 / DT) as usize {
        let t = k as f64 * DT;
        plant.p.ambient = ambient(t);
        plant.step(DT, 0.0, 0.0);
        let r = plant.sensor + n.next(0.1);
        if let Some(a) = mon.update(t, r, 0.0, 0.0, 1.0, 0.0, model) {
            return Some(format!("{a} at {t} s, {r:.1} °C"));
        }
    }
    None
}

fn model_of(p: PlantParams) -> ThermalModel {
    ThermalModel {
        gain: p.gain(),
        time_constant: p.time_constant(),
        dead_time: p.sensor_tau,
        fan_loss: p.fan_loss,
        ambient: 22.0,
    }
}

/// Outside warming an idle heater can see: an enclosure warming 1 °C/min
/// from 22 to 45 °C; a nozzle warmed 10 °C by the bed (a step); a warm
/// room (35 °C) plus the bed's 10 or 15 °C (50 °C, the basis of the
/// lowest ceiling, 60).
fn surroundings() -> [(&'static str, Surroundings); 4] {
    [
        (
            "enclosure 1 °C/min to 45",
            Box::new(|t: f64| (22.0 + t / 60.0).min(45.0)),
        ),
        (
            "bed warms the nozzle 10 °C",
            Box::new(|t: f64| if t < 600.0 { 22.0 } else { 32.0 }),
        ),
        (
            "35 °C room, bed +10 °C",
            Box::new(|t: f64| if t < 600.0 { 35.0 } else { 45.0 }),
        ),
        (
            "35 °C room, bed +15 °C",
            Box::new(|t: f64| if t < 600.0 { 35.0 } else { 50.0 }),
        ),
    ]
}

#[test]
fn no_corner_faults_a_healthy_heater() {
    let mut runs = 0;
    let mut bad = Vec::new();
    for (name, p, bed, targets) in [
        ("hotend", PlantParams::hotend(), false, &[200.0, 280.0][..]),
        ("small hotend", small_hotend(), false, &[200.0, 280.0][..]),
        ("bed", PlantParams::bed(), true, &[60.0, 110.0][..]),
        ("Ender-like bed", ender_bed(), true, &[60.0, 90.0][..]),
        ("big bed", big_bed(), true, &[60.0, 80.0][..]),
    ] {
        for &target in targets {
            for hyst in [2.0, 10.0] {
                let d = defaults(bed);
                let mut ctl = BangBang::with_lead(hyst, if bed { 0.0 } else { 5.0 });
                // The scenario is one the defaults pass (a bed held close
                // to its full-power equilibrium trips "not heating" even
                // with the defaults: K-783).
                let r = healthy(p, d, bed, &mut ctl, None, target);
                assert!(r.is_none(), "{name} {target} ±{hyst} defaults: {r:?}");
                for c in rate_runs(bed, hyst).into_iter().chain(corners(bed, hyst)) {
                    let lead = if bed { 0.0 } else { 5.0 };
                    let mut ctl = BangBang::with_lead(hyst, lead);
                    let r = healthy(p, c, bed, &mut ctl, None, target);
                    if let Some(r) = r {
                        bad.push(format!("{name} {target} bang-bang ±{hyst} {c:?}: {r}"));
                    }
                    runs += 1;
                }
            }
            let m = model_of(p);
            for c in rate_runs(bed, 0.0).into_iter().chain(corners(bed, 0.0)) {
                let mut ctl = ModelController::new(m, if bed { 120.0 } else { 30.0 });
                let r = healthy(p, c, bed, &mut ctl, Some(&m), target);
                if let Some(r) = r {
                    bad.push(format!("{name} {target} model {c:?}: {r}"));
                }
                runs += 1;
            }
            let tuned = relay(p, target);
            for gains in [tuned.tyreus_luyben(), tuned.ziegler_nichols()] {
                for c in rate_runs(bed, 0.0).into_iter().chain(corners(bed, 0.0)) {
                    let r = healthy(p, c, bed, &mut Pid::new(gains), None, target);
                    if let Some(r) = r {
                        bad.push(format!("{name} {target} {gains:?} {c:?}: {r}"));
                    }
                    runs += 1;
                }
            }
        }
    }
    // Control: the review's out-of-range pair (50 °C per 5 s) and the old
    // lower windows do trip these heaters, so the scenarios can tell.
    for heating in [(50.0, 5.0), (0.5, 5.0)] {
        let c = Corner {
            heating,
            ..defaults(false)
        };
        let mut ctl = BangBang::with_lead(10.0, 5.0);
        let r = healthy(PlantParams::hotend(), c, false, &mut ctl, None, 280.0);
        assert!(r.is_some(), "{heating:?}");
    }
    // The delta review's pair (1 °C in 30 s, accepted by the old ratio
    // bound) trips the big bed at 80 °C, host and device rule; the bound
    // now asks for 45 s.
    for c in [
        Corner {
            heating: (1.0, 30.0),
            ..defaults(true)
        },
        Corner {
            device: (1.0, 30.0),
            ..defaults(true)
        },
    ] {
        let mut ctl = BangBang::with_lead(2.0, 0.0);
        let r = healthy(big_bed(), c, true, &mut ctl, None, 80.0);
        assert!(r.is_some(), "{c:?}");
    }
    assert_eq!(heating_min_window(true, 1.0), 45.0);
    println!("{runs} healthy runs");
    assert!(
        bad.is_empty(),
        "{} of {runs}:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn no_corner_faults_an_idle_heater() {
    // Control: the review's in-range values of the old bounds fault these
    // scenarios (stuck-rise 2 in 600 s: 0.2 °C/min; passive-ceiling 0).
    let [enclosure, bed_step, _, warm_room] = surroundings();
    for (c, amb) in [
        (
            Corner {
                stuck: (2.0, 600.0),
                ..defaults(false)
            },
            &enclosure.1,
        ),
        (
            Corner {
                ceiling: 0.0,
                ..defaults(false)
            },
            &bed_step.1,
        ),
        // The first fix round's floor of 50 (delta review, D2).
        (
            Corner {
                ceiling: 50.0,
                ..defaults(false)
            },
            &warm_room.1,
        ),
    ] {
        let r = idle(PlantParams::hotend(), c, false, None, &**amb);
        assert!(r.is_some(), "{c:?}");
    }
    // The first fix round's 12 s per °C: the small hotend warmed 15 °C
    // faults the rate rule (stuck-grace 120) and, under model control, the
    // divergence rule at 6 s per °C (heating-window 60).
    let r = idle(
        small_hotend(),
        Corner {
            stuck: (10.0, 120.0),
            ..defaults(false)
        },
        false,
        None,
        &*warm_room.1,
    );
    assert!(r.is_some());
    let m = model_of(small_hotend());
    let r = idle(
        small_hotend(),
        Corner {
            heating: (2.0, 60.0),
            ..defaults(false)
        },
        false,
        Some(&m),
        &*warm_room.1,
    );
    assert!(r.is_some());
    for (name, p, bed) in [
        ("hotend", PlantParams::hotend(), false),
        ("small hotend", small_hotend(), false),
        ("bed", PlantParams::bed(), true),
        ("Ender-like bed", ender_bed(), true),
    ] {
        let m = model_of(p);
        for (what, amb) in surroundings() {
            for c in corners(bed, 2.0) {
                let r = idle(p, c, bed, None, &*amb);
                assert!(r.is_none(), "{name}, {what}, {c:?}: {r:?}");
                // Model control (model ambient 22 °C whatever the room):
                // the divergence window is the longer of heating-window
                // and 2 x dead-time, at most MODEL_MAX_S_PER_C per °C of
                // stuck-rise (the config's cross-key bound). Run it at the
                // default window and at the longest one.
                let mspc = if bed {
                    MODEL_MAX_S_PER_C.1
                } else {
                    MODEL_MAX_S_PER_C.0
                };
                let longest = (mspc * c.stuck.0).min(bound("heating-window").1);
                for window in [c.heating.1, longest] {
                    let c = Corner {
                        heating: (c.heating.0, window),
                        ..c
                    };
                    let w = c.heating.1.max(2.0 * m.dead_time);
                    if w <= mspc * c.stuck.0 + 1e-9 {
                        let r = idle(p, c, bed, Some(&m), &*amb);
                        assert!(r.is_none(), "{name}, {what}, model, {c:?}: {r:?}");
                    }
                }
            }
        }
    }
}

/// The review's experiments, inverted: just inside the new bounds the
/// rules still fire on what they are for, and the review's in-range
/// values that switched a rule off or faulted an idle heater are now out
/// of range (refused in `config.rs`, `runaway_review_cases_are_refused`).
#[test]
fn rules_stay_live_at_the_bounds() {
    // Temperature lost: the widest band at the lowest max-target it is
    // accepted with; the heater is lost at that target and the reading
    // falls to room temperature (22 °C): it fires.
    let (_, band_hi) = bound("hold-band");
    for (band, target) in [
        (band_hi, band_hi + HOLD_LIVE_ABOVE),
        (band_hi, 120.0),
        (10.0, 10.0 + HOLD_LIVE_ABOVE),
    ] {
        let mut m = Monitor::new(MonitorParams {
            hold_band: band,
            ..MonitorParams::bed()
        });
        let mut temp = target;
        let mut fired = None;
        for k in 0..(3600.0 / DT) as usize {
            let t = k as f64 * DT;
            temp = (temp - 0.05).max(22.0);
            if let Some(a) = m.update(t, temp, target, 0.5, 1.0, 0.0, None) {
                fired = Some(a);
                break;
            }
        }
        assert!(
            matches!(fired, Some(Alarm::TemperatureLost { .. })),
            "band {band} target {target}: {fired:?}"
        );
    }
    // Stuck on: the slowest rate rule accepted (10 °C/min) still faults a
    // bed shorted cold, and the lowest ceiling faults a slow climb past it.
    let srise_hi = bound("stuck-rise").1;
    let c = Corner {
        heating: (2.0, 60.0),
        device: (2.0, 90.0),
        hold: (10.0, 60.0),
        stuck: (srise_hi, srise_hi * STUCK_MAX_S_PER_C),
        ceiling: bound("passive-ceiling").0,
        jump: 20.0,
    };
    let mut plant = Plant::new(ender_bed());
    let mut mon = Monitor::new(params(c, true));
    let mut fired = None;
    for k in 0..(3600.0 / DT) as usize {
        let t = k as f64 * DT;
        plant.step(DT, if t >= 700.0 { 1.0 } else { 0.0 }, 0.0);
        if let Some(a) = mon.update(t, plant.sensor, 0.0, 0.0, 1.0, 0.0, None) {
            fired = Some((t, a));
            break;
        }
    }
    assert!(
        matches!(fired, Some((_, Alarm::StuckOn { .. }))),
        "{fired:?}"
    );
}
