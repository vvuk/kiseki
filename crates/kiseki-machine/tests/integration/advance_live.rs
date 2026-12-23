// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pressure advance changed inside a run, at a move boundary, without a
//! stop (bean ksk-9ubx; `docs/host-architecture.md`, "Input shaping and
//! pressure advance", "Settings"). On the simulator in virtual time; the
//! segments the devices receive are evaluated with the canonical
//! evaluator, tick by tick.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_motion_eval::{ONE, Segment, state_after};
use kiseki_proto::WireSegment;
use std::sync::Arc;

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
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

/// The Ender fixture with pressure advance `k`, smooth time `w`.
fn cfg_with(k: f64, w: f64) -> PrinterConfig {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    let x = cfg.extruder_mut().unwrap();
    x.pressure_advance = k;
    x.pressure_advance_smooth_time = w;
    cfg
}

fn e_index(m: &Machine) -> usize {
    m.config().extruder().unwrap().steppers[0]
}

fn e_spm(m: &Machine) -> f64 {
    m.config().steppers[e_index(m)].steps_per_mm()
}

/// The constant part of a printing move has the extruder ahead by its
/// pressure advance, also after a change in the run.
#[test]
fn a_moves_constant_part_has_the_advanced_extruder() {
    let cfg = cfg_with(0.05, 0.04);
    let so = SimOptions {
        record_steps: true,
        ..sim_opts([100.0, 100.0, 20.0])
    };
    let (m, sim) = up(&cfg, &so);
    m.queue_move([Some(50.0), Some(100.0), Some(10.0)], None, 50.0)
        .unwrap();
    m.wait_idle().unwrap();
    let e = m.position().motors[e_index(&m)].stepper.clone();
    let mut ahead = Vec::new();
    for k in [None, Some(0.1)] {
        let line = |x: f64, e: f64| {
            m.queue_move([Some(x), None, None], Some(e), 40.0).unwrap();
        };
        let e0 = m.queued_pose().unwrap()[3];
        let t = crate::move_times::handle(&m, || {
            line(70.0, e0 + 2.0);
            if let Some(k) = k {
                m.set_pressure_advance(Some(k), None).unwrap();
            }
            line(150.0, e0 + 10.0);
        });
        let (n, _) = crate::move_times::motors_follow(&m, &sim, &t);
        assert!(n >= 2);
        let c = t.cruise.unwrap();
        // 0.1 mm of filament per mm of path.
        ahead.push(c.pose[3] - e0 - (c.pose[0] - 50.0) * 0.1);
        assert!(c.motors.iter().any(|m| m.stepper == e && m.speed != 0.0));
        m.queue_move([Some(50.0), None, None], None, 100.0).unwrap();
        m.wait_idle().unwrap();
    }
    // The speed of the filament, 4 mm/s, times the advance.
    assert!((ahead[0] - 0.2).abs() < 0.01, "{ahead:?}");
    assert!((ahead[1] - 0.4).abs() < 0.01, "{ahead:?}");
}

/// Simulated motors, the host's mirror and the kinematic targets of the
/// queued pose agree exactly (E included): no filament lost or gained.
fn check_all(m: &Machine, sim: &SimPrinter) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host mirror");
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    want[e_index(m)] = (q[3] * e_spm(m)).round() as i64;
    assert_eq!(host, want, "motors vs kinematic targets (E included)");
}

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

/// Motor `i`'s position (microsteps, from where it stood) after every
/// motion tick of the captured segments. Element 0 is the start.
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

/// What one straight printing run measured.
struct Run {
    /// Virtual time from the first move queued to the queue idle, s.
    time: f64,
    /// X position per tick, mm (from the start).
    xs: Vec<f64>,
    /// Extruder position per tick, mm (from the start).
    es: Vec<f64>,
    dt: f64,
    /// The longest a setter call took, s.
    setter: f64,
    /// Runs started (the traces are continuous only within one).
    runs: u64,
}

impl Run {
    /// X speed, mm/s, over `n` ticks centred at `i`.
    fn vx(&self, i: usize, n: usize) -> f64 {
        (self.xs[i + n / 2] - self.xs[i - n / 2]) / (n as f64 * self.dt)
    }

    /// Least X speed between the times the toolhead passes `x0` and `x1`.
    fn min_speed(&self, x0: f64, x1: f64) -> f64 {
        let a = self.xs.iter().position(|x| *x >= x0 - 20.0).unwrap();
        let b = self.xs.iter().position(|x| *x >= x1 - 20.0).unwrap();
        (a..b).map(|i| self.vx(i, 10)).fold(f64::MAX, f64::min)
    }

    /// Largest |extruder speed| per tick, mm/s.
    fn e_peak(&self) -> f64 {
        self.es
            .windows(2)
            .map(|p| ((p[1] - p[0]) / self.dt).abs())
            .fold(0.0, f64::max)
    }

    /// The extruder's lead over `r` times the X position, mm, when X
    /// passes `x`.
    fn lead_at(&self, x: f64, r: f64) -> f64 {
        let i = self.xs.iter().position(|v| *v >= x - 20.0).unwrap();
        self.es[i] - r * self.xs[i]
    }
}

/// A straight printing line along X from 20 to 220 in `n` collinear moves
/// at `feed`, filament `r` mm per mm; `change(i)` runs before move `i`
/// (each setter call is timed).
fn straight(
    m: &Machine,
    sim: &SimPrinter,
    n: usize,
    r: f64,
    feed: f64,
    change: &dyn Fn(&Machine, usize),
) -> Run {
    m.queue_move([Some(20.0), Some(100.0), None], None, 150.0)
        .unwrap();
    m.wait_idle().unwrap();
    let e0 = m.queued_pose().unwrap()[3];
    m.take_captured_segments();
    let runs0 = m.motion_stats().runs;
    let t0 = m.clock().now();
    let mut setter = 0.0f64;
    for i in 0..n {
        let s0 = m.clock().now();
        change(m, i);
        setter = setter.max(m.clock().elapsed(s0).as_secs_f64());
        let x = 20.0 + 200.0 * (i + 1) as f64 / n as f64;
        m.queue_move([Some(x), None, None], Some(e0 + r * (x - 20.0)), feed)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let time = m.clock().elapsed(t0).as_secs_f64();
    assert_eq!(m.state(), State::Ready);
    let runs = m.motion_stats().runs - runs0;
    check_all(m, sim);
    let segs = m.take_captured_segments();
    let sx = spm(&m.config(), Axis::X);
    let (ei, se) = (e_index(m), e_spm(m));
    let xr = trace(&segs, 0);
    let dir = xr[xr.len() - 1].signum();
    let xs: Vec<f64> = xr.iter().map(|u| dir * u / sx).collect();
    let er = trace(&segs, ei);
    let edir = er[er.len() - 1].signum();
    let es: Vec<f64> = er.iter().map(|u| edir * u / se).collect();
    assert_eq!(xs.len(), es.len());
    Run {
        time,
        xs,
        es,
        dt: tick_period(m, 0),
        setter,
        runs,
    }
}

const R: f64 = 0.033;

/// (1) and (2): a pressure advance change between two moves of a straight,
/// continuous printing line neither stops the toolhead nor costs time; the
/// advance before the change is the old one, after it the new one; the
/// extruder ends exactly on its target and never moves faster than its
/// limit.
#[test]
fn advance_change_mid_run_keeps_moving() {
    let (k0, k1, w) = (0.03, 0.05, 0.04);
    let feed = 60.0;
    let cfg = cfg_with(k0, w);
    let v_lim = cfg.extruder().unwrap().max_velocity;
    let mut runs = Vec::new();
    for change in [false, true] {
        let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
        let run = straight(&m, &sim, 20, R, feed, &|m, i| {
            if change && i == 10 {
                m.set_pressure_advance(Some(k1), None).unwrap();
            }
        });
        if change {
            assert_eq!(m.shaping().advance, k1);
            // The change inside the run (the setter did not wait, below)
            // is the active toolhead's too.
            let x = m.extruder_state(0).unwrap();
            assert_eq!((x.pressure_advance, x.smooth_time), (k1, w));
        }
        assert_eq!(run.runs, 1);
        assert!(run.e_peak() <= v_lim * 1.001, "{}", run.e_peak());
        m.shutdown().unwrap();
        runs.push(run);
    }
    let (a, b) = (&runs[0], &runs[1]);
    println!(
        "time {:.3} vs {:.3} s; least speed {:.1} vs {:.1} mm/s; setter {:.4} s",
        a.time,
        b.time,
        a.min_speed(40.0, 200.0),
        b.min_speed(40.0, 200.0),
        b.setter
    );
    // The setter did not wait for the queue.
    assert!(b.setter < 0.01, "{}", b.setter);
    // No stop, no slow-down: the junction limit at the boundary
    // (`Inner::advance_change_cap`) is far above this feed, and the run
    // takes the same time.
    assert!(a.min_speed(40.0, 200.0) > feed * 0.99);
    assert!(b.min_speed(40.0, 200.0) > feed * 0.99);
    assert!((b.time - a.time).abs() < 0.02, "{} vs {}", a.time, b.time);
    // The lead: K r v before the change (x = 120 is the boundary), the new
    // K after it, with the transition inside the window around it.
    for (x, k) in [(80.0, k0), (110.0, k0), (130.0, k1), (180.0, k1)] {
        let lead = b.lead_at(x, R);
        assert!(
            (lead - k * R * feed).abs() < 0.002,
            "lead at {x}: {lead} vs {}",
            k * R * feed
        );
    }
    // Continuous: no extruder step per tick beyond what its limit allows
    // (checked above), and between the two plateaus the lead moves
    // monotonically from the old value to the new one.
    let i0 = b.xs.iter().position(|v| *v >= 90.0).unwrap();
    let i1 = b.xs.iter().position(|v| *v >= 110.0).unwrap();
    let leads: Vec<f64> = (i0..i1).map(|i| b.es[i] - R * b.xs[i]).collect();
    assert!(
        leads.windows(2).all(|p| p[1] >= p[0] - 2.0 / 400.0),
        "the lead goes back during the transition"
    );
}

/// Turning the advance off and back on, and a smaller smooth time, inside
/// a run: no stop, exact end. Changes on every move at a high feed: the
/// extruder stays within its limits.
#[test]
fn many_advance_changes_in_one_run() {
    let cfg = cfg_with(0.04, 0.04);
    let v_lim = cfg.extruder().unwrap().max_velocity;
    let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
    // Off and on again needs a stage the run keeps: the advance is off
    // only for the last moves (turning it on from off waits, see
    // `what_still_waits`).
    let ks = [0.03, 0.06, 0.01, 0.08, 0.005, 0.02, 0.1];
    let run = straight(&m, &sim, 40, R, 150.0, &|m, i| {
        if i > 0 {
            let k = if i >= 36 { 0.0 } else { ks[i % ks.len()] };
            let w = if i == 30 { Some(0.02) } else { None };
            m.set_pressure_advance(Some(k), w).unwrap();
        }
    });
    println!(
        "time {:.3} s, least speed {:.1} mm/s, extruder peak {:.2} of {v_lim} mm/s",
        run.time,
        run.min_speed(30.0, 210.0),
        run.e_peak()
    );
    assert!(run.setter < 0.01, "{}", run.setter);
    assert_eq!(run.runs, 1);
    // The junction at each change is slowed so that the extruder's speed
    // step stays within `instantaneous-velocity` (review ksk-9ubx #1): to
    // about 6 mm/s where the smooth time halves with K at 0.1.
    assert!(run.min_speed(30.0, 210.0) > 5.0);
    assert!(run.e_peak() <= v_lim * 1.001);
    m.shutdown().unwrap();
}

/// (3) Limits through the transition: a large advance (g up to 3)
/// changed on every move of a zig-zag at a high feed, where the junction
/// limit binds on the extruder's speed. The planner slows the junction at
/// each change; the extruder never exceeds its limit on the wire and
/// everything ends on target. (A slower extruder, where no junction speed
/// holds the limit, waits instead:
/// `advance_change_waits_when_no_junction_speed_holds_the_limits`.)
#[test]
fn advance_changes_stay_within_the_extruders_limit() {
    let cfg = cfg_with(0.05, 0.04);
    let v_lim = cfg.extruder().unwrap().max_velocity;
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    let mut e = m.queued_pose().unwrap()[3];
    m.take_captured_segments();
    let ks = [0.12, 0.02, 0.1, 0.01, 0.11, 0.03];
    let runs0 = m.motion_stats().runs;
    for i in 0..18 {
        if i > 0 {
            m.set_pressure_advance(Some(ks[i % ks.len()]), None)
                .unwrap();
        }
        let xx = if i % 2 == 0 { 140.0 } else { 100.0 };
        e += 0.05 * 40.0;
        m.queue_move([Some(xx), Some(100.0 + i as f64), None], Some(e), 120.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    // One run: no change waited.
    assert_eq!(m.motion_stats().runs, runs0 + 1);
    check_all(&m, &sim);
    let segs = m.take_captured_segments();
    let ei = e_index(&m);
    let (se, dt) = (e_spm(&m), tick_period(&m, ei));
    let es = trace(&segs, ei);
    let vmax = es
        .windows(2)
        .map(|p| ((p[1] - p[0]) / se / dt).abs())
        .fold(0.0f64, f64::max);
    let (ip, _) = es
        .windows(2)
        .enumerate()
        .map(|(i, p)| (i, ((p[1] - p[0]) / se / dt).abs()))
        .fold((0, 0.0f64), |a, b| if b.1 > a.1 { b } else { a });
    println!(
        "extruder peak {vmax:.2} of {v_lim} mm/s at tick {ip} of {}: {:?}",
        es.len(),
        &es[ip.saturating_sub(3)..(ip + 4).min(es.len())]
    );
    assert!(vmax <= v_lim * 1.02, "{vmax} > {v_lim}");
    m.shutdown().unwrap();
}

/// (5) What still waits or does nothing: a bad value is refused at once,
/// a repeated value does nothing, a longer smooth time than the run's
/// common delay allows and turning advance on with nothing else shaping
/// wait for the queue as before.
#[test]
fn what_still_waits() {
    let cfg = cfg_with(0.03, 0.04);
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    let busy = |m: &Machine| {
        m.queue_move([Some(150.0), None, None], None, 100.0)
            .unwrap();
        m.queue_move([Some(100.0), None, None], None, 100.0)
            .unwrap();
        m.clock().now()
    };
    let t0 = busy(&m);
    assert!(m.set_pressure_advance(Some(-1.0), None).is_err());
    assert!(m.set_pressure_advance(Some(0.03), Some(9.0)).is_err());
    m.set_pressure_advance(Some(0.03), None).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() < 0.01);
    assert!(!m.queue_health().idle);
    // A smaller smooth time and another K: at once.
    m.set_pressure_advance(Some(0.02), Some(0.03)).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() < 0.01);
    // A longer window than the run's delay (the run started with 0.04 s,
    // D = 0.02 s): waits.
    m.set_pressure_advance(None, Some(0.06)).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3);
    assert!(m.queue_health().idle);
    // Off, then on again with no shaper: the run has no transform stage,
    // so turning it on waits.
    m.set_pressure_advance(Some(0.0), None).unwrap();
    m.wait_idle().unwrap();
    let t0 = busy(&m);
    m.set_pressure_advance(Some(0.04), None).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3);
    // The shaper still waits.
    let t0 = busy(&m);
    m.set_input_shaper(
        Axis::X,
        Some(kiseki_config::ShaperConfig {
            kind: kiseki_config::ShaperKind::Mzv,
            frequency: 40.0,
            damping: 0.1,
        }),
    )
    .unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3);
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// With an input shaper running (the run's common delay comes from it),
/// pressure advance can be turned on inside a run when its half window
/// fits that delay: no wait, one run, exact end.
#[test]
fn advance_turned_on_inside_a_shaped_run() {
    let mut cfg = cfg_with(0.0, 0.01);
    cfg.axes[0].input_shaper = Some(kiseki_config::ShaperConfig {
        kind: kiseki_config::ShaperKind::Mzv,
        frequency: 40.0,
        damping: 0.1,
    });
    let v_lim = cfg.extruder().unwrap().max_velocity;
    let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
    let run = straight(&m, &sim, 20, R, 80.0, &|m, i| {
        if i == 8 {
            m.set_pressure_advance(Some(0.04), None).unwrap();
        }
        if i == 14 {
            m.set_pressure_advance(Some(0.0), None).unwrap();
        }
    });
    assert!(run.setter < 0.01, "{}", run.setter);
    assert_eq!(run.runs, 1);
    // Measured over the whole run (past the start and end ramps). Turning
    // the advance on and off (g = 4) slows the junctions at x = 100 and
    // 160 so that the extruder's speed step stays within
    // `instantaneous-velocity` (review ksk-9ubx #1); before, between and
    // after them the feed holds.
    assert!(run.min_speed(25.0, 215.0) > 5.0);
    assert!(run.min_speed(25.0, 90.0) > 80.0 * 0.99);
    assert!(run.min_speed(115.0, 145.0) > 80.0 * 0.99);
    assert!(
        run.e_step_in(20.0, 220.0) <= 1.0 + STEP_RAMP,
        "{}",
        run.e_step_in(20.0, 220.0)
    );
    assert!(run.e_peak() <= v_lim * 1.001);
    // On while x is in (100, 160): the lead there is K r v.
    let lead = run.lead_at(130.0, R);
    assert!((lead - 0.04 * R * 80.0).abs() < 0.003, "{lead}");
    assert!(run.lead_at(60.0, R).abs() < 0.003);
    assert!(run.lead_at(200.0, R).abs() < 0.003);
    m.shutdown().unwrap();
}

/// What the 2 ms means of the extruder speed change by on this line with
/// no change of advance (the planned ramps; 0.31 mm/s measured at
/// 150 mm/s): the margin on top of `instantaneous-velocity` in the step
/// checks.
const STEP_RAMP: f64 = 0.35;

impl Run {
    /// Largest change between adjacent 2 ms mean extruder speeds, mm/s:
    /// the velocity step the extruder takes in one go.
    fn e_step(&self) -> f64 {
        self.e_step_in(f64::MIN, f64::MAX)
    }

    /// [`Run::e_step`] while X is in `[x0, x1]` (absolute, mm).
    fn e_step_in(&self, x0: f64, x1: f64) -> f64 {
        let n = ((0.002 / self.dt).round() as usize).max(1);
        let v: Vec<(f64, f64)> = self
            .es
            .chunks_exact(n + 1)
            .zip(self.xs.chunks_exact(n + 1))
            .map(|(c, x)| ((c[n] - c[0]) / (n as f64 * self.dt), x[0] + 20.0))
            .collect();
        v.windows(2)
            .filter(|p| p[0].1 >= x0 && p[1].1 <= x1)
            .map(|p| (p[1].0 - p[0].0).abs())
            .fold(0.0, f64::max)
    }
}

/// Review ksk-9ubx #1: each setting's filament share is cut off at the
/// boundary, so the advance term steps by `(g_n - g_o) q_T` half a window
/// before and after it. The junction limit holds that step to the
/// extruder's `instantaneous-velocity` (1 mm/s on the fixture; 2.1 and
/// 3.15 mm/s measured before the limit). Reports the toolhead slow-down
/// it costs.
#[test]
fn advance_change_steps_the_extruder_within_instantaneous_velocity() {
    let w = 0.04;
    let feed = 150.0;
    let cfg = cfg_with(0.03, w);
    let iv = cfg.extruder().unwrap().e_jump;
    for (k1, label) in [
        (None, "no change"),
        (Some(0.05), "0.03 -> 0.05"),
        (Some(0.04), "0.03 -> 0.04"),
        (Some(0.0), "0.03 -> 0"),
    ] {
        let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
        let run = straight(&m, &sim, 20, R, feed, &|m, i| {
            if let (Some(k), 10) = (k1, i) {
                m.set_pressure_advance(Some(k), None).unwrap();
            }
        });
        println!(
            "{label}: step {:.2} mm/s (limit {iv}), least speed {:.1} mm/s, time {:.3} s",
            run.e_step(),
            run.min_speed(40.0, 200.0),
            run.time
        );
        assert_eq!(run.runs, 1);
        assert!(run.e_step() <= iv + STEP_RAMP, "{label}: {}", run.e_step());
        m.shutdown().unwrap();
    }
}

/// Review ksk-9ubx #3: two changes before the next move. The boundary is
/// between the first setting and the last; the intermediate one is never
/// in force. K 0.01 -> 0.049 -> 0.05: the limit is that of 0.01 -> 0.05.
#[test]
fn two_advance_changes_before_a_move_limit_the_outer_pair() {
    let cfg = cfg_with(0.01, 0.04);
    let iv = cfg.extruder().unwrap().e_jump;
    let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
    let run = straight(&m, &sim, 20, R, 150.0, &|m, i| {
        if i == 10 {
            m.set_pressure_advance(Some(0.049), None).unwrap();
            m.set_pressure_advance(Some(0.05), None).unwrap();
        }
    });
    println!(
        "step {:.2} mm/s, least speed {:.1}",
        run.e_step(),
        run.min_speed(40.0, 200.0)
    );
    assert_eq!(run.runs, 1);
    assert!(run.setter < 0.01, "{}", run.setter);
    assert!(run.e_step() <= iv + STEP_RAMP, "{}", run.e_step());
    m.shutdown().unwrap();
}

/// Review ksk-9ubx #4: a travel right after the change. The boundary is
/// at the junction into the travel and its filament speed is limited
/// there like any other. Against the same line with the new advance from
/// the start (whose 2 ms means already change by the planned ramps around
/// the travel), the change adds at most `instantaneous-velocity`.
#[test]
fn advance_change_before_a_travel_keeps_the_limits() {
    let travel = |m: &Machine| {
        let x = m.queued_pose().unwrap();
        m.queue_move([Some(x[0] + 5.0), None, None], None, 150.0)
            .unwrap();
    };
    let mut steps = Vec::new();
    for change in [false, true] {
        let cfg = cfg_with(if change { 0.01 } else { 0.08 }, 0.04);
        let iv = cfg.extruder().unwrap().e_jump;
        let v_lim = cfg.extruder().unwrap().max_velocity;
        let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
        let run = straight(&m, &sim, 20, R, 150.0, &|m, i| {
            if i == 10 {
                if change {
                    m.set_pressure_advance(Some(0.08), None).unwrap();
                }
                travel(m);
            }
        });
        println!(
            "change {change}: step {:.2} mm/s, extruder peak {:.2}",
            run.e_step(),
            run.e_peak()
        );
        assert_eq!(run.runs, 1);
        assert!(run.e_peak() <= v_lim * 1.001);
        steps.push((run.e_step(), iv));
        m.shutdown().unwrap();
    }
    let ((base, iv), (step, _)) = (steps[0], steps[1]);
    assert!(step <= base + iv, "{step} vs {base} + {iv}");
}

/// Review ksk-9ubx #2: when no junction speed holds the extruder's limits
/// through the change (a slow extruder, a large advance), the change does
/// not go in live with a stop at the boundary: it waits for the queue.
#[test]
fn advance_change_waits_when_no_junction_speed_holds_the_limits() {
    let mut cfg = cfg_with(0.3, 0.04);
    cfg.extruder_mut().unwrap().max_velocity = 3.0;
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    let e = m.queued_pose().unwrap()[3];
    m.queue_move([Some(150.0), None, None], Some(e + 1.0), 100.0)
        .unwrap();
    m.queue_move([Some(100.0), None, None], Some(e + 2.0), 100.0)
        .unwrap();
    let t0 = m.clock().now();
    m.set_pressure_advance(Some(0.6), None).unwrap();
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.1);
    assert!(m.queue_health().idle);
    assert_eq!(m.shaping().advance, 0.6);
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// K-386: a straight run of collinear moves queued in a tight loop holds
/// its feed from the end of its start ramp to the start of its end ramp,
/// with no shaper and with one (it slowed to about 0.4 mm/s at the end of
/// the second move: the run started with two moves in the window and its
/// first commit took both, the second with the run's final stop).
#[test]
fn straight_run_keeps_its_speed_from_the_start() {
    let feed = 80.0;
    for shaper in [false, true] {
        let mut cfg = cfg_with(0.0, 0.01);
        if shaper {
            cfg.axes[0].input_shaper = Some(kiseki_config::ShaperConfig {
                kind: kiseki_config::ShaperKind::Mzv,
                frequency: 40.0,
                damping: 0.1,
            });
        }
        let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
        let run = straight(&m, &sim, 20, R, feed, &|_, _| {});
        // The ramps: 1.6 mm at 2000 mm/s^2, plus the shaper's smoothing.
        let v = run.min_speed(25.0, 215.0);
        println!(
            "shaper {shaper}: least speed {v:.2} mm/s, time {:.3} s",
            run.time
        );
        assert_eq!(run.runs, 1, "shaper {shaper}");
        assert!(v > feed * 0.99, "shaper {shaper}: {v}");
        m.shutdown().unwrap();
    }
}

/// K-386 review: a short move, then one longer than the window time
/// (2 s), then more collinear moves, queued back to back, are one run.
/// The window was capped at the first two, the command thread blocked on
/// `PENDING_AHEAD`, the run started on the quiet input, and its first
/// commit committed the long move as the window's last, with the run's
/// stop, although more moves waited.
#[test]
fn short_then_long_move_at_the_start_is_one_run() {
    let cfg = cfg_with(0.0, 0.01);
    let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
    m.queue_move([Some(10.0), Some(100.0), None], None, 150.0)
        .unwrap();
    m.wait_idle().unwrap();
    let s0 = m.motion_stats();
    m.queue_move([Some(15.0), None, None], None, 80.0).unwrap();
    m.queue_move([Some(215.0), None, None], None, 80.0).unwrap();
    for i in 1..=10 {
        m.queue_move([Some(215.0 + 2.0 * i as f64), None, None], None, 80.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let s1 = m.motion_stats();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    assert_eq!(s1.runs - s0.runs, 1, "a stop between collinear moves");
    assert_eq!(s1.stops - s0.stops, 0);
    m.shutdown().unwrap();
}

/// K-386: a latency bound on the start rule, not a test of its fix (the
/// rule before K-386 meets it too). A burst of moves (2, 3 or 20 moves
/// from 20 to 220 mm, queued back to back) starts moving within the start
/// lead after the first is queued; a move alone may wait the gather time
/// first. Any burst with less than the horizon of motion before its last
/// move waits the gather too (two 12 mm moves at 80 mm/s: 125 ms, 105
/// before K-386); these bursts have more.
#[test]
fn first_move_latency() {
    let cfg = cfg_with(0.0, 0.01);
    let o = QueueOptions::default();
    let lead = MachineOptions::default().lead.as_secs_f64();
    for n in [1usize, 2, 3, 20] {
        let (m, sim) = up(&cfg, &sim_opts([20.0, 100.0, 0.3]));
        m.queue_move([Some(20.0), Some(100.0), None], None, 150.0)
            .unwrap();
        m.wait_idle().unwrap();
        let s0 = sim.motor_steps();
        let t0 = m.clock().now();
        for i in 0..n {
            let x = 20.0 + 200.0 * (i + 1) as f64 / n as f64;
            m.queue_move([Some(x), None, None], None, 80.0).unwrap();
        }
        let mut k = 0;
        while sim.motor_steps() == s0 && k < 5000 {
            m.clock().sleep(std::time::Duration::from_micros(200));
            k += 1;
        }
        let t = m.clock().elapsed(t0).as_secs_f64();
        println!(
            "{n} moves: motion {:.1} ms after the first was queued",
            t * 1e3
        );
        let bound = if n == 1 {
            lead + o.gather.as_secs_f64()
        } else {
            lead
        };
        assert!(t < bound + 0.01, "{n} moves: {t} s");
        m.wait_idle().unwrap();
        m.shutdown().unwrap();
    }
}
