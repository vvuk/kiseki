// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end: host <-> simulated device over the Bullet CAN framing on the
//! in-memory CAN bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_host::motion::{Streamer, segment_from_poly, wait_fault};
use bullet_host::{Client, HostError, clock::ClockModel};
use bullet_link::can::frames_for;
use bullet_link::canlink::CanLink;
use bullet_link::mem::{Fate, InjectorHandle, MemCan, can_pair};
use bullet_motion_eval::FRAC_BITS;
use bullet_proto::*;
use bullet_sim::{SimConfig, SimHandle, spawn};

/// Simulated time runs at a quarter of real time: every real-time margin
/// (queue buffer, start lead, request timeouts relative to motion) is 4x
/// wider than the device-time numbers suggest.
const TIME_SCALE: f64 = 0.25;
use std::time::{Duration, Instant};

const HOST_TX: u32 = 0x100;
const DEV_TX: u32 = 0x101;

fn setup() -> (Client<CanLink<MemCan>>, SimHandle, InjectorHandle) {
    let (h, d) = can_pair();
    let inj = h.injector();
    let sim = spawn(
        CanLink::new(d, DEV_TX, HOST_TX),
        SimConfig {
            time_scale: TIME_SCALE,
            ..SimConfig::default()
        },
    );
    let c = Client::new(CanLink::new(h, HOST_TX, DEV_TX));
    (c, sim, inj)
}

fn sync_clock(c: &mut Client<CanLink<MemCan>>, caps: &Capabilities, n: usize) -> ClockModel {
    let mut m = ClockModel::new(caps.tick_rate_hz);
    for _ in 0..n {
        let t0 = Instant::now();
        let s = c.request::<GetClock>(&()).unwrap();
        m.add(t0, s.tick, Instant::now());
        std::thread::sleep(Duration::from_millis(5));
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
    let mut r = Lcg(seed);
    let mut v = 0.0f64; // microsteps per motion tick
    let mut out = Vec::new();
    for _ in 0..n {
        let dur = 20 + (r.f() * 40.0) as u32;
        let target = (r.f() - 0.5) * 1.6; // +-0.8 microsteps/tick
        let t = f64::from(dur);
        // Cubic velocity blend from v to target: a and j chosen to end at target
        // with zero end acceleration (approximately; rounding is fine).
        let dv = target - v;
        let a = 6.0 * dv / (t * t) * t / 3.0 * 0.5;
        let j = -2.0 * a / t;
        out.push(segment_from_poly(v, a, j, dur));
        v += a * t + j * t * t / 2.0;
    }
    // Come to an exact stop: a zero-velocity dwell (d1 = 0 at end).
    out.push(WireSegment {
        duration: 10,
        d1: 0,
        d2: 0,
        d3: 0,
    });
    out
}

#[test]
fn end_to_end() {
    let (mut c, sim, inj) = setup();

    // --- identify
    let info = c.identify().unwrap();
    assert_eq!(info.schema_hash, SCHEMA_HASH);
    let caps = info.caps;
    assert_eq!(caps.tier, Tier::Motion);

    // --- clock sync
    let clock = sync_clock(&mut c, &caps, 40);
    let t0 = Instant::now();
    let s = c.request::<GetClock>(&()).unwrap();
    let pred = clock.tick_at(t0 + (Instant::now() - t0) / 2) as u32;
    let err_ticks = tick_diff(s.tick, pred);
    println!(
        "clock: est rate {:.1} Hz ({:+.1} ppm vs nominal; sim: +75 ppm drift, time scale 0.25), prediction error {} ticks ({:.1} us), fit residual {:.0} ticks",
        clock.rate,
        clock.ppm(),
        err_ticks,
        f64::from(err_ticks) / f64::from(caps.tick_rate_hz) * 1e6,
        clock.max_residual()
    );
    let true_rate = f64::from(caps.tick_rate_hz) * (1.0 + 75e-6) * TIME_SCALE;
    let rate_err_ppm = (clock.rate / true_rate - 1.0) * 1e6;
    println!("clock: rate error vs true simulated rate {rate_err_ppm:+.1} ppm");
    // Sanity bound only: over a ~200 ms sync window, scheduler jitter on a
    // loaded machine dominates; the printed value shows actual accuracy.
    assert!(
        rate_err_ppm.abs() < 20_000.0,
        "rate estimate off by {rate_err_ppm} ppm"
    );
    // 10 ms of real time worth of ticks: generous on a loaded machine.
    assert!(
        f64::from(err_ticks.unsigned_abs()) < true_rate / 100.0,
        "clock prediction off by >10ms real time"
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
    let mut st = Streamer::new(0, &caps, 0, pos0, start);
    let rep = st.run(&mut c, &segs, 50).unwrap();
    println!(
        "stream: {} segments, {} motion ticks, max outstanding {} (depth {}), {} bit-exact checks, {} credit wake-ups ({:.3}/segment), final pos {} ({} microsteps)",
        rep.sent,
        st.mirror.total_ticks(),
        rep.max_outstanding,
        caps.queue_depth,
        rep.checks,
        rep.credits,
        rep.credits as f64 / rep.sent as f64,
        rep.final_report.position,
        rep.final_report.position >> FRAC_BITS
    );
    // Credit is a wake-up, not a per-segment message: at most one per
    // depth/2 completions plus the stream-end report.
    assert!(
        rep.credits <= rep.sent / (usize::from(caps.queue_depth) / 2) + 2,
        "{} credits for {} segments",
        rep.credits,
        rep.sent
    );
    // A terminated stream ends cleanly: no fault, motor idle.
    assert!(!rep.final_report.moving);
    assert!(
        !c.drain_events()
            .iter()
            .any(|e| matches!(e, bullet_host::Event::Fault(_)))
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
            Enqueue::REQ_KEY,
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
        ack_frames += frames_for(encode(&mut buf, Enqueue::RESP_KEY, i as u8, &ack).unwrap());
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
        "segment no longer fits 3 frames"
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
    let f = wait_fault(&mut c, Duration::from_millis(200)).unwrap();
    println!("sequence-gap fault: {f:?}");
    assert_eq!(f.code, FaultCode::SequenceGap);
    assert!(c.clear_fault().unwrap().is_some());
    let _ = c.drain_events();

    // --- a dropped CAN frame inside an Enqueue: message lost at the framing
    // layer, then caught as a sequence gap by the next segment. The first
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
    let lost = c.wait_raw(Enqueue::RESP_KEY, seq, "lost enqueue");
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
    let f = wait_fault(&mut c, Duration::from_millis(200)).unwrap();
    assert_eq!(f.code, FaultCode::SequenceGap);
    assert!(c.clear_fault().unwrap().is_some());

    // --- per-link limit: the device reports the CAN link's 255 bytes and
    // the client refuses anything larger.
    assert_eq!(caps.max_message, 255);
    assert_eq!(c.max_message(), 255);
    assert!(matches!(
        c.send_raw_body(Identify::REQ_KEY, &[0u8; 300]),
        Err(HostError::TooLarge { limit: 255 })
    ));

    sim.stop().unwrap();
}

#[test]
fn schema_mismatch_detected_and_dynamic_call() {
    use bullet_host::dynamic;
    use bullet_proto::schema_file::SchemaFile;
    let (mut c, sim, _inj) = setup();
    // Dump the schema to a temp dir and resolve it by the device's hash.
    let dir = std::env::temp_dir().join(format!("bullet-schema-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(SchemaFile::file_name(SCHEMA_HASH)),
        SchemaFile::current().to_json().unwrap(),
    )
    .unwrap();
    let info = c.identify().unwrap();
    let schema = bullet_host::load_schema(&dir, info.schema_hash).unwrap();
    let v = dynamic::call(&mut c, &schema, "bullet/identify", &serde_json::Value::Null).unwrap();
    assert_eq!(v["schema_hash"].as_u64(), Some(SCHEMA_HASH));
    let v = dynamic::call(
        &mut c,
        &schema,
        "bullet/motion/pos",
        &serde_json::json!({"motor": 0}),
    )
    .unwrap();
    println!("dynamic position: {v}");
    assert_eq!(v["Ok"]["position"], 0);
    let v = dynamic::call(
        &mut c,
        &schema,
        "bullet/motion/pos",
        &serde_json::json!({"motor": 9}),
    )
    .unwrap();
    assert_eq!(v, serde_json::json!({"Err": "NoSuchMotor"}));
    assert!(bullet_host::load_schema(&dir, 0x1234).is_err());
    std::fs::remove_dir_all(&dir).ok();
    sim.stop().unwrap();
}
