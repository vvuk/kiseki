// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss watchdog end to end: host <-> simulated device over the
//! in-memory CAN bus in virtual time, so device seconds pass as fast as the
//! simulation runs and release instants are exact. Only the simulator's
//! outputs are watched while the host is "gone" (any request would count as
//! host traffic).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::segment_from_poly;
use kiseki_host::{Client, World};
use kiseki_link::canlink::CanLink;
use kiseki_link::vlink::{VirtualCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, spawn_virtual};
use std::time::Duration;

const HOST_TX: u32 = 0x100;
const DEV_TX: u32 = 0x101;
const DELAY: Duration = Duration::from_micros(100);

fn setup() -> (Client<CanLink<VirtualCan>>, SimHandle) {
    let clock = World::new(11);
    let (h, d) = can_pair(&clock, 5);
    h.link().delay_handle().set(DELAY);
    d.link().delay_handle().set(DELAY);
    let sim = spawn_virtual(
        CanLink::with_clock(d, DEV_TX, HOST_TX, clock.clone()),
        SimConfig {
            record_host_heard: true,
            ..SimConfig::default()
        },
    );
    let mut c = Client::new(CanLink::with_clock(h, HOST_TX, DEV_TX, clock));
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    (c, sim)
}

/// Start a long constant-velocity stream on motor 0 (never ends by
/// itself); returns when it moves. The last host message went out then.
fn start_long_move(c: &mut Client<CanLink<VirtualCan>>, sim: &SimHandle) {
    let now = c.request::<GetClock>(&()).unwrap().tick;
    let r = c
        .request::<StartStream>(&StreamStart {
            motor: 0,
            seq: 0,
            start: now.wrapping_add(200_000),
            end: false,
            segment: segment_from_poly(0.05, 0.0, 0.0, 1 << 24),
        })
        .unwrap();
    assert!(r.is_ok(), "{r:?}");
    let clk = c.clock().clone();
    let t0 = clk.now();
    while sim.outputs().steps[0] < 50 {
        assert!(clk.elapsed(t0) < Duration::from_secs(1), "never moved");
        clk.sleep(Duration::from_millis(1));
    }
}

/// Steps of motor 0 stop changing for `quiet`.
fn steps_stopped(c: &Client<CanLink<VirtualCan>>, sim: &SimHandle, quiet: Duration) -> bool {
    let a = sim.outputs().steps[0];
    c.clock().sleep(quiet);
    sim.outputs().steps[0] == a
}

/// Wait (polling the outputs every 100 us, never talking to the device)
/// until every motor is released; returns how long that took.
fn time_to_release(c: &Client<CanLink<VirtualCan>>, sim: &SimHandle, max: Duration) -> Duration {
    let clk = c.clock();
    let t0 = clk.now();
    while sim.outputs().enabled.iter().any(|e| *e) {
        assert!(clk.elapsed(t0) < max, "never released");
        clk.sleep(Duration::from_micros(100));
    }
    clk.elapsed(t0)
}

/// `took` (from `from`) against a release `timeout` of device time after
/// `from`: the device clock runs 75 ppm fast, so its timeout ends that much
/// earlier in host time; the watch runs in the host-watch slot of the
/// device's housekeeping rotation, every 8th motion tick (up to 400 us
/// late; was every tick, 50 us, before ksk-2v2n), and the test polls every
/// 100 us.
fn assert_release_at(took: Duration, timeout: Duration) {
    let expect = timeout.mul_f64(1.0 - 75e-6);
    assert!(
        took + Duration::from_micros(51) >= expect && took <= expect + Duration::from_micros(501),
        "released after {took:?}, expected {expect:?}"
    );
}

#[test]
fn silent_host_mid_move_stops_then_releases() {
    let (mut c, sim) = setup();
    assert_eq!(
        c.host_timeout(Some(HostTimeout::Millis(2_000))).unwrap(),
        HostTimeout::Millis(2_000)
    );
    let clk = c.clock().clone();
    start_long_move(&mut c, &sim);
    // The reply of the StartStream request was the last exchange.
    let last = clk.now();
    // Host goes silent. Still moving and enabled well before the timeout.
    clk.sleep(Duration::from_millis(1_000));
    assert!(!steps_stopped(&c, &sim, Duration::from_millis(50)));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    // After the timeout: stopped and released.
    let since = clk.elapsed(last);
    let took = time_to_release(&c, &sim, Duration::from_secs(6));
    println!("released {:?} after the last host message", took + since);
    assert!(steps_stopped(&c, &sim, Duration::from_millis(50)));
    // The host comes back and sees why.
    let ev: Vec<_> = {
        c.pump(Duration::from_millis(10)).unwrap();
        c.drain_events()
    };
    assert!(
        ev.iter().any(|e| matches!(e, kiseki_host::Event::Fault(f)
        if f.code == FaultCode::HostLost && f.severity == Severity::Shutdown && f.detail == 2_000))
    );
    let f = c.clear_fault().unwrap().unwrap();
    assert_eq!(f.code, FaultCode::HostLost);
    let p = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap();
    assert!(!p.moving && !p.enabled);
    // Drivers stay configured: re-enable works without a new setup.
    assert!(c.enable_motor(0, true).unwrap().enabled);
}

#[test]
fn silent_host_idle_releases_after_default() {
    let (mut c, sim) = setup();
    assert_eq!(
        c.host_timeout(None).unwrap(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    // That request was the last host message: it reached the device one
    // link delay before its reply arrived here.
    let took = time_to_release(&c, &sim, Duration::from_secs(10)) + DELAY;
    println!("released {took:?} after the last host message reached the device");
    assert_release_at(
        took,
        Duration::from_millis(u64::from(HOST_TIMEOUT_DEFAULT_MS)),
    );
}

#[test]
fn off_never_releases() {
    // 500 device s: more than one wrap of the u32 tick (10 MHz: 429 s).
    let (mut c, sim) = setup();
    assert_eq!(
        c.host_timeout(Some(HostTimeout::Off)).unwrap(),
        HostTimeout::Off
    );
    let t0 = sim.device_now();
    c.clock().sleep(Duration::from_secs(500));
    assert!(
        sim.outputs().enabled.iter().all(|e| *e),
        "released with off"
    );
    let adv = sim.device_now().wrapping_sub(t0);
    println!("device ticks advanced by {adv} (mod 2^32) in 500 s");
    // 500 s at 10 MHz + 75 ppm, modulo 2^32.
    let expect = ((500.0 * 10e6 * (1.0 + 75e-6)) as u64 % (1u64 << 32)) as u32;
    assert!(adv.abs_diff(expect) <= 1, "{adv} vs {expect}");
    assert_eq!(c.host_timeout(None).unwrap(), HostTimeout::Off);
    assert!(
        c.request::<Position>(&GetPosition { motor: 0 })
            .unwrap()
            .unwrap()
            .enabled
    );
}

#[test]
fn disconnect_stops_motion_at_once_reconnect_keeps_drivers() {
    let (mut c, sim) = setup();
    start_long_move(&mut c, &sim);
    let clk = c.clock().clone();
    // Port closed / DTR dropped: motion stops now, drivers stay on.
    sim.host_disconnect();
    // Handled at the device's next motion tick.
    clk.sleep(Duration::from_micros(60));
    assert!(steps_stopped(&c, &sim, Duration::from_millis(50)));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    // A host reconnects within the timeout.
    clk.sleep(Duration::from_secs(2));
    c.pump(Duration::from_millis(5)).unwrap();
    let ev = c.drain_events();
    assert!(ev.iter().any(|e| matches!(e, kiseki_host::Event::Fault(f)
        if f.code == FaultCode::HostLost && f.severity == Severity::StopMotion && f.detail == 0)));
    let f = c.clear_fault().unwrap().unwrap();
    assert_eq!((f.code, f.detail), (FaultCode::HostLost, 0));
    // The new host keeps talking: nothing is released, ever.
    let t0 = clk.now();
    while clk.elapsed(t0) < Duration::from_secs(15) {
        c.request::<kiseki_proto::HostAliveEp>(&()).unwrap();
        clk.sleep(Duration::from_millis(500));
    }
    assert!(sim.outputs().enabled.iter().all(|e| *e));
}

#[test]
fn disconnect_without_reconnect_releases_after_timeout() {
    let (c, sim) = setup();
    sim.host_disconnect();
    c.clock().sleep(Duration::from_secs(3));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    let took = time_to_release(&c, &sim, Duration::from_secs(10)) + Duration::from_secs(3);
    println!("released {took:?} after the disconnect");
    assert_release_at(
        took,
        Duration::from_millis(u64::from(HOST_TIMEOUT_DEFAULT_MS)),
    );
}

#[test]
fn out_of_range_rejected() {
    let (mut c, _sim) = setup();
    assert!(c.host_timeout(Some(HostTimeout::Millis(500))).is_err());
    assert_eq!(
        c.host_timeout(None).unwrap(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
}

#[test]
fn streamer_keeps_the_device_alive_during_long_segments() {
    use kiseki_host::clock::ClockModel;
    use kiseki_host::motion::{Streamer, decel_to_rest};
    let (mut c, sim) = setup();
    c.host_timeout(Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)))
        .unwrap();
    let caps = c.identify().unwrap().caps;
    let mut m = ClockModel::new(caps.tick_rate_hz, c.clock());
    for _ in 0..20 {
        let (t0, tick, t1) = c.clock_sample().unwrap();
        m.add(t0, tick, t1);
    }
    // One 3 s cruise (3x the timeout) with nothing else to send meanwhile.
    let hz = f64::from(caps.tick_rate_hz) / f64::from(caps.motion_tick_ticks);
    let n = (3.0 * hz) as u32;
    let segs = vec![
        segment_from_poly(0.0, 0.01 / 100.0, 0.0, 100),
        segment_from_poly(0.01, 0.0, 0.0, n),
        decel_to_rest(0.01, 100),
    ];
    // Counting messages so far: the enables, the timeout set (the clock
    // samples above are reads and do not count).
    let from = sim.host_heard_len();
    let pos = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap()
        .position;
    let mut st = Streamer::new(0, &caps, &m, 0, pos, m.tick_in(Duration::from_millis(50)));
    let clk = c.clock().clone();
    let t0 = clk.now();
    st.run(&mut c, &segs, 0).unwrap();
    assert!(clk.elapsed(t0) > Duration::from_secs(3));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    assert_eq!(c.clear_fault().unwrap(), None);
    // Measured on the device: the streamer's own lifeline (nothing else
    // sends a counting message) left it at most 250 ms + the link without
    // one (a literal: a stretched `HOST_ALIVE_INTERVAL` must fail this).
    let (gap, n) = sim.host_heard_max_gap(from).unwrap();
    println!("streamer: {n} restarts, longest gap {gap:?}");
    assert!(gap <= Duration::from_millis(255), "{gap:?}");
}
