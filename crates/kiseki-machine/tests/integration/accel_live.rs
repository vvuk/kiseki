// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Live accelerometer streams with moves: the time given for every sample
//! against the simulated chip's own, over the chip's rate errors, rates and
//! links, with FIFO overflows and lost batches; and what is refused.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::LinkClass;
use kiseki_machine::accel_live::{AccelLive, LiveSample};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{AccelRecordRequest, Machine, MachineOptions, State};
use kiseki_sim::{RequestFate, SimAccelSpec, SimTx};
use std::time::{Duration, Instant};

fn ms(d: u64) -> Duration {
    Duration::from_millis(d)
}

fn rig(rate_error: f64, can: Option<u32>) -> (Machine, SimPrinter) {
    rig_with(rate_error, can, 0.0, None)
}

/// With `count_us` from the count to the first read, and the toolhead's tick to
/// wrap `wrap` seconds after its start.
fn rig_with(
    rate_error: f64,
    can: Option<u32>,
    count_us: f64,
    wrap: Option<f64>,
) -> (Machine, SimPrinter) {
    let mut cfg = config("corexy-accel-ebb36.kdl");
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.accel_spec = Some(SimAccelSpec {
        rate_error,
        count_us,
        ..Default::default()
    });
    so.tick_wraps_s = vec![None, wrap];
    let br = can.unwrap_or(1_000_000);
    for d in &mut cfg.devices {
        if d.can_bitrate.is_some() {
            d.can_bitrate = can;
            if can.is_none() {
                d.link.kind = LinkClass::Usb;
            }
        }
    }
    if can.is_some() {
        so.tx_can = Some(SimTx::firmware_can(br));
    }
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    m.queue_move([Some(100.0), Some(150.0), Some(20.0)], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    (m, sim)
}

fn req(rate: u16) -> AccelRecordRequest {
    AccelRecordRequest {
        accel: "toolhead".into(),
        rate_hz: rate,
        range_g: 16,
        seconds: 120.0,
    }
}

/// `a - b`, µs.
fn us(a: Instant, b: Instant) -> f64 {
    if a >= b {
        (a - b).as_secs_f64() * 1e6
    } else {
        -(b - a).as_secs_f64() * 1e6
    }
}

/// What happens to a stream, at these passes of 50 ms.
#[derive(Default, Clone, Copy)]
struct Trouble {
    /// The device is busy for 60 ms: the chip's FIFO overflows.
    stall: Option<u64>,
    /// The batches of the pass after it are lost.
    lose: Option<u64>,
}

struct Seen {
    /// Given time less true time of each sample, µs, with its index.
    err: Vec<(u64, f64)>,
    /// The part of it that is the clock model's, µs: mean.
    clock: f64,
    bound: f64,
    fit: f64,
    lost: u64,
    overflows: u64,
}

impl Seen {
    fn worst(&self, from: u64, to: u64) -> f64 {
        let e = self.err.iter().filter(|e| e.0 >= from && e.0 < to);
        e.map(|e| e.1.abs()).fold(0.0, f64::max)
    }

    /// The mean, and the largest distance from it.
    fn spread(&self) -> (f64, f64) {
        let mean = self.err.iter().map(|e| e.1).sum::<f64>() / self.err.len() as f64;
        let far = self.err.iter().map(|e| (e.1 - mean).abs());
        (mean, far.fold(0.0, f64::max))
    }
}

/// A stream of `secs` with a move every second.
fn stream(m: &Machine, sim: &SimPrinter, rate: u16, secs: u64, t: Trouble) -> Seen {
    let clk = sim.clock().clone();
    let dev = m.config().accelerometers[0].device;
    let mut l: AccelLive = m.accel_live(&req(rate)).unwrap();
    let mut rows: Vec<LiveSample> = Vec::new();
    let mut right = false;
    let mut clock = (0.0, 0.0);
    for i in 0..secs * 20 {
        if i % 20 == 5 {
            right = !right;
            let x = if right { 150.0 } else { 100.0 };
            m.queue_move([Some(x), None, None], None, 60.0).unwrap();
        }
        if t.stall == Some(i) {
            let until = clk.now() + ms(60);
            sim.accel().unwrap().lock().unwrap().stall_until = Some(until);
        }
        clk.sleep(ms(50));
        if t.lose == Some(i) {
            m.with_devices(|d, _| {
                let _ = d[dev].client.pump(Duration::ZERO);
                assert!(!d[dev].client.take_accel().is_empty());
            });
        }
        rows.extend(l.poll(m));
        let k = clk.now();
        clock.0 += m.with_devices(|d, _| {
            let c = &d[dev].clock;
            let tick = c.extend_near(sim.device(dev).device_now(), k);
            us(c.instant_at(tick as f64), k)
        });
        clock.1 += 1.0;
    }
    m.wait_idle().unwrap();
    l.stop(m);
    clk.sleep(ms(100));
    rows.extend(l.poll(m));
    assert_eq!((l.ended(), m.state()), (None, State::Ready));
    assert!(rows.windows(2).all(|w| w[0].at < w[1].at));
    let a = sim.accel().unwrap();
    let a = a.lock().unwrap();
    let f = l.figures();
    // Every sample that the host took has a time.
    let last = rows.last().unwrap().index;
    assert_eq!(rows.len() as u64 + f.lost, last + 1, "{f:?}");
    let align = f.align.unwrap();
    Seen {
        err: rows
            .iter()
            .map(|r| {
                let truth = a.truth()[a.pushed()[r.index as usize] as usize];
                (r.index, us(r.at, truth.at))
            })
            .collect(),
        clock: clock.0 / clock.1,
        bound: align.bound_ms * 1e3,
        fit: align.fit_ms * 1e3,
        lost: f.lost,
        overflows: f.overflows,
    }
}

/// One line of the table, checked: the error is within the stated bound, and
/// within what the chip's phase leaves open.
fn check(rate: u16, err: f64, can: Option<u32>, secs: u64, t: Trouble) -> Seen {
    check_on(&rig(err, can), rate, err, can, secs, t)
}

fn check_on(
    (m, sim): &(Machine, SimPrinter),
    rate: u16,
    err: f64,
    can: Option<u32>,
    secs: u64,
    t: Trouble,
) -> Seen {
    let s = stream(m, sim, rate, secs, t);
    let r = u64::from(rate);
    let (mean, far) = s.spread();
    println!(
        "{rate} Hz {err:+.4} {can:?} {secs} s: worst {:.0} us (first second {:.0}), mean {mean:.0}, off it {far:.0}; clock {:.0}; bound {:.0} (fit {:.0}); lost {}, overflows {}",
        s.worst(0, u64::MAX),
        s.worst(0, r),
        s.clock,
        s.bound,
        s.fit,
        s.lost,
        s.overflows
    );
    let worst = s.worst(0, u64::MAX);
    assert!(worst <= s.bound, "{worst} > {}", s.bound);
    // What the clock model is off is not the fit's.
    let e = s.err.iter().map(|e| (e.1 - s.clock).abs());
    let worst = e.fold(0.0, f64::max);
    assert!(worst <= s.fit + 30.0, "{worst} > {}", s.fit);
    let period = 1e6 / f64::from(rate);
    // The time to the first read (140 us), what a drift of the rate may add
    // over a window of 2 s (50 us, in the bounds and in the line), and what
    // the reads' own time leaves open.
    assert!(s.fit < 0.5 * period + 500.0, "{}", s.fit);
    s
}

/// The chip near and far from its nominal rate, on USB and CAN.
#[test]
fn a_sample_has_the_time_at_which_the_chip_took_it() {
    for (rate, err) in [(1600, 0.0), (1600, 0.0005), (1600, 0.007), (800, 0.007)] {
        check(rate, err, None, 4, Trouble::default());
    }
    let s = check(3200, -0.03, None, 4, Trouble::default());
    assert!(s.worst(0, u64::MAX) < 100.0);
    let s = check(1600, 0.03, Some(1_000_000), 4, Trouble::default());
    assert_eq!((s.lost, s.overflows), (0, 0));
}

/// The time between the count and the first read goes into every sample's
/// time, and nothing shows it: the bound has it.
#[test]
fn a_late_first_read_is_within_the_bound() {
    for (rate, err) in [(800, 0.0), (800, -0.002), (1600, 0.007), (3200, 0.007)] {
        for count_us in [70.0, 140.0] {
            let r = rig_with(err, None, count_us, None);
            check_on(&r, rate, err, None, 4, Trouble::default());
        }
    }
}

/// The tick of the chip's device wraps during a stream with moves.
#[test]
fn a_stream_goes_on_over_a_wrap_on_can() {
    for (rate, can) in [(1600, 1_000_000), (800, 500_000)] {
        let r = rig_with(0.007, Some(can), 0.0, Some(60.0));
        let since = || f64::from(r.1.device(1).device_now() as i32) / 1e7;
        assert!(since() < -5.0, "{}", since());
        r.0.clock().sleep(Duration::from_secs_f64(-5.0 - since()));
        check_on(&r, rate, 0.007, Some(can), 20, Trouble::default());
        assert!(since() > 10.0);
        r.0.home(&[]).unwrap();
    }
}

/// An overflow of the chip's FIFO, a lost batch, and both at once, so that
/// nothing tells of the overflow but the time that passed.
#[test]
fn an_overflow_and_lost_batches_shift_no_time() {
    for (stall, lose) in [(Some(60), None), (None, Some(60)), (Some(60), Some(61))] {
        let t = Trouble { stall, lose };
        let s = check(1600, 0.007, None, 8, t);
        assert_eq!(s.overflows, u64::from(stall.is_some()));
        assert_eq!(s.lost > 0, lose.is_some(), "{}", s.lost);
        assert!(s.worst(0, u64::MAX) < 150.0);
    }
}

/// Every rate over the rate errors, both links, for up to 120 s. On the slow
/// list.
#[test]
fn the_times_hold_at_every_rate_and_rate_error() {
    let t = Trouble {
        stall: Some(100),
        lose: Some(160),
    };
    let errors = [
        0.0, 0.0001, 0.001, 0.007, 0.03, 0.05, -0.0005, -0.003, -0.015, -0.05,
    ];
    for err in errors {
        for (rate, can) in [
            (800, None),
            (1600, None),
            (3200, None),
            (800, Some(500_000)),
            (1600, Some(1_000_000)),
        ] {
            let s = check(rate, err, can, 12, t);
            assert_eq!(s.overflows, 1);
        }
    }
    for (rate, err, can) in [
        (1600, 0.0003, None),
        (3200, 0.007, None),
        (800, -0.003, None),
        (1600, 0.007, Some(1_000_000)),
        (800, 0.007, Some(500_000)),
    ] {
        check(rate, err, can, 118, t);
    }
}

/// From stream to stream the times agree.
#[test]
fn six_streams_agree() {
    let (m, sim) = rig(0.007, None);
    let mut means = Vec::new();
    for i in 0..6 {
        sim.clock().sleep(Duration::from_micros(137_213 * (i + 1)));
        let s = stream(&m, &sim, 1600, 4, Trouble::default());
        means.push(s.spread().0);
    }
    println!("means {means:.0?} us");
    let far = |a: f64| means.iter().map(|b| (a - b).abs()).fold(0.0, f64::max);
    assert!(means.iter().all(|m| far(*m) < 60.0), "{means:?}");
}

/// A rate that leaves the clock no room on CAN is refused, saying which
/// does; the one that fits runs with moves, also over a wrap of the device's
/// tick.
#[test]
fn a_rate_that_fills_the_can_bus_is_refused() {
    for (br, rate, fits, secs) in [(1_000_000, 3200, 1600, 70), (500_000, 1600, 800, 10)] {
        let (m, sim) = rig(0.007, Some(br));
        let e = m.accel_live(&req(rate)).unwrap_err().to_string();
        assert!(e.contains(&format!("{fits} Hz fits")), "{e}");
        // At rest it may be recorded.
        let r = AccelRecordRequest {
            seconds: 1.0,
            ..req(rate)
        };
        m.accel_record(&r, &mut |_| {}).unwrap();
        let s = stream(&m, &sim, fits, secs, Trouble::default());
        assert_eq!(s.lost, 0);
    }
}

/// While a stream is open the motors stay as they are: neither turned on nor
/// released, and a homing that is refused turns nothing on first.
#[test]
fn a_stream_leaves_the_motors_as_they_are() {
    let cfg = config("corexy-accel-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 20.0])).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let on = || {
        let o = sim.device(0).outputs();
        o.enabled.iter().filter(|e| **e).count()
    };
    let refused = |r: Result<(), kiseki_machine::MachineError>| {
        let e = r.unwrap_err().to_string();
        assert!(e.contains("accelerometer stream is open"), "{e}");
    };
    let mut l = m.accel_live(&req(1600)).unwrap();
    refused(m.home(&[]).map(drop));
    assert_eq!((on(), m.state()), (0, State::Configured));
    refused(m.enable());
    assert_eq!(on(), 0);
    l.stop(&m);
    m.home(&[]).unwrap();
    let all = on();
    assert!(all > 0);
    let mut l = m.accel_live(&req(1600)).unwrap();
    refused(m.disable());
    refused(m.enable());
    assert_eq!((on(), m.state()), (all, State::Ready));
    l.stop(&m);
    m.disable().unwrap();
    // The same for another refusal: Z before X and Y.
    if m.config()
        .axis(kiseki_config::Axis::Z)
        .homing
        .as_ref()
        .unwrap()
        .xy
        .is_some()
    {
        m.home(&[kiseki_config::Axis::Z]).unwrap_err();
    }
    assert_eq!(on(), 0);
}

/// The answer to a stream's stop is lost while moves run: nobody waits for
/// it, so the queue is fed on.
#[test]
fn a_lost_answer_to_the_stop_does_not_hold_the_moves() {
    use kiseki_proto::{AccelStreamEp, EndpointId};
    let (m, sim) = rig(0.007, None);
    let mut l = m.accel_live(&req(1600)).unwrap();
    for i in 0..400 {
        let x = 100.0 + 0.5 * f64::from(i % 2);
        m.queue_move([Some(x), None, None], None, 100.0).unwrap();
    }
    let dev = m.config().accelerometers[0].device;
    sim.device(dev).hook_requests(Some(Box::new(|key, _| {
        if key == AccelStreamEp::REQ_ID {
            RequestFate::LoseReply
        } else {
            RequestFate::Pass
        }
    })));
    let t = m.clock().now();
    l.stop(&m);
    let took = m.clock().elapsed(t);
    assert!(took < ms(20), "{took:?}");
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    sim.device(dev).hook_requests(None);
    let mut l = m.accel_live(&req(1600)).unwrap();
    l.stop(&m);
}
