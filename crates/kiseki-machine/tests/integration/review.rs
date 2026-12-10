// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Refusals versus faults, streaming of long moves, limits on internal
//! moves, the endstop query, step-rate limits, fast halting of healthy
//! devices, abort and drop.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use kiseki_sim::InputSource;
use std::time::Duration;

fn ender(start: [f64; 3]) -> (Machine, SimPrinter, kiseki_config::PrinterConfig) {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts(start));
    (m, sim, cfg)
}

fn is_refused(r: &Result<MoveReport, MachineError>) -> bool {
    matches!(r, Err(MachineError::Refused(_)))
}

#[test]
fn refusals_leave_the_machine_unchanged() {
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    // Unhomed axes read as None.
    assert_eq!(m.position().toolhead, [None, None, None]);
    m.home(&[]).unwrap();
    let before = m.position();
    for feed in [f64::NAN, 0.0, -5.0, f64::INFINITY] {
        let r = m.move_to([Some(60.0), None, None], feed);
        assert!(is_refused(&r), "feed {feed}: {r:?}");
    }
    for v in [f64::NAN, f64::INFINITY, 1e308] {
        assert!(matches!(
            m.move_to([Some(v), None, None], 10.0),
            Err(MachineError::OutOfLimits { .. })
        ));
    }
    // Far too slow: longer than the planner takes; nothing sent.
    let r = m.move_to([Some(100.0), None, None], 1e-6);
    println!("{r:?}");
    assert!(is_refused(&r));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.position(), before);
    m.move_to([Some(40.0), None, None], 100.0).unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn long_slow_moves_stream_under_credit() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    // Short cruise pieces (0.4 s, 4000 motion ticks at the SKR's 10 kHz):
    // an 11 s move needs about 30 segments, the queue holds 16.
    let opts = MachineOptions {
        max_segment_ticks: 4_000,
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg.clone(), links, opts).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let r = m.move_to([Some(60.0), None, None], 5.0).unwrap();
    let segs = r.motors.iter().map(|x| x.3).max().unwrap();
    println!("streamed {segs} segments per motor in {:.2} s", r.duration);
    assert!(segs > 16, "{segs}");
    assert_eq!(
        sim.motor_steps()[0],
        m.motor_targets([60.0, 0.0, 0.0]).unwrap()[0]
    );
    // A slow approach that cannot be queued whole is refused before the
    // fast approach runs: the whole homing plan is checked before any
    // motion (see also review2.rs).
    let mut cfg2 = cfg.clone();
    cfg2.axes[0].homing.as_mut().unwrap().second_speed = Some(0.1);
    drop(m);
    sim.stop();
    let (sim, links) = SimPrinter::spawn(&cfg2, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    let m = Machine::start(cfg2, links, opts).unwrap();
    m.enable().unwrap();
    let before = sim.motor_steps();
    match m.home(&[Axis::X]) {
        Err(e @ MachineError::Refused(_)) => {
            println!("{e}");
            assert!(e.to_string().contains("blt-em7r"));
        }
        r => panic!("{r:?}"),
    }
    assert_eq!(sim.motor_steps(), before);
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn endstop_query_and_polarity_check() {
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    let e = m.endstops().unwrap();
    // X and Y switches; Z homes against the eddy probe (no input).
    assert_eq!(e.len(), 2);
    assert!(e.iter().all(|e| !e.triggered && !e.level_high), "{e:?}");
    // X switch reads closed (e.g. wrong `trigger=`): homing backs off once,
    // then refuses before approaching.
    sim.device(0).set_input(0, InputSource::Level(true));
    assert!(m.endstops().unwrap()[0].triggered);
    let x0 = sim.toolhead()[0];
    match m.home(&[Axis::X]) {
        Err(e @ MachineError::Homing { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("stays triggered"));
        }
        r => panic!("{r:?}"),
    }
    // Only the 10 mm back-off moved (away from the endstop).
    assert!(
        (sim.toolhead()[0] - (x0 + 10.0)).abs() < 1e-9,
        "{}",
        sim.toolhead()[0]
    );
    drop(m);
    sim.stop();
}

#[test]
fn unhomed_fast_approach_is_bounded_by_the_travel() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.axes[0].max = 20.0;
    let (m, sim) = bring_up(&cfg, &sim_opts([10.0, 10.0, 3.0]));
    sim.device(0).set_input(0, InputSource::Level(false));
    let x0 = sim.toolhead()[0];
    assert!(m.home(&[Axis::X]).is_err());
    let travelled = x0 - sim.toolhead()[0];
    println!("travelled {travelled} mm before giving up (travel 20 + 2 x 5)");
    assert!((travelled - 30.0).abs() < 1e-6, "{travelled}");
    drop(m);
    sim.stop();
}

#[test]
fn step_rate_beyond_the_device_is_refused_at_bring_up() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let mut so = sim_opts([20.0, 20.0, 3.0]);
    // 1 step per tick at 20 kHz = 20 k steps/s < 400 mm/s x 80.
    so.max_steps_per_tick = Some(1);
    let mut fast = cfg.clone();
    for a in fast.axes.iter_mut() {
        a.max_velocity = 400.0;
    }
    fast.kinematics.max_velocity = 400.0;
    let (sim, links) = SimPrinter::spawn(&fast, &so).unwrap();
    match Machine::connect(fast, links, MachineOptions::default()) {
        Err(e @ MachineError::StepRate { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("lower the axis max-velocity"));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
    // Within the limit the planner caps the speed instead of faulting.
    let mut cfg = cfg;
    for a in cfg.axes.iter_mut() {
        a.max_velocity = a.max_velocity.min(100.0);
    }
    cfg.kinematics.max_velocity = 100.0;
    let mut so = sim_opts([20.0, 20.0, 3.0]);
    so.max_steps_per_tick = Some(8);
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.move_to([Some(150.0), Some(150.0), None], 1e4).unwrap();
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn healthy_devices_halt_at_once_when_one_vanishes() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 280.0, 5.0]));
    m.home(&[]).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let (ret, halted) = std::thread::scope(|s| {
        let poll = m
            .clock()
            .spawn_scoped(s, "poll", || {
                let mut last = sim.motor_steps();
                let mut t = m.clock().now();
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    m.clock().sleep(Duration::from_millis(2));
                    let n = sim.motor_steps();
                    if n != last {
                        last = n;
                        t = m.clock().now();
                    }
                }
                t
            })
            .unwrap();
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                m.move_to([Some(20.0), Some(30.0), Some(40.0)], 30.0)
            })
            .unwrap();
        m.clock().sleep(Duration::from_millis(600));
        let at = m.clock().now();
        sim.device(1).mute(true);
        let r = h.join().unwrap();
        let ret = m.clock().elapsed(at);
        m.clock().sleep(Duration::from_millis(200));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
        (ret, poll.join().unwrap() - at)
    });
    println!(
        "mainboard halted {halted:?} after the toolhead vanished, move_to returned after {ret:?}"
    );
    // Detection: the 500 ms request timeout plus up to one 100 ms sample
    // interval; the halt and the return follow at once.
    assert!(halted >= Duration::from_millis(500), "{halted:?}");
    assert!(halted <= Duration::from_millis(605), "{halted:?}");
    assert!(
        ret < halted + Duration::from_millis(150),
        "{ret:?} vs {halted:?}"
    );
    drop(m);
    sim.stop();
}

#[test]
fn abort_and_drop_halt_and_release() {
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let t = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to([Some(200.0), None, None], 20.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(500));
        let at = m.clock().now();
        m.abort();
        let r = h.join().unwrap();
        assert!(
            matches!(r, Err(MachineError::Faulted(ref s)) if s.contains("aborted")),
            "{r:?}"
        );
        m.clock().elapsed(at)
    });
    println!("abort returned after {t:?}");
    // Seen at the next streaming pass, then halt round trips (0.3 ms link).
    assert!(t <= Duration::from_millis(5), "{t:?}");
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(100));
    assert_eq!(a, sim.motor_steps(), "still moving after abort");
    m.shutdown().unwrap();
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    // Drop without shutdown releases too.
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    assert!(sim.device(0).outputs().enabled.iter().take(3).all(|e| *e));
    let clk = m.clock().clone();
    let t0 = clk.now();
    drop(m);
    assert!(clk.elapsed(t0) < Duration::from_secs(2));
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    sim.stop();
}

#[test]
fn simulated_board_is_refused_on_a_real_link() {
    let cfg = config("corexy-4z-ebb36.kdl");
    match open_links(&cfg) {
        Err(e @ MachineError::Open { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("simulated"));
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn tiny_lead_still_starts_together() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([20.0, 20.0, 3.0])).unwrap();
    let m = Machine::start(
        cfg,
        links,
        MachineOptions {
            lead: Duration::from_millis(1),
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    for x in [30.0, 60.0, 40.0] {
        m.move_to([Some(x), Some(x), None], 100.0).unwrap();
    }
    assert_eq!(m.state(), State::Ready);
    drop(m);
    sim.stop();
}

#[test]
fn simulator_enforces_its_step_limit() {
    let (m, sim, _) = ender([20.0, 20.0, 3.0]);
    let f = m.with_devices(|devs, _| {
        let d = &mut devs[0];
        // The SKR's firmware limit (the G0 burst cost model with four
        // motors at 10 kHz).
        assert_eq!(d.info.caps.max_steps_per_tick, 12);
        let start = d.clock.tick_in(Duration::from_millis(50));
        // 40 microsteps per motion tick, the limit is 12.
        let seg = kiseki_host::motion::decel_to_rest(40.0, 50);
        d.client
            .request::<kiseki_proto::StartStream>(&kiseki_proto::StreamStart {
                motor: 0,
                seq: 0,
                start,
                end: true,
                segment: seg,
            })
            .unwrap()
            .unwrap();
        kiseki_host::motion::wait_fault(&mut d.client, Duration::from_secs(2)).unwrap()
    });
    println!("{f:?}");
    assert_eq!(f.code, kiseki_proto::FaultCode::Late);
    drop(m);
    sim.stop();
}
