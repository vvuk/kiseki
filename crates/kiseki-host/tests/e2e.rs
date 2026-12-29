// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end: host <-> simulated device over the Kiseki CAN framing on the
//! in-memory CAN bus, in virtual time (`kiseki_link::vlink::VirtualCan`):
//! exact, load-independent timing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::World;
use kiseki_host::motion::{Streamer, decel_to_rest, segment_from_poly};
use kiseki_host::{Client, HostError, clock::ClockModel};
use kiseki_link::can::frames_for;
use kiseki_link::canlink::CanLink;
use kiseki_link::mem::{Fate, InjectorHandle};
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_motion_eval::FRAC_BITS;
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, spawn_virtual};
use std::time::Duration;

/// Link delay each way, and the largest extra random delay per frame.
const DELAY: Duration = Duration::from_micros(100);
const JITTER: Duration = Duration::from_micros(30);

type Link = CanLink<VirtualCan>;

const HOST_TX: u32 = 0x100;
const DEV_TX: u32 = 0x101;

fn setup() -> (Client<Link>, SimHandle, InjectorHandle) {
    let (c, sim, inj, _dev_inj) = setup2();
    (c, sim, inj)
}

/// Like `setup`, also returning the injector for device -> host frames.
fn setup2() -> (Client<Link>, SimHandle, InjectorHandle, InjectorHandle) {
    setup_cfg(SimConfig::default())
}

fn setup_cfg(cfg: SimConfig) -> (Client<Link>, SimHandle, InjectorHandle, InjectorHandle) {
    let clock = World::new(7);
    let (h, d) = can_pair(&clock, 3);
    for e in [&h, &d] {
        e.link().delay_handle().set(DELAY);
        e.link().jitter_handle().set(JITTER);
    }
    let inj = h.injector();
    let dev_inj = d.injector();
    let sim = spawn_virtual(CanLink::with_clock(d, DEV_TX, HOST_TX, clock.clone()), cfg);
    let mut c = Client::new(CanLink::with_clock(h, HOST_TX, DEV_TX, clock));
    enable_all(&mut c);
    (c, sim, inj, dev_inj)
}

/// Streams need enabled drivers: energise every motor.
fn enable_all<L: kiseki_link::BlockingLink>(c: &mut Client<L>)
where
    L::Error: std::fmt::Debug,
{
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5)).unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
}

fn sync_clock(c: &mut Client<Link>, caps: &Capabilities, n: usize) -> ClockModel {
    let clk = c.clock().clone();
    let mut m = ClockModel::new(caps.tick_rate_hz, &clk);
    for _ in 0..n {
        let (t0, tick, t1) = c.clock_sample().unwrap();
        m.add(t0, tick, t1);
        clk.sleep(Duration::from_millis(5));
    }
    m
}

/// Deterministic pseudo-random generator (no external crate).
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

/// A few hundred cubic segments with continuous-ish velocity, ending at rest.
fn plan(n: usize, seed: u64) -> Vec<WireSegment> {
    plan_with(n, seed, 0.8, 20, 60)
}

/// Like `plan`: segment durations in `dmin..dmax` motion ticks, target
/// velocities uniform in ±`vmax` microsteps/tick, and a final
/// decelerate-to-rest segment (no dwell).
fn plan_with(n: usize, seed: u64, vmax: f64, dmin: u32, dmax: u32) -> Vec<WireSegment> {
    let mut r = Lcg(seed);
    let mut v = 0.0f64; // microsteps per motion tick
    let mut out = Vec::new();
    for _ in 0..n {
        let dur = dmin + (r.f() * f64::from(dmax - dmin)) as u32;
        let target = (r.f() - 0.5) * 2.0 * vmax;
        let t = f64::from(dur);
        // Cubic velocity blend from v to target: a and j chosen to end at target
        // with zero end acceleration (approximately; rounding is fine).
        let dv = target - v;
        let a = 6.0 * dv / (t * t) * t / 3.0 * 0.5;
        let j = -2.0 * a / t;
        out.push(segment_from_poly(v, a, j, dur));
        v += a * t + j * t * t / 2.0;
    }
    // Come to rest with the host helper (end delta within END_D1_TOLERANCE).
    let dur = dmin + (r.f() * f64::from(dmax - dmin)) as u32;
    out.push(decel_to_rest(v, dur));
    out
}

fn enc_len<T: serde::Serialize>(key: WireKey, body: &T) -> usize {
    let mut buf = [0u8; 255];
    encode(&mut buf, key, 0, body).unwrap()
}

/// Wire size of mid-stream segments: the e2e planner and a printer-like
/// velocity profile. Assumptions for the latter: 10 kHz motion tick, 1280
/// µsteps/mm (256x microstepping), speeds up to 300 mm/s (±38.4
/// µsteps/tick), segments of 1-20 ms (10..200 ticks).
#[test]
fn wire_size_realistic() {
    for (name, vmax, dmin, dmax) in [
        ("e2e planner (±0.8 µstep/tick, 20..60 ticks)", 0.8, 20, 60),
        (
            "printer-like (±38.4 µstep/tick, 10..200 ticks)",
            38.4,
            10,
            200,
        ),
    ] {
        let segs = plan_with(2000, 7, vmax, dmin, dmax);
        let sizes: Vec<usize> = segs
            .iter()
            .enumerate()
            .map(|(i, w)| {
                enc_len(
                    Enqueue::REQ_ID,
                    &EnqueueSegment {
                        motor: 0,
                        seq: i as u8,
                        segment: *w,
                    },
                )
            })
            .collect();
        let n = sizes.len() as f64;
        let frames: Vec<usize> = sizes.iter().map(|&b| frames_for(b)).collect();
        let (avg, max) = (
            sizes.iter().sum::<usize>() as f64 / n,
            *sizes.iter().max().unwrap(),
        );
        let (favg, fmax) = (
            frames.iter().sum::<usize>() as f64 / n,
            *frames.iter().max().unwrap(),
        );
        println!(
            "wire [{name}]: avg {avg:.2} B, max {max} B, avg {favg:.2} frames, max {fmax} frames"
        );
        // Regression guards for these planners (averages, not guarantees).
        assert!(favg <= 3.0, "{name}: {favg} frames/segment");
    }
    // Worst-case mid-stream segment (all terms at i64 extremes) for scale.
    let worst = EnqueueSegment {
        motor: 255,
        seq: 255,
        segment: WireSegment {
            duration: u32::MAX,
            d1: i64::MIN,
            d2: i64::MIN,
            d3: i64::MIN,
        },
    };
    let n = enc_len(Enqueue::REQ_ID, &worst);
    println!(
        "wire: worst-case EnqueueSegment {n} B, {} frames",
        frames_for(n)
    );

    // PositionReport size now vs. a split representation (proposal).
    #[derive(serde::Serialize)]
    struct SplitReport {
        motor: u8,
        tick: u32,
        stream_ticks: u32,
        last_completed_seq: Option<u8>,
        whole: i64,
        frac: u64,
        moving: bool,
    }
    #[derive(serde::Serialize)]
    struct SplitFixed {
        motor: u8,
        tick: u32,
        stream_ticks: u32,
        last_completed_seq: Option<u8>,
        whole: i64,
        frac: [u8; 7],
        moving: bool,
    }
    let one = i128::from(kiseki_motion_eval::ONE);
    for (label, pos) in [
        ("typical (12345.678 µsteps)", 12345 * one + one * 678 / 1000),
        ("at rest on a whole step (100 µsteps)", 100 * one),
        ("limit (-2^30 µsteps + frac)", -(1i128 << 85) + one / 3),
    ] {
        let (tick, st) = (0xC000_1234u32, 123_456u32);
        let r: PositionResult = Ok(PositionReport {
            motor: 0,
            tick,
            stream_ticks: st,
            last_completed_seq: Some(200),
            position: pos,
            moving: true,
            enabled: true,
        });
        let now = enc_len(Position::RESP_ID, &r);
        let whole = (pos >> kiseki_motion_eval::FRAC_BITS) as i64;
        let frac = (pos & (one - 1)) as u64;
        let split: Result<SplitReport, MotorError> = Ok(SplitReport {
            motor: 0,
            tick,
            stream_ticks: st,
            last_completed_seq: Some(200),
            whole,
            frac,
            moving: true,
        });
        let fixed: Result<SplitFixed, MotorError> = Ok(SplitFixed {
            motor: 0,
            tick,
            stream_ticks: st,
            last_completed_seq: Some(200),
            whole,
            frac: frac.to_le_bytes()[..7].try_into().unwrap(),
            moving: true,
        });
        let (a, b) = (
            enc_len(Position::RESP_ID, &split),
            enc_len(Position::RESP_ID, &fixed),
        );
        println!(
            "position report [{label}]: now {now} B ({} frames); i64 whole + u64 frac varint {a} B ({} frames); + 7-byte fixed frac {b} B ({} frames)",
            frames_for(now),
            frames_for(a),
            frames_for(b)
        );
    }
}

#[test]
fn end_to_end() {
    let (mut c, sim, inj) = setup();

    // --- identify
    let info = c.identify().unwrap();
    assert_eq!(info.schema_hash, SCHEMA_HASH);
    let caps = info.caps;

    // --- clock sync
    let n = 40;
    let clock = sync_clock(&mut c, &caps, n);
    // Ground truth: the simulated device clock at the same virtual instant.
    let at = c.clock().now();
    let truth = sim.device_now();
    let pred = clock.tick_at(at) as u32;
    let err_ticks = tick_diff(truth, pred);
    let true_rate = sim.clock().true_rate();
    let err_s = f64::from(err_ticks) / true_rate;
    let u = clock.uncertainty(at).as_secs_f64();
    let rate_err_ppm = (clock.rate / true_rate - 1.0) * 1e6;
    println!(
        "clock: est rate {:.1} Hz ({:+.1} ppm vs nominal; sim +75 ppm), rate error {rate_err_ppm:+.2} ppm, prediction error {err_ticks} ticks ({:.2} us), stated uncertainty {:.2} us",
        clock.rate,
        clock.ppm(),
        err_s * 1e6,
        u * 1e6
    );
    // Exact claims, independent of machine load: the prediction is within
    // the model's stated uncertainty (symmetric delays and jitter) ...
    assert!(err_s.abs() <= u, "error {err_s:e} s > uncertainty {u:e} s");
    // ... and the rate is within what the injected jitter allows: every
    // midpoint is off by at most half the jitter (plus a tick of
    // quantisation), so the least-squares slope is off by at most
    // e * sum|x - mean| / sum (x - mean)^2 over the sample times (~5 ms
    // apart).
    let xs: Vec<f64> = (0..n).map(|i| i as f64 * 5e-3).collect();
    let mean = xs.iter().sum::<f64>() / n as f64;
    let e = JITTER.as_secs_f64() / 2.0 + 1.0 / true_rate;
    let bound = e * xs.iter().map(|x| (x - mean).abs()).sum::<f64>()
        / xs.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>();
    assert!(
        rate_err_ppm.abs() <= bound * 1.05e6,
        "rate error {rate_err_ppm} ppm > bound {} ppm",
        bound * 1e6
    );

    // --- pin toggle at a tick
    let at = clock.tick_in(Duration::from_millis(100));
    assert_eq!(
        c.request::<ScheduleToggleEp>(&ScheduleToggle { pin: 1, tick: at })
            .unwrap(),
        Ok(())
    );

    // --- stream a few hundred segments, verify bit-exact agreement
    let segs = plan(300, 42);
    let start = clock.tick_in(Duration::from_millis(100));
    let pos0 = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap()
        .position;
    let mut st = Streamer::new(0, &caps, &clock, 0, pos0, start);
    let rep = st.run(&mut c, &segs, 50).unwrap();
    println!(
        "stream: {} segments, {} motion ticks, max outstanding {} (depth {}), {} bit-exact checks, {} credit wake-ups ({:.3}/segment), {} stall probes, final pos {} ({} microsteps)",
        rep.sent,
        st.mirror.total_ticks(),
        rep.max_outstanding,
        caps.queue_depth,
        rep.checks,
        rep.credits,
        rep.credits as f64 / rep.sent as f64,
        rep.probes,
        rep.final_report.position,
        rep.final_report.position >> FRAC_BITS
    );
    // Credit is a wake-up, not a per-segment message: at most one per
    // depth/4 completions plus the stream-end report.
    assert!(
        rep.credits <= rep.sent / (usize::from(caps.queue_depth) / 4).max(2) + 2,
        "{} credits for {} segments",
        rep.credits,
        rep.sent
    );
    // A terminated stream ends cleanly: no fault, motor idle.
    assert!(!rep.final_report.moving);
    assert!(
        !c.drain_events()
            .iter()
            .any(|e| matches!(e, kiseki_host::Event::Fault(_)))
    );
    assert!(rep.max_outstanding <= usize::from(caps.queue_depth));
    // Check points are per segment count (every 50 of the 300 follow-up
    // segments) plus the final check: deterministic, not wall-clock based.
    assert_eq!(rep.checks, 300 / 50 + 1);
    assert_eq!(rep.final_report.position, st.mirror.end_position());
    assert_eq!(
        u64::from(rep.final_report.stream_ticks),
        st.mirror.total_ticks()
    );
    let outs = sim.outputs();
    assert_eq!(
        outs.steps[0],
        (st.mirror.end_position() >> FRAC_BITS) as i64,
        "emitted steps match mirror"
    );
    assert!(
        outs.toggles
            .iter()
            .any(|&(p, t)| p == 1 && tick_diff(t, at) >= 0 && tick_diff(t, at) < 2000)
    );

    // --- wire size measurements
    let mut total = 0usize;
    let mut frames = 0usize;
    let mut ack_frames = 0usize;
    let mut buf = [0u8; 255];
    for (i, w) in segs.iter().enumerate() {
        let n = encode(
            &mut buf,
            Enqueue::REQ_ID,
            i as u8,
            &EnqueueSegment {
                motor: 0,
                seq: i as u8,
                segment: *w,
            },
        )
        .unwrap();
        total += n;
        frames += frames_for(n);
        let ack: EnqueueResult = Ok(EnqueueAck {
            free: caps.queue_depth,
            completed: i as u8,
        });
        ack_frames += frames_for(encode(&mut buf, Enqueue::RESP_ID, i as u8, &ack).unwrap());
    }
    let nseg = segs.len() as f64;
    println!(
        "wire: avg EnqueueSegment message {:.2} bytes (incl. 3-byte header), avg {:.2} CAN frames/segment, {:.2} CAN frames incl. ack ({:.2} frames/ack), credit {:.3} frames/segment",
        total as f64 / nseg,
        frames as f64 / nseg,
        (frames + ack_frames) as f64 / nseg,
        ack_frames as f64 / nseg,
        rep.credits as f64 / rep.sent as f64,
    );
    assert!(
        frames as f64 / nseg <= 3.0,
        "planner average above 3 frames (an average for this synthetic planner, not a guarantee; see wire_size_realistic)"
    );
    assert_eq!(ack_frames, segs.len(), "ack no longer fits 1 frame");
    println!("link stats host side: {:?}", c.link().stats());

    // --- unterminated stream that ends at rest: still an underrun (only the
    // End flag makes an empty queue a clean stop).
    let pos = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap()
        .position;
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        st.next_seq,
        pos,
        clock.tick_in(Duration::from_millis(100)),
    );
    st.terminate = false;
    let rest = [segment_from_poly(0.0, 0.0, 0.0, 40)];
    match st.run(&mut c, &rest, 0) {
        Err(HostError::Fault(f)) => assert_eq!(f.code, FaultCode::QueueUnderrun),
        other => panic!("expected underrun fault, got {other:?}"),
    }
    c.halt().unwrap();
    assert!(c.clear_fault().unwrap().is_some());
    let _ = c.drain_events();

    // --- provoke underrun: stream ends while moving
    let pos = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap()
        .position;
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        st.next_seq,
        pos,
        clock.tick_in(Duration::from_millis(100)),
    );
    st.terminate = false;
    let moving: Vec<WireSegment> = (0..5)
        .map(|_| segment_from_poly(0.5, 0.0, 0.0, 40))
        .collect();
    match st.run(&mut c, &moving, 0) {
        Err(HostError::Fault(f)) => {
            println!("underrun fault: {f:?}");
            assert_eq!(f.code, FaultCode::QueueUnderrun);
            assert_eq!(f.severity, Severity::StopMotion);
            assert_eq!(f.source, FaultSource::Motor(0));
        }
        other => panic!("expected underrun fault, got {other:?}"),
    }
    // Device refuses motion until the fault is cleared; halt does not clear.
    let retry = StreamStart {
        motor: 0,
        seq: st.next_seq,
        start: clock.tick_in(Duration::from_millis(100)),
        end: true,
        segment: moving[0],
    };
    assert_eq!(
        c.request::<StartStream>(&retry).unwrap(),
        Err(EnqueueError::Faulted)
    );
    c.halt().unwrap();
    assert_eq!(
        c.request::<StartStream>(&retry).unwrap(),
        Err(EnqueueError::Faulted)
    );
    let cleared = c.clear_fault().unwrap();
    assert_eq!(cleared.map(|f| f.code), Some(FaultCode::QueueUnderrun));
    assert_eq!(c.clear_fault().unwrap(), None);
    let _ = c.drain_events();

    // --- provoke sequence gap
    let start = clock.tick_in(Duration::from_millis(150));
    let seg = segment_from_poly(0.0, 0.0, 0.0, 40);
    assert!(
        c.request::<StartStream>(&StreamStart {
            motor: 0,
            seq: 200,
            start,
            end: false,
            segment: seg
        })
        .unwrap()
        .is_ok()
    );
    let r = c
        .request::<Enqueue>(&EnqueueSegment {
            motor: 0,
            seq: 202,
            segment: seg,
        })
        .unwrap();
    assert_eq!(
        r,
        Err(EnqueueError::SequenceGap {
            expected: 201,
            got: 202
        })
    );
    // Refused without a fault; the stream takes the one it expects.
    let r = c.request::<EnqueueEnd>(&EnqueueSegment {
        motor: 0,
        seq: 201,
        segment: seg,
    });
    assert!(r.unwrap().is_ok());
    c.pump(Duration::from_millis(300)).unwrap();
    assert_eq!(c.clear_fault().unwrap(), None);
    let _ = c.drain_events();

    // --- a dropped CAN frame inside an Enqueue: message lost at the framing
    // layer, then refused as a sequence gap with the next segment. The first
    // segment is a long dwell so the stream cannot run dry (an unterminated
    // stream running dry is an underrun) while the host waits out the lost
    // request's timeout.
    let seg = segment_from_poly(0.0, 0.0, 0.0, 100_000);
    let start = clock.tick_in(Duration::from_millis(150));
    assert!(
        c.request::<StartStream>(&StreamStart {
            motor: 0,
            seq: 10,
            start,
            end: false,
            segment: seg
        })
        .unwrap()
        .is_ok()
    );
    let big = WireSegment {
        duration: 40,
        d1: 1 << 31,
        d2: -(1 << 25),
        d3: 1 << 15,
    };
    let mut k = 0;
    inj.set(Some(Box::new(move |_f| {
        k += 1;
        if k == 2 { Fate::Drop } else { Fate::Pass }
    })));
    let seq = c
        .send_request::<Enqueue>(&EnqueueSegment {
            motor: 0,
            seq: 11,
            segment: big,
        })
        .unwrap();
    let lost = c.wait_raw(Enqueue::RESP_ID, seq, "lost enqueue");
    assert!(matches!(lost, Err(HostError::Timeout(_))), "{lost:?}");
    inj.set(None);
    let r = c
        .request::<Enqueue>(&EnqueueSegment {
            motor: 0,
            seq: 12,
            segment: seg,
        })
        .unwrap();
    assert_eq!(
        r,
        Err(EnqueueError::SequenceGap {
            expected: 11,
            got: 12
        })
    );
    // No fault: the lost one is taken when it comes again.
    let r = c
        .request::<Enqueue>(&EnqueueSegment {
            motor: 0,
            seq: 11,
            segment: seg,
        })
        .unwrap();
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(c.clear_fault().unwrap(), None);
    c.halt().unwrap();

    // --- per-link limit: the device reports the CAN link's 255 bytes and
    // the client refuses anything larger.
    assert_eq!(caps.max_message, 255);
    assert_eq!(c.max_message(), 255);
    assert!(matches!(
        c.send_raw_body(Identify::REQ_ID, &[0u8; 300]),
        Err(HostError::TooLarge { limit: 255 })
    ));

    sim.stop().unwrap();
}

/// The streamer sends nothing again: a request lost on the bus ends the
/// stream with the device's refusal, one with nothing behind it with the
/// stop that follows.
#[test]
fn streamer_reports_a_lost_segment() {
    for last in [false, true] {
        let (mut c, sim, inj) = setup();
        let caps = c.identify().unwrap().caps;
        let clk = c.clock().clone();
        let mut clock = ClockModel::new(caps.tick_rate_hz, &clk);
        for _ in 0..10 {
            let (t0, tick, t1) = c.clock_sample().unwrap();
            clock.add(t0, tick, t1);
            clk.sleep(Duration::from_millis(5));
        }
        let start = clock.tick_in(Duration::from_millis(60));
        let mut st = Streamer::new(0, &caps, &clock, 0, 0, start);
        let segs = vec![segment_from_poly(0.0, 0.0, 0.0, 400); 40];
        // Frames of the stream's requests: all from the 30th on, for a
        // while, or the last ones.
        let mut n = 0;
        let from = if last { 78 } else { 30 };
        inj.set(Some(Box::new(move |_| {
            n += 1;
            if n >= from && (last || n < from + 4) {
                Fate::Drop
            } else {
                Fate::Pass
            }
        })));
        let t0 = clk.now();
        let r = st.run(&mut c, &segs, 0);
        assert!(clk.elapsed(t0) < Duration::from_secs(5), "{r:?}");
        match (last, &r) {
            (false, Err(HostError::Enqueue(EnqueueError::SequenceGap { .. }))) => {}
            (true, Err(HostError::Fault(_) | HostError::Timeout(_))) => {}
            _ => panic!("last {last}: {r:?}"),
        }
        inj.set(None);
        sim.stop().unwrap();
    }
}

#[test]
fn schema_mismatch_detected_and_dynamic_call() {
    use kiseki_host::dynamic;
    use kiseki_proto::schema_file::SchemaFile;
    let (mut c, sim, _inj) = setup();
    // Dump the schema to a temp dir and resolve it by the device's hash.
    let dir = std::env::temp_dir().join(format!("kiseki-schema-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(SchemaFile::file_name(SCHEMA_HASH)),
        SchemaFile::current().to_json().unwrap(),
    )
    .unwrap();
    let info = c.identify().unwrap();
    let schema = kiseki_host::load_schema(&dir, info.schema_hash).unwrap();
    let v = dynamic::call(&mut c, &schema, "kiseki/identify", &serde_json::Value::Null).unwrap();
    assert_eq!(v["schema_hash"].as_u64(), Some(SCHEMA_HASH));
    let v = dynamic::call(
        &mut c,
        &schema,
        "kiseki/motion/pos",
        &serde_json::json!({"motor": 0}),
    )
    .unwrap();
    println!("dynamic position: {v}");
    assert_eq!(v["Ok"]["position"], 0);
    let v = dynamic::call(
        &mut c,
        &schema,
        "kiseki/motion/pos",
        &serde_json::json!({"motor": 9}),
    )
    .unwrap();
    assert_eq!(v, serde_json::json!({"Err": "NoSuchMotor"}));
    assert!(kiseki_host::load_schema(&dir, 0x1234).is_err());
    std::fs::remove_dir_all(&dir).ok();
    sim.stop().unwrap();
}

/// Regression: a stream longer than 2^31 device ticks (2 GHz tick, so
/// ~1.07 s) with every Credit lost must still be probed (the predicted
/// stream tick used a wrapping i32 difference and went negative).
#[test]
fn long_stream_past_2_pow_31_ticks_with_lost_credits() {
    let (mut c, sim, _inj, dev_inj) = setup_cfg(SimConfig {
        tick_rate_hz: 2_000_000_000,
        motion_tick_ticks: 100_000, // 20 kHz motion tick
        ..SimConfig::default()
    });
    let caps = c.identify().unwrap().caps;
    let clock = sync_clock(&mut c, &caps, 10);
    let credit = short_key(CreditTopic::TOPIC_ID);
    dev_inj.set(Some(Box::new(move |f| {
        if f.data[0] & 0xC0 == 0xC0 && f.data[3] == credit {
            Fate::Drop
        } else {
            Fate::Pass
        }
    })));
    // 110 x 300 motion ticks = 1.65 s = 3.3e9 device ticks > 2^31.
    let mut segs: Vec<WireSegment> = (0..110)
        .map(|_| segment_from_poly(0.0, 0.0, 0.0, 300))
        .collect();
    segs.push(decel_to_rest(0.0, 300));
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        0,
        clock.tick_in(Duration::from_millis(50)),
    );
    let rep = st.run(&mut c, &segs, 0).unwrap();
    assert!(rep.probes > 0);
    assert_eq!(rep.credits, 0);
    assert!(st.mirror.total_ticks() * 100_000 > 1 << 31);
    sim.stop().unwrap();
}

/// Short-key byte a topic/response travels under (1-byte keys).
fn short_key(k: WireKey) -> u8 {
    // The encoded header is [discriminant, key byte, seq].
    let mut buf = [0u8; 8];
    encode(&mut buf, k, 0, &()).unwrap();
    buf[1]
}

#[test]
fn stream_restarts_lost_credit_and_dead_device() {
    let (mut c, sim, _inj, dev_inj) = setup2();
    let caps = c.identify().unwrap().caps;
    let clock = sync_clock(&mut c, &caps, 10);
    let pos = |c: &mut Client<Link>| {
        c.request::<Position>(&GetPosition { motor: 0 })
            .unwrap()
            .unwrap()
            .position
    };

    // Two consecutive streams, both numbered from seq 0 (as ks
    // does): a start on an idle motor resets the sequence.
    for _ in 0..2 {
        let p = pos(&mut c);
        let mut st = Streamer::new(
            0,
            &caps,
            &clock,
            0,
            p,
            clock.tick_in(Duration::from_millis(60)),
        );
        let rep = st.run(&mut c, &plan(20, 3), 0).unwrap();
        assert!(!rep.final_report.moving);
    }
    // Continuing the numbering works as well.
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        21,
        p,
        clock.tick_in(Duration::from_millis(60)),
    );
    st.run(&mut c, &plan(20, 4), 0).unwrap();

    // Every Credit from the device is lost: the streamer notices the lack of
    // progress, probes the position and still finishes (bit-exact).
    let credit = short_key(CreditTopic::TOPIC_ID);
    dev_inj.set(Some(Box::new(move |f| {
        // Credit is a single-frame message: [hdr, mseq, varheader, key, ..].
        if f.data[0] & 0xC0 == 0xC0 && f.data[3] == credit {
            Fate::Drop
        } else {
            Fate::Pass
        }
    })));
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        p,
        clock.tick_in(Duration::from_millis(60)),
    );
    // Default timing: the probe interval derived from the queued motion is
    // short enough that a lost Credit costs a probe, not an underrun.
    let rep = st.run(&mut c, &plan(60, 5), 0).unwrap();
    println!(
        "lost credits: {} probes, {} credits seen",
        rep.probes, rep.credits
    );
    assert_eq!(rep.credits, 0);
    assert!(rep.probes > 0);
    assert_eq!(rep.final_report.position, st.mirror.end_position());

    // The device goes silent mid-stream: a typed timeout, not a hang.
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        p,
        clock.tick_in(Duration::from_millis(60)),
    );
    let mut k = 0;
    dev_inj.set(Some(Box::new(move |_f| {
        k += 1;
        if k > 1 { Fate::Drop } else { Fate::Pass }
    })));
    let clk = c.clock().clone();
    let t0 = clk.now();
    let r = st.run(&mut c, &plan(60, 6), 0);
    assert!(matches!(r, Err(HostError::Timeout(_))), "{r:?}");
    // One request timeout after the probe became due (with the 64-deep
    // simulator queue the whole plan is sent before any probe is due: the
    // probe waits for the time half a queue of segments takes, about
    // 150 ms here).
    assert!(
        clk.elapsed(t0) <= c.timeout + Duration::from_millis(250),
        "{:?}",
        clk.elapsed(t0)
    );
    dev_inj.set(None);
    sim.stop().unwrap();
}

#[test]
fn stream_stopped_stalled_and_long_lead() {
    // Both firmware queue depths (64 as the F103 images, 127 the others).
    for depth in [kiseki_sim::SIM_QUEUE_SHALLOW, kiseki_sim::SIM_QUEUE] {
        stream_stopped_stalled_and_long_lead_at(depth);
    }
}

fn stream_stopped_stalled_and_long_lead_at(depth: usize) {
    let (mut c, sim, _inj, _) = setup_cfg(SimConfig {
        queue_depth: depth,
        ..SimConfig::default()
    });
    let caps = c.identify().unwrap().caps;
    let clock = sync_clock(&mut c, &caps, 10);
    let sim = std::sync::Arc::new(sim);
    let pos = |c: &mut Client<Link>| {
        c.request::<Position>(&GetPosition { motor: 0 })
            .unwrap()
            .unwrap()
            .position
    };
    // A long stream (about two queues: ~230 ms at depth 64) so the hooks
    // (at 100 ms) hit it mid-way, while the host still sends.
    let long = plan(2 * depth - 8, 8);

    // Halted from elsewhere mid-stream: StreamStopped, not a hang.
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        p,
        clock.tick_in(Duration::from_millis(60)),
    );
    let s2 = sim.clone();
    let clk = c.clock().clone();
    let c2 = clk.clone();
    let h = clk
        .spawn("halt", move || {
            c2.sleep(Duration::from_millis(100));
            s2.halt_device();
        })
        .unwrap();
    let r = st.run(&mut c, &long, 0);
    h.join().unwrap();
    match r {
        Err(HostError::StreamStopped { completed, total }) => {
            println!("stream stopped: {completed}/{total}");
            assert!(completed < total);
        }
        other => panic!("expected StreamStopped, got {other:?}"),
    }
    let _ = c.drain_events();

    // Device clock freezes mid-stream: Stalled once the derived timeout runs
    // out (requests are still answered).
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        p,
        clock.tick_in(Duration::from_millis(60)),
    );
    let timing = st.timing(&long);
    let (stall, slack) = (timing.stall, timing.slack);
    let s2 = sim.clone();
    let c2 = clk.clone();
    let h = clk
        .spawn("freeze", move || {
            c2.sleep(Duration::from_millis(100));
            s2.freeze_clock(true);
        })
        .unwrap();
    let t0 = clk.now();
    let r = st.run(&mut c, &long, 0);
    h.join().unwrap();
    assert!(matches!(r, Err(HostError::Stalled { .. })), "{r:?}");
    let took = clk.elapsed(t0);
    println!(
        "depth {depth}: stalled after {took:?} (stall timeout {stall:?}, probe slack {slack:?})"
    );
    // Frozen at 100 ms. The first probe after the freeze is due once the
    // predicted stream passes the next report (half a queue's run time,
    // `4 slack`, plus `slack`); it may still see the clock advanced. The
    // stall is detected at the first probe a timeout after that, probes
    // coming every `slack`: at most 100 ms + 6 slack + stall, plus 10 ms
    // for the pump and the probe's round trip.
    assert!(took >= stall, "{took:?}");
    assert!(
        took <= Duration::from_millis(110) + stall + slack * 6,
        "depth {depth}: {took:?}"
    );
    // Thawing jumps the clock: the queued stream underruns or runs on;
    // either way stop it.
    sim.freeze_clock(false);
    c.halt().unwrap();
    let _ = c.clear_fault();
    let _ = c.drain_events();

    // A start lead (1.5 s real) far above the derived stall timeout is not
    // a stall.
    let p = pos(&mut c);
    let mut st = Streamer::new(
        0,
        &caps,
        &clock,
        0,
        p,
        clock.tick_in(Duration::from_millis(1500)),
    );
    let t = st.timing(&plan(10, 9));
    let (stall, lead) = (t.stall, t.lead);
    assert!(lead > stall * 2, "{lead:?} vs {stall:?}");
    let rep = st.run(&mut c, &plan(10, 9), 0).unwrap();
    assert!(!rep.final_report.moving);

    match std::sync::Arc::try_unwrap(sim) {
        Ok(s) => s.stop().unwrap(),
        Err(_) => panic!("sim handle still shared"),
    }
}

/// The simulated device's cores interleaved (`SimSchedule::Interleaved`):
/// requests land anywhere around M's tick, H's chores and L's transmit
/// work run late by up to 3 motion ticks. A few hundred segments stream
/// bit-exactly with no fault and no rejection, as in the firmware order.
#[test]
fn interleaved_cores_stream_bit_exactly() {
    for seed in [1, 2, 3] {
        let (mut c, sim, _inj, _dev_inj) = setup_cfg(SimConfig {
            schedule: kiseki_sim::SimSchedule::Interleaved { seed, max_lag: 3 },
            ..SimConfig::default()
        });
        let caps = c.identify().unwrap().caps;
        let clock = sync_clock(&mut c, &caps, 10);
        let segs = plan(200, seed);
        let pos0 = c
            .request::<Position>(&GetPosition { motor: 0 })
            .unwrap()
            .unwrap()
            .position;
        let start = clock.tick_in(Duration::from_millis(100));
        let mut st = Streamer::new(0, &caps, &clock, 0, pos0, start);
        let rep = st.run(&mut c, &segs, 50).unwrap();
        assert!(!rep.final_report.moving);
        assert!(
            !c.drain_events()
                .iter()
                .any(|e| matches!(e, kiseki_host::Event::Fault(_))),
            "seed {seed}"
        );
        assert!(rep.max_outstanding <= usize::from(caps.queue_depth));
        assert_eq!(rep.final_report.position, st.mirror.end_position());
        assert_eq!(
            u64::from(rep.final_report.stream_ticks),
            st.mirror.total_ticks()
        );
        assert_eq!(
            sim.outputs().steps[0],
            (st.mirror.end_position() >> FRAC_BITS) as i64,
            "seed {seed}"
        );
        assert!(
            st.mirror.total_ticks() > 1000,
            "a real stream ran: {}",
            st.mirror.total_ticks()
        );
        sim.stop().unwrap();
    }
}
