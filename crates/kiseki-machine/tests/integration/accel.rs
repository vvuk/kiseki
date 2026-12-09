// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The accelerometer stream end to end on the simulator, in virtual time
//! (`docs/resonance-measurement-proposal.md` sections 3.4, 4, 5 and 13):
//! the CoreXY with the EBB36's ADXL345 (`configs/sim/corexy-accel-ebb36.kdl`)
//! brought up and homed, the stream started on the device, ordinary queued
//! moves run, and the samples the host assembles held against the
//! simulated chip's truth log and against the plant itself (through the
//! mounting rotation, gravity, noise and the sample rate error), with
//! timestamps on the host clock inside the assembler's stated bound. Then
//! the stop rules: an overflow from a late poll, a sensor that stops
//! answering, a stop and a new start, a device reboot, host link loss and
//! the host-loss timeout.
//!
//! Tolerances (each assertion says which it uses):
//!
//! * a value against the chip's truth: `6 sigma + LSB/2` per axis (Gaussian
//!   noise of `sigma`, quantisation at most half an LSB; a 6-sigma excursion
//!   has a chance of about 2e-9 per value), and the RMS of the difference
//!   within 10 % of `sqrt(sigma^2 + LSB^2 / 12)`;
//! * a timestamp: the fit's own bound (`AccelFit::error`, one sample period
//!   plus the residual spread) plus the device clock model's uncertainty
//!   at that instant;
//! * a value against the plant at the host's timestamp: the value tolerance
//!   plus how much the plant's mean acceleration over a sample period
//!   changes within the timestamp's bound around the timestamp (computed
//!   from the plant's own log every 25 µs), so a timestamp anywhere inside its bound
//!   passes and a wrong one does not;
//! * the fitted rate: within 0.1 % of the chip's real rate (the device
//!   clock's drift, at most 120 ppm here, plus the fit's error).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_host::accel::{AccelEnd, AccelFit, AccelRefused, AccelStream, raw_to_g};
use kiseki_machine::Machine;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::sim::plant::{AxisPlant, SimPlantSpec, log_velocity};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate, AccelStatus, adxl345};
use kiseki_sim::accel::G_MM_S2;
use kiseki_sim::{SimAccelFault, SimAccelSpec};
use std::time::{Duration, Instant};

const RATE: AccelRate = AccelRate::Hz1600;

/// Samples a stop may drop on the device: its batch buffers
/// (`kiseki_fw_core::accel::ACCEL_BUFS`, 5) of 8.
const STOP_TAIL: usize = 5 * kiseki_proto::ACCEL_BATCH_LEN;

/// What the test's reading of the plant's log (`log_velocity`, the
/// velocity at each 50 µs step) may differ from what the sensor read
/// (`velocity_at`) at one instant, g: interpolation and float rounding.
const PLANT_INTERP_G: f64 = 1e-6;

struct Rig {
    m: Machine,
    sim: SimPrinter,
    /// Device index of the accelerometer.
    dev: usize,
    spec: SimAccelSpec,
}

fn rig(plant: SimPlantSpec, spec: SimAccelSpec) -> Rig {
    let cfg = config("corexy-accel-ebb36.kdl");
    assert_eq!(cfg.accelerometers.len(), 1);
    let dev = cfg.accelerometers[0].device;
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.plant = Some(SimPlantSpec {
        record: true,
        ..plant
    });
    so.accel_spec = Some(spec);
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    Rig { m, sim, dev, spec }
}

impl Rig {
    fn clock(&self) -> kiseki_time::Clock {
        self.sim.clock().clone()
    }

    /// Configure and start the stream; a fresh assembler for it.
    fn start(&self, configure: bool) -> AccelStream {
        let dev = self.dev;
        let now = self.clock().now();
        self.m.with_devices(|d, _| {
            let dv = &mut d[dev];
            if configure {
                let id = dv
                    .client
                    .configure_accel(&AccelConfig {
                        accel: 0,
                        kind: AccelKind::Adxl345,
                        rate: RATE,
                        range: AccelRange::G16,
                    })
                    .unwrap();
                assert_eq!(id.devid, adxl345::DEVID);
            }
            let near = dv.clock.tick_at(now);
            dv.client.accel_start(0, 60).unwrap();
            AccelStream::new(0, near)
        })
    }

    fn stop(&self) {
        let dev = self.dev;
        self.m
            .with_devices(|d, _| d[dev].client.accel_stop(0).unwrap());
    }

    /// Every batch received so far into `s`.
    fn take(&self, s: &mut AccelStream) {
        let dev = self.dev;
        self.m.with_devices(|d, _| {
            let _ = d[dev].client.pump(Duration::ZERO);
            for b in d[dev].client.take_accel() {
                s.push(&b).unwrap();
            }
            assert_eq!(d[dev].client.accel_batches_dropped(), 0);
        });
    }

    /// Wait `ms` of virtual time taking batches every 200 ms.
    fn dwell(&self, s: &mut AccelStream, ms: u64) {
        let mut left = ms;
        while left > 0 {
            let d = left.min(200);
            self.clock().sleep(Duration::from_millis(d));
            left -= d;
            self.take(s);
        }
    }

    /// Ordinary queued moves that excite X, Y and both, then rest.
    fn moves(&self, s: &mut AccelStream) {
        for (x, y) in [
            (190.0, 150.0),
            (110.0, 150.0),
            (150.0, 150.0),
            (150.0, 190.0),
            (150.0, 110.0),
            (150.0, 150.0),
            (180.0, 180.0),
            (130.0, 120.0),
            (150.0, 150.0),
        ] {
            self.m
                .queue_move([Some(x), Some(y), None], None, 250.0)
                .unwrap();
        }
        self.m.wait_idle().unwrap();
        self.take(s);
        self.dwell(s, 300);
    }

    fn nominal_period(&self) -> f64 {
        let dev = self.dev;
        let rate = self
            .m
            .with_devices(|d, _| f64::from(d[dev].info.caps.tick_rate_hz));
        rate / f64::from(RATE.hz())
    }

    /// Host instant and its bound for every sample of `s`.
    fn host_times(&self, s: &AccelStream, fit: &AccelFit) -> Vec<(Instant, Duration)> {
        let dev = self.dev;
        self.m.with_devices(|d, _| {
            let dv = &d[dev];
            let rate = f64::from(dv.info.caps.tick_rate_hz);
            s.samples()
                .iter()
                .map(|x| {
                    let at = dv.clock.instant_at(fit.tick_of(x.index));
                    let b = Duration::from_secs_f64(fit.error / rate) + dv.clock.uncertainty(at);
                    (at, b)
                })
                .collect()
        })
    }

    fn polls(&self) -> u64 {
        self.sim.accel().unwrap().lock().unwrap().polls
    }
}

/// What a check found.
#[derive(Debug, Default)]
struct Report {
    samples: usize,
    rms_vs_truth: f64,
    max_time_err_us: f64,
    mean_time_err_us: f64,
    max_bound_us: f64,
    rms_vs_plant_at_truth_g: f64,
    rms_vs_plant_g: f64,
    signal_rms_g: f64,
    rate_hz: f64,
}

/// The three checks of the module doc on one stream: values against the
/// truth, timestamps against the truth, values against the plant.
fn check(r: &Rig, s: &AccelStream) -> Report {
    let spec = r.spec;
    let fit = s.fit(r.nominal_period()).expect("a fit");
    let times = r.host_times(s, &fit);
    let a = r.sim.accel().unwrap();
    let a = a.lock().unwrap();
    let truth = a.truth();
    let pushed = a.pushed();
    let p = r.sim.plant().unwrap();
    let p = p.lock().unwrap();
    let log = p.log();
    let world = r.sim.clock().world().unwrap().clone();
    let lsb = adxl345::G_PER_LSB;
    let sigma = spec.noise_g;
    let tol = 6.0 * sigma + lsb / 2.0;
    assert!(
        s.gaps().is_empty() && s.overflows().is_empty(),
        "{:?}",
        s.gaps()
    );
    // Every read sample arrived but a tail the stop dropped (the batches
    // still on the device: the host asked for the stop): no gap, at most
    // the device's five batch buffers.
    let unsent = pushed.len() - s.samples().len();
    assert!(unsent < STOP_TAIL, "{unsent} read samples never arrived");
    let mut rep = Report {
        samples: s.samples().len(),
        ..Report::default()
    };
    let rate =
        r.m.with_devices(|d, _| f64::from(d[r.dev].info.caps.tick_rate_hz));
    rep.rate_hz = fit.rate_hz(rate);
    let real = f64::from(RATE.hz()) * (1.0 + spec.rate_error);
    assert!(
        (rep.rate_hz / real - 1.0).abs() < 1e-3,
        "fitted {} Hz, real {real} Hz",
        rep.rate_hz
    );
    let period = fit.period / rate;
    let (mut sq, mut n) = (0.0, 0.0);
    let (mut tsum, mut tn) = (0.0, 0.0);
    let (mut qsq, mut qn) = (0.0, 0.0);
    let (mut psq, mut ssq, mut pn) = (0.0, 0.0, 0.0);
    let rt = spec.rotation;
    // The plant's mean acceleration over the period ending at `t`, world, g.
    let mean_at = |t: Instant| -> Option<[f64; 3]> {
        let ns = world.ns_of(t);
        let v1 = log_velocity(log, ns)?;
        let v0 = log_velocity(log, ns.checked_sub((period * 1e9) as u64)?)?;
        Some([0, 1, 2].map(|i| (v1[i] - v0[i]) / period / G_MM_S2))
    };
    for (j, x) in s.samples().iter().enumerate() {
        let k = pushed[x.index as usize] as usize;
        let t = &truth[k];
        assert!(t.read);
        assert_eq!(x.raw, t.raw, "sample {} is the chip's", x.index);
        let g = raw_to_g(AccelKind::Adxl345, AccelRange::G16, x.raw);
        for (i, (gi, ti)) in g.iter().zip(t.g).enumerate() {
            let d = gi - ti;
            assert!(d.abs() <= tol, "sample {} axis {i}: {d} g", x.index);
            sq += d * d;
            n += 1.0;
        }
        // Timestamp.
        let (at, bound) = times[j];
        let err = if at > t.at { at - t.at } else { t.at - at };
        assert!(
            err <= bound,
            "sample {}: host time off by {err:?}, bound {bound:?}",
            x.index
        );
        rep.max_time_err_us = rep.max_time_err_us.max(err.as_secs_f64() * 1e6);
        let signed = if at > t.at {
            err.as_secs_f64()
        } else {
            -err.as_secs_f64()
        };
        tsum += signed;
        tn += 1.0;
        rep.max_bound_us = rep.max_bound_us.max(bound.as_secs_f64() * 1e6);
        // Against the plant at the host's timestamp: back to the world
        // frame (the rotation is orthonormal: its transpose inverts it),
        // gravity removed.
        let mut w = [0.0; 3];
        for (i, wi) in w.iter_mut().enumerate() {
            *wi = (0..3).map(|row| rt[row][i] * g[row]).sum();
        }
        if spec.gravity {
            w[2] -= 1.0;
        }
        // Against the plant at the sample's true instant: only the noise
        // and the quantisation separate them (the tolerance of the value
        // check), so a scale, axis or sign error of the sensor model or of
        // the host's rotation back shows here whatever the signal.
        if let Some(at_truth) = mean_at(t.at) {
            for i in 0..3 {
                let d = w[i] - at_truth[i];
                assert!(
                    d.abs() <= tol + PLANT_INTERP_G,
                    "sample {} world axis {i} at its true instant: {} g vs plant {} g",
                    x.index,
                    w[i],
                    at_truth[i]
                );
                qsq += d * d;
                qn += 1.0;
            }
        }
        let (Some(want), Some(from)) = (mean_at(at), at.checked_sub(bound)) else {
            continue;
        };
        // How much the truth can move within the bound (sampled every
        // 25 µs, half the plant's step).
        let mut spread = [0.0f64; 3];
        let steps = (2.0 * bound.as_secs_f64() / 25e-6).ceil() as u32;
        for q in 0..=steps {
            let tq = from + bound * 2 * q / steps;
            if let Some(m) = mean_at(tq) {
                for i in 0..3 {
                    spread[i] = spread[i].max((m[i] - want[i]).abs());
                }
            }
        }
        for i in 0..3 {
            let d = w[i] - want[i];
            assert!(
                d.abs() <= tol + spread[i] + 1e-9,
                "sample {} world axis {i}: {} g vs plant {} g (spread {})",
                x.index,
                w[i],
                want[i],
                spread[i]
            );
            psq += d * d;
            ssq += want[i] * want[i];
            pn += 1.0;
        }
    }
    rep.rms_vs_truth = (sq / n).sqrt();
    let want = (sigma * sigma + lsb * lsb / 12.0).sqrt();
    assert!(
        (rep.rms_vs_truth / want - 1.0).abs() < 0.1,
        "noise {} g rms, model {want}",
        rep.rms_vs_truth
    );
    // Host timestamps, the mean signed error: the fit's line sits on the
    // earliest read that emptied the FIFO. Over hundreds of polls
    // (unsynchronised with the chip's samples) the newest sample's own
    // wait shrinks to nothing, but its read still starts after the poll's
    // earlier entries were read: a bias of about (entries per poll - 1) x
    // the read time (here 8 x 20 µs at most), plus the clock model's
    // offset (tens of µs). So the mean lies in [-uncertainty, poll reads +
    // offset]: within [-period/8, period/2] at 1600 Hz (seen 180 to
    // 195 µs, period 625 µs), while a bias of a whole period (a wrong index
    // origin) falls outside it on either side.
    rep.mean_time_err_us = tsum / tn * 1e6;
    let reads_us = f64::from(spec.poll_samples + 1) * spec.read_us;
    assert!(
        reads_us < period * 1e6 / 2.0 - 100.0,
        "the bound below assumes the poll's reads fit half a period"
    );
    assert!(
        rep.mean_time_err_us >= -period * 1e6 / 8.0 && rep.mean_time_err_us <= period * 1e6 / 2.0,
        "mean signed timestamp error {} us, outside [-{} us, {} us]",
        rep.mean_time_err_us,
        period * 1e6 / 8.0,
        period * 1e6 / 2.0
    );
    rep.rms_vs_plant_at_truth_g = (qsq / qn).sqrt();
    assert!(
        (rep.rms_vs_plant_at_truth_g / want - 1.0).abs() < 0.1,
        "against the plant at the true instants {} g rms, noise model {want}",
        rep.rms_vs_plant_at_truth_g
    );
    rep.rms_vs_plant_g = (psq / pn).sqrt();
    rep.signal_rms_g = (ssq / pn).sqrt();
    // The moves excite the plant: the signal is well above the noise and
    // the host's samples follow it.
    assert!(rep.signal_rms_g > 10.0 * sigma, "{rep:?}");
    assert!(rep.rms_vs_plant_g < 0.2 * rep.signal_rms_g, "{rep:?}");
    println!("{rep:?}");
    rep
}

fn run_and_check(r: &Rig) -> Report {
    let mut s = r.start(true);
    r.dwell(&mut s, 100);
    r.moves(&mut s);
    r.stop();
    r.dwell(&mut s, 20);
    check(r, &s)
}

#[test]
fn single_mode_samples_match_the_plant_through_rotation_gravity_noise_and_rate_error() {
    let spec = SimAccelSpec {
        rotation: SimAccelSpec::rotation_about_z(30.0, true),
        ..SimAccelSpec::default()
    };
    let r = rig(SimPlantSpec::default(), spec);
    let (mx, my) = r.sim.plant().unwrap().lock().unwrap().modes();
    assert!((mx[0].f_hz - 48.0).abs() < 1e-9 && (my[0].f_hz - 37.0).abs() < 1e-9);
    let rep = run_and_check(&r);
    assert!(rep.samples > 2000, "{rep:?}");
}

#[test]
fn two_mass_plant_samples_match_and_its_modes_come_from_the_eigenvalues() {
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
    let modes = plant.x.modes();
    println!("two-mass modes {modes:?}");
    assert_eq!(modes.len(), 2);
    assert!(modes[0].f_hz > 20.0 && modes[1].f_hz < 150.0 && modes[1].f_hz > 1.5 * modes[0].f_hz);
    let spec = SimAccelSpec {
        rotation: SimAccelSpec::rotation_about_z(-75.0, false),
        rate_error: -0.01,
        seed: 7,
        ..SimAccelSpec::default()
    };
    let r = rig(plant, spec);
    run_and_check(&r);
}

#[test]
fn corexy_cross_term_shows_x_motion_at_the_sensor_in_y() {
    let plant = SimPlantSpec {
        cross_xy: 0.05,
        ..SimPlantSpec::default()
    };
    let spec = SimAccelSpec {
        rotation: SimAccelSpec::rotation_about_z(90.0, false),
        seed: 11,
        ..SimAccelSpec::default()
    };
    let r = rig(plant, spec);
    let mut s = r.start(true);
    r.dwell(&mut s, 50);
    // X only: the command's Y stays put, so world Y at the sensor is the
    // cross term alone.
    for x in [200.0, 100.0, 200.0, 150.0] {
        r.m.queue_move([Some(x), None, None], None, 250.0).unwrap();
    }
    r.m.wait_idle().unwrap();
    r.dwell(&mut s, 200);
    r.stop();
    r.dwell(&mut s, 20);
    check(&r, &s);
    // World Y against world X over the run (sensor X is world Y, sensor Y
    // is world -X at 90 degrees): slope 0.05 within the noise (8 % of it).
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for x in s.samples() {
        let g = raw_to_g(AccelKind::Adxl345, AccelRange::G16, x.raw);
        let (wx, wy) = (-g[1], g[0]);
        sxy += wx * wy;
        sxx += wx * wx;
    }
    let slope = sxy / sxx;
    assert!((slope - 0.05).abs() < 0.004, "slope {slope}");
}

#[test]
fn overflow_bus_error_restart_and_reboot_follow_the_stop_rules() {
    let r = rig(SimPlantSpec::default(), SimAccelSpec::default());
    let a = r.sim.accel().unwrap();
    let clock = r.clock();

    // A late poll: the task busy for 40 ms (64 samples, the FIFO holds 32).
    let mut s = r.start(true);
    r.dwell(&mut s, 100);
    a.lock().unwrap().stall_until = Some(clock.now() + Duration::from_millis(40));
    r.dwell(&mut s, 200);
    r.stop();
    r.dwell(&mut s, 20);
    {
        let g = a.lock().unwrap();
        assert_eq!(g.overflows, 1, "one poll found the FIFO full");
        // The indices show nothing (the chip lost them before any index
        // was given), the flag does, and the truth says how many.
        assert!(s.gaps().is_empty());
        assert_eq!(s.overflows().len(), 1);
        let pushed = g.pushed();
        let jumps: u64 = pushed.windows(2).map(|w| w[1] - w[0] - 1).sum();
        assert_eq!(
            jumps, g.discarded,
            "lost samples: the gaps in the chip's numbering"
        );
        assert!(
            (60 - 32..=70 - 32).contains(&g.discarded),
            "{}",
            g.discarded
        );
        assert!(pushed.len() - s.samples().len() < STOP_TAIL);
        // Every delivered sample is the chip's (none invented, none moved).
        for x in s.samples() {
            assert_eq!(x.raw, g.truth()[pushed[x.index as usize] as usize].raw);
        }
        // The flagged batch holds the first sample read after the loss.
        let first_after = pushed.windows(2).position(|w| w[1] - w[0] > 1).unwrap() as u64 + 1;
        let ov = s.overflows()[0];
        assert!(
            ov <= first_after && first_after < ov + 8,
            "{ov} {first_after}"
        );
    }

    // Stopped: nothing more is read. Started again: indices from 0, the FIFO
    // emptied first (no sample from before the start).
    let polls = r.polls();
    r.dwell(&mut s, 100);
    assert_eq!(r.polls(), polls, "a stopped stream is not read");
    let t_start = clock.now();
    let mut s2 = r.start(false);
    r.dwell(&mut s2, 300);
    {
        let g = a.lock().unwrap();
        let first = g.truth()[g.pushed()[0] as usize].at;
        assert!(first >= t_start, "a sample from before the start");
        assert_eq!(s2.samples()[0].index, 0);
        assert!(s2.samples().len() > 400);
        assert!(s2.fit(r.nominal_period()).is_some());
    }

    // The sensor stops answering mid-stream: the last batch says so, the
    // stream ends on the device, nothing more is read or sent.
    a.lock().unwrap().fault = SimAccelFault::Bus;
    r.dwell(&mut s2, 50);
    assert_eq!(s2.ended(), Some(AccelEnd::Device(AccelStatus::Bus)));
    let (polls, n) = (r.polls(), s2.samples().len());
    r.dwell(&mut s2, 100);
    assert_eq!((r.polls(), s2.samples().len()), (polls, n));
    // A configuration now fails with the bus error; repaired, it works.
    let e = r.m.with_devices(|d, _| {
        d[r.dev].client.configure_accel(&AccelConfig {
            accel: 0,
            kind: AccelKind::Adxl345,
            rate: RATE,
            range: AccelRange::G16,
        })
    });
    assert!(e.unwrap_err().to_string().contains("bus error"));
    a.lock().unwrap().fault = SimAccelFault::None;
    let mut s3 = r.start(true);
    r.dwell(&mut s3, 200);
    assert!(s3.samples().len() > 250 && s3.ended().is_none());

    // The device reboots with the stream running: it boots with the stream
    // off and its configuration gone (RAM only).
    r.sim.device(r.dev).reboot();
    r.dwell(&mut s3, 50);
    let (polls, n) = (r.polls(), s3.samples().len());
    r.dwell(&mut s3, 200);
    assert_eq!(
        (r.polls(), s3.samples().len()),
        (polls, n),
        "nothing after the reboot"
    );
    let e = r.m.with_devices(|d, _| d[r.dev].client.accel_start(0, 60));
    assert!(
        e.unwrap_err().to_string().contains("not configured"),
        "boots unconfigured"
    );
    // Configured and started again, the rebooted device's indices restart
    // at 0 while its ticks go on: fed to the old stream's assembler, they
    // end it (a new stream) and none is spliced on.
    let n = s3.samples().len();
    let _new = r.start(true);
    clock.sleep(Duration::from_millis(100));
    r.m.with_devices(|d, _| {
        let _ = d[r.dev].client.pump(Duration::ZERO);
        let got = d[r.dev].client.take_accel();
        assert!(got.len() > 10);
        for b in got {
            assert!(s3.push(&b).is_err());
        }
    });
    assert_eq!(s3.ended(), Some(AccelEnd::NewStream));
    assert_eq!(s3.samples().len(), n, "nothing of the new stream taken");
    assert_eq!(s3.refused()[0].1, AccelRefused::NewStream);
    assert!(
        s3.refused()[1..]
            .iter()
            .all(|(_, why)| *why == AccelRefused::Ended)
    );
}

#[test]
fn host_loss_stops_the_stream_at_once_or_at_the_timeout() {
    let r = rig(SimPlantSpec::default(), SimAccelSpec::default());
    let clock = r.clock();
    // The host link reports a disconnect: off at once.
    let mut s = r.start(true);
    r.dwell(&mut s, 100);
    assert!(r.polls() > 10);
    r.sim.device(r.dev).host_disconnect();
    clock.sleep(Duration::from_millis(5));
    let polls = r.polls();
    clock.sleep(Duration::from_millis(200));
    assert_eq!(r.polls(), polls, "off at the link loss");

    // The host goes silent (the link up, nothing heard): the stream runs
    // until the host-loss timeout, then stops at the next flush.
    let mut s = r.start(true);
    r.dwell(&mut s, 100);
    let t0 = clock.now();
    r.sim.device(r.dev).mute(true);
    let timeout = Duration::from_secs(5);
    clock.sleep(timeout - Duration::from_millis(500));
    let before = r.polls();
    clock.sleep(Duration::from_millis(100));
    assert!(r.polls() > before, "still streaming before the timeout");
    clock.sleep(Duration::from_millis(400) + Duration::from_millis(300));
    let polls = r.polls();
    clock.sleep(Duration::from_millis(200));
    assert_eq!(r.polls(), polls, "off after the host-loss timeout");
    println!("silent host: stream off within {:?}", clock.now() - t0);
}
