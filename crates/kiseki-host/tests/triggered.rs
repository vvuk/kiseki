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
//!
//! Everything runs in one virtual-time world per test
//! (`kiseki_host::World`): delays, latencies and clock errors are exact
//! and independent of machine load.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::motion::{decel_to_rest, segment_from_poly};
use kiseki_host::relay::{Hub, HubLink};
use kiseki_host::trigger::{
    Device, MotorMove, Outcome, TriggerSource, TriggeredMove, TriggeredReport, run,
};
use kiseki_host::{Client, Clock, HostError, World};
use kiseki_link::mem::DelayHandle;
use kiseki_link::vlink::link_pair;
use kiseki_motion_eval::FRAC_BITS;
use kiseki_proto::*;
use kiseki_sim::{InputSource, SimConfig, SimHandle, spawn_virtual};
use std::time::Duration;

/// Streams need enabled drivers: energise every motor of `d`.
fn enabled<L: kiseki_link::BlockingLink>(mut d: Device<L>) -> Device<L>
where
    L::Error: std::fmt::Debug,
{
    kiseki_host::tmc2209::setup_all(
        &mut d.client,
        &kiseki_host::tmc2209::Settings::new(0.11, 0.5),
    )
    .unwrap();
    for m in 0..d.info.caps.motors {
        d.client.enable_motor(m, true).unwrap();
    }
    for i in 0..d.info.caps.inputs {
        d.client
            .configure_input(i, Some(kiseki_proto::InputPull::None))
            .unwrap();
    }
    d
}

/// Cruise speed: microsteps per motion tick.
const V: f64 = 1.0;

struct Rig {
    devs: Vec<Device<HubLink>>,
    sims: Vec<SimHandle>,
    hub: Hub,
    clock: Clock,
    /// Per device: the (host -> device, device -> host) delay handles.
    delays: Vec<(DelayHandle, DelayHandle)>,
}

/// `delays[i]` = (host -> device, device -> host) delay for device `i`.
fn rig(drift_ppm: &[f64], delays: &[(Duration, Duration)]) -> Rig {
    rig_jitter(drift_ppm, delays, Duration::ZERO)
}

/// [`rig`] with up to `jitter` of extra random delay per datagram.
fn rig_jitter(drift_ppm: &[f64], delays: &[(Duration, Duration)], jitter: Duration) -> Rig {
    let clock = World::new(21);
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut links = Vec::new();
    let mut handles = Vec::new();
    for (i, (&drift, &(down, up))) in drift_ppm.iter().zip(delays).enumerate() {
        let (h, d) = link_pair(&clock, 255, i as u64);
        let set = |dh: DelayHandle, v| dh.set(v);
        set(h.delay_handle(), down);
        set(d.delay_handle(), up);
        set(h.jitter_handle(), jitter);
        set(d.jitter_handle(), jitter);
        handles.push((h.delay_handle(), d.delay_handle()));
        sims.push(spawn_virtual(
            d,
            SimConfig {
                drift_ppm: drift,
                initial_tick: 0xC000_0000u32.wrapping_add(0x1357_9bdf * i as u32),
                ..SimConfig::default()
            },
        ));
        links.push(hub.attach(h).unwrap());
    }
    let devs = links
        .into_iter()
        .map(|l| enabled(Device::connect(Client::new(l), 24).unwrap()))
        .collect();
    Rig {
        devs,
        sims,
        hub,
        clock,
        delays: handles,
    }
}

/// `run`, which must succeed. In virtual time a clock model is never too
/// poor by accident: no retry on `ClockQuality` (a real-time test needed
/// one for scheduler noise).
fn run_ok(mv: &TriggeredMove, devs: &mut [Device<HubLink>], hub: Option<&Hub>) -> TriggeredReport {
    run(mv, devs, hub).unwrap()
}

/// Block until motor 0 of `sim` has emitted at least `steps` microsteps.
fn wait_moved(sim: &SimHandle, steps: i64) {
    let clk = sim.time();
    let t0 = clk.now();
    while sim.outputs().steps[0] < steps {
        assert!(
            clk.elapsed(t0) < Duration::from_secs(30),
            "motor never moved"
        );
        clk.sleep(Duration::from_millis(1));
    }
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
    let clk = r.clock.clone();
    let t0 = clk.now();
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
            clk.elapsed(t0) < Duration::from_secs(10),
            "motor never stopped"
        );
        clk.sleep(Duration::from_millis(5));
    }
}

/// Reference check against ground truth. Returns (tick error in µs of host
/// time, position error in µsteps).
///
/// Bound: the host maps the sensor's trigger tick to the motor device
/// through both clock models, so the time error is the cross-device clock
/// error. It must lie within the uncertainty the report states (from the
/// clock models; `run` re-syncs or refuses above 100 µs) plus 20 µs for
/// the simulator's own read-to-latch gap. The position error must lie
/// within the stated position uncertainty plus 1 sample of quantisation on
/// each device and 1 µstep for flooring the raw position (V = 1 µstep per
/// sample): |error| <= at_trigger_uncertainty + 3 µsteps.
fn check_reference(r: &Rig, rep: &TriggeredReport, sensor: usize) -> (f64, i64) {
    let truth = r.sims[sensor].input_truth(0).expect("input never closed");
    let (truth_tick, truth_steps) = truth.motor.unwrap();
    let m = &rep.motors[0];
    let dev = &r.devs[m.device];
    let host_tick = m.trigger_tick.unwrap();
    let truth_ext = dev.clock.extend_near(truth_tick, r.clock.now()) as f64;
    let tick_err_us = (host_tick - truth_ext) / dev.clock.rate * 1e6;
    let pos_err = usteps(m.at_trigger.unwrap()) - truth_steps;
    let u_us = rep.reference_uncertainty.unwrap().as_secs_f64() * 1e6;
    let u_pos = m.at_trigger_uncertainty.unwrap();
    println!(
        "reference: tick error {tick_err_us:+.1} us host time (stated uncertainty {u_us:.1} us), \
         position error {pos_err:+} usteps (stated {u_pos:.2}; truth {truth_steps}, host {})",
        usteps(m.at_trigger.unwrap())
    );
    assert!(
        tick_err_us.abs() <= u_us + 1.0,
        "tick error {tick_err_us} us outside stated {u_us} us"
    );
    assert!(
        (pos_err.abs() as f64) <= u_pos + 3.0,
        "position error {pos_err} outside stated {u_pos}"
    );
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
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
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
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    let s = rep.stops[0];
    assert_eq!((s.device, s.cause), (0, StopCause::StopMessage));
    // Injected: sensor -> host 1.0 ms, host -> motor device 1.5 ms.
    let lat = s.latency.unwrap();
    let relay = r.hub.relay_log();
    let host_ms = relay[0]
        .sent()
        .unwrap()
        .duration_since(relay[0].received)
        .as_secs_f64()
        * 1e3;
    println!(
        "stop latency {:.3} ms (injected 2.5 ms), relay in host {host_ms:.3} ms, {} keepalives",
        lat * 1e3,
        r.hub.alive_forwarded()
    );
    // Allowance: the stated reference uncertainty (clock error).
    let u = rep.reference_uncertainty.unwrap().as_secs_f64();
    // Virtual time models host processing as zero: the latency is the
    // injected delays exactly, measured through the two clock models
    // (their stated error `u`) and quantised by the sensor's motion-tick
    // sampling of the input (up to one 50 us tick).
    assert!(
        (lat - 2.5e-3).abs() <= u + 50e-6,
        "latency {lat} vs injected 2.5 ms (u {u})"
    );
    // The relay itself takes no virtual time.
    assert_eq!(host_ms, 0.0);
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
fn poor_clock_model_is_refused() {
    // Jittered links: without jitter a virtual-time clock model is exact.
    let mut r = rig_jitter(
        &[75.0, -120.0],
        &[
            (Duration::from_micros(1500), Duration::from_micros(1500)),
            (Duration::from_micros(1000), Duration::from_micros(1000)),
        ],
        Duration::from_micros(50),
    );
    endstop(&r, 1, 0, 100_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    // No jittered model meets 1 ns: re-sync, then refuse before arming.
    mv.clock.max_uncertainty = Duration::from_nanos(1);
    let before = r.devs[0].clock.len();
    match run(&mv, &mut r.devs, Some(&r.hub)) {
        Err(HostError::ClockQuality { uncertainty, .. }) => {
            println!("refused at {uncertainty:?}");
        }
        other => panic!("expected ClockQuality, got {other:?}"),
    }
    assert!(r.devs[0].clock.len() > before || r.devs[1].clock.len() > 24);
    // Nothing was armed or moved.
    let p = r.devs[0]
        .client
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap();
    assert_eq!((p.moving, p.stream_ticks), (false, 0));
}

#[test]
fn keepalive_parameters_are_validated() {
    use kiseki_host::trigger::Keepalive;
    let mut r = relayed_rig();
    for (i, t) in [(0, 50), (10, 0), (10, 10), (20, 10)] {
        let mut mv = TriggeredMove::new(
            GroupRef { group: 1, seq: 1 },
            members(0, &[0], &homing_move(300)),
            trigger_on(1),
        );
        mv.keepalive = Keepalive {
            interval: Duration::from_millis(i),
            timeout: Duration::from_millis(t),
        };
        assert!(
            matches!(
                run(&mv, &mut r.devs, Some(&r.hub)),
                Err(HostError::Invalid(_))
            ),
            "{i}/{t}"
        );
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
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    assert!(rep.stops.is_empty());
    assert_eq!(rep.motors[0].final_position, rep.motors[0].planned_end);
    assert!(r.devs[0].client.clear_fault().unwrap().is_none());
}

#[test]
fn abort_stops_the_approach_and_disarms() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, i64::MAX);
    // A long approach (tens of seconds) that never triggers.
    let segs = homing_move(2_000_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 9 },
        members(0, &[0], &segs),
        trigger_on(1),
    );
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    mv.abort = Some(flag.clone());
    let setter = {
        let f = flag.clone();
        let c = r.clock.clone();
        r.clock
            .spawn("abort", move || {
                c.sleep(Duration::from_millis(300));
                f.store(true, std::sync::atomic::Ordering::Relaxed);
                c.now()
            })
            .unwrap()
    };
    let r0 = run(&mv, &mut r.devs, Some(&r.hub));
    let returned = r.clock.now();
    let set_at = setter.join().unwrap();
    assert!(matches!(r0, Err(HostError::Aborted)), "{r0:?}");
    let lag = returned.saturating_duration_since(set_at);
    // Seen at the next pass of the wait loop (a 0.5 ms pump per device),
    // then the stop and disarm round trips (3 ms and 2 ms links).
    println!("abort returned {lag:?} after the flag");
    assert!(lag <= Duration::from_millis(10), "abort took {lag:?}");
    // Stopped and disarmed on every involved device.
    let p = wait_idle(&mut r, 0, 0);
    assert!(!p.moving);
    assert!(u64::from(p.stream_ticks) < 2_000_000);
    for d in 0..2 {
        let l = r.devs[d].client.request::<GroupListEp>(&()).unwrap();
        assert!(l.armings.iter().all(Option::is_none), "{l:?}");
    }
    for d in &mut r.devs {
        let _ = d.client.clear_fault();
    }
}

#[test]
fn already_triggered_at_arm_moves_nothing() {
    let mut r = relayed_rig();
    r.sims[1].set_input(0, InputSource::Level(true));
    let segs = homing_move(1000);
    let g = GroupRef { group: 1, seq: 3 };
    let mv = TriggeredMove::new(g, members(0, &[0], &segs), trigger_on(1));
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
    assert_eq!(rep.outcome, Outcome::AlreadyTriggered);
    assert_eq!(rep.motors[0].final_position, rep.motors[0].start_position);
    // Everything was disarmed: the same motors can home again.
    r.sims[1].set_input(0, InputSource::Level(false));
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 4 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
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
    let clk = r.clock.clone();
    let t0 = clk.now();
    let rep = std::thread::scope(|s| {
        let sim1 = &r.sims[1];
        let sim0 = &r.sims[0];
        let h = clk
            .spawn_scoped(s, "mute", move || {
                // Mid-move (not on a timer: arming may first re-sync clocks).
                wait_moved(sim0, 500);
                sim1.mute(true);
            })
            .unwrap();
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        rep
    });
    println!("{rep:#?} after {:?}", clk.elapsed(t0));
    match rep.outcome {
        Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
        o => panic!("expected keepalive fault, got {o:?}"),
    }
    assert_eq!(rep.stops[0].cause, StopCause::KeepaliveLost);
    assert_eq!(rep.unreachable, [1]);
    let m = rep.motors[0];
    assert!(m.final_position < m.planned_end);
    // What the motor device saw: the relayed alives it took, the
    // last one a keepalive timeout before the deadline, the stop at the
    // first motion tick past it; kept by the client for the fault's log.
    let s = r.devs[0].client.take_keepalive_lost().unwrap();
    let rate = r.devs[0].clock.rate;
    let keepalive = (mv.keepalive.timeout.as_secs_f64() * rate).ceil() as u32;
    let mt = r.devs[0].info.caps.motion_tick_ticks;
    assert_eq!(s.group, mv.group);
    assert!(s.alives >= 2, "{s:?}");
    assert_eq!(s.deadline.wrapping_sub(s.last_alive), keepalive);
    let late = s.tick.wrapping_sub(s.deadline) as i32;
    assert!(late > 0 && late <= mt as i32 * 2, "{s:?}");
    assert!(r.devs[0].client.take_keepalive_lost().is_none());
    // The relay's side, captured when the motor device's report was read:
    // every alive read from the sensor was written to it, the last ones
    // a keepalive timeout or more before the report, none late.
    let t = r.hub.take_keepalive_lost(0, mv.group).unwrap();
    println!("{t:?}");
    assert_eq!((t.source, t.targets.len(), t.targets[0].link), (1, 1, 0));
    let w = t.targets[0];
    assert!(t.alives_in >= 2 && w.alives_written == t.alives_in, "{t:?}");
    let ago = |i: Option<std::time::Instant>| t.at.saturating_duration_since(i.unwrap());
    assert!(ago(t.last_alive_in) >= mv.keepalive.timeout, "{t:?}");
    assert!(ago(w.last_write) >= mv.keepalive.timeout, "{t:?}");
    assert!(w.latency_max < Duration::from_millis(5), "{t:?}");
    assert!(t.alive_in_gap_max < mv.keepalive.timeout, "{t:?}");
    assert!(r.hub.take_keepalive_lost(0, mv.group).is_none());
    // A clean link: nothing lost on the way, every alive for its arming.
    let l = r.devs[0].client.request::<LinkStatsEp>(&()).unwrap();
    assert_eq!(l, LinkStats::default(), "{l:?}");
    let f = r.devs[0].client.clear_fault().unwrap().unwrap();
    assert_eq!(f.code, FaultCode::KeepaliveLost);
}

/// K-355: the device that holds only the sensor is halted from outside
/// mid-move, and its keepalive does not stop the motors before their end
/// (here a long timeout; on a machine, a halt in the last keepalive
/// timeout of the approach). The motors run to the planned end with no
/// trigger, but the report names the sensor device as having lost the
/// arming, so the caller does not take it for a healthy miss. A healthy
/// miss lists nothing.
#[test]
fn sensor_device_halted_mid_move_is_reported_as_lost_arming() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 5 },
        members(0, &[0], &homing_move(8000)),
        trigger_on(1),
    );
    mv.keepalive.timeout = Duration::from_secs(10);
    let rep = std::thread::scope(|s| {
        let sim1 = &r.sims[1];
        let sim0 = &r.sims[0];
        let h = r
            .clock
            .spawn_scoped(s, "halt", move || {
                wait_moved(sim0, 500);
                sim1.halt_device();
            })
            .unwrap();
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        rep
    });
    assert_eq!(rep.outcome, Outcome::NotTriggered, "{rep:#?}");
    assert_eq!(rep.motors[0].final_position, rep.motors[0].planned_end);
    assert_eq!(rep.lost_arming, [1], "{rep:#?}");
    // A healthy miss: the sensor device still held the arming.
    let mut mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 6 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    mv.keepalive.timeout = Duration::from_secs(10);
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    assert!(rep.lost_arming.is_empty(), "{rep:#?}");
    assert!(rep.unanswered.is_empty(), "{rep:#?}");
}

/// K-355 review finding 1: the sensor device goes silent at the very end
/// of a missed move (no keepalive stop: a long keepalive timeout here, so
/// that only host loss is measured). Its group list and its disarm both
/// time out; the motor device, on the shortest host-loss timeout a device
/// accepts (1 s), must keep hearing from the host meanwhile and keep its
/// drivers enabled. The report names the silent sensor device as
/// `unanswered` (finding 3), so a caller does not take it for a miss.
#[test]
fn a_silent_sensor_device_after_a_miss_does_not_release_the_motor_drivers() {
    let mut r = relayed_rig();
    r.devs[0]
        .client
        .host_timeout(Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)))
        .unwrap();
    endstop(&r, 1, 0, 100_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 5 },
        members(0, &[0], &homing_move(3000)),
        trigger_on(1),
    );
    mv.keepalive.timeout = Duration::from_secs(10);
    let rep = std::thread::scope(|s| {
        let sim1 = &r.sims[1];
        let sim0 = &r.sims[0];
        let h = r
            .clock
            .spawn_scoped(s, "mute", move || {
                wait_moved(sim0, 2995);
                sim1.mute(true);
            })
            .unwrap();
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        rep
    });
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::NotTriggered, "{rep:#?}");
    assert_eq!(rep.unreachable, [1], "{rep:#?}");
    assert_eq!(rep.unanswered, [1], "{rep:#?}");
    assert!(rep.lost_arming.is_empty(), "{rep:#?}");
    assert!(
        r.sims[0].outputs().enabled.iter().all(|&e| e),
        "drivers released: {:?}",
        r.sims[0].outputs().enabled
    );
    assert_eq!(r.devs[0].client.clear_fault().unwrap(), None);
}

/// K-355 delta review finding 4: the short group-list timeout on its
/// own. A sensor device silent at the end of a miss costs the list's
/// short timeout (`GROUP_LIST_TIMEOUT`, 50 ms) plus one disarm timeout
/// (500 ms) over the same healthy miss, not two client timeouts (less the
/// skipped post-move clock samples of the silent device).
#[test]
fn a_silent_sensor_device_costs_the_short_list_timeout_and_one_disarm_timeout() {
    let one = |mute: bool| -> (Duration, TriggeredReport) {
        let mut r = relayed_rig();
        endstop(&r, 1, 0, 100_000);
        let mut mv = TriggeredMove::new(
            GroupRef { group: 2, seq: 5 },
            members(0, &[0], &homing_move(3000)),
            trigger_on(1),
        );
        mv.keepalive.timeout = Duration::from_secs(10);
        let clk = r.clock.clone();
        std::thread::scope(|s| {
            let sim1 = &r.sims[1];
            let sim0 = &r.sims[0];
            let h = r
                .clock
                .spawn_scoped(s, "mute", move || {
                    wait_moved(sim0, 2995);
                    sim1.mute(mute);
                })
                .unwrap();
            let t0 = clk.now();
            let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
            let took = clk.elapsed(t0);
            h.join().unwrap();
            (took, rep)
        })
    };
    let (healthy, rep) = one(false);
    assert!(rep.unanswered.is_empty(), "{rep:#?}");
    let (silent, rep) = one(true);
    assert_eq!(rep.unanswered, [1], "{rep:#?}");
    let extra = silent.saturating_sub(healthy);
    println!("healthy {healthy:?}, silent {silent:?}, extra {extra:?}");
    let list = kiseki_host::trigger::GROUP_LIST_TIMEOUT;
    let disarm = Duration::from_millis(500);
    assert!(
        extra > disarm - list && extra < disarm + list + Duration::from_millis(30),
        "extra {extra:?}: expected the list's {list:?} plus one disarm timeout"
    );
}

/// The disarm's worst case before K-355 too: two devices of the move (the
/// sensor device and a motor device) go silent at the end, so the wait's
/// position read and two disarms time out in a row (1.5 s). A device
/// outside the move (1 s host-loss timeout) gets no group stop or disarm
/// and must keep hearing from the host through the lifelines.
#[test]
fn two_silent_devices_at_the_disarm_do_not_release_the_others_drivers() {
    let mut r = rig(
        &[75.0, -120.0, 40.0, -30.0],
        &[
            (Duration::from_micros(1500), Duration::from_micros(1500)),
            (Duration::from_micros(1000), Duration::from_micros(1000)),
            (Duration::from_micros(1200), Duration::from_micros(1200)),
            (Duration::from_micros(1100), Duration::from_micros(1100)),
        ],
    );
    for d in [0, 3] {
        r.devs[d]
            .client
            .host_timeout(Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)))
            .unwrap();
    }
    endstop(&r, 1, 0, 100_000);
    // Device 2 first: its position read comes before device 0's.
    let mut motors = members(2, &[0], &homing_move(3000));
    motors.extend(members(0, &[0], &homing_move(3000)));
    let mut mv = TriggeredMove::new(GroupRef { group: 2, seq: 7 }, motors, trigger_on(1));
    mv.keepalive.timeout = Duration::from_secs(10);
    let res = std::thread::scope(|s| {
        let sim1 = &r.sims[1];
        let sim2 = &r.sims[2];
        let sim0 = &r.sims[0];
        let h = r
            .clock
            .spawn_scoped(s, "mute", move || {
                wait_moved(sim0, 2995);
                sim1.mute(true);
                sim2.mute(true);
            })
            .unwrap();
        let res = run(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        res
    });
    println!("{res:#?}");
    assert!(matches!(res, Err(HostError::Timeout(_))), "{res:#?}");
    for d in [0, 3] {
        assert!(
            r.sims[d].outputs().enabled.iter().all(|&e| e),
            "device {d} drivers released: {:?}",
            r.sims[d].outputs().enabled
        );
        assert_eq!(r.devs[d].client.clear_fault().unwrap(), None, "device {d}");
    }
}

/// One run of the silent-device sweep (K-355 delta review finding 1):
/// three devices on the relayed rig's links (1.5, 1.0, 1.2 ms each way),
/// a 3000-µstep miss of motor 0 on device 0 with the trigger on `sensor`
/// (1: relayed, device 2 outside the move; 0: local, devices 1 and 2
/// outside), keepalive 10 s (host loss alone is measured). Device 0 goes
/// silent `off` after its motor reached 2990 µsteps: just before or after
/// the wait's last position poll, its disarm or the read-back. Every
/// other device runs the shortest host-loss timeout (1 s). Returns, per
/// other device, whether its drivers stayed enabled and its fault. Swept
/// over 52 to 62 ms in 0.4 ms steps: on this rig, before the fix, every
/// instant from 54.0 to 60.4 ms released the others' drivers (relayed: a
/// timed-out disarm, then a read-back of the same device; local: also the
/// group list first).
fn silent_after_wait(sensor: usize, off: Duration) -> Vec<(usize, bool, Option<Fault>)> {
    let mut r = rig(
        &[75.0, -120.0, 40.0],
        &[
            (Duration::from_micros(1500), Duration::from_micros(1500)),
            (Duration::from_micros(1000), Duration::from_micros(1000)),
            (Duration::from_micros(1200), Duration::from_micros(1200)),
        ],
    );
    for d in [1, 2] {
        r.devs[d]
            .client
            .host_timeout(Some(HostTimeout::Millis(HOST_TIMEOUT_MIN_MS)))
            .unwrap();
    }
    endstop(&r, sensor, 0, 100_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 2, seq: 5 },
        members(0, &[0], &homing_move(3000)),
        trigger_on(sensor),
    );
    mv.keepalive.timeout = Duration::from_secs(10);
    let res = std::thread::scope(|s| {
        let sim0 = &r.sims[0];
        let h = r
            .clock
            .spawn_scoped(s, "mute", move || {
                wait_moved(sim0, 2990);
                sim0.time().sleep(off);
                sim0.mute(true);
            })
            .unwrap();
        let res = run(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        res
    });
    // Read right when `run` returned: a host loss seen here happened
    // inside it.
    let enabled: Vec<bool> = [1, 2]
        .iter()
        .map(|&d| r.sims[d].outputs().enabled.iter().all(|&e| e))
        .collect();
    println!(
        "off {:.1} ms: {}",
        off.as_secs_f64() * 1e3,
        match &res {
            Ok(rep) => format!("{:?}", rep.outcome),
            Err(e) => format!("{e:?}"),
        }
    );
    [1, 2]
        .iter()
        .zip(enabled)
        .map(|(&d, en)| (d, en, r.devs[d].client.clear_fault().unwrap()))
        .collect()
}

fn silent_sweep(sensor: usize, from_us: u64, to_us: u64) {
    let mut bad = Vec::new();
    for off in (from_us..=to_us).step_by(400) {
        for (d, en, f) in silent_after_wait(sensor, Duration::from_micros(off)) {
            if !en || f.is_some() {
                bad.push(format!("off {off} us: device {d} enabled {en} fault {f:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Relayed: the motor device goes silent around the end of the wait; the
/// sensor device and the device outside the move keep their drivers.
#[test]
fn a_motor_device_silent_after_the_wait_does_not_release_the_others() {
    silent_sweep(1, 52_000, 62_000);
}

/// Local: the device with the sensor and the motors goes silent around the
/// end of the wait (group list, disarm and read-back all time out on it);
/// the devices outside the move keep their drivers.
#[test]
fn a_local_device_silent_after_the_wait_does_not_release_the_others() {
    silent_sweep(0, 52_000, 62_000);
}

/// K-355 delta review finding 2: the sensor device's link slows to 26 to
/// 40 ms each way halfway through a missed move (a busy hub), with the
/// machine's keepalive (10 ms / 50 ms, which still holds). Its group list
/// misses its short timeout, judged by the round trips from before the
/// move, but answers before the disarm ack: a healthy miss, neither
/// `unanswered` nor `lost_arming`.
#[test]
fn a_sensor_link_that_slows_mid_move_is_a_healthy_miss() {
    for d_ms in [26u64, 30, 35, 40] {
        let mut r = relayed_rig();
        endstop(&r, 1, 0, 100_000);
        let mv = TriggeredMove::new(
            GroupRef { group: 2, seq: 5 },
            members(0, &[0], &homing_move(3000)),
            trigger_on(1),
        );
        let (down, up) = (r.delays[1].0.clone(), r.delays[1].1.clone());
        let rep = std::thread::scope(|s| {
            let sim0 = &r.sims[0];
            let h = r
                .clock
                .spawn_scoped(s, "slow", move || {
                    wait_moved(sim0, 1500);
                    down.set(Duration::from_millis(d_ms));
                    up.set(Duration::from_millis(d_ms));
                })
                .unwrap();
            let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
            h.join().unwrap();
            rep
        });
        println!(
            "{d_ms} ms: {:?} unanswered {:?}",
            rep.outcome, rep.unanswered
        );
        assert_eq!(rep.outcome, Outcome::NotTriggered, "{d_ms} ms: {rep:#?}");
        assert!(rep.unanswered.is_empty(), "{d_ms} ms: {rep:#?}");
        assert!(rep.lost_arming.is_empty(), "{d_ms} ms: {rep:#?}");
        assert!(rep.unreachable.is_empty(), "{d_ms} ms: {rep:#?}");
    }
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
    let clk = r.clock.clone();
    let rep = std::thread::scope(|s| {
        let hub = &r.hub;
        let sim0 = &r.sims[0];
        let h = clk
            .spawn_scoped(s, "relay-off", move || {
                wait_moved(sim0, 500);
                hub.set_relay_enabled(false);
            })
            .unwrap();
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        rep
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
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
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
    let mut probe = kiseki_host::motion::Mirror::new(0);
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
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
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

// ---------------------------------------------------------------- lossy relay
// Regression tests from the review of the relayed path.

use kiseki_host::relay::HubLink as RigLink;
use kiseki_link::mem::MemError;
use kiseki_link::vlink::{VirtualLink as MemLink, VirtualTx as MemTx};
use kiseki_link::{BlockingLink, Link, LinkTx, SplitLink};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// A link that drops the next `drop_stops` `group/stop` messages sent on
/// it (`u32::MAX` = all).
struct Lossy {
    inner: MemLink,
    drop_stops: Arc<AtomicU32>,
}
struct LossyTx {
    inner: MemTx,
    drop_stops: Arc<AtomicU32>,
}
impl LinkTx for LossyTx {
    type Error = MemError;
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        if let Ok((h, _)) = split(msg)
            && h.key == GroupStopTopic::TOPIC_ID
        {
            let n = self.drop_stops.load(Ordering::Relaxed);
            if n > 0 {
                if n != u32::MAX {
                    self.drop_stops.store(n - 1, Ordering::Relaxed);
                }
                return Ok(());
            }
        }
        self.inner.send(msg)
    }
}
impl Link for Lossy {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
        self.inner.send(m)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, MemError> {
        self.inner.try_recv(b)
    }
}
impl BlockingLink for Lossy {
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
        self.inner.recv_timeout(b, t)
    }
}
impl SplitLink for Lossy {
    type Tx = LossyTx;
    type Rx = <MemLink as SplitLink>::Rx;
    fn split(self) -> (LossyTx, Self::Rx) {
        let (tx, rx) = self.inner.split();
        (
            LossyTx {
                inner: tx,
                drop_stops: self.drop_stops,
            },
            rx,
        )
    }
}

/// Two devices (motors on 0, sensor on 1), device 0's link lossy for
/// stops, ticks starting at `base`.
fn rig_lossy(base: u32, drop_stops: u32) -> (Vec<Device<RigLink>>, Vec<SimHandle>, Hub) {
    let flag = Arc::new(AtomicU32::new(drop_stops));
    let clock = World::new(u64::from(base));
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut links = Vec::new();
    for (i, (drift, us)) in [(75.0, 1500u64), (-120.0, 1000)].iter().enumerate() {
        let (h, d) = link_pair(&clock, 255, i as u64);
        h.delay_handle().set(Duration::from_micros(*us));
        d.delay_handle().set(Duration::from_micros(*us));
        sims.push(spawn_virtual(
            d,
            SimConfig {
                drift_ppm: *drift,
                initial_tick: base.wrapping_add(3000 * i as u32),
                ..SimConfig::default()
            },
        ));
        if i == 0 {
            links.push(
                hub.attach(Lossy {
                    inner: h,
                    drop_stops: flag.clone(),
                })
                .unwrap(),
            );
        } else {
            links.push(hub.attach(h).unwrap());
        }
    }
    let devs = links
        .into_iter()
        .map(|l| enabled(Device::connect(Client::new(l), 24).unwrap()))
        .collect();
    (devs, sims, hub)
}

fn lossy_endstop(sims: &[SimHandle], at: i64) {
    sims[1].set_input(
        0,
        InputSource::Motor {
            outputs: sims[0].outputs_handle(),
            clock: sims[0].clock(),
            motor: 0,
            steps: at,
            above: true,
        },
    );
}

#[test]
fn every_stop_lost_ends_in_keepalive_fault_not_end_of_travel() {
    let (mut devs, sims, hub) = rig_lossy(0xC000_0000, u32::MAX);
    lossy_endstop(&sims, 2000);
    let mv = TriggeredMove::new(
        GroupRef { group: 3, seq: 1 },
        members(0, &[0, 1], &homing_move(8000)),
        trigger_on(1),
    );
    let rep = run_ok(&mv, &mut devs, Some(&hub));
    println!(
        "{:?} final {}",
        rep.outcome,
        usteps(rep.motors[0].final_position)
    );
    match rep.outcome {
        Outcome::Fault(f) => assert_eq!(f.code, FaultCode::KeepaliveLost),
        o => panic!("expected keepalive fault, got {o:?}"),
    }
    // Stopped by the keepalive (50 ms) after the trigger, far from 8000.
    assert!(usteps(rep.motors[0].final_position) < 3000);
    assert!(devs[0].client.clear_fault().unwrap().is_some());
}

#[test]
fn lost_first_stop_is_resent() {
    let (mut devs, sims, hub) = rig_lossy(0xC000_0000, 1);
    lossy_endstop(&sims, 2000);
    let mv = TriggeredMove::new(
        GroupRef { group: 3, seq: 2 },
        members(0, &[0], &homing_move(8000)),
        trigger_on(1),
    );
    let rep = run_ok(&mv, &mut devs, Some(&hub));
    println!("{rep:#?}");
    assert_eq!(rep.outcome, Outcome::Triggered);
    assert_eq!(rep.stops[0].cause, StopCause::StopMessage);
    // Trigger at 2000; the stop goes out on the first reader pass at least
    // 5 ms (STOP_RESEND) after the lost one (readers pass every 2 ms or on
    // input): sensor->host 1 ms + 5..7 ms + host->motor 1.5 ms, at 1
    // usteps per 50 us motion tick: 150..190 usteps of travel.
    let f = usteps(rep.motors[0].final_position);
    println!("final {f}");
    assert!((2150..=2193).contains(&f), "final {f}");
    assert!(devs[0].client.clear_fault().unwrap().is_none());
}

#[test]
fn error_after_queuing_stops_started_motors() {
    let (mut devs, sims, hub) = rig_lossy(0xC000_0000, 0);
    sims[1].set_input(0, InputSource::Level(false));
    let good = homing_move(8000);
    // Motor 1's last segment does not end at rest: the device rejects it
    // after motor 0's whole move is queued.
    let mut bad = homing_move(8000);
    bad[2] = segment_from_poly(V, 0.0, 0.0, 100);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 3, seq: 3 },
        vec![
            MotorMove {
                device: 0,
                motor: 0,
                segments: good,
            },
            MotorMove {
                device: 0,
                motor: 1,
                segments: bad,
            },
        ],
        trigger_on(1),
    );
    // Short lead: motor 0 starts while motor 1 is still being queued
    // (1.5 ms each way per request), so the error comes mid-move.
    mv.lead = Duration::from_millis(12);
    let e = run(&mv, &mut devs, Some(&hub)).unwrap_err();
    println!("err {e:?}");
    assert!(matches!(
        e,
        HostError::Enqueue(EnqueueError::EndNotAtRest | EnqueueError::StartInPast)
    ));
    devs[0].client.clock().sleep(Duration::from_millis(100));
    let p = devs[0]
        .client
        .request::<Position>(&GetPosition { motor: 0 })
        .unwrap()
        .unwrap();
    println!("motor 0 after the error: stream_ticks {}", p.stream_ticks);
    assert!(!p.moving, "motor 0 must not keep running after an error");
    // Disarmed: the next move works.
    mv.group.seq = 4;
    mv.motors.truncate(1);
    mv.lead = Duration::from_millis(100);
    mv.motors[0].segments = homing_move(300);
    assert_eq!(
        run_ok(&mv, &mut devs, Some(&hub)).outcome,
        Outcome::NotTriggered
    );
}

#[test]
fn reference_holds_across_tick_wrap() {
    // Start ticks just below 2^32 so the device counters wrap during the
    // move or between trigger and stop.
    for k in [10u32, 14, 18] {
        let base = 0u32.wrapping_sub(k * 100_000);
        let (mut devs, sims, hub) = rig_lossy(base, 0);
        lossy_endstop(&sims, 2000);
        let mv = TriggeredMove::new(
            GroupRef {
                group: 3,
                seq: k as u8,
            },
            members(0, &[0], &homing_move(4000)),
            trigger_on(1),
        );
        let rep = run_ok(&mv, &mut devs, Some(&hub));
        let (tt, ts) = sims[1].input_truth(0).unwrap().motor.unwrap();
        let m = &rep.motors[0];
        let truth_ext = devs[0].clock.extend_near(tt, devs[0].client.clock().now()) as f64;
        let terr = (m.trigger_tick.unwrap() - truth_ext) / devs[0].clock.rate * 1e6;
        let perr = usteps(m.at_trigger.unwrap()) - ts;
        println!(
            "k={k} start={:#x} tick_err={terr:+.1}us pos_err={perr}",
            m.start_tick
        );
        assert_eq!(rep.outcome, Outcome::Triggered);
        assert!((perr.abs() as f64) <= m.at_trigger_uncertainty.unwrap() + 3.0);
    }
}

#[test]
fn stale_stopped_arming_is_reset_by_the_next_move() {
    let (mut devs, sims, hub) = rig_lossy(0xC000_0000, 0);
    sims[0].set_input(0, InputSource::Level(false));
    let g = GroupRef { group: 5, seq: 1 };
    // Leftover: joined and stopped, never disarmed.
    devs[0]
        .client
        .request::<GroupJoinEp>(&GroupJoin {
            group: g,
            motors: 1,
            keepalive_ticks: 0,
        })
        .unwrap()
        .unwrap();
    devs[0].client.send_topic::<GroupStopTopic>(&g).unwrap();
    devs[0].client.clock().sleep(Duration::from_millis(20));
    let mv = TriggeredMove::new(g, members(0, &[0], &homing_move(2000)), trigger_on(0));
    let rep = run_ok(&mv, &mut devs, Some(&hub));
    // The move really ran (it is not reported as a phantom NotTriggered).
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    assert_eq!(rep.motors[0].final_position, rep.motors[0].planned_end);
}

// ---------------------------------------------------------------- second review

/// Known limit, as a test: a constant asymmetry between a link's two
/// directions (here 1.5 ms down, 1.0 ms up) biases the clock offset by half
/// the asymmetry. No round trip shows it, so the stated uncertainty does not
/// cover it.
#[test]
fn asymmetric_link_bias_is_half_the_asymmetry_and_not_covered() {
    let clock = World::new(4);
    let (h, d) = link_pair(&clock, 255, 0);
    h.delay_handle().set(Duration::from_micros(1500));
    d.delay_handle().set(Duration::from_micros(1000));
    let sim = spawn_virtual(d, SimConfig::default());
    let dev = enabled(Device::connect(Client::new(h), 24).unwrap());
    let now = clock.now();
    let est = dev.clock.tick_at_f64(now);
    let truth = dev.clock.extend_near(sim.device_now(), now) as f64;
    let err_us = (est - truth) / dev.clock.rate * 1e6;
    let u_us = dev.clock.uncertainty(now).as_secs_f64() * 1e6;
    println!("asymmetric link: offset error {err_us:+.3} us, stated {u_us:.3} us");
    // The device reads its clock 1.5 ms after the send, the host assumes
    // the midpoint (1.25 ms): the model runs exactly 250 us ahead, up to
    // the tick quantisation (0.1 us at 10 MHz) of each sample.
    assert!((err_us - 250.0).abs() < 0.5, "error {err_us}");
    // Without jitter every round trip is the same: the stated uncertainty
    // is (close to) zero and does not cover the bias.
    assert!(err_us.abs() > u_us, "the bias is invisible to the bound");
}

/// Drops the next `n` `Triggered` messages from the sensor to the host
/// (`u32::MAX` = all).
struct DropTrigRx {
    inner: <MemLink as SplitLink>::Rx,
    n: Arc<AtomicU32>,
}
impl kiseki_link::LinkRx for DropTrigRx {
    type Error = MemError;
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
        let r = self.inner.recv_timeout(b, t)?;
        if let Some(len) = r
            && let Ok((h, _)) = split(&b[..len])
            && h.key == TriggeredTopic::TOPIC_ID
        {
            let n = self.n.load(Ordering::Relaxed);
            if n > 0 {
                if n != u32::MAX {
                    self.n.store(n - 1, Ordering::Relaxed);
                }
                return Ok(None);
            }
        }
        Ok(r)
    }
}
struct SensLossy {
    inner: MemLink,
    n: Arc<AtomicU32>,
}
impl Link for SensLossy {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
        self.inner.send(m)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, MemError> {
        self.inner.try_recv(b)
    }
}
impl BlockingLink for SensLossy {
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
        self.inner.recv_timeout(b, t)
    }
}
impl SplitLink for SensLossy {
    type Tx = MemTx;
    type Rx = DropTrigRx;
    fn split(self) -> (MemTx, DropTrigRx) {
        let (tx, rx) = self.inner.split();
        (
            tx,
            DropTrigRx {
                inner: rx,
                n: self.n,
            },
        )
    }
}

fn run_drop_trig(drop: u32) -> (Outcome, i64) {
    let flag = Arc::new(AtomicU32::new(0));
    let clock = World::new(u64::from(drop));
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut links = Vec::new();
    for (i, (drift, us)) in [(75.0, 1500u64), (-120.0, 1000)].iter().enumerate() {
        let (h, d) = link_pair(&clock, 255, i as u64);
        h.delay_handle().set(Duration::from_micros(*us));
        d.delay_handle().set(Duration::from_micros(*us));
        sims.push(spawn_virtual(
            d,
            SimConfig {
                drift_ppm: *drift,
                initial_tick: 0xC000_0000u32.wrapping_add(3000 * i as u32),
                ..SimConfig::default()
            },
        ));
        if i == 1 {
            links.push(
                hub.attach(SensLossy {
                    inner: h,
                    n: flag.clone(),
                })
                .unwrap(),
            );
        } else {
            links.push(hub.attach(h).unwrap());
        }
    }
    let mut devs: Vec<Device<RigLink>> = links
        .into_iter()
        .map(|l| enabled(Device::connect(Client::new(l), 24).unwrap()))
        .collect();
    lossy_endstop(&sims, 2000);
    flag.store(drop, Ordering::Relaxed);
    let mv = TriggeredMove::new(
        GroupRef { group: 3, seq: 5 },
        members(0, &[0], &homing_move(8000)),
        trigger_on(1),
    );
    let rep = run_ok(&mv, &mut devs, Some(&hub));
    let f = usteps(rep.motors[0].final_position);
    println!("drop {drop}: {:?} final {f}", rep.outcome);
    (rep.outcome, f)
}

#[test]
fn lost_triggered_once_is_recovered_by_the_repeat() {
    let (o, f) = run_drop_trig(1);
    assert_eq!(o, Outcome::Triggered);
    // One repeat interval (10 ms host) late: about 50 µsteps more.
    assert!(f < 2300, "final {f}");
}

#[test]
fn lost_triggered_twice_still_stops() {
    let (o, f) = run_drop_trig(3);
    assert_eq!(o, Outcome::Triggered);
    assert!(f < 3000, "final {f}");
}

#[test]
fn every_triggered_lost_ends_in_keepalive_fault() {
    let (o, f) = run_drop_trig(u32::MAX);
    assert!(matches!(o, Outcome::Fault(f) if f.code == FaultCode::KeepaliveLost));
    assert!(f < 3500, "final {f}");
}

#[test]
fn leftover_arming_is_recovered_before_the_next_move() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    // A move whose disarm was lost: (1, 7) still held, motors idle.
    let old = GroupRef { group: 1, seq: 7 };
    r.devs[0]
        .client
        .request::<GroupJoinEp>(&GroupJoin {
            group: old,
            motors: 0b011,
            keepalive_ticks: 1000,
        })
        .unwrap()
        .unwrap();
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 8 },
        members(0, &[0], &homing_move(300)),
        trigger_on(1),
    );
    let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
    assert_eq!(rep.recovered, [(0, old)]);
    assert_eq!(rep.outcome, Outcome::NotTriggered);
}

/// Members still moving at the hard deadline: the motor devices get a
/// stop before any disarm (review of ksk-38qu, finding 6: with the sensor
/// device disarmed first, their stop otherwise waited behind the sensor's
/// disarm, a full request timeout if the sensor had gone silent), so they
/// record a stop message, not the disarm.
#[test]
fn members_still_moving_at_the_hard_deadline_are_reported() {
    let mut r = relayed_rig();
    endstop(&r, 1, 0, 100_000);
    let mut mv = TriggeredMove::new(
        GroupRef { group: 6, seq: 1 },
        members(0, &[0], &homing_move(2000)),
        trigger_on(1),
    );
    mv.keepalive.timeout = Duration::from_secs(10);
    let clk = r.clock.clone();
    let rep = std::thread::scope(|s| {
        let sim0 = &r.sims[0];
        let h = clk
            .spawn_scoped(s, "freeze", move || {
                wait_moved(sim0, 300);
                // The motor device's time stops: its stream never ends.
                sim0.freeze_clock(true);
            })
            .unwrap();
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        h.join().unwrap();
        rep
    });
    r.sims[0].freeze_clock(false);
    assert_eq!(rep.outcome, Outcome::StoppedAtDeadline);
    assert_eq!(rep.stops[0].cause, StopCause::StopMessage);
}

/// Sets `flag` when a `group/disarm` request is sent on the link.
struct DisarmWatch {
    inner: MemLink,
    flag: Arc<std::sync::atomic::AtomicBool>,
}
struct DisarmWatchTx {
    inner: MemTx,
    flag: Arc<std::sync::atomic::AtomicBool>,
}
impl LinkTx for DisarmWatchTx {
    type Error = MemError;
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        if let Ok((h, _)) = split(msg)
            && h.key == GroupDisarmEp::REQ_ID
        {
            self.flag.store(true, Ordering::SeqCst);
        }
        self.inner.send(msg)
    }
}
impl Link for DisarmWatch {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
        self.inner.send(m)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, MemError> {
        self.inner.try_recv(b)
    }
}
impl BlockingLink for DisarmWatch {
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
        self.inner.recv_timeout(b, t)
    }
}
impl SplitLink for DisarmWatch {
    type Tx = DisarmWatchTx;
    type Rx = <MemLink as SplitLink>::Rx;
    fn split(self) -> (DisarmWatchTx, Self::Rx) {
        let (tx, rx) = self.inner.split();
        (
            DisarmWatchTx {
                inner: tx,
                flag: self.flag,
            },
            rx,
        )
    }
}

/// ksk-38qu: a trigger in the gap between the end of the wait loop and the
/// disarm. The sensor's input closes the moment the host sends the first
/// `group/disarm` (to any device), after the members have finished their
/// travel: an eddy probe resting at its trigger height, crossing it by
/// noise. Disarming the motor device first let the relayed stop reach it
/// with no arming left (`StopUnconfirmed([0])`). The sensor is disarmed
/// first now: a trigger that fires before its disarm is in front of the
/// disarm ack on the sensor's link, so the relay has queued the stop to the
/// motor device before the host sends that device's disarm, and the motor
/// device records a real stop (`StopMessage`, motors at rest). Both link
/// orders of delay.
#[test]
fn trigger_between_the_wait_and_the_disarm_is_a_confirmed_stop() {
    for (motor_us, sensor_us) in [(1500u64, 1000u64), (500, 4000), (4000, 500)] {
        let clock = World::new(motor_us + sensor_us);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut hub = Hub::new();
        let mut sims = Vec::new();
        let mut links = Vec::new();
        for (i, (drift, us)) in [(75.0, motor_us), (-120.0, sensor_us)].iter().enumerate() {
            let (h, d) = link_pair(&clock, 255, i as u64);
            h.delay_handle().set(Duration::from_micros(*us));
            d.delay_handle().set(Duration::from_micros(*us));
            sims.push(spawn_virtual(
                d,
                SimConfig {
                    drift_ppm: *drift,
                    initial_tick: 0xC000_0000u32.wrapping_add(3000 * i as u32),
                    ..SimConfig::default()
                },
            ));
            links.push(
                hub.attach(DisarmWatch {
                    inner: h,
                    flag: flag.clone(),
                })
                .unwrap(),
            );
        }
        let mut devs: Vec<Device<RigLink>> = links
            .into_iter()
            .map(|l| enabled(Device::connect(Client::new(l), 24).unwrap()))
            .collect();
        let f = flag.clone();
        sims[1].set_input(
            0,
            InputSource::Custom(kiseki_sim::InputFn(Arc::new(move || {
                f.load(Ordering::SeqCst)
            }))),
        );
        let mv = TriggeredMove::new(
            GroupRef { group: 7, seq: 1 },
            members(0, &[0, 1], &homing_move(1000)),
            trigger_on(1),
        );
        let rep = run_ok(&mv, &mut devs, Some(&hub));
        println!(
            "links {motor_us}/{sensor_us} us: {:?}, stops {:?}",
            rep.outcome, rep.stops
        );
        assert!(flag.load(Ordering::SeqCst));
        assert_eq!(rep.outcome, Outcome::Triggered, "{motor_us}/{sensor_us}");
        assert_eq!(rep.stops.len(), 1);
        assert_eq!(
            (rep.stops[0].device, rep.stops[0].cause),
            (0, StopCause::StopMessage)
        );
        for m in &rep.motors {
            // At rest: the whole travel was done before the trigger.
            assert_eq!(m.final_position, m.planned_end);
        }
        assert!(devs[0].client.clear_fault().unwrap().is_none());
        assert!(devs[1].client.clear_fault().unwrap().is_none());
    }
}

/// K-793 review finding 1: a digital trigger on a device whose own member
/// lags, with another member on a second, on-time device. The device
/// stamps the trigger at its lagging member's stepped-out position, so the
/// on-time device's reference (mapped from that tick) is off by the lag:
/// the report must refuse it (`late_steps`) whenever that can happen.
#[test]
fn sensor_device_lag_is_refused_when_members_span_devices() {
    let hz = kiseki_sim::SIM_TICK_HZ;
    let mut refused = 0;
    for at in (500..3800).step_by(300) {
        let mut r = relayed_rig();
        r.sims[0].set_input(
            0,
            InputSource::Motor {
                outputs: r.sims[1].outputs_handle(),
                clock: r.sims[1].clock(),
                motor: 0,
                steps: at,
                above: true,
            },
        );
        r.sims[0].starve_motion(hz / 10, hz / 25);
        let segs = homing_move(4000);
        let mut ms = members(1, &[0], &segs);
        ms.extend(members(0, &[0], &segs));
        let mv = TriggeredMove::new(GroupRef { group: 3, seq: 9 }, ms, trigger_on(0));
        let rep = run_ok(&mv, &mut r.devs, Some(&r.hub));
        assert_eq!(rep.outcome, Outcome::Triggered);
        let (_, truth_steps) = r.sims[0].input_truth(0).unwrap().motor.unwrap();
        let err = usteps(rep.motors[0].at_trigger.unwrap()) - truth_steps;
        match rep.late_steps {
            Some(l) => {
                assert_eq!(l.device, 0, "switch at {at}");
                assert_eq!(rep.step_lags, [(0, l.lag)], "switch at {at}");
                refused += 1;
            }
            None => assert!(
                err.abs() <= 5,
                "switch at {at}: device 1 reference off by {err} usteps with no refusal"
            ),
        }
    }
    assert!(refused > 0, "the starved sensor device was never refused");
}

/// Fires the sensor right before a chosen `motion/start` request leaves the
/// host: when armed, it lets `skip` starts pass, waits `pre` of virtual
/// time, then raises `level` (the sensor's input) and waits `hold` before
/// it hands the next start to the hub. The sensor fires in that wait and
/// the relay writes its stop to the motor device first, so the start
/// reaches a device whose group is already stopped. Sits above the hub
/// (the client's link): the waits take no hub lock.
///
/// With `inject` set it instead holds off the device's motion context
/// (`starve`), sends the chosen start at once, raises `level` and writes
/// the group's stop itself right behind the start on the same link. The
/// device's link side accepts the start; the motion context, let run again
/// once both have arrived (the client's wait for the reply, which leaves
/// with the motion tick), takes the stop in first and drops the start
/// before taking it up. (The virtual device otherwise
/// runs its motion context on every datagram, so it would take the start
/// up before the stop arrives.)
struct FireBeforeStart {
    inner: RigLink,
    plan: Arc<FirePlan>,
    /// This link starved its device's motion context: let it go once the
    /// start and the stop have arrived.
    starving: bool,
}

#[derive(Default)]
struct FirePlan {
    armed: std::sync::atomic::AtomicBool,
    skip: AtomicU32,
    level: Arc<std::sync::atomic::AtomicBool>,
    pre: std::sync::Mutex<Duration>,
    inject: std::sync::Mutex<Option<GroupRef>>,
    /// The motor device, for `inject` (its motion context is held off).
    starve: std::sync::Mutex<Option<Arc<SimHandle>>>,
}

impl FirePlan {
    fn arm(&self, skip: u32) {
        self.arm_with(skip, Duration::ZERO, None);
    }

    fn arm_with(&self, skip: u32, pre: Duration, inject: Option<GroupRef>) {
        *self.pre.lock().unwrap() = pre;
        *self.inject.lock().unwrap() = inject;
        self.skip.store(skip, Ordering::SeqCst);
        self.level.store(false, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }
}

impl FireBeforeStart {
    /// Before `msg` goes out; `Some`: write this stop right after it.
    fn hold(&mut self, msg: &[u8]) -> Option<GroupRef> {
        self.release();
        if !self.plan.armed.load(Ordering::SeqCst)
            || !split(msg).is_ok_and(|(h, _)| h.key == StartStream::REQ_ID)
        {
            return None;
        }
        if self.plan.skip.load(Ordering::SeqCst) > 0 {
            self.plan.skip.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        self.plan.armed.store(false, Ordering::SeqCst);
        if let Some(g) = *self.plan.inject.lock().unwrap() {
            let s = self.plan.starve.lock().unwrap();
            s.as_ref()
                .expect("inject needs the device")
                .starve_motion(1, 1);
            self.starving = true;
            self.plan.level.store(true, Ordering::SeqCst);
            return Some(g);
        }
        let pre = *self.plan.pre.lock().unwrap();
        if !pre.is_zero() {
            self.inner.clock().sleep(pre);
        }
        self.plan.level.store(true, Ordering::SeqCst);
        self.inner.clock().sleep(Duration::from_millis(20));
        None
    }

    /// Let the starved motion context run again, after the start and the
    /// stop sent in this instant have reached the device (link delay
    /// 1.5 ms).
    fn release(&mut self) {
        if std::mem::take(&mut self.starving) {
            self.inner.clock().sleep(Duration::from_millis(2));
            if let Some(s) = &*self.plan.starve.lock().unwrap() {
                s.starve_motion(0, 0);
            }
        }
    }

    fn stop_after(&mut self, g: Option<GroupRef>) -> Result<(), String> {
        let Some(g) = g else { return Ok(()) };
        let mut buf = [0u8; 64];
        let n = encode(&mut buf, GroupStopTopic::TOPIC_ID, 0, &g).unwrap();
        self.inner.send(&buf[..n])
    }
}

impl Link for FireBeforeStart {
    type Error = String;
    fn mtu(&self) -> usize {
        self.inner.mtu()
    }
    fn send(&mut self, m: &[u8]) -> Result<(), String> {
        let g = self.hold(m);
        self.inner.send(m)?;
        self.stop_after(g)
    }
    fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, String> {
        self.release();
        self.inner.try_recv(b)
    }
}

impl BlockingLink for FireBeforeStart {
    fn clock(&self) -> Clock {
        self.inner.clock()
    }
    fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, String> {
        self.release();
        self.inner.recv_timeout(b, t)
    }
    fn recv_timeout_at(
        &mut self,
        b: &mut [u8],
        t: Duration,
    ) -> Result<Option<(usize, std::time::Instant)>, String> {
        self.release();
        self.inner.recv_timeout_at(b, t)
    }
    fn send_at(&mut self, m: &[u8]) -> Result<std::time::Instant, String> {
        let g = self.hold(m);
        let at = self.inner.send_at(m)?;
        self.stop_after(g)?;
        Ok(at)
    }
}

/// Two devices behind the hub, each link a [`FireBeforeStart`] on one
/// plan: motors 0 and 1 on device 0, the sensor (input 0, driven by the
/// plan's level) on device 1.
struct FireRig {
    plan: Arc<FirePlan>,
    hub: Hub,
    sims: Vec<SimHandle>,
    devs: Vec<Device<FireBeforeStart>>,
    seq: u8,
}

impl FireRig {
    fn new(seed: u64) -> Self {
        let clock = World::new(seed);
        let plan = Arc::new(FirePlan::default());
        let mut hub = Hub::new();
        let mut sims = Vec::new();
        let mut devs = Vec::new();
        for (i, drift) in [75.0, -120.0].into_iter().enumerate() {
            let (h, d) = link_pair(&clock, 255, i as u64);
            h.delay_handle().set(Duration::from_micros(1500));
            d.delay_handle().set(Duration::from_micros(1500));
            sims.push(spawn_virtual(
                d,
                SimConfig {
                    drift_ppm: drift,
                    initial_tick: 0xC000_0000u32.wrapping_add(0x1357_9bdf * i as u32),
                    ..SimConfig::default()
                },
            ));
            let link = FireBeforeStart {
                inner: hub.attach(h).unwrap(),
                plan: plan.clone(),
                starving: false,
            };
            devs.push(enabled(Device::connect(Client::new(link), 24).unwrap()));
        }
        let level = plan.level.clone();
        sims[1].set_input(
            0,
            InputSource::Custom(kiseki_sim::InputFn(Arc::new(move || {
                level.load(Ordering::SeqCst)
            }))),
        );
        FireRig {
            plan,
            hub,
            sims,
            devs,
            seq: 0,
        }
    }

    /// The group of the next move.
    fn next_group(&self) -> GroupRef {
        GroupRef {
            group: 3,
            seq: self.seq + 1,
        }
    }

    fn mv(&mut self, travel: u32) -> Result<TriggeredReport, HostError> {
        let g = self.next_group();
        self.seq = g.seq;
        let mv = TriggeredMove::new(g, members(0, &[0, 1], &homing_move(travel)), trigger_on(1));
        run(&mv, &mut self.devs, Some(&self.hub))
    }

    fn position(&mut self, motor: u8) -> PositionReport {
        self.devs[0]
            .client
            .request::<Position>(&GetPosition { motor })
            .unwrap()
            .unwrap()
    }

    /// Lower the sensor, run a move without a trigger, check no faults.
    fn moves_again(&mut self) {
        self.plan.level.store(false, Ordering::SeqCst);
        let rep = self.mv(500).unwrap();
        assert_eq!(rep.outcome, Outcome::NotTriggered);
        for d in &mut self.devs {
            assert!(d.client.clear_fault().unwrap().is_none());
        }
    }

    fn end(self) {
        drop(self.devs);
        let held = self.plan.starve.lock().unwrap().take();
        for s in self.sims {
            let _ = s.stop();
        }
        if let Some(s) = held.and_then(Arc::into_inner) {
            let _ = s.stop();
        }
    }
}

/// K-798: the sensor fires after the arm but before a member's stream
/// starts (the eddy guard's travel armed with a stale reading, the bed
/// already within the guard height). The motor device refuses the start
/// (its group is stopped) and still reports its previous stream's sample
/// count; the read-back must not evaluate the new mirror there (it gave a
/// position mismatch). Nothing moved: the outcome is `AlreadyTriggered`,
/// with the trigger tick and the device's stop kept. Both the trigger
/// before the first start (every start refused) and before the second
/// (the first accepted, stopped before its start tick).
#[test]
fn trigger_before_the_stream_start_moves_nothing() {
    let mut r = FireRig::new(798);
    // A full travel first: the motors' last stream ran 1000+ samples, more
    // than the next stream is long.
    let rep = r.mv(2000).unwrap();
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    let ran = rep.motors[0].final_stream_ticks;
    assert!(ran > 600, "{ran}");
    for skip in [0, 1] {
        r.plan.arm(skip);
        let rep = r.mv(500).unwrap_or_else(|e| panic!("skip {skip}: {e}"));
        println!(
            "skip {skip}: {:?}, trigger {:?}, stops {:?}",
            rep.outcome, rep.trigger_tick, rep.stops
        );
        assert!(!r.plan.armed.load(Ordering::SeqCst), "never fired");
        assert_eq!(rep.outcome, Outcome::AlreadyTriggered, "skip {skip}");
        assert!(rep.trigger_tick.is_some());
        assert_eq!(
            rep.stops
                .iter()
                .map(|s| (s.device, s.cause))
                .collect::<Vec<_>>(),
            [(0, StopCause::StopMessage)]
        );
        assert!(rep.late_steps.is_none());
        for m in &rep.motors {
            assert_eq!(m.final_position, m.start_position, "skip {skip}: {m:?}");
            assert_eq!(m.final_stream_ticks, 0);
            assert_eq!(m.at_trigger, Some(m.start_position));
            assert_eq!(m.overshoot, Some(0));
        }
        // The device kept its previous stream's sample count on the
        // refused motor (motor 1 always; motor 0 too without a skip).
        let p = r.position(1);
        assert!(!p.moving);
        assert_ne!(p.stream_ticks, 0, "skip {skip}: motor 1 started");
        // Disarmed everywhere: the same motors move again.
        r.moves_again();
    }
    r.end();
}

/// K-798 review: a start the device accepted and then dropped, because the
/// group's stop came in the same instant, before its motion context took
/// the start up. The device still reports the previous stream's sample
/// count at the start position; its stop is before the start tick, so the
/// member counts as not run and nothing moved (`AlreadyTriggered`).
#[test]
fn an_accepted_start_dropped_before_take_up_moves_nothing() {
    let mut r = FireRig::new(7981);
    let sim = r.sims.remove(0);
    *r.plan.starve.lock().unwrap() = Some(Arc::new(sim));
    let rep = r.mv(2000).unwrap();
    assert_eq!(rep.outcome, Outcome::NotTriggered);
    let prev = r.position(0).stream_ticks;
    assert!(prev > 600, "{prev}");
    r.plan.arm_with(0, Duration::ZERO, Some(r.next_group()));
    let rep = r.mv(500).unwrap();
    assert!(!r.plan.armed.load(Ordering::SeqCst), "never fired");
    assert_eq!(rep.outcome, Outcome::AlreadyTriggered);
    assert!(rep.trigger_tick.is_some());
    let stop = rep.stops.iter().find(|s| s.device == 0).unwrap();
    assert_ne!(stop.cause, StopCause::Disarm);
    let start = rep.motors[0].start_tick;
    assert!(tick_diff(start, stop.tick) > 0, "{stop:?} vs start {start}");
    for m in &rep.motors {
        assert_eq!(m.final_position, m.start_position, "{m:?}");
        assert_eq!(m.final_stream_ticks, 0);
        assert_eq!(m.at_trigger, Some(m.start_position));
    }
    // Motor 0's start was accepted but never taken up: the old count.
    let p = r.position(0);
    assert_eq!(p.stream_ticks, prev, "motor 0's start was taken up");
    r.moves_again();
    r.end();
}

/// K-798 review: the first member's start is accepted and runs past its
/// start tick; the trigger fires and its stop reaches the device before
/// the second member's start (held past the start tick), which the device
/// refuses because its group is stopped. The motors did not move together
/// (one ran, the other never did though it should have): an error, not a
/// trigger at the second motor's start position.
#[test]
fn a_member_refused_after_another_ran_is_an_error() {
    let mut r = FireRig::new(7982);
    r.plan.arm_with(1, Duration::from_millis(200), None);
    let before = r.position(0).position;
    let e = r.mv(8000).unwrap_err();
    assert!(!r.plan.armed.load(Ordering::SeqCst), "never fired");
    assert!(
        matches!(&e, HostError::Invalid(m) if m.contains("did not start together")),
        "{e}"
    );
    let p0 = r.position(0);
    assert!(p0.stream_ticks > 0 && p0.position != before, "{p0:?}");
    r.moves_again();
    r.end();
}
