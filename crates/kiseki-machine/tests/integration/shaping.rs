// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Input shaping and pressure advance on the simulator in virtual time
//! (`docs/host-architecture.md`, "Input shaping and pressure advance"):
//! the segments the devices receive are captured and evaluated with the
//! canonical evaluator, tick by tick.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::trajectory::{FitOptions, KINK_TOLERANCE};
use kiseki_machine::*;
use kiseki_motion_eval::{ONE, Segment, state_after};
use kiseki_proto::WireSegment;
use std::sync::Arc;

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    up_q(cfg, so, QueueOptions::default())
}

/// [`up`] with these queue options (segment capture turned on).
fn up_q(cfg: &PrinterConfig, so: &SimOptions, queue: QueueOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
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

fn shaper(kind: ShaperKind, frequency: f64) -> ShaperConfig {
    ShaperConfig {
        kind,
        frequency,
        damping: 0.1,
    }
}

/// The example printer with shapers and pressure advance set.
fn shaped(name: &str, x: ShaperKind, y: ShaperKind, advance: f64) -> PrinterConfig {
    let mut cfg = config(name);
    cfg.axes[0].input_shaper = Some(shaper(x, 47.0));
    cfg.axes[1].input_shaper = Some(shaper(y, 38.0));
    let e = cfg.extruder_mut().unwrap();
    e.pressure_advance = advance;
    e.pressure_advance_smooth_time = 0.02;
    cfg
}

fn e_index(m: &Machine) -> usize {
    m.config().extruder().unwrap().steppers[0]
}

fn e_spm(m: &Machine) -> f64 {
    m.config().steppers[e_index(m)].steps_per_mm()
}

/// Simulated motors, the host's mirror and the kinematic targets of the
/// queued pose agree exactly (E included).
fn check_all(m: &Machine, sim: &SimPrinter) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host mirror");
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    want[e_index(m)] = (q[3] * e_spm(m)).round() as i64;
    assert_eq!(host, want, "motors vs kinematic targets (E included)");
}

/// A small print: per layer a travel, an unretract, a circle perimeter, a
/// zig-zag infill with travels, a retraction.
fn print(m: &Machine, c: [f64; 2], r: f64, chords: usize, layers: usize) {
    let mut e = m.queued_pose().unwrap()[3];
    let ex = 0.033;
    for layer in 0..layers {
        let z = 0.2 + 0.2 * layer as f64;
        let start = [c[0] + r, c[1]];
        m.queue_move([Some(start[0]), Some(start[1]), Some(z + 0.4)], None, 150.0)
            .unwrap();
        m.queue_move([None, None, Some(z)], None, 10.0).unwrap();
        e += 0.8;
        m.queue_move([None, None, None], Some(e), 30.0).unwrap();
        let mut p = start;
        for i in 1..=chords {
            let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
            let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
            e += ex * ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 80.0)
                .unwrap();
            p = q;
        }
        for k in 0..10 {
            let y = c[1] - r * 0.6 + 0.12 * r * k as f64;
            let (x0, x1) = (c[0] - r * 0.6, c[0] + r * 0.6);
            let (a, b) = if k % 2 == 0 { (x0, x1) } else { (x1, x0) };
            m.queue_move([Some(a), Some(y), None], None, 150.0).unwrap();
            e += ex * (b - a).abs();
            m.queue_move([Some(b), Some(y), None], Some(e), 100.0)
                .unwrap();
        }
        e -= 0.8;
        m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    }
}

/// Seconds per motion tick of the device that drives motor `i`.
fn tick_period(m: &Machine, i: usize) -> f64 {
    let name = m.position().motors[i].device.clone();
    let d = m
        .config()
        .devices
        .iter()
        .position(|d| d.name == name)
        .unwrap();
    m.with_devices(|devs, _| f64::from(devs[d].info.caps.motion_tick_ticks) / devs[d].clock.rate)
}

/// The position of motor `i` (microsteps, relative to where it stood)
/// after every motion tick of the captured segments, evaluated with the
/// canonical evaluator. Element 0 is the start.
fn trace(segs: &[(usize, WireSegment)], i: usize) -> Vec<f64> {
    let mut pos: i128 = i128::from(ONE / 2);
    let start = pos;
    let mut out = vec![0.0];
    for (_, w) in segs.iter().filter(|(m, _)| *m == i) {
        let s = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        for k in 1..=w.duration {
            let st = state_after(pos, &s, k).unwrap();
            out.push((st.position - start) as f64 / ONE as f64);
        }
        pos = state_after(pos, &s, w.duration).unwrap().position;
    }
    out
}

/// Vibration amplitude (same unit as `u`) of a mode `f` Hz, damping
/// `zeta`, driven by the position command `u` (one value per `dt`), at
/// the end of the command: `y'' = -2 ζ ω y' - ω² (y - u)`, RK4 with the
/// command linear between samples.
fn residual_amplitude(u: &[f64], dt: f64, f: f64, zeta: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * f;
    let acc = |y: f64, v: f64, u: f64| -2.0 * zeta * w * v - w * w * (y - u);
    let (mut y, mut v) = (u[0], 0.0);
    for p in u.windows(2) {
        let (u0, um, u1) = (p[0], (p[0] + p[1]) / 2.0, p[1]);
        let (k1y, k1v) = (v, acc(y, v, u0));
        let (k2y, k2v) = (
            v + dt / 2.0 * k1v,
            acc(y + dt / 2.0 * k1y, v + dt / 2.0 * k1v, um),
        );
        let (k3y, k3v) = (
            v + dt / 2.0 * k2v,
            acc(y + dt / 2.0 * k2y, v + dt / 2.0 * k2v, um),
        );
        let (k4y, k4v) = (v + dt * k3v, acc(y + dt * k3y, v + dt * k3v, u1));
        y += dt / 6.0 * (k1y + 2.0 * k2y + 2.0 * k3y + k4y);
        v += dt / 6.0 * (k1v + 2.0 * k2v + 2.0 * k3v + k4v);
    }
    let d = y - u[u.len() - 1];
    let wd = w * (1.0 - zeta * zeta).sqrt();
    (d * d + ((v + zeta * w * d) / wd).powi(2)).sqrt()
}

#[test]
fn shaped_prints_end_exactly_on_every_target() {
    for (name, start) in [
        ("ender3-skr-mini-test-fixture.kdl", [100.0, 100.0, 20.0]),
        ("corexy-4z-ebb36.kdl", [150.0, 150.0, 20.0]),
    ] {
        let mut ends = Vec::new();
        for on in [false, true] {
            let cfg = if on {
                shaped(name, ShaperKind::Mzv, ShaperKind::Zv, 0.04)
            } else {
                config(name)
            };
            let mut so = sim_opts(start);
            if name.starts_with("corexy") {
                so.drift_ppm = vec![95.0, -120.0];
                so.can_bus = true;
            }
            let (m, sim) = up(&cfg, &so);
            assert_eq!(m.shaping().active(), on);
            let t0 = m.clock().now();
            print(&m, [start[0] + 10.0, start[1] + 10.0], 15.0, 120, 2);
            m.wait_idle().unwrap();
            let st = m.motion_stats();
            println!(
                "{name} shaping {on}: {:.2} s, {} moves, {} segments ({} merged), worst end error {:.4} ustep, min buffered {:?}, below guarantee {:?}",
                m.clock().elapsed(t0).as_secs_f64(),
                st.moves,
                st.generated,
                st.merged,
                st.worst_end_error,
                st.min_buffered,
                st.below_guarantee,
            );
            assert_eq!(m.state(), State::Ready);
            check_all(&m, &sim);
            assert!(st.worst_end_error < 0.01, "{}", st.worst_end_error);
            ends.push(sim.motor_steps());
            m.shutdown().unwrap();
        }
        assert_eq!(ends[0], ends[1], "{name}: final motor positions");
    }
}

/// FNV-1a over the text of every segment request the simulated device
/// received (motor, stream start, segment).
fn stream_digest(sim: &SimPrinter, from: usize) -> (usize, u64) {
    let log = sim.device(0).outputs().segment_log;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for entry in &log[from..] {
        for b in format!("{entry:?}").bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    (log.len() - from, h)
}

/// The segment stream of [`print`] on the Ender example without shaping,
/// as the simulated device receives it, with the generator before the
/// cubic fit ([`FitOptions::LEGACY`]): (requests, digest). Recorded on
/// `main` at 52047a78, the code before input shaping and pressure advance
/// existed (422, 0x5212_eb76_b7e9_57b5), with this file's `print` and
/// [`stream_digest`] (the helpers use nothing that the branch added).
/// Re-recorded on the `periph` branch (fix round): the stream depends on
/// the host's request timing in virtual time, and that branch adds host
/// traffic that has nothing to do with shaping (one position read per
/// motor at connect to seed the motor fans, a fan duty resent every 5 s);
/// the print is the same moves, only the segment boundaries moved with the
/// clock (every motor still ends exactly on target: `check_all`).
/// Re-recorded on the `eddyprep` branch (ksk-qp36): Z homing by the
/// probe at bring-up now approaches in 1 mm steps with a reading between
/// them, which shifts the host's virtual-time clock before the print; the
/// print is the same moves, only the segment boundaries moved
/// (`check_all` still holds). Again in its fix round: shorter steps near
/// the trigger height (`approach_step_at`), same cause. Again in the
/// ksk-qung fix round: the host-loss timeout request moved from the
/// connect to the end of the bring-up (after the driver setup), same cause
/// (with the old order the old digests still come out).
/// Again for ksk-23tv: every clock sample now waits a random 0 to 1 ms
/// (seeded) and the clock model fits other samples, which moves the
/// host's request timing, same cause (the request count moved from 425
/// to 424; in the ksk-23tv fix round back to 425).
/// Again for K-355: a triggered move that ends with no trigger now asks
/// the sensor device for its group list before the disarm (one round
/// trip), which shifts the host's request timing after the bring-up's
/// homing, same cause (the request count moved from 425 to 428).
/// Again for K-841: bring-up reads each device's motor groups (one round
/// trip per device), which shifts the eddy Z homing as above.
/// Again for K-1203: Z homing's move to its `xy-position` runs at the X/Y
/// homing speed, which shifts the eddy Z homing as above (the request
/// count moved from 428 to 425).
/// Again for the default Z hop (K-1577), which shifts the eddy Z homing as
/// above: the old value still comes out with `hop 0`.
const LEGACY_STREAM: (usize, u64) = (422, 0x624d_9a5e_e088_3aad);

/// The same stream with the default fit (corner tolerance tied to the
/// merge tolerance, cubic fit; user decision 2026-11-30). Re-recorded
/// deliberately on the `queuefit` branch: the segmentation changed, the
/// moves did not ([`fitted_stream_stays_within_the_bound_of_the_exact_one`]
/// checks the trajectory against the exact stream).
/// Re-recorded on the `eddyprep` branch (ksk-qp36): Z homing by the
/// probe at bring-up now approaches in 1 mm steps with a reading between
/// them, which shifts the host's virtual-time clock before the print; the
/// print is the same moves, only the segment boundaries moved
/// (`check_all` still holds). Again in its fix round: shorter steps near
/// the trigger height (`approach_step_at`), same cause. Again in the
/// ksk-qung fix round: the host-loss timeout request moved from the
/// connect to the end of the bring-up (after the driver setup), same cause
/// (with the old order the old digests still come out). Again for
/// ksk-23tv: clock samples dithered by 0 to 1 ms and a new clock fit,
/// same cause (the request count moved from 344 to 346; re-recorded in
/// its fix round, same cause). Again for K-355 (the group-list round trip
/// before a no-trigger disarm), same cause.
/// Again for K-841: bring-up reads each device's motor groups (one round
/// trip per device), which shifts the eddy Z homing as above.
/// Again for K-1203: Z homing's move to its `xy-position` runs at the X/Y
/// homing speed, which shifts the eddy Z homing as above.
/// Again for the default Z hop (K-1577), which shifts the eddy Z homing as
/// above: the old value still comes out with `hop 0`.
const UNSHAPED_STREAM: (usize, u64) = (344, 0xe2ad_4456_0596_b701);

/// [`LEGACY_STREAM`] and [`UNSHAPED_STREAM`] were recorded with the SKR's
/// device at 20 kHz (500 simulator ticks per motion tick). Since the G0
/// burst firmware runs at 10 kHz (user decision 2026-11-30) the simulated
/// SKR does too; these two pins keep checking the generators bit for bit
/// at the tick they were recorded at, and [`UNSHAPED_STREAM_10K`] pins the
/// default fit at the SKR's real tick.
const PINNED_TICK: Option<u32> = Some(500);

/// [`UNSHAPED_STREAM`]'s job at the G0 burst firmware's 10 kHz (the
/// simulated SKR's default since 2026-11-30). Recorded deliberately on the
/// `tick10k` branch: the same moves on a 100 us grid instead of 50 us, so
/// the segment boundaries differ (the digest changes; the request count
/// happens to stay 344); every motor still ends exactly on target
/// (`check_all`).
/// Re-recorded on the `eddyprep` branch (ksk-qp36): Z homing by the
/// probe at bring-up now approaches in 1 mm steps with a reading between
/// them, which shifts the host's virtual-time clock before the print; the
/// print is the same moves, only the segment boundaries moved
/// (`check_all` still holds). Again in its fix round: shorter steps near
/// the trigger height (`approach_step_at`), same cause. Again in the
/// ksk-qung fix round: the host-loss timeout request moved from the
/// connect to the end of the bring-up (after the driver setup), same cause
/// (with the old order the old digests still come out). Again for
/// ksk-k3gr: the far part of the probe approach is one continuous move to
/// the range entry height, same cause (all three digests; the legacy
/// stream's request count moved from 424 to 425 with it). Again for
/// ksk-23tv: clock samples dithered by 0 to 1 ms and a new clock fit,
/// same cause (re-recorded in its fix round, same cause). Again for K-355
/// (the group-list round trip before a no-trigger disarm), same cause.
/// Again for K-841: bring-up reads each device's motor groups (one round
/// trip per device), which shifts the eddy Z homing as above.
/// Again for K-1203: Z homing's move to its `xy-position` runs at the X/Y
/// homing speed, which shifts the eddy Z homing as above.
/// Again for the default Z hop (K-1577), which shifts the eddy Z homing as
/// above: the old value still comes out with `hop 0`.
const UNSHAPED_STREAM_10K: (usize, u64) = (344, 0x4895_2cd6_5eba_9066);

/// A segment request as the simulated device logs it (motor, stream
/// start, segment).
type Request = (u8, bool, WireSegment);

/// [`print`] on the Ender example without shaping, optionally with the
/// settings turned on and off again first: the stream digest and the
/// segment requests the device received (motor, stream start, segment).
fn unshaped_run(test: &str, queue: QueueOptions, toggled: bool) -> ((usize, u64), Vec<Request>) {
    unshaped_run_at(test, queue, toggled, PINNED_TICK)
}

/// [`unshaped_run`] at `motion_tick_ticks` (`None`: the board's firmware
/// tick, 10 kHz on the SKR).
fn unshaped_run_at(
    test: &str,
    queue: QueueOptions,
    toggled: bool,
    motion_tick_ticks: Option<u32>,
) -> ((usize, u64), Vec<Request>) {
    // The stream was recorded without the example's LED strip.
    let mut cfg = config_without_neopixels(test, "ender3-skr-mini-test-fixture.kdl");
    // The recorded streams date from when the example's Z stepper was
    // `invert-direction #true`; the example has since been corrected for
    // the real printer (2026-12-02), so pin the recorded direction here.
    let mut z_steppers = 0;
    for s in cfg
        .steppers
        .iter_mut()
        .filter(|s| crate::common::role_moves(s.drives, Axis::Z))
    {
        s.invert = true;
        z_steppers += 1;
    }
    assert!(z_steppers > 0, "the example has no Z stepper");
    // Recorded before eddy Z homing's move to the `xy-position` was
    // guarded (eddy travel guard slice 2): the guard's arming shifts every
    // time after homing, so it is off here (this pins the planner).
    cfg.probing.guard.off = true;
    let mut so = sim_opts([100.0, 100.0, 20.0]);
    so.record_segments = true;
    so.motion_tick_ticks = motion_tick_ticks;
    let (m, sim) = up_q(&cfg, &so, queue);
    if toggled {
        m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Zvd, 40.0)))
            .unwrap();
        m.set_pressure_advance(Some(0.08), Some(0.01)).unwrap();
        assert!(m.shaping().active());
        m.set_input_shaper(Axis::X, None).unwrap();
        m.set_pressure_advance(Some(0.0), None).unwrap();
        assert!(!m.shaping().active());
    }
    m.take_captured_segments();
    let n0 = sim.device(0).outputs().segment_log.len();
    print(&m, [110.0, 110.0], 15.0, 90, 1);
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    let digest = stream_digest(&sim, n0);
    println!(
        "toggled {toggled}: {} requests, digest {:#018x}",
        digest.0, digest.1
    );
    let segs = sim.device(0).outputs().segment_log[n0..].to_vec();
    m.shutdown().unwrap();
    (digest, segs)
}

/// With shaping off the planner's pieces go to the segment generators
/// untouched: the device receives, bit for bit, the recorded stream
/// ([`UNSHAPED_STREAM`]), both on a machine that never had the settings
/// and on one where they were turned on and off again at run time.
#[test]
fn disabled_shaping_sends_the_recorded_unshaped_stream() {
    let mut runs = Vec::new();
    for toggled in [false, true] {
        let (digest, segs) = unshaped_run("unshaped-stream", QueueOptions::default(), toggled);
        assert_eq!(digest, UNSHAPED_STREAM, "toggled {toggled}");
        runs.push(segs);
    }
    assert!(runs[0].len() > 200);
    assert_eq!(runs[0], runs[1]);
}

/// The default fit at the SKR's real tick (10 kHz): the recorded stream
/// [`UNSHAPED_STREAM_10K`].
#[test]
fn unshaped_stream_at_the_g0_burst_tick() {
    let (digest, _) = unshaped_run_at("unshaped-10k", QueueOptions::default(), false, None);
    assert_eq!(digest, UNSHAPED_STREAM_10K);
}

/// [`FitOptions::LEGACY`] is the generator before the cubic fit, bit for
/// bit: it sends the stream recorded with that code ([`LEGACY_STREAM`]).
#[test]
fn legacy_fit_sends_the_stream_recorded_before_the_cubic_fit() {
    let q = QueueOptions {
        fit: FitOptions::LEGACY,
        ..QueueOptions::default()
    };
    let (digest, _) = unshaped_run("legacy-stream", q, false);
    assert_eq!(digest, LEGACY_STREAM);
}

/// The default fit over the pinned job against the exact stream (the
/// generator before, merge tolerance 0): every motor, at every motion
/// tick, within the stated bound (`docs/motion.md` "Error bounds": merge
/// tolerance plus `KINK_TOLERANCE`, plus the exact stream's own
/// `KINK_TOLERANCE` and rounding), and fewer segments. The segment-rate
/// speed limit is off in both runs: it plans from the segment density, so
/// with it the two runs would plan different speeds (the same path).
#[test]
fn fitted_stream_stays_within_the_bound_of_the_exact_one() {
    let same_plan = QueueOptions {
        min_queue_time: std::time::Duration::ZERO,
        link_fraction: 0.0,
        ..QueueOptions::default()
    };
    let exact = QueueOptions {
        fit: FitOptions::LEGACY,
        merge_tolerance: Some(0.0),
        ..same_plan
    };
    let (_, ex) = unshaped_run("exact-stream", exact, false);
    let (_, fitted) = unshaped_run("fitted-stream", same_plan, false);
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let tol = cfg.devices[0].merge_tolerance;
    let bound = tol + 2.0 * KINK_TOLERANCE + 2e-3;
    // Per motor, per stream (a run): positions after every tick.
    let streams = |log: &[Request], i: u8| -> Vec<Vec<f64>> {
        let mut out: Vec<Vec<(usize, WireSegment)>> = Vec::new();
        for (m, start, w) in log.iter().filter(|(m, _, _)| *m == i) {
            if *start || out.is_empty() {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().push((usize::from(*m), *w));
        }
        out.iter().map(|s| trace(s, usize::from(i))).collect()
    };
    let motors = 1 + ex.iter().map(|(i, _, _)| *i).max().unwrap();
    let mut worst = 0.0f64;
    for i in 0..motors {
        let (a, b) = (streams(&ex, i), streams(&fitted, i));
        assert_eq!(a.len(), b.len(), "motor {i}: streams");

        for (sa, sb) in a.iter().zip(&b) {
            assert_eq!(sa.len(), sb.len(), "motor {i}: ticks");
            // The same whole microstep at the end (the fraction is the
            // end segment's rounding, below 2^-12; rounded, not floored:
            // an end just below a whole microstep floors one lower,
            // eddyprep fix round).
            let (ea, eb) = (sa[sa.len() - 1], sb[sb.len() - 1]);
            assert_eq!(ea.round(), eb.round(), "motor {i}: end position");
            assert!((ea - eb).abs() < 2.0 / 4096.0, "motor {i}: {ea} vs {eb}");
            for (x, y) in sa.iter().zip(sb) {
                worst = worst.max((x - y).abs());
            }
        }
    }
    let count = |s: &[Request]| s.len();
    let cubic = fitted.iter().filter(|(_, _, w)| w.d3 != 0).count();
    let one = |s: &[Request]| s.iter().filter(|(_, _, w)| w.duration == 1).count();
    println!(
        "exact {} segments ({} 1-tick), fitted {} ({} 1-tick, {cubic} cubic); worst |fitted - exact| {worst:.4} ustep, bound {bound:.4}",
        count(&ex),
        one(&ex),
        count(&fitted),
        one(&fitted)
    );
    assert!(worst <= bound, "{worst} > {bound}");
    assert!(count(&fitted) < count(&ex));
}

/// The residual vibration of a simulated resonant mode driven by the X
/// motor's actual wire trajectory: every shaper set to the mode's
/// frequency removes it; without one (or far off frequency) it rings.
#[test]
fn shaper_removes_the_residual_vibration_of_its_mode() {
    let (f, zeta) = (47.0, 0.1);
    let run = |sh: Option<ShaperConfig>| -> f64 {
        let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
        cfg.axes[0].input_shaper = sh;
        let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
        m.queue_move([Some(100.0), Some(100.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        m.take_captured_segments();
        // 2000 mm/s^2 to 150 mm/s: ramps of 75 ms, 3.5 periods of the mode.
        m.queue_move([Some(160.0), None, None], None, 150.0)
            .unwrap();
        m.wait_idle().unwrap();
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let u = trace(&segs, 0);
        let spm = spm(&cfg, Axis::X);
        assert_eq!((u[u.len() - 1].abs() / spm).round(), 60.0);
        let a = residual_amplitude(&u, tick_period(&m, 0), f, zeta) / spm;
        m.shutdown().unwrap();
        a
    };
    let plain = run(None);
    println!("unshaped residual {:.4} mm", plain);
    assert!(plain > 0.01, "the move must excite the mode: {plain}");
    for (kind, _) in ShaperKind::ALL {
        let a = run(Some(ShaperConfig {
            kind,
            frequency: f,
            damping: zeta,
        }));
        println!("{kind:?} residual {a:.6} mm ({:.2} %)", 100.0 * a / plain);
        assert!(a < 0.02 * plain, "{kind:?}: {a} vs {plain}");
    }
    // A shaper for another resonance does much less.
    let off = run(Some(ShaperConfig {
        kind: ShaperKind::Zv,
        frequency: 2.0 * f,
        damping: zeta,
    }));
    println!("ZV at twice the frequency: {off:.4} mm");
    assert!(off > 0.3 * plain);
}

/// One long extruding move: the extruder leads the planned filament
/// position by `K` times the filament speed while accelerating and at
/// cruise, and ends exactly on its target.
#[test]
fn advance_is_the_coefficient_times_the_filament_speed() {
    let (k, r, v) = (0.05, 0.04, 100.0);
    for x_shaper in [None, Some(shaper(ShaperKind::Mzv, 40.0))] {
        let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
        cfg.axes[0].input_shaper = x_shaper;
        let x = cfg.extruder_mut().unwrap();
        x.pressure_advance = k;
        x.pressure_advance_smooth_time = 0.02;
        let (m, sim) = up(&cfg, &sim_opts([60.0, 100.0, 20.0]));
        m.queue_move([Some(60.0), Some(100.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let e0 = m.queued_pose().unwrap()[3];
        m.take_captured_segments();
        m.queue_move([Some(160.0), None, None], Some(e0 + r * 100.0), v)
            .unwrap();
        m.wait_idle().unwrap();
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let (sx, se) = (spm(&cfg, Axis::X), e_spm(&m));
        let ei = e_index(&m);
        let dt = tick_period(&m, 0);
        let xs: Vec<f64> = trace(&segs, 0).iter().map(|u| u.abs() / sx).collect();
        let es: Vec<f64> = trace(&segs, ei).iter().map(|u| u.abs() / se).collect();
        assert_eq!(xs.len(), es.len());
        let n = xs.len();
        // The lead over the filament the toolhead's position asks for.
        let lead = |i: usize| es[i] - r * xs[i];
        let speed = |i: usize| (xs[i + 20] - xs[i - 20]) / (40.0 * dt);
        // Cruise (the middle of the move): K r v.
        let mid = n / 2;
        assert!((speed(mid) - v).abs() < 0.05, "{}", speed(mid));
        assert!(
            (lead(mid) - k * r * v).abs() < 0.002,
            "cruise lead {} vs {}",
            lead(mid),
            k * r * v
        );
        // Half way up the acceleration ramp (2000 mm/s^2: 50 ms long,
        // the 20 ms window lies inside it; with the X shaper the
        // toolhead's own ramp is smoothed, so only the unshaped case is
        // checked to the same tolerance).
        let half = (0..n).find(|&i| i > 20 && speed(i) >= v / 2.0).unwrap();
        let tol = if x_shaper.is_some() { 0.02 } else { 0.002 };
        assert!(
            (lead(half) - k * r * speed(half)).abs() < tol,
            "ramp lead {} vs {}",
            lead(half),
            k * r * speed(half)
        );
        // Never negative by more than rounding, never above the cruise
        // lead: no overshoot.
        let (lo, hi) = (0..n).fold((f64::MAX, f64::MIN), |(lo, hi), i| {
            (lo.min(lead(i)), hi.max(lead(i)))
        });
        assert!(lo > -0.002 && hi < k * r * v + 0.002, "{lo} {hi}");
        // At rest on the target: the lead is gone.
        assert!(lead(n - 1).abs() < 1.0 / se, "{}", lead(n - 1));
        m.shutdown().unwrap();
    }
}

/// Retraction, travel, unretraction and a corner between two extruding
/// moves of different extrusion ratios: extrude-only moves are not
/// advanced, the extruder stays within its limits, everything ends on
/// target.
#[test]
fn advance_across_junctions_and_retractions() {
    let k = 0.05;
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    let x = cfg.extruder_mut().unwrap();
    x.pressure_advance = k;
    x.pressure_advance_smooth_time = 0.02;
    let (v_max, v_only) = (x.max_velocity, x.max_only_velocity);
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    m.queue_move([Some(100.0), Some(100.0), None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    let mut e = m.queued_pose().unwrap()[3];
    m.take_captured_segments();
    // Perimeter leg, a 90 degree corner into a fatter line, stop.
    e += 0.03 * 30.0;
    m.queue_move([Some(130.0), None, None], Some(e), 80.0)
        .unwrap();
    e += 0.06 * 30.0;
    m.queue_move([None, Some(130.0), None], Some(e), 80.0)
        .unwrap();
    // Retract, travel, unretract, print on.
    e -= 1.0;
    m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    m.queue_move([Some(100.0), Some(100.0), None], None, 150.0)
        .unwrap();
    e += 1.0;
    m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    e += 0.03 * 30.0;
    m.queue_move([Some(130.0), None, None], Some(e), 80.0)
        .unwrap();
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    let segs = m.take_captured_segments();
    let se = e_spm(&m);
    let ei = e_index(&m);
    let dt = tick_period(&m, ei);
    let raw = trace(&segs, ei);
    let dir = raw[raw.len() - 1].signum();
    let es: Vec<f64> = raw.iter().map(|u| dir * u / se).collect();
    // Filament speed per tick.
    let vs: Vec<f64> = es.windows(2).map(|p| (p[1] - p[0]) / dt).collect();
    let vmax = vs.iter().fold(0.0f64, |a, v| a.max(*v));
    let vmin = vs.iter().fold(0.0f64, |a, v| a.min(*v));
    println!("extruder speed {vmin:.2} .. {vmax:.2} mm/s");
    assert!(vmax <= v_max.max(v_only) * 1.001 && -vmin <= v_only * 1.001);
    // The advance leads, then comes back: the peak is above the printed
    // filament by less than K times the largest printing filament speed
    // (0.06 x 80 mm/s), and the retraction takes exactly 1 mm off the
    // printed length (no advance on extrude-only moves: no undershoot).
    let printed = 0.03 * 30.0 + 0.06 * 30.0;
    // Lowest point between the two printed stretches: the retracted
    // position.
    let first_reach = es.iter().position(|v| *v >= printed - 0.5).unwrap();
    let low = es[first_reach..]
        .iter()
        .take_while(|v| **v < printed + 0.5)
        .fold(f64::MAX, |a, v| a.min(*v));
    assert!(
        (low - (printed - 1.0)).abs() < 2.0 / se,
        "retracted to {low}, planned {}",
        printed - 1.0
    );
    // While the first two moves print, the extruder is never behind the
    // plan and never more than K v_e ahead of the stretch's end.
    let lead_cap = k * 0.06 * 80.0;
    let over = es[..first_reach + 1]
        .iter()
        .fold(f64::MIN, |a, v| a.max(*v));
    assert!(over <= printed + lead_cap, "{over}");
    m.shutdown().unwrap();
}

/// A large advance on a slow extruder: the planner slows the moves instead
/// of clipping the advance or exceeding the extruder's limits.
#[test]
fn a_large_advance_slows_the_moves_within_the_extruder_limits() {
    let mut times = Vec::new();
    for k in [0.0, 0.5] {
        let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
        let x = cfg.extruder_mut().unwrap();
        x.max_velocity = 8.0;
        x.pressure_advance = k;
        x.pressure_advance_smooth_time = 0.04;
        let v_lim = x.max_velocity;
        let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
        let mut e = m.queued_pose().unwrap()[3];
        m.take_captured_segments();
        let t0 = m.clock().now();
        for i in 0..6 {
            let xx = if i % 2 == 0 { 140.0 } else { 100.0 };
            e += 0.05 * 40.0;
            m.queue_move([Some(xx), Some(100.0 + i as f64), None], Some(e), 120.0)
                .unwrap();
        }
        m.wait_idle().unwrap();
        times.push(m.clock().elapsed(t0).as_secs_f64());
        assert_eq!(m.state(), State::Ready);
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let ei = e_index(&m);
        let (se, dt) = (e_spm(&m), tick_period(&m, ei));
        let es = trace(&segs, ei);
        let vmax = es
            .windows(2)
            .map(|p| ((p[1] - p[0]) / se / dt).abs())
            .fold(0.0f64, f64::max);
        println!(
            "K {k}: {:.2} s, extruder peak {vmax:.2} mm/s",
            times[times.len() - 1]
        );
        assert!(vmax <= v_lim * 1.02, "{vmax} > {v_lim}");
        m.shutdown().unwrap();
    }
    assert!(times[1] > times[0] * 1.2, "{times:?}");
}

/// A stop request in the middle of a shaped, advanced print: the toolhead
/// and the extruder come to rest exactly on the pose the queue reports,
/// and printing can go on from there. A dwell inside a run likewise.
#[test]
fn stops_and_dwells_end_at_rest_on_the_commanded_pose() {
    let cfg = shaped(
        "corexy-4z-ebb36.kdl",
        ShaperKind::Zvd,
        ShaperKind::Mzv,
        0.04,
    );
    let (m, sim) = up(&cfg, &sim_opts([150.0, 150.0, 20.0]));
    let m = Arc::new(m);
    let (m2, clk) = (m.clone(), m.clock().clone());
    let stopper = clk
        .spawn("stopper", move || {
            m2.clock().sleep(std::time::Duration::from_millis(1500));
            m2.stop_motion("test").unwrap();
        })
        .unwrap();
    let mut refused = false;
    let mut e = m.queued_pose().unwrap()[3];
    'outer: for _ in 0..20 {
        for (x, y) in [
            (190.0, 150.0),
            (190.0, 190.0),
            (150.0, 190.0),
            (150.0, 150.0),
        ] {
            e += 0.033 * 40.0;
            if m.queue_move([Some(x), Some(y), None], Some(e), 120.0)
                .is_err()
            {
                refused = true;
                break 'outer;
            }
        }
    }
    stopper.join().unwrap();
    assert!(refused, "the stop must arrive while moves are being queued");
    let _ = m.wait_idle();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    // On from the stop, with a dwell in the run.
    let q = m.queued_pose().unwrap();
    m.queue_move([Some(160.0), Some(160.0), None], Some(q[3] + 0.5), 100.0)
        .unwrap();
    m.queue_dwell(std::time::Duration::from_millis(50)).unwrap();
    m.queue_move([Some(170.0), Some(150.0), None], Some(q[3] + 1.0), 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// The setters wait for the queue, refuse bad values, and take effect on
/// the next run.
#[test]
fn run_time_setters() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    assert!(!m.shaping().active());
    assert!(
        m.set_input_shaper(Axis::Z, Some(shaper(ShaperKind::Zv, 40.0)))
            .is_err()
    );
    assert!(
        m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Zv, 1.0)))
            .is_err()
    );
    assert!(m.set_pressure_advance(Some(-0.1), None).is_err());
    assert!(m.set_pressure_advance(Some(0.05), Some(1.0)).is_err());
    assert!(!m.shaping().active());
    m.queue_move([Some(140.0), None, None], None, 100.0)
        .unwrap();
    let t0 = m.clock().now();
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 40.0)))
        .unwrap();
    // It waited for the move.
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3);
    m.set_pressure_advance(Some(0.03), None).unwrap();
    // Values already in force change nothing and do not wait for queued
    // motion (a slicer repeats `M900 K<same>`); a bad value is refused
    // without waiting either.
    m.queue_move([Some(120.0), None, None], None, 100.0)
        .unwrap();
    let t0 = m.clock().now();
    m.set_pressure_advance(Some(0.03), None).unwrap();
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 40.0)))
        .unwrap();
    m.set_input_shaper(Axis::Y, None).unwrap();
    assert!(m.set_pressure_advance(Some(9.0), None).is_err());
    assert!(m.clock().elapsed(t0).as_secs_f64() < 0.05);
    assert!(!m.queue_health().idle, "the move is still running");
    let s = m.shaping();
    assert_eq!(s.x.unwrap().kind, ShaperKind::Mzv);
    assert_eq!(s.advance, 0.03);
    assert_eq!(
        s.smooth_time,
        kiseki_config::PRESSURE_ADVANCE_SMOOTH_DEFAULT
    );
    let e = m.queued_pose().unwrap()[3];
    m.queue_move([Some(100.0), Some(120.0), None], Some(e + 1.5), 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

struct Lcg(u64);
impl Lcg {
    fn f(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

/// `count` random operations (see the test below), deterministic in `seed`.
fn random_ops(m: &Machine, sim: &SimPrinter, start: [f64; 3], seed: u64, count: usize) {
    let mut r = Lcg(seed);
    let mut p = [start[0], start[1]];
    let mut e = m.queued_pose().unwrap()[3];
    for i in 0..count {
        let c = r.f();
        let feed = 5.0 + 295.0 * r.f();
        if c < 0.45 {
            // tiny move, sometimes extruding
            let d = [0.6 * (r.f() - 0.5), 0.6 * (r.f() - 0.5)];
            p = [
                (p[0] + d[0]).clamp(start[0] - 20.0, start[0] + 20.0),
                (p[1] + d[1]).clamp(start[1] - 20.0, start[1] + 20.0),
            ];
            let ex = if r.f() < 0.6 {
                e += 0.03 * (d[0] * d[0] + d[1] * d[1]).sqrt();
                Some(e)
            } else {
                None
            };
            m.queue_move([Some(p[0]), Some(p[1]), None], ex, feed)
                .unwrap();
        } else if c < 0.6 {
            // exact reversal there and back, extruding one way
            let d = 3.0 * r.f() + 0.001;
            e += 0.04 * d;
            m.queue_move([Some(p[0] + d), None, None], Some(e), feed)
                .unwrap();
            m.queue_move([Some(p[0]), None, None], None, feed).unwrap();
        } else if c < 0.75 {
            // retract / unretract
            e -= 0.8;
            m.queue_move([None, None, None], Some(e), 40.0).unwrap();
            if r.f() < 0.5 {
                e += 0.8;
                m.queue_move([None, None, None], Some(e), 40.0).unwrap();
            }
        } else if c < 0.82 {
            // zero length
            m.queue_move([Some(p[0]), Some(p[1]), None], None, feed)
                .unwrap();
            m.queue_move([None, None, None], Some(e), feed).unwrap();
        } else if c < 0.88 {
            m.queue_dwell(std::time::Duration::from_millis((r.f() * 30.0) as u64))
                .unwrap();
        } else if c < 0.93 {
            // sub-microstep move
            p[0] += 0.001;
            e += 0.00003;
            m.queue_move([Some(p[0]), None, None], Some(e), feed)
                .unwrap();
        } else if c < 0.96 && i % 3 == 0 {
            m.wait_idle().unwrap();
            check_all(m, sim);
        } else {
            // long fast move with a wipe retract while moving
            let d = 15.0 * (r.f() - 0.5);
            p[1] = (p[1] + d).clamp(start[1] - 20.0, start[1] + 20.0);
            e -= 0.2;
            m.queue_move([None, Some(p[1]), None], Some(e), 300.0)
                .unwrap();
        }
    }
}

/// Position conservation under random input (deterministic seeds): tiny
/// moves, exact reversals, retractions, zero-length moves, short dwells,
/// sub-microstep moves, wipes that retract while moving and intermediate
/// waits, with a long X shaper, a short heavily damped Y shaper and an
/// advance sixteen times its window. At every idle point the simulated
/// motors, the host mirror and the kinematic targets agree, and the final
/// step counts equal those of the unshaped run on every motor (E
/// included).
#[test]
fn random_operations_conserve_every_motor_position() {
    for (name, start) in [
        ("ender3-skr-mini-test-fixture.kdl", [100.0, 100.0, 5.0]),
        ("corexy-4z-ebb36.kdl", [150.0, 150.0, 5.0]),
    ] {
        for seed in [1u64, 2] {
            let mut ends = Vec::new();
            for on in [false, true] {
                let mut cfg = config(name);
                if on {
                    cfg.axes[0].input_shaper = Some(ShaperConfig {
                        kind: ShaperKind::Zvd,
                        frequency: 17.0,
                        damping: 0.0,
                    });
                    cfg.axes[1].input_shaper = Some(ShaperConfig {
                        kind: ShaperKind::Mzv,
                        frequency: 140.0,
                        damping: 0.5,
                    });
                    let e = cfg.extruder_mut().unwrap();
                    e.pressure_advance = 0.08;
                    e.pressure_advance_smooth_time = 0.005;
                }
                let (m, sim) = up(&cfg, &sim_opts(start));
                random_ops(&m, &sim, start, seed, 300);
                m.wait_idle().unwrap();
                assert_eq!(m.state(), State::Ready);
                check_all(&m, &sim);
                ends.push(sim.motor_steps());
                m.shutdown().unwrap();
            }
            assert_eq!(ends[0], ends[1], "{name} seed {seed}");
        }
    }
}

/// The device's per-tick step limit of the device driving motor `i`.
fn device_max_steps(m: &Machine, i: usize) -> f64 {
    let name = m.position().motors[i].device.clone();
    let d = m
        .config()
        .devices
        .iter()
        .position(|d| d.name == name)
        .unwrap();
    m.with_devices(|devs, _| f64::from(devs[d].info.caps.max_steps_per_tick))
}

/// The whole queue under random operations with CoreXY (two motors per
/// move), two different shapers and pressure advance, with the default
/// fit and with [`FitOptions::LEGACY`]: no segment of either exceeds a
/// device's step limit in any tick, nothing faults, and every motor ends
/// on the same microstep.
#[test]
fn fitted_queue_under_random_operations_keeps_the_cap_and_the_final_positions() {
    let start = [150.0, 150.0, 5.0];
    let mut ends = Vec::new();
    let mut counts = Vec::new();
    for fit in [FitOptions::LEGACY, FitOptions::DEFAULT] {
        let mut cfg = config("corexy-4z-ebb36.kdl");
        cfg.axes[0].input_shaper = Some(shaper(ShaperKind::Mzv, 47.0));
        cfg.axes[1].input_shaper = Some(shaper(ShaperKind::Zvd, 38.0));
        let e = cfg.extruder_mut().unwrap();
        e.pressure_advance = 0.06;
        e.pressure_advance_smooth_time = 0.02;
        let queue = QueueOptions {
            fit,
            ..QueueOptions::default()
        };
        let (m, sim) = up_q(&cfg, &sim_opts(start), queue);
        m.take_captured_segments();
        random_ops(&m, &sim, start, 5, 150);
        m.wait_idle().unwrap();
        assert_eq!(m.state(), State::Ready);
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let motors = 1 + segs.iter().map(|(i, _)| *i).max().unwrap();
        for i in 0..motors {
            let cap = device_max_steps(&m, i);
            let t = trace(&segs, i);
            let peak = t
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f64::max);
            assert!(peak <= cap, "{fit:?} motor {i}: {peak} > {cap} per tick");
        }
        counts.push((segs.len(), segs.iter().filter(|(_, w)| w.d3 != 0).count()));
        ends.push(sim.motor_steps());
        m.shutdown().unwrap();
    }
    println!(
        "segments (total, cubic): legacy {:?}, default {:?}",
        counts[0], counts[1]
    );
    assert_eq!(ends[0], ends[1], "final positions");
    assert_eq!(counts[0].1, 0);
    assert!(counts[1].1 > 0, "no cubic in the fitted run");
    assert!(counts[1].0 < counts[0].0);
}

/// Pause/cancel (`stop_motion`, which a job's pause and cancel use) and
/// halt landing at many instants of a dense, shaped, fitted run (cubic
/// segments in flight): after a stop the machine is Ready, the motors rest
/// on the kinematic targets of the queued pose and the host mirror equals
/// the device; after a halt it is Faulted, nothing moves any more and the
/// host mirror is within a few microsteps of the device (it is an estimate at the halt). The run must contain cubics.
#[test]
fn stops_and_halts_inside_cubic_segments_leave_host_and_device_in_agreement() {
    let ms = std::time::Duration::from_millis;
    let mut cubics = 0;
    for halt in [false, true] {
        for at in (300..2700).step_by(450) {
            let cfg = shaped(
                "ender3-skr-mini-test-fixture.kdl",
                ShaperKind::Mzv,
                ShaperKind::Zvd,
                0.04,
            );
            let mut so = sim_opts([100.0, 100.0, 20.0]);
            so.record_segments = true;
            let (m, sim) = up(&cfg, &so);
            let n0 = sim.device(0).outputs().segment_log.len();
            let m = Arc::new(m);
            let (m2, clk) = (m.clone(), m.clock().clone());
            let stopper = clk
                .spawn("stopper", move || {
                    m2.clock().sleep(ms(at));
                    if halt {
                        m2.halt("test halt");
                    } else {
                        m2.stop_motion("test stop").unwrap();
                    }
                })
                .unwrap();
            // The run is queued until the stop arrives (the queue refuses).
            let mut refused = false;
            let mut e = m.queued_pose().unwrap()[3];
            'outer: for _ in 0..4 {
                for chords in [90usize, 60] {
                    let (c, r) = ([110.0, 110.0], 15.0);
                    let mut p = [c[0] + r, c[1]];
                    for i in 1..=chords {
                        let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
                        let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
                        e += 0.033 * ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
                        if m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 80.0)
                            .is_err()
                        {
                            refused = true;
                            break 'outer;
                        }
                        p = q;
                    }
                }
            }
            stopper.join().unwrap();
            let _ = m.wait_idle();
            let (h, steps, log) = (
                m.position(),
                sim.motor_steps(),
                sim.device(0).outputs().segment_log,
            );
            cubics += log[n0..].iter().filter(|(_, _, w)| w.d3 != 0).count();
            let host: Vec<i64> = h.motors.iter().map(|x| x.usteps).collect();
            let off: i64 = host
                .iter()
                .zip(&steps)
                .map(|(a, b)| (a - b).abs())
                .max()
                .unwrap();
            assert!(refused, "the stop must arrive while moves are being queued");
            if halt {
                // The host's mirror is an estimate at the halt: the device
                // stopped a moment from it (1 to 2 microsteps at 6400
                // steps/s measured, the same with the legacy fit).
                assert!(
                    off <= 4,
                    "halt at {at} ms: host {host:?} vs device {steps:?}"
                );
            } else {
                assert_eq!(host, steps, "stop at {at} ms: host vs device");
            }
            if halt {
                assert!(matches!(m.state(), State::Faulted(_)), "at {at} ms");
            } else {
                assert_eq!(m.state(), State::Ready, "at {at} ms");
                check_all(&m, &sim);
            }
            // At rest: nothing moves afterwards.
            clk.sleep(std::time::Duration::from_millis(300));
            assert_eq!(
                sim.motor_steps(),
                steps,
                "halt {halt} at {at} ms: moved after the stop"
            );
            m.shutdown().unwrap();
        }
    }
    println!("cubic segments received over the sweep: {cubics}");
    assert!(cubics > 20, "{cubics}");
}

/// `restore_shaping` in a Faulted machine with nothing queued: the X and
/// Y shapers are replaced at once; the state, the fault, pressure advance
/// and the motors are left alone.
#[test]
fn restore_shaping_faulted_and_idle() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    m.set_pressure_advance(Some(0.04), None).unwrap();
    let saved = m.shapers();
    assert_eq!(saved, Shapers { x: None, y: None });
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Zvd, 30.0)))
        .unwrap();
    m.set_input_shaper(Axis::Y, Some(shaper(ShaperKind::Zv, 60.0)))
        .unwrap();
    m.halt("test fault");
    let State::Faulted(why) = m.state() else {
        panic!("{}", m.state());
    };
    let steps = sim.motor_steps();
    let t0 = m.clock().now();
    m.restore_shaping(saved).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() < 0.01, "no wait");
    assert_eq!(m.shapers(), saved);
    assert_eq!(m.shaping().advance, 0.04, "pressure advance untouched");
    assert_eq!(m.state(), State::Faulted(why), "the fault stays");
    m.clock().sleep(std::time::Duration::from_millis(300));
    assert_eq!(sim.motor_steps(), steps, "nothing moved");
    // Equal to those in force: nothing to do.
    m.restore_shaping(saved).unwrap();
    let _ = m.shutdown();
}

/// `restore_shaping` with motion queued waits for it to run out at rest
/// (the move ends where it was sent), then replaces the shapers; the
/// machine stays Ready.
#[test]
fn restore_shaping_waits_for_queued_motion() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    let saved = m.shapers();
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 45.0)))
        .unwrap();
    m.queue_move([Some(150.0), None, None], None, 100.0)
        .unwrap();
    assert!(!m.queue_health().idle);
    let t0 = m.clock().now();
    m.restore_shaping(saved).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3, "it waited");
    assert!(m.queue_health().idle);
    assert_eq!(m.shapers(), saved);
    assert_eq!(m.state(), State::Ready);
    assert!((m.queued_pose().unwrap()[0] - 150.0).abs() < 1e-9);
    // The queue goes on under the restored settings.
    m.queue_move([Some(120.0), None, None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// A fault while `restore_shaping` waits for queued motion drops the
/// queue: the wait ends and the shapers are replaced then, the machine
/// Faulted.
#[test]
fn restore_shaping_wait_ended_by_a_fault() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    let saved = m.shapers();
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 45.0)))
        .unwrap();
    // 100 mm at 5 mm/s: 20 s of motion.
    m.queue_move([Some(200.0), None, None], None, 5.0).unwrap();
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let th = sim.device(hc.output.device).thermal();
    th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
        Some(kiseki_sim::ChannelFault::Short);
    let t0 = m.clock().now();
    m.restore_shaping(saved).unwrap();
    assert!(
        m.clock().elapsed(t0).as_secs_f64() < 15.0,
        "ended by the fault, not by the move"
    );
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert_eq!(m.shapers(), saved);
    let _ = m.shutdown();
}
