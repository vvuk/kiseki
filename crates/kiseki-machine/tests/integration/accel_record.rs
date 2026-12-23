// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The raw accelerometer recording at rest (`Machine::accel_record`,
//! K-635) on the simulated CoreXY with the EBB36's ADXL345
//! (`configs/sim/corexy-accel-ebb36.kdl`), in virtual time: the summary
//! against the simulated chip (gravity, noise, its rate 0.7 % fast),
//! nothing moved, the motors released; a LIS2DW12's left-justified words
//! and its refused 3200 Hz; overflows from late polls split the fit into
//! stretches; samples the device drops on a full CAN path counted as gaps;
//! the refusals before anything starts; an abort ends it early with what
//! was recorded.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{AccelRecordRequest, AccelRecording, Machine, MachineOptions, State};
use kiseki_sim::{SimAccelSpec, SimTx};
use std::time::Duration;

struct Rig {
    m: Machine,
    sim: SimPrinter,
}

/// The CoreXY brought up with its motors released (Configured).
fn rig_with(
    edit: impl FnOnce(&mut kiseki_config::PrinterConfig),
    spec: SimAccelSpec,
    can: Option<u32>,
) -> Rig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    edit(&mut cfg);
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.accel_spec = Some(spec);
    if let Some(br) = can {
        for d in &mut cfg.devices {
            if d.can_bitrate.is_some() {
                d.can_bitrate = Some(br);
            }
        }
        so.tx_can = Some(SimTx::firmware_can(br));
    }
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    Rig { m, sim }
}

fn rig() -> Rig {
    rig_with(|_| {}, SimAccelSpec::default(), None)
}

fn req(rate: u16, range: u8, seconds: f64) -> AccelRecordRequest {
    AccelRecordRequest {
        accel: "toolhead".into(),
        rate_hz: rate,
        range_g: range,
        seconds,
    }
}

fn record(r: &Rig, q: &AccelRecordRequest) -> AccelRecording {
    let mut ticks = Vec::new();
    let rec = r.m.accel_record(q, &mut |s| ticks.push(s)).unwrap();
    // Progress about once a second.
    assert!(ticks.len() as f64 >= q.seconds - 1.0, "{ticks:?}");
    rec
}

/// Five seconds of an ADXL345 at rest, 1600 Hz ±16 g, motors released:
/// the chip id, every sample there (no gap, no overflow, only `ok`
/// batches), the mean 1 g on Z and the noise the simulated chip adds, the
/// fit at the chip's real rate with one stretch, every read accounted for,
/// every device's clock model watched, nothing moved.
#[test]
fn a_recording_at_rest_summarises_the_stream() {
    let r = rig();
    let before = r.m.position().motors;
    let rec = record(&r, &req(1600, 16, 5.0));
    assert_eq!(rec.chip_id, kiseki_proto::adxl345::DEVID);
    assert_eq!(rec.device, "tool");
    assert!(rec.end.contains("after the 5 s asked"), "{}", rec.end);
    assert!((rec.seconds - 5.0).abs() < 0.06, "{}", rec.seconds);
    // 5 s at 1611.2 Hz, give or take the stream's start and the drain.
    let n = rec.samples.len() as f64;
    assert!((7900.0..=8300.0).contains(&n), "{n}");
    assert!(rec.gaps.is_empty() && rec.overflows.is_empty(), "{rec:?}");
    assert_eq!(rec.lost(), 0);
    assert_eq!(rec.statuses, [("ok".to_string(), rec.batches)]);
    assert_eq!(rec.refused, 0);
    assert_eq!(rec.batches, rec.samples.len() as u64 / 8);
    for (i, s) in rec.samples.iter().enumerate() {
        assert_eq!(s.index, i as u64);
    }
    let st = rec.stats;
    assert!(
        st.mean_g[0].abs() < 0.005 && st.mean_g[1].abs() < 0.005,
        "{st:?}"
    );
    assert!((st.mean_g[2] - 1.0).abs() < 0.01, "{st:?}");
    // Noise 0.004 g plus quantisation (3.9 mg / sqrt 12).
    let want = (0.004f64.powi(2) + 0.0039f64.powi(2) / 12.0).sqrt();
    for a in 0..3 {
        assert!((st.rms_g[a] / want - 1.0).abs() < 0.1, "{a}: {st:?}");
    }
    let f = rec.whole.unwrap();
    let hz = f.rate_hz(rec.tick_rate_hz);
    assert!((hz / (1600.0 * 1.007) - 1.0).abs() < 1e-3, "{hz}");
    assert_eq!(rec.stretches.len(), 1);
    assert_eq!(rec.stretches[0].fit, Some(f));
    assert_eq!(rec.stretches[0].samples, rec.samples.len() as u64);
    assert_eq!(rec.reads.len(), f.reads + f.late);
    assert!(rec.reads.iter().all(|r| r.residual.is_some()));
    assert!(
        rec.samples
            .windows(2)
            .all(|w| w[1].tick.unwrap() > w[0].tick.unwrap())
    );
    // The accelerometer's device first, then the others.
    assert_eq!(rec.clocks.len(), 2, "{:?}", rec.clocks);
    assert!(rec.clocks[0].accel && rec.clocks[0].device == "tool");
    assert!(!rec.clocks[1].accel);
    for c in &rec.clocks {
        assert!(c.max >= c.start && c.max >= c.end, "{c:?}");
        assert!(c.max < Duration::from_millis(1), "{c:?}");
    }
    // K-642: the alignment bound with its terms, from the final models:
    // the stretch's stated error (the whole stream's, one stretch), what
    // the device needs between its count and the first read, and
    // the clock models' uncertainty.
    let al = &rec.align;
    assert_eq!(al.stretch_from, Some(0));
    assert!(
        (al.fit_ms - 0.14 - f.error / rec.tick_rate_hz * 1e3).abs() < 1e-9,
        "{al:?}"
    );
    assert!(al.clock_ms > 0.0 && al.clock_ms < 1.0, "{al:?}");
    assert!(al.motion_ms >= 0.0 && al.motion_ms < 1.0, "{al:?}");
    assert!(
        (al.bound_ms - (al.fit_ms + al.clock_ms + al.motion_ms)).abs() < 1e-9,
        "{al:?}"
    );
    assert!(al.bound_ms < kiseki_machine::ALIGN_MAX_MS, "{al:?}");
    // Every read counts, so the sample times are far better known than one
    // sample period (0.62 ms), with what a drift of the rate may add.
    assert!(al.fit_ms - 0.14 < 0.2, "{al:?}");
    assert_eq!(r.m.state(), State::Configured);
    assert_eq!(r.m.position().motors, before);
    // The chip read only what the stream asked.
    let a = r.sim.accel().unwrap();
    assert_eq!(
        a.lock().unwrap().spec.chip,
        kiseki_proto::AccelKind::Adxl345
    );
}

/// A LIS2DW12: its 14-bit words are left-justified (the two low bits always
/// zero); 3200 Hz, which it lacks, is refused as refused and the machine
/// is unchanged.
#[test]
fn a_lis2dw12_shows_its_low_bits_and_refuses_3200_hz() {
    let r = rig_with(
        |c| c.accelerometers[0].kind = kiseki_proto::AccelKind::Lis2dw12,
        SimAccelSpec::default(),
        None,
    );
    let e =
        r.m.accel_record(&req(3200, 16, 2.0), &mut |_| {})
            .unwrap_err();
    let t = e.to_string();
    assert!(
        matches!(e, kiseki_machine::MachineError::Refused(_))
            && t.contains("refused")
            && t.contains("the LIS2DW12 has no 3200 Hz rate"),
        "{t}"
    );
    assert_eq!(r.m.state(), State::Configured);
    let rec = record(&r, &req(1600, 2, 2.0));
    assert_eq!(rec.chip_id, 0x44);
    assert_eq!(rec.stats.low_zero_bits, [2, 2, 2], "{:?}", rec.stats);
    assert!((rec.stats.mean_g[2] - 1.0).abs() < 0.01, "{:?}", rec.stats);
}

/// On a bit-banged bus 3200 Hz is refused though the ADXL345 has it, before
/// anything reaches the device; 1600 Hz records.
#[test]
fn a_bit_banged_bus_refuses_3200_hz() {
    let r = rig_with(
        |c| c.accelerometers[0].bit_banged = true,
        SimAccelSpec::default(),
        None,
    );
    let e =
        r.m.accel_record(&req(3200, 16, 2.0), &mut |_| {})
            .unwrap_err();
    let t = e.to_string();
    assert!(
        matches!(e, kiseki_machine::MachineError::Refused(_))
            && t.contains("bit-banged SPI bus, read at 1600 Hz at most"),
        "{t}"
    );
    assert_eq!(r.m.state(), State::Configured);
    record(&r, &req(1600, 2, 2.0));
}

/// Late polls overflow the chip's FIFO: each is counted and opens a stretch
/// of its own at the first sample after it, each with its own fit.
#[test]
fn overflows_split_the_fit_into_stretches() {
    let r = rig();
    let clk = r.sim.clock().clone();
    let rec = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "record", || {
                r.m.accel_record(&req(1600, 16, 6.0), &mut |_| {})
            })
            .unwrap();
        clk.sleep(Duration::from_millis(1000));
        for _ in 0..2 {
            let now = clk.now();
            r.sim.accel().unwrap().lock().unwrap().stall_until =
                Some(now + Duration::from_millis(60));
            clk.sleep(Duration::from_millis(1500));
        }
        h.join().unwrap().unwrap()
    });
    assert_eq!(rec.overflows.len(), 2, "{:?}", rec.overflows);
    let ov = rec
        .statuses
        .iter()
        .find(|(n, _)| n == "overflow")
        .map(|s| s.1);
    assert_eq!(ov, Some(2), "{:?}", rec.statuses);
    assert_eq!(rec.stretches.len(), 3);
    for (w, o) in rec.stretches.windows(2).zip(&rec.overflows) {
        assert_eq!(w[0].to, Some(*o));
        assert_eq!(w[1].from, *o);
    }
    for st in &rec.stretches {
        let f = st.fit.unwrap();
        assert!(
            (f.rate_hz(rec.tick_rate_hz) / 1611.2 - 1.0).abs() < 2e-3,
            "{f:?}"
        );
    }
    let n: u64 = rec.stretches.iter().map(|s| s.samples).sum();
    assert_eq!(n, rec.samples.len() as u64);
    // An overflow loses samples before any index is given: no gap.
    assert!(rec.gaps.is_empty());
}

/// 3200 Hz on a 1 Mbit/s CAN bus is more than the path carries: the device
/// drops samples for want of a buffer, which show as gaps with their
/// device-dropped count.
#[test]
fn samples_dropped_on_a_full_can_path_are_gaps() {
    let r = rig_with(
        |_| {},
        SimAccelSpec {
            rate_error: 0.0,
            ..SimAccelSpec::default()
        },
        Some(1_000_000),
    );
    let rec = record(&r, &req(3200, 16, 3.0));
    assert!(!rec.gaps.is_empty(), "{rec:?}");
    assert!(rec.lost() > 0 && rec.device_dropped() > 0);
    assert!(rec.device_dropped() <= rec.lost());
    let last = rec.samples.last().unwrap().index;
    assert_eq!(rec.samples.len() as u64 + rec.lost(), last + 1);
}

/// Refused before anything starts: an unknown name, a rate or range the
/// chips lack, a duration outside 0 to the stream's limit; an
/// abort ends a recording early with what it has.
#[test]
fn refusals_and_abort() {
    let r = rig();
    for (q, want) in [
        (
            AccelRecordRequest {
                accel: "nope".into(),
                ..req(1600, 16, 1.0)
            },
            "no accelerometer `nope` in the config (it has: toolhead)",
        ),
        (req(400, 16, 1.0), "rate 400 Hz"),
        (req(1600, 3, 1.0), "range 3 g"),
        (req(1600, 16, 121.0), "at most the stream's 120 s limit"),
        (req(1600, 16, 0.0), "above 0"),
    ] {
        let e = r.m.accel_record(&q, &mut |_| {}).unwrap_err().to_string();
        assert!(e.contains(want), "{want}: {e}");
    }
    let mut n = 0;
    let rec =
        r.m.accel_record(&req(1600, 16, 30.0), &mut |_| {
            n += 1;
            if n == 2 {
                r.m.abort();
            }
        })
        .unwrap();
    assert_eq!(rec.end, "aborted");
    assert!(rec.seconds < 3.0, "{}", rec.seconds);
    assert!(rec.samples.len() > 2000);
    assert_eq!(r.m.state(), State::Configured);
    // Motors enabled works too.
    r.m.enable().unwrap();
    let rec = record(&r, &req(800, 4, 1.0));
    assert!(
        (700..=900).contains(&rec.samples.len()),
        "{}",
        rec.samples.len()
    );
}

/// The CoreXY homed (Ready) with its accelerometer.
fn ready_rig() -> Rig {
    let r = rig();
    r.m.enable().unwrap();
    r.m.home(&[]).unwrap();
    r.m.move_to([Some(150.0), Some(150.0), None], 100.0)
        .unwrap();
    r
}

/// A recording runs at rest (finding 2 of the K-635 review): while it
/// streams every move, a resonance measurement and a second recording are
/// refused naming the recording; once it returned the machine moves again.
#[test]
fn motion_is_refused_during_a_recording() {
    let r = ready_rig();
    let clk = r.sim.clock().clone();
    let (res, errs) = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "record", || {
                r.m.accel_record(&req(800, 16, 3.0), &mut |_| {})
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        let errs = [
            r.m.queue_move([Some(100.0), None, None], None, 50.0)
                .unwrap_err()
                .to_string(),
            r.m.move_to([Some(100.0), None, None], 50.0)
                .unwrap_err()
                .to_string(),
            r.m.resonance_measure(
                &kiseki_machine::MeasureRequest {
                    axis: Some(kiseki_config::Axis::X),
                    f_min: Some(20.0),
                    f_max: Some(40.0),
                    ..Default::default()
                },
                &mut |_| {},
            )
            .unwrap_err()
            .to_string(),
            r.m.accel_record(&req(800, 16, 1.0), &mut |_| {})
                .unwrap_err()
                .to_string(),
        ];
        (h.join().unwrap(), errs)
    });
    assert!(res.unwrap().end.contains("after the 3 s asked"));
    for e in &errs[..2] {
        assert!(e.contains("an accelerometer recording is running"), "{e}");
    }
    assert!(
        errs[2].contains("an accelerometer recording is running"),
        "{}",
        errs[2]
    );
    assert!(
        errs[3].contains("another recording is running"),
        "{}",
        errs[3]
    );
    assert_eq!(r.m.state(), State::Ready);
    r.m.move_to([Some(140.0), None, None], 100.0).unwrap();
}

/// A recording is refused with motion queued and during a resonance
/// measurement; the measurement is not disturbed (it ends by abort here).
#[test]
fn a_recording_is_refused_with_motion_queued_and_while_measuring() {
    let r = ready_rig();
    r.m.queue_move([Some(250.0), None, None], None, 20.0)
        .unwrap();
    let e = r.m.accel_record(&req(800, 16, 1.0), &mut |_| {});
    let e = e.unwrap_err().to_string();
    assert!(e.contains("motion is queued"), "{e}");
    r.m.wait_idle().unwrap();
    let clk = r.sim.clock().clone();
    std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "measure", || {
                r.m.resonance_measure(
                    &kiseki_machine::MeasureRequest {
                        axis: Some(kiseki_config::Axis::X),
                        f_min: Some(20.0),
                        f_max: Some(40.0),
                        ..Default::default()
                    },
                    &mut |_| {},
                )
            })
            .unwrap();
        clk.sleep(Duration::from_secs(3));
        let e = r.m.accel_record(&req(800, 16, 1.0), &mut |_| {});
        let e = e.unwrap_err().to_string();
        assert!(e.contains("a resonance measurement is running"), "{e}");
        r.m.abort();
        let _ = h.join().unwrap();
    });
}

/// The stream is stopped when the recording returns: the chip pushes no
/// more samples afterwards.
#[test]
fn the_stream_is_stopped_after_a_recording() {
    let r = rig();
    let rec = record(&r, &req(3200, 16, 3.0));
    assert!(rec.samples.len() > 8000);
    let a = r.sim.accel().unwrap();
    let n0 = a.lock().unwrap().pushed().len();
    r.sim.clock().sleep(Duration::from_secs(3));
    assert_eq!(n0, a.lock().unwrap().pushed().len(), "not stopped");
}

/// A device lost in the middle of a recording ends it with what was
/// recorded, saying the machine left its state, within about a second of
/// the loss.
#[test]
fn a_device_lost_mid_recording_ends_it_with_what_it_has() {
    let r = rig();
    let cfg = config("corexy-accel-ebb36.kdl");
    let tool = cfg.devices.iter().position(|d| d.name == "tool").unwrap();
    let clk = r.sim.clock().clone();
    let (res, lost_at, done_at) = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "record", || {
                let res = r.m.accel_record(&req(1600, 16, 20.0), &mut |_| {});
                (res, clk.now())
            })
            .unwrap();
        clk.sleep(Duration::from_secs(2));
        r.sim.unplug_device(tool);
        let lost_at = clk.now();
        let (res, done_at) = h.join().unwrap();
        (res, lost_at, done_at)
    });
    let rec = res.unwrap();
    assert!(
        rec.end.contains("the machine left its state"),
        "{}",
        rec.end
    );
    assert!(rec.samples.len() > 2000, "{}", rec.samples.len());
    assert!(
        done_at.saturating_duration_since(lost_at) < Duration::from_secs(2),
        "{:?}",
        done_at.saturating_duration_since(lost_at)
    );
    assert!(matches!(r.m.state(), State::Faulted(_)));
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

/// A motion stage waits for a recording to end, and is told so: not a
/// refusal that would come again.
#[test]
fn a_stage_waits_for_a_recording_to_end() {
    let r = rig();
    r.m.enable().unwrap();
    let clk = r.sim.clock().clone();
    let install = || r.m.motor_offset_install(0, std::sync::Arc::new(Still), &[]);
    let during = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "record", || {
                r.m.accel_record(&req(1600, 16, 3.0), &mut |_| {})
            })
            .unwrap();
        clk.sleep(Duration::from_secs(1));
        let e = install();
        h.join().unwrap().unwrap();
        e
    });
    assert!(
        matches!(&during, Err(kiseki_machine::MachineError::NotAtRest(t)) if t.contains("recording")),
        "{during:?}"
    );
    install().unwrap();
}
