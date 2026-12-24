// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::trajectory::{DeviceGen, MotorGen, MotorMap, raw_f64};
use kiseki_motion_eval::{ONE, Segment, end_state, state_after};

/// The default `accel-per-hz`.
const SLOPE: f64 = kiseki_config::accelerometer::RESONANCE_ACCEL_PER_HZ;

#[test]
fn the_acceleration_law_is_defined_for_every_cap() {
    assert_eq!(accel_law(5.0, 6000.0, SLOPE), 1000.0);
    assert_eq!(accel_law(40.0, 6000.0, SLOPE), 3000.0);
    assert_eq!(accel_law(130.0, 6000.0, SLOPE), 6000.0);
    // Cap below the floor (the Ender's default 500): the cap everywhere.
    assert_eq!(accel_law(5.0, 500.0, SLOPE), 500.0);
    assert_eq!(accel_law(130.0, 500.0, SLOPE), 500.0);
}

/// Exact integration: the knots' state against a fine numerical one, and
/// the sweep at rest at its start at the end.
#[test]
fn the_sweep_is_continuous_and_ends_at_rest_at_its_start() {
    let s = Schedule::sweep((5.0, 130.0), 6000.0, SLOPE).unwrap();
    let last = s.knots.last().unwrap();
    assert_eq!((last.a, last.v, last.p), (0.0, 0.0, 0.0));
    assert_eq!(s.knots[0].a, 0.0);
    // 62.5 s of sweep plus the closing.
    let sweep_t = s.knots[s.sweep_end].t;
    assert!((sweep_t - 62.5).abs() < 0.3, "{sweep_t}");
    assert!(s.duration() - sweep_t < 1.0);
    assert!(s.peak_accel() <= 6000.0);
    // Velocity and position are continuous: integrate the acceleration on
    // a fine grid and compare with the closed form everywhere.
    let dt = 2e-6;
    let (mut v, mut p, mut t) = (0.0f64, 0.0f64, 0.0f64);
    let mut worst_v = 0.0f64;
    let mut worst_p = 0.0f64;
    let end = 3.0; // the first 3 s (ramp and a chirp from 5 Hz)
    while t < end {
        let a0 = s.accel_at(t);
        let a1 = s.accel_at(t + dt);
        p += v * dt + dt * dt * (2.0 * a0 + a1) / 6.0;
        v += dt * (a0 + a1) / 2.0;
        t += dt;
        worst_v = worst_v.max((v - s.vel_at(t)).abs());
        worst_p = worst_p.max((p - s.pos_at(t)).abs());
    }
    assert!(worst_v < 1e-3, "{worst_v}");
    assert!(worst_p < 1e-5, "{worst_p}");
}

/// The steady part: velocity peak `M/(8f)`, travel `M/(24f²)`, half periods
/// `1/(2f)` of the chirp.
#[test]
fn steady_lobes_have_the_designed_size() {
    let s = Schedule::sweep((5.0, 130.0), 6000.0, SLOPE).unwrap();
    for f in [10.0, 40.0, 100.0, 130.0 - 1.0] {
        let t = (f - 5.0) / SWEEP_RATE;
        let k = s.piece_at(t);
        let (k0, k1) = (s.knots[k], s.knots[k + 1]);
        let tau = k1.t - k0.t;
        let fl = (k0.f + k1.f) / 2.0;
        assert!((tau * 2.0 * fl - 1.0).abs() < 2e-3, "f {f}: tau {tau}");
        let m = accel_law(fl, 6000.0, SLOPE);
        // Travel of the half period.
        let lobe = (k1.p - k0.p).abs();
        assert!((lobe / (m * tau * tau / 6.0) - 1.0).abs() < 0.02, "f {f}");
        // Peak speed inside it.
        let vmax = (0..=100)
            .map(|i| s.vel_at(k0.t + tau * i as f64 / 100.0).abs())
            .fold(0.0, f64::max);
        assert!(
            (vmax / (m / (8.0 * fl)) - 1.0).abs() < 0.05,
            "f {f}: {vmax}"
        );
    }
    // Peak-to-peak travel at 130 Hz: M / (24 f²) = 14.8 µm.
    assert!((6000.0 / (24.0 * 130.0f64.powi(2)) - 0.0148).abs() < 1e-4);
}

#[test]
fn segment_rate_is_max_2f_50() {
    let s = Schedule::sweep((5.0, 130.0), 6000.0, SLOPE).unwrap();
    let r = s.segment_rate();
    assert!((250.0..=270.0).contains(&r), "{r}");
    // Pieces of at most 20 ms: at most 2f + 50 per second at every f.
    let s = Schedule::sweep((5.0, 20.0), 6000.0, SLOPE).unwrap();
    let r = s.segment_rate();
    assert!((50.0..=90.0).contains(&r), "{r}");
    let s = Schedule::sweep((5.0, 150.0), 6000.0, SLOPE).unwrap();
    assert!(s.segment_rate() <= 310.0);
}

/// A stop from any knot: the knots up to it unchanged, `M` to 0 over one
/// period, the velocity zeroed, at rest; the motion after the knot at
/// most one period plus the zeroing (`stop_tail`).
#[test]
fn a_stop_ramps_down_and_ends_at_rest() {
    let s = Schedule::sweep((5.0, 130.0), 6000.0, SLOPE).unwrap();
    for t in [0.05, 0.3, 2.5, 20.0, 50.0, 62.0] {
        let k = s.piece_at(t) + 1;
        let st = s.stop_after(k);
        assert_eq!(&st.knots[..=k], &s.knots[..=k]);
        let l = st.knots.last().unwrap();
        assert_eq!((l.a, l.v), (0.0, 0.0));
        let kk = s.knots[k];
        let tau = 1.0 / (2.0 * kk.f);
        let after = st.duration() - kk.t;
        let zero = CLOSE_MIN.max(tau);
        assert!(after <= 2.0 * tau + 2.0 * zero + 1e-9, "t {t}: {after}");
        assert!(st.peak_accel() <= 6000.0);
        // Within the worst stop's travel (`stop_bounds`, which the
        // pre-flight checks; a stop goes further than the sweep itself).
        let (lo, hi) = st.extent();
        let (b, (slo, shi)) = (s.stop_bounds(), s.extent());
        assert!(
            lo >= b.extent.0.min(slo) - 1e-12 && hi <= b.extent.1.max(shi) + 1e-12,
            "t {t}: {lo} {hi} {:?}",
            b.extent
        );
    }
    // From the closing: unchanged.
    let st = s.stop_after(s.sweep_end);
    assert_eq!(st, s);
}

/// The emitted segments, run through the evaluator, stay within the
/// stated rounding bound of the ideal (3e-4 µstep), end exactly on the
/// target, and never exceed the step cap; a standing motor merges.
#[test]
fn emitted_segments_follow_the_ideal_within_the_rounding_bound() {
    let s = Schedule::sweep((20.0, 50.0), 6000.0, SLOPE).unwrap();
    let map = MotorMap {
        c: [80.0, 80.0, 0.0, 0.0],
        base: 0.5,
    };
    let start: RawPosition = 1000 * i128::from(ONE) + i128::from(ONE / 2);
    let grid = SampleGrid {
        t_ref: 0.0,
        k_ref: 1,
        period: 1.0 / 20_000.0 * (1.0 + 37e-6), // a drifting device clock
    };
    let mut tg = DeviceGen::new(vec![
        (0, MotorGen::new(map, start, 0.1, 1 << 16, 6.0)),
        (1, MotorGen::new(map, start, 0.1, 1 << 16, 6.0)),
    ]);
    let c = [80.0, 0.0];
    let p0 = [raw_f64(start), raw_f64(start)];
    let n = s.knots.len() - 1;
    let targets = [start, start];
    for i in 0..n {
        let rest = (i + 1 == n).then_some(&targets[..]);
        emit_interval(&s, i, 0.0, &mut tg, &c, &p0, &grid, rest).unwrap();
    }
    let segs = |slot: usize| tg.motors[slot].1.out.iter().copied().collect::<Vec<_>>();
    let moving = segs(0);
    let standing = segs(1);
    // One segment per piece for the moving motor.
    let pieces: usize = (0..n).map(|i| s.pieces_of(i)).sum();
    assert!(
        moving.len() <= pieces + 1 && moving.len() + 2 >= pieces,
        "{}",
        moving.len()
    );
    assert!(standing.len() * 5 < moving.len(), "{}", standing.len());
    let last_len = u64::from(moving.last().unwrap().duration);
    let total: u64 = moving.iter().map(|w| u64::from(w.duration)).sum();
    let (mut pos, mut k, mut worst) = (start, 0u64, 0.0f64);
    for w in &moving {
        let seg = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        if k + u64::from(w.duration) < total - last_len {
            for j in 1..=w.duration {
                let kk = k + u64::from(j);
                let p = raw_f64(state_after(pos, &seg, j).unwrap().position);
                let ideal = p0[0] + 80.0 * s.pos_at(grid.t(kk));
                worst = worst.max((p - ideal).abs());
            }
        }
        pos = end_state(pos, &seg).unwrap().position;
        k += u64::from(w.duration);
    }
    // At rest on the start: the closing segment's d1 rounding only.
    assert!(
        (raw_f64(pos) - raw_f64(start)).abs() < 1e-3,
        "{}",
        raw_f64(pos) - raw_f64(start)
    );
    assert!(worst < 3e-4, "worst {worst} µstep");
    let mut pos = start;
    for w in &standing {
        let seg = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        pos = end_state(pos, &seg).unwrap().position;
    }
    assert_eq!(pos, start);
}

fn plan(c: f64, a_cap: f64, band: (f64, f64)) -> Plan {
    Plan {
        axis: "X",
        band,
        a_cap,
        slope: SLOPE,
        glide: None,
        a_cap_from: "resonance-test max-accel".into(),
        config_cap: None,
        position: 117.5,
        min: 0.0,
        max: 235.0,
        max_velocity: 300.0,
        motors: vec![
            MotorShare {
                c,
                step_rate: 0.995 * 5.95 * 20_000.0,
                max_accel: None,
                seg_rate: 384.0,
                name: "stepper_x".into(),
            },
            MotorShare {
                c: 0.0,
                step_rate: 1e5,
                max_accel: None,
                seg_rate: 384.0,
                name: "stepper_y".into(),
            },
        ],
        sample_rate: 1600.0,
    }
}

/// Section 3.5's worked numbers: the Ender defaults (500 mm/s², 80
/// µsteps/mm) are refused before anything moves, naming 40.8 Hz and
/// 5070 mm/s²; 6000 passes; the Trident defaults (3000, 160) pass.
#[test]
fn the_minimum_amplitude_refuses_the_ender_defaults() {
    let e = preflight(&plan(80.0, 500.0, (5.0, 130.0))).unwrap_err();
    assert!(e.contains("above 40.8 Hz"), "{e}");
    assert!(e.contains("at least 5070 mm/s²"), "{e}");
    assert!(e.contains("or measure up to 40 Hz"), "{e}");
    let ok = preflight(&plan(80.0, 6000.0, (5.0, 130.0))).unwrap();
    assert!(
        (ok.min_lobe_usteps - 1.18).abs() < 0.01,
        "{}",
        ok.min_lobe_usteps
    );
    let ok = preflight(&plan(160.0, 3000.0, (5.0, 130.0))).unwrap();
    assert!((ok.min_lobe_usteps - 1.18).abs() < 0.01);
    assert!(ok.segment_rate <= ok.segment_capacity);
}

#[test]
fn every_bound_refuses_before_moving() {
    // Band above 150 Hz, above a quarter of the sample rate, below 5 Hz.
    for band in [(5.0, 151.0), (4.0, 100.0), (50.0, 50.0)] {
        let e = preflight(&plan(80.0, 6000.0, band)).unwrap_err();
        assert!(e.contains("frequency range"), "{e}");
    }
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.sample_rate = 400.0;
    assert!(preflight(&p).unwrap_err().contains("from 5 to 100 Hz"));
    // Too close to a limit for the 5 Hz lobe (1.67 mm) plus the margin.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.position = 1.0;
    assert!(preflight(&p).unwrap_err().contains("axis limits"));
    // Step rate.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.motors[0].step_rate = 1000.0;
    assert!(preflight(&p).unwrap_err().contains("step rate"));
    // A stepper's own max-accel.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.motors[0].max_accel = Some((3000.0, 1.0));
    assert!(preflight(&p).unwrap_err().contains("max-accel"));
    // Velocity.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.max_velocity = 10.0;
    assert!(preflight(&p).unwrap_err().contains("velocity limit"));
    // Segment rate: a device that cannot carry 260/s with 100 ms queued.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.motors[0].seg_rate = 200.0;
    assert!(preflight(&p).unwrap_err().contains("segments/s"));
    // ... which a narrower band avoids.
    let mut p = plan(80.0, 6000.0, (5.0, 90.0));
    p.motors[0].seg_rate = 200.0;
    assert!(preflight(&p).is_ok());
    // No moving motor.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.motors[0].c = 0.0;
    assert!(preflight(&p).unwrap_err().contains("no motor"));
}

/// Review ksk-wrp4 finding 2: a stop goes further than the sweep (from a
/// knot of the ramp-up the velocity is not 0), so the pre-flight's figures
/// are the worst case over the sweep and every stop. Checked independently
/// of [`Schedule::stop_bounds`]: the stop is built by `stop_after` from a
/// dense set of knots (every knot of the ramp-up and the first second,
/// every 3rd elsewhere, every knot of the last lobes and the closing), and
/// its position, velocity and acceleration are sampled every 0.2 ms from
/// the knot to rest; all stay inside what the pre-flight computed, the
/// acceleration within the cap, and every stop ends at rest within
/// `stop.longest`.
#[test]
fn every_stop_stays_inside_the_preflight_figures() {
    for (band, cap) in [
        ((5.0, 130.0), 6000.0),
        ((5.0, 130.0), 300.0),
        ((5.0, 30.0), 50_000.0),
        ((100.0, 150.0), 50_000.0),
        ((20.0, 70.0), 3000.0),
        ((5.0, 40.0), 60.0),
    ] {
        let mut p = plan(1e6, cap, band);
        p.motors[0].step_rate = 1e9;
        p.motors[0].seg_rate = 1e9;
        p.max_velocity = 1e9;
        p.min = -1e3;
        p.max = 1e3;
        p.sample_rate = 3200.0;
        let ck = preflight(&p).unwrap();
        let s = &ck.schedule;
        let n = s.sweep_end;
        let (lo, hi) = ck.extent;
        let eps = 1e-9;
        let (mut wlo, mut whi, mut wv, mut wa, mut longest) =
            (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let one_s = s.knots.partition_point(|k| k.t < 1.0);
        for k in 0..n + 4 {
            let dense =
                k < one_s.max(2 * RAMP_HALF_PERIODS + 2) || k + 2 * RAMP_HALF_PERIODS + 2 >= n;
            if !dense && k % 3 != 0 {
                continue;
            }
            let st = s.stop_after(k.min(s.knots.len() - 2));
            let t0 = s.knots[k.min(n)].t;
            let end = st.duration();
            let l = st.knots.last().unwrap();
            assert_eq!((l.a, l.v), (0.0, 0.0), "{band:?} k {k}");
            if k < n {
                longest = longest.max(end - t0);
            }
            let mut t = t0;
            while t <= end {
                wlo = wlo.min(st.pos_at(t));
                whi = whi.max(st.pos_at(t));
                wv = wv.max(st.vel_at(t).abs());
                wa = wa.max(st.accel_at(t).abs());
                t += 2e-4;
            }
            assert!(
                st.peak_accel() <= cap * (1.0 + 1e-12),
                "{band:?} {cap} k {k}"
            );
            let (a, b) = st.extent();
            assert!(
                a >= lo - eps && b <= hi + eps,
                "{band:?} k {k}: {a} {b} vs {lo} {hi}"
            );
            assert!(
                st.peak_velocity() <= ck.peak_velocity + eps,
                "{band:?} k {k}"
            );
        }
        assert!(
            wlo >= lo - eps && whi <= hi + eps,
            "{band:?}: {wlo} {whi} vs {lo} {hi}"
        );
        assert!(
            wv <= ck.peak_velocity + eps,
            "{band:?}: {wv} vs {}",
            ck.peak_velocity
        );
        assert!(
            wa <= cap * (1.0 + 1e-12) && ck.peak_accel <= cap * (1.0 + 1e-12),
            "{band:?}: {wa}"
        );
        assert!(longest <= ck.stop.longest + eps, "{band:?}: {longest}");
        eprintln!(
            "{band:?} cap {cap}: sweep {:.3}..{:.3} mm {:.2} mm/s; with stops {lo:.3}..{hi:.3} mm {:.2} mm/s {:.0} mm/s², longest tail {:.3} s, segment rate {:.0}/s (sweep {:.0})",
            ck.sweep_extent.0,
            ck.sweep_extent.1,
            s.peak_velocity(),
            ck.peak_velocity,
            ck.peak_accel,
            ck.stop.longest,
            ck.segment_rate,
            s.segment_rate()
        );
    }
    // The figures the review found on the default sweep: the stop's
    // velocity 30.45 mm/s (sweep 22.76) and travel -5.013 mm (sweep -2.602).
    let ck = preflight(&{
        let mut p = plan(80.0, 6000.0, (5.0, 130.0));
        p.min = -1e3;
        p.max = 1e3;
        p
    })
    .unwrap();
    assert!(
        (ck.peak_velocity - 30.45).abs() < 0.01,
        "{}",
        ck.peak_velocity
    );
    assert!((ck.extent.0 + 5.013).abs() < 0.002, "{:?}", ck.extent);
    assert!(
        (ck.sweep_extent.0 + 2.602).abs() < 0.002,
        "{:?}",
        ck.sweep_extent
    );
}

/// The stop's segment rate (sampled tails, each counted with the sweep's
/// pieces before it) is within the pre-flight's figure.
#[test]
fn a_stop_needs_no_more_segments_than_checked() {
    for band in [(5.0, 130.0), (5.0, 20.0), (5.0, 150.0)] {
        let s = Schedule::sweep(band, 6000.0, SLOPE).unwrap();
        let b = s.stop_bounds();
        let all = s.segment_rate().max(b.segment_rate);
        for k in (0..s.sweep_end).step_by(97) {
            let r = s.stop_after(k).segment_rate();
            assert!(r <= all + 1e-9, "{band:?} k {k}: {r} > {all}");
        }
    }
}

/// A printer whose velocity limit sits between the sweep's peak (22.76
/// mm/s) and a stop's (30.45) is refused before anything moves (it passed
/// before the fix); a start too close to a limit is refused with how far
/// to move, and the named position passes.
#[test]
fn the_stop_is_checked_against_the_limits() {
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.max_velocity = 25.0;
    let e = preflight(&p).unwrap_err();
    assert!(e.contains("or a stop during it, reaches 30.5"), "{e}");
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.position = 4.0;
    let e = preflight(&p).unwrap_err();
    assert!(e.contains("towards its maximum first (to 6.02"), "{e}");
    p.position = 6.02;
    preflight(&p).unwrap();
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.min = 0.0;
    p.max = 5.0;
    p.position = 2.5;
    assert!(preflight(&p).unwrap_err().contains("too short"));
}

/// The number after `before` in a message.
fn named(e: &str, before: &str) -> f64 {
    let rest = &e[e.find(before).unwrap_or_else(|| panic!("{e}")) + before.len()..];
    rest.split(' ').next().unwrap().parse().unwrap()
}

/// Delta review N1: the velocity and travel refusals name a remedy that
/// works. The speed and travel are set at the low end, the same at every
/// cap from 1000 mm/s² up; the named starting frequency passes and the one
/// below it does not; the named position passes as printed.
#[test]
fn the_refusals_name_a_remedy_that_works() {
    for cap in [6000.0, 50_000.0] {
        let mut p = plan(80.0, cap, (5.0, 130.0));
        p.max_velocity = 25.0;
        let e = preflight(&p).unwrap_err();
        let f = named(&e, "start the sweep at ");
        p.band.0 = f;
        preflight(&p).unwrap();
        p.band.0 = f - 1.0;
        preflight(&p).unwrap_err();
    }
    // No starting frequency helps: say what the sweep needs.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    p.max_velocity = 5.0;
    let e = preflight(&p).unwrap_err();
    assert!(e.contains("too low for this measurement"), "{e}");
    p.max_velocity = named(&e, "velocity limit of at least ");
    preflight(&p).unwrap();
    // Too close to either limit: going where it says passes.
    for (at, what) in [(4.0, "(to "), (299.5, "(to ")] {
        let mut p = plan(80.0, 6000.0, (5.0, 130.0));
        p.position = at;
        let e = preflight(&p).unwrap_err();
        p.position = named(&e, what);
        preflight(&p).unwrap();
    }
    // An axis shorter than the sweep needs.
    let mut p = plan(80.0, 6000.0, (5.0, 130.0));
    (p.min, p.max, p.position) = (0.0, 6.0, 5.0);
    let e = preflight(&p).unwrap_err();
    p.band.0 = named(&e, "start it at ");
    if let Err(e) = preflight(&p) {
        p.position = named(&e, "(to ");
        preflight(&p).unwrap();
    }
    (p.min, p.max, p.position) = (0.0, 2.0, 1.0);
    p.band.0 = 5.0;
    let e = preflight(&p).unwrap_err();
    assert!(e.contains("too short for this measurement"), "{e}");
}

/// A per-run cap below what one microstep needs names the run's value to
/// raise, and the config's cap.
#[test]
fn the_microstep_refusal_names_the_runs_cap() {
    let mut p = plan(80.0, 3000.0, (5.0, 130.0));
    p.a_cap_from = "the run's max_accel".into();
    p.config_cap = Some(8000.0);
    let e = preflight(&p).unwrap_err();
    assert!(
        e.contains("raise the run's max_accel to at least 5070 mm/s² (resonance-test max-accel allows up to 8000)"),
        "{e}"
    );
    p.config_cap = Some(4000.0);
    let e = preflight(&p).unwrap_err();
    assert!(
        e.contains("resonance-test max-accel (4000 mm/s²) must both be at least 5070"),
        "{e}"
    );
}

/// Every interval of `s` emitted for one device's motors (`c` per motor,
/// 20 kHz grid, segments up to `MAX_DURATION`), each motor ending at rest
/// on the whole microsteps nearest the schedule's end. The segments per
/// motor, or the generator's refusal.
fn emit_all(s: &Schedule, c: &[f64], start: RawPosition) -> Result<Vec<Vec<Segment>>, GenError> {
    let grid = SampleGrid {
        t_ref: 0.0,
        k_ref: 1,
        period: 1.0 / 20_000.0,
    };
    let map = MotorMap {
        c: [c[0], 0.0, 0.0, 0.0],
        base: 0.5,
    };
    let mut tg = DeviceGen::new(
        c.iter()
            .enumerate()
            .map(|(i, _)| {
                (
                    i,
                    MotorGen::new(map, start, 0.1, kiseki_motion_eval::MAX_DURATION, 120.0),
                )
            })
            .collect(),
    );
    let p0 = vec![raw_f64(start); c.len()];
    let end_p = s.knots.last().unwrap().p;
    let targets: Vec<RawPosition> = c
        .iter()
        .map(|&cm| start + (cm * end_p).round() as i128 * i128::from(ONE))
        .collect();
    let n = s.knots.len() - 1;
    for i in 0..n {
        let rest = (i + 1 == n).then_some(&targets[..]);
        emit_interval(s, i, 0.0, &mut tg, c, &p0, &grid, rest)?;
    }
    Ok(tg
        .motors
        .iter()
        .map(|(_, m)| {
            m.out
                .iter()
                .map(|w| Segment {
                    duration: w.duration,
                    d1: w.d1,
                    d2: w.d2,
                    d3: w.d3,
                })
                .collect()
        })
        .collect())
}

/// Point 7 of the ksk-wrp4 fix round. At the extremes (`resonance-test
/// max-accel` at its config maximum 50 000 mm/s², the band 5 to 150 Hz;
/// 80 microsteps/mm: 16 microsteps, 200 steps, 40 mm, the coarsest X/Y of
/// the committed configs; 3200/mm: 64 microsteps on the 4 mm lead, the
/// finest committed combination; 25 600/mm: 256 microsteps, 400 steps,
/// 4 mm, beyond any committed config; Cartesian X, one motor, and CoreXY Y,
/// two motors of opposite sign):
///
/// * the pre-flight either refuses cleanly (here the step rate, with a
///   G0B1-like 5.95 steps per 50 µs tick) or every segment of the whole
///   sweep and of the worst stop is valid on the wire (`validate`: no term
///   out of range), and
/// * the device's evaluator (`Evaluator`, tick by tick, as the firmware
///   runs it) and the host's mirror (`state_after` / `end_state`, as the
///   queue's stream log computes it) agree to the bit at every sample, and
/// * the executed position follows the ideal within 3·10⁻⁴ microstep at
///   the committed X/Y resolutions (up to 200/mm; 10⁻³ beyond) and
///   ends at rest on its target (to the closing segment's rounding,
///   below 10⁻³ microstep).
///
/// The figures: the largest |d1| per sample and the largest term the
/// generator produced are printed.
#[test]
fn the_extremes_fit_the_wire_and_the_mirror_is_bit_exact() {
    let band = (5.0, 150.0);
    let cap = 50_000.0;
    let s = Schedule::sweep(band, cap, SLOPE).unwrap();
    // The stop that travels furthest (from the ramp-up).
    let worst_k = (0..60)
        .min_by(|&a, &b| {
            let ea = s.stop_after(a).extent().0;
            let eb = s.stop_after(b).extent().0;
            ea.partial_cmp(&eb).unwrap()
        })
        .unwrap();
    let start: RawPosition = 100_000 * i128::from(ONE) + i128::from(ONE / 2);
    for (name, c) in [
        ("X cartesian 80/mm", vec![80.0]),
        ("Y corexy 80/mm", vec![80.0, -80.0]),
        ("X cartesian 3200/mm", vec![3200.0]),
        ("Y corexy 3200/mm", vec![3200.0, -3200.0]),
        ("X cartesian 25600/mm", vec![25_600.0]),
    ] {
        let mut p = plan(c[0], cap, band);
        p.sample_rate = 3200.0;
        p.min = -1e3;
        p.max = 1e3;
        p.max_velocity = 500.0;
        p.motors[0].seg_rate = 1e9;
        if c.len() == 2 {
            p.motors[1].c = c[1];
            p.motors[1].step_rate = p.motors[0].step_rate;
        }
        match preflight(&p) {
            Err(e) => {
                eprintln!("{name}: refused: {e}");
                assert!(e.contains("step rate"), "{name}: {e}");
                continue;
            }
            Ok(ck) => eprintln!("{name}: peak {:.2} mm/s", ck.peak_velocity),
        }
        let mut scheds = vec![("sweep", s.clone()), ("worst stop", s.stop_after(worst_k))];
        if c[0] <= 200.0 {
            // With a glide, and a stop of it at full speed in the sweep.
            let g = Glide {
                distance: -40.0,
                ..GLIDE
            };
            let s = Schedule::gliding(band, cap, SLOPE, &g).unwrap();
            let fast = (s.sweep_end / 2..s.sweep_end)
                .max_by(|a, b| s.knots[*a].gv.abs().total_cmp(&s.knots[*b].gv.abs()))
                .unwrap();
            let stop = s.stop_after(fast);
            scheds.extend([("gliding sweep", s), ("stop of a glide", stop)]);
        }
        for (what, sched) in scheds {
            let segs =
                emit_all(&sched, &c, start).unwrap_or_else(|e| panic!("{name} {what}: {}", e.0));
            for (slot, segs) in segs.iter().enumerate() {
                let (mut pos, mut k) = (start, 0u64);
                let mut dev = kiseki_motion_eval::Evaluator::new(start);
                let (mut worst, mut max_d1) = (0.0f64, 0i64);
                let total: u64 = segs.iter().map(|w| u64::from(w.duration)).sum();
                let last_len = u64::from(segs.last().unwrap().duration);
                for w in segs {
                    let (d1, _, _) = kiseki_motion_eval::validate(pos, w)
                        .unwrap_or_else(|e| panic!("{name} {what}: {w:?}: {e:?}"));
                    max_d1 = max_d1.max(d1.abs());
                    dev.load(w).unwrap();
                    for j in 1..=w.duration {
                        dev.tick().unwrap();
                        let host = state_after(pos, w, j).unwrap().position;
                        assert_eq!(
                            dev.position(),
                            host,
                            "{name} {what}: sample {}",
                            k + u64::from(j)
                        );
                        if k + u64::from(w.duration) < total - last_len {
                            // Sample `kk` is at `(kk - 1)` periods (the grid).
                            let t = (k + u64::from(j) - 1) as f64 / 20_000.0;
                            let ideal = raw_f64(start) + c[slot] * sched.pos_at(t);
                            worst = worst.max((raw_f64(host) - ideal).abs());
                        }
                    }
                    let end = end_state(pos, w).unwrap().position;
                    assert_eq!(dev.position(), end, "{name} {what}");
                    pos = end;
                    k += u64::from(w.duration);
                }
                let target = start
                    + (c[slot] * sched.knots.last().unwrap().p).round() as i128 * i128::from(ONE);
                // At rest on its target to the closing segment's d1
                // rounding (the mirror knows the exact end).
                let off = (raw_f64(pos) - raw_f64(target)).abs();
                assert!(off < 1e-3, "{name} {what}: {off} µstep from its target");
                // 3·10⁻⁴ (the stated bound) at the committed X/Y
                // resolutions; at 3200/mm and above the format's precision
                // per sample is lower (seen 9.2·10⁻⁴), still below 10⁻³.
                let bound = if c[slot].abs() <= 200.0 { 3e-4 } else { 1e-3 };
                assert!(worst < bound, "{name} {what}: {worst} µstep");
                eprintln!(
                    "{name} {what} motor {slot}: {} segments, {k} samples, bit-exact; worst {worst:.1e} µstep; largest d1 {max_d1} ({:.1} µstep/sample)",
                    segs.len(),
                    max_d1 as f64 / ONE as f64
                );
            }
        }
    }
}

const GLIDE: Glide = Glide {
    distance: 40.0,
    accel: 400.0,
    centred: false,
};

const CENTRED: Glide = Glide {
    centred: true,
    ..GLIDE
};

/// The glide's own shape: from turn to turn the distance asked for, the
/// speed of [`Glide::speed`], its full acceleration at every turn, at rest
/// where it started at the end, and little left of it from 5 Hz on.
#[test]
fn a_glide_has_the_distance_and_speed_asked_for() {
    let sizes = [(40.0, 400.0), (-40.0, 400.0), (5.0, 100.0), (200.0, 5000.0)];
    for (i, (distance, accel)) in sizes.into_iter().chain(sizes).enumerate() {
        let g = Glide {
            distance,
            accel,
            centred: i >= sizes.len(),
        };
        let (passes, total) = g.passes(3.0);
        assert!(passes % 2 == 0 && total >= 3.0, "{passes} {total}");
        let k = g.knots(passes);
        assert!((k.last().unwrap().0 - total).abs() < 1e-12);
        let (mut v, mut p, mut top) = (0.0, 0.0, 0.0f64);
        let mut turns = Vec::new();
        for w in k.windows(2) {
            let ((t0, a0), (t1, a1)) = (w[0], w[1]);
            let d = t1 - t0;
            let (v0, p0) = (v, p);
            (v, p) = advance(v, p, a0, a1, d);
            if a0 == a1 && v0 * v < 0.0 {
                // A turn, at the full acceleration.
                assert_eq!(a0.abs(), accel);
                turns.push(p0 + v0 * (-v0 / a0) / 2.0);
            } else if a0 == -a1 {
                let mid = v0 + a0 * d / 4.0;
                top = top.max(mid.abs());
            }
        }
        assert!(v.abs() < 1e-9 && p.abs() < 1e-9, "{v} {p}");
        assert_eq!(turns.len(), passes - 1 + 2 * usize::from(g.centred));
        for w in turns.windows(2) {
            assert!(((w[1] - w[0]).abs() - distance.abs()).abs() < 1e-9);
        }
        // The first turn: a whole pass from the start, or half of one.
        let e = g.end_unit();
        let first = if g.centred { distance / 2.0 } else { distance };
        let past = turns[0] * distance.signum() - first.abs();
        assert!((past - accel * e * e / 24.0).abs() < 1e-9, "{past}");
        assert!((top - g.speed()).abs() < 1e-9, "{top}");
        assert!((top / (distance.abs() * accel).sqrt() - 0.849).abs() < 1e-3);
    }
    // Harmonics of the default from 5 Hz on, against its acceleration.
    let k = GLIDE.knots(20);
    let period = 12.0 * GLIDE.unit();
    let n = 20_000;
    let from = k[3].0;
    for h in (1..40).filter(|h| f64::from(*h) / period >= 5.0) {
        let (mut re, mut im, mut i) = (0.0, 0.0, 0);
        for j in 0..n {
            let x = f64::from(j) / f64::from(n);
            let a = value(&k, &mut i, from + x * period);
            let w = std::f64::consts::TAU * f64::from(h) * x;
            (re, im) = (re + a * w.cos(), im + a * w.sin());
        }
        let part = 2.0 * f64::hypot(re, im) / f64::from(n) / GLIDE.accel;
        assert!(part < 0.0301, "harmonic {h}: {part}");
    }
}

/// The gliding sweep is the plain one, later, plus the glide: at every knot
/// and between them; at rest at the start at both ends; both end together.
#[test]
fn a_gliding_sweep_is_the_sum_of_both() {
    for (g, band, slope) in [
        (GLIDE, (5.0, 130.0), 75.0),
        (CENTRED, (5.0, 130.0), 75.0),
        (
            Glide {
                distance: -40.0,
                ..CENTRED
            },
            (30.0, 60.0),
            150.0,
        ),
        (
            Glide {
                distance: 200.0,
                accel: 100.0,
                centred: false,
            },
            (5.0, 40.0),
            10.0,
        ),
        (
            Glide {
                distance: 40.0,
                accel: 1500.0,
                centred: true,
            },
            (5.0, 150.0),
            500.0,
        ),
    ] {
        let s = Schedule::gliding(band, 6000.0, slope, &g).unwrap();
        let plain = Schedule::sweep(band, 6000.0 - g.accel, slope).unwrap();
        let (passes, total) = g.passes(plain.duration());
        assert!((s.duration() - total).abs() < 1e-9);
        assert!((s.lead + plain.duration() - total).abs() < 1e-9);
        assert!(s.lead < 12.0 * g.unit() + 1e-9);
        let under = g.knots(passes);
        let last = s.knots.last().unwrap();
        assert_eq!((last.a, last.v, last.p), (0.0, 0.0, 0.0));
        let (end, plain_end) = (s.knots[s.sweep_end].t, plain.knots[plain.sweep_end].t);
        assert!((end - s.lead - plain_end).abs() < 1e-9);
        assert!((s.frequency_at(end) - plain.frequency_at(plain_end)).abs() < 1e-6);
        assert_eq!(s.frequency_at(s.lead / 2.0), band.0);
        // A stop is never far away.
        for w in s.knots[..=s.sweep_end].windows(2) {
            assert!(w[1].t - w[0].t <= LEAD_MAX + 1e-9 && w[1].t > w[0].t);
        }
        let (mut i, mut gv, mut gp, mut prev) = (0, 0.0, 0.0, (0.0, 0.0));
        for k in &s.knots {
            let a = value(&under, &mut i, k.t.min(total));
            assert!((k.ga - a).abs() < 1e-6, "{k:?} {a}");
            (gv, gp) = advance(gv, gp, prev.1, k.ga, k.t - prev.0);
            prev = (k.t, k.ga);
            let t = k.t - s.lead;
            assert!(
                (k.a - k.ga - plain.accel_at(t)).abs() < 1e-6 * k.a.abs().max(1.0),
                "{k:?}"
            );
            assert!((k.gv - gv).abs() < 1e-8);
            assert!((k.v - gv - plain.vel_at(t)).abs() < 1e-7, "{k:?}");
            assert!((k.p - gp - plain.pos_at(t)).abs() < 1e-7, "{k:?}");
        }
    }
}

/// A stop from **every** knot, for slopes, caps, bands and glides from one
/// end of their ranges to the other, both ways: at rest (velocity and
/// acceleration 0) at its end; inside the pre-flight's travel, speed,
/// acceleration and time; the two parts together within the cap. Computed
/// here from the knots of the tail by sampling, not by
/// [`Schedule::stop_bounds`].
#[test]
fn a_stop_from_every_knot_of_a_gliding_sweep_is_within_the_bounds() {
    let mut runs = 0;
    for slope in [10.0, 75.0, 225.0, 500.0] {
        for cap in [900.0, 6000.0, 50_000.0] {
            for (distance, accel) in [(5.0, 230.0), (40.0, 400.0), (200.0, 100.0), (110.0, 5000.0)]
            {
                if accel > cap / 2.0 {
                    continue;
                }
                for (sign, band, centred) in [
                    (1.0, (5.0, 40.0), false),
                    (-1.0, (5.0, 40.0), false),
                    (1.0, (30.0, 60.0), false),
                    (1.0, (5.0, 40.0), true),
                    (-1.0, (30.0, 60.0), true),
                ] {
                    let g = Glide {
                        distance: distance * sign,
                        accel,
                        centred,
                    };
                    let s = Schedule::gliding(band, cap, slope, &g).unwrap();
                    let b = s.stop_bounds();
                    let mut found = StopBounds::default();
                    for k in 0..s.sweep_end {
                        let tail = s.stop_tail(k);
                        let mut prev = s.knots[k];
                        for n in &tail {
                            let d = n.t - prev.t;
                            assert!(d > 0.0, "{g:?} k {k}: {tail:?}");
                            assert!(n.a.abs() <= cap * (1.0 + 1e-12), "{g:?} k {k}: {}", n.a);
                            assert!(n.ga.abs() <= accel * (1.0 + 1e-12));
                            for j in 0..=8 {
                                let x = f64::from(j) / 8.0 * d;
                                let jerk = (n.a - prev.a) / d;
                                let v = prev.v + prev.a * x + jerk * x * x / 2.0;
                                let p = prev.p
                                    + prev.v * x
                                    + prev.a * x * x / 2.0
                                    + jerk * x * x * x / 6.0;
                                found.peak_velocity = found.peak_velocity.max(v.abs());
                                found.extent.0 = found.extent.0.min(p);
                                found.extent.1 = found.extent.1.max(p);
                            }
                            prev = *n;
                        }
                        let end = tail.last().unwrap();
                        let before = tail[tail.len() - 2];
                        // Set to 0 at the end: what the pieces give is 0 too.
                        let (v, _) = advance(before.v, before.p, before.a, end.a, end.t - before.t);
                        assert!(v.abs() < 1e-8, "{g:?} k {k}: {v}");
                        assert_eq!((end.a, end.v), (0.0, 0.0));
                        found.longest = found.longest.max(end.t - s.knots[k].t);
                    }
                    let what = format!("{slope} {cap} {g:?} {band:?}: {found:?} {b:?}");
                    assert!(found.extent.0 >= b.extent.0 - 1e-9, "{what}");
                    assert!(found.extent.1 <= b.extent.1 + 1e-9, "{what}");
                    assert!(found.peak_velocity <= b.peak_velocity + 1e-9, "{what}");
                    assert!((found.longest - b.longest).abs() < 1e-9, "{what}");
                    // ... and not far above what stops do.
                    assert!(b.peak_velocity < found.peak_velocity * 1.05, "{what}");
                    assert!(
                        b.extent.1 - b.extent.0 < (found.extent.1 - found.extent.0) * 1.05,
                        "{what}"
                    );
                    // The glide's part of a stop hardly passes its turns.
                    let plain = Schedule::sweep(band, cap - accel, slope).unwrap();
                    let (e, pb) = (plain.extent(), plain.stop_bounds());
                    let room = (e.1.max(pb.extent.1) - e.0.min(pb.extent.0)) + distance;
                    assert!(
                        b.extent.1 - b.extent.0 < room + distance * 0.02,
                        "{what} {room}"
                    );
                    assert!(
                        b.longest
                            <= (pb.longest + LEAD_MAX).max(g.speed() / accel + 2.0 * CLOSE_MIN),
                        "{what}"
                    );
                    // The schedule as the queue runs it, for some.
                    for k in (0..s.sweep_end).step_by(211) {
                        let st = s.stop_after(k);
                        assert_eq!(&st.knots[..=k], &s.knots[..=k]);
                        assert_eq!(&st.knots[k + 1..], &s.stop_tail(k)[..]);
                        let all = s.segment_rate().max(b.segment_rate);
                        assert!(st.segment_rate() <= all + 1e-9);
                    }
                    runs += 1;
                }
            }
        }
    }
    println!("{runs} schedules");
}

fn gliding_plan(slope: f64, g: Option<Glide>) -> Plan {
    Plan {
        slope,
        glide: g,
        ..plan(80.0, 10_000.0, (5.0, 130.0))
    }
}

/// The default run on the default sweep: its figures (documented), about
/// its start, and where that does not fit towards the roomier side.
#[test]
fn the_default_glide_fits_a_small_axis_from_its_middle() {
    let mut p = gliding_plan(SLOPE, Some(GLIDE));
    (p.min, p.max, p.position) = (0.0, 120.0, 60.0);
    let c = preflight(&p).unwrap();
    println!(
        "travel {:?}, sweep {:?}, {} mm/s, {} mm/s², {} s, lead {} s, segments {}/s, longest stop {} s",
        c.extent,
        c.sweep_extent,
        c.peak_velocity,
        c.peak_accel,
        c.schedule.duration(),
        c.schedule.lead,
        c.segment_rate,
        c.stop.longest
    );
    let about = |e: (f64, f64)| e.0 > -24.5 && e.1 < 24.5 && e.1 - e.0 > 40.0;
    assert!(about(c.extent), "{:?}", c.extent);
    assert!(c.peak_accel <= 10_000.0);
    for (position, centred) in [(26.0, true), (94.0, true), (20.0, false), (100.0, false)] {
        p.position = position;
        let e = preflight(&p).unwrap().extent;
        assert_eq!(about(e), centred, "{position}: {e:?}");
        // Off centre, towards the room.
        if !centred {
            let far = if position < 60.0 { e.1 } else { -e.0 };
            assert!(far > 40.0, "{position}: {e:?}");
        }
    }
    // Without a glide nothing changed.
    p.glide = None;
    let c = preflight(&p).unwrap();
    let plain = Schedule::sweep(p.band, p.a_cap, p.slope).unwrap();
    assert_eq!(c.schedule, plain);
}

/// No room or too fast: what the message says to do passes, each way of it.
#[test]
fn a_glide_that_does_not_fit_says_what_does() {
    let mut seen = Vec::new();
    for slope in [SLOPE, 225.0] {
        for (min, max, at) in [
            (0.0, 80.0, 40.0),
            (0.0, 235.0, 1.5),
            (0.0, 60.0, 30.0),
            (0.0, 60.0, 3.0),
            (0.0, 40.0, 38.0),
            (0.0, 40.0, 20.0),
            (0.0, 14.0, 7.0),
            (0.0, 14.0, 1.0),
        ] {
            let mut p = gliding_plan(slope, Some(GLIDE));
            (p.min, p.max, p.position) = (min, max, at);
            let Err(e) = preflight(&p) else { continue };
            println!("{e}\n");
            let mut any = false;
            if e.contains("(to ") {
                any = true;
                let mut q = p.clone();
                q.position = named(&e, "(to ");
                if e.contains("then: ") {
                    q.glide = None;
                }
                preflight(&q).unwrap();
                seen.push("move");
            }
            if let Some(i) = e.find("--glide-distance ") {
                any = true;
                let n: String = e[i + 17..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                let mm: f64 = n.parse().unwrap();
                let mut q = p.clone();
                if e.contains(&format!("move X to {:.2}", (min + max) / 2.0)) {
                    q.position = (min + max) / 2.0;
                    seen.push("middle");
                }
                q.glide = (mm > 0.0).then_some(Glide {
                    distance: mm,
                    ..GLIDE
                });
                seen.push(if mm > 0.0 { "shorter" } else { "none" });
                if !e.contains("then: ") {
                    preflight(&q).unwrap();
                    if mm > 0.0 {
                        q.glide = Some(Glide {
                            distance: mm + 1.0,
                            ..GLIDE
                        });
                        preflight(&q).unwrap_err();
                    }
                }
            }
            assert!(any, "{e}");
        }
    }
    for what in ["move", "middle", "shorter", "none"] {
        assert!(seen.contains(&what), "{what}: {seen:?}");
    }
    // The speed and step limits.
    for limit in [90.0, 40.0, 31.0] {
        let mut p = gliding_plan(SLOPE, Some(GLIDE));
        p.max_velocity = limit;
        let e = preflight(&p).unwrap_err();
        println!("{e}\n");
        assert!(e.contains("above the velocity limit"), "{e}");
        let n: String = e[e.find("--glide-distance ").unwrap() + 17..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let mm: f64 = n.parse().unwrap();
        p.glide = (mm > 0.0).then_some(Glide {
            distance: mm,
            ..GLIDE
        });
        preflight(&p).unwrap();
    }
    let mut p = gliding_plan(SLOPE, Some(GLIDE));
    p.motors[0].step_rate = 90.0 * 80.0;
    let e = preflight(&p).unwrap_err();
    assert!(
        e.contains("step rate") && e.contains("`--glide-distance"),
        "{e}"
    );
}

/// A glide that cannot help is refused, with the least that can.
#[test]
fn a_glide_that_is_too_slow_or_turns_too_often_is_refused() {
    let mut by_accel = 0;
    for (slope, distance, accel, want) in [
        (
            300.0,
            10.0,
            400.0,
            "less than twice the shaking's own 38 mm/s",
        ),
        (75.0, 5.0, 400.0, "turns 4.4 times a second"),
        (75.0, 40.0, 5000.0, "turns 5.5 times a second"),
        (500.0, 40.0, 400.0, "too slow"),
        (500.0, 200.0, 100.0, "too slow"),
    ] {
        let mut p = gliding_plan(
            slope,
            Some(Glide {
                distance,
                accel,
                centred: false,
            }),
        );
        p.a_cap = 20_000.0;
        let e = preflight(&p).unwrap_err();
        println!("{e}\n");
        assert!(e.contains(want), "{e}");
        if e.contains("glide at least ") {
            let distance = named(&e, "glide at least ");
            p.glide = Some(Glide {
                distance,
                accel,
                centred: false,
            });
            (p.min, p.max, p.max_velocity) = (-500.0, 500.0, 2000.0);
            p.motors[0].step_rate = 1e6;
            preflight(&p).unwrap();
            p.glide = Some(Glide {
                distance: distance - 1.0,
                accel,
                centred: false,
            });
            preflight(&p).unwrap_err();
        }
        if e.contains("accelerate it by ") {
            let accel = named(
                &e,
                if e.contains("by at least ") {
                    "by at least "
                } else {
                    "by at most "
                },
            );
            p.glide = Some(Glide {
                distance,
                accel,
                centred: false,
            });
            (p.min, p.max, p.max_velocity) = (-500.0, 500.0, 2000.0);
            p.motors[0].step_rate = 1e6;
            preflight(&p).unwrap();
            by_accel += 1;
        }
    }
    assert!(by_accel >= 3, "{by_accel}");
    // The cap: the glide's share comes on top of the shaking's.
    let e = preflight(&Plan {
        a_cap: 500.0,
        ..gliding_plan(SLOPE, Some(GLIDE))
    })
    .unwrap_err();
    assert!(e.contains("at least 5470 mm/s²"), "{e}");
    let e = preflight(&Plan {
        a_cap: 5400.0,
        ..gliding_plan(SLOPE, Some(GLIDE))
    })
    .unwrap_err();
    assert!(e.contains("at least 5470 mm/s²"), "{e}");
    preflight(&Plan {
        a_cap: 5470.0,
        ..gliding_plan(SLOPE, Some(GLIDE))
    })
    .unwrap();
    let mut p = Plan {
        a_cap: 700.0,
        band: (5.0, 40.0),
        ..gliding_plan(SLOPE, Some(GLIDE))
    };
    let e = preflight(&p).unwrap_err();
    println!("{e}\n");
    assert!(
        e.contains("more than half") && e.contains("--glide-accel 220"),
        "{e}"
    );
    p.glide = Some(Glide {
        accel: 220.0,
        ..GLIDE
    });
    preflight(&p).unwrap();
}

/// Going exactly where a message says is accepted, at both limits, with and
/// without the glide.
#[test]
fn going_exactly_where_the_message_says_passes() {
    let (mut followed, glide) = (0, Some(GLIDE));
    for slope in [75.0, 150.0, 225.0] {
        for max in [90.0, 120.0, 235.0, 300.0] {
            for g in [None, glide] {
                for band in [(5.0, 130.0), (5.0, 40.0), (20.0, 60.0)] {
                    for at in [0.5, max - 0.5] {
                        let mut p = plan(80.0, 8000.0, band);
                        (p.slope, p.max, p.position, p.glide) = (slope, max, at, g);
                        p.max_velocity = 500.0;
                        let Err(e) = preflight(&p) else { continue };
                        if !e.contains("(to ") {
                            continue;
                        }
                        followed += 1;
                        p.position = named(&e, "(to ");
                        preflight(&p).unwrap_or_else(|e2| panic!("{e}: then {e2}"));
                    }
                }
            }
        }
    }
    assert!(followed > 50, "{followed}");
}
