// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A hotend on the device that streams its accelerometer, over a CAN link
//! that drains slower than the stream's share (delta review D1 of
//! ksk-qrcv, `docs/resonance-measurement-proposal.md` 13.1): the CoreXY
//! with the EBB36 toolhead (`configs/sim/corexy-accel-ebb36.kdl`), the
//! toolhead's transmit queue drained as the firmware's CAN path
//! (`kiseki_sim::SimTx::firmware_can`), the sensor 10 % fast.
//!
//! * The host holds the hotend at 200 °C through a whole 120 s stream,
//!   its readings never more than [`READING_GAP`] apart; every sample is
//!   taken or counted lost. At the rate that fits the link, extruder moves
//!   (motors on the streaming device) run through it without an underrun
//!   (where the stream outruns the link, `kiseki-host/tests/accel_can_share.rs`
//!   shows the motor queue's Credits are not starved; the machine's queue
//!   refuses moves then, its clock model of the device being too poor,
//!   13.1).
//! * The host's and the device's supervision of that hotend react to a
//!   fault injected during a stream by the same rule as without one, at
//!   most [`STREAM_DELAY`] later.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_host::accel::{AccelEnd, AccelStream};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{Machine, State, TempWait};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate, AccelStatus};
use kiseki_sim::{ChannelFault, SimAccelSpec, SimTx};
use std::time::Duration;

/// The thermal report period (250 ms) plus the bound
/// `kiseki-host/tests/accel_can_share.rs` holds a report's delay to behind
/// a stream (50 ms), plus this test's 50 ms polling step.
const READING_GAP: Duration = Duration::from_millis(350);

/// The extra delay a stream may add to a supervision rule's reaction: the
/// reports' 50 ms bound.
const STREAM_DELAY: Duration = Duration::from_millis(50);

struct Rig {
    m: Machine,
    sim: SimPrinter,
    /// The toolhead device (accelerometer and hotend).
    dev: usize,
    rate: AccelRate,
}

/// `bit_rate`: the toolhead's CAN bus; `drain`: the bit rate its transmit
/// path is drained at.
fn rig(bit_rate: u32, drain: u32, rate: AccelRate) -> Rig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    let dev = cfg.accelerometers[0].device;
    cfg.devices[dev].can_bitrate = Some(bit_rate);
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.accel_spec = Some(SimAccelSpec {
        rate_error: 0.10,
        ..SimAccelSpec::default()
    });
    so.tx_can = Some(SimTx::firmware_can(drain));
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    assert_eq!(
        cfg.heaters
            .iter()
            .find(|h| h.name == "hotend")
            .unwrap()
            .output
            .device,
        dev
    );
    Rig { m, sim, dev, rate }
}

impl Rig {
    fn clock(&self) -> kiseki_time::Clock {
        self.sim.clock().clone()
    }

    fn heat(&self, target: f64) {
        self.m.set_temperature("hotend", target).unwrap();
        self.m
            .wait_temperature("hotend", TempWait::for_heater(false))
            .unwrap();
    }

    /// Configure and start a stream of `secs`; a fresh assembler for it.
    fn start(&self, secs: u16) -> AccelStream {
        let (dev, rate) = (self.dev, self.rate);
        let now = self.clock().now();
        self.m.with_devices(|d, _| {
            let dv = &mut d[dev];
            dv.client
                .configure_accel(&AccelConfig {
                    accel: 0,
                    kind: AccelKind::Adxl345,
                    rate,
                    range: AccelRange::G16,
                })
                .unwrap();
            let near = dv.clock.tick_at(now);
            let id = dv.client.accel_start(0, secs).unwrap();
            AccelStream::new(0, near).with_stream(id)
        })
    }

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

    fn hotend(&self) -> kiseki_machine::HeaterStatus {
        self.m
            .temperatures()
            .into_iter()
            .find(|h| h.name == "hotend")
            .unwrap()
    }

    fn faulted(&self) -> Option<String> {
        match self.m.state() {
            State::Faulted(r) => Some(r),
            _ => None,
        }
    }
}

/// What a held stream measured.
#[derive(Debug)]
struct Held {
    min: f64,
    max: f64,
    reading_gap: Duration,
    readings: u64,
    extruded: f64,
    taken: u64,
    lost: u64,
    device_dropped: u64,
    pushed: u64,
}

fn hold_through_a_stream(bit_rate: u32, drain: u32, rate: AccelRate, extrude: bool) -> Held {
    let r = rig(bit_rate, drain, rate);
    let clock = r.clock();
    r.heat(200.0);
    clock.sleep(Duration::from_secs(5));
    let mut s = r.start(120);
    let t0 = clock.now();
    let (mut min, mut max) = (f64::MAX, f64::MIN);
    let samples = |r: &Rig| r.hotend().hold.map_or(0, |h| h.samples);
    let first = samples(&r);
    let (mut last_n, mut last_at, mut gap) = (first, clock.now(), Duration::ZERO);
    let mut e = 0.0;
    let mut next_move = t0 + Duration::from_secs(2);
    while clock.elapsed(t0) < Duration::from_secs(121) {
        clock.sleep(Duration::from_millis(50));
        r.take(&mut s);
        let h = r.hotend();
        let n = h.hold.map_or(0, |h| h.samples);
        let now = clock.now();
        if n != last_n {
            gap = gap.max(now - last_at);
            last_n = n;
            last_at = now;
        }
        let t = h.temp.unwrap();
        min = min.min(t);
        max = max.max(t);
        assert_eq!(r.faulted(), None, "after {:?}", clock.elapsed(t0));
        // Extruder moves on the streaming device every 10 s: 10 mm at
        // 5 mm/s (2 s of streamed segments, Credits from the toolhead).
        if extrude && now >= next_move && clock.elapsed(t0) < Duration::from_secs(110) {
            e += 10.0;
            r.m.queue_move([None, None, None], Some(e), 5.0).unwrap();
            next_move += Duration::from_secs(10);
        }
    }
    r.m.wait_idle().unwrap();
    gap = gap.max(clock.now() - last_at);
    r.take(&mut s);
    assert_eq!(s.ended(), Some(AccelEnd::Device(AccelStatus::TimeLimit)));
    assert_eq!(r.faulted(), None);
    let pushed = r.sim.accel().unwrap().lock().unwrap().pushed().len() as u64;
    Held {
        min,
        max,
        reading_gap: gap,
        readings: samples(&r) - first,
        extruded: e,
        taken: s.samples().len() as u64,
        lost: s.lost(),
        device_dropped: s.gaps().iter().map(|g| g.device_dropped).sum(),
        pushed,
    }
}

/// The stream outruns the toolhead's CAN path, the sensor 10 % fast:
/// 3200 Hz on 1 Mbit/s and 1600 Hz on 500 kbit/s drained by the firmware's
/// path (about 3700 and 1850 frames/s against 4000 and 2000), and 1600 Hz
/// on a 1 Mbit/s bus of which the toolhead gets 500 kbit/s (others'
/// traffic). No moves: while the stream fills its link, every reply waits
/// behind up to three batches, the host's clock model of the device
/// exceeds its limit and the queue refuses any move, on any board (13.1).
/// On the slow list.
#[test]
fn the_hotend_holds_through_a_120_s_stream_that_outruns_the_can_path() {
    for (bit_rate, drain, rate) in [
        (1_000_000, 1_000_000, AccelRate::Hz3200),
        (500_000, 500_000, AccelRate::Hz1600),
        (1_000_000, 500_000, AccelRate::Hz1600),
    ] {
        let h = hold_through_a_stream(bit_rate, drain, rate, false);
        println!(
            "{} Hz, {bit_rate} bit/s drained at {drain}: {h:?}",
            rate.hz()
        );
        check(&h);
        assert!(h.lost > 0, "the path cannot carry it: {h:?}");
    }
}

/// 1600 Hz on 1 Mbit/s, the CAN rate known to fit (13.1): the hotend held
/// and 110 mm extruded on the toolhead's own motor through the 120 s
/// stream, the sensor 10 % fast, no sample lost.
#[test]
fn extruder_moves_on_the_streaming_toolhead_run_through_a_stream_that_fits() {
    let h = hold_through_a_stream(1_000_000, 1_000_000, AccelRate::Hz1600, true);
    println!("1600 Hz, 1 Mbit/s, extruding: {h:?}");
    check(&h);
    assert!(h.extruded >= 100.0, "{h:?}");
    assert_eq!(h.lost, 0, "{h:?}");
}

fn check(h: &Held) {
    assert!(h.min > 196.0 && h.max < 204.0, "{h:?}");
    assert!(h.reading_gap <= READING_GAP, "{h:?}");
    // About 480 reports in 120 s.
    assert!(h.readings >= 470, "{h:?}");
    assert_eq!(h.taken + h.lost, h.pushed, "{h:?}");
    assert_eq!(h.lost, h.device_dropped, "{h:?}");
}

/// Heat to 200 °C, start a 60 s stream at 3200 Hz on 1 Mbit/s if
/// `stream`, inject `f` 2 s later; the time to the machine fault and its
/// reason, with the heater off afterwards.
fn inject(stream: bool, f: impl Fn(&mut kiseki_sim::SimThermal)) -> (Duration, String) {
    let r = rig(1_000_000, 1_000_000, AccelRate::Hz3200);
    let clock = r.clock();
    r.heat(200.0);
    let mut s = stream.then(|| r.start(60));
    clock.sleep(Duration::from_secs(2));
    if let Some(s) = &mut s {
        r.take(s);
        assert!(!s.samples().is_empty() && s.ended().is_none());
    }
    f(&mut r.sim.device(r.dev).thermal().lock().unwrap());
    let t0 = clock.now();
    let why = loop {
        if let Some(w) = r.faulted() {
            break w;
        }
        assert!(
            clock.elapsed(t0) < Duration::from_secs(120),
            "no fault within 120 s"
        );
        clock.sleep(Duration::from_millis(10));
    };
    let dt = clock.elapsed(t0);
    clock.sleep(Duration::from_millis(2100));
    let th = r.sim.device(r.dev).thermal();
    assert!(!th.lock().unwrap().heater_on[0], "heater still driven");
    (dt, why)
}

/// Each fault is injected on the same rig without and with a stream: the
/// rule that catches it is the same one (by its reason), and the stream
/// adds at most [`STREAM_DELAY`] to its reaction. The generic bounds of
/// `thermal.rs::fault_injection_ends_with_heaters_off` would not do: a
/// stream that starved the reports stays inside them (review N1 of
/// ksk-dq4h). On the slow list.
#[test]
fn supervision_of_the_streaming_toolheads_hotend_reacts_in_its_normal_time() {
    type Fault = fn(&mut kiseki_sim::SimThermal);
    let sensor: &[&str] = &["SensorRange", "SensorJump"];
    let falling: &[&str] = &["while the heater ran at full power"];
    let cases: [(&str, Fault, &[&str]); 5] = [
        (
            "sensor open",
            |t| t.channel_fault[0] = Some(ChannelFault::Open),
            sensor,
        ),
        (
            "sensor short",
            |t| t.channel_fault[0] = Some(ChannelFault::Short),
            sensor,
        ),
        ("sensor detached", |t| t.plants[0].detached = true, falling),
        ("heater disconnected", |t| t.disconnected[0] = true, falling),
        ("heater stuck on", |t| t.stuck_on[0] = true, &["stuck on"]),
    ];
    for (name, f, expected) in cases {
        let (base, base_why) = inject(false, f);
        let (dt, why) = inject(true, f);
        println!("{name}: {base:?} without a stream, {dt:?} with: {why}");
        for w in [&base_why, &why] {
            assert!(expected.iter().any(|e| w.contains(e)), "{name}: {w}");
        }
        assert!(
            dt <= base + STREAM_DELAY,
            "{name}: {dt:?} with a stream, {base:?} without: {why}"
        );
    }
}

/// Report loss: the toolhead goes silent during a stream; its heater
/// command deadline turns the hotend off (2 s after the last report the
/// host answered, `docs/thermal.md`: within 2.25 s), as without a stream.
#[test]
fn a_silent_streaming_toolhead_turns_its_hotend_off_by_its_deadline() {
    let r = rig(1_000_000, 1_000_000, AccelRate::Hz3200);
    let clock = r.clock();
    r.heat(200.0);
    let mut s = r.start(60);
    clock.sleep(Duration::from_secs(2));
    r.take(&mut s);
    let th = r.sim.device(r.dev).thermal();
    // The hotend is being driven (its hold duty switches the output on in
    // every PWM period).
    let mut on_before = 0;
    for _ in 0..200 {
        on_before += usize::from(th.lock().unwrap().heater_on[0]);
        clock.sleep(Duration::from_millis(5));
    }
    assert!(on_before > 0, "the hotend was never on before");
    r.sim.device(r.dev).mute(true);
    let t0 = clock.now();
    let (mut last_on, mut on_after) = (None, 0);
    while clock.elapsed(t0) < Duration::from_secs(4) {
        if th.lock().unwrap().heater_on[0] {
            last_on = Some(clock.now() - t0);
            on_after += 1;
        }
        clock.sleep(Duration::from_millis(5));
    }
    println!(
        "silent toolhead during a stream: on in {on_before} of 200 polls before, {on_after} after, last on {last_on:?} after"
    );
    let off = last_on.unwrap_or_default();
    assert!(off <= Duration::from_millis(2250) + STREAM_DELAY, "{off:?}");
}
