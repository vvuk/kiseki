// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The resonance measurement end to end on the simulator, in virtual time
//! (5 and 14): the
//! CoreXY with the EBB36's ADXL345 (`configs/sim/corexy-accel-ebb36.kdl`),
//! the independent time-domain plant of slice 3 (`kiseki_machine::sim::plant`,
//! no code shared with the analysis), the excitation through the print-time
//! queue, the stream, the analysis. Most tests run narrowed bands (a
//! supported parameter); the full 5 to 130 Hz sweeps take about 5 s each,
//! below the slow list's 10 s.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::sim::plant::{AxisPlant, SimPlantSpec};
use kiseki_machine::{
    Machine, MachineError, MachineOptions, MeasureProgress, MeasureRequest, MeasureResult,
    QueueOptions, State,
};
use kiseki_sim::{AccelSource, SimAccelFault, SimAccelSpec, SimTx};
use std::time::Duration;

struct Rig {
    m: Machine,
    sim: SimPrinter,
}

fn rig_with(plant: SimPlantSpec, spec: SimAccelSpec, capture: bool) -> Rig {
    rig_cfg(config("corexy-accel-ebb36.kdl"), plant, spec, capture)
}

fn rig_cfg(
    cfg: kiseki_config::PrinterConfig,
    plant: SimPlantSpec,
    spec: SimAccelSpec,
    capture: bool,
) -> Rig {
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.plant = Some(plant);
    so.accel_spec = Some(spec);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mo = MachineOptions {
        queue: QueueOptions {
            capture,
            ..QueueOptions::default()
        },
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg.clone(), links, mo).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
    Rig { m, sim }
}

fn rig() -> Rig {
    rig_with(SimPlantSpec::default(), SimAccelSpec::default(), false)
}

fn req(axis: Axis, band: (f64, f64)) -> MeasureRequest {
    MeasureRequest {
        axis: Some(axis),
        f_min: Some(band.0),
        f_max: Some(band.1),
        ..MeasureRequest::default()
    }
}

/// The same with the axis only shaking: for tests of the shaking itself.
fn no_glide(q: MeasureRequest) -> MeasureRequest {
    MeasureRequest {
        glide_distance: Some(0.0),
        ..q
    }
}

/// The excitation's motion after a stop request ends within this, s: the
/// committed knot intervals (the 250 ms horizon plus at most half a period,
/// the interval under way), then the longer of the two parts' stops: the
/// shaking's run to its next knot, ramp-down (one period) and velocity
/// zeroing (two pieces of `max(τ, 25 ms)`), or the default glide's from its
/// highest speed (107 mm/s at 400 mm/s², and two ramps of 25 ms); plus the
/// run's end check and this test's 10 ms poll.
fn stop_bound(f: f64) -> f64 {
    let tau = 1.0 / (2.0 * f);
    let shake = 3.0 * tau + 2.0 * tau.max(0.025);
    let glide = 107.4 / 400.0 + 2.0 * 0.025;
    0.25 + tau + shake.max(glide) + 0.03
}

/// Whether the queue is idle, polled every 10 ms; the time it took, s.
fn time_to_rest(r: &Rig) -> f64 {
    let clk = r.sim.clock().clone();
    let t0 = clk.now();
    for _ in 0..500 {
        if r.m.queue_health().idle {
            return clk.elapsed(t0).as_secs_f64();
        }
        clk.sleep(Duration::from_millis(10));
    }
    panic!("not at rest after 5 s");
}

/// Run a measurement on another thread; `during` runs on this one after
/// `after` of virtual time.
fn measure_with(
    r: &Rig,
    q: &MeasureRequest,
    after: Duration,
    during: impl FnOnce(&Rig) -> f64,
) -> (Result<MeasureResult, MachineError>, f64) {
    let clk = r.sim.clock().clone();
    std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "measure", || r.m.resonance_measure(q, &mut |_| {}))
            .unwrap();
        clk.sleep(after);
        let t = during(r);
        (h.join().unwrap(), t)
    })
}

/// A narrowed sweep across X's 48 Hz mode finds it, returns exactly to
/// its start, touches no shaper, keeps every device above 100 ms queued,
/// and the queue takes moves again afterwards.
#[test]
fn a_narrowed_sweep_finds_the_x_mode() {
    let r = rig();
    let before = r.m.position();
    let shapers = r.m.shapers();
    let mut freqs = Vec::new();
    let res =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |p| {
            if let MeasureProgress::Frequency(f) = p {
                freqs.push(f);
            }
        })
        .unwrap();
    let m0 = res.result.modes[0];
    eprintln!(
        "mode {:.2} Hz zeta {:.3}; {}; samples {} lost {} align {:.2} ms",
        m0.frequency,
        m0.damping,
        res.result.config_line(),
        res.samples,
        res.lost,
        res.alignment_ms
    );
    assert!((m0.frequency / 48.0 - 1.0).abs() < 0.03, "{m0:?}");
    assert!((m0.damping - 0.08).abs() < 0.03, "{m0:?}");
    assert!(res.alignment_ms < 3.0, "{}", res.alignment_ms);
    assert_eq!(r.m.shapers(), shapers);
    assert_eq!(r.m.state(), State::Ready);
    assert_eq!(before.motors, r.m.position().motors, "back at its start");
    assert!(freqs.first().unwrap() < &21.0 && freqs.last().unwrap() > &69.0);
    let st = r.m.motion_stats();
    let main = 0;
    assert!(st.min_buffered[main] >= 0.1, "{:?}", st.min_buffered);
    assert_eq!(st.below_guarantee[main], 0.0);
    r.m.queue_move([Some(160.0), None, None], None, 100.0)
        .unwrap();
    r.m.wait_idle().unwrap();
}

/// Section 5's `measure_finds_two_axis_modes`, full 5 to 130 Hz sweeps of X
/// and Y through the queue against the plant's single modes (X 48 Hz ζ
/// 0.08, Y 37 Hz ζ 0.12, sensor turned 30° and upside down, rate 1 % off):
/// f within 2 %, ζ within 0.03, scale g1 within 0.95 to 1.05.
#[test]
fn measure_finds_two_axis_modes() {
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    let spec = SimAccelSpec {
        rotation: [[c, -s, 0.0], [-s, -c, 0.0], [0.0, 0.0, -1.0]],
        rate_error: 0.01,
        ..SimAccelSpec::default()
    };
    let r = rig_with(SimPlantSpec::default(), spec, false);
    for (axis, f, z) in [(Axis::X, 48.0, 0.08), (Axis::Y, 37.0, 0.12)] {
        let res =
            r.m.resonance_measure(
                &MeasureRequest {
                    axis: Some(axis),
                    ..MeasureRequest::default()
                },
                &mut |_| {},
            )
            .unwrap();
        let m0 = res.result.modes[0];
        eprintln!(
            "{axis:?}: {:.2} Hz ζ {:.3} g1 {:.3} {}",
            m0.frequency,
            m0.damping,
            res.result.orientation.scale,
            res.result.config_line()
        );
        assert!((m0.frequency / f - 1.0).abs() < 0.02, "{axis:?} {m0:?}");
        assert!((m0.damping - z).abs() < 0.03, "{axis:?} {m0:?}");
        let g1 = res.result.orientation.scale;
        assert!((0.95..=1.05).contains(&g1), "{g1}");
    }
}

/// Section 5's `measure_two_mass_plant`: the two-mass chain on X (truth
/// from the plant's eigenvalues, not the fit's family): the stronger mode
/// within 3 %.
#[test]
fn measure_two_mass_plant() {
    let plant = SimPlantSpec {
        x: AxisPlant::TwoMass {
            m1: 0.5,
            m2: 0.3,
            k1: 6.0e4,
            c1: 8.0,
            k2: 5.0e4,
            c2: 4.0,
        },
        ..SimPlantSpec::default()
    };
    let truth = plant.x.modes();
    let r = rig_with(plant, SimAccelSpec::default(), false);
    let res =
        r.m.resonance_measure(
            &MeasureRequest {
                axis: Some(Axis::X),
                ..MeasureRequest::default()
            },
            &mut |_| {},
        )
        .unwrap();
    eprintln!("truth {truth:?}, found {:?}", res.result.modes);
    for m in &res.result.modes {
        let near = truth
            .iter()
            .map(|t| (m.frequency / t.f_hz - 1.0).abs())
            .fold(1.0, f64::min);
        assert!(near < 0.03, "{m:?} vs {truth:?}");
    }
    assert!(!res.result.modes.is_empty());
}

/// Section 5's `suggestion_reduces_ringing`, judged from the plant's own
/// state: after an ordinary queued move stops, the plant's ringing with
/// the suggested shaper applied is at least 5 times lower than unshaped,
/// and within the score's worst case plus 0.02 (slice 2's margin).
///
/// The ringing is the rms of the plant's true X acceleration over 400 ms
/// after the command's last change: for one mode in free decay, ω² times
/// the position ringing the score predicts. The belts run 256 microsteps
/// here: the plant is driven by the microstep staircase, and each 12.5 µm
/// step of the 16-microstep config rings the mode by itself, about 1.5 µm
/// rms whatever the shaper (0.27 of this move's unshaped ringing; with a
/// continuous command the true-parameter shaper leaves 0.000). At 256
/// microsteps that floor is 0.09 µm, 0.018 of unshaped (bean ksk-qtza).
#[test]
fn suggestion_reduces_ringing() {
    let plant = SimPlantSpec {
        record: true,
        ..SimPlantSpec::default()
    };
    let mut cfg = config("corexy-accel-ebb36.kdl");
    for s in &mut cfg.steppers {
        if s.name.starts_with("belt") {
            s.microsteps = 256;
        }
    }
    let r = rig_cfg(cfg, plant, SimAccelSpec::default(), false);
    let res =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap();
    let ring = |r: &Rig| -> f64 {
        r.m.wait_idle().unwrap();
        r.sim.clock().sleep(Duration::from_millis(500));
        let p = r.sim.plant().unwrap();
        let n0 = p.lock().unwrap().log().len();
        r.m.queue_move([Some(170.0), None, None], None, 200.0)
            .unwrap();
        r.m.wait_idle().unwrap();
        r.sim.clock().sleep(Duration::from_millis(600));
        let p = p.lock().unwrap();
        let log = &p.log()[n0..];
        // The commanded motion's end: the last step where the command moved.
        let end = log
            .windows(2)
            .rposition(|w| (w[1].c[0] - w[0].c[0]).abs() > 1e-12)
            .unwrap();
        let tail = &log[end + 1..];
        let t0 = tail[0].t_ns;
        let win: Vec<f64> = tail
            .iter()
            .filter(|s| s.t_ns - t0 < 400_000_000)
            .map(|s| s.a[0])
            .collect();
        let rms = (win.iter().map(|a| a * a).sum::<f64>() / win.len() as f64).sqrt();
        drop(p);
        r.m.move_to([Some(150.0), None, None], 50.0).unwrap();
        rms
    };
    let unshaped = ring(&r);
    r.m.set_input_shaper(Axis::X, Some(res.result.suggestion.shaper))
        .unwrap();
    let shaped = ring(&r);
    let ratio = shaped / unshaped;
    eprintln!(
        "unshaped {unshaped:.1} shaped {shaped:.1} ratio {ratio:.4}; predicted {:.4} worst {:.4}",
        res.result.suggestion.remaining, res.result.suggestion.worst
    );
    assert!(ratio <= 0.2, "{ratio}");
    assert!(ratio <= res.result.suggestion.worst + 0.02, "{ratio}");
}

/// Section 5's `excitation_runs_at_its_frequency`: the commanded
/// acceleration read back from the segments the devices run (the mirror's
/// integers, through the evaluator) has the chirp's local frequency within
/// 0.5 % at 10, 40, 100 and 130 Hz, never exceeds the cap, and no device
/// fell below 100 ms queued during the full sweep.
#[test]
fn excitation_runs_at_its_frequency() {
    let r = rig_with(SimPlantSpec::default(), SimAccelSpec::default(), true);
    let _ = r.m.take_captured_segments();
    let res = r.m.resonance_measure(
        &no_glide(MeasureRequest {
            axis: Some(Axis::X),
            ..MeasureRequest::default()
        }),
        &mut |_| {},
    );
    assert!(res.is_ok(), "{res:?}");
    let segs: Vec<_> =
        r.m.take_captured_segments()
            .into_iter()
            .filter(|(m, _)| *m == 0)
            .map(|(_, s)| s)
            .collect();
    // The commanded acceleration of belt A at every motion tick, from the
    // integers the devices run: inside a segment the per-tick delta's
    // change is `d2 + j d3` (the evaluator's forward differences).
    let t = 1.0 / 20_000.0;
    let spm = 80.0; // belt A µsteps per mm of X (CoreXY: a = x + y)
    let mut acc = Vec::new();
    for w in &segs {
        let d2 = w.d2 as f64 / 2f64.powi(kiseki_motion_eval::d2_frac_bits(w.duration) as i32);
        let d3 = w.d3 as f64 / 2f64.powi(kiseki_motion_eval::d3_frac_bits(w.duration) as i32);
        for j in 0..w.duration {
            acc.push((d2 + f64::from(j) * d3) / (t * t) / spm);
        }
    }
    let peak = acc.iter().fold(0.0f64, |m, a| m.max(a.abs()));
    assert!(peak <= 6000.0 * 1.001, "{peak}");
    // Zero crossings (between ticks, interpolated).
    let mut zc = Vec::new();
    for (k, w) in acc.windows(2).enumerate() {
        if w[0] != 0.0 && (w[0] < 0.0) != (w[1] < 0.0) {
            zc.push((k as f64 + w[0] / (w[0] - w[1])) * t);
        }
    }
    for f in [10.0, 40.0, 100.0, 130.0f64] {
        let tf = (f.min(129.5) - 5.0) / 2.0;
        let i = zc.partition_point(|&z| z < tf);
        let spacing = (zc[i + 4] - zc[i]) / 4.0;
        let local = 1.0 / (2.0 * spacing);
        let planned = 5.0 + 2.0 * (zc[i] + 2.0 * spacing);
        assert!(
            (local / planned - 1.0).abs() < 0.005,
            "f {f}: local {local} planned {planned}"
        );
    }
    let st = r.m.motion_stats();
    assert!(st.min_buffered[0] >= 0.1, "{:?}", st.min_buffered);
    assert_eq!(st.below_guarantee[0], 0.0);
}

/// Every refusal of the pre-flight comes before anything moves.
#[test]
fn excitation_limits_checked_before_moving() {
    let r = rig();
    let before = r.m.position().motors;
    let refuse = |q: MeasureRequest, want: &str| {
        let e = r.m.resonance_check(&q).unwrap_err().to_string();
        assert!(e.contains(want), "{want}: {e}");
        let e =
            r.m.resonance_measure(&q, &mut |_| {})
                .unwrap_err()
                .to_string();
        assert!(e.contains(want), "{want}: {e}");
    };
    refuse(
        MeasureRequest {
            axis: Some(Axis::X),
            max_accel: Some(500.0),
            ..MeasureRequest::default()
        },
        "less than one microstep",
    );
    refuse(
        MeasureRequest {
            axis: Some(Axis::X),
            max_accel: Some(7000.0),
            ..MeasureRequest::default()
        },
        "may only lower",
    );
    for band in [(2.0, 100.0), (5.0, 151.0), (60.0, 40.0), (5.0, f64::NAN)] {
        refuse(req(Axis::X, band), "a sweep can go from 5 to 150 Hz");
    }
    refuse(
        MeasureRequest {
            axis: Some(Axis::Z),
            ..MeasureRequest::default()
        },
        "X or Y",
    );
    refuse(
        MeasureRequest {
            axis: Some(Axis::X),
            accel: Some("bed".into()),
            ..MeasureRequest::default()
        },
        "no accelerometer `bed`",
    );
    assert_eq!(r.m.position().motors, before);
    // Too close to the axis end for the 5 Hz lobes.
    r.m.move_to([Some(1.0), None, None], 100.0).unwrap();
    let x = || MeasureRequest {
        axis: Some(Axis::X),
        ..MeasureRequest::default()
    };
    refuse(no_glide(x()), "axis limits");
    refuse(x(), "no room for the glide of 40 mm");
    // Glide values out of their bounds.
    for (distance, accel, want) in [
        (
            Some(3.0),
            None,
            "glide_distance 3 is neither 0 (no glide) nor in 5..=200 mm",
        ),
        (Some(f64::NAN), None, "nor in 5..=200"),
        (Some(-40.0), None, "nor in 5..=200"),
        (
            None,
            Some(50.0),
            "glide_accel 50 is outside 100..=5000 mm/s²",
        ),
        (Some(0.0), Some(f64::INFINITY), "outside 100..=5000"),
        (
            None,
            Some(4000.0),
            "more than half of resonance-test max-accel",
        ),
    ] {
        refuse(
            MeasureRequest {
                glide_distance: distance,
                glide_accel: accel,
                ..x()
            },
            want,
        );
    }
    // Motion queued.
    r.m.queue_move([Some(100.0), None, None], None, 20.0)
        .unwrap();
    let e =
        r.m.resonance_check(&MeasureRequest {
            axis: Some(Axis::X),
            ..MeasureRequest::default()
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("motion is queued"), "{e}");
    r.m.wait_idle().unwrap();
    // Not homed.
    r.m.disable().unwrap();
    r.m.enable().unwrap();
    let e =
        r.m.resonance_check(&MeasureRequest {
            axis: Some(Axis::X),
            ..MeasureRequest::default()
        })
        .unwrap_err();
    assert!(matches!(e, MachineError::NotHomed { .. }), "{e}");
    // The check gives the figures.
    r.m.home(&[]).unwrap();
    r.m.move_to([Some(150.0), Some(150.0), None], 100.0)
        .unwrap();
    let c =
        r.m.resonance_check(&MeasureRequest {
            axis: Some(Axis::X),
            ..MeasureRequest::default()
        })
        .unwrap();
    assert_eq!(c.band, (5.0, 130.0));
    assert_eq!(c.max_accel, 6000.0);
    assert!(
        (c.segment_rate.0 - 265.0).abs() < 10.0 && c.segment_rate.1 >= 384.0 - 1.0,
        "{:?}",
        c.segment_rate
    );
    assert!(c.min_lobe_usteps >= 1.0);
}

/// Nothing else queues motion while a measurement runs: moves, dwells,
/// homing, force-move and a second measurement are refused at once, and
/// the running measurement's result is the one the same sweep gives on an
/// undisturbed rig (everything is seeded and in virtual time, so equal to
/// the bit).
#[test]
fn a_measurement_is_exclusive() {
    let band = (20.0, 70.0);
    let alone = rig()
        .m
        .resonance_measure(&req(Axis::X, band), &mut |_| {})
        .unwrap();
    let r = rig();
    let (res, _) = measure_with(&r, &req(Axis::X, band), Duration::from_secs(3), |r| {
        let busy = "resonance measurement";
        for e in [
            r.m.queue_move([Some(100.0), None, None], None, 50.0)
                .unwrap_err(),
            r.m.home(&[]).unwrap_err(),
            r.m.force_move([Some(1.0), None, None], None).unwrap_err(),
            r.m.queue_dwell(Duration::from_millis(10)).unwrap_err(),
            r.m.resonance_measure(&req(Axis::Y, (20.0, 40.0)), &mut |_| {})
                .unwrap_err(),
        ] {
            assert!(e.to_string().contains(busy), "{e}");
        }
        0.0
    });
    let res = res.unwrap();
    assert_eq!(res.result.modes, alone.result.modes);
    assert_eq!(res.result.suggestion.shaper, alone.result.suggestion.shaper);
    assert_eq!(res.samples, alone.samples);
    assert_eq!(r.m.state(), State::Ready);
}

/// Section 5's `stop_mid_sweep` and `measurement_leaves_shapers_untouched`:
/// `machine.abort` at 5 Hz and at 130 Hz stops the excitation at rest
/// within the stated bound, no fault, homed, position known, shapers
/// unchanged, and the queue takes moves afterwards.
#[test]
fn abort_mid_sweep_stops_at_rest() {
    for (band, after, f) in [((5.0, 30.0), 1.4, 5.3), ((100.0, 130.0), 13.0, 125.0)] {
        let r = rig();
        let shapers = r.m.shapers();
        let (res, t) = measure_with(
            &r,
            &req(Axis::X, band),
            Duration::from_secs_f64(after),
            |r| {
                r.m.abort();
                time_to_rest(r)
            },
        );
        let e = res.unwrap_err().to_string();
        assert!(e.contains("aborted") && e.contains("at rest"), "{e}");
        assert!(t <= stop_bound(f), "{f} Hz: {t} > {}", stop_bound(f));
        assert_eq!(r.m.state(), State::Ready);
        assert_eq!(r.m.homed(), [true; 3]);
        assert_eq!(r.m.shapers(), shapers);
        r.m.clear_abort_after_command();
        r.m.queue_move([Some(150.0), None, None], None, 50.0)
            .unwrap();
        r.m.wait_idle().unwrap();
    }
}

/// The sensor fails mid-sweep (bus error): the excitation stops at rest
/// promptly, the result is the refusal, no machine fault.
#[test]
fn a_sensor_bus_error_stops_the_sweep() {
    let r = rig();
    let (res, t) = measure_with(
        &r,
        &req(Axis::X, (20.0, 60.0)),
        Duration::from_secs(5),
        |r| {
            r.sim.accel().unwrap().lock().unwrap().fault = SimAccelFault::Bus;
            time_to_rest(r)
        },
    );
    let e = res.unwrap_err().to_string();
    assert!(e.contains("bus error"), "{e}");
    assert!(t <= stop_bound(25.0) + 0.1, "{t}");
    assert_eq!(r.m.state(), State::Ready);
}

/// A stuck sensor (and the sensor of a real-time `--sim` printer, which
/// sees no motion): the analysis refuses, never a confident shaper.
#[test]
fn a_stuck_sensor_is_refused() {
    let r = rig_with(SimPlantSpec::default(), SimAccelSpec::default(), false);
    r.sim.accel().unwrap().lock().unwrap().fault = SimAccelFault::Stuck;
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 40.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    assert!(
        e.contains("do not follow") || e.contains("follows the motion at only"),
        "{e}"
    );
}

/// Section 5's `estop_and_host_loss_mid_sweep` (estop part): the halt
/// faults the machine as for any motion, the motors stop at once, the
/// device ends the stream on the halt; the measurement ends with the fault,
/// no result; the shapers are untouched.
#[test]
fn estop_mid_sweep_halts() {
    let r = rig();
    let shapers = r.m.shapers();
    let (res, _) = measure_with(
        &r,
        &req(Axis::X, (20.0, 60.0)),
        Duration::from_secs(4),
        |r| {
            r.m.halt("emergency stop");
            0.0
        },
    );
    let e = res.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e}");
    assert!(matches!(r.m.state(), State::Faulted(_)));
    let steps = r.sim.motor_steps();
    let polls = r.sim.accel().unwrap().lock().unwrap().polls;
    r.sim.clock().sleep(Duration::from_millis(300));
    assert_eq!(r.sim.motor_steps(), steps, "motors stopped");
    assert_eq!(
        r.sim.accel().unwrap().lock().unwrap().polls,
        polls,
        "stream off"
    );
    assert_eq!(r.m.shapers(), shapers);
}

/// The alignment: every sample shifted by the worst case of the stated
/// bound (3 ms either way) leaves the mode within 3 % (the fit's delay
/// term absorbs it).
#[test]
fn the_result_is_insensitive_to_the_alignment_bound() {
    for shift in [-0.003, 0.003] {
        let r = rig();
        let mut q = req(Axis::X, (20.0, 70.0));
        q.test_time_shift = shift;
        let res = r.m.resonance_measure(&q, &mut |_| {}).unwrap();
        let m0 = res.result.modes[0];
        assert!((m0.frequency / 48.0 - 1.0).abs() < 0.03, "{shift}: {m0:?}");
    }
}

fn can_rig(rate: u16, rate_error: f64) -> Rig {
    can_rig_at(rate, rate_error, 1_000_000)
}

/// [`can_rig`] on a CAN bus of `bitrate`.
fn can_rig_at(rate: u16, rate_error: f64, bitrate: u32) -> Rig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    cfg.resonance_test.sample_rate = rate;
    // Z homing's move to its `xy-position` at the kinematics' limits (the
    // default is the X/Y homing speed): the timing the alignment cases
    // were recorded with; the bus load at the sweep depends on it.
    let (v, a) = (cfg.kinematics.max_velocity, cfg.kinematics.max_accel);
    for ax in &mut cfg.axes {
        if let Some(h) = ax.homing.as_mut().filter(|h| h.xy.is_some()) {
            (h.xy_speed, h.xy_accel) = (v, a);
        }
    }
    for d in &mut cfg.devices {
        if d.can_bitrate.is_some() {
            d.can_bitrate = Some(bitrate);
        }
    }
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.plant = Some(SimPlantSpec::default());
    so.accel_spec = Some(SimAccelSpec {
        rate_error,
        ..SimAccelSpec::default()
    });
    so.tx_can = Some(SimTx::firmware_can(bitrate));
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
    Rig { m, sim }
}

const REMEDY: &str =
    "set resonance-test sample-rate to 1600 (the highest rate known to fit a 1000 kbit/s bus)";

/// Decision 11: a stream that fills its CAN path (3200 Hz on 1 Mbit/s, the
/// firmware's transmit path) ends the measurement cleanly, the machine
/// Ready, with a message naming the rate and the remedy, on each of the
/// ends it reaches on the simulator:
///
/// * the sensor at its nominal rate: samples are lost, the excitation stops
///   at rest once they pass 1 % of the sweep;
/// * the sensor 8.5 % slow: the toolhead's clock model degrades and the phase
///   is not used ([`doubtful_sample_times_leave_the_phase_out`]);
/// * a machine fault during such a stream (here the emergency stop) carries
///   the remedy too.
///
/// The queue's own "clock model too poor" fault is not reached: the
/// excitation is one run started 1 s into the stream, before the model
/// degrades, and the queue checks the model when a run starts.
#[test]
fn a_rate_that_fills_the_can_path_ends_with_the_remedy() {
    let r = can_rig(3200, 0.0);
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 60.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    assert!(
        e.contains("too many lost samples") && e.contains("3200 Hz") && e.contains(REMEDY),
        "{e}"
    );
    assert_eq!(r.m.state(), State::Ready);
    let r = can_rig(3200, -0.08);
    let (res, _) = measure_with(
        &r,
        &req(Axis::X, (20.0, 60.0)),
        Duration::from_secs(4),
        |r| {
            r.m.halt("emergency stop");
            0.0
        },
    );
    let e = res.unwrap_err();
    assert!(matches!(e, MachineError::Faulted(_)), "{e}");
    assert!(e.to_string().contains(REMEDY), "{e}");
}

/// Sample times in doubt do not end a measurement: a sensor 8.5 % slow on a
/// full CAN path degrades the toolhead's clock model (above; real error up
/// to 2.3 ms), and the mode is still right, from the magnitudes alone. The
/// lines say so with the larger term, all three terms, when it was, and the
/// remedy. The samples and the response come with the progress.
#[test]
fn doubtful_sample_times_leave_the_phase_out() {
    let r = can_rig(3200, -0.085);
    let (mut rec, mut plot) = (None, None);
    let q = no_glide(req(Axis::X, (20.0, 130.0)));
    let res =
        r.m.resonance_measure(&q, &mut |p| match p {
            MeasureProgress::Recorded(r) => rec = Some(r),
            MeasureProgress::Response(p) => plot = Some(p),
            _ => {}
        })
        .unwrap();
    let lines = res.timing.lines().join("\n");
    eprintln!("{lines}\n{:?}", res.result.modes);
    assert!(res.alignment_ms >= kiseki_machine::ALIGN_MAX_MS);
    assert!(res.result.by_magnitude && res.result.unresolved);
    let m = res.result.modes[0];
    assert!((m.frequency / 48.0 - 1.0).abs() < 0.03, "{m:?}");
    for want in [
        "the clock model of device `tool` is too poor",
        "timing fit ",
        "motion devices ",
        "at its worst as the sweep ran",
        REMEDY,
    ] {
        assert!(lines.contains(want), "{want}: {lines}");
    }
    let rec = rec.unwrap();
    assert_eq!(rec.samples.len(), res.samples);
    assert_eq!(rec.timing, res.timing);
    assert!(rec.samples.windows(2).all(|w| w[0].t < w[1].t));
    let clock = rec.samples.iter().map(|s| s.clock_ms).fold(0.0, f64::max);
    assert!(clock > 1.0, "{clock}");
    assert_eq!(plot.unwrap().gain, res.result.plot.gain);
}

/// An abort or a stop in the 2 s that the stream runs on after the sweep only
/// ends them early: the sweep is whole, so there is a result, and the machine
/// is as the stop leaves it.
#[test]
fn a_stop_after_the_sweep_keeps_the_result() {
    type Act = fn(&Rig);
    let acts: [Act; 2] = [|r| r.m.abort(), |r| r.m.halt("emergency stop")];
    for (i, act) in acts.into_iter().enumerate() {
        let r = rig();
        let clk = r.sim.clock().clone();
        let q = req(Axis::X, (30.0, 60.0));
        let (res, after) = measure_timed(&r, &q, Duration::from_secs(3), |r| {
            for _ in 0..4000 {
                if r.m.queue_health().idle {
                    break;
                }
                clk.sleep(Duration::from_millis(10));
            }
            clk.sleep(Duration::from_millis(500));
            assert!(r.m.resonance_running());
            assert!(r.m.move_to([Some(140.0), None, None], 50.0).is_err());
            act(r);
        });
        let m = res.unwrap();
        assert!((m.result.modes[0].frequency / 48.0 - 1.0).abs() < 0.03);
        assert!(after < 0.5, "{after}");
        assert!(!r.m.resonance_running());
        assert_eq!(matches!(r.m.state(), State::Ready), i == 0);
    }
}

/// The rate known to fit (1600 Hz on 1 Mbit/s CAN, the sensor 0.7 % fast)
/// measures normally, nothing lost, the alignment inside its bound.
#[test]
fn the_known_can_rate_measures() {
    let r = can_rig(1600, 0.007);
    let res =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap();
    eprintln!("align {:.2} ms lost {}", res.alignment_ms, res.lost);
    assert!((res.result.modes[0].frequency / 48.0 - 1.0).abs() < 0.03);
    assert!(
        res.alignment_ms < kiseki_machine::ALIGN_MAX_MS,
        "{}",
        res.alignment_ms
    );
    assert_eq!(res.lost, 0);
}

fn single(f_hz: f64, zeta: f64) -> SimPlantSpec {
    SimPlantSpec {
        x: AxisPlant::Single { f_hz, zeta },
        ..SimPlantSpec::default()
    }
}

/// Section 5's `measure_low_damping`: 48 Hz, ζ 0.03: f within 1 %, ζ
/// within +0.02 / -0.01 of the truth.
#[test]
fn measure_low_damping() {
    let r = rig_with(single(48.0, 0.03), SimAccelSpec::default(), false);
    let res =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap();
    let m0 = res.result.modes[0];
    eprintln!("{m0:?} {}", res.result.config_line());
    assert!((m0.frequency / 48.0 - 1.0).abs() < 0.01, "{m0:?}");
    assert!(m0.damping <= 0.05 && m0.damping >= 0.02, "{m0:?}");
}

/// A run's `accel_per_hz` changes how hard it shakes (twice as hard: twice
/// the velocity), within the bounds of the config's.
#[test]
fn a_run_sets_how_hard_it_shakes() {
    let r = rig();
    let with = |k: Option<f64>| {
        r.m.resonance_check(&MeasureRequest {
            accel_per_hz: k,
            ..no_glide(req(Axis::X, (30.0, 40.0)))
        })
    };
    let (a, b) = (with(None).unwrap(), with(Some(150.0)).unwrap());
    assert_eq!((a.accel_per_hz, b.accel_per_hz), (75.0, 150.0));
    let ratio = b.peak_velocity / a.peak_velocity;
    assert!((1.9..2.1).contains(&ratio), "{ratio}");
    for k in [9.0, 501.0, f64::NAN] {
        let e = with(Some(k)).unwrap_err().to_string();
        assert!(e.contains("from 10 to 500"), "{e}");
    }
}

/// The default glide end to end over the default range ([`glides`]).
#[test]
fn a_gliding_axis_gives_the_same_mode() {
    glides((5.0, 130.0), 150.0, 0.0);
}

/// The same over short ranges, and near the end of the axis.
#[test]
fn a_gliding_axis_gives_the_same_mode_over_short_ranges() {
    glides((30.0, 60.0), 150.0, 0.0);
    glides((20.0, 70.0), 285.0, -1.0);
}

/// A sweep of X from `x` finds the mode as it does without the glide; the
/// axis is back at its start, travelled half the glide's distance to each
/// side (`towards` 0) or, where that has no room, all of it `towards` the
/// roomier side, and no further than checked; every device kept 100 ms
/// queued.
fn glides(band: (f64, f64), x: f64, towards: f64) {
    let r = rig();
    r.m.move_to([Some(x), None, None], 100.0).unwrap();
    let x0 = r.sim.toolhead()[0];
    let clk = r.sim.clock().clone();
    let q = req(Axis::X, band);
    let ((lo, hi), res) = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "measure", || r.m.resonance_measure(&q, &mut |_| {}))
            .unwrap();
        let (mut lo, mut hi) = (0.0f64, 0.0f64);
        for _ in 0..3000 {
            clk.sleep(Duration::from_millis(2));
            let at = r.sim.toolhead()[0] - x0;
            (lo, hi) = (lo.min(at), hi.max(at));
        }
        ((lo, hi), h.join().unwrap().unwrap())
    });
    let c = &res.check;
    assert_eq!((c.glide_distance, c.glide_accel), (40.0, 400.0));
    assert!(
        lo >= c.travel.0 - 0.0126 && hi <= c.travel.1 + 0.0126,
        "{lo} {hi} {c:?}"
    );
    if towards == 0.0 {
        let half = 18.0..24.5;
        assert!(half.contains(&hi) && half.contains(&-lo), "{lo} {hi}");
    } else {
        let far = if towards > 0.0 { hi } else { -lo };
        assert!((38.0..42.5).contains(&far), "{lo} {hi}");
    }
    assert!((r.sim.toolhead()[0] - x0).abs() < 1e-9);
    let m = res.result.modes[0];
    eprintln!(
        "{band:?}: {m:?} {:?} {lo:.2}..{hi:.2}",
        res.result.orientation
    );
    assert!((m.frequency / 48.0 - 1.0).abs() < 0.01, "{m:?}");
    assert!((m.damping - 0.08).abs() < 0.01, "{m:?}");
    assert!(!res.result.unresolved);
    assert!((res.result.orientation.scale - 1.0).abs() < 0.03);
    let st = r.m.motion_stats();
    assert!(st.min_buffered[0] >= 0.1, "{:?}", st.min_buffered);
    assert_eq!(st.below_guarantee[0], 0.0);
}

/// Section 5's `measure_low_mode`: 25 Hz, ζ 0.1, the full default sweep:
/// found within 2 %; the attachment and scale checks pass (a result at
/// all), g1 within 0.95 to 1.05.
#[test]
fn measure_low_mode() {
    let r = rig_with(single(25.0, 0.1), SimAccelSpec::default(), false);
    let res =
        r.m.resonance_measure(
            &MeasureRequest {
                axis: Some(Axis::X),
                ..MeasureRequest::default()
            },
            &mut |_| {},
        )
        .unwrap();
    let m0 = res.result.modes[0];
    let o = res.result.orientation;
    eprintln!("{m0:?} g0 {:.3} g1 {:.3}", o.gain, o.scale);
    assert!((m0.frequency / 25.0 - 1.0).abs() < 0.02, "{m0:?}");
    assert!((0.95..=1.05).contains(&o.scale), "{o:?}");
}

/// The sensor of a real-time `--sim` printer: the plant runs only in
/// virtual time, so there the simulated chip has no source and reads
/// gravity and noise only (`SimPrinter::spawn` leaves `SimAccel::source`
/// empty without a virtual world). The same state here, in virtual time:
/// the analysis refuses; never a shaper.
#[test]
fn a_sensor_that_sees_no_motion_is_refused() {
    let r = rig();
    r.sim.accel().unwrap().lock().unwrap().source = None;
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    assert!(e.contains("do not follow"), "{e}");
    assert_eq!(r.m.state(), State::Ready);
}

/// Section 5's `garbage_data`, random part: a sensor whose noise is 1 g
/// rms (the motion is still in it, far below the noise): refused.
#[test]
fn random_data_is_refused() {
    let r = rig_with(
        SimPlantSpec::default(),
        SimAccelSpec {
            noise_g: 1.0,
            ..SimAccelSpec::default()
        },
        false,
    );
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    eprintln!("{e}");
    assert!(
        e.contains("do not follow") || e.contains("no usable response"),
        "{e}"
    );
}

/// Adds lines (a fan, a driver's chopping) to the plant's motion at the
/// sensor: velocity `Σ (A_i / ω_i) sin(ω_i t)` on X and Y.
struct Lines {
    inner: std::sync::Arc<dyn AccelSource>,
    t0: std::time::Instant,
    lines: Vec<(f64, f64)>,
}

impl AccelSource for Lines {
    fn latest(&self) -> Option<std::time::Instant> {
        self.inner.latest()
    }
    fn velocity(&self, t: std::time::Instant) -> Option<[f64; 3]> {
        let mut v = self.inner.velocity(t)?;
        let s = t.saturating_duration_since(self.t0).as_secs_f64();
        for &(f, a) in &self.lines {
            let w = 2.0 * std::f64::consts::PI * f;
            let d = a / w * (w * s).sin();
            v[0] += d;
            v[1] += 0.7 * d;
        }
        Some(v)
    }
}

/// Section 5 and 13.3: coherence with noise that is not white. Lines of
/// 50 mg at 31 and 59 Hz (inside the band, either side of the mode) and
/// one of 100 mg at 150 Hz (above it) on top of the 4 mg white noise:
/// the mode is still found within 2 %, and the bins the lines spoil are
/// counted out by coherence rather than fitted.
#[test]
fn lines_in_the_noise_leave_the_mode() {
    let r = rig();
    {
        let a = r.sim.accel().unwrap();
        let mut a = a.lock().unwrap();
        let inner = a.source.clone().unwrap();
        a.source = Some(std::sync::Arc::new(Lines {
            inner,
            t0: r.sim.clock().now(),
            lines: vec![(31.0, 490.0), (59.0, 490.0), (150.0, 980.0)],
        }));
    }
    let res =
        r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {})
            .unwrap();
    let m0 = res.result.modes[0];
    let used = res.result.plot.used.iter().filter(|u| **u).count();
    eprintln!(
        "{m0:?}, {used} of {} bins used, {}",
        res.result.plot.used.len(),
        res.result.config_line()
    );
    assert!((m0.frequency / 48.0 - 1.0).abs() < 0.02, "{m0:?}");
    assert!((m0.damping - 0.08).abs() < 0.03, "{m0:?}");
}

/// Section 5's `dropped_samples`, by chip FIFO overflows mid-sweep (late
/// polls): about 0.5 % lost in three bursts leaves the mode within 2 %, the
/// losses counted (an overflow's loss has no index: it is counted from the
/// time between the stretches); about 5 % is refused by the analysis with
/// the lost samples message, no machine fault. (The early stop during the
/// sweep counts index gaps and flagged batches only, so overflows alone do
/// not stop the excitation early: the sweep completes, then is refused.)
#[test]
fn dropped_samples() {
    for (stall_ms, n, ok) in [(60u64, 3, true), (120, 12, false)] {
        let r = rig();
        let clk = r.sim.clock().clone();
        let (res, _) = measure_with(
            &r,
            &req(Axis::X, (20.0, 70.0)),
            Duration::from_secs(4),
            |r| {
                for _ in 0..n {
                    let now = clk.now();
                    r.sim.accel().unwrap().lock().unwrap().stall_until =
                        Some(now + Duration::from_millis(stall_ms));
                    clk.sleep(Duration::from_millis(1500));
                }
                0.0
            },
        );
        if ok {
            let res = res.unwrap();
            let m0 = res.result.modes[0];
            eprintln!(
                "lost {} overflows {} samples {} {m0:?}",
                res.lost, res.overflows, res.samples
            );
            assert!(res.overflows >= 3, "{}", res.overflows);
            // 3 x (60 ms x 1611 Hz - 33 kept) + 3 flagged batches of 8.
            assert!((150..=250).contains(&res.lost), "{}", res.lost);
            assert!((m0.frequency / 48.0 - 1.0).abs() < 0.02, "{m0:?}");
        } else {
            let e = res.unwrap_err().to_string();
            assert!(e.contains("too many lost samples"), "{e}");
        }
        assert_eq!(r.m.state(), State::Ready);
    }
}

/// An unplugged sensor that simply stops answering (no bus error): after
/// 500 ms without a batch the excitation stops at rest.
#[test]
fn a_silent_sensor_stops_the_sweep() {
    let r = rig();
    let clk = r.sim.clock().clone();
    let (res, t) = measure_with(
        &r,
        &req(Axis::X, (20.0, 60.0)),
        Duration::from_secs(5),
        |r| {
            r.sim.accel().unwrap().lock().unwrap().stall_until =
                Some(clk.now() + Duration::from_secs(60));
            time_to_rest(r)
        },
    );
    let e = res.unwrap_err().to_string();
    assert!(e.contains("sent nothing") && e.contains("at rest"), "{e}");
    assert!(t <= 0.5 + 0.05 + stop_bound(25.0), "{t}");
    assert_eq!(r.m.state(), State::Ready);
}

/// Host loss mid-sweep (the daemon killed or its links gone; here every
/// device goes silent to the host at once): no more segments arrive, so
/// the motion ends when the device queues run dry (seen 0.2 s; at most the
/// committed horizon, 250 ms, plus the in-flight segment), as for any
/// motion; the devices' host-loss timeout (5 s) halts them and ends the
/// stream. Nothing is resumed, and the shapers were never touched.
#[test]
fn host_loss_mid_sweep_halts_the_devices() {
    let r = rig();
    let clk = r.sim.clock().clone();
    let (res, _) = measure_with(
        &r,
        &req(Axis::X, (20.0, 70.0)),
        Duration::from_secs(4),
        |r| {
            for i in 0..2 {
                r.sim.device(i).mute(true);
            }
            let t0 = clk.now();
            let mut last = r.sim.motor_steps();
            let mut still_since = None;
            for _ in 0..1000 {
                clk.sleep(Duration::from_millis(10));
                let now = r.sim.motor_steps();
                if now == last {
                    still_since.get_or_insert(clk.elapsed(t0));
                } else {
                    still_since = None;
                }
                last = now;
                if clk.elapsed(t0) > Duration::from_secs(8) {
                    break;
                }
            }
            let still = still_since.expect("the motors never stopped").as_secs_f64();
            eprintln!("motors still {still:.3} s after the host went silent");
            assert!(still <= 0.3, "{still}");
            // By now (8 s) the host-loss timeout has ended the stream.
            let polls = r.sim.accel().unwrap().lock().unwrap().polls;
            clk.sleep(Duration::from_millis(300));
            assert_eq!(
                r.sim.accel().unwrap().lock().unwrap().polls,
                polls,
                "stream off"
            );
            0.0
        },
    );
    assert!(res.is_err(), "{res:?}");
}

/// Run a measurement on another thread; `during` runs on this one after
/// `after`; returns the result and the virtual time from the end of
/// `during` to the measurement's return, s.
fn measure_timed(
    r: &Rig,
    q: &MeasureRequest,
    after: Duration,
    during: impl FnOnce(&Rig),
) -> (Result<MeasureResult, MachineError>, f64) {
    let clk = r.sim.clock().clone();
    std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "measure", || {
                let res = r.m.resonance_measure(q, &mut |_| {});
                (res, clk.now())
            })
            .unwrap();
        clk.sleep(after);
        during(r);
        let t = clk.now();
        let (res, done) = h.join().unwrap();
        (res, done.saturating_duration_since(t).as_secs_f64())
    })
}

/// The measuring flag is cleared: once the machine is Ready and homed
/// again, a pre-flight passes (it refuses "already running" otherwise).
fn flag_cleared(r: &Rig) {
    assert!(!r.m.resonance_running());
    if matches!(r.m.state(), State::Faulted(_)) {
        // The injected tick overrun stays latched on its device.
        return;
    }
    r.m.clear_abort_after_command();
    r.m.enable().unwrap();
    r.m.home(&[]).unwrap();
    r.m.move_to([Some(150.0), Some(150.0), None], 100.0)
        .unwrap();
    r.m.resonance_check(&req(Axis::X, (20.0, 70.0))).unwrap();
}

/// Review ksk-wrp4 finding 6: the machine leaves Ready during the 1 s rest
/// before the excitation (motors disabled by a direct caller, a device
/// fault, an emergency halt). The run ends within one poll (50 ms) of the
/// change (the fault within its detection plus a poll), with a message
/// saying what happened and that nothing moved, nothing is installed, and
/// the measuring flag is cleared. Before the fix a disable left the call
/// waiting about 90 s and ending with a false "a bug".
#[test]
fn leaving_ready_during_the_rest_ends_the_run_at_once() {
    type Act = fn(&Rig);
    let cases: [(&str, Act, &str, f64); 3] = [
        (
            "disable",
            |r| r.m.disable().unwrap(),
            "left Ready during the measurement (before the excitation started; nothing moved): it is",
            0.1,
        ),
        (
            "fault",
            |r| r.sim.device(1).inject_tick_overrun(),
            "faulted during the measurement (before the excitation started; nothing moved)",
            0.6,
        ),
        (
            "halt",
            |r| r.m.halt("emergency stop"),
            "faulted during the measurement (before the excitation started; nothing moved): emergency stop",
            0.1,
        ),
    ];
    for (name, act, want, bound) in cases {
        let r = rig();
        let before = r.sim.motor_steps();
        let (res, t) = measure_timed(
            &r,
            &req(Axis::X, (20.0, 70.0)),
            Duration::from_millis(400),
            act,
        );
        let e = res.unwrap_err().to_string();
        eprintln!("{name}: ended {t:.3} s after: {e}");
        assert!(e.contains(want), "{name}: {e}");
        assert!(t <= bound, "{name}: {t} s");
        assert_eq!(r.sim.motor_steps(), before, "{name}: nothing moved");
        flag_cleared(&r);
    }
}

/// Review ksk-wrp4 finding 2, end to end: `machine.abort` at a set of
/// phases (the rest, the first lobes of the ramp-up where a stop travels
/// furthest, 10 Hz; in the two tests after it the start and 30 Hz of a
/// band from 25 Hz, the top of a band, its last lobe and its
/// closing). The devices' toolhead, sampled every millisecond from the
/// start to rest, stays inside the travel the pre-flight reported (a stop
/// included); afterwards the machine's position, the queue's planning
/// start and the devices agree, the reported offset is where the head is,
/// and the next ordinary move plans from there and lands exactly. A stop
/// arriving once the sweep is complete says so (the head is back at its
/// start).
#[test]
fn a_stop_in_the_ramp_up_and_low_band_stays_inside_the_checked_travel() {
    let phases = [0.5, 1.03, 1.1, 1.2, 1.3, 1.45, 1.7, 3.5];
    stops_inside(no_glide(req(Axis::X, (5.0, 130.0))), &phases);
}

/// The same with the glide: in the time before the shaking, across a whole
/// cycle of the glide at the low end (at rest, at full speed either way, at
/// the turns), and higher up.
#[test]
fn a_stop_of_a_gliding_sweep_stays_inside_the_checked_travel() {
    let phases = [1.02, 1.1, 1.35, 1.7, 2.0, 2.3];
    stops_inside(req(Axis::X, (5.0, 130.0)), &phases);
}

/// The same in the middle of a band (a sweep from 25 Hz: its first lobes
/// and 30 Hz).
#[test]
fn a_stop_mid_band_stays_inside_the_checked_travel() {
    for q in [
        req(Axis::X, (25.0, 40.0)),
        no_glide(req(Axis::X, (25.0, 40.0))),
    ] {
        stops_inside(q, &[1.05, 3.5]);
    }
}

/// [`a_stop_in_the_ramp_up_and_low_band_stays_inside_the_checked_travel`]
/// at the top of a band: its start, its middle, its last lobes (a real
/// stop) and its closing (the sweep complete).
#[test]
fn a_stop_at_the_top_of_a_band_stays_inside_the_checked_travel() {
    stops_inside(no_glide(req(Axis::X, (120.0, 130.0))), &[1.02, 3.0]);
}

/// The same with the glide.
#[test]
fn a_stop_of_a_glide_at_the_top_of_a_band_stays_inside_the_checked_travel() {
    stops_inside(req(Axis::X, (120.0, 130.0)), &[3.0]);
}

fn stops_inside(q: MeasureRequest, phases: &[f64]) {
    let clk_sleep = Duration::from_millis(1);
    let band = &(q.f_min.unwrap(), q.f_max.unwrap());
    let mut worst = (0.0f64, 0.0f64);
    {
        let probe = rig();
        let c = probe.m.resonance_check(&q).unwrap();
        drop(probe);
        let mut phases = phases.to_vec();
        if band.0 > 100.0 {
            // The last lobe and the closing.
            phases.extend([
                1.0 + c.duration - 0.35,
                1.0 + c.duration - 0.06,
                1.0 + c.duration - 0.01,
            ]);
        }
        let ustep = 0.0125 + 1e-9;
        for after in phases {
            let r = rig();
            let clk = r.sim.clock().clone();
            let x0 = r.sim.toolhead()[0];
            let (mut lo, mut hi) = (0.0f64, 0.0f64);
            let (res, _) = measure_timed(&r, &q, Duration::ZERO, |r| {
                let t0 = clk.now();
                let mut aborted = false;
                for _ in 0..200_000 {
                    let x = r.sim.toolhead()[0] - x0;
                    lo = lo.min(x);
                    hi = hi.max(x);
                    if !aborted && clk.elapsed(t0).as_secs_f64() >= after {
                        r.m.abort();
                        aborted = true;
                    }
                    if aborted && r.m.queue_health().idle {
                        break;
                    }
                    clk.sleep(clk_sleep);
                }
            });
            let e = res.unwrap_err().to_string();
            assert!(e.contains("aborted"), "{after}: {e}");
            assert!(
                lo >= c.travel.0 - ustep && hi <= c.travel.1 + ustep,
                "{band:?} at {after}: {lo}..{hi} outside {:?}",
                c.travel
            );
            worst = (worst.0.min(lo), worst.1.max(hi));
            // Where the head is: devices, machine and queue agree, and the
            // message's offset is that place (to one microstep).
            let dev = r.sim.toolhead()[0];
            let pos = r.m.position().toolhead[0].unwrap();
            let qp = r.m.queued_pose().unwrap()[0];
            assert!(
                (dev - pos).abs() < ustep && (qp - pos).abs() < 1e-9,
                "{dev} {pos} {qp}"
            );
            if let Some(off) = e
                .split("at rest ")
                .nth(1)
                .and_then(|s| s.split(" mm").next())
                .and_then(|s| s.parse::<f64>().ok())
            {
                assert!((x0 + off - dev).abs() < ustep + 1e-3, "{e}: at {dev}");
            } else {
                assert!(
                    (e.contains("after the sweep had completed") || e.contains("nothing moved"))
                        && (dev - x0).abs() < 1e-9,
                    "{e}"
                );
            }
            eprintln!(
                "{band:?} abort at {after:.3} s: {lo:.3}..{hi:.3} mm (checked {:.3}..{:.3}); {e}",
                c.travel.0, c.travel.1
            );
            r.m.clear_abort_after_command();
            r.m.queue_move([Some(150.0), None, None], None, 50.0)
                .unwrap();
            r.m.wait_idle().unwrap();
            assert!(
                (r.sim.toolhead()[0] - 150.0).abs() < 1e-9,
                "{}",
                r.sim.toolhead()[0]
            );
            assert_eq!(r.m.state(), State::Ready);
        }
    }
    eprintln!("worst executed travel {:.3}..{:.3} mm", worst.0, worst.1);
}

/// Found in the fix round of ksk-wrp4 (a daemon test): after a stop that
/// leaves the head displaced, the planner's tail still held the last move
/// queued before the measurement, so the next move planned from there and
/// its first segment jumped by the stop's travel (a segment-generation
/// fault). The excitation now forgets the tail: the next move plans from
/// the motors and lands exactly.
#[test]
fn the_next_move_after_a_stop_plans_from_the_motors() {
    let r = rig();
    r.m.queue_move([Some(160.0), None, None], None, 50.0)
        .unwrap();
    r.m.queue_move([Some(150.0), None, None], None, 50.0)
        .unwrap();
    r.m.wait_idle().unwrap();
    let (res, _) = measure_timed(
        &r,
        &no_glide(req(Axis::X, (5.0, 30.0))),
        Duration::from_millis(1300),
        |r| {
            r.m.abort();
        },
    );
    let e = res.unwrap_err().to_string();
    assert!(e.contains("at rest -5.01"), "{e}");
    let pos = r.m.position().toolhead[0].unwrap();
    assert!((r.m.queued_pose().unwrap()[0] - pos).abs() < 1e-9);
    assert!((r.sim.toolhead()[0] - pos).abs() < 0.0125);
    r.m.clear_abort_after_command();
    r.m.queue_move([Some(160.0), None, None], None, 50.0)
        .unwrap();
    r.m.wait_idle().unwrap();
    assert_eq!(r.m.state(), State::Ready);
    assert!(
        (r.sim.toolhead()[0] - 160.0).abs() < 1e-9,
        "{}",
        r.sim.toolhead()[0]
    );
}

/// Every analysed sample of the last measurement: its print time, s, and how
/// late that is against the simulated chip's true instant, ms.
fn time_errors(r: &Rig) -> Vec<(f64, f64)> {
    let (epoch, timing) = r.m.last_measure_timing().expect("a recording");
    let a = r.sim.accel().unwrap();
    let a = a.lock().unwrap();
    let truth = a.truth();
    timing
        .iter()
        .filter_map(|&(i, t)| {
            let at = truth.get(*a.pushed().get(i as usize)? as usize)?.at;
            let host = if t >= 0.0 {
                epoch + Duration::from_secs_f64(t)
            } else {
                epoch - Duration::from_secs_f64(-t)
            };
            let e = if host >= at {
                (host - at).as_secs_f64()
            } else {
                -(at - host).as_secs_f64()
            };
            Some((t, e * 1e3))
        })
        .collect()
}

/// Point 7 of the ksk-wrp4 fix round: is the samples' misalignment with
/// the commanded motion a pure delay (which the analysis's delay term
/// absorbs, up to ±10 ms) or a drift across the sweep (which it does not)?
/// On the simulated CAN printer the host's time of every analysed sample
/// is compared with the simulated chip's true instant (the end of its
/// averaging window): the error's spread across the sweep (max − min,
/// after removing its mean) is the drift.
///
/// * The rates that fit (1600 Hz on 1 Mbit/s, 800 Hz on 500 kbit/s, the
///   sensor 0.7 % fast): a constant delay (seen 0.26 and 0.50 ms) that
///   varies by under 0.07 ms across the sweep (asserted below 0.2 ms); the
///   result stands. The computed bound (0.62, 1.01 ms) is about twice the
///   true error, and never below it (asserted).
/// * A rate that fills the path (3200 Hz on 1 Mbit/s, the sensor 8.5 % slow,
///   the case that completes its sweep): the error grows from 0.2 to
///   2.3 ms across the sweep as the toolhead's clock model degrades, while
///   the bound, from the clock model's own uncertainty, reaches 4.0 ms:
///   from `ALIGN_MAX_MS` (3 ms) on the phase is not used. So the 3 ms apply
///   to the bound the host can vouch for, not to a measured error, before
///   the drift itself (here 2 ms, 53° at 70 Hz) would bias the fit.
#[test]
fn the_alignment_error_is_a_delay_at_the_rates_that_fit() {
    const FIT_DRIFT_MS: f64 = 0.2;
    for (rate, bitrate, re, fits) in [
        (1600u16, 1_000_000u32, 0.007, true),
        (800, 500_000, 0.007, true),
        (3200, 1_000_000, -0.085, false),
    ] {
        let r = can_rig_at(rate, re, bitrate);
        let res =
            r.m.resonance_measure(&req(Axis::X, (20.0, 70.0)), &mut |_| {});
        let errs = time_errors(&r);
        assert!(errs.len() > 1000, "{}", errs.len());
        let mean = errs.iter().map(|e| e.1).sum::<f64>() / errs.len() as f64;
        let (lo, hi) = errs
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), e| (l.min(e.1), h.max(e.1)));
        // Over the sweep: the first and the last tenth.
        let n = errs.len() / 10;
        let first = errs[..n].iter().map(|e| e.1).sum::<f64>() / n as f64;
        let last = errs[errs.len() - n..].iter().map(|e| e.1).sum::<f64>() / n as f64;
        eprintln!(
            "{rate} Hz on {} kbit/s, sensor {:+.1} %: delay {mean:.3} ms, spread {:.3} ms ({lo:.3} to {hi:.3}), first tenth {first:.3} ms, last tenth {last:.3} ms; result: {}",
            bitrate / 1000,
            re * 100.0,
            hi - lo,
            match &res {
                Ok(m) => format!("ok, alignment bound {:.2} ms", m.alignment_ms),
                Err(e) => e.to_string(),
            }
        );
        if fits {
            let bound = res.unwrap().alignment_ms;
            assert!(hi.max(-lo) < bound, "{rate}: {lo} to {hi}, bound {bound}");
            assert!(hi - lo < FIT_DRIFT_MS, "{rate}: spread {} ms", hi - lo);
        } else {
            assert!(
                hi - lo > 2.0 * FIT_DRIFT_MS,
                "{rate}: spread {} ms",
                hi - lo
            );
            assert!(res.unwrap().result.by_magnitude);
        }
    }
}

/// Review ksk-wrp4 finding 4: on a 500 kbit/s bus the remedy names the
/// rate that fits that bus (800 Hz), computed from the bit rate and the
/// share rule, not the rate in use; and it names what happened (lost or
/// late samples), not a fault the measurement does not raise.
#[test]
fn the_can_remedy_names_the_rate_that_fits_the_bus() {
    let r = can_rig_at(1600, 0.0, 500_000);
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 60.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    assert!(
        e.contains("500 kbit/s CAN bus is known to carry")
            && e.contains("samples are lost or arrive too late")
            && e.contains("set resonance-test sample-rate to 800 (the highest rate known to fit a 500 kbit/s bus)")
            && !e.contains("moves are refused"),
        "{e}"
    );
    assert_eq!(r.m.state(), State::Ready);
}

/// The config with the toolhead's accelerometer turned into a LIS2DW12 (the
/// board resource's chip as the config carries it; the simulated chip
/// follows it), on 1 Mbit/s CAN through the firmware's transmit path.
fn lis2dw_rig(spec: SimAccelSpec) -> Rig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    cfg.accelerometers[0].kind = kiseki_proto::AccelKind::Lis2dw12;
    assert_eq!(cfg.resonance_test.sample_rate, 1600);
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.plant = Some(SimPlantSpec::default());
    so.accel_spec = Some(spec);
    so.tx_can = Some(SimTx::firmware_can(1_000_000));
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), None], 100.0).unwrap();
    Rig { m, sim }
}

/// A LIS2DW12 at 1600 Hz over 1 Mbit/s CAN, mounted with its axes as the
/// Sovol Zero's stock setup maps them (sensor X, Y, Z along world X, Z, Y),
/// measures X and Y: the chip configured as a LIS2DW12 (id 0x44), its first
/// samples dropped, nothing lost, the alignment inside its bound, the modes
/// found and the scale right (g1 near 1: the 14-bit left-justified counts
/// scaled per range).
#[test]
fn a_lis2dw12_measures_both_axes_with_the_zero_axis_mapping() {
    let spec = SimAccelSpec {
        rotation: [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
        ..SimAccelSpec::default()
    };
    let r = lis2dw_rig(spec);
    for (axis, f, band) in [(Axis::X, 48.0, (20.0, 70.0)), (Axis::Y, 37.0, (15.0, 60.0))] {
        let res =
            r.m.resonance_measure(&req(axis, band), &mut |_| {})
                .unwrap();
        let m0 = res.result.modes[0];
        eprintln!(
            "{axis:?}: {:.2} Hz g1 {:.3} lost {} align {:.2} ms",
            m0.frequency, res.result.orientation.scale, res.lost, res.alignment_ms
        );
        assert_eq!(res.check.chip_id, Some(0x44));
        assert!((m0.frequency / f - 1.0).abs() < 0.03, "{axis:?} {m0:?}");
        let g1 = res.result.orientation.scale;
        assert!((0.95..=1.05).contains(&g1), "{axis:?} {g1}");
        assert_eq!(res.lost, 0);
        assert!(
            res.alignment_ms < kiseki_machine::ALIGN_MAX_MS,
            "{}",
            res.alignment_ms
        );
    }
    let a = r.sim.accel().unwrap();
    let a = a.lock().unwrap();
    assert_eq!(a.spec.chip, kiseki_proto::AccelKind::Lis2dw12);
    // The stream's first samples were read and dropped, as the firmware does.
    assert_eq!(
        a.pushed().first().copied(),
        Some(kiseki_sim::accel::LIS2DW12_START_DISCARD)
    );
}

/// A whole sweep with a chip whose rate changes by 400 ppm at once on the
/// way, as a Sovol Zero's LIS2DW12 did at rest: one line through the reads
/// is off by milliseconds, the times stay within their bound all the same,
/// and the result stands.
#[test]
fn a_whole_sweep_stands_a_chip_rate_that_wanders() {
    let r = lis2dw_rig(SimAccelSpec {
        rate_error: -0.0063,
        swing: 2e-4,
        swing_s: 26.0,
        ..SimAccelSpec::default()
    });
    let q = MeasureRequest {
        axis: Some(Axis::X),
        ..MeasureRequest::default()
    };
    let res = r.m.resonance_measure(&q, &mut |_| {}).unwrap();
    let errs = time_errors(&r);
    let (lo, hi) = errs
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), e| (l.min(e.1), h.max(e.1)));
    let m0 = res.result.modes[0];
    eprintln!(
        "{:.0} s: errors {lo:.3} to {hi:.3} ms, bound {:.3} ms, mode {:.2} Hz",
        res.check.duration, res.alignment_ms, m0.frequency
    );
    assert!(res.check.duration > 50.0, "{}", res.check.duration);
    assert!(lo.abs().max(hi.abs()) <= res.alignment_ms);
    assert!(hi - lo < 0.3, "{lo} {hi}");
    assert!(res.alignment_ms < 1.5, "{}", res.alignment_ms);
    assert!((m0.frequency / 48.0 - 1.0).abs() < 0.03, "{m0:?}");
}

/// A LIS2DW12 where the image or the board expects another chip: the
/// measurement refuses before anything moves, naming the id read.
#[test]
fn a_lis2dw12_config_against_another_chip_is_refused() {
    let r = lis2dw_rig(SimAccelSpec::default());
    r.sim.accel().unwrap().lock().unwrap().spec.chip = kiseki_proto::AccelKind::Adxl345;
    let before = r.m.position();
    let e =
        r.m.resonance_measure(&req(Axis::X, (20.0, 60.0)), &mut |_| {})
            .unwrap_err()
            .to_string();
    assert!(e.contains("0xe5"), "{e}");
    assert_eq!(r.m.state(), State::Ready);
    assert_eq!(before.motors, r.m.position().motors);
}

/// A motion stage that adds nothing.
struct Still;

impl kiseki_machine::MotorOffset for Still {
    fn bounds(&self) -> kiseki_machine::OffsetBounds {
        kiseki_machine::OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
        out.fill(0.0);
    }
}

/// A motion stage waits for a measurement to end, and is told so: not a
/// refusal that would come again.
#[test]
fn a_stage_waits_for_a_measurement_to_end() {
    let r = rig();
    let install = |r: &Rig| r.m.motor_offset_install(0, std::sync::Arc::new(Still), &[]);
    let (res, _) = measure_with(
        &r,
        &req(Axis::X, (20.0, 70.0)),
        Duration::from_secs(5),
        |r| {
            let e = install(r).unwrap_err();
            assert!(matches!(e, MachineError::NotAtRest(_)), "{e:?}");
            0.0
        },
    );
    res.unwrap();
    install(&r).unwrap();
}

/// A glide too slow for its shaking: the result is not trusted however good
/// the fit, and says which run is, which then passes.
#[test]
fn a_slow_glide_is_not_trusted() {
    let r = rig();
    let q = MeasureRequest {
        accel_per_hz: Some(225.0),
        ..req(Axis::X, (5.0, 100.0))
    };
    let res = r.m.resonance_measure(&q, &mut |_| {}).unwrap();
    assert!(res.result.unresolved && res.result.flagged && res.result.slow_glide);
    let advice = res.advice.unwrap();
    assert!(
        advice.starts_with("the glide was too slow for this shaking")
            && advice.contains("measure again with `ks resonance measure x --accel-per-hz 225 --glide-accel 1800 --from 5 --to 100`"),
        "{advice}"
    );
    assert!(res.result.config_text(None).contains("glide was too slow"));
    let next = MeasureRequest {
        glide_accel: Some(1800.0),
        ..q
    };
    let res = r.m.resonance_measure(&next, &mut |_| {}).unwrap();
    assert!(
        !res.result.unresolved && res.advice.is_none(),
        "{:?}",
        res.result.modes
    );
}

/// A frequency that is not clear, here two modes closer than their widths:
/// the result says which peak it found and what to do next. After a run
/// without a glide that is the glide; after one with a good glide, what to
/// look at on the head.
#[test]
fn a_frequency_that_is_not_clear_says_what_to_do_next() {
    let w = std::f64::consts::TAU * 42.0;
    let (m1, m2, zeta) = (1.0, 0.01, 0.05);
    let r = rig_with(
        SimPlantSpec {
            x: AxisPlant::TwoMass {
                m1,
                m2,
                k1: m1 * w * w,
                k2: m2 * w * w,
                c1: 2.0 * zeta * w * m1,
                c2: 2.0 * zeta * w * m2,
            },
            ..SimPlantSpec::default()
        },
        SimAccelSpec::default(),
        false,
    );
    let q = req(Axis::X, (20.0, 70.0));
    for (q, next) in [
        (
            q.clone(),
            "Check that the accelerometer sits firmly, that nothing on the head is loose and that the belts are tight, then measure again: `ks resonance measure x --from 20 --to 70`",
        ),
        (no_glide(q), "Measure again with the glide"),
    ] {
        let res = r.m.resonance_measure(&q, &mut |_| {}).unwrap();
        eprintln!("{:?} {:?}", res.advice, res.result.modes);
        assert!(res.result.unresolved && !res.result.by_magnitude && !res.result.estimate);
        let advice = res.advice.unwrap();
        assert!(
            advice
                .starts_with("the resonance frequency is not clear: the strongest peak is near 4")
                && advice.contains(next),
            "{advice}"
        );
    }
}
