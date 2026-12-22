// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A motor's periodic position error (`SimOptions::rotor_errors`) in the
//! readings of the simulated ADXL345, on a Cartesian printer and a CoreXY.
//!
//! What a line must be is worked out here from the electrical cycle, the
//! belt and the textbook response of the plant (one damped mode, driven at
//! its base), and compared with a least-squares fit of sines to the raw
//! readings at constant speed. The opposite offset is a `motor-offset`
//! stage that finds the phase from `MSCNT` read at rest.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{ModuleKind, PrinterConfig};
use kiseki_host::accel::{AccelStream, raw_to_g};
use kiseki_machine::sim::rotor::RotorError;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate};
use kiseki_sim::accel::G_MM_S2;
use kiseki_sim::{SimAccelSpec, SimDmaSpec, SimStepOutput, SimTimedSpec};
use std::f64::consts::{PI, TAU};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Microsteps per mm and mm per electrical cycle of the X and Y motors.
const SPM: f64 = 80.0;
const CYCLE_MM: f64 = 0.8;
/// The default plant: (natural frequency, damping ratio) of X and Y.
const MODES: [(f64, f64); 2] = [(48.0, 0.08), (37.0, 0.12)];

/// The Ender 3 fixture with an EBB36 for its ADXL345.
fn cartesian() -> PrinterConfig {
    let base = root().join("configs/printers/ender3-skr-mini-test-fixture.kdl");
    let tool = r#"
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="tool"
}
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
"#;
    let text = std::fs::read_to_string(base).unwrap() + tool;
    config_text("rotor-error", &text)
}

fn corexy() -> PrinterConfig {
    config("corexy-accel-ebb36.kdl")
}

fn errors(specs: &[&str]) -> Vec<RotorError> {
    specs.iter().map(|s| s.parse().unwrap()).collect()
}

struct Rig {
    m: Machine,
    sim: SimPrinter,
    dev: usize,
}

fn rig_with(cfg: &PrinterConfig, so: SimOptions) -> Rig {
    let (m, sim) = bring_up(cfg, &so);
    m.home(&[]).unwrap();
    let dev = cfg.accelerometers[0].device;
    m.with_devices(|d, _| {
        d[dev]
            .client
            .configure_accel(&AccelConfig {
                accel: 0,
                kind: cfg.accelerometers[0].kind,
                rate: AccelRate::Hz1600,
                range: AccelRange::G16,
            })
            .unwrap();
    });
    Rig { m, sim, dev }
}

fn rig(cfg: &PrinterConfig, specs: &[&str]) -> Rig {
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.rotor_errors = errors(specs);
    so.accel_spec = Some(SimAccelSpec::default());
    rig_with(cfg, so)
}

/// A recording: (s, g).
type Rec = Vec<(f64, [f64; 3])>;

impl Rig {
    fn go(&self, x: f64, y: f64, feed: f64) {
        self.m
            .queue_move([Some(x), Some(y), None], None, feed)
            .unwrap();
        self.m.wait_idle().unwrap();
    }

    /// The readings during `f`.
    fn record(&self, f: impl FnOnce()) -> Rec {
        self.record_at(f).0
    }

    /// The same, and when their time starts.
    fn record_at(&self, f: impl FnOnce()) -> (Rec, Instant) {
        self.m.with_devices(|d, _| {
            let dv = &mut d[self.dev];
            let near = dv.clock.tick_at(self.sim.clock().now());
            dv.client.accel_start(0, 60).unwrap();
            let _ = AccelStream::new(0, near);
        });
        f();
        self.m
            .with_devices(|d, _| d[self.dev].client.accel_stop(0).unwrap());
        let a = self.sim.accel().unwrap();
        let a = a.lock().unwrap();
        assert_eq!(a.overflows, 0);
        let t0 = a.truth()[0].at;
        let rec = a
            .truth()
            .iter()
            .map(|t| {
                (
                    (t.at - t0).as_secs_f64(),
                    raw_to_g(AccelKind::Adxl345, AccelRange::G16, t.raw),
                )
            })
            .collect();
        (rec, t0)
    }

    /// The readings while X cruises at `v` (mm/s, negative: back), clear
    /// of the start (which the recording waits for) and its ringing.
    fn cruise(&self, v: f64) -> Rec {
        let (from, to) = if v > 0.0 {
            (40.0, 190.0)
        } else {
            (190.0, 40.0)
        };
        self.go(from, 100.0, 100.0);
        self.sim.clock().sleep(Duration::from_millis(500));
        let all = self.record(|| self.go(to, 100.0, v.abs()));
        let end = all.last().unwrap().0;
        let (from, to) = (0.5 + v.abs() / 1000.0, end - 0.1 - v.abs() / 1000.0);
        all.into_iter()
            .filter(|(t, _)| *t > from && *t < to)
            .collect()
    }
}

/// Amplitudes (g) of sines at `freqs` on `axis`, fitted together with an
/// offset, and what they leave (g rms).
fn fit(r: &Rec, axis: usize, freqs: &[f64]) -> (Vec<f64>, f64) {
    let (sines, left) = fit_sines(r, axis, freqs.len(), |k, t| TAU * freqs[k] * t);
    (sines.iter().map(|(s, c)| s.hypot(*c)).collect(), left)
}

/// The parts (g) of `r` that go as the sine and as the cosine of each of
/// `sines` angles, `angle(k, s)` in rad, and what they leave (g rms).
fn fit_sines(
    r: &Rec,
    axis: usize,
    sines: usize,
    angle: impl Fn(usize, f64) -> f64,
) -> (Vec<(f64, f64)>, f64) {
    let n = 2 * sines + 1;
    let row = |t: f64| {
        let mut row = vec![1.0; n];
        for i in 0..sines {
            (row[1 + 2 * i], row[2 + 2 * i]) = angle(i, t).sin_cos();
        }
        row
    };
    let mut a = vec![vec![0.0; n + 1]; n];
    for (t, g) in r {
        let mut row = row(*t);
        row.push(g[axis]);
        for i in 0..n {
            for j in 0..=n {
                a[i][j] += row[i] * row[j];
            }
        }
    }
    // Gauss-Jordan: the matrix is positive definite.
    for p in 0..n {
        let d = a[p][p];
        a[p].iter_mut().for_each(|x| *x /= d);
        let pivot = a[p].clone();
        for (i, r) in a.iter_mut().enumerate().filter(|(i, _)| *i != p) {
            let k = r[p];
            assert!(i < n);
            r.iter_mut().zip(&pivot).for_each(|(x, y)| *x -= k * y);
        }
    }
    let left = r
        .iter()
        .map(|(t, g)| {
            let model: f64 = row(*t).iter().zip(&a).map(|(x, a)| x * a[n]).sum();
            (g[axis] - model).powi(2)
        })
        .sum::<f64>();
    let of = (0..sines)
        .map(|i| (a[1 + 2 * i][n], a[2 + 2 * i][n]))
        .collect();
    (of, (left / r.len() as f64).sqrt())
}

fn lines(r: &Rec, axis: usize, freqs: &[f64]) -> Vec<f64> {
    fit(r, axis, freqs).0
}

/// How far a mode of `axis` turns the phase of a base motion at `f` Hz, rad.
fn turned(f: f64, axis: usize) -> f64 {
    let (f0, zeta) = MODES[axis];
    let r = f / f0;
    let damp = 2.0 * zeta * r;
    damp.atan() - damp.atan2(1.0 - r * r)
}

/// What a motor error of `mm` at `f` Hz must read on `axis`, g: the base
/// motion through one damped mode, averaged over a sample period.
fn expected(mm: f64, f: f64, axis: usize) -> f64 {
    let (f0, zeta) = MODES[axis];
    let r = f / f0;
    let damp = 2.0 * zeta * r;
    let h = ((1.0 + damp * damp) / ((1.0 - r * r).powi(2) + damp * damp)).sqrt();
    let x = PI * f / (1600.0 * 1.007);
    mm * (TAU * f).powi(2) * h * x.sin() / x / G_MM_S2
}

const H: [f64; 3] = [1.0, 2.0, 4.0];

fn freqs(v: f64) -> Vec<f64> {
    H.iter().map(|h| h * v.abs() / CYCLE_MM).collect()
}

/// The error the tests give a motor: mm, degrees, per harmonic of [`H`].
const ERROR: [(f64, f64); 3] = [(0.020, 40.0), (0.010, 70.0), (0.005, 200.0)];

/// [`ERROR`] for `motor`, full from 20 mm/s on.
fn specs(motor: &str) -> Vec<String> {
    ERROR
        .iter()
        .zip(H)
        .map(|((a, p), h)| format!("{motor}:{h}:20/{}/{p}", a * 1000.0))
        .collect()
}

/// The error of `motor` on `cfg`, on and off.
fn pair(cfg: &PrinterConfig, motor: &str) -> (Rig, Rig) {
    let s = specs(motor);
    let s: Vec<&str> = s.iter().map(String::as_str).collect();
    (rig(cfg, &s), rig(cfg, &[]))
}

/// The lines are where the electrical cycle puts them and as high as the
/// plant makes them, both ways and at every speed, and the model adds
/// nothing else (no jitter, no aliases): what is left is what a run
/// without the error has.
fn lines_as_computed(cfg: &PrinterConfig, motor: &str, share: &[f64], speeds: &[f64]) {
    let (on, off) = pair(cfg, motor);
    for &v in speeds {
        let (r, o) = (on.cruise(v), off.cruise(v));
        let f = freqs(v);
        for (axis, share) in share.iter().enumerate() {
            let got = lines(&r, axis, &f);
            for ((g, f), (mm, _)) in got.iter().zip(&f).zip(ERROR) {
                let want = expected(mm * share, *f, axis);
                println!("{motor} {v} mm/s axis {axis} {f:.1} Hz: {g:.4} g, computed {want:.4}");
                assert!((g - want).abs() < 0.0015 + 0.02 * want, "{g} vs {want}");
            }
            assert!(lines(&o, axis, &f).iter().all(|g| *g < 0.004));
            let (with, without) = (fit(&r, axis, &f).1, fit(&o, axis, &f).1);
            println!("  the rest: {with:.5} g rms, without the error {without:.5}");
            assert!((with - without).abs() < 0.0015, "{with} vs {without}");
        }
    }
}

#[test]
fn the_lines_on_a_cartesian_printer() {
    let speeds = [20.0, -33.0, 60.0, -60.0, 100.0, 130.0];
    lines_as_computed(&cartesian(), "stepper-x", &[1.0], &speeds);
}

/// One belt's error is felt in X and in Y, half each.
#[test]
fn the_lines_on_a_corexy() {
    let speeds = [20.0, -33.0, 60.0, -100.0];
    lines_as_computed(&corexy(), "belt-a", &[0.5, 0.5], &speeds);
}

/// What one step up adds to `MSCNT`, from the config and the board file.
fn mscnt_step(cfg: &PrinterConfig, i: usize) -> f64 {
    let s = &cfg.steppers[i];
    let board = &cfg.devices[s.motor.device].board;
    let (_, port) = board
        .steppers()
        .find(|(r, _)| r.name == s.motor.name)
        .unwrap();
    let w = 256.0 / f64::from(s.microsteps);
    if port.dir.active_low { w } else { -w }
}

/// Minus the error, to first order and beyond (the error is taken where
/// the offset puts the motor), from `MSCNT` read at rest.
struct Opposite {
    /// Electrical angle of position 0 and per microstep, rad.
    zero: f64,
    step: f64,
    /// Turns the phase of every sine by this, rad.
    off_by: f64,
}

impl Opposite {
    fn error(&self, pos: f64, vel: f64) -> f64 {
        let x = (vel.abs() / (20.0 * SPM)).min(1.0);
        let out = ((74.0 * SPM - vel.abs()) / (12.0 * SPM)).clamp(0.0, 1.0);
        let fade = out * x * x * (3.0 - 2.0 * x);
        let theta = self.zero + self.step * pos;
        let sum: f64 = ERROR
            .iter()
            .zip(H)
            .map(|((a, p), h)| a * SPM * (h * theta + p.to_radians() + self.off_by).sin())
            .sum();
        fade * sum * self.step.signum()
    }
}

impl MotorOffset for Opposite {
    fn bounds(&self) -> OffsetBounds {
        let band = Band {
            max_speed: 75.0 * SPM,
            ripple: 16.0,
        };
        OffsetBounds::new(3.0, 6000.0, &[band])
    }
    fn eval(&self, _: u32, _: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        for ((o, p), v) in out.iter_mut().zip(pos).zip(vel) {
            *o = 0.0;
            for _ in 0..8 {
                *o = -self.error(p + *o, *v);
            }
        }
    }
}

/// Electrical angle of position 0 and per microstep of stepper `i`, rad,
/// from its driver.
fn angle(r: &Rig, cfg: &PrinterConfig, i: usize) -> (f64, f64) {
    r.sim.clock().sleep(Duration::from_millis(500));
    let at = r.m.read_driver_register(&cfg.steppers[i].name, 0x6A);
    let at = at.unwrap();
    let unit = TAU / 1024.0;
    let step = unit * mscnt_step(cfg, i);
    // A motor stands in the middle of its step.
    let zero = unit * f64::from(at.value) - step * (at.usteps as f64 + 0.5);
    (zero, step)
}

/// Put [`Opposite`] on stepper `i`, its phase from the driver.
fn oppose(r: &Rig, cfg: &PrinterConfig, i: usize, off_by: f64) {
    let (zero, step) = angle(r, cfg, i);
    let stage = Opposite { zero, step, off_by };
    r.m.motor_offset_install(i, Arc::new(stage), &[]).unwrap();
}

/// Minus the error of any table, read at the speed the move has without the
/// stage: what a perfect correction is.
struct Perfect {
    zero: f64,
    step: f64,
    error: RotorError,
}

impl MotorOffset for Perfect {
    fn bounds(&self) -> OffsetBounds {
        Opposite {
            zero: 0.0,
            step: 0.0,
            off_by: 0.0,
        }
        .bounds()
    }
    fn eval(&self, _: u32, _: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        let way = self.step.signum();
        for ((o, p), v) in out.iter_mut().zip(pos).zip(vel) {
            *o = 0.0;
            let fade = ((74.0 * SPM - v.abs()) / (12.0 * SPM)).clamp(0.0, 1.0);
            for _ in 0..8 {
                let theta = self.zero + self.step * (p + *o);
                *o = -way * fade * SPM * self.error.at(theta, way * v / SPM);
            }
        }
    }
}

/// The opposite offset takes the lines away; the same offset with the
/// phase half a turn off doubles them.
fn opposed(cfg: &PrinterConfig, motor: &str, output: SimStepOutput) {
    let i = cfg.steppers.iter().position(|s| s.name == motor).unwrap();
    let s = specs(motor);
    let s: Vec<&str> = s.iter().map(String::as_str).collect();
    let r = rig_with(
        cfg,
        SimOptions {
            rotor_errors: errors(&s),
            step_output: output,
            ..sim_opts([100.0, 100.0, 10.0])
        },
    );
    for v in [30.0, -45.0, 60.0] {
        let f = freqs(v);
        let mut got = Vec::new();
        for off_by in [None, Some(0.0), Some(PI)] {
            r.m.motor_offset_clear(i).unwrap();
            if let Some(p) = off_by {
                oppose(&r, cfg, i, p);
            }
            got.push(lines(&r.cruise(v), 0, &f));
        }
        for (k, f) in f.iter().enumerate() {
            let (alone, against, with) = (got[0][k], got[1][k], got[2][k]);
            println!(
                "{motor} {v} mm/s {f:.1} Hz: {alone:.4} g, opposed {against:.4}, wrong phase {with:.4}"
            );
            // The smallest sine is 0.4 microsteps: steps follow it coarsely.
            let factor = if k < 2 { 30.0 } else { 8.0 };
            assert!(against * factor < alone, "{against} of {alone}");
            assert!(with > 1.7 * alone, "{with} of {alone}");
        }
    }
}

const RING: SimStepOutput = SimStepOutput::PreciseRing(SimTimedSpec::G0);
const H7_RING: SimStepOutput = SimStepOutput::PreciseRing(SimTimedSpec::H7);
const DMA: SimStepOutput = SimStepOutput::PreciseDma(SimDmaSpec::H7);

#[test]
fn the_opposite_offset_on_a_cartesian_printer() {
    opposed(&cartesian(), "stepper-x", SimStepOutput::Burst);
}

#[test]
fn the_opposite_offset_with_timed_steps() {
    opposed(&cartesian(), "stepper-x", RING);
}

#[test]
fn the_opposite_offset_on_a_corexy() {
    opposed(&corexy(), "belt-a", SimStepOutput::Burst);
}

/// Seconds per motion tick of device `dev`.
fn period(r: &Rig, dev: usize) -> f64 {
    r.m.with_devices(|d, _| f64::from(d[dev].info.caps.motion_tick_ticks) / d[dev].clock.rate)
}

/// `motor` moves with `axis` at `v`: its error is the sine of the angle
/// its driver counts, of the table for the direction it turns, seen in
/// the direction it drives. Between the steps the angle goes on evenly:
/// against the counter it is as often behind as ahead.
/// `late`: how many motion ticks the count is late, on average (a timed
/// output's count is brought up to date once per motion tick, precise-ring's
/// for the tick to come).
fn follows_the_counter(
    r: &Rig,
    cfg: &PrinterConfig,
    motor: &str,
    axis: usize,
    from: f64,
    v: f64,
    late: f64,
) {
    let i = cfg.steppers.iter().position(|s| s.name == motor).unwrap();
    let s = &cfg.steppers[i];
    let (dev, slot) = (s.motor.device, usize::from(s.motor.index));
    let tmc = r.sim.device(dev).tmc();
    let counter = || {
        let t = tmc.lock().unwrap();
        match t.spi.get(slot) {
            Some(Some(c))
                if s.driver
                    .as_ref()
                    .is_some_and(|d| d.kind == ModuleKind::Tmc5160) =>
            {
                c.raw(0x6A)
            }
            _ => t.chips[slot].raw(0x6A),
        }
    };
    let to = |x: f64| {
        let mut t = [None; 3];
        t[axis] = Some(x);
        t
    };
    r.m.queue_move(to(from), None, v.abs()).unwrap();
    r.m.wait_idle().unwrap();
    let clock = r.sim.clock();
    clock.sleep(Duration::from_millis(20));
    let steps = r.sim.motor_steps()[i];
    let rate = v.abs() * s.steps_per_mm();
    let per_tick = period(r, dev) * rate;
    let lag = late * per_tick;
    r.m.queue_move(to(from + v), None, v.abs()).unwrap();
    clock.sleep(Duration::from_millis(450));
    let up = mscnt_step(cfg, i) * (r.sim.motor_steps()[i] - steps) as f64 > 0.0;
    let drives = if s.invert { -1.0 } else { 1.0 } * mscnt_step(cfg, i).signum();
    let (a, phase) = if up { (0.020, 40f64) } else { (0.012, 100f64) };
    let (mut miss, mut slope, mut worst) = (0.0, 0.0, 0.0f64);
    for _ in 0..4000 {
        clock.sleep(Duration::from_micros(53));
        let theta = TAU * f64::from(counter()) / 1024.0 + phase.to_radians();
        let e = drives * r.sim.rotor_errors()[i];
        miss += (e - a * theta.sin()) * theta.cos();
        slope += a * theta.cos().powi(2);
        worst = worst.max((e - a * theta.sin()).abs());
    }
    r.m.wait_idle().unwrap();
    let step = TAU / (4.0 * f64::from(s.microsteps));
    let lead = if up { 1.0 } else { -1.0 } * miss / slope / step;
    println!("{motor} {v}: {lead:.3} steps ahead of the counter, worst {worst:.4} mm");
    // A DMA slot is a few microseconds.
    assert!(
        (lead - lag).abs() < 0.02 + 5e-6 * rate,
        "{lead} steps, expected {lag}"
    );
    // Half a step, and what a motion tick puts out at once.
    assert!(worst < a * step * (0.55 + per_tick), "{worst}");
}

/// Every step output, both chips, both `invert-direction`s, joined motors.
fn counter_on(
    cfg: &PrinterConfig,
    output: SimStepOutput,
    groups: bool,
    motor: &str,
    (axis, v): (usize, f64),
    late: f64,
) {
    let up = format!("{motor}:1:up:2/20/40");
    let down = format!("{motor}:1:down:2/12/100");
    let r = rig_with(
        cfg,
        SimOptions {
            rotor_errors: errors(&[&up, &down]),
            step_output: output,
            motor_groups: groups,
            ..sim_opts([80.0, 80.0, 20.0])
        },
    );
    for v in [v, -v] {
        follows_the_counter(&r, cfg, motor, axis, 60.0, v, late);
    }
}

#[test]
fn the_error_follows_the_drivers_counter_with_burst() {
    let zero = config("../printers/sovol-zero.kdl");
    let burst = SimStepOutput::Burst;
    counter_on(&cartesian(), burst, false, "stepper-x", (0, 35.0), 0.0);
    counter_on(&corexy(), burst, false, "belt-b", (1, 35.0), 0.0);
    counter_on(&zero, burst, false, "belt-x", (0, 35.0), 0.0);
}

#[test]
fn the_error_follows_the_drivers_counter_in_a_motor_group() {
    let burst = SimStepOutput::Burst;
    // A group of four Z motors, two of them mirrored.
    counter_on(&corexy(), burst, true, "z-front-left", (2, 8.0), 0.0);
    counter_on(&corexy(), burst, true, "z-rear-left", (2, 8.0), 0.0);
}

#[test]
fn the_error_follows_the_drivers_counter_with_timed_steps() {
    let zero = config("../printers/sovol-zero.kdl");
    counter_on(&cartesian(), RING, false, "stepper-y", (1, 35.0), -0.5);
    counter_on(&zero, H7_RING, false, "belt-y", (0, 35.0), -0.5);
    counter_on(&zero, DMA, false, "belt-x", (0, 35.0), 0.5);
}

/// From rest to speed and back the error grows and goes without a jump, and
/// a motor at rest has none: its sensor reads bit for bit what it reads
/// without the model.
#[test]
fn it_starts_smoothly_and_a_motor_at_rest_does_not_shake() {
    let (on, off) = pair(&cartesian(), "stepper-x");
    let still = |r: &Rig| r.record(|| r.sim.clock().sleep(Duration::from_millis(300)));
    let same = |f: &dyn Fn(&Rig) -> Rec| f(&on) == f(&off);
    assert!(same(&still));
    for r in [&on, &off] {
        r.go(100.0, 100.0, 80.0);
        r.sim.clock().sleep(Duration::from_secs(2));
    }
    // Y moves, X stands: the same.
    let y = |r: &Rig| r.record(|| r.go(100.0, 150.0, 80.0));
    assert!(same(&y));
    assert!(same(&still));
    on.m.queue_move([Some(180.0), None, None], None, 100.0)
        .unwrap();
    let (mut last, mut largest, mut jump, mut first) = (0.0, 0.0f64, 0.0f64, None);
    for _ in 0..40_000 {
        on.sim.clock().sleep(Duration::from_micros(50));
        let e = on.sim.rotor_errors();
        assert!(e[1..].iter().all(|e| *e == 0.0), "another motor: {e:?}");
        if e[0] != 0.0 {
            first.get_or_insert(e[0].abs());
        }
        jump = jump.max((e[0] - last).abs());
        largest = largest.max(e[0].abs());
        last = e[0];
    }
    on.m.wait_idle().unwrap();
    println!("first {first:?} mm, largest {largest:.4} mm, step in 50 us {jump:.5} mm");
    assert_eq!(on.sim.rotor_errors()[0], 0.0, "at rest again");
    assert!(first.unwrap() < 1e-5);
    assert!(largest > 0.02);
    // The steepest the sines get at 100 mm/s, and the fade-in at 2000 mm/s^2.
    let steepest: f64 = ERROR
        .iter()
        .zip(freqs(100.0))
        .map(|((a, _), f)| a * TAU * f + 1.5 * a / 20.0 * 2000.0)
        .sum();
    assert!(jump < steepest * 50e-6, "{jump}");
}

/// The error is in nothing but the plant: the same steps at the same ticks
/// on every device, the same endstops, the same positions.
#[test]
fn the_steps_are_the_same() {
    let run = |specs: &[&str]| {
        let mut so = sim_opts([100.0, 100.0, 10.0]);
        so.rotor_errors = errors(specs);
        so.record_steps = true;
        let r = rig_with(&corexy(), so);
        r.go(150.0, 120.0, 90.0);
        r.go(60.0, 60.0, 40.0);
        let logs: Vec<_> = (0..2).map(|d| r.sim.device(d).outputs().step_log).collect();
        let homed: Vec<_> = r.sim.truths().iter().map(|t| t.toolhead).collect();
        (logs, homed, r.sim.toolhead(), r.sim.motor_steps())
    };
    let s = specs("belt-a");
    let s: Vec<&str> = s.iter().map(String::as_str).collect();
    let on = run(&s);
    assert!(on.0[0].len() > 1000);
    assert!(on == run(&[]));
}

/// The angle is the driver's: after a reset of the chip it starts from the
/// counter's 0, and with other microsteps in the chip it advances as the
/// chip does.
#[test]
fn a_driver_reset_or_other_microsteps_move_the_angle() {
    let cfg = cartesian();
    let r = rig(
        &cfg,
        &["stepper-x:1:up:2/20/40", "stepper-x:1:down:2/12/100"],
    );
    let chopconf = |ms: u32, old: u32| old & !(0xF << 24) | (8 - ms.ilog2()) << 24;
    let tmc = r.sim.device(0).tmc();
    let slot = usize::from(cfg.steppers[0].motor.index);
    follows_the_counter(&r, &cfg, "stepper-x", 0, 60.0, 35.0, 0.0);
    {
        let mut t = tmc.lock().unwrap();
        let c = &mut t.chips[slot];
        let setup = c.raw(0x6C);
        assert_eq!(setup, chopconf(16, setup), "16 microsteps");
        c.power_cycle();
        assert_eq!(c.raw(0x6A), 0);
        c.set_raw(0x6C, setup);
    }
    follows_the_counter(&r, &cfg, "stepper-x", 0, 60.0, 35.0, 0.0);
    // 32 in the chip where the config says 16.
    {
        let mut t = tmc.lock().unwrap();
        let c = &mut t.chips[slot];
        let setup = c.raw(0x6C);
        c.set_raw(0x6C, chopconf(32, setup));
    }
    let mut other = cfg.clone();
    other.steppers[0].microsteps = 32;
    other.steppers[0].rotation_distance *= 2.0;
    follows_the_counter(&r, &other, "stepper-x", 0, 60.0, 35.0, 0.0);
}

#[test]
fn what_cannot_be_modelled_is_refused() {
    let refused = |cfg: &PrinterConfig, so: SimOptions| SimPrinter::spawn(cfg, &so).err().unwrap();
    let with = |spec: &str| SimOptions {
        rotor_errors: errors(&[spec]),
        ..sim_opts([100.0, 100.0, 10.0])
    };
    let e = refused(&cartesian(), with("x:1:20/20/0"));
    assert!(
        e.contains("no stepper `x`") && e.contains("stepper-x"),
        "{e}"
    );
    let e = refused(&cartesian(), with("extruder:1:20/20/0"));
    assert!(e.contains("`extruder` does not move the toolhead"), "{e}");
    // A full step of the X motor is 200 um.
    let e = refused(&cartesian(), with("stepper-x:1:20/201/0"));
    assert!(e.contains("`stepper-x`") && e.contains("full step"), "{e}");
    let mscnt = |list: &[(&str, u16)]| SimOptions {
        mscnt: list.iter().map(|(m, n)| (m.to_string(), *n)).collect(),
        ..sim_opts([100.0, 100.0, 10.0])
    };
    let e = refused(&cartesian(), mscnt(&[("x", 1)]));
    assert!(e.contains("no stepper `x`"), "{e}");
    let e = refused(&cartesian(), mscnt(&[("stepper-x", 1024)]));
    assert!(e.contains("1024"), "{e}");
    let e = refused(&cartesian(), mscnt(&[("stepper-x", 1), ("stepper-x", 2)]));
    assert!(e.contains("twice"), "{e}");
    let bare = config("ender3-skr-mini-test-fixture.kdl");
    let e = refused(&bare, with("stepper-x:1:20/20/0"));
    assert!(e.contains("accelerometer"), "{e}");
    let mut so = with("stepper-x:1:20/20/0");
    so.clock = None;
    let e = refused(&cartesian(), so);
    assert!(e.contains("virtual time"), "{e}");
}

/// Where the lines are in time: against a phase worked out from `MSCNT` at
/// rest, the steps counted since, the plant's response and the chip's half
/// sample. Nothing of it comes from the model.
fn phases_as_computed(cfg: &PrinterConfig, motor: &str, speeds: &[f64]) {
    let i = cfg.steppers.iter().position(|s| s.name == motor).unwrap();
    let r = rig(
        cfg,
        &specs(motor).iter().map(|s| s.as_str()).collect::<Vec<_>>(),
    );
    let step = TAU / 1024.0 * mscnt_step(cfg, i);
    // Further in the motor's own terms is further in X, or back.
    let along = step.signum() * if cfg.steppers[i].invert { -1.0 } else { 1.0 };
    for &v in speeds {
        let (from, to) = if v > 0.0 {
            (40.0, 190.0)
        } else {
            (190.0, 40.0)
        };
        r.go(from, 100.0, 100.0);
        r.sim.clock().sleep(Duration::from_millis(500));
        let at = r.m.read_driver_register(motor, 0x6A).unwrap().value;
        let rest = r.sim.motor_steps()[i];
        let clock = r.sim.clock();
        let mut count = Vec::new();
        let (rec, t0) = r.record_at(|| {
            r.m.queue_move([Some(to), None, None], None, v.abs())
                .unwrap();
            for _ in 0..((150.0 / v.abs() + 0.3) / 1.013e-3) as usize {
                clock.sleep(Duration::from_micros(1013));
                count.push((clock.now(), (r.sim.motor_steps()[i] - rest) as f64));
            }
            r.m.wait_idle().unwrap();
        });
        let (from, to) = (0.5 + v.abs() / 1000.0, 150.0 / v.abs() - 0.1);
        let inside = |t: f64| t > from && t < to;
        // Steps at time 0 and per second: a line through the counts.
        let c: Vec<(f64, f64)> = count
            .iter()
            .map(|(t, n)| (t.saturating_duration_since(t0).as_secs_f64(), *n))
            .filter(|(t, _)| inside(*t))
            .collect();
        let n = c.len() as f64;
        let (mt, mx) = (
            c.iter().map(|p| p.0).sum::<f64>() / n,
            c.iter().map(|p| p.1).sum::<f64>() / n,
        );
        let rate = c.iter().map(|p| (p.0 - mt) * (p.1 - mx)).sum::<f64>()
            / c.iter().map(|p| (p.0 - mt).powi(2)).sum::<f64>();
        let theta = |t: f64| TAU / 1024.0 * f64::from(at) + step * (mx + rate * (t - mt));
        let half = 0.5 / (1600.0 * 1.007);
        let rec: Rec = rec
            .into_iter()
            .map(|(t, g)| (t - half, g))
            .filter(|(t, _)| inside(*t))
            .collect();
        let (got, _) = fit_sines(&rec, 0, H.len(), |k, t| H[k] * theta(t));
        for (((s, c), h), (_, deg)) in got.iter().zip(H).zip(ERROR) {
            let f = h * (step * rate).abs() / TAU;
            // Acceleration is minus the position; backwards in the angle a
            // lag is a lead.
            let sign = if along > 0.0 { PI } else { 0.0 };
            let want = deg.to_radians() + sign + (step * rate).signum() * turned(f, 0);
            let off = (c.atan2(*s) - want + PI).rem_euclid(TAU) - PI;
            println!(
                "{motor} {v} mm/s {f:.1} Hz: {:.2} degrees off",
                off.to_degrees()
            );
            assert!(off.abs() < 3f64.to_radians(), "{}", off.to_degrees());
        }
    }
}

#[test]
fn the_phase_of_the_lines() {
    phases_as_computed(&cartesian(), "stepper-x", &[30.0, -45.0, 60.0]);
    phases_as_computed(&corexy(), "belt-a", &[30.0, -45.0]);
}

/// A table that changes with the speed is read at the speed of the move:
/// its line is that of a flat table with the value it has there. A perfect
/// correction takes it away as it does a flat one's, and puts no other
/// lines in its place: its own ripple does not move the speed.
fn a_sloped_table(table: &str, (v, um): (f64, f64), output: SimStepOutput) {
    let cfg = cartesian();
    let error: RotorError = format!("stepper-x:1:{table}").parse().unwrap();
    let r = rig_with(
        &cfg,
        SimOptions {
            rotor_errors: vec![error.clone()],
            step_output: output,
            ..sim_opts([100.0, 100.0, 10.0])
        },
    );
    let f: Vec<f64> = (1..=4).map(|h| f64::from(h) * v.abs() / CYCLE_MM).collect();
    let alone = lines(&r.cruise(v), 0, &f);
    let want = expected(um / 1000.0, f[0], 0);
    let (zero, step) = angle(&r, &cfg, 0);
    r.m.motor_offset_install(0, Arc::new(Perfect { zero, step, error }), &[])
        .unwrap();
    let against = lines(&r.cruise(v), 0, &f);
    let all = |l: &[f64]| l.iter().map(|x| x * x).sum::<f64>().sqrt();
    let factor = all(&alone) / all(&against);
    println!(
        "{table} at {v}: {alone:.4?} g (computed {want:.4}), opposed {against:.4?}, {factor:.0} times less"
    );
    assert!((alone[0] - want).abs() < 0.0015 + 0.02 * want, "{alone:?}");
    assert!(factor > 30.0, "{factor}");
}

const PEAK: &str = "40/10/0,50/20/60,60/10/120";

#[test]
fn a_correction_of_a_peak_at_its_top() {
    a_sloped_table(PEAK, (50.0, 20.0), SimStepOutput::Burst);
}

#[test]
fn a_correction_of_a_peak_on_its_side() {
    a_sloped_table(PEAK, (-45.0, 15.0), SimStepOutput::Burst);
}

#[test]
fn a_correction_of_a_slope_with_timed_steps() {
    a_sloped_table("20/25/0,80/10/90", (40.0, 20.0), RING);
}

/// The other side of starts, stops and turns: over a whole path of short
/// moves a perfect correction leaves little of what the error adds to the
/// readings, with tables that are steep where the path speeds up.
#[test]
fn a_correction_holds_through_starts_stops_and_turns() {
    let cfg = cartesian();
    let run = |um: &str, correct: bool| {
        let error: RotorError = format!("stepper-x:1:10/{um}/0,60/{um}/180")
            .parse()
            .unwrap();
        let so = SimOptions {
            rotor_errors: vec![error.clone()],
            step_output: RING,
            accel_spec: Some(SimAccelSpec {
                noise_g: 0.0,
                ..SimAccelSpec::default()
            }),
            ..sim_opts([100.0, 100.0, 10.0])
        };
        let r = rig_with(&cfg, so);
        r.go(60.0, 100.0, 100.0);
        let (zero, step) = angle(&r, &cfg, 0);
        let mut stage = Perfect { zero, step, error };
        if !correct {
            stage.error.harmonics.clear();
        }
        r.m.motor_offset_install(0, Arc::new(stage), &[]).unwrap();
        r.record(|| {
            for (x, v) in [
                (75.0, 60.0),
                (66.0, 50.0),
                (69.0, 60.0),
                (90.0, 40.0),
                (60.0, 60.0),
            ] {
                r.m.queue_move([Some(x), None, None], None, v).unwrap();
            }
            r.m.wait_idle().unwrap();
        })
    };
    let (still, alone, against) = (run("0", false), run("20", false), run("20", true));
    let from = |a: &Rec| {
        let n = a.len().min(still.len());
        let d = (0..n).map(|k| {
            assert_eq!(a[k].0, still[k].0, "the same samples");
            (a[k].1[0] - still[k].1[0]).powi(2)
        });
        (d.sum::<f64>() / n as f64).sqrt()
    };
    let (alone, against) = (from(&alone), from(&against));
    println!("starts, stops, turns: {alone:.4} g rms, opposed {against:.4}");
    // The speed of the instant leaves a seventh of it, a mean that lags in
    // the ramps a quarter.
    assert!(against * 8.0 < alone, "{against} of {alone}");
}

/// The counter stands anywhere when the printer starts. A stage that reads
/// it corrects all the same; one that takes the angle from the position
/// alone, as if the counter had started at 0, makes things worse.
#[test]
fn a_correction_must_read_the_counter() {
    let cfg = cartesian();
    let error: RotorError = "stepper-x:1:20/20/60".parse().unwrap();
    let r = rig_with(
        &cfg,
        SimOptions {
            rotor_errors: vec![error.clone()],
            mscnt: vec![("stepper-x".into(), 400)],
            ..sim_opts([100.0, 100.0, 10.0])
        },
    );
    let f = [50.0 / CYCLE_MM];
    let alone = lines(&r.cruise(50.0), 0, &f)[0];
    let with = |read: bool| {
        r.m.motor_offset_clear(0).unwrap();
        let (mut zero, step) = angle(&r, &cfg, 0);
        if !read {
            zero = -0.5 * step;
        }
        let error = error.clone();
        r.m.motor_offset_install(0, Arc::new(Perfect { zero, step, error }), &[])
            .unwrap();
        lines(&r.cruise(50.0), 0, &f)[0]
    };
    let (reads, blind) = (with(true), with(false));
    println!("{alone:.4} g, opposed {reads:.4}, without the counter {blind:.4}");
    assert!(reads * 30.0 < alone, "{reads} of {alone}");
    assert!(blind > 1.3 * alone, "{blind} of {alone}");
}

/// The counter's start value on both chips, and what becomes of it: the
/// board's reboot and a release of the motors leave it, a power cycle of the
/// chip ends it.
#[test]
fn the_counter_starts_where_it_is_told() {
    let cfg = config("../printers/sovol-zero.kdl");
    // A TMC5160 and a TMC2209.
    let named = |kind| {
        cfg.steppers
            .iter()
            .position(|s| s.driver.as_ref().is_some_and(|d| d.kind == kind))
    };
    let spi = named(ModuleKind::Tmc5160).unwrap();
    let uart = (0..cfg.steppers.len())
        .find(|i| {
            *i != spi
                && named(ModuleKind::Tmc5160) != Some(*i)
                && cfg.steppers[*i]
                    .driver
                    .as_ref()
                    .is_none_or(|d| d.kind != ModuleKind::Tmc5160)
        })
        .unwrap();
    let name = |i: usize| cfg.steppers[i].name.clone();
    let so = SimOptions {
        mscnt: vec![(name(spi), 400), (name(uart), 208)],
        ..sim_opts([80.0, 80.0, 20.0])
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    let read = |i: usize| m.read_driver_register(&name(i), 0x6A).unwrap().value;
    assert_eq!((read(spi), read(uart)), (400, 208), "after the bring-up");
    m.enable().unwrap();
    m.disable().unwrap();
    assert_eq!((read(spi), read(uart)), (400, 208), "after a release");
    let s = &cfg.steppers[spi];
    let (dev, slot) = (s.motor.device, usize::from(s.motor.index));
    sim.device(dev).reboot();
    sim.clock().sleep(Duration::from_millis(500));
    let raw = || {
        let t = sim.device(dev).tmc();
        let t = t.lock().unwrap();
        t.spi[slot].as_ref().unwrap().raw(0x6A)
    };
    assert_eq!(raw(), 400, "after a reboot of the board");
    let t = sim.device(dev).tmc();
    t.lock().unwrap().spi[slot].as_mut().unwrap().power_cycle();
    assert_eq!(raw(), 0, "after a power cycle of the chip");
}

/// With timed outputs, the steps of a belt with an error and of one without
/// must reach the plant alike: X moving does not shake Y.
#[test]
fn an_error_of_one_belt_does_not_shake_the_other_axis() {
    let cfg = config("../printers/sovol-zero.kdl");
    for (output, v) in [(DMA, 40.0), (H7_RING, 80.0)] {
        let y = |specs: &[&str]| {
            let so = SimOptions {
                rotor_errors: errors(specs),
                step_output: output,
                ..sim_opts([80.0, 80.0, 20.0])
            };
            let (m, sim) = bring_up(&cfg, &so);
            m.home(&[]).unwrap();
            m.move_to([Some(30.0), Some(80.0), None], 80.0).unwrap();
            m.wait_idle().unwrap();
            let device = cfg.accelerometers[0].device;
            m.with_devices(|d, _| {
                let c = AccelConfig {
                    accel: 0,
                    kind: cfg.accelerometers[0].kind,
                    rate: AccelRate::Hz1600,
                    range: AccelRange::G16,
                };
                d[device].client.configure_accel(&c).unwrap();
                d[device].client.accel_start(0, 60).unwrap();
            });
            sim.clock().sleep(Duration::from_millis(700));
            m.move_to([Some(120.0), Some(80.0), None], v).unwrap();
            m.wait_idle().unwrap();
            let a = sim.accel().unwrap();
            let a = a.lock().unwrap();
            let g: Vec<f64> = a.truth().iter().map(|t| t.g[1]).collect();
            let mean = g.iter().sum::<f64>() / g.len() as f64;
            (g.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / g.len() as f64).sqrt()
        };
        let (with, without) = (y(&["belt-x:1:20/0/0"]), y(&[]));
        println!("{output:?} {v} mm/s: Y {with:.5} g rms, without {without:.5}");
        assert!(with < without + 0.0002, "{with} vs {without}");
    }
}

/// Both belts of a CoreXY have an error, each its own: X moving shakes X
/// with their sum and Y with their difference, by phase as by amplitude.
#[test]
fn two_motors_with_errors_add_up() {
    let cfg = corexy();
    let r = rig(&cfg, &["belt-a:1:20/20/0", "belt-b:2:20/12/50"]);
    for v in [30.0, -45.0] {
        let rec = r.cruise(v);
        let f = freqs(v);
        for axis in 0..2 {
            let got = lines(&rec, axis, &f[..2]);
            for ((g, f), mm) in got.iter().zip(&f).zip([0.010, 0.006]) {
                let want = expected(mm, *f, axis);
                println!("{v} mm/s axis {axis} {f:.1} Hz: {g:.4} g, computed {want:.4}");
                assert!((g - want).abs() < 0.0015 + 0.02 * want, "{g} vs {want}");
            }
        }
    }
    // Each motor's error is its own, and nobody else's.
    r.m.queue_move([Some(100.0), None, None], None, 40.0)
        .unwrap();
    r.sim.clock().sleep(Duration::from_millis(600));
    let e = r.sim.rotor_errors();
    let i = |n: &str| cfg.steppers.iter().position(|s| s.name == n).unwrap();
    assert!(e[i("belt-a")] != 0.0 && e[i("belt-b")] != 0.0, "{e:?}");
    assert_eq!(e.iter().filter(|e| **e != 0.0).count(), 2, "{e:?}");
    r.m.wait_idle().unwrap();
}

/// The board reboots, the driver keeps its supply: the angle goes on from
/// the counter, not from 0.
#[test]
fn a_reboot_of_the_board_leaves_the_angle() {
    let cfg = cartesian();
    let r = rig(
        &cfg,
        &["stepper-x:1:up:2/20/40", "stepper-x:1:down:2/12/100"],
    );
    follows_the_counter(&r, &cfg, "stepper-x", 0, 60.0, 35.0, 0.0);
    r.m.queue_move([Some(63.4), None, None], None, 50.0)
        .unwrap();
    r.m.wait_idle().unwrap();
    let raw = || r.sim.device(0).tmc().lock().unwrap().chips[0].raw(0x6A);
    let before = raw();
    assert_ne!(before, 0);
    r.sim.device(0).reboot();
    r.sim.clock().sleep(Duration::from_millis(500));
    assert_eq!(raw(), before);
    assert!(r.m.move_to([Some(70.0), None, None], 50.0).is_err());
    // Moved without homing: the endstops of a rebooted board need a new
    // connection.
    r.m.recover().unwrap();
    r.m.configure().unwrap();
    r.m.enable().unwrap();
    assert_eq!(raw(), before);
    let clock = r.sim.clock();
    let (mut n, mut worst) = (0, 0.0f64);
    std::thread::scope(|s| {
        let go = || r.m.force_move([Some(35.0), None, None], Some(35.0));
        let mover = clock.clone().spawn_scoped(s, "move", go).unwrap();
        for k in 0..20_000 {
            clock.sleep(Duration::from_micros(53));
            let e = r.sim.rotor_errors()[0];
            // Below 2 mm/s, at both ends, it fades.
            if !(2000..17_000).contains(&k) {
                continue;
            }
            let theta = TAU * f64::from(raw()) / 1024.0;
            // The table of the direction it turns.
            let up = mscnt_step(&cfg, 0) > 0.0;
            let (a, phase) = if up { (0.020, 40f64) } else { (0.012, 100f64) };
            let want = mscnt_step(&cfg, 0).signum() * a * (theta + phase.to_radians()).sin();
            worst = worst.max((e - want).abs() / a);
            n += 1;
        }
        mover.join().unwrap().unwrap();
    });
    println!("{n} looks, worst {worst:.3} of the amplitude");
    // Half a step is a tenth of a radian, and a motion tick puts out less
    // than another.
    assert!(n == 15_000 && worst < 0.1, "{n} {worst}");
}

/// A driver without registers has an angle too: it counts the steps from
/// where it is told to start, at the config's microsteps.
#[test]
fn a_driver_without_registers() {
    let base = root().join("configs/printers/trident-manta-ebb36.kdl");
    let text = std::fs::read_to_string(base).unwrap();
    let from = text.find("stepper \"z-rear\"").unwrap();
    let to = from + text[from..].find("\n}").unwrap();
    let mut plain = String::new();
    for line in text[from..to].lines() {
        let word = line.split_whitespace().next().unwrap_or("");
        match word {
            "driver" => plain += "    driver \"plain\"\n",
            "stepper"
            | "rotation-distance"
            | "microsteps"
            | "invert-direction"
            | "full-steps-per-rotation" => {
                plain += line;
                plain += "\n";
            }
            _ => {}
        }
    }
    let accel = r#"
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
"#;
    let text = format!(
        "{}{}{}{accel}",
        &text[..from],
        plain.trim_end(),
        &text[to..]
    );
    let cfg = config_text("rotor-plain", &text);
    let i = cfg
        .steppers
        .iter()
        .position(|s| s.name == "z-rear")
        .unwrap();
    let kind = cfg.steppers[i].driver.as_ref().map(|d| d.kind);
    assert_eq!(kind, None, "a plain driver has no registers");
    let (m, sim) = bring_up(
        &cfg,
        &SimOptions {
            rotor_errors: errors(&["z-rear:1:0.5/20/40"]),
            mscnt: vec![("z-rear".into(), 300)],
            ..sim_opts([100.0, 100.0, 20.0])
        },
    );
    m.home(&[]).unwrap();
    m.queue_move([None, None, Some(40.0)], None, 8.0).unwrap();
    sim.clock().sleep(Duration::from_millis(500));
    let step = mscnt_step(&cfg, i);
    let from = sim.motor_steps()[i];
    let mut worst = 0.0f64;
    for _ in 0..8000 {
        sim.clock().sleep(Duration::from_micros(53));
        let e = sim.rotor_errors()[i];
        let theta = TAU / 1024.0 * (300.0 + step * sim.motor_steps()[i] as f64);
        let drives = step.signum() * if cfg.steppers[i].invert { -1.0 } else { 1.0 };
        let want = drives * 0.020 * (theta + 40f64.to_radians()).sin();
        worst = worst.max((e - want).abs() / 0.020);
    }
    println!("worst {worst:.3} of the amplitude");
    assert!(sim.motor_steps()[i] != from);
    assert!(worst < 0.1, "{worst}");
    m.wait_idle().unwrap();
    drop(m);
    sim.stop();
}
