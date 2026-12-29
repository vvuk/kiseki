// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `motor-offset` stages on the simulator in virtual time
//! (`docs/host-architecture.md`, "Motor-offset stages"). Two unrelated
//! stages are compiled into the test: a ripple in position ([`Ripple`]) and
//! a lead proportional to speed ([`Lead`], no bands). The segments the
//! device receives are captured and evaluated tick by tick with the
//! canonical evaluator against the trace.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::trajectory::KINK_TOLERANCE;
use kiseki_machine::*;
use kiseki_motion_eval::{ONE, Segment, state_after};
use kiseki_proto::WireSegment;
use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const X: usize = 0;
const Y: usize = 1;
/// Microsteps per mm of X and Y in the fixture.
const SPM: f64 = 80.0;

/// What a [`Ripple`] does wrong past a position, at 60 mm/s only (a narrow
/// band the install check's velocity grid misses).
#[derive(Clone, Copy, PartialEq)]
enum Bad {
    Large,
    NotANumber,
    Panics,
}

/// Sines in position, each faded in with the speed and out below its top
/// speed. Control 0 is the gain, 0 to 1.5.
#[derive(Clone)]
struct Ripple {
    /// Amplitude (microsteps), period (microsteps of travel), top speed
    /// (microsteps/s); the shorter the period the lower the top.
    parts: Vec<(f64, f64, f64)>,
    bad: Option<(f64, Bad)>,
}

impl Ripple {
    fn new(parts: &[(f64, f64, f64)]) -> Arc<Self> {
        Arc::new(Self {
            parts: parts.to_vec(),
            bad: None,
        })
    }

    /// One slow ripple of 8 mm.
    fn slow() -> Arc<Self> {
        Self::new(&[(3.0, 640.0, 12_800.0)])
    }

    fn at(&self, g: f64, p: f64, v: f64) -> f64 {
        let v = v.abs();
        let up = (v / 800.0).min(1.0);
        let sum: f64 = self
            .parts
            .iter()
            .map(|(a, w, top)| {
                let out = ((top - v) / (0.2 * top)).clamp(0.0, 1.0);
                a * out * (2.0 * PI * p / w).sin()
            })
            .sum();
        g * up * up * (3.0 - 2.0 * up) * sum
    }
}

impl MotorOffset for Ripple {
    fn bounds(&self) -> OffsetBounds {
        let mut bands: Vec<Band> = self
            .parts
            .iter()
            .map(|(_, w, top)| Band {
                max_speed: *top,
                ripple: *w,
            })
            .collect();
        bands.sort_by(|a, b| a.max_speed.total_cmp(&b.max_speed));
        let sum: f64 = self.parts.iter().map(|p| p.0).sum();
        OffsetBounds::new(1.5 * sum, 6000.0, &bands)
    }
    fn eval(&self, _motor: u32, c: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        let g = c.first().copied().unwrap_or(1.0);
        for i in 0..out.len() {
            out[i] = self.at(g, pos[i], vel[i]);
            if let Some((from, bad)) = self.bad
                && pos[i] > from
                && (vel[i].abs() - 60.0 * SPM).abs() < 1.0
            {
                out[i] = match bad {
                    Bad::Large => 3.0 * self.bounds().max_offset,
                    Bad::NotANumber => f64::NAN,
                    Bad::Panics => panic!("injected"),
                };
            }
        }
    }
}

/// An offset proportional to speed: `seconds` ahead of the motion.
struct Lead {
    seconds: f64,
}

impl MotorOffset for Lead {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(400.0, 8000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        for (o, v) in out.iter_mut().zip(vel) {
            *o = self.seconds * v;
        }
    }
}

/// A stage from its bounds and a function of position and velocity.
struct Of<F>(OffsetBounds, F);
impl<F: Fn(f64, f64) -> f64 + Send + Sync> MotorOffset for Of<F> {
    fn bounds(&self) -> OffsetBounds {
        self.0
    }
    fn eval(&self, _: u32, _: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        for i in 0..out.len() {
            out[i] = (self.1)(pos[i], vel[i]);
        }
    }
}

/// The two and three ripples of 0.8, 0.4 and 0.2 mm (2, 1 and 0.5
/// microsteps); the shortest is left out above 60 mm/s.
fn short_ripples() -> Arc<Ripple> {
    Ripple::new(&[
        (2.0, 64.0, 130.0 * SPM),
        (1.0, 32.0, 110.0 * SPM),
        (0.5, 16.0, 60.0 * SPM),
    ])
}

fn gain(v: f64) -> Vec<OffsetControl> {
    vec![OffsetControl {
        min: 0.0,
        max: 1.5,
        value: v,
    }]
}

fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    up_with(cfg, sim_opts([100.0, 100.0, 10.0]))
}

fn up_with(cfg: &PrinterConfig, so: SimOptions) -> (Machine, SimPrinter) {
    up_queue(cfg, so, QueueOptions::default())
}

fn up_queue(cfg: &PrinterConfig, so: SimOptions, queue: QueueOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, &so).unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..queue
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

fn ender() -> PrinterConfig {
    config("ender3-skr-mini-test-fixture.kdl")
}

/// Positions (absolute, microsteps) of motor `i` after every motion tick
/// of the captured segments, starting from `start` (whole microsteps).
fn ticks(segs: &[(usize, WireSegment)], i: usize, start: i64) -> Vec<f64> {
    let mut pos: i128 = i128::from(start) * i128::from(ONE) + i128::from(ONE / 2);
    let mut out = Vec::new();
    for (_, w) in segs.iter().filter(|(m, _)| *m == i) {
        let s = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        for k in 1..=w.duration {
            let st = state_after(pos, &s, k).unwrap();
            out.push(kiseki_machine::trajectory::raw_f64(st.position));
        }
        pos = state_after(pos, &s, w.duration).unwrap().position;
    }
    out
}

/// The motors, the host's mirror and the kinematic targets of the queued
/// pose agree exactly.
fn at_rest_on_target(m: &Machine, sim: &SimPrinter) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host mirror");
    let q = m.queued_pose().unwrap();
    let want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    assert_eq!(&host[..3], &want[..3], "motors vs kinematic targets");
}

fn usteps(m: &Machine, i: usize) -> i64 {
    m.position().motors[i].usteps
}

/// Worst |tick position - (base + offset)| over the traced samples, and
/// the largest |offset|. The trace has one sample per tick from its first
/// (`one_tick_apart`; every interval after the first corrected one was
/// corrected too), which is tick `shift + 1` of the run: the shift (0 to
/// 20 ticks the motor stood still at the start, e.g. before its first
/// shaped impulse) is the one that fits.
fn follow(tr: &[TraceSample], x: &[f64]) -> (f64, f64) {
    let err = |shift: usize, n: usize| -> f64 {
        tr.iter()
            .take(n)
            .enumerate()
            .map(|(j, s)| (x[j + shift] - s.pos - s.applied).abs())
            .fold(0.0, f64::max)
    };
    let shift = (0..20)
        .min_by(|a, b| err(*a, 3000).total_cmp(&err(*b, 3000)))
        .unwrap();
    let x = &x[shift..];
    let (mut worst, mut big) = (0.0f64, 0.0f64);
    for (j, s) in tr.iter().enumerate() {
        let want = s.pos + s.applied;
        worst = worst.max((x[j] - want).abs());
        big = big.max(s.applied.abs());
    }
    (worst, big)
}

/// The trace's samples are one motion tick apart (so `trace[j]` is tick
/// `j + 1` of the run).
fn one_tick_apart(tr: &[TraceSample], period: f64) {
    for w in tr.windows(2) {
        let dt = (w[1].at - w[0].at).as_secs_f64();
        assert!(
            (dt - period).abs() < period * 0.01,
            "trace step {dt} vs period {period}"
        );
    }
}

fn period_of(m: &Machine, i: usize) -> f64 {
    let name = m.position().motors[i].device.clone();
    let d = m
        .config()
        .devices
        .iter()
        .position(|d| d.name == name)
        .unwrap();
    m.with_devices(|devs, _| f64::from(devs[d].info.caps.motion_tick_ticks) / devs[d].clock.rate)
}

const BOUND: f64 = 0.1 + KINK_TOLERANCE + 2e-3;

/// One X move with a stage on X at `feed` (shaped or not): every tick of
/// the corrected run is within the fit bound of base plus offset; the
/// motor ends on its target.
/// Returns (worst error, largest offset, segments, segments per second
/// while moving).
fn one_move(shaped: bool, feed: f64) -> (f64, f64, usize, f64) {
    let mut cfg = ender();
    if shaped {
        cfg.axes[0].input_shaper = Some(ShaperConfig {
            kind: ShaperKind::Mzv,
            frequency: 50.0,
            damping: 0.1,
        });
    }
    let (m, sim) = up(&cfg);
    m.queue_move([Some(20.0), Some(100.0), None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
        .unwrap();
    m.motor_offset_trace(X, Some(1 << 21)).unwrap();
    let _ = m.take_captured_segments();
    let start = usteps(&m, X);
    m.queue_move([Some(200.0), None, None], None, feed).unwrap();
    m.wait_idle().unwrap();
    let segs = m.take_captured_segments();
    let x = ticks(&segs, X, start);
    let tr = m.motor_offset_take_trace(X).unwrap();
    assert!(!tr.is_empty());
    one_tick_apart(&tr, period_of(&m, X));
    let (worst, big) = follow(&tr, &x);
    assert!(worst <= BOUND, "feed {feed} shaped {shaped}: worst {worst}");
    at_rest_on_target(&m, &sim);
    let st = m.motor_offset_status(X).unwrap();
    assert!(
        st.installed && st.muted.is_none() && st.evaluations > 0,
        "{st:?}"
    );
    assert_eq!(st.violations, 0);
    let n = segs.iter().filter(|(i, _)| *i == X).count();
    let moving = tr.len() as f64 * period_of(&m, X);
    (worst, big, n, n as f64 / moving)
}

#[test]
fn corrected_steps_follow_the_offset_at_several_speeds() {
    for feed in [20.0, 60.0, 120.0] {
        let (worst, big, n, rate) = one_move(false, feed);
        println!(
            "feed {feed}: worst {worst:.4} usteps, |offset| {big:.3}, {n} segments, {rate:.0}/s"
        );
        assert!(big > 2.0, "the offset was applied: {big}");
    }
}

#[test]
fn shaped_steps_follow_the_offset() {
    for feed in [30.0, 100.0] {
        let (worst, big, n, rate) = one_move(true, feed);
        println!(
            "shaped feed {feed}: worst {worst:.4} usteps, |offset| {big:.3}, {n} segments, {rate:.0}/s"
        );
        assert!(big > 2.0, "{big}");
    }
}

/// A job: a square of moves and short zig-zags, on X and Y.
fn job(m: &Machine, n: usize) {
    for k in 0..n {
        let y = 60.0 + 4.0 * k as f64;
        m.queue_move([Some(40.0), Some(y), None], None, 80.0)
            .unwrap();
        m.queue_move([Some(160.0), Some(y + 2.0), None], None, 80.0)
            .unwrap();
        for i in 0..6 {
            let x = 160.0 - 3.0 * i as f64;
            m.queue_move([Some(x), Some(y + 2.0 + (i % 2) as f64), None], None, 60.0)
                .unwrap();
        }
    }
}

/// No stage, or a stage on a motor that does not move: the segments are
/// bit-identical to a machine that never had one (the same job, the same
/// history). A cleared stage is gone from the next run on.
#[test]
fn without_an_engaged_stage_the_segments_are_bit_identical() {
    let run = |z_stage: bool| -> Vec<(usize, WireSegment)> {
        let (m, _sim) = up(&ender());
        if z_stage {
            // Z does not move in this job.
            m.motor_offset_install(2, Ripple::slow(), &gain(1.0))
                .unwrap();
        }
        m.queue_move([Some(20.0), Some(30.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let _ = m.take_captured_segments();
        job(&m, 3);
        m.wait_idle().unwrap();
        if z_stage {
            let st = m.motor_offset_status(2).unwrap();
            assert!(st.installed && st.evaluations == 0, "{st:?}");
        }
        m.take_captured_segments()
    };
    let plain = run(false);
    assert!(plain.len() > 50);
    assert_eq!(run(true), plain, "a stage on Z, which does not move");
    // Cleared: as if it had never been there.
    // `before`: the stage goes before anything moved; else after a move it
    // was applied to.
    let run = |staged: bool, before: bool| -> Vec<(usize, WireSegment)> {
        let (m, _sim) = up(&ender());
        let clear = || {
            m.motor_offset_clear(X).unwrap();
            assert!(!m.motor_offset_status(X).unwrap().installed);
        };
        if staged {
            m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
                .unwrap();
            if before {
                clear();
            }
        }
        m.queue_move([Some(150.0), None, None], None, 60.0).unwrap();
        m.wait_idle().unwrap();
        if staged && !before {
            assert!(m.motor_offset_status(X).unwrap().evaluations > 0);
            clear();
        }
        let _ = m.take_captured_segments();
        job(&m, 2);
        m.wait_idle().unwrap();
        m.take_captured_segments()
    };
    let plain = run(false, false);
    assert_eq!(run(true, true), plain, "cleared before a move");
    // After a move with the stage the link has carried other traffic, so
    // the clock model, and with it the length of a tick, differs by a few
    // parts in a million.
    let after = run(true, false);
    assert_eq!(after.len(), plain.len());
    for ((i, x), (j, y)) in after.iter().zip(&plain) {
        assert_eq!((i, x.duration), (j, y.duration), "cleared");
        for (x, y) in [(x.d1, y.d1), (x.d2, y.d2), (x.d3, y.d3)] {
            let near = 2.0 + 1e-5 * (y as f64).abs();
            assert!((x as f64 - y as f64).abs() <= near, "{x} {y}");
        }
    }
}

/// Only the print path is corrected, and a position-reference change mutes
/// the stage until it is installed again.
#[test]
fn muted_outside_the_print_path_and_by_reference_changes() {
    let (m, _sim) = up(&ender());
    let install = |m: &Machine| {
        m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
            .unwrap();
    };
    let muted = |m: &Machine| m.motor_offset_status(X).unwrap().muted;
    let evaluated = |m: &Machine, x: f64| {
        let before = m.motor_offset_status(X).unwrap().evaluations;
        m.queue_move([Some(x), None, None], None, 60.0).unwrap();
        m.wait_idle().unwrap();
        m.motor_offset_status(X).unwrap().evaluations - before
    };
    install(&m);
    // A single move is not the print path.
    m.move_to([Some(150.0), Some(100.0), None], 60.0).unwrap();
    assert_eq!(m.motor_offset_status(X).unwrap().evaluations, 0);
    assert!(evaluated(&m, 50.0) > 0);
    // Homing Y leaves X's stage alone, homing X mutes it.
    m.home(&[Axis::Y]).unwrap();
    assert_eq!(muted(&m), None);
    m.home(&[Axis::X]).unwrap();
    assert_eq!(muted(&m).as_deref(), Some("home"));
    assert_eq!(evaluated(&m, 120.0), 0);
    install(&m);
    assert_eq!(muted(&m), None);
    assert!(evaluated(&m, 40.0) > 0);
    m.disable().unwrap();
    assert_eq!(muted(&m).as_deref(), Some("disable"));
    // Released motors: an install would be muted at once, so it is refused.
    assert!(m.motor_offset_install(X, Ripple::slow(), &[]).is_err());
    m.enable().unwrap();
    assert_eq!(muted(&m).as_deref(), Some("disable"));
    install(&m);
    // Enabled again with every motor on: no reference changes.
    m.enable().unwrap();
    assert_eq!(muted(&m), None);
    m.halt("test");
    assert!(matches!(m.state(), State::Faulted(_)));
    let _ = m.recover();
    assert_eq!(muted(&m).as_deref(), Some("fault"));
}

#[track_caller]
fn refused(r: Result<(), MachineError>, what: &str) {
    let e = r.unwrap_err();
    assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
    assert!(e.to_string().contains(what), "{e}");
}

/// Installs are checked before anything changes.
#[test]
fn install_refusals() {
    let (m, _sim) = up(&ender());
    let install = |s: Arc<dyn MotorOffset>, c: &[OffsetControl]| m.motor_offset_install(X, s, c);
    // Gain above 1.5 at the top of the range breaks max_offset.
    let wide = [OffsetControl {
        min: 0.0,
        max: 2.0,
        value: 1.0,
    }];
    refused(install(Ripple::slow(), &wide), "max_offset");
    refused(
        m.motor_offset_install(9, Ripple::slow(), &gain(1.0)),
        "no motor 9",
    );
    let e_motor = m.config().extruder().unwrap().steppers[0];
    refused(
        m.motor_offset_install(e_motor, Ripple::slow(), &gain(1.0)),
        "extruder",
    );

    let plain = OffsetBounds::new(1.0, 1000.0, &[]);
    refused(install(Arc::new(Of(plain, |_, _| 0.01)), &[]), "at rest");
    let none = |_: f64, _: f64| 0.0;
    for (b, what) in [
        (
            OffsetBounds { flags: 2, ..plain },
            "flags 0x2): a newer Kiseki is needed",
        ),
        (OffsetBounds::new(f64::NAN, 1e3, &[]), "max_offset"),
        (OffsetBounds::new(1.0, 1e9, &[]), "step rate"),
        (OffsetBounds::new(1.0, 1.0, &[]), "go to zero"),
        (
            OffsetBounds::new(1.0, 1e3, &[Band::default(); 9]),
            "at most 8",
        ),
        (
            OffsetBounds {
                n_bands: u32::MAX,
                ..plain
            },
            "at most 8",
        ),
        (
            OffsetBounds::new(
                1.0,
                1e3,
                &[Band {
                    max_speed: 8000.0,
                    ripple: 1.0,
                }],
            ),
            "motion ticks",
        ),
        (
            OffsetBounds::new(
                1.0,
                1e3,
                &[
                    Band {
                        max_speed: 800.0,
                        ripple: 64.0,
                    },
                    Band {
                        max_speed: 800.0,
                        ripple: 64.0,
                    },
                ],
            ),
            "band 1",
        ),
    ] {
        refused(install(Arc::new(Of(b, none)), &[]), what);
    }
    // Faster than max_rate, and a ripple nobody declared.
    let moving = |p: f64, v: f64| if v == 0.0 { 0.0 } else { (p / 5.0).sin() };
    let slow = OffsetBounds::new(
        1.0,
        100.0,
        &[Band {
            max_speed: 1e5,
            ripple: 31.4,
        }],
    );
    refused(install(Arc::new(Of(slow, moving)), &[]), "max_rate");
    let silent = OffsetBounds::new(1.0, 8000.0, &[]);
    refused(
        install(Arc::new(Of(silent, moving)), &[]),
        "last speed band",
    );
    // A panic in the checks is a refusal.
    refused(
        install(
            Arc::new(Of(plain, |_, _| -> f64 { panic!("injected") })),
            &[],
        ),
        "injected",
    );

    let st = m.motor_offset_status(X).unwrap();
    assert!(!st.installed && st.controls.is_empty(), "{st:?}");
    // The status says how large max_rate may be, and where there is none.
    let most = st.max_rate.unwrap();
    let up_to = |rate| install(Arc::new(Of(OffsetBounds::new(1.0, rate, &[]), none)), &[]);
    refused(up_to(most * 1.0001), "step rate");
    up_to(most * 0.9999).unwrap();
    m.motor_offset_clear(X).unwrap();
    assert_eq!(m.motor_offset_status(e_motor).unwrap().max_rate, None);
    // Three quarters of the sustained rate at depth 127.
    assert!((st.available - 0.75 * 571.5).abs() < 1.0, "{st:?}");
    // The 0.2 mm ripple up to 100 mm/s: refused, every band with what it
    // needs and what there is.
    let dense = Ripple::new(&[(2.0, 64.0, 130.0 * SPM), (0.5, 16.0, 100.0 * SPM)]);
    let e = install(dense, &gain(1.0)).unwrap_err().to_string();
    println!("{e}");
    assert!(
        e.contains("up to 8000 microsteps/s (ripple 16 microsteps)"),
        "{e}"
    );
    assert!(
        e.contains("up to 10400 microsteps/s (ripple 64 microsteps)"),
        "{e}"
    );
    assert!(e.contains("429 are available"), "{e}");

    refused(m.motor_offset_set_controls(X, &[1.0]), "no motor-offset");
    install(Ripple::slow(), &gain(1.0)).unwrap();
    refused(m.motor_offset_set_controls(X, &[1.6]), "outside");
    refused(m.motor_offset_set_controls(X, &[1.0, 1.0]), "2 control");
}

/// A member of a motor group has no step stream of its own: refused, the
/// leader too, naming the role and the way out.
#[test]
fn a_member_of_a_motor_group_is_refused() {
    let cfg = config("trident-manta-ebb36.kdl");
    let members = cfg.motor_groups[0].members().to_vec();
    assert_eq!(members.len(), 3);
    let (m, _sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 10.0]));
    for i in members {
        let r = m.motor_offset_install(i, Ripple::slow(), &gain(1.0));
        refused(r, "kinematics role `z`");
        let r = m.motor_offset_install(i, Ripple::slow(), &gain(1.0));
        refused(r, "group=#false");
    }
}

/// A stage that breaks its promise part way through a move: its offset
/// goes to zero, it is muted, the queue stops with the reason, the machine
/// stays Ready and the mirror exact.
#[test]
fn a_violation_stops_the_queue_and_turns_the_stage_off() {
    for (bad, what) in [
        (Bad::Large, "max_offset"),
        (Bad::NotANumber, "NaN"),
        (Bad::Panics, "panicked: injected"),
    ] {
        let (m, sim) = up(&ender());
        m.queue_move([Some(20.0), Some(100.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let mut w = (*Ripple::slow()).clone();
        // From X = 125 mm on.
        w.bad = Some((usteps(&m, X) as f64 + 105.0 * SPM, bad));
        m.motor_offset_install_for(OffsetCaller::new("p/s"), X, None, Arc::new(w), &gain(1.0))
            .unwrap();
        // The motor is its owner's until it is cleared.
        let other = m.motor_offset_install_for(
            OffsetCaller::new("p/t"),
            X,
            None,
            Ripple::slow(),
            &gain(1.0),
        );
        refused(other, "the stage p/s is installed there");
        let all = m.motor_offsets();
        assert_eq!(
            (all[X].0.as_str(), all[X].1.owner.as_str()),
            ("stepper-x", "p/s")
        );
        assert_eq!((all[Y].1.owner.as_str(), all[Y].1.installed), ("", false));
        m.motor_offset_trace(X, Some(1 << 21)).unwrap();
        let _ = m.take_captured_segments();
        let start = usteps(&m, X);
        m.queue_move([Some(80.0), None, None], None, 60.0).unwrap();
        m.queue_move([Some(180.0), None, None], None, 60.0).unwrap();
        let r = m
            .queue_move([Some(30.0), None, None], None, 60.0)
            .and_then(|()| m.wait_idle());
        let e = r.unwrap_err();
        assert!(matches!(e, MachineError::Stopped(_)), "{e:?}");
        let e = e.to_string();
        assert!(e.contains("stage p/s of stepper `stepper-x`"), "{e}");
        assert!(e.contains(what), "{e}");
        assert_eq!(m.state(), State::Ready);
        m.wait_idle().unwrap();
        let st = m.motor_offset_status(X).unwrap();
        assert_eq!(st.violations, 1);
        assert_eq!(st.muted.as_deref(), Some("violation"));
        // What was applied is what the device ran, up to the last sample
        // the stage was asked for; no bad value was applied.
        let x = ticks(&m.take_captured_segments(), X, start);
        let tr = m.motor_offset_take_trace(X).unwrap();
        assert!(tr.len() > 1000);
        assert!(tr.iter().all(|s| s.applied.abs() <= 4.5));
        let (worst, _) = follow(&tr, &x);
        assert!(worst <= BOUND, "{worst}");
        let peak = peak(&x);
        assert!(peak <= 60.0 * SPM * 1.0001e-4 * 10.0 + 0.7, "{peak}");
        at_rest_on_target(&m, &sim);
        // The next move is not corrected.
        let ev = st.evaluations;
        m.queue_move([Some(60.0), None, None], None, 60.0).unwrap();
        m.wait_idle().unwrap();
        assert_eq!(m.motor_offset_status(X).unwrap().evaluations, ev);
        let why = st.last_violation.unwrap();
        let e = m.try_take_offset_events().unwrap();
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[1].change, OffsetChange::Violation(why.clone()));
        // It stays its owner's, over a clear too; another starts at none.
        let count = |owner: &str| {
            m.motor_offset_clear(X).unwrap();
            m.motor_offset_install_for(
                OffsetCaller::new(owner),
                X,
                None,
                Ripple::slow(),
                &gain(1.0),
            )
            .unwrap();
            let st = m.motor_offset_status(X).unwrap();
            (st.violations, st.last_violation)
        };
        assert_eq!(count("p/s"), (1, Some(why)));
        assert_eq!(count("p/t"), (0, None));
    }
}

/// Largest step per tick.
fn peak(x: &[f64]) -> f64 {
    x.windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f64::max)
}

/// Install, replace and clear are refused while anything is queued, with
/// nothing changed, and work at rest between the moves of a job.
#[test]
fn changes_only_at_rest() {
    let moving = |r: Result<(), MachineError>| {
        let Err(MachineError::NotAtRest(e)) = &r else {
            panic!("{r:?}");
        };
        assert!(e.contains("motion is queued"), "{e}");
    };
    let (m, sim) = up(&ender());
    let a = Ripple::slow();
    let b = Ripple::new(&[(2.0, 960.0, 12_800.0)]);
    m.motor_offset_install(X, a.clone(), &gain(1.0)).unwrap();
    m.motor_offset_trace(X, Some(1 << 21)).unwrap();
    m.queue_move([Some(20.0), None, None], None, 40.0).unwrap();
    m.queue_move([Some(150.0), None, None], None, 40.0).unwrap();
    for wait in [0, 1500] {
        m.clock().sleep(Duration::from_millis(wait));
        assert!(!m.queue_health().idle);
        moving(m.motor_offset_install(X, b.clone(), &gain(0.5)));
        moving(m.motor_offset_clear(X));
        assert_eq!(m.motor_offset_status(X).unwrap().controls, vec![1.0]);
    }
    m.wait_idle().unwrap();
    let first = m.motor_offset_take_trace(X).unwrap();
    // A dwell is queued work too.
    m.queue_dwell(Duration::from_secs(1)).unwrap();
    moving(m.motor_offset_clear(X));
    m.wait_idle().unwrap();
    m.motor_offset_install(X, b.clone(), &gain(1.0)).unwrap();
    m.queue_move([Some(40.0), None, None], None, 40.0).unwrap();
    m.wait_idle().unwrap();
    let second = m.motor_offset_take_trace(X).unwrap();
    let from = |t: &[TraceSample], w: &Ripple| {
        !t.is_empty()
            && t.iter()
                .all(|s| (s.offset - w.at(1.0, s.pos, s.vel)).abs() < 1e-9)
    };
    assert!(from(&first, &a), "the refused install changed nothing");
    assert!(from(&second, &b));
    at_rest_on_target(&m, &sim);
}

/// [`Ripple::slow`] with a `max_rate` of 4000 microsteps/s.
struct Slow4000;
impl MotorOffset for Slow4000 {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds {
            max_rate: 4000.0,
            ..Ripple::slow().bounds()
        }
    }
    fn eval(&self, m: u32, c: &[f64], p: &[f64], v: &[f64], o: &mut [f64]) {
        Ripple::slow().eval(m, c, p, v, o);
    }
}

/// Moves queued by one thread while another installs and clears: every
/// move runs with the reserve of the stage it runs with. The step rate
/// limits these moves, so one planned without the reserve would be too
/// fast. (A change between planning and queueing takes no virtual time:
/// the crate's unit test `a_change_replans_a_planned_move`.)
#[test]
fn a_move_racing_an_install_gets_the_reserve() {
    let (cfg, so) = at_the_step_limit();
    let (m, sim) = up_with(&cfg, so);
    let m = Arc::new(m);
    let clk = m.clock().clone();
    let m2 = m.clone();
    let t = clk
        .spawn("installer", move || {
            let (mut done, mut busy) = (0, 0);
            for k in 0..8000 {
                let r = if k % 2 == 0 {
                    m2.motor_offset_install(X, Arc::new(Slow4000), &gain(1.0))
                } else {
                    m2.motor_offset_clear(X)
                };
                match r {
                    Ok(()) => done += 1,
                    Err(MachineError::NotAtRest(_)) => busy += 1,
                    Err(e) => panic!("{e}"),
                }
                m2.clock().sleep(Duration::from_micros(1700));
            }
            (done, busy)
        })
        .unwrap();
    let mut at = 100.0;
    let (mut fast, mut slow) = (0, 0);
    for k in 0..40u64 {
        at = if k % 2 == 0 { at + 20.0 } else { at - 20.0 };
        let _ = m.take_captured_moves();
        let before = m.motor_offset_status(X).unwrap().evaluations;
        m.queue_move([Some(at), None, None], None, 200.0).unwrap();
        m.wait_idle().unwrap();
        let st = m.motor_offset_status(X).unwrap();
        let staged = st.installed && st.evaluations > 0 && st.evaluations != before;
        let v = m.take_captured_moves()[0].v_max;
        if staged {
            assert!(v < 72.0, "move {k} ran staged at {v} mm/s");
            slow += 1;
        } else {
            fast += 1;
        }
        // Idle for a varying time, so changes fall between the moves.
        m.clock().sleep(Duration::from_micros(500 * (k % 7)));
    }
    let (done, busy) = t.join().unwrap();
    println!("{slow} staged, {fast} plain; {done} changes, {busy} refused");
    assert!(slow > 0 && fast > 0 && busy > 0);
    at_rest_on_target(&m, &sim);
}

/// The fixture at one microstep per tick, where X can do about 118 mm/s.
fn at_the_step_limit() -> (PrinterConfig, SimOptions) {
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.max_steps_per_tick = Some(1);
    let mut cfg = ender();
    cfg.kinematics.max_velocity = 115.0;
    for a in &mut cfg.axes {
        a.max_velocity = a.max_velocity.min(115.0);
    }
    (cfg, so)
}

/// Where the step rate limits a move, the planner keeps the stage's
/// `max_rate` free, also with different shapers on the axes, and the
/// corrected motion stays under the step limit on every tick.
#[test]
fn the_planner_reserves_max_rate_at_the_step_limit() {
    let run = |staged: bool| -> (f64, f64) {
        let (cfg, so) = at_the_step_limit();
        let (m, sim) = up_with(&cfg, so);
        m.queue_move([Some(20.0), None, None], None, 50.0).unwrap();
        m.wait_idle().unwrap();
        if staged {
            m.motor_offset_install(X, Arc::new(Slow4000), &[]).unwrap();
        }
        let _ = m.take_captured_segments();
        let _ = m.take_captured_moves();
        let start = usteps(&m, X);
        m.queue_move([Some(220.0), None, None], None, 200.0)
            .unwrap();
        m.wait_idle().unwrap();
        at_rest_on_target(&m, &sim);
        let x = ticks(&m.take_captured_segments(), X, start);
        (peak(&x), m.take_captured_moves()[0].v_max)
    };
    let (p0, v0) = run(false);
    let (p1, v1) = run(true);
    println!("plain {v0:.1} mm/s peak {p0:.3}/tick, staged {v1:.1} mm/s peak {p1:.3}/tick");
    // 4000 microsteps/s are 50 mm/s.
    assert!((v0 - v1 - 50.0).abs() < 5.0, "{v0} {v1}");
    assert!(p1 <= 0.95, "{p1}");
}

/// Controls changed while a job streams apply from the next move
/// committed; each move sees one value.
#[test]
fn control_change_mid_job() {
    let (m, sim) = up(&ender());
    let w = Ripple::slow();
    m.queue_move([Some(20.0), Some(100.0), None], None, 80.0)
        .unwrap();
    m.wait_idle().unwrap();
    m.motor_offset_install(X, w.clone(), &gain(1.0)).unwrap();
    m.motor_offset_trace(X, Some(1 << 21)).unwrap();
    // Five moves of 1 s, alternating Y a little so they stay separate.
    for k in 0..5 {
        let x = 20.0 + 30.0 * f64::from(k + 1);
        m.queue_move([Some(x), Some(100.0 + f64::from(k % 2)), None], None, 30.0)
            .unwrap();
    }
    m.clock().sleep(Duration::from_millis(1200));
    m.motor_offset_set_controls(X, &[0.5]).unwrap();
    m.wait_idle().unwrap();
    let ratios: Vec<f64> = m
        .motor_offset_take_trace(X)
        .unwrap()
        .iter()
        .filter_map(|s| {
            let full = w.at(1.0, s.pos, s.vel);
            (full.abs() > 0.5).then(|| s.offset / full)
        })
        .collect();
    let half = |r: &f64| (*r - 0.5).abs() < 1e-9;
    let first = ratios.iter().position(half).unwrap();
    assert!(first > 100 && ratios.len() - first > 100);
    assert!(ratios[..first].iter().all(|r| (*r - 1.0).abs() < 1e-9));
    assert!(ratios[first..].iter().all(half), "once halved, never back");
    at_rest_on_target(&m, &sim);
}

/// Ahead by a time that two controls make up.
struct TwoControls;

impl MotorOffset for TwoControls {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(800.0, 8000.0, &[])
    }
    fn eval(&self, _: u32, c: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        for (o, v) in out.iter_mut().zip(vel) {
            *o = 1e-3 * (c[0] + 2.0 * c[1]) * v;
        }
    }
}

/// A change of one control at once leaves the change of another where it is
/// in the queue.
#[test]
fn each_control_has_its_own_order() {
    let (m, sim) = up(&ender());
    let go = |x: f64| m.queue_move([Some(x), None, None], None, 60.0).unwrap();
    let set = |in_order: bool, v: [Option<f64>; 2]| {
        let by = OffsetCaller {
            in_order,
            ..OffsetCaller::new("")
        };
        m.motor_offset_set_controls_for(by, X, &v).unwrap();
    };
    go(20.0);
    m.wait_idle().unwrap();
    let controls = [gain(1.0), gain(0.0)].concat();
    m.motor_offset_install(X, Arc::new(TwoControls), &controls)
        .unwrap();
    m.motor_offset_trace(X, Some(1 << 21)).unwrap();
    let from = m.position().motors[X].usteps as f64;
    go(80.0);
    set(true, [Some(0.5), None]);
    go(140.0);
    set(false, [None, Some(1.0)]);
    assert_eq!(m.motor_offset_status(X).unwrap().controls, [0.5, 1.0]);
    m.wait_idle().unwrap();
    let t = m.motor_offset_take_trace(X).unwrap();
    let ms = |lo: f64, hi: f64| {
        let inside = |s: &&TraceSample| (lo..hi).contains(&((s.pos - from).abs() / 80.0));
        let all = t.iter().filter(inside).map(|s| 1e3 * s.offset / s.vel);
        all.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)))
    };
    let (a, b) = (ms(20.0, 59.0), ms(63.0, 110.0));
    println!("before the queued change {a:?} ms, after it {b:?} ms");
    assert!(
        (a.0 - 3.0).abs() < 0.01 && (a.1 - 3.0).abs() < 0.01,
        "{a:?}"
    );
    assert!(
        (b.0 - 2.5).abs() < 0.01 && (b.1 - 2.5).abs() < 0.01,
        "{b:?}"
    );
    at_rest_on_target(&m, &sim);
}

/// Controls asked for in order hold from the move queued after them, however
/// far ahead that is; one asked for at once goes before them and is not undone
/// by them; and a stop of the queue leaves the ones asked for last.
#[test]
fn controls_in_order_of_the_queue() {
    let (m, sim) = up(&ender());
    let in_order = |v: f64| {
        let by = OffsetCaller {
            in_order: true,
            ..OffsetCaller::new("")
        };
        m.motor_offset_set_controls_for(by, X, &[Some(v)]).unwrap();
        assert_eq!(m.motor_offset_status(X).unwrap().controls, [v]);
    };
    let w = Ripple::slow();
    let go = |x: f64| m.queue_move([Some(x), None, None], None, 60.0).unwrap();
    // The gains used, each with where the motor was at first, in mm of X.
    let seen = || {
        let mut out: Vec<(f64, f64)> = Vec::new();
        for s in m.motor_offset_take_trace(X).unwrap() {
            let full = w.at(1.0, s.pos, s.vel);
            let g = (s.offset / full * 1e6).round() / 1e6;
            if full.abs() > 0.5 && out.last().is_none_or(|l| l.0 != g) {
                out.push((g, s.pos));
            }
        }
        out
    };
    go(20.0);
    m.wait_idle().unwrap();
    m.motor_offset_install(X, w.clone(), &gain(1.0)).unwrap();
    m.motor_offset_trace(X, Some(1 << 21)).unwrap();
    // At rest: at once.
    in_order(0.9);
    let from = m.position().motors[X].usteps as f64;
    go(80.0);
    in_order(0.2);
    in_order(0.5);
    go(140.0);
    m.wait_idle().unwrap();
    let s = seen();
    assert_eq!(s.iter().map(|s| s.0).collect::<Vec<_>>(), [0.9, 0.5]);
    let mm = (s[1].1 - from).abs() / 80.0;
    // The ripple says it once it is large enough to.
    assert!((mm - 60.0).abs() < 0.5, "after {mm} mm");
    // The one asked for at once is the last word.
    go(80.0);
    go(50.0);
    in_order(0.2);
    m.motor_offset_set_controls(X, &[0.7]).unwrap();
    go(20.0);
    m.wait_idle().unwrap();
    assert!(seen().iter().all(|s| s.0 != 0.2));
    assert_eq!(m.motor_offset_status(X).unwrap().controls, [0.7]);
    // Dropped with the motion behind which it waited.
    go(80.0);
    go(140.0);
    in_order(0.3);
    m.clock().sleep(Duration::from_millis(300));
    m.stop_motion("the test").unwrap();
    let _ = seen();
    go(20.0);
    m.wait_idle().unwrap();
    assert_eq!(seen().iter().map(|s| s.0).collect::<Vec<_>>(), [0.3]);
    at_rest_on_target(&m, &sim);
}

/// The trace recorder keeps what it can hold and counts the rest.
#[test]
fn a_full_trace_drops_and_counts() {
    let (m, _sim) = up(&ender());
    m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
        .unwrap();
    m.motor_offset_trace(X, Some(100)).unwrap();
    m.queue_move([Some(150.0), None, None], None, 60.0).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(m.motor_offset_take_trace(X).unwrap().len(), 100);
    assert!(m.motor_offset_status(X).unwrap().trace_dropped > 1000);
}

/// Square walls and diagonal infill at `feed`.
fn walls_and_infill(m: &Machine, feed: f64) {
    let go = |x: f64, y: f64| m.queue_move([Some(x), Some(y), None], None, feed).unwrap();
    for k in 0..6 {
        let (a, b) = (40.0 + f64::from(k), 120.0 - f64::from(k));
        for (x, y) in [(b, a), (b, b), (a, b), (a, a)] {
            go(x, y);
        }
    }
    for k in 0..12 {
        let d = 3.0 * f64::from(k);
        go(50.0 + d, 50.0);
        go(50.0, 50.0 + d);
    }
}

/// Two turns of a circle of 5 mm in short chords.
fn circle(m: &Machine, feed: f64) {
    for k in 0..=360 {
        let a = f64::from(k) * PI / 90.0;
        let (x, y) = (80.0 + 5.0 * a.cos(), 80.0 + 5.0 * a.sin());
        m.queue_move([Some(x), Some(y), None], None, feed).unwrap();
    }
}

/// Outcome of a job: its planned duration, least queued motion of the
/// device, most segments a motor starts in 100 ms, the motors' learned
/// densities and the state of both stages.
struct Ran {
    planned: f64,
    least: f64,
    most: usize,
    densities: Vec<[f64; 4]>,
    st: [OffsetStatus; 2],
}

impl Ran {
    /// The larger share of the two motors' samples that was held back.
    fn held(&self) -> f64 {
        self.st
            .iter()
            .map(|s| s.held_back as f64 / s.evaluations.max(1) as f64)
            .fold(0.0, f64::max)
    }
}

/// Run `job` with `stage` on X and Y (`None`: plain).
fn run_job_on(
    cfg: &PrinterConfig,
    stage: Option<Arc<dyn MotorOffset>>,
    depth: usize,
    job: impl Fn(&Machine),
) -> Ran {
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.queue_depth = Some(depth);
    let (m, sim) = up_with(cfg, so);
    m.queue_move([Some(40.0), Some(40.0), None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    for i in [X, Y] {
        if let Some(s) = &stage {
            m.motor_offset_install(i, s.clone(), &[]).unwrap();
        }
    }
    let _ = m.take_captured_moves();
    let _ = m.take_captured_segments();
    job(&m);
    m.wait_idle().unwrap();
    at_rest_on_target(&m, &sim);
    let ms = m.motion_stats();
    // A job short enough to be committed at once is never measured.
    assert!(!ms.min_buffered.is_empty() && ms.min_buffered[0].is_finite());
    let st = [X, Y].map(|i| m.motor_offset_status(i).unwrap());
    if stage.is_some() {
        for s in &st {
            assert!(s.muted.is_none() && s.violations == 0, "{s:?}");
            assert!(s.evaluations > 1000 && s.base_segments > 0, "{s:?}");
        }
    }
    let segs = m.take_captured_segments();
    Ran {
        planned: m.take_captured_moves().iter().map(|c| c.run_duration).sum(),
        least: ms.min_buffered[0],
        most: [X, Y]
            .map(|i| most_starts(&segs, i, period_of(&m, i)))
            .into_iter()
            .max()
            .unwrap(),
        densities: m.seg_densities(),
        st,
    }
}

/// Most segments motor `i` starts in any 100 ms.
fn most_starts(segs: &[(usize, WireSegment)], i: usize, period: f64) -> usize {
    let (mut at, mut most) = (0.0, 0);
    let mut starts = std::collections::VecDeque::new();
    for (_, w) in segs.iter().filter(|(m, _)| *m == i) {
        starts.push_back(at);
        while at - starts[0] >= 0.1 {
            starts.pop_front();
        }
        most = most.max(starts.len());
        at += f64::from(w.duration) * period;
    }
    most
}

type Stage = (&'static str, Arc<dyn MotorOffset>);

/// `job` with each of `stages` on X and Y against the job without one: at
/// least 100 ms stay queued, no move is slower and the motors' own
/// densities are the same. Returns the shares held back.
fn compare(
    name: &str,
    cfg: &PrinterConfig,
    depth: usize,
    stages: &[Stage],
    job: impl Fn(&Machine),
) -> Vec<f64> {
    let plain = run_job_on(cfg, None, depth, &job);
    let mut held = Vec::new();
    for (stage, s) in stages {
        let r = run_job_on(cfg, Some(s.clone()), depth, &job);
        println!(
            "| {depth} | {stage} | {name} | {:.2} | {:.4} | {:.1} | {} | {:.0} % | {} |",
            plain.planned,
            r.planned / plain.planned,
            r.least * 1e3,
            r.most,
            r.held() * 100.0,
            r.st[0].switched.max(r.st[1].switched),
        );
        assert!(
            r.least >= 0.1,
            "{name}, {stage}: least queued {} s",
            r.least
        );
        assert!(
            (r.planned - plain.planned).abs() < 1e-6,
            "{name}, {stage}: slowed"
        );
        assert_eq!(r.densities, plain.densities, "{name}, {stage}: densities");
        held.push(r.held());
    }
    held
}

/// Ripples close to the share of the budget an install takes at `depth`.
fn ripples(depth: usize) -> Stage {
    let s = if depth >= 127 {
        short_ripples()
    } else {
        Ripple::new(&[(2.0, 64.0, 8000.0), (0.5, 32.0, 4800.0)])
    };
    ("ripples", s)
}

fn lead(ms: u32) -> Stage {
    let name = ["lead 0.5 ms", "lead 1 ms", "lead 2 ms"][ms as usize];
    let seconds = [5e-4, 1e-3, 2e-3][ms as usize];
    (name, Arc::new(Lead { seconds }))
}

/// Circles of `r` mm in chords of 2 degrees, at least 2.5 s of motion.
fn circles(m: &Machine, r: f64, feed: f64) {
    let turns = (2.5 * feed / (2.0 * PI * r)).ceil().max(2.0);
    for k in 0..=(turns * 180.0) as usize {
        let a = k as f64 * PI / 90.0;
        let (x, y) = (100.0 + r * a.cos(), 100.0 + r * a.sin());
        m.queue_move([Some(x), Some(y), None], None, feed).unwrap();
    }
}

fn circle_matrix(depth: usize, feeds: &[f64]) {
    for r in [2.5, 5.0, 10.0, 30.0] {
        for &feed in feeds {
            let name = format!("r {r}, {feed} mm/s");
            let stages = [ripples(depth), lead(1)];
            compare(&name, &ender(), depth, &stages, |m| circles(m, r, feed));
        }
    }
}

/// The jobs that need the most segments, one each (the `matrix_` tests,
/// which are on the list of slow tests, have the rest).
#[test]
fn dense_jobs_keep_the_queue_time_and_the_speed() {
    let tight = |m: &Machine| circles(m, 2.5, 100.0);
    let fast = |m: &Machine| circles(m, 5.0, 120.0);
    compare(
        "r 2.5, 100 mm/s",
        &ender(),
        127,
        &[ripples(127), lead(2)],
        tight,
    );
    compare("r 5, 120 mm/s", &ender(), 127, &[lead(1)], fast);
    let held = compare(
        "r 2.5, 100 mm/s",
        &ender(),
        64,
        &[ripples(64), lead(1)],
        tight,
    );
    assert!(held[1] > 0.1, "held back and counted: {held:?}");
}

#[test]
fn matrix_circles_at_full_depth_slow() {
    circle_matrix(127, &[25.0, 50.0]);
}

#[test]
fn matrix_circles_at_full_depth_fast() {
    circle_matrix(127, &[75.0, 100.0]);
}

#[test]
fn matrix_circles_at_depth_64_slow() {
    circle_matrix(64, &[25.0, 50.0]);
}

#[test]
fn matrix_circles_at_depth_64_fast() {
    circle_matrix(64, &[75.0, 100.0]);
}

/// Leads on the tightest and fastest circles, where the offset's own way
/// at each corner costs the most segments: they are held back for a part
/// of the job, which is counted.
#[test]
fn matrix_leads_on_tight_circles_are_held_back() {
    let mut most = 0.0f64;
    for depth in [127, 64] {
        for (r, feed) in [
            (1.0, 60.0),
            (2.5, 80.0),
            (2.5, 100.0),
            (5.0, 100.0),
            (5.0, 120.0),
        ] {
            let name = format!("r {r}, {feed} mm/s");
            let stages = [lead(0), lead(1), lead(2)];
            let held = compare(&name, &ender(), depth, &stages, |m| circles(m, r, feed));
            most = held.into_iter().fold(most, f64::max);
        }
    }
    assert!(most > 0.2, "{most}");
}

/// Ripples as close to the share of the budget as an install takes.
#[test]
fn matrix_ripples_near_the_share() {
    for (name, parts, feeds) in [
        (
            "0.2 mm to 66",
            vec![
                (2.0, 64.0, 130.0 * SPM),
                (1.0, 32.0, 110.0 * SPM),
                (0.5, 16.0, 66.0 * SPM),
            ],
            [50.0, 60.0],
        ),
        (
            "0.2 mm to 72",
            vec![
                (2.0, 64.0, 130.0 * SPM),
                (1.0, 32.0, 110.0 * SPM),
                (0.5, 16.0, 72.0 * SPM),
            ],
            [55.0, 65.0],
        ),
    ] {
        for r in [2.5, 5.0, 10.0] {
            for feed in feeds {
                let path = format!("r {r}, {feed} mm/s");
                let stage: Stage = (name, Ripple::new(&parts));
                compare(&path, &ender(), 127, &[stage], |m| circles(m, r, feed));
            }
        }
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Teeth `len` mm long, `step` mm apart (gap fill).
fn zigzag(m: &Machine, len: f64, step: f64, n: usize) {
    for k in 0..n {
        let y = if k % 2 == 0 { 60.0 } else { 60.0 + len };
        m.queue_move([Some(60.0 + step * k as f64), Some(y), None], None, 100.0)
            .unwrap();
    }
}

/// Chords of up to `max` mm in random directions and speeds.
fn wander(m: &Machine, seed: u64, n: usize, max: f64) {
    let mut r = Rng(seed);
    let (mut x, mut y, mut a) = (100.0f64, 100.0f64, 0.0f64);
    for _ in 0..n {
        a += (r.next() - 0.5) * if r.next() < 0.1 { 6.0 } else { 0.8 };
        let l = 0.05 + r.next() * r.next() * max;
        x = (x + l * a.cos()).clamp(40.0, 160.0);
        y = (y + l * a.sin()).clamp(40.0, 160.0);
        let feed = 100.0 * (0.4 + 0.6 * r.next());
        m.queue_move([Some(x), Some(y), None], None, feed).unwrap();
    }
}

fn short_moves(shaped: bool) {
    let mut cfg = ender();
    if shaped {
        two_shapers(&mut cfg);
    }
    for depth in [127, 64] {
        let stages = [ripples(depth), lead(1)];
        let on = |job: &str| format!("{job}{}", if shaped { ", shaped" } else { "" });
        compare(&on("zigzag 0.5 mm"), &cfg, depth, &stages, |m| {
            zigzag(m, 0.5, 0.05, 450);
        });
        compare(&on("zigzag 2 mm"), &cfg, depth, &stages, |m| {
            zigzag(m, 2.0, 0.1, 250);
        });
        compare(&on("random to 1 mm"), &cfg, depth, &stages, |m| {
            wander(m, 7, 600, 1.0);
        });
        compare(&on("random to 6 mm"), &cfg, depth, &stages, |m| {
            wander(m, 11, 250, 6.0);
        });
        compare(&on("walls, two circles"), &cfg, depth, &stages, |m| {
            walls_and_infill(m, 100.0);
            circle(m, 100.0);
            circle(m, 50.0);
        });
    }
}

#[test]
fn matrix_short_moves() {
    short_moves(false);
}

#[test]
fn matrix_short_moves_with_input_shaping() {
    short_moves(true);
}

/// Shapers of different length on X and Y, which cut the motion into many
/// short pieces.
fn two_shapers(cfg: &mut PrinterConfig) {
    for (a, kind, frequency) in [(0, ShaperKind::Mzv, 50.0), (1, ShaperKind::Zvd, 35.0)] {
        cfg.axes[a].input_shaper = Some(ShaperConfig {
            kind,
            frequency,
            damping: 0.1,
        });
    }
}

/// Ripples of 0.8, 0.4 and 0.2 mm on X and Y at 25 to 100 mm/s on walls
/// and infill, and a lead: applied throughout.
#[test]
fn walls_and_infill_are_corrected_throughout() {
    walls_at(&[100.0]);
}

#[test]
fn matrix_walls_and_infill() {
    walls_at(&[25.0, 50.0, 75.0]);
}

fn walls_at(feeds: &[f64]) {
    for &feed in feeds {
        let name = format!("walls, {feed} mm/s");
        let stages = [ripples(127), lead(1)];
        let held = compare(&name, &ender(), 127, &stages, |m| walls_and_infill(m, feed));
        assert_eq!(held, [0.0, 0.0], "{feed}");
    }
}

/// A stage whose offset stays at its full size down to the slowest speed.
struct Sticky;
impl MotorOffset for Sticky {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(3.0, 4000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        for (o, v) in out.iter_mut().zip(vel) {
            *o = if *v == 0.0 { 0.0 } else { 3.0f64.copysign(*v) };
        }
    }
}

/// An offset that does not go to zero as the motor stops is taken to zero
/// at `max_rate`: inside a run while the motor stands, and at its end,
/// however short the last move is. Never a fault, a violation or a rest
/// off target; never more than the reserve on top of the motion.
#[test]
fn an_offset_left_at_a_stop_settles() {
    // 3 microsteps at 4000/s: 0.75 ms, longer than the last moves here.
    for shaped in [false, true] {
        for last in [0.0125, 0.025, 0.05, 0.2, 1.0, 17.0] {
            let mut cfg = ender();
            if shaped {
                cfg.axes[0].input_shaper = Some(ShaperConfig {
                    kind: ShaperKind::Mzv,
                    frequency: 50.0,
                    damping: 0.1,
                });
            }
            let (m, sim) = up(&cfg);
            m.motor_offset_install(X, Arc::new(Sticky), &[]).unwrap();
            let _ = m.take_captured_segments();
            let start = usteps(&m, X);
            for k in 0..3 {
                let x = 60.0 + 17.0 * f64::from(k);
                m.queue_move([Some(x), None, None], None, 40.0).unwrap();
                m.queue_move([None, None, Some(10.0 + f64::from(k % 2))], None, 5.0)
                    .unwrap();
            }
            m.queue_move([Some(94.0 + last), None, None], None, 100.0)
                .unwrap();
            m.wait_idle().unwrap();
            let st = m.motor_offset_status(X).unwrap();
            assert!(st.evaluations > 0 && st.violations == 0, "{st:?}");
            at_rest_on_target(&m, &sim);
            let x = ticks(&m.take_captured_segments(), X, start);
            let motion = 100.0 * SPM * period_of(&m, X);
            let reserve = 4000.0 * period_of(&m, X);
            let p = peak(&x);
            assert!(p <= motion + reserve + 0.12, "{shaped} {last}: {p}");
        }
    }
}

/// Noise at 60 mm/s, from X = 120 mm on, that the install does not see (no
/// trial runs at that speed): as many segments as the fit can make.
fn noise(from: f64, amp: f64) -> Arc<dyn MotorOffset> {
    let b = OffsetBounds::new(3.0, 30_000.0, &[]);
    Arc::new(Of(b, move |p: f64, v: f64| {
        if p < from || (v.abs() - 60.0 * SPM).abs() > 1.0 {
            0.0
        } else if ((p * 7.13).sin() * 43_758.545).fract() > 0.0 {
            amp
        } else {
            -amp
        }
    }))
}

/// A stage that floods the queue is held back before the queued time
/// suffers, and the job goes on: also with the queue-time guarantee off,
/// where the planner itself has no budget. The state counts it and the
/// trace shows it.
#[test]
fn a_stage_that_floods_the_queue_is_held_back() {
    for (depth, guarantee) in [(127, 100), (64, 100), (64, 0)] {
        for amp in [0.3, 3.0] {
            let mut so = sim_opts([100.0, 100.0, 10.0]);
            so.queue_depth = Some(depth);
            let queue = QueueOptions {
                min_queue_time: Duration::from_millis(guarantee),
                ..QueueOptions::default()
            };
            let (m, sim) = up_queue(&ender(), so, queue);
            m.queue_move([Some(20.0), Some(100.0), None], None, 100.0)
                .unwrap();
            m.wait_idle().unwrap();
            let from = usteps(&m, X) as f64 + 100.0 * SPM;
            m.motor_offset_install(X, noise(from, amp), &[]).unwrap();
            assert!(m.motor_offset_status(X).unwrap().available < 500.0);
            m.motor_offset_trace(X, Some(1 << 18)).unwrap();
            let _ = m.take_captured_segments();
            let start = usteps(&m, X);
            for k in 0..4 {
                let x = if k % 2 == 0 { 180.0 } else { 20.0 };
                m.queue_move([Some(x), None, None], None, 60.0).unwrap();
            }
            m.wait_idle().unwrap();
            let segs = m.take_captured_segments();
            let most = most_starts(&segs, X, period_of(&m, X));
            let st = m.motor_offset_status(X).unwrap();
            let ms = m.motion_stats();
            let (all, held) = (st.evaluations, st.held_back);
            println!(
                "depth {depth}, guarantee {guarantee} ms, {amp}: least {:.1} ms, most {most}, held \
                 back {held} of {all}, {} times",
                ms.min_buffered[0] * 1e3,
                st.switched
            );
            assert!(ms.min_buffered[0] >= 0.1, "{:?}", ms.min_buffered);
            // What the queue keeps filled, a window and the ramps.
            assert!(most <= depth, "{most}");
            assert_eq!((st.violations, &st.muted), (0, &None), "{st:?}");
            assert!(held > all / 10 && held < all, "{st:?}");
            assert!(st.switched > 1, "{st:?}");
            at_rest_on_target(&m, &sim);
            let tr = m.motor_offset_take_trace(X).unwrap();
            assert_eq!(tr.len() as u64, all);
            assert_eq!(tr.iter().filter(|s| s.held_back).count() as u64, held);
            // Held back: the offset goes to zero and stays there.
            for w in tr.windows(2).filter(|w| w[0].held_back && w[1].held_back) {
                assert!(w[1].applied.abs() <= (w[0].applied.abs() - 2.99).max(0.0));
            }
            let (worst, _) = follow(&tr, &ticks(&segs, X, start));
            assert!(worst <= BOUND, "{worst}");
        }
    }
}

/// A violation outlives a fault and a homing, also of a stage that no
/// change of the reference mutes.
const VIOLATED: (Option<&str>, bool) = (Some("violation"), false);

/// Counts its calls, and sleeps `us` in those `when` picks. Does not use the
/// position.
struct Slow {
    clock: kiseki_time::Clock,
    us: std::sync::atomic::AtomicU64,
    calls: std::sync::atomic::AtomicU64,
    when: Box<dyn Fn(u64) -> bool + Send + Sync>,
}

impl Slow {
    fn new(m: &Machine, when: impl Fn(u64) -> bool + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            clock: m.clock().clone(),
            us: 0.into(),
            calls: 0.into(),
            when: Box::new(when),
        })
    }

    /// Slow by `us` per call from now on.
    fn arm(&self, us: u64) {
        self.calls.store(0, Relaxed);
        self.us.store(us, Relaxed);
    }
}

impl MotorOffset for Slow {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn uses_position(&self) -> bool {
        false
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        let n = self.calls.fetch_add(1, Relaxed);
        let us = self.us.load(Relaxed);
        if us > 0 && (self.when)(n) {
            self.clock.sleep(Duration::from_micros(us));
        }
        for (o, v) in out.iter_mut().zip(vel) {
            *o = if *v == 0.0 { 0.0 } else { 1.0 };
        }
    }
}

/// The Trident with ungrouped Z motors: X, Y and two of Z are the first
/// staged motors of the main board.
fn trident_ungrouped(name: &str) -> PrinterConfig {
    let role = "z \"z-front-left\" \"z-rear\" \"z-front-right\"\n";
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"));
    let text = text.unwrap();
    assert!(text.contains(role));
    config_text(
        name,
        &text.replace(role, &role.replace('\n', " group=#false\n")),
    )
}

/// A machine with `Slow` on `staged` motors, and what a job of `moves`
/// diagonal moves with it gives once it is slow by `us` in the calls `when`.
fn slow_job(
    cfg: &PrinterConfig,
    staged: usize,
    us: u64,
    moves: usize,
    when: impl Fn(u64) -> bool + Send + Sync + 'static,
) -> (Machine, SimPrinter, Vec<usize>, Result<(), MachineError>) {
    let (m, sim) = up(cfg);
    let mut motors = vec![X, Y];
    if staged > 2 {
        motors.extend(cfg.z_tilt.as_ref().unwrap().pivots.iter().map(|p| p.0));
    }
    motors.truncate(staged);
    m.queue_move([Some(20.0), Some(20.0), Some(10.0)], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    let s = Slow::new(&m, when);
    for &i in &motors {
        m.motor_offset_install(i, s.clone(), &[]).unwrap();
    }
    s.arm(us);
    let r = (0..moves)
        .try_for_each(|k| {
            let (at, z) = if k % 2 == 0 {
                (180.0, 14.0)
            } else {
                (20.0, 10.0)
            };
            m.queue_move([Some(at), Some(at - 1.0), Some(z)], None, 60.0)
        })
        .and_then(|()| m.wait_idle());
    (m, sim, motors, r)
}

fn violations(m: &Machine, motors: &[usize]) -> u64 {
    let n = |i: &usize| m.motor_offset_status(*i).unwrap().violations;
    motors.iter().map(n).sum()
}

/// A stage too slow for the motion thread is stopped and named, from the
/// first sample of a run or in the middle of one, and the machine does not
/// fault: neither a start in the past nor an underrun.
#[test]
fn a_slow_stage_is_stopped_by_name() {
    slow_stages(&[0], &[1000]);
    slow_stages(&[0, 150], &[40_000]);
}

#[test]
fn matrix_slow_stages() {
    slow_stages(&[0, 60, 150], &[5000, 20_000]);
    slow_stages(&[60, 400], &[10_000, 40_000]);
}

fn slow_stages(first: &[u64], times: &[u64]) {
    let (ender, trident) = (ender(), trident_ungrouped("stages-slow"));
    for (cfg, staged) in [(&ender, 1), (&ender, 2), (&trident, 4)] {
        for &from in first {
            for &us in times {
                let what = format!("{staged} motors, {us} us from call {from}");
                let (m, sim, motors, r) = slow_job(cfg, staged, us, 4, move |n| n >= from);
                let e = r.expect_err(&what);
                assert!(matches!(e, MachineError::Stopped(_)), "{what}: {e:?}");
                let e = e.to_string();
                assert!(e.contains("stage of stepper `"), "{what}: {e}");
                assert!(e.contains("too slow"), "{what}: {e}");
                m.wait_idle().unwrap();
                assert_eq!(m.state(), State::Ready, "{what}");
                assert_eq!(violations(&m, &motors), 1, "{what}: one is stopped");
                at_rest_on_target(&m, &sim);
            }
        }
    }
}

/// A single call that takes longer than the lead of a run faults the
/// machine, and the fault names the stage.
#[test]
fn a_fault_after_a_very_slow_call_names_the_stage() {
    for (us, from) in [(80_000, 0), (120_000, 0), (300_000, 100)] {
        let (m, _sim, motors, r) = slow_job(&ender(), 1, us, 2, move |n| n >= from);
        let e = r.unwrap_err();
        println!("{us} us from call {from}: {e}");
        assert!(
            us == 80_000 || matches!(e, MachineError::Faulted(_)),
            "{e:?}"
        );
        let e = e.to_string();
        assert!(e.contains("stage of stepper `stepper-x`: too slow"), "{e}");
        assert_eq!(violations(&m, &motors), 1);
        if m.state() != State::Ready {
            m.recover().unwrap();
        }
        m.home(&[]).unwrap();
        let st = m.motor_offset_status(X).unwrap();
        assert_eq!((st.muted.as_deref(), st.uses_position), VIOLATED);
    }
}

/// Interruptions of the motion thread inside the stages, at a run's start
/// and in the middle, stop nothing.
#[test]
fn interruptions_inside_the_stages_stop_nothing() {
    interruptions(&[
        (4000, &[10, 16]),
        (15_000, &[2, 8, 14]),
        (30_000, &[300, 310, 320]),
    ]);
}

#[test]
fn matrix_interruptions_inside_the_stages() {
    interruptions(&[
        (4000, &[0, 1]),
        (4000, &[0, 5, 10]),
        (4000, &[200, 206]),
        (4000, &[200, 206, 212]),
        (15_000, &[0, 3]),
        (30_000, &[300, 301]),
        (40_000, &[400]),
    ]);
}

fn interruptions(cases: &[(u64, &[u64])]) {
    let (ender, trident) = (ender(), trident_ungrouped("stages-interrupted"));
    for (cfg, staged) in [(&ender, 1), (&trident, 4)] {
        for &(us, at) in cases {
            let what = format!("{staged} motors, {us} us at {at:?}");
            let calls: Vec<u64> = at.to_vec();
            let (m, sim, motors, r) = slow_job(cfg, staged, us, 2, move |n| calls.contains(&n));
            r.expect(&what);
            assert_eq!(violations(&m, &motors), 0, "{what}");
            let least = m.motion_stats().min_buffered[0];
            assert!(least >= 0.1, "{what}: {least}");
            at_rest_on_target(&m, &sim);
        }
    }
}

/// The same at a run's start on a slow up-link, where the start's own
/// requests need all of the usual lead.
#[test]
fn an_interruption_at_the_start_on_a_slow_link_stops_nothing() {
    for up_ms in [2, 4, 6, 10] {
        for us in [16_000, 60_000] {
            let mut so = sim_opts([100.0, 100.0, 10.0]);
            so.delay_up = vec![Duration::from_millis(up_ms)];
            let (m, sim) = up_with(&ender(), so);
            let s = Slow::new(&m, |n| n == 3);
            m.motor_offset_install(X, s.clone(), &[]).unwrap();
            m.queue_move([Some(60.0), Some(60.0), None], None, 60.0)
                .unwrap();
            m.wait_idle().unwrap();
            s.arm(us);
            let r = m
                .queue_move([Some(120.0), Some(110.0), None], None, 60.0)
                .and_then(|()| m.wait_idle());
            r.unwrap_or_else(|e| panic!("up-link {up_ms} ms, {us} us: {e}"));
            assert_eq!(m.motor_offset_status(X).unwrap().violations, 0);
            at_rest_on_target(&m, &sim);
        }
    }
}

/// More time than the install allows, but no lateness: the print goes on.
#[test]
fn a_steady_stage_over_the_install_limit_finishes() {
    let (ender, trident) = (ender(), trident_ungrouped("stages-steady"));
    for (cfg, staged) in [(&ender, 1), (&trident, 4)] {
        for ns in [3000u64, 8000] {
            let (m, sim, motors, r) = slow_job(cfg, staged, ns * 64 / 1000, 3, |_| true);
            r.unwrap();
            assert_eq!(violations(&m, &motors), 0, "{staged} {ns}");
            assert!(m.motion_stats().min_buffered[0] >= 0.1);
            at_rest_on_target(&m, &sim);
        }
    }
}

/// Costs `ns(velocity, time since its first call)` per sample in calls as
/// while printing.
struct Costs<F> {
    clock: kiseki_time::Clock,
    since: std::sync::OnceLock<std::time::Instant>,
    samples: std::sync::atomic::AtomicU64,
    ns: F,
}

impl<F: Fn(f64, Duration) -> u64 + Send + Sync> Costs<F> {
    fn new(m: &Machine, ns: F) -> Arc<Self> {
        Arc::new(Self {
            clock: m.clock().clone(),
            since: std::sync::OnceLock::new(),
            samples: 0.into(),
            ns,
        })
    }
}

impl<F: Fn(f64, Duration) -> u64 + Send + Sync> MotorOffset for Costs<F> {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        let since = *self.since.get_or_init(|| self.clock.now());
        self.samples.fetch_add(vel.len() as u64, Relaxed);
        if vel.len() <= 64 {
            let ns = (self.ns)(vel[0].abs(), self.clock.elapsed(since));
            self.clock
                .sleep(Duration::from_nanos(ns * vel.len() as u64));
        }
        out.fill(0.0);
    }
}

/// The install times the stage at slow speeds too, and waits for a
/// processor that was clocked down or interrupted.
#[test]
fn the_install_times_every_speed_and_waits_for_the_processor() {
    let (m, _sim) = up(&ender());
    let slow = Costs::new(&m, |v, _| if v < 62.0 * SPM { 5000 } else { 0 });
    refused(
        m.motor_offset_install(X, slow, &[]),
        "5.00 us per sample at",
    );
    let slow = Costs::new(&m, |v, _| if v < 6.0 * SPM { 1500 } else { 0 });
    refused(
        m.motor_offset_install(X, slow, &[]),
        "1.50 us per sample at",
    );
    let slow = Costs::new(&m, |v, _| if v > 180.0 * SPM { 1500 } else { 0 });
    refused(
        m.motor_offset_install(X, slow, &[]),
        "1.50 us per sample at",
    );
    for wake in [0, 3, 10, 20, 40] {
        let wake = Duration::from_millis(wake);
        let s = Costs::new(&m, move |_, t| if t < wake { 1200 } else { 500 });
        m.motor_offset_install(X, s, &[]).unwrap();
    }
    let t = m.clock().now();
    let s = Costs::new(&m, |_, _| 1100);
    refused(m.motor_offset_install(X, s, &[]), "more than the 1 us");
    assert!(m.clock().elapsed(t) < Duration::from_millis(220));
    // Slower than any stage should be: the check still ends.
    let t = m.clock().now();
    let s = Costs::new(&m, |_, _| 5_000_000);
    refused(m.motor_offset_install(X, s, &[]), "5000.00 us per sample");
    assert!(m.clock().elapsed(t) < Duration::from_millis(2400));
}

/// A stage of `ns` per sample, whose calls `stalls` take `stall` longer:
/// the host did something else.
struct Stalled {
    clock: kiseki_time::Clock,
    ns: u64,
    stalls: Vec<u64>,
    stall: Duration,
    calls: std::sync::atomic::AtomicU64,
}

impl MotorOffset for Stalled {
    fn bounds(&self) -> OffsetBounds {
        OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        let n = self.calls.fetch_add(1, Relaxed);
        if vel.len() <= 64 {
            let own = Duration::from_nanos(self.ns * vel.len() as u64);
            let more = self.stalls.contains(&n).then_some(self.stall);
            self.clock.sleep(own + more.unwrap_or_default());
        }
        out.fill(0.0);
    }
}

/// Stalls of the host during the check, in any call, do not make a fast
/// stage slow, nor a slow one fast.
#[test]
fn a_stall_during_the_install_does_not_refuse_a_fast_stage() {
    let (m, _sim) = up(&ender());
    // Seven speeds of eight calls: a stall anywhere, and one in each of the
    // first tries of a speed.
    let mut cases: Vec<Vec<u64>> = [0, 1, 7, 8, 30, 55].map(|n| vec![n]).to_vec();
    cases.push(vec![0, 1, 2, 3]);
    cases.push(vec![0, 8, 9, 20, 40]);
    for stalls in cases {
        for ms in [1, 50, 300] {
            let s = |ns| {
                Arc::new(Stalled {
                    clock: m.clock().clone(),
                    ns,
                    stalls: stalls.clone(),
                    stall: Duration::from_millis(ms),
                    calls: 0.into(),
                })
            };
            let what = format!("{stalls:?}, {ms} ms");
            let r = m.motor_offset_install(X, s(500), &[]);
            assert!(r.is_ok(), "{what}: {r:?}");
            let e = m.motor_offset_install(X, s(1100), &[]).unwrap_err();
            assert!(e.to_string().contains("1.10 us per sample"), "{what}: {e}");
        }
    }
    // Together more than the 2 s, at different speeds or in one call: each
    // speed has its second try.
    for (stalls, ms) in [(vec![0, 9], 1100), (vec![0, 20], 1100), (vec![0], 2100)] {
        let s = Arc::new(Stalled {
            clock: m.clock().clone(),
            ns: 500,
            stalls: stalls.clone(),
            stall: Duration::from_millis(ms),
            calls: 0.into(),
        });
        let r = m.motor_offset_install(X, s, &[]);
        assert!(r.is_ok(), "{stalls:?}, {ms} ms: {r:?}");
    }
}

/// The install checks give a stage no more than about 1.6 million samples,
/// whatever it declares.
#[test]
fn the_install_checks_are_bounded() {
    struct Wide(Arc<std::sync::atomic::AtomicU64>, usize);
    impl MotorOffset for Wide {
        fn bounds(&self) -> OffsetBounds {
            let bands: Vec<Band> = (1..=self.1)
                .map(|k| Band {
                    max_speed: 1000.0 * k as f64,
                    ripple: 20_000.0,
                })
                .collect();
            OffsetBounds::new(1.0, 1000.0, &bands)
        }
        fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
            self.0.fetch_add(vel.len() as u64, Relaxed);
            out.fill(0.0);
        }
    }
    let (m, _sim) = up(&ender());
    let c = OffsetControl {
        min: 0.0,
        max: 1.0,
        value: 0.5,
    };
    for controls in [0, 1, 4, 8] {
        for bands in [0, 8] {
            let n = Arc::new(std::sync::atomic::AtomicU64::new(0));
            m.motor_offset_install(X, Arc::new(Wide(n.clone(), bands)), &vec![c; controls])
                .unwrap();
            let n = n.load(Relaxed);
            println!("{controls} controls, {bands} bands: {n} samples");
            assert!((300_000..1_700_000).contains(&n), "{controls} {bands}: {n}");
        }
    }
}

/// A long slow move is committed whole, but its stage is evaluated only as
/// far ahead as moves are committed: not a minute of samples while the
/// motion thread holds the machine lock.
#[test]
fn a_long_move_is_evaluated_as_it_runs() {
    let (m, sim) = up(&ender());
    m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
        .unwrap();
    m.queue_move([Some(20.0), None, None], None, 100.0).unwrap();
    m.wait_idle().unwrap();
    let start = usteps(&m, X);
    let _ = m.take_captured_segments();
    m.motor_offset_trace(X, Some(1 << 18)).unwrap();
    let first = m.motor_offset_status(X).unwrap().evaluations;
    m.queue_move([Some(130.0), None, None], None, 5.0).unwrap();
    let period = period_of(&m, X);
    let mut before = 0;
    for k in 0..10 {
        m.clock().sleep(Duration::from_millis(1000));
        let n = m.motor_offset_status(X).unwrap().evaluations - first;
        let ahead = (n as f64 * period) - f64::from(k + 1);
        assert!((0.0..0.3).contains(&ahead), "{ahead} s ahead");
        assert!(n > before);
        before = n;
    }
    m.wait_idle().unwrap();
    assert!(m.motion_stats().min_buffered[0] >= 0.1);
    let (worst, big) = follow(
        &m.motor_offset_take_trace(X).unwrap(),
        &ticks(&m.take_captured_segments(), X, start),
    );
    assert!(worst <= BOUND && big > 1.0, "{worst} {big}");
    at_rest_on_target(&m, &sim);
}

/// An offset is led to zero where the motor stands inside a run, whatever
/// the stage returns there: here one that is not zero at rest at exactly
/// the half microsteps a motor stands on, which the install does not try.
#[test]
fn no_offset_is_held_through_a_stop() {
    let (m, sim) = up(&ender());
    let b = OffsetBounds::new(3.0, 4000.0, &[]);
    let s = Of(b, |p: f64, v: f64| {
        if v != 0.0 || (p.abs().fract() - 0.5).abs() < 1e-9 {
            3.0
        } else {
            0.0
        }
    });
    m.queue_move([Some(100.0), None, None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    m.motor_offset_install(X, Arc::new(s), &[]).unwrap();
    let _ = m.take_captured_segments();
    let start = usteps(&m, X);
    m.queue_move([Some(120.0), None, None], None, 40.0).unwrap();
    m.queue_dwell(Duration::from_secs(1)).unwrap();
    m.queue_move([Some(140.0), None, None], None, 40.0).unwrap();
    m.wait_idle().unwrap();
    let x = ticks(&m.take_captured_segments(), X, start);
    let target = m.motor_targets([120.0, 100.0, 10.0]).unwrap()[X] as f64;
    let mid = &x[x.len() / 2 - 3000..x.len() / 2 + 3000];
    for v in mid {
        assert!((v - target - 0.5).abs() < 0.6, "{v} vs {target}");
    }
    assert!(m.motor_offset_status(X).unwrap().evaluations > 1000);
    at_rest_on_target(&m, &sim);
}

/// What is queued for the end of a run waits for the motors to stand,
/// also for the time an offset takes to go to zero there.
#[test]
fn actions_at_the_end_wait_for_the_offset_to_settle() {
    for shaped in [false, true] {
        let mut cfg = ender();
        if shaped {
            two_shapers(&mut cfg);
        }
        let (m, sim) = up(&cfg);
        // 40 microsteps at 1000/s: 40 ms.
        let b = OffsetBounds::new(40.0, 1000.0, &[]);
        let s = Of(b, |_, v: f64| if v == 0.0 { 0.0 } else { 40.0 });
        m.motor_offset_install(X, Arc::new(s), &[]).unwrap();
        let sim = Arc::new(sim);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        m.queue_move([Some(120.0), None, None], None, 60.0).unwrap();
        for _ in 0..2 {
            let (sim, seen) = (sim.clone(), seen.clone());
            m.queue_action(
                Duration::ZERO,
                Box::new(move |_| {
                    seen.lock().unwrap().push(sim.motor_steps());
                    Ok(())
                }),
            )
            .unwrap();
        }
        m.wait_idle().unwrap();
        let end = sim.motor_steps();
        assert_eq!(*seen.lock().unwrap(), [end.clone(), end], "{shaped}");
        at_rest_on_target(&m, &sim);
    }
}

/// Right after a halt the queue is dropped in a moment: a clear waits for
/// that instead of giving advice for a machine that prints.
#[test]
fn a_clear_right_after_a_halt_works() {
    for at in [1, 53, 180, 421, 900] {
        let (m, _sim) = up(&ender());
        m.motor_offset_install(X, Ripple::slow(), &gain(1.0))
            .unwrap();
        m.queue_move([Some(180.0), None, None], None, 60.0).unwrap();
        m.queue_move([Some(20.0), None, None], None, 60.0).unwrap();
        m.clock().sleep(Duration::from_millis(at));
        m.halt("test");
        assert!(matches!(m.state(), State::Faulted(_)));
        m.motor_offset_clear(X).unwrap();
        assert!(!m.motor_offset_status(X).unwrap().installed);
    }
}

/// A [`Lead`] that acts on the machine while it is checked (the machine is
/// not locked then), and that looks at the lock when it is dropped.
struct Meddler {
    /// It uses the position.
    uses: bool,
    m: std::sync::Weak<Machine>,
    during: fn(&Machine),
    /// Drops, and how many of them found the machine locked.
    drops: Arc<[std::sync::atomic::AtomicUsize; 2]>,
}

impl MotorOffset for Meddler {
    fn bounds(&self) -> OffsetBounds {
        (self.during)(&self.m.upgrade().unwrap());
        OffsetBounds::new(16.0, 4000.0, &[])
    }
    fn uses_position(&self) -> bool {
        self.uses
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], vel: &[f64], out: &mut [f64]) {
        for (o, v) in out.iter_mut().zip(vel) {
            *o = (0.0005 * v).clamp(-16.0, 16.0);
        }
    }
}

impl Drop for Meddler {
    fn drop(&mut self) {
        self.drops[0].fetch_add(1, Relaxed);
        if self.m.upgrade().is_some_and(|m| m.try_status().is_none()) {
            self.drops[1].fetch_add(1, Relaxed);
        }
    }
}

/// The drop of an instance is its author's code: it does not hold up what
/// waits for the machine, whether it is replaced, refused or cleared.
#[test]
fn a_stage_is_dropped_with_the_machine_unlocked() {
    let (m, _sim) = up(&ender());
    let m = Arc::new(m);
    let drops: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
    let install = |owner: &str| {
        let s = Meddler {
            uses: true,
            m: Arc::downgrade(&m),
            during: |_| {},
            drops: drops.clone(),
        };
        m.motor_offset_install_for(OffsetCaller::new(owner), X, None, Arc::new(s), &[])
    };
    let seen = || (drops[0].load(Relaxed), drops[1].load(Relaxed));
    install("p/s").unwrap();
    install("p/s").unwrap();
    assert_eq!(seen(), (1, 0));
    refused(install("p/t"), "the stage p/s is installed there");
    assert_eq!(seen(), (2, 0));
    m.motor_offset_clear(X).unwrap();
    assert_eq!(seen(), (3, 0));
}

/// The motor is released, or homed again, while the stage is checked: it was
/// made for a position reference that is gone, and nobody would mute it.
#[test]
fn a_reference_that_changes_during_the_check_refuses_the_install() {
    let (m, _sim) = up(&ender());
    let m = Arc::new(m);
    let uses = std::cell::Cell::new(true);
    let try_with = |during: fn(&Machine), r: Option<u64>| {
        let s = Meddler {
            uses: uses.get(),
            m: Arc::downgrade(&m),
            during,
            drops: Arc::default(),
        };
        m.motor_offset_install_for(OffsetCaller::new("p/s"), X, r, Arc::new(s), &[])
    };
    let changed = "position reference changed meanwhile";
    let release: fn(&Machine) = |m| {
        m.disable().unwrap();
        m.enable().unwrap();
    };
    let home_x: fn(&Machine) = |m| drop(m.home(&[Axis::X]).unwrap());
    let home_y: fn(&Machine) = |m| drop(m.home(&[Axis::Y]).unwrap());
    for during in [release, home_x] {
        refused(try_with(during, None), changed);
        assert!(!m.motor_offset_status(X).unwrap().installed);
        m.home(&[]).unwrap();
        // Over a stage that is there: that one is muted, not replaced.
        try_with(|_| {}, None).unwrap();
        refused(try_with(during, None), changed);
        assert!(m.motor_offset_status(X).unwrap().muted.is_some());
        m.home(&[]).unwrap();
        m.motor_offset_clear(X).unwrap();
    }
    // Another axis is none of its business.
    try_with(home_y, None).unwrap();
    // From before the call.
    let before = m.motor_reference_epoch(X).unwrap();
    try_with(|_| {}, Some(before)).unwrap();
    m.home(&[Axis::X]).unwrap();
    refused(try_with(|_| {}, Some(before)), changed);
    // Without the position it is made for no reference, and a motor that is
    // released when the check ends does not matter either.
    uses.set(false);
    for during in [release, home_x] {
        try_with(during, None).unwrap();
        try_with(during, Some(before)).unwrap();
        assert_eq!(m.motor_offset_status(X).unwrap().muted, None);
    }
    try_with(|m| m.disable().unwrap(), None).unwrap();
    m.enable().unwrap();
    uses.set(true);
    let r = try_with(|m| m.disable().unwrap(), None);
    assert!(matches!(r, Err(MachineError::State { .. })), "{r:?}");
}

/// A lead that does not use the position, says so in one of the two ways,
/// and remembers the largest position it was given.
struct Free {
    by_flag: bool,
    seen: Arc<std::sync::Mutex<f64>>,
}

const LEAD_S: f64 = 5e-4;

impl MotorOffset for Free {
    fn bounds(&self) -> OffsetBounds {
        let b = OffsetBounds::new(16.0, 4000.0, &[]);
        OffsetBounds {
            flags: u32::from(self.by_flag),
            ..b
        }
    }
    fn uses_position(&self) -> bool {
        // With the flag set this has no say.
        self.by_flag
    }
    fn eval(&self, _: u32, _: &[f64], pos: &[f64], vel: &[f64], out: &mut [f64]) {
        assert!(pos.len() == vel.len() && pos.len() == out.len());
        let most = pos.iter().fold(0.0f64, |a, p| a.max(p.abs()));
        let mut seen = self.seen.lock().unwrap();
        *seen = seen.max(most);
        for i in 0..out.len() {
            // Would break `max_offset` with any position of a job.
            out[i] = (LEAD_S * vel[i]).clamp(-16.0, 16.0) + pos[i];
        }
    }
}

/// What a stage without the position is given for it is 0, in the checks
/// and while printing, whatever it does with it. Only the bit that is known
/// is accepted.
#[test]
fn a_stage_without_the_position_is_given_none() {
    for by_flag in [false, true] {
        let (m, sim) = up(&ender());
        let seen = Arc::new(std::sync::Mutex::new(0.0));
        let s = Arc::new(Free {
            by_flag,
            seen: seen.clone(),
        });
        m.motor_offset_install(X, s, &[]).unwrap();
        m.motor_offset_trace(X, Some(1 << 18)).unwrap();
        let _ = m.take_captured_segments();
        let start = usteps(&m, X);
        m.queue_move([Some(180.0), None, None], None, 60.0).unwrap();
        m.queue_move([Some(20.0), None, None], None, 100.0).unwrap();
        m.wait_idle().unwrap();
        assert_eq!(*seen.lock().unwrap(), 0.0);
        // The trace has the true position, and the offset is right.
        let tr = m.motor_offset_take_trace(X).unwrap();
        assert!(tr.iter().any(|s| s.pos.abs() > 5000.0));
        let (worst, big) = follow(&tr, &ticks(&m.take_captured_segments(), X, start));
        assert!(worst <= BOUND && (big - 4.0).abs() < 0.1, "{worst} {big}");
        let st = m.motor_offset_status(X).unwrap();
        assert!(!st.uses_position && st.violations == 0, "{st:?}");
        at_rest_on_target(&m, &sim);
    }
    let (m, _sim) = up(&ender());
    let b = OffsetBounds {
        flags: 3,
        ..OffsetBounds::new(1.0, 1000.0, &[])
    };
    let r = m.motor_offset_install(X, Arc::new(Of(b, |_, _| 0.0)), &[]);
    refused(r, "flags 0x3): a newer Kiseki is needed");
}

/// Every kind of change of the position reference, with a stage that uses
/// the position on Y and one that does not on X: the first is muted, the
/// second goes on. Around each change the motors stand exactly where the
/// host has them, no homing move is corrected, no axis that is not homed
/// moves with an offset, and the offset begins again at zero.
#[test]
fn a_stage_without_the_position_stays_over_every_change() {
    stays_over(vec![
        ("homing", Box::new(|_, _| ()), "home"),
        (
            "release and enable",
            Box::new(|m, _| {
                m.disable().unwrap();
                m.enable().unwrap();
            }),
            "disable",
        ),
        (
            "failed homing",
            Box::new(|m, dead| {
                dead.store(true, Relaxed);
                m.home(&[Axis::Y, Axis::X]).unwrap_err();
                dead.store(false, Relaxed);
                // Far past the switch, where no frame stopped it: only the
                // first try backs off, so it is moved off by hand.
                let n = (0..40).position(|_| {
                    m.home(&[Axis::X]).is_ok() || {
                        m.force_move([Some(10.0), None, None], None).unwrap();
                        false
                    }
                });
                assert!(n.unwrap() > 0);
            }),
            "home",
        ),
        (
            "driver setup",
            Box::new(|m, _| {
                m.disable().unwrap();
                m.configure().unwrap();
                m.enable().unwrap();
            }),
            "disable",
        ),
        (
            "driver powered again",
            Box::new(|m, _| {
                for s in ["stepper-x", "stepper-y"] {
                    m.set_tmc_field(s, TmcField::Toff, 0).unwrap();
                    m.set_tmc_field(s, TmcField::Toff, 3).unwrap();
                }
            }),
            "driver setup",
        ),
    ]);
}

/// Such a stage is taken with the motors released as well, and is there for
/// the first move after the enable. One that uses the position is not. What
/// has to wait for the motion to end is told apart from other refusals.
#[test]
fn a_stage_without_the_position_is_installed_on_released_motors() {
    let (m, _sim) = up(&ender());
    let free = || {
        Arc::new(Free {
            by_flag: true,
            seen: Arc::default(),
        })
    };
    m.disable().unwrap();
    let e = m.motor_offset_install(X, Ripple::slow(), &gain(1.0));
    assert!(matches!(e, Err(MachineError::State { .. })), "{e:?}");
    m.motor_offset_install(X, free(), &[]).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    assert_eq!(m.motor_offset_status(X).unwrap().muted, None);
    m.queue_move([Some(60.0), None, None], None, 60.0).unwrap();
    let e = m.motor_offset_install(X, free(), &[]);
    assert!(matches!(e, Err(MachineError::NotAtRest(_))), "{e:?}");
    let e = m.motor_offset_clear(X);
    assert!(matches!(e, Err(MachineError::NotAtRest(_))), "{e:?}");
    m.wait_idle().unwrap();
    assert!(m.motor_offset_status(X).unwrap().evaluations > 0);
    m.halt("test");
    let e = m.motor_offset_install(X, free(), &[]);
    assert!(matches!(e, Err(MachineError::Faulted(_))), "{e:?}");
}

/// As above: a halt before the motion begins, while the offset grows, at
/// speed and at the turn.
#[test]
fn a_stage_without_the_position_stays_over_a_halt() {
    let halted = |ms: u64| -> Change {
        Box::new(move |m, _| {
            m.motor_offset_trace(X, Some(1 << 18)).unwrap();
            for x in [180.0, 20.0] {
                m.queue_move([Some(x), Some(x), None], None, 100.0).unwrap();
            }
            m.clock().sleep(Duration::from_millis(ms));
            let at = m.clock().now();
            m.halt("test");
            m.recover().unwrap();
            // The halt came while an offset was applied.
            let t = m.motor_offset_take_trace(X).unwrap();
            let last = t.iter().take_while(|s| s.at <= at).last();
            let applied = last.map_or(0.0, |s| s.applied.abs());
            assert_eq!(applied > 1.0, ms > 1, "{ms} ms: {applied}");
        })
    };
    let at = [1, 130, 300, 900, 1750].map(|ms| ("halt and recover", halted(ms), "fault"));
    stays_over(at.into());
}

/// What is done to the machine; the flag makes the switch of X dead.
type Change = Box<dyn Fn(&Machine, &std::sync::atomic::AtomicBool)>;

/// Each change with its name and why it mutes the stage on Y.
fn stays_over(changes: Vec<(&str, Change, &str)>) {
    for (what, change, why) in changes {
        let cfg = ender();
        let at = [100.0, 100.0, 10.0];
        let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts(at)).unwrap();
        let dead: Arc<[std::sync::atomic::AtomicBool; 2]> = Arc::default();
        crate::driver_reg::switches(&cfg, &sim, &dead, at);
        let opts = MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        };
        let m = Machine::start(cfg, links, opts).unwrap();
        m.enable().unwrap();
        m.home(&[]).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(0.0));
        let free = Free {
            by_flag: true,
            seen: seen.clone(),
        };
        m.motor_offset_install(X, Arc::new(free), &[]).unwrap();
        let lead = Arc::new(Lead { seconds: LEAD_S });
        m.motor_offset_install(Y, lead, &[]).unwrap();
        let status = |i| m.motor_offset_status(i).unwrap();
        let print = |to: f64| {
            m.queue_move([Some(to), Some(to), None], None, 100.0)?;
            m.wait_idle()
        };
        print(60.0).unwrap();
        at_rest_on_target(&m, &sim);
        let _ = m.try_take_offset_events();

        change(&m, &dead[0]);
        let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
        assert_eq!(sim.motor_steps(), host, "{what}");
        let before = [X, Y].map(|i| status(i).evaluations);
        if what != "homing" {
            let r = print(70.0);
            assert!(matches!(r, Err(MachineError::NotHomed { .. })), "{what}");
        }
        m.home(&[]).unwrap();
        let after = [X, Y].map(|i| status(i).evaluations);
        assert_eq!(after, before, "{what}: a homing move was corrected");
        at_rest_on_target(&m, &sim);
        assert_eq!(status(X).muted, None, "{what}");
        assert_eq!(status(Y).muted.as_deref(), Some(why), "{what}");
        // One event, about the stage that is off.
        let e = m.try_take_offset_events().unwrap();
        assert_eq!(e.len(), 1, "{what}: {e:?}");
        assert_eq!(e[0].steppers, ["stepper-y"], "{what}");

        m.motor_offset_trace(X, Some(1 << 18)).unwrap();
        let _ = m.take_captured_segments();
        let start = usteps(&m, X);
        print(80.0).unwrap();
        at_rest_on_target(&m, &sim);
        assert!(status(X).evaluations > after[X], "{what}");
        assert_eq!(status(Y).evaluations, after[Y], "{what}");
        let tr = m.motor_offset_take_trace(X).unwrap();
        let step = 4000.0 * period_of(&m, X) * 1.001;
        let mut last = 0.0;
        for s in &tr {
            assert!((s.applied - last).abs() <= step, "{what}: a jump");
            last = s.applied;
        }
        assert!(last.abs() <= step, "{what}: not zero at the end");
        let (worst, big) = follow(&tr, &ticks(&m.take_captured_segments(), X, start));
        assert!(worst <= BOUND, "{what}: {worst}");
        assert!(
            (big - LEAD_S * 100.0 / 2f64.sqrt() * SPM).abs() < 0.1,
            "{big}"
        );
        assert_eq!(*seen.lock().unwrap(), 0.0);
        drop(m);
        sim.stop();
    }
}

/// A stage without the position is taken off by a violation alone, and no
/// homing brings it back.
#[test]
fn a_violation_mutes_a_stage_without_the_position() {
    let (m, sim) = up(&ender());
    let b = OffsetBounds {
        flags: 1,
        ..OffsetBounds::new(1.0, 1000.0, &[])
    };
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let bad = armed.clone();
    let s = Of(b, move |_, v: f64| {
        let much = bad.load(Relaxed) && v.abs() > 4000.0;
        if much { 5.0 } else { 0.0 }
    });
    m.motor_offset_install(X, Arc::new(s), &[]).unwrap();
    armed.store(true, Relaxed);
    let r = m
        .queue_move([Some(20.0), None, None], None, 60.0)
        .and_then(|()| m.wait_idle());
    assert!(matches!(r, Err(MachineError::Stopped(_))), "{r:?}");
    m.wait_idle().unwrap();
    let state = || {
        let st = m.motor_offset_status(X).unwrap();
        (st.muted, st.evaluations)
    };
    let was = state();
    assert_eq!(was.0.as_deref(), Some("violation"));
    m.home(&[]).unwrap();
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.queue_move([Some(150.0), None, None], None, 60.0).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(state(), was);
    at_rest_on_target(&m, &sim);
}

/// Whether the caller is still the one is looked at when the change is
/// made, not when it was asked for.
#[test]
fn a_caller_that_was_replaced_changes_nothing() {
    let (m, _sim) = up(&ender());
    let asked = std::cell::Cell::new(0);
    let gone = || {
        asked.set(asked.get() + 1);
        Err("replaced".to_string())
    };
    let by = |allowed| OffsetCaller {
        owner: "p/s",
        on_behalf: None,
        tag: "",
        in_order: false,
        allowed,
    };
    refused(
        m.motor_offset_install_for(by(&gone), X, None, Ripple::slow(), &gain(1.0)),
        "stepper-x`: replaced",
    );
    assert!(!m.motor_offset_status(X).unwrap().installed);
    m.motor_offset_install_for(
        OffsetCaller::new("p/s"),
        X,
        None,
        Ripple::slow(),
        &gain(1.0),
    )
    .unwrap();
    refused(
        m.motor_offset_install_for(by(&gone), X, None, Ripple::slow(), &gain(0.5)),
        "replaced",
    );
    refused(
        m.motor_offset_set_controls_for(by(&gone), X, &[Some(0.5)]),
        "replaced",
    );
    refused(m.motor_offset_clear_for(by(&gone), X), "replaced");
    assert_eq!(asked.get(), 4);
    let st = m.motor_offset_status(X).unwrap();
    assert_eq!((st.installed, st.controls), (true, vec![1.0]));
    // Nor does another owner.
    let other = OffsetCaller::new("p/t");
    let taken = "the stage p/s is installed there";
    refused(
        m.motor_offset_set_controls_for(other, X, &[Some(0.5)]),
        taken,
    );
    refused(m.motor_offset_clear_for(other, X), taken);
    m.motor_offset_clear_for(by(&|| Ok(())), X).unwrap();
}

/// One event when an applied stage goes off, whatever number of motors it
/// is on, and none for a change that takes nothing off.
#[test]
fn every_mute_of_an_applied_stage_is_one_event() {
    let (m, _sim) = up(&ender());
    let events = || -> Vec<(String, String, OffsetChange)> {
        let e = m.try_take_offset_events().unwrap();
        let of = |e: OffsetEvent| (e.owner, e.steppers.join(" "), e.change);
        e.into_iter().map(of).collect()
    };
    let muted = |at: &str, why: &str| {
        let what = OffsetChange::Muted(why.into());
        vec![("p/s".to_string(), at.to_string(), what)]
    };
    let install = |i: usize| {
        let by = OffsetCaller::new("p/s");
        m.motor_offset_install_for(by, i, None, Ripple::slow(), &gain(1.0))
            .unwrap();
        let on = (
            "p/s".into(),
            m.motor_offsets()[i].0.clone(),
            OffsetChange::On,
        );
        assert_eq!(events(), [on]);
    };
    m.home(&[]).unwrap();
    assert_eq!(events(), []);
    install(X);
    install(Y);
    m.home(&[]).unwrap();
    assert_eq!(
        events(),
        [muted("stepper-x", "home"), muted("stepper-y", "home")].concat()
    );
    for _ in 0..3 {
        m.home(&[Axis::X]).unwrap();
        m.enable().unwrap();
    }
    assert_eq!(events(), []);
    install(X);
    install(Y);
    m.disable().unwrap();
    m.enable().unwrap();
    assert_eq!(events(), muted("stepper-x stepper-y", "disable"));
    m.motor_offset_clear(X).unwrap();
    m.motor_offset_clear(X).unwrap();
    let off = ("p/s".into(), "stepper-x".into(), OffsetChange::Off(None));
    assert_eq!(events(), [off]);
}

/// Pressure advance on the extruder with stages on X and Y, on moves that
/// extrude and moves that do not: the extruder's segments are those of the
/// job without stages, the queue keeps its time, no filament is lost.
#[test]
fn pressure_advance_runs_beside_the_stages() {
    let mut cfg = ender();
    two_shapers(&mut cfg);
    let x = cfg.extruder_mut().unwrap();
    (x.pressure_advance, x.pressure_advance_smooth_time) = (0.05, 0.04);
    let e = x.steppers[0];
    for (depth, stage) in [
        (127, ripples(127)),
        (127, lead(2)),
        (64, ripples(64)),
        (64, lead(2)),
    ] {
        let run = |staged: bool| {
            let mut so = sim_opts([100.0, 100.0, 10.0]);
            so.queue_depth = Some(depth);
            let (m, sim) = up_with(&cfg, so);
            for i in [X, Y] {
                if staged {
                    m.motor_offset_install(i, stage.1.clone(), &[]).unwrap();
                }
            }
            let _ = m.take_captured_segments();
            for k in 0..400 {
                let a = f64::from(k) * PI / 90.0;
                let (r, de) = if k % 100 < 80 {
                    (5.0, 0.01)
                } else {
                    (6.0, 0.0)
                };
                let to = [Some(100.0 + r * a.cos()), Some(100.0 + r * a.sin()), None];
                m.queue_move(to, (de > 0.0).then_some(de), 80.0).unwrap();
            }
            m.queue_move([None, None, None], Some(-0.5), 20.0).unwrap();
            m.queue_move([Some(60.0), Some(60.0), None], None, 100.0)
                .unwrap();
            m.wait_idle().unwrap();
            at_rest_on_target(&m, &sim);
            let least = m.motion_stats().min_buffered[0];
            assert!(least >= 0.1, "{depth} {}: {least}", stage.0);
            let t: f64 = m.take_captured_moves().iter().map(|c| c.run_duration).sum();
            let segs = m.take_captured_segments();
            (ticks(&segs, e, 0), t, sim.motor_steps()[e])
        };
        let (plain, staged) = (run(false), run(true));
        assert_eq!(plain.1, staged.1, "{depth} {}: slowed", stage.0);
        assert_eq!(plain.2, staged.2);
        // The stages may keep the device's motors standing a little longer.
        assert!(staged.0.len() >= plain.0.len());
        assert_eq!(staged.0[..plain.0.len()], plain.0[..], "{}", stage.0);
    }
}

/// Homing, probing, Z tilt and a bed mesh with stages installed on every
/// motor that can have one: the same results to the last digit, the stage
/// never asked, and what lost its position reference muted.
///
/// The last `G28` comes after a print path, which with stages ends a little
/// later (they keep the motors standing longer). The probe is on the
/// toolhead board, whose image looks at its inputs every 100 µs, so the
/// time a homing starts decides how far Z runs past the contact before the
/// trigger: up to one poll at 5 mm/s in the first approach and at 2 mm/s in
/// the second. Plain motors alone give corrections from 0 to 2 microsteps
/// when the same homing starts a few dozen microseconds later. So that
/// correction, and nothing else, may differ by those two polls.
#[test]
fn matrix_homing_probing_z_tilt_and_mesh_run_as_without_stages() {
    let cfg = trident_ungrouped("stages-levelling");
    let z: Vec<usize> = cfg
        .z_tilt
        .as_ref()
        .unwrap()
        .pivots
        .iter()
        .map(|p| p.0)
        .collect();
    // `free`: with stages that do not use the position, installed once.
    let run = |staged: bool, free: bool| {
        let so = SimOptions {
            bed_tilt: [0.0, 0.0008, -0.0006],
            ..sim_opts([150.0, 150.0, 50.0])
        };
        let (m, sim) = up_with(&cfg, so);
        let install = |motors: &[usize]| {
            for &i in motors.iter().filter(|_| staged) {
                if free && m.motor_offset_status(i).unwrap().installed {
                    continue;
                }
                let mut b = OffsetBounds::new(3.0, 1000.0, &[]);
                b.flags = u32::from(free);
                let s = Of(b, |_, v: f64| if v == 0.0 { 0.0 } else { 3.0 });
                m.motor_offset_install(i, Arc::new(s), &[]).unwrap();
            }
        };
        let evaluated = || -> u64 {
            let n = |i: &usize| m.motor_offset_status(*i).unwrap().evaluations;
            [X, Y].iter().chain(&z).map(n).sum()
        };
        let muted = |i: usize| m.motor_offset_status(i).unwrap().muted;
        install(&[X, Y]);
        install(&z);
        let mut out = Vec::new();
        out.push(format!("{:?}", m.home(&[Axis::Z]).unwrap()));
        assert_eq!(muted(X), None);
        assert_eq!(muted(z[0]).is_some(), staged && !free);
        install(&z);
        out.push(format!("{:?}", m.probe_point(100.0, 100.0).unwrap()));
        assert_eq!(muted(z[0]), None);
        out.push(format!("{:?}", m.z_tilt_adjust(&mut |_| {}).unwrap()));
        assert_eq!(
            muted(z[0]).is_some(),
            staged && !free,
            "Z tilt homes Z again"
        );
        assert_eq!(muted(X), None);
        install(&z);
        out.push(format!("{:?}", m.bed_mesh_calibrate(&mut |_| {}).unwrap()));
        assert_eq!(evaluated(), 0, "only the print path is corrected");
        // A print path over the mesh: X, Y and Z are all corrected.
        for k in 0..20 {
            let (x, y) = (60.0 + 9.0 * f64::from(k), [80.0, 120.0][k as usize % 2]);
            m.queue_move([Some(x), Some(y), Some(0.4)], None, 80.0)
                .unwrap();
        }
        m.wait_idle().unwrap();
        if staged {
            for i in [X, Y].iter().chain(&z) {
                let st = m.motor_offset_status(*i).unwrap();
                assert!(st.evaluations > 0 && st.violations == 0, "{i}: {st:?}");
            }
        }
        let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
        assert_eq!(sim.motor_steps(), host);
        out.push(format!("{host:?}"));
        let homed = m.home(&[]).unwrap();
        let corrections: Vec<f64> = homed.iter().map(|r| r.correction).collect();
        out.push(format!("{:?}", &corrections[..2]));
        assert_eq!(muted(X).is_some(), staged && !free);
        (out, corrections[2])
    };
    let z = cfg.axis(Axis::Z).homing.as_ref().unwrap();
    let polls = (z.speed + z.second_speed.unwrap()) * 100e-6;
    let (plain, plain_z) = run(false, false);
    for free in [false, true] {
        let (staged, staged_z) = run(true, free);
        assert_eq!(staged, plain, "without the position: {free}");
        let d = (staged_z - plain_z).abs();
        assert!(
            d <= polls,
            "free {free}: Z corrected by {staged_z}, plain {plain_z}"
        );
    }
}

/// Stops of every kind at many instants of a job in which the stages are
/// switched off and on all the time: the mirror stays exact, the motors
/// stand on their targets where the machine stays Ready, and the next job
/// runs. The end of the input (a pause) is the job's end at each length.
#[test]
fn stops_while_a_stage_is_switched() {
    stops_at(&[167, 401]);
}

#[test]
fn matrix_stops_while_a_stage_is_switched() {
    stops_at(&[3, 101, 140, 211, 304, 352, 433, 520]);
}

fn stops_at(instants: &[u64]) {
    let shapes = |m: &Machine, n: i32| -> Result<(), MachineError> {
        for k in 0..n {
            let a = f64::from(k) * PI / 90.0;
            let (x, y) = (100.0 + 2.5 * a.cos(), 100.0 + 2.5 * a.sin());
            m.queue_move([Some(x), Some(y), None], None, 100.0)?;
        }
        m.wait_idle()
    };
    let mut switched = 0;
    for (how, shaped) in (0..4).flat_map(|h| [(h, false), (h, true)]) {
        for &at in instants {
            let mut cfg = ender();
            if shaped {
                two_shapers(&mut cfg);
            }
            let mut so = sim_opts([102.5, 100.0, 10.0]);
            so.queue_depth = Some(64);
            let (m, sim) = up_with(&cfg, so);
            m.queue_move([Some(102.5), Some(100.0), None], None, 100.0)
                .unwrap();
            m.wait_idle().unwrap();
            for i in [X, Y] {
                m.motor_offset_install(i, lead(2).1, &[]).unwrap();
            }
            let m = Arc::new(m);
            let (m2, clk) = (m.clone(), m.clock().clone());
            let stopper = clk
                .spawn("stopper", move || {
                    m2.clock().sleep(Duration::from_millis(at));
                    match how {
                        // The queueing thread may have taken the message.
                        0 => drop(m2.stop_motion("cancel")),
                        1 => m2.abort(),
                        2 => m2.halt("estop"),
                        _ => {}
                    }
                })
                .unwrap();
            let r = shapes(&m, if how == 3 { at as i32 } else { 720 });
            stopper.join().unwrap();
            let _ = m.wait_idle();
            let what = format!("how {how}, shaped {shaped}, at {at}: {r:?}");
            if m.state() != State::Ready {
                assert!((1..3).contains(&how), "{what}");
                m.clear_abort_after_command();
                let _ = m.recover();
                let _ = m.configure();
                m.enable().unwrap();
                let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
                assert_eq!(sim.motor_steps(), host, "{what}");
                assert!(m.motor_offset_status(X).unwrap().muted.is_some());
                continue;
            }
            assert!(how != 3 || r.is_ok(), "{what}");
            at_rest_on_target(&m, &sim);
            let st = m.motor_offset_status(X).unwrap();
            assert_eq!(st.violations, 0, "{what}");
            switched += st.switched;
            m.clear_abort_after_command();
            shapes(&m, 90).unwrap();
            at_rest_on_target(&m, &sim);
        }
    }
    assert!(switched > 5, "{switched}");
}

/// Two stages that break their promise shortly after each other, the second
/// while the toolhead stops for the first: one stop and one error, both
/// counted, and the next job runs.
#[test]
fn a_second_violation_during_the_stop_is_one_stop() {
    for behind in [0.0, 0.2, 0.4, 0.6, 0.8] {
        let (m, sim) = up(&ender());
        let at = |i, mm: f64| usteps(&m, i) as f64 + mm * SPM;
        let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        for (i, from) in [(X, at(X, 20.0)), (Y, at(Y, 20.0 + behind))] {
            let b = OffsetBounds::new(1.0, 1000.0, &[]);
            let armed = armed.clone();
            let s = Of(b, move |p: f64, _| {
                if armed.load(Relaxed) && p > from {
                    5.0
                } else {
                    0.0
                }
            });
            m.motor_offset_install(i, Arc::new(s), &[]).unwrap();
        }
        // The install must not find them.
        armed.store(true, Relaxed);
        // A client that queues all the time takes the first error at once.
        let r = (1..=800)
            .try_for_each(|k| {
                let to = Some(100.0 + 0.1 * f64::from(k));
                m.queue_move([to, to, None], None, 60.0 * 2f64.sqrt())?;
                m.clock().sleep(Duration::from_millis(1));
                Ok(())
            })
            .and_then(|()| m.wait_idle());
        assert!(
            matches!(r, Err(MachineError::Stopped(_))),
            "{behind}: {r:?}"
        );
        m.wait_idle().unwrap();
        let v = [X, Y].map(|i| m.motor_offset_status(i).unwrap().violations);
        assert_eq!(v, [1, 1], "{behind}");
        m.queue_move([Some(60.0), Some(60.0), None], None, 60.0)
            .unwrap();
        m.wait_idle().unwrap();
        at_rest_on_target(&m, &sim);
    }
}
