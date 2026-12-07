// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The accelerometer stream shares the device's transmit queue with
//! everything else the device sends (delta review D1 of ksk-qrcv,
//! `docs/resonance-measurement-proposal.md` 13.1): on a simulated CAN link
//! whose transmit path drains slower than the stream's share, the device's
//! thermal reports keep their period, a non-latching fault record goes out
//! at once, a latched fault waits behind at most the stream's bounded
//! share of the queue, and every sample the device could not send is
//! counted and reported, none silently.
//!
//! The drain is `kiseki_sim::SimTx::firmware_can`'s model of the
//! firmware's CAN path (one frame in flight, worst-case 135-bit frames:
//! two frame times per frame, and the datagram being framed plus one held
//! outside the queue, as `tx_loop` holds them). "Slower than the share":
//! either the model itself at the share's limit (3200 Hz at 1 Mbit/s,
//! 1600 Hz at 500 kbit/s: about 3700 and 1850 frames/s against 4000 and
//! 2000), or a drain at a lower bit rate than the device's own (other
//! nodes taking part of the bus).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_fw_core::Clock as _;
use kiseki_host::accel::{AccelEnd, AccelStream};
use kiseki_host::clock::ClockModel;
use kiseki_host::motion::{Streamer, decel_to_rest, segment_from_poly};
use kiseki_host::{Client, Event, World};
use kiseki_link::can::{CanFrame, Reassembler};
use kiseki_link::canlink::CanLink;
use kiseki_link::mem::Fate;
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{
    SimAccelSpec, SimChannelSpec, SimConfig, SimHandle, SimThermalSpec, SimTx, spawn_virtual,
};
use kiseki_thermal::plant::PlantParams;
use kiseki_thermal::sensor::{Curve, Divider};
use kiseki_time::Clock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Link = CanLink<VirtualCan>;

/// Every frame the device sent, with its instant.
type Sent = Arc<Mutex<Vec<(Instant, CanFrame)>>>;

/// The device's thermal report period (`docs/thermal.md`: every 16th ADC
/// sample, 250 ms).
const REPORT: Duration = Duration::from_millis(250);

/// The bound this file holds a thermal report gap to while a stream runs:
/// the report period plus 50 ms (the queue ahead of it: at most the
/// stream's one queued batch and the two in the CAN path, 30 frames,
/// 16.2 ms at 500 kbit/s in the drain model, plus the other topics).
const REPORT_GAP_BOUND: Duration = Duration::from_millis(300);

struct Rig {
    c: Client<Link>,
    sim: SimHandle,
    clock: Clock,
    sent: Sent,
}

fn divider() -> Divider {
    Divider {
        curve: Curve::builtin("epcos-b57560g104f").unwrap(),
        pullup: 4700.0,
        series: 0.0,
        bits: 12,
        oversample: 16,
    }
}

fn thermal() -> SimThermalSpec {
    SimThermalSpec {
        plants: vec![PlantParams::hotend()],
        channels: vec![SimChannelSpec {
            divider: divider(),
            plant: Some(0),
        }],
        heaters: vec![Some(0)],
        pwm_outputs: vec![vec![0]],
        noise_codes: 1.0,
        seed: 5,
    }
}

/// Limits for 0..280 °C as the machine computes them.
fn heater_config() -> HeaterConfig {
    let d = divider();
    let r = |t: f64| d.raw(t).round() as u16;
    HeaterConfig {
        heater: 0,
        channel: 0,
        rising: false,
        raw_min: r(285.0 + 40.0),
        raw_max: r(-10.0),
        raw_hot: r(285.0),
        max_duty: u16::MAX,
        pwm_period_ms: 100,
        max_jump: (d.max_slope(0.0, 285.0) * 20.0).round() as u16,
        stuck_reports: 240,
        runaway: RunawayRule {
            min_duty: 58_000,
            window_ms: 30_000,
            min_rise: (d.min_slope(0.0, 285.0) * 2.0).ceil().max(16.0) as u16,
        },
    }
}

/// A CAN device with a hotend and an accelerometer, its transmit queue
/// drained as the firmware's CAN path on a bus of `drain` bit/s.
fn rig(bit_rate: u32, drain: u32, spec: SimAccelSpec) -> Rig {
    let clock = World::new(23);
    let (h, d) = can_pair(&clock, 5);
    for e in [&h, &d] {
        e.link().delay_handle().set(Duration::from_micros(100));
    }
    let sent: Sent = Arc::default();
    let (s2, c2) = (sent.clone(), clock.clone());
    d.injector().set(Some(Box::new(move |f: &CanFrame| {
        s2.lock().unwrap().push((c2.now(), *f));
        Fate::Pass
    })));
    let cfg = SimConfig {
        link: LinkKind::Can,
        link_bit_rate: bit_rate,
        accel: Some(spec),
        tx: Some(SimTx::firmware_can(drain)),
        thermal: thermal(),
        ..SimConfig::default()
    };
    let sim = spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), cfg);
    let c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
    Rig {
        c,
        sim,
        clock,
        sent,
    }
}

fn accel_cfg(rate: AccelRate) -> AccelConfig {
    AccelConfig {
        accel: 0,
        kind: AccelKind::Adxl345,
        rate,
        range: AccelRange::G16,
    }
}

/// The device's messages from its frames: (instant of the first frame,
/// key, frames).
fn messages(sent: &Sent) -> Vec<(Instant, WireKey, usize)> {
    let mut r = Reassembler::default();
    let mut out = Vec::new();
    let mut start: Option<(Instant, usize)> = None;
    for (at, f) in sent.lock().unwrap().iter() {
        if f.bytes().first().is_some_and(|b| b & 0x80 != 0) {
            start = Some((*at, 0));
        }
        if let Some(s) = start.as_mut() {
            s.1 += 1;
        }
        let p = r.push(f);
        if let Some(n) = p.complete {
            let (h, _) = split(&r.message()[..n]).unwrap();
            let (t, frames) = start.take().unwrap();
            out.push((t, h.key, frames));
        }
    }
    out
}

/// What one run measured.
#[derive(Debug)]
struct Share {
    /// Longest gap between two thermal reports leaving the device, before
    /// and during the stream.
    gap_before: Duration,
    gap_during: Duration,
    /// Thermal reports the device sent during the stream.
    reports: usize,
    /// From the instant a heater command's deadline expired to the frame of
    /// the device's `HeaterDeadline` warning record.
    warning_delay: Duration,
    /// Samples the chip gave the device, the host took and found missing
    /// (of those, dropped on the device by its own count).
    pushed: u64,
    taken: u64,
    lost: u64,
    device_dropped: u64,
    /// Accelerometer frames per second sent during the stream.
    frames_per_s: f64,
}

/// Bang-bang around `target` for `secs`, every report answered with a
/// deadline 2 s after it (the machine's hold); returns the faults seen.
fn control(r: &mut Rig, target: f64, secs: f64, take: &mut impl FnMut(&mut Rig)) -> Vec<Fault> {
    let d = divider();
    let t0 = r.clock.now();
    let mut faults = Vec::new();
    let mut on = true;
    while r.clock.elapsed(t0).as_secs_f64() < secs {
        r.c.pump(Duration::from_millis(20)).unwrap();
        for e in r.c.drain_events() {
            if let Event::Fault(f) = e {
                faults.push(f);
            }
        }
        for rep in r.c.take_thermal() {
            let t = d.temperature(f64::from(rep.raw[0]));
            if t > target + 1.0 {
                on = false;
            } else if t < target - 1.0 {
                on = true;
            }
            let until = rep.tick.wrapping_add(2 * 10_000_000);
            r.c.set_heater(0, if on { u16::MAX } else { 0 }, until)
                .unwrap();
        }
        take(r);
    }
    faults
}

/// A stream of `secs` at `rate` on a device whose bus is `bit_rate`,
/// drained at `drain`, with the sensor `fast` above nominal; the hotend
/// held at 60 °C throughout and one heater deadline left to expire in the
/// middle; the stream runs to its time limit.
fn run(bit_rate: u32, drain: u32, rate: AccelRate, fast: f64, secs: u64) -> Share {
    let spec = SimAccelSpec {
        rate_error: fast,
        ..SimAccelSpec::default()
    };
    let mut r = rig(bit_rate, drain, spec);
    r.c.identify().unwrap();
    r.c.host_timeout(Some(HostTimeout::Off)).unwrap();
    r.c.configure_accel(&accel_cfg(rate)).unwrap();
    r.c.configure_heater(&heater_config()).unwrap();
    let mut s = AccelStream::new(0, r.sim.clock().now() as u64);
    let mut take = |r: &mut Rig| {
        for b in r.c.take_accel() {
            let _ = s.push(&b);
        }
    };
    let t_pre = r.clock.now();
    let faults = control(&mut r, 60.0, 2.0, &mut take);
    assert!(faults.is_empty(), "{faults:?}");
    let t0 = r.clock.now();
    r.c.accel_start(0, secs as u16).unwrap();
    let half = secs as f64 / 2.0;
    let mut faults = control(&mut r, 60.0, half, &mut take);
    // A heater command with a short deadline, then silence: the device's
    // deadline turns the heater off and it sends a `HeaterDeadline`
    // warning record (not latched; retried until it goes out).
    let tick = r.sim.clock().now();
    let at = r.clock.now();
    let until = tick.wrapping_add(2_000_000); // 200 ms
    r.c.set_heater(0, 1000, until).unwrap();
    let deadline = at + Duration::from_millis(200);
    r.clock.sleep(Duration::from_millis(600));
    faults.extend(control(&mut r, 60.0, half - 0.6, &mut take));
    let t_end = r.clock.now();
    // Let the stream end and everything drain.
    r.clock.sleep(Duration::from_secs(2));
    r.c.pump(Duration::ZERO).unwrap();
    take(&mut r);
    let msgs = messages(&r.sent);
    let th: Vec<Instant> = msgs
        .iter()
        .filter(|m| m.1 == ThermalTopic::TOPIC_ID)
        .map(|m| m.0)
        .collect();
    let gap = |from: Instant, to: Instant| {
        th.windows(2)
            .filter(|w| w[0] >= from && w[1] <= to)
            .map(|w| w[1] - w[0])
            .max()
            .unwrap_or(Duration::MAX)
    };
    let stream_end = t_end;
    let warning_at = msgs
        .iter()
        .find(|m| m.1 == FaultTopic::TOPIC_ID && m.0 >= deadline)
        .map(|m| m.0)
        .expect("the HeaterDeadline record went out");
    let accel_frames = |from: Instant, to: Instant| -> usize {
        msgs.iter()
            .filter(|m| m.1 == AccelTopic::TOPIC_ID && m.0 >= from && m.0 < to)
            .map(|m| m.2)
            .sum()
    };
    let win = (t0 + Duration::from_secs(1), stream_end);
    let frames_per_s = accel_frames(win.0, win.1) as f64 / (win.1 - win.0).as_secs_f64();
    let pushed = r.sim.accel().unwrap().lock().unwrap().pushed().len() as u64;
    let device_dropped = s.gaps().iter().map(|g| g.device_dropped).sum();
    assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::TimeLimit)));
    // Non-latching only (the deadline's warning).
    assert!(
        faults.iter().all(|f| f.severity == Severity::Warning),
        "{faults:?}"
    );
    Share {
        gap_before: gap(t_pre, t0),
        gap_during: gap(t0, stream_end),
        reports: th.iter().filter(|&&t| t >= t0 && t < stream_end).count(),
        warning_delay: warning_at - deadline,
        pushed,
        taken: s.samples().len() as u64,
        lost: s.lost(),
        device_dropped,
        frames_per_s,
    }
}

/// (device bit rate, drain bit rate, rate) with the drain slower than the
/// stream's share.
const SLOW: [(u32, u32, AccelRate); 3] = [
    (1_000_000, 1_000_000, AccelRate::Hz3200),
    (1_000_000, 500_000, AccelRate::Hz1600),
    (500_000, 500_000, AccelRate::Hz1600),
];

#[test]
fn thermal_reports_and_fault_records_keep_their_time_behind_a_stream_on_a_slow_can_link() {
    // Before the fix (delta review D1; with the simulator's CAN path
    // holding two datagrams as the firmware's does): gaps of 8.7 s
    // (3200 Hz, 1 Mbit/s) and 61 s (1600 Hz, 500 kbit/s) between reports,
    // 35 and 5 reports in the 120 s, the warning 25 and 44 ms late.
    for (bit_rate, drain, rate) in SLOW {
        for fast in [0.0, 0.10] {
            let m = run(bit_rate, drain, rate, fast, 120);
            println!(
                "{bit_rate} bit/s drained at {drain}, {} Hz, sensor {:+.0} %: {m:?}",
                rate.hz(),
                fast * 100.0
            );
            assert!(m.gap_before <= REPORT + Duration::from_millis(5), "{m:?}");
            assert!(m.gap_during <= REPORT_GAP_BOUND, "{m:?}");
            // 480 reports in 120 s.
            assert!(m.reports >= 470, "{m:?}");
            // The queue ahead of the record: what the report's bound allows.
            assert!(m.warning_delay <= REPORT_GAP_BOUND - REPORT, "{m:?}");
            // Every sample the chip gave the device is either taken or in a
            // gap, and every gap is the device's own drop (the link loses
            // nothing): counted, none silently.
            assert_eq!(m.taken + m.lost, m.pushed, "{m:?}");
            assert_eq!(m.lost, m.device_dropped, "{m:?}");
            // The bound costs the stream no throughput: it still fills the
            // CAN path (two frame times per 135-bit frame) but for the
            // other topics' frames.
            let path = f64::from(drain) / (2.0 * f64::from(kiseki_sim::CAN_FRAME_BITS_WORST));
            assert!(m.frames_per_s >= 0.98 * path, "{m:?}");
        }
    }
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

/// `n` cubic segments of 20..60 motion ticks with continuous-ish velocity,
/// ending at rest (as `e2e.rs`).
fn plan(n: usize, seed: u64) -> Vec<WireSegment> {
    let mut r = Lcg(seed);
    let mut v = 0.0f64;
    let mut out = Vec::new();
    for _ in 0..n {
        let dur = 20 + (r.f() * 40.0) as u32;
        let target = (r.f() - 0.5) * 1.6;
        let t = f64::from(dur);
        let a = 6.0 * (target - v) / (t * t) * t / 3.0 * 0.5;
        let j = -2.0 * a / t;
        out.push(segment_from_poly(v, a, j, dur));
        v += a * t + j * t * t / 2.0;
    }
    out.push(decel_to_rest(v, 40));
    out
}

#[test]
fn credits_for_a_motor_on_the_streaming_device_are_not_starved() {
    // A motor queue on the device streamed while the accelerometer stream
    // outruns the CAN path: its Credits find their slots, so the host's
    // streamer neither probes (a Credit later than its slack) nor lets the
    // queue underrun (the device would latch a fault and the run fail).
    for (bit_rate, drain, rate) in SLOW {
        let spec = SimAccelSpec {
            rate_error: 0.10,
            ..SimAccelSpec::default()
        };
        let mut r = rig(bit_rate, drain, spec);
        let caps = r.c.identify().unwrap().caps;
        r.c.host_timeout(Some(HostTimeout::Off)).unwrap();
        kiseki_host::tmc2209::setup_all(&mut r.c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
            .unwrap();
        assert!(r.c.enable_motor(0, true).unwrap().enabled);
        // The clock model from before the stream (replies wait behind the
        // stream's batches once it runs, 13.1).
        let clk = r.c.clock().clone();
        let mut clock = ClockModel::new(caps.tick_rate_hz, &clk);
        for _ in 0..40 {
            let (t0, tick, t1) = r.c.clock_sample().unwrap();
            clock.add(t0, tick, t1);
            clk.sleep(Duration::from_millis(5));
        }
        r.c.configure_accel(&accel_cfg(rate)).unwrap();
        r.c.accel_start(0, 30).unwrap();
        r.clock.sleep(Duration::from_secs(1));
        let pos0 =
            r.c.request::<Position>(&GetPosition { motor: 0 })
                .unwrap()
                .unwrap()
                .position;
        // About 3 s of motion at the simulator's 20 kHz motion tick.
        let segs = plan(1500, 7);
        let start = clock.tick_in(Duration::from_millis(100));
        let t = r.clock.now();
        let mut st = Streamer::new(0, &caps, &clock, 0, pos0, start);
        let rep = st.run(&mut r.c, &segs, 0).unwrap();
        let msgs = messages(&r.sent);
        let cr: Vec<Instant> = msgs
            .iter()
            .filter(|m| m.1 == CreditTopic::TOPIC_ID && m.0 >= t)
            .map(|m| m.0)
            .collect();
        let gap = cr.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        let accel = msgs
            .iter()
            .filter(|m| m.1 == AccelTopic::TOPIC_ID && m.0 >= t && m.0 < r.clock.now())
            .count();
        println!(
            "{bit_rate} bit/s drained at {drain}, {} Hz: {} segments, {} credits, {} probes, longest gap between Credits {gap:?}, {accel} batches meanwhile",
            rate.hz(),
            rep.sent,
            rep.credits,
            rep.probes
        );
        assert_eq!(rep.sent, segs.len());
        assert_eq!(
            rep.probes, 0,
            "a Credit came later than the streamer's slack"
        );
        assert!(accel > 300, "the stream ran: {accel}");
        r.c.accel_stop(0).unwrap();
    }
}
