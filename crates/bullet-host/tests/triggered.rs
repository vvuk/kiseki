// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! End-to-end triggered stops (homing/probing) against simulated devices,
//! each on its own drifting clock, over in-memory links with injected delay,
//! through the host relay hub.
//!
//! Ground truth comes from the simulator: an input driven by a motor's
//! emitted microsteps records, at the first high read, the sensor device's
//! tick, the motor device's tick at the same instant and the motor's true
//! microsteps.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_host::motion::{decel_to_rest, segment_from_poly};
use bullet_host::relay::{Hub, HubLink};
use bullet_host::trigger::{
    Device, MotorMove, Outcome, TriggerSource, TriggeredMove, TriggeredReport, run,
};
use bullet_host::{Client, HostError};
use bullet_link::mem::{DelayHandle, link_pair};
use bullet_motion_eval::FRAC_BITS;
use bullet_proto::*;
use bullet_sim::{InputSource, SimConfig, SimHandle, spawn};
use std::time::{Duration, Instant};

/// Simulated time at a quarter of real time (wider real-time margins).
const TIME_SCALE: f64 = 0.25;
/// Cruise speed: microsteps per motion tick.
const V: f64 = 1.0;

struct Rig {
    devs: Vec<Device<HubLink>>,
    sims: Vec<SimHandle>,
    hub: Hub,
}

/// `delays[i]` = (host -> device, device -> host) delay for device `i`.
fn rig(drift_ppm: &[f64], delays: &[(Duration, Duration)]) -> Rig {
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut links = Vec::new();
    for (i, (&drift, &(down, up))) in drift_ppm.iter().zip(delays).enumerate() {
        let (h, d) = link_pair(255);
        let set = |dh: DelayHandle, v| dh.set(v);
        set(h.delay_handle(), down);
        set(d.delay_handle(), up);
        sims.push(spawn(
            d,
            SimConfig {
                drift_ppm: drift,
                time_scale: TIME_SCALE,
                initial_tick: 0xC000_0000u32.wrapping_add(0x1357_9bdf * i as u32),
                ..SimConfig::default()
            },
        ));
        links.push(hub.attach(h));
    }
    let devs = links
        .into_iter()
        .map(|l| Device::connect(Client::new(l), 24).unwrap())
        .collect();
    Rig { devs, sims, hub }
}

fn usteps(p: i128) -> i64 {
    (p >> FRAC_BITS) as i64
}

/// Accelerate to `V`, cruise, decelerate: `travel` µsteps in total (about).
fn homing_move(travel: u32) -> Vec<WireSegment> {
    let ramp = 100;
    let cruise = travel - ramp;
    vec![
        segment_from_poly(0.0, V / f64::from(ramp), 0.0, ramp),
        segment_from_poly(V, 0.0, 0.0, cruise),
        decel_to_rest(V, ramp),
    ]
}

/// Endstop on `sensor` input 0 that closes when `motor_dev` motor 0 has
/// emitted at least `at` µsteps.
fn endstop(r: &Rig, sensor: usize, motor_dev: usize, at: i64) {
    r.sims[sensor].set_input(
        0,
        InputSource::Motor {
            outputs: r.sims[motor_dev].outputs_handle(),
            clock: r.sims[motor_dev].clock(),
            motor: 0,
            steps: at,
            above: true,
        },
    );
}

fn trigger_on(device: usize) -> TriggerSource {
    TriggerSource {
        device,
        condition: TriggerCondition::Digital {
            input: 0,
            level: true,
            min_ticks: 0,
        },
    }
}

fn members(device: usize, motors: &[u8], segs: &[WireSegment]) -> Vec<MotorMove> {
    motors
        .iter()
        .map(|&motor| MotorMove {
            device,
            motor,
            segments: segs.to_vec(),
        })
        .collect()
}

/// Start an ordinary (ungrouped) stream on `motor` of device `d`.
fn free_stream(r: &mut Rig, d: usize, motor: u8, segs: &[WireSegment], lead: Duration) {
    let dev = &mut r.devs[d];
    let start = dev.clock.tick_in(lead);
    for (i, w) in segs.iter().enumerate() {
        let res = if i == 0 {
            dev.client.request::<StartStream>(&StreamStart {
                motor,
                seq: 0,
                start,
                end: segs.len() == 1,
                segment: *w,
            })
        } else {
            let b = EnqueueSegment {
                motor,
                seq: i as u8,
                segment: *w,
            };
            if i + 1 == segs.len() {
                dev.client.request::<EnqueueEnd>(&b)
            } else {
                dev.client.request::<Enqueue>(&b)
            }
        };
        res.unwrap().unwrap();
    }
}

fn wait_idle(r: &mut Rig, d: usize, motor: u8) -> PositionReport {
    let t0 = Instant::now();
    loop {
        let p = r.devs[d]
            .client
            .request::<Position>(&GetPosition { motor })
            .unwrap()
            .unwrap();
        if !p.moving {
            return p;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "motor never stopped"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Reference check against ground truth. Returns (tick error in µs of host
/// time, position error in µsteps).
///
/// Bound: the host maps the sensor's trigger tick to the motor device
/// through both clock models, so the time error is the cross-device clock
/// sync error (allowed: 200 µs of host time, i.e. 50 µs of device time at
/// the 0.25 time scale). At V = 1 µstep per 50 µs motion tick that is 1
/// µstep; plus 1 sample of quantisation on each device (the sensor and the
/// motor are each sampled once per poll / motion tick) and 1 µstep for
/// flooring the raw position: |error| <= 4 µsteps.
fn check_reference(r: &Rig, rep: &TriggeredReport, sensor: usize) -> (f64, i64) {
    let truth = r.sims[sensor].input_truth(0).expect("input never closed");
    let (truth_tick, truth_steps) = truth.motor.unwrap();
    let m = &rep.motors[0];
    let dev = &r.devs[m.device];
    let host_tick = m.trigger_tick.unwrap();
    let truth_ext = dev.clock.extend_near(truth_tick, Instant::now()) as f64;
    let tick_err_us = (host_tick - truth_ext) / dev.clock.rate * 1e6;
    let pos_err = usteps(m.at_trigger.unwrap()) - truth_steps;
    println!(
        "reference: tick error {tick_err_us:+.1} us host time, position error {pos_err:+} usteps \
         (truth {truth_steps}, host {})",
        usteps(m.at_trigger.unwrap())
    );
    assert!(tick_err_us.abs() <= 200.0, "tick error {tick_err_us} us");
    assert!(pos_err.abs() <= 4, "position error {pos_err}");
    (tick_err_us, pos_err)
}

#[test]
fn local_trigger_stops_group_on_trigger_tick() {
    let zero = (Duration::ZERO, Duration::ZERO);
    let mut r = rig(&[60.0], &[zero]);
    endstop(&r, 0, 0, 1500);
    // Motor 2 is outside the group and must run undisturbed.
    let other = homing_move(3000);
    free_stream(&mut r, 0, 2, &other, Duration::from_millis(80));
    let segs = homing_move(3000);
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        members(0, &[0, 1], &segs),
        trigger_on(0),
    );
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let s = rep.stops[0];
    assert_eq!(s.cause, StopCause::LocalTrigger);
    // Local path: the stop is in the motion tick that saw the trigger.
    assert_eq!(Some(s.tick), rep.trigger_tick);
    assert!(s.latency.unwrap().abs() < 1e-6);
    for m in &rep.motors {
        assert_eq!(m.overshoot, Some(0), "local stop has no overshoot");
        assert!(m.final_position < m.planned_end);
    }
    // Both members stopped on the same sample.
    assert_eq!(
        rep.motors[0].final_stream_ticks,
        rep.motors[1].final_stream_ticks
    );
    assert_eq!(rep.motors[0].final_position, rep.motors[1].final_position);
    check_reference(&r, &rep, 0);
    let p2 = wait_idle(&mut r, 0, 2);
    assert_eq!(p2.stream_ticks, 3100, "outside motor ran its whole stream");
    assert!(r.devs[0].client.clear_fault().unwrap().is_none());
}

fn relayed_rig() -> Rig {
    // Mainboard (motors) and toolhead (sensor) on separate links, clocks
    // drifting in opposite directions; 1.5 ms and 1 ms each way. Each link
    // is symmetric: an asymmetric delay biases the clock offset by half the
    // asymmetry (unobservable from round trips) and that bias goes straight
    // into the reference (a 1.5/1.0 ms link gave a 250 us error here).
    rig(
        &[75.0, -120.0],
        &[
            (Duration::from_micros(1500), Duration::from_micros(1500)),
            (Duration::from_micros(1000), Duration::from_micros(1000)),
        ],
    )
}

#[test]
fn relayed_trigger_measures_latency_and_reference() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 2000);
    let other = homing_move(4000);
    free_stream(&mut r, 0, 2, &other, Duration::from_millis(80));
    let segs = homing_move(4000);
    let g = GroupRef { group: 3, seq: 9 };
    let mv = TriggeredMove::new(g, members(0, &[0, 1], &segs), trigger_on(1));
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let s = rep.stops[0];
    assert_eq!((s.device, s.cause), (0, StopCause::StopMessage));
    // Injected: sensor -> host 1.0 ms, host -> motor device 1.5 ms.
    let lat = s.latency.unwrap();
    let relay = r.hub.relay_log();
    let host_ms = relay[0]
        .sent
        .duration_since(relay[0].received)
        .as_secs_f64()
        * 1e3;
    println!(
        "stop latency {:.3} ms (injected 2.5 ms), relay in host {host_ms:.3} ms, {} keepalives",
        lat * 1e3,
        r.hub.alive_forwarded()
    );
    // Allowance: the 200 us cross-device clock error of `check_reference`.
    assert!(lat >= 2.3e-3, "latency {lat} below injected delay");
    assert!(
        lat <= 2.5e-3 + 7.5e-3,
        "latency {lat} far above injected delay"
    );
    assert!(r.hub.alive_forwarded() > 0);
    // Overshoot = travel during the latency (V µsteps per motion tick).
    let dev0 = &r.devs[0];
    let mt_s = f64::from(dev0.info.caps.motion_tick_ticks) / dev0.clock.rate;
    let expect = lat / mt_s * V;
    for m in &rep.motors {
        let o = usteps(m.overshoot.unwrap()) as f64;
        println!("overshoot {o} usteps, expected from latency {expect:.1}");
        assert!((o - expect).abs() <= 3.0);
    }
    assert_eq!(
        rep.motors[0].final_stream_ticks,
        rep.motors[1].final_stream_ticks
    );
    check_reference(&r, &rep, 1);
    // The outside motor is undisturbed.
    assert_eq!(wait_idle(&mut r, 0, 2).stream_ticks, 4100);
    // Disarmed: a duplicate or stale stop does nothing to a new stream.
    free_stream(&mut r, 0, 0, &homing_move(300), Duration::from_millis(40));
    r.devs[0].client.send_topic::<GroupStopTopic>(&g).unwrap();
    r.devs[0]
        .client
        .send_topic::<GroupStopTopic>(&GroupRef { group: 3, seq: 8 })
        .unwrap();
    assert_eq!(wait_idle(&mut r, 0, 0).stream_ticks, 400);
    for d in &mut r.devs {
        assert!(d.client.clear_fault().unwrap().is_none());
    }
}

#[test]
fn end_of_travel_is_not_triggered() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    let segs = homing_move(1000);
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 2 },
        members(0, &[0], &segs),
        trigger_on(1),
    );
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    assert!(rep.stops.is_empty());
    assert_eq!(rep.motors[0].final_position, rep.motors[0].planned_end);
    assert!(r.devs[0].client.clear_fault().unwrap().is_none());
}

#[test]
fn already_triggered_at_arm_moves_nothing() {
    let mut r = relayed_rig();
    r.sims[1].set_input(0, InputSource::Level(true));
    let segs = homing_move(1000);
    let g = GroupRef { group: 1, seq: 3 };
    let mv = TriggeredMove::new(g, members(0, &[0], &segs), trigger_on(1));
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    assert_eq!(rep.outcome, Outcome::AlreadyTriggered);
    assert_eq!(rep.motors[0].final_position, rep.motors[0].start_position);
    // Everything was disarmed: the same motors can home again.
    r.sims[1].set_input(0, InputSource::Level(false));
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 4 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    assert_eq!(rep.outcome, Outcome::NotTriggered);
}

#[test]
fn sensor_device_vanishing_stops_group_via_keepalive() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    let segs = homing_move(8000);
    let mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 1 },
        members(0, &[0], &segs),
        trigger_on(1),
    );
    let t0 = Instant::now();
    let rep = std::thread::scope(|s| {
        let sim1 = &r.sims[1];
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            sim1.mute(true);
        });
        run(&mv, &mut r.devs, Some(&r.hub)).unwrap()
    });
    println!("{rep:#?} after {:?}", t0.elapsed());
    match rep.outcome {
        Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
        o => panic!("expected keepalive fault, got {o:?}"),
    }
    assert_eq!(rep.stops[0].cause, StopCause::KeepaliveLost);
    assert_eq!(rep.unreachable, [1]);
    let m = rep.motors[0];
    assert!(m.final_position < m.planned_end);
    let f = r.devs[0].client.clear_fault().unwrap().unwrap();
    assert_eq!(f.code, FaultCode::KeepaliveLost);
}

#[test]
fn host_relay_loss_stops_group_via_keepalive() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    let segs = homing_move(8000);
    let mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 2 },
        members(0, &[0], &segs),
        trigger_on(1),
    );
    let rep = std::thread::scope(|s| {
        let hub = &r.hub;
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            hub.set_relay_enabled(false);
        });
        run(&mv, &mut r.devs, Some(&r.hub)).unwrap()
    });
    match rep.outcome {
        Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
        o => panic!("expected keepalive fault, got {o:?}"),
    }
    assert!(rep.motors[0].final_position < rep.motors[0].planned_end);
    r.hub.set_relay_enabled(true);
    assert!(r.devs[0].client.clear_fault().unwrap().is_some());
}

#[test]
fn trigger_at_first_tick() {
    let mut r = relayed_rig();
    // Closes on the very first microstep.
    endstop(&r, 1, 0, 1);
    let segs = homing_move(2000);
    let mv = TriggeredMove::new(
        GroupRef { group: 4, seq: 1 },
        members(0, &[0, 1], &segs),
        trigger_on(1),
    );
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    for m in &rep.motors {
        assert!(usteps(m.final_position) < 100);
    }
    check_reference(&r, &rep, 1);
}

#[test]
fn trigger_racing_the_end_of_travel() {
    let mut r = relayed_rig();
    let segs = homing_move(1000);
    let mut probe = bullet_host::motion::Mirror::new(0);
    for w in &segs {
        probe.push(w).unwrap();
    }
    // Closes exactly as the stream reaches its end position.
    endstop(&r, 1, 0, usteps(probe.end_position()));
    let mv = TriggeredMove::new(
        GroupRef { group: 5, seq: 1 },
        members(0, &[0], &segs),
        trigger_on(1),
    );
    let rep = run(&mv, &mut r.devs, Some(&r.hub)).unwrap();
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let m = rep.motors[0];
    // The motor got to (or just short of) the end; the stop met an idle
    // motor or its last samples. Either way no fault.
    assert!(usteps(m.planned_end - m.final_position) <= 3);
    assert!(r.devs[0].client.clear_fault().unwrap().is_none());
}

#[test]
fn spanning_group_without_hub_is_rejected() {
    let mut r = relayed_rig();
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    assert!(matches!(
        run(&mv, &mut r.devs, None),
        Err(HostError::Invalid(_))
    ));
}
