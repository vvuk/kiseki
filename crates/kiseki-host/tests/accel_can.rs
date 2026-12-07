// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The accelerometer stream on a simulated CAN link, host client to
//! simulated device in virtual time, every frame the device sends watched
//! with its instant (`docs/resonance-measurement-proposal.md` section 13,
//! review findings F1 to F4 of ksk-qrcv):
//!
//! * a restart without taking the old stream's batches yields only the new
//!   stream's (F4);
//! * a silent host with the host-loss timeout off: the stream ends at its
//!   own time limit and the device sends nothing more (F2);
//! * the device refuses a rate its CAN bus cannot carry within 50 %, and
//!   the share measured on the link at every accepted rate, a fast sensor
//!   included, stays within it (F3);
//! * how many stream frames sit ahead of a fault message, measured with the
//!   firmware's transmit queue drained at CAN frame times (F1, delta D1
//!   and D2).
//!
//! The simulated bus has no arbitration or bit timing of its own: shares
//! are frame counts times bits per frame over time, and the transmit
//! queue's CAN drain is `kiseki_sim::SimTx::can_bit_rate`'s model (worst
//! case 135-bit frames, one frame in flight: two frame times per frame;
//! two datagrams held outside the queue, as the firmware's path holds
//! them).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_fw_core::Clock as _;
use kiseki_host::accel::{AccelEnd, AccelStream};
use kiseki_host::{Client, World};
use kiseki_link::can::{CanFrame, Reassembler};
use kiseki_link::canlink::CanLink;
use kiseki_link::mem::Fate;
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{SimAccelSpec, SimConfig, SimHandle, SimTx, spawn_virtual};
use kiseki_time::Clock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Link = CanLink<VirtualCan>;

/// Every frame the device sent, with its instant.
type Sent = Arc<Mutex<Vec<(Instant, CanFrame)>>>;

struct Rig {
    c: Client<Link>,
    sim: SimHandle,
    clock: Clock,
    sent: Sent,
}

fn rig(bit_rate: u32, tx: Option<SimTx>, spec: SimAccelSpec) -> Rig {
    let clock = World::new(21);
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
        tx,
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
/// key, frames, bytes).
fn messages(sent: &Sent) -> Vec<(Instant, WireKey, usize, usize)> {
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
            out.push((t, h.key, frames, n));
        }
    }
    out
}

/// Accelerometer frames sent in `[from, to)`.
fn accel_frames(sent: &Sent, from: Instant, to: Instant) -> usize {
    messages(sent)
        .iter()
        .filter(|m| m.1 == AccelTopic::TOPIC_ID && m.0 >= from && m.0 < to)
        .map(|m| m.2)
        .sum()
}

/// Worst-case bits of the device's frames sent in `[from, to)` (only the
/// stream sends then), each by its length: 47 + 8 n fixed and data bits
/// plus at most one stuff bit per four of the 34 + 8 n stuffed bits after
/// the first (135 for 8 bytes).
fn worst_bits(sent: &Sent, from: Instant, to: Instant) -> u64 {
    sent.lock()
        .unwrap()
        .iter()
        .filter(|(at, _)| *at >= from && *at < to)
        .map(|(_, f)| {
            let n = f.bytes().len() as u64;
            47 + 8 * n + (34 + 8 * n - 1) / 4
        })
        .sum()
}

#[test]
fn a_restart_without_taking_yields_only_the_new_streams_batches() {
    // Review F4 (experiment E2): the old stream's batches still queued in
    // the client when a new stream starts must not reach its assembler.
    let mut r = rig(1_000_000, None, SimAccelSpec::default());
    r.c.configure_accel(&accel_cfg(AccelRate::Hz1600)).unwrap();
    r.c.accel_start(0, 10).unwrap();
    r.clock.sleep(Duration::from_millis(300));
    r.c.pump(Duration::ZERO).unwrap();
    r.c.accel_stop(0).unwrap();
    // Batches of the old stream are queued here, and more may be on the
    // link: none is taken.
    r.clock.sleep(Duration::from_millis(5));
    r.c.pump(Duration::ZERO).unwrap();
    let near = r.sim.clock().now() as u64;
    r.c.accel_start(0, 10).unwrap();
    r.clock.sleep(Duration::from_millis(300));
    r.c.pump(Duration::ZERO).unwrap();
    let got = r.c.take_accel();
    assert!(got.len() > 50, "{}", got.len());
    assert_eq!(got[0].first, 0, "the new stream's first batch comes first");
    let mut s = AccelStream::new(0, near);
    for b in &got {
        s.push(b).unwrap();
    }
    assert!(s.refused().is_empty() && s.gaps().is_empty());
    assert_eq!(s.samples()[0].index, 0);
}

#[test]
fn a_silent_host_with_no_host_loss_timeout_leaves_a_stream_that_ends_at_its_limit() {
    // Review F2: on CAN a crashed host is noticed only by the host-loss
    // timeout, which may be off; the stream's own limit ends it.
    let mut r = rig(1_000_000, None, SimAccelSpec::default());
    assert_eq!(
        r.c.host_timeout(Some(HostTimeout::Off)).unwrap(),
        HostTimeout::Off
    );
    r.c.configure_accel(&accel_cfg(AccelRate::Hz1600)).unwrap();
    let t0 = r.clock.now();
    let near = r.sim.clock().now() as u64;
    r.c.accel_start(0, 3).unwrap();
    // The host goes silent: it sends nothing and reads nothing for 10 s.
    r.clock.sleep(Duration::from_secs(10));
    let msgs = messages(&r.sent);
    let last = msgs
        .iter()
        .filter(|m| m.1 == AccelTopic::TOPIC_ID)
        .map(|m| m.0)
        .max()
        .unwrap();
    let ran = last - t0;
    // The limit in the device's own ticks (its clock is off by up to
    // 200 ppm here), then the next flush (every motion tick).
    assert!(
        ran >= Duration::from_micros(2_999_400) && ran < Duration::from_millis(3010),
        "the last batch {ran:?} after the start"
    );
    // The bus goes quiet: nothing at all from the device after the end.
    let after: Vec<_> = msgs.iter().filter(|m| m.0 > last).collect();
    assert!(after.is_empty(), "{after:?}");
    // The host, back, finds the whole stream and why it ended.
    r.c.pump(Duration::ZERO).unwrap();
    let mut s = AccelStream::new(0, near);
    for b in r.c.take_accel() {
        s.push(&b).unwrap();
    }
    assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::TimeLimit)));
    assert!(s.gaps().is_empty());
    let n = s.samples().len() as f64;
    let want = 3.0 * 1600.0 * 1.007;
    assert!((n / want - 1.0).abs() < 0.01, "{n} samples, about {want}");
    println!("silent host: {n} samples, last batch at {ran:?}");
}

#[test]
fn the_device_holds_the_stream_to_half_its_can_bus() {
    // Review F3: the device's own refusal, and the share measured on the
    // link at every accepted rate (a sensor 10 % fast included, which the
    // bucket holds at the share). Frames leave at once (no drain model):
    // the device's own output is measured.
    for bit_rate in [500_000u32, 1_000_000] {
        let mut r = rig(bit_rate, None, SimAccelSpec::default());
        let e = r.c.configure_accel(&accel_cfg(AccelRate::Hz3200));
        if bit_rate == 500_000 {
            let e = e.unwrap_err().to_string();
            assert!(e.contains("more than 50 %"), "{e}");
        } else {
            e.unwrap();
        }
    }
    for (bit_rate, rate, fast) in [
        (1_000_000u32, AccelRate::Hz3200, 0.0),
        (1_000_000, AccelRate::Hz3200, 0.10),
        (500_000, AccelRate::Hz1600, 0.0),
        (500_000, AccelRate::Hz1600, 0.10),
        (250_000, AccelRate::Hz800, 0.0),
    ] {
        let spec = SimAccelSpec {
            rate_error: fast,
            ..SimAccelSpec::default()
        };
        let mut r = rig(bit_rate, None, spec);
        r.c.host_timeout(Some(HostTimeout::Off)).unwrap();
        r.c.configure_accel(&accel_cfg(rate)).unwrap();
        r.c.accel_start(0, 10).unwrap();
        let t0 = r.clock.now();
        r.clock.sleep(Duration::from_secs(3));
        // A 2 s window after the start's burst.
        let (from, to) = (
            t0 + Duration::from_millis(500),
            t0 + Duration::from_millis(2500),
        );
        let frames = accel_frames(&r.sent, from, to) as f64;
        let share = frames * 125.0 / (2.0 * f64::from(bit_rate));
        let worst = worst_bits(&r.sent, from, to) as f64 / (2.0 * f64::from(bit_rate));
        println!(
            "{bit_rate} bit/s, {} Hz, sensor {:+.0} %: {frames} frames in 2 s, share {:.1} % (worst-case stuffing {:.1} %)",
            rate.hz(),
            fast * 100.0,
            share * 100.0,
            worst * 100.0
        );
        // At most the bucket's average over the window plus its burst of
        // four batches (40 frames).
        let cap = 0.5 + 40.0 * 125.0 / (2.0 * f64::from(bit_rate));
        assert!(share <= cap, "{share} > {cap}");
        r.c.pump(Duration::ZERO).unwrap();
        let _ = r.c.take_accel();
    }
}

/// Stream frames ahead of the fault message, and its delay, with the
/// firmware's transmit queue drained by the CAN path at `bit_rate`.
fn fault_behind_a_stream(bit_rate: u32, rate: AccelRate) -> (usize, Duration) {
    let mut r = rig(
        bit_rate,
        Some(SimTx::firmware_can(bit_rate)),
        SimAccelSpec::default(),
    );
    r.c.host_timeout(Some(HostTimeout::Off)).unwrap();
    r.c.configure_accel(&accel_cfg(rate)).unwrap();
    r.c.accel_start(0, 10).unwrap();
    // Let the queue fill (a stream at the share outruns the one frame in
    // flight path, see section 13).
    r.clock.sleep(Duration::from_millis(500));
    let t = r.clock.now();
    r.sim.inject_tick_overrun();
    r.clock.sleep(Duration::from_millis(200));
    let msgs = messages(&r.sent);
    let fault = msgs
        .iter()
        .find(|m| m.1 == FaultTopic::TOPIC_ID && m.0 >= t)
        .expect("the fault went out");
    let ahead = accel_frames(&r.sent, t, fault.0);
    let after = accel_frames(
        &r.sent,
        fault.0 + Duration::from_nanos(1),
        t + Duration::from_secs(1),
    );
    assert_eq!(after, 0, "the latched fault stopped the stream");
    // What the stream lost meanwhile: the path cannot carry a stream at
    // the share (counted, never silent).
    r.c.pump(Duration::ZERO).unwrap();
    let mut s = AccelStream::new(0, 0);
    for b in r.c.take_accel() {
        let _ = s.push(&b);
    }
    println!(
        "{bit_rate} bit/s, {} Hz: {} samples arrived, {} lost on the device (counted)",
        rate.hz(),
        s.samples().len(),
        s.lost()
    );
    (ahead, fault.0 - t)
}

#[test]
fn a_fault_waits_behind_at_most_three_batches_of_a_stream_on_can() {
    // Review F1 and delta review D1, D2: the bound of section 13.1. A
    // stream's batch goes only into an empty queue (`Outbox::grant_stream`,
    // `STREAM_QUEUED_MAX` 0), so ahead of a fault the queue holds at most
    // one batch and the CAN path the two it holds outside the queue (the one
    // it frames, the one it took next; `kiseki_sim::CAN_PATH_HELD`): 3
    // batches of 10 frames.
    const MAX_FRAMES: usize = 3 * 10;
    for (bit_rate, rate) in [
        (1_000_000u32, AccelRate::Hz3200),
        (500_000, AccelRate::Hz1600),
    ] {
        let (ahead, delay) = fault_behind_a_stream(bit_rate, rate);
        // Each frame two frame times (one in flight, completion polled a
        // frame time later), plus the motion tick that noticed the fault.
        let frame = Duration::from_nanos(
            2 * u64::from(kiseki_sim::CAN_FRAME_BITS_WORST) * 1_000_000_000 / u64::from(bit_rate),
        );
        let bound = frame * MAX_FRAMES as u32 + Duration::from_micros(200);
        println!(
            "{bit_rate} bit/s, {} Hz: {ahead} stream frames ahead of the fault, delay {delay:?} (bound {bound:?})",
            rate.hz()
        );
        assert!(ahead <= MAX_FRAMES, "{ahead} frames ahead");
        assert!(delay <= bound, "{delay:?} > {bound:?}");
    }
}
