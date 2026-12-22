// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A machine while the 32-bit tick of a device wraps. The clock answers just
//! after it are shorter, on CAN by a frame: moves, homing and a connection
//! must not notice, with a tick of 10 MHz (the simulator's) or 1 MHz (an
//! RP2040's), on USB or CAN.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::common::*;
use kiseki_config::{Axis, LinkClass, PrinterConfig};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{Machine, State};
use kiseki_sim::SimTx;
use std::time::Duration;

const LIMIT: Duration = Duration::from_micros(350);

/// Seconds since the wrap of device `d`, negative before it.
fn since(sim: &SimPrinter, d: usize, hz: f64) -> f64 {
    f64::from(sim.device(d).device_now() as i32) / hz
}

fn sleep_to(m: &Machine, sim: &SimPrinter, d: usize, hz: f64, t: f64) {
    let s = t - since(sim, d, hz);
    assert!(s > 0.0, "{s}");
    m.clock().sleep(Duration::from_secs_f64(s));
}

/// The estimate of device `d`'s clock now: how far it is off, µs, and its
/// figure.
fn look(m: &Machine, sim: &SimPrinter, d: usize) -> (f64, Duration) {
    m.with_devices(|v, _| {
        let now = m.clock().now();
        let c = &v[d].clock;
        let t = c.extend_near(sim.device(d).device_now(), now) as f64;
        ((c.tick_at_f64(now) - t) / c.rate * 1e6, c.uncertainty(now))
    })
}

/// An RP2040 machine: on USB, or as if its board had CAN at a bit rate.
fn rp2040(can: Option<u32>) -> PrinterConfig {
    let mut cfg = config("../sim/cartesian-skr-pico.kdl");
    if can.is_some() {
        cfg.devices[0].link.kind = LinkClass::Can;
        cfg.devices[0].can_bitrate = can;
    }
    cfg
}

/// A machine with its toolhead board on CAN.
fn toolhead(can: u32) -> PrinterConfig {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    for d in &mut cfg.devices {
        d.can_bitrate = d.can_bitrate.map(|_| can);
    }
    cfg
}

/// Up and homed, device `d` to wrap `s` seconds after its start.
fn up(cfg: &PrinterConfig, can: Option<u32>, d: usize, s: f64) -> (Machine, SimPrinter) {
    let mut so = sim_opts([50.0, 50.0, 20.0]);
    so.tx_can = can.map(SimTx::firmware_can);
    so.tick_wraps_s = vec![None; d];
    so.tick_wraps_s.push(Some(s));
    let (m, sim) = bring_up(cfg, &so);
    m.home(&[]).unwrap();
    m.queue_move([Some(50.0), Some(50.0), Some(20.0)], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    (m, sim)
}

/// Short moves, each to rest, from `from` to `to` seconds after the wrap,
/// then a homing. The clock's figure stays within the limit, and its error
/// moves by no more than the figure from what it was at first (the delays of
/// the two directions differ in the simulator's CAN, which no round trip
/// shows).
fn moves_over(m: &Machine, sim: &SimPrinter, d: usize, hz: f64, from: f64, to: f64, what: &str) {
    sleep_to(m, sim, d, hz, from);
    let first = look(m, sim, d).0;
    let (mut n, mut worst) = (0u32, (Duration::ZERO, 0.0f64));
    while since(sim, d, hz) < to {
        n += 1;
        assert!(n < 1000);
        let at = since(sim, d, hz);
        let x = 50.0 + f64::from(n % 2);
        m.queue_move([Some(x), None, None], None, 50.0)
            .and_then(|_| m.wait_idle())
            .unwrap_or_else(|e| panic!("{what}, a move {at:.2} s after the wrap: {e}"));
        m.clock().sleep(Duration::from_millis(70));
        let (e, u) = look(m, sim, d);
        worst = (worst.0.max(u), worst.1.max((e - first).abs()));
        assert!(
            u <= LIMIT && (e - first).abs() <= u.as_secs_f64() * 1e6,
            "{what}, {at:.2} s after the wrap: {e:.0} us off, at first {first:.0}, figure {u:?}"
        );
    }
    println!("{what}: {n} moves, figure and error up to {worst:?} us");
    m.home(&[Axis::X]).unwrap();
    assert_eq!(m.state(), State::Ready);
}

/// The short answers of an RP2040 come for 2.1 s, longer than a move accepts
/// an old sample: they must count.
#[test]
fn an_rp2040_moves_and_homes_after_the_wrap() {
    for x in [0.2, 1.05, 1.5, 2.0] {
        let (m, sim) = up(&rp2040(None), None, 0, 60.0);
        sleep_to(&m, &sim, 0, 1e6, x);
        m.queue_move([Some(60.0), None, None], None, 100.0).unwrap();
        m.wait_idle().unwrap();
        m.home(&[Axis::X]).unwrap();
        assert_eq!(m.state(), State::Ready, "{x}");
    }
    let (m, sim) = up(&rp2040(None), None, 0, 60.0);
    moves_over(&m, &sim, 0, 1e6, -3.0, 4.0, "RP2040, USB");
}

/// The same tick on a CAN bus.
#[test]
fn a_1_mhz_tick_wraps_on_can() {
    for can in [1_000_000, 500_000, 250_000] {
        let (m, sim) = up(&rp2040(Some(can)), Some(can), 0, 60.0);
        let what = format!("1 MHz, CAN at {can}");
        moves_over(&m, &sim, 0, 1e6, -2.0, 5.0, &what);
        let (m, sim) = up(&rp2040(Some(can)), Some(can), 0, 60.0);
        sleep_to(&m, &sim, 0, 1e6, 1.5);
        m.home(&[Axis::X]).unwrap();
    }
}

/// A toolhead board's tick wraps while the machine moves.
#[test]
fn a_toolhead_on_can_wraps() {
    for can in [500_000, 250_000] {
        let (m, sim) = up(&toolhead(can), Some(can), 1, 60.0);
        let what = format!("10 MHz, CAN at {can}");
        moves_over(&m, &sim, 1, 1e7, -1.0, 4.0, &what);
    }
}

/// One long run of moves over the wrap.
#[test]
fn a_run_goes_on_over_the_wrap() {
    for can in [None, Some(1_000_000), Some(500_000), Some(250_000)] {
        let (m, sim) = up(&rp2040(can), can, 0, 60.0);
        sleep_to(&m, &sim, 0, 1e6, -4.0);
        for i in 0..30 {
            let x = if i % 2 == 0 { 80.0 } else { 50.0 };
            m.queue_move([Some(x), None, None], None, 60.0).unwrap();
        }
        m.wait_idle().unwrap();
        assert!(since(&sim, 0, 1e6) > 4.0);
        assert_eq!(m.state(), State::Ready, "{can:?}");
    }
}

/// A machine that comes up just before the wrap homes and moves.
#[test]
fn a_machine_comes_up_at_the_wrap() {
    for can in [1_000_000, 500_000, 250_000] {
        for wrap in [0.01, 0.06] {
            let mut so = sim_opts([150.0, 150.0, 20.0]);
            so.tx_can = Some(SimTx::firmware_can(can));
            so.tick_wraps_s = vec![None, Some(wrap)];
            let (m, _sim) = bring_up(&toolhead(can), &so);
            m.home(&[])
                .unwrap_or_else(|e| panic!("CAN at {can}, wrap {wrap} s after the start: {e}"));
            for i in 0..5 {
                m.queue_move([Some(100.0 + f64::from(i % 2)), None, None], None, 50.0)
                    .and_then(|_| m.wait_idle())
                    .unwrap_or_else(|e| panic!("CAN at {can}, wrap {wrap}, move {i}: {e}"));
                m.clock().sleep(Duration::from_millis(100));
            }
        }
    }
}
