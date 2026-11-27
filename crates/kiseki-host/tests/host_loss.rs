// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-loss watchdog end to end: host <-> simulated device over the
//! in-memory CAN bus. The simulator runs faster than real time here
//! (`time_scale` > 1) so device-side seconds pass quickly; only the
//! simulator's outputs are watched while the host is "gone" (any request
//! would count as host traffic).
// Real-time test (see docs/development.md, "Time in tests").
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::Client;
use kiseki_host::motion::segment_from_poly;
use kiseki_link::canlink::CanLink;
use kiseki_link::mem::{MemCan, can_pair};
use kiseki_proto::*;
use kiseki_sim::{SimConfig, SimHandle, spawn};
use std::time::{Duration, Instant};

const HOST_TX: u32 = 0x100;
const DEV_TX: u32 = 0x101;

fn setup(time_scale: f64) -> (Client<CanLink<MemCan>>, SimHandle) {
    let (h, d) = can_pair();
    let sim = spawn(
        CanLink::new(d, DEV_TX, HOST_TX),
        SimConfig {
            time_scale,
            ..SimConfig::default()
        },
    );
    let mut c = Client::new(CanLink::new(h, HOST_TX, DEV_TX));
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    (c, sim)
}

/// Device seconds elapsed since `t0` (the sim clock is real time x scale).
fn dev_secs(t0: Instant, scale: f64) -> f64 {
    t0.elapsed().as_secs_f64() * scale
}

fn wait_real(d: f64) {
    std::thread::sleep(Duration::from_secs_f64(d));
}

/// Start a long constant-velocity stream on motor 0 (never ends by itself).
fn start_long_move(c: &mut Client<CanLink<MemCan>>, sim: &SimHandle) {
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
    let t0 = Instant::now();
    while sim.outputs().steps[0] < 50 {
        assert!(t0.elapsed() < Duration::from_secs(10), "never moved");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Steps of motor 0 stop changing for `quiet` real seconds.
fn steps_stopped(sim: &SimHandle, quiet: f64) -> bool {
    let a = sim.outputs().steps[0];
    wait_real(quiet);
    sim.outputs().steps[0] == a
}

#[test]
fn silent_host_mid_move_stops_then_releases() {
    let scale = 4.0;
    let (mut c, sim) = setup(scale);
    assert_eq!(
        c.host_timeout(Some(HostTimeout::Millis(2_000))).unwrap(),
        HostTimeout::Millis(2_000)
    );
    start_long_move(&mut c, &sim);
    let t0 = Instant::now();
    // Host goes silent. Still moving and enabled well before the timeout.
    wait_real(1.0 / scale);
    assert!(!steps_stopped(&sim, 0.05));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    // After the timeout: stopped and released.
    while sim.outputs().enabled.iter().any(|e| *e) {
        assert!(dev_secs(t0, scale) < 6.0, "never released");
        std::thread::sleep(Duration::from_millis(5));
    }
    let at = dev_secs(t0, scale);
    println!("released {at:.2} device s after the last host message");
    assert!(at > 1.8, "{at}");
    assert!(steps_stopped(&sim, 0.05));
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
    let scale = 10.0;
    let (mut c, sim) = setup(scale);
    assert_eq!(
        c.host_timeout(None).unwrap(),
        HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS)
    );
    let t0 = Instant::now();
    wait_real(3.0 / scale);
    assert!(sim.outputs().enabled.iter().all(|e| *e), "released early");
    while sim.outputs().enabled.iter().any(|e| *e) {
        assert!(dev_secs(t0, scale) < 10.0, "never released");
        std::thread::sleep(Duration::from_millis(5));
    }
    let at = dev_secs(t0, scale);
    println!("released {at:.2} device s after the last host message");
    assert!(at > 4.8, "{at}");
}

#[test]
fn off_never_releases() {
    // 100x: 5 s real = 500 device s, more than one wrap of the u32 tick
    // (10 MHz nominal: 429 s).
    let scale = 100.0;
    let (mut c, sim) = setup(scale);
    assert_eq!(
        c.host_timeout(Some(HostTimeout::Off)).unwrap(),
        HostTimeout::Off
    );
    let t0 = sim.device_now();
    wait_real(5.0);
    assert!(
        sim.outputs().enabled.iter().all(|e| *e),
        "released with off"
    );
    println!(
        "device ticks advanced by {} (mod 2^32) in 500 device s",
        sim.device_now().wrapping_sub(t0)
    );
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
    let scale = 4.0;
    let (mut c, sim) = setup(scale);
    start_long_move(&mut c, &sim);
    // Port closed / DTR dropped: motion stops now, drivers stay on.
    sim.host_disconnect();
    wait_real(0.02);
    assert!(steps_stopped(&sim, 0.05));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    // A host reconnects within the timeout (5 s device = 1.25 s real).
    wait_real(2.0 / scale);
    c.pump(Duration::from_millis(5)).unwrap();
    let ev = c.drain_events();
    assert!(ev.iter().any(|e| matches!(e, kiseki_host::Event::Fault(f)
        if f.code == FaultCode::HostLost && f.severity == Severity::StopMotion && f.detail == 0)));
    let f = c.clear_fault().unwrap().unwrap();
    assert_eq!((f.code, f.detail), (FaultCode::HostLost, 0));
    // The new host keeps talking: nothing is released, ever.
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs_f64(15.0 / scale) {
        c.request::<GetClock>(&()).unwrap();
        wait_real(0.5 / scale);
    }
    assert!(sim.outputs().enabled.iter().all(|e| *e));
}

#[test]
fn disconnect_without_reconnect_releases_after_timeout() {
    let scale = 10.0;
    let (_c, sim) = setup(scale);
    let t0 = Instant::now();
    sim.host_disconnect();
    wait_real(3.0 / scale);
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    while sim.outputs().enabled.iter().any(|e| *e) {
        assert!(dev_secs(t0, scale) < 10.0, "never released");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn out_of_range_rejected() {
    let (mut c, _sim) = setup(1.0);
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
    let (mut c, sim) = setup(1.0);
    c.host_timeout(Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)))
        .unwrap();
    let caps = c.identify().unwrap().caps;
    let mut m = ClockModel::new(caps.tick_rate_hz, &kiseki_host::Clock::real());
    for _ in 0..20 {
        let t0 = Instant::now();
        let s = c.request::<GetClock>(&()).unwrap();
        m.add(t0, s.tick, Instant::now());
    }
    // One 3 s cruise (3x the timeout) with nothing else to send meanwhile.
    let hz = f64::from(caps.tick_rate_hz) / f64::from(caps.motion_tick_ticks);
    let n = (3.0 * hz) as u32;
    let segs = vec![
        segment_from_poly(0.0, 0.01 / 100.0, 0.0, 100),
        segment_from_poly(0.01, 0.0, 0.0, n),
        decel_to_rest(0.01, 100),
    ];
    let pos = c
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap()
        .position;
    let mut st = Streamer::new(0, &caps, &m, 0, pos, m.tick_in(Duration::from_millis(50)));
    let t0 = Instant::now();
    st.run(&mut c, &segs, 0).unwrap();
    assert!(t0.elapsed() > Duration::from_secs(3));
    assert!(sim.outputs().enabled.iter().all(|e| *e));
    assert_eq!(c.clear_fault().unwrap(), None);
}
