// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups on the simulated precise-ring device
//! (`docs/proposals/motor-groups-proposal.md`, slice 2): the real group merger,
//! event ring and player in virtual time, driven by raw requests. The
//! mirror relation is checked on the played pins: every motor's net
//! played steps equal the whole microsteps of the position the device
//! reports, before, while and after a join, with an inverted member.
//! Motor groups on the simulated burst device
//! (`docs/proposals/step-output-consolidation-proposal.md` section 4): the
//! firmware's step buffer and fan-out (`burst_group`), the same relation
//! on the counts each burst played per motor.

use super::*;
use kiseki_link::{BlockingLink, Link};
use kiseki_motion_eval::{ONE, whole_steps};
use kiseki_proto::*;

/// Motor 0 ungrouped, group 0: motors 1 (leader), 2 and 3.
const GROUP: u8 = 0b1110;
const MT: u32 = SimTimedSpec::H7_MOTION_TICK_TICKS;

struct Host {
    c: kiseki_time::Clock,
    link: kiseki_link::vlink::VirtualLink,
    seq: u8,
    faults: Vec<Fault>,
    /// Device ticks per motion tick.
    mt: u32,
}

impl Host {
    fn call<E: EndpointId>(&mut self, body: &E::Request) -> E::Response
    where
        E::Request: serde::Serialize,
        E::Response: serde::de::DeserializeOwned,
    {
        self.seq = self.seq.wrapping_add(1);
        let mut buf = [0u8; 255];
        let n = kiseki_proto::encode(&mut buf, E::REQ_ID, self.seq, body).unwrap();
        self.link.send(&buf[..n]).unwrap();
        let mut rx = [0u8; 255];
        for _ in 0..1000 {
            let n = self
                .link
                .recv_timeout(&mut rx, Duration::from_millis(100))
                .unwrap()
                .expect("reply");
            let (hdr, b) = kiseki_proto::split(&rx[..n]).unwrap();
            if hdr.key == FaultTopic::TOPIC_ID {
                self.faults.push(kiseki_proto::decode(b).unwrap());
            } else if hdr.key == E::RESP_ID {
                return kiseki_proto::decode(b).unwrap();
            }
        }
        panic!("no reply");
    }

    fn now(&mut self) -> Tick {
        self.call::<GetClock>(&()).tick
    }

    fn set(&mut self, joined: bool, invert: u8) -> MotorGroupResult {
        self.call::<MotorGroupSetEp>(&MotorGroupSet {
            group: 0,
            joined,
            invert,
        })
    }

    fn pos(&mut self, motor: u8) -> PositionReport {
        self.call::<Position>(&GetPosition { motor }).unwrap()
    }

    /// A move of `n` samples at `d1` (Q.55 per sample) ended at rest,
    /// starting a few motion ticks from now.
    fn mv(&mut self, motor: u8, n: u32, d1: i64) -> [EnqueueResult; 2] {
        let at = self.now().wrapping_add(50 * MT);
        let w = kiseki_motion_eval::Segment::from_internal(n, d1, 0, 0);
        let a = self.call::<StartStream>(&StreamStart {
            motor,
            seq: 0,
            start: at,
            end: false,
            segment: WireSegment {
                duration: n,
                d1: w.d1,
                d2: 0,
                d3: 0,
            },
        });
        let b = self.call::<EnqueueEnd>(&EnqueueSegment {
            motor,
            seq: 1,
            segment: WireSegment {
                duration: 1,
                d1: 0,
                d2: 0,
                d3: 0,
            },
        });
        [a, b]
    }

    /// [`Host::mv`] starting `lead` motion ticks from now.
    fn mv_in(&mut self, motor: u8, lead: u32, n: u32, d1: i64) -> [EnqueueResult; 2] {
        let at = self.now().wrapping_add(lead * self.mt);
        let w = kiseki_motion_eval::Segment::from_internal(n, d1, 0, 0);
        let a = self.call::<StartStream>(&StreamStart {
            motor,
            seq: 0,
            start: at,
            end: false,
            segment: WireSegment {
                duration: n,
                d1: w.d1,
                d2: 0,
                d3: 0,
            },
        });
        let b = self.call::<EnqueueEnd>(&EnqueueSegment {
            motor,
            seq: 1,
            segment: WireSegment {
                duration: 1,
                d1: 0,
                d2: 0,
                d3: 0,
            },
        });
        [a, b]
    }

    /// Until no motor reports moving (bounded), without waiting further.
    fn wait_idle(&mut self) {
        for _ in 0..100_000 {
            if (0..4).all(|m| !self.pos(m).moving) {
                return;
            }
            self.c.sleep(Duration::from_micros(10));
        }
        panic!("never idle");
    }

    fn ok_mv(&mut self, motor: u8, n: u32, d1: i64) {
        let [a, b] = self.mv(motor, n, d1);
        a.unwrap();
        b.unwrap();
    }

    /// Until every motor is idle and the steps placed have played.
    fn settle(&mut self) {
        for _ in 0..10_000 {
            self.c.sleep(Duration::from_millis(1));
            if (0..4).all(|m| !self.pos(m).moving) {
                self.c.sleep(Duration::from_millis(2));
                return;
            }
        }
        panic!("never idle");
    }
}

fn spawn_group_dev(spec: SimTimedSpec, seed: u64) -> (Host, SimHandle) {
    spawn_group_dev_with(spec, seed, vec![None; 4])
}

/// [`spawn_group_dev`] with these driver table entries (each driver on a
/// bus written and marked configured before the enables).
fn spawn_group_dev_with(
    spec: SimTimedSpec,
    seed: u64,
    motors: Vec<Option<SimDriver>>,
) -> (Host, SimHandle) {
    let c = kiseki_time::World::new(seed);
    let (a, b) = kiseki_link::vlink::link_pair(&c, 255, seed);
    let mut cfg = SimConfig {
        drift_ppm: 0.0,
        motion_tick_ticks: spec.motion_tick_ticks(),
        step_output: SimStepOutput::PreciseRing(spec),
        motor_groups: [GROUP, 0, 0, 0],
        ..SimConfig::default()
    };
    cfg.resources.motors = motors.clone();
    let h = spawn_virtual(b, cfg);
    let mut host = Host {
        c,
        link: a,
        seq: 0,
        faults: Vec::new(),
        mt: spec.motion_tick_ticks(),
    };
    for (motor, e) in motors.iter().enumerate() {
        if e.is_some() {
            let motor = motor as u8;
            host.call::<DriverRegEp>(&DriverReg {
                motor,
                reg: 0,
                write: Some(0x1C0),
            })
            .unwrap();
            host.call::<DriverConfiguredEp>(&DriverConfigured {
                motor,
                configured: true,
            })
            .unwrap();
        }
    }
    for motor in 0..4 {
        host.call::<MotorEnableEp>(&MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    (host, h)
}

/// The mirror relation on the played pins.
fn check_mirror(host: &mut Host, h: &SimHandle) {
    let o = h.outputs();
    for m in 0..4u8 {
        let p = host.pos(m);
        assert!(!p.moving);
        assert_eq!(
            o.steps[usize::from(m)],
            whole_steps(p.position),
            "motor {m}: pins {:?}",
            o.steps
        );
    }
}

fn mirror_across_joins_and_splits(spec: SimTimedSpec, seed: u64) {
    let (mut host, h) = spawn_group_dev(spec, seed);
    // Spread the motors to whole and fractional positions.
    host.ok_mv(0, 4, ONE / 2);
    host.ok_mv(1, 21, ONE / 2);
    host.ok_mv(2, 13, ONE / 4);
    host.ok_mv(3, 31, -ONE / 4);
    host.settle();
    check_mirror(&mut host, &h);
    let played = h.outputs().timed_log.len();
    // Join with motor 3 inverted: no step at the join.
    let s = host.set(true, 0b1000).unwrap();
    assert_eq!((s.joined, s.invert), (1, 0b1000));
    host.settle();
    assert_eq!(h.outputs().timed_log.len(), played, "a join steps no motor");
    check_mirror(&mut host, &h);
    // Joined moves both ways, across integers; a follower's stream is
    // refused.
    let [a, _] = host.mv(2, 4, ONE);
    assert_eq!(a, Err(EnqueueError::Grouped));
    let from = h.outputs().timed_log.len();
    host.ok_mv(1, 40, ONE / 3);
    host.settle();
    check_mirror(&mut host, &h);
    // Every member stepped on the leader's ticks, motor 3 mirrored.
    let log: Vec<_> = h.outputs().timed_log[from..].to_vec();
    let of = |m: u8| -> Vec<(Tick, i8)> {
        log.iter()
            .filter(|e| e.1 == m)
            .map(|e| (e.0, e.2))
            .collect()
    };
    let lead = of(1);
    assert_eq!(lead.len(), 13);
    assert_eq!(of(2), lead);
    let mirrored: Vec<_> = lead.iter().map(|(t, d)| (*t, -d)).collect();
    assert_eq!(of(3), mirrored);
    host.ok_mv(1, 50, -ONE / 2);
    host.settle();
    check_mirror(&mut host, &h);
    // Split, independent moves of each member, join with another mask,
    // a joined move, split.
    let s = host.set(false, 0).unwrap();
    assert_eq!(s.joined, 0);
    host.ok_mv(2, 9, ONE / 3);
    host.ok_mv(3, 5, -ONE / 2);
    host.ok_mv(1, 3, ONE / 2);
    host.settle();
    check_mirror(&mut host, &h);
    assert!(host.set(true, 0b0100).is_ok());
    host.ok_mv(1, 23, -ONE / 2);
    host.settle();
    check_mirror(&mut host, &h);
    assert!(host.set(false, 0).is_ok());
    host.ok_mv(3, 7, ONE / 2);
    host.settle();
    check_mirror(&mut host, &h);
    let o = h.outputs();
    let r = o.timed_stats.unwrap().ring.unwrap();
    assert_eq!(r.lost, 0);
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

#[test]
fn sim_group_ring_mirror_h7() {
    mirror_across_joins_and_splits(SimTimedSpec::H7, 11);
}

#[test]
fn sim_group_ring_mirror_g0() {
    mirror_across_joins_and_splits(SimTimedSpec::G0, 12);
}

/// The limit follows the grouping: `Describe` and `get` at boot give the
/// split limit, a join's reply the joined one, and the board's `Late`
/// check uses the limit in force.
#[test]
fn late_against_current_limit() {
    let (mut host, h) = spawn_group_dev(SimTimedSpec::H7, 13);
    let info = host.call::<Describe>(&());
    let boot = host.call::<MotorGroupGetEp>(&());
    assert_eq!(boot.groups, [GROUP, 0, 0, 0]);
    assert_eq!(boot.limit, info.caps.max_steps_per_tick);
    // The H7 model, one STEP port: four schedules split, two joined.
    let split = kiseki_fw_support::step_event_ring::h7_ring(4, 4, 1).steps_per_tick as u8;
    let joined = kiseki_fw_support::step_event_ring::h7_ring(2, 2, 1).steps_per_tick as u8;
    assert_eq!((boot.limit, boot.limit_joined), (split, joined));
    assert!(joined > split, "{joined} {split}");
    let s = host.set(true, 0).unwrap();
    assert_eq!(s.limit, joined);
    // Joined: a move above the split limit, at the joined one, is on time.
    let fast = i64::from(joined) * ONE;
    host.ok_mv(1, 20, fast);
    host.settle();
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    check_mirror(&mut host, &h);
    // Split: the same move on one motor is late.
    let s = host.set(false, 0).unwrap();
    assert_eq!(s.limit, split);
    host.ok_mv(2, 20, fast);
    host.settle();
    host.now();
    assert!(
        host.faults.iter().any(|f| f.code == FaultCode::Late),
        "{:?}",
        host.faults
    );
    drop(host);
    let _ = h.stop();
}

/// A lock-out mid joined move: what the ring and the merger drop counts
/// once per member (pins + dropped = every member's steps).
#[test]
fn lock_out_drops_counted_per_member() {
    let (mut host, h) = spawn_group_dev(SimTimedSpec::H7, 14);
    host.set(true, 0b0100).unwrap();
    let before: Vec<i64> = (0..4).map(|m| whole_steps(host.pos(m).position)).collect();
    host.ok_mv(1, 2000, ONE / 2);
    host.c.sleep(Duration::from_millis(60));
    h.inject_fault(
        Fault {
            source: FaultSource::System,
            code: FaultCode::InternalError,
            severity: Severity::Shutdown,
            tick: 0,
            detail: 0,
        },
        true,
    );
    host.c.sleep(Duration::from_millis(20));
    let after: Vec<i64> = (0..4).map(|m| whole_steps(host.pos(m).position)).collect();
    let o = h.outputs();
    let handed: u64 = (0..4).map(|m| after[m].abs_diff(before[m])).sum();
    assert!(o.discarded_steps > 0, "a lock-out mid-move drops steps");
    assert_eq!(o.timed_log.len() as u64 + o.discarded_steps, handed);
    // The grouping stays (the device is locked out: every switch refused).
    assert_eq!(host.call::<MotorGroupGetEp>(&()).joined, 1);
    assert_eq!(host.set(false, 0), Err(MotorGroupError::Faulted));
    drop(host);
    let _ = h.stop();
}

/// Without groups configured the device has none (`set` refused
/// `NoSuchGroup`) and keeps its limits.
#[test]
fn plain_sims_have_no_groups() {
    for (out, groups) in [
        (SimStepOutput::PreciseRing(SimTimedSpec::H7), [0; 4]),
        (SimStepOutput::Burst, [0; 4]),
    ] {
        let c = kiseki_time::World::new(15);
        let (a, b) = kiseki_link::vlink::link_pair(&c, 255, 15);
        let mut cfg = SimConfig {
            step_output: out,
            motion_tick_ticks: MT,
            motor_groups: groups,
            ..SimConfig::default()
        };
        cfg.resources.motors = vec![None; 4];
        let max = cfg.max_steps_per_tick;
        let h = spawn_virtual(b, cfg);
        let mut host = Host {
            c,
            link: a,
            seq: 0,
            faults: Vec::new(),
            mt: MT,
        };
        let s = host.call::<MotorGroupGetEp>(&());
        assert_eq!(
            s,
            MotorGroupState {
                groups: [0; 4],
                joined: 0,
                invert: 0,
                limit: max,
                limit_joined: max,
            }
        );
        assert_eq!(host.set(true, 0), Err(MotorGroupError::NoSuchGroup));
        drop(host);
        let _ = h.stop();
    }
}

/// A follower's driver (a simulated TMC2209 on UART) while its group
/// moves: a release (`kiseki/driver/configured` false) and a register
/// write are refused `MotorActive`, as for a moving motor, and the driver
/// stays enabled; idle, both are accepted.
#[test]
fn follower_driver_kept_while_group_moves() {
    let motors = vec![None, None, Some(SimDriver::uart(0, 2)), None];
    let (mut host, h) = spawn_group_dev_with(SimTimedSpec::H7, 16, motors);
    host.set(true, 0).unwrap();
    host.ok_mv(1, 400, ONE / 2);
    host.c.sleep(Duration::from_millis(5));
    assert!(host.pos(2).moving);
    let r = host.call::<DriverConfiguredEp>(&DriverConfigured {
        motor: 2,
        configured: false,
    });
    assert_eq!(r, Err(DriverError::MotorActive));
    let w = host.call::<DriverRegEp>(&DriverReg {
        motor: 2,
        reg: 0x6C,
        write: Some(0x1000_0053),
    });
    assert_eq!(w, Err(DriverError::MotorActive));
    assert!(h.outputs().enabled[2]);
    host.settle();
    assert!(h.outputs().enabled[2], "kept to the end of the stream");
    check_mirror(&mut host, &h);
    let w = host.call::<DriverRegEp>(&DriverReg {
        motor: 2,
        reg: 0x6C,
        write: Some(0x1000_0053),
    });
    assert!(w.is_ok(), "{w:?}");
    let r = host.call::<DriverConfiguredEp>(&DriverConfigured {
        motor: 2,
        configured: false,
    });
    assert_eq!(r, Ok(()));
    assert!(!h.outputs().enabled[2]);
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

/// Random joins and splits (each inversion mask), moves of every motor
/// below the split limit at any fraction both ways (refused `Grouped` for
/// followers), switch attempts mid-move (`Busy`) and halts, on the real
/// merger: the mirror relation on the played pins after every action;
/// while joined every follower's STEP edges on the leader's instants
/// (mirrored when inverted); the ring loses nothing; no fault.
fn random_run(spec: SimTimedSpec, seed: u64, actions: u32) {
    let (mut host, h) = spawn_group_dev(spec, seed);
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut rnd = move |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s % n
    };
    let limit_split = host.call::<MotorGroupGetEp>(&()).limit;
    let (mut joined, mut invert) = (false, 0u8);
    for step in 0..actions {
        let ctx = format!("seed {seed} step {step}");
        match rnd(7) {
            0 | 1 => {
                let inv = [0u8, 0b0100, 0b1000, 0b1100][rnd(4) as usize];
                match host.set(true, inv) {
                    Ok(st) => {
                        assert!(!joined || inv == invert, "{ctx}");
                        joined = true;
                        invert = inv;
                        assert_eq!(st.invert, inv);
                    }
                    Err(MotorGroupError::Mismatch) => assert!(joined && inv != invert),
                    Err(e) => panic!("{ctx}: join {e:?}"),
                }
            }
            2 => {
                host.set(false, 0).unwrap();
                joined = false;
            }
            _ => {
                let m = rnd(4) as u8;
                let n = 1 + rnd(80) as u32;
                let num = rnd(2 * u64::from(limit_split)) as i64 - i64::from(limit_split) + 1;
                let den = 1 + rnd(5) as i64;
                let d1 = num * ONE / den / 2 + rnd(1 << 20) as i64;
                let from = h.outputs().timed_log.len();
                let [a, b] = host.mv_in(m, 5 + rnd(20) as u32, n, d1);
                if joined && (m == 2 || m == 3) {
                    assert_eq!(a, Err(EnqueueError::Grouped), "{ctx}");
                    assert_eq!(b, Err(EnqueueError::Grouped), "{ctx}");
                    continue;
                }
                a.unwrap();
                b.unwrap();
                if rnd(5) == 0 {
                    host.c.sleep(Duration::from_micros(rnd(3000)));
                    if host.pos(m).moving {
                        assert_eq!(host.set(!joined, 0), Err(MotorGroupError::Busy), "{ctx}");
                    }
                    if rnd(2) == 0 {
                        host.call::<HaltEp>(&Halt);
                    }
                }
                host.settle();
                if joined && m == 1 {
                    let log: Vec<_> = h.outputs().timed_log[from..].to_vec();
                    let of = |k: u8| -> Vec<(Tick, i8)> {
                        log.iter()
                            .filter(|e| e.1 == k)
                            .map(|e| (e.0, e.2))
                            .collect()
                    };
                    let lead = of(1);
                    for f in [2u8, 3] {
                        let want: Vec<_> = if invert & (1 << f) != 0 {
                            lead.iter().map(|(t, d)| (*t, -d)).collect()
                        } else {
                            lead.clone()
                        };
                        assert_eq!(of(f), want, "{ctx}: follower {f}");
                    }
                }
            }
        }
        check_mirror(&mut host, &h);
    }
    host.set(false, 0).unwrap();
    for m in 0..4 {
        let [a, b] = host.mv_in(m, 5, 7, ONE / 3);
        a.unwrap();
        b.unwrap();
    }
    host.settle();
    check_mirror(&mut host, &h);
    let o = h.outputs();
    assert_eq!(o.timed_stats.unwrap().ring.unwrap().lost, 0);
    assert!(host.faults.is_empty(), "seed {seed}: {:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

#[test]
fn random_group_ring_h7() {
    for seed in 100..104 {
        random_run(SimTimedSpec::H7, seed, 30);
    }
}

#[test]
fn random_group_ring_g0() {
    for seed in 200..204 {
        random_run(SimTimedSpec::G0, seed, 30);
    }
}

/// Join and split the moment the core reports idle (the step ring may
/// still hold the last events), then reverse a member at once: the
/// mirror holds, the ring loses nothing, no fault. A switch that finds
/// the ring still busy is `Busy` and retried.
fn quick_switch(spec: SimTimedSpec, seed: u64) {
    let (mut host, h) = spawn_group_dev(spec, seed);
    for round in 0..12u32 {
        let inv = [0u8, 0b1000, 0b0100, 0b1100][(round % 4) as usize];
        for m in 1..4u8 {
            let [a, b] = host.mv_in(m, 2, 5 + u32::from(m), ONE / (1 + i64::from(m)));
            a.unwrap();
            b.unwrap();
        }
        host.wait_idle();
        if host.set(true, inv) == Err(MotorGroupError::Busy) {
            host.c.sleep(Duration::from_micros(200));
            host.set(true, inv).unwrap();
        }
        let [a, b] = host.mv_in(1, 2, 9, -ONE / 2);
        a.unwrap();
        b.unwrap();
        host.wait_idle();
        if host.set(false, 0) == Err(MotorGroupError::Busy) {
            host.c.sleep(Duration::from_micros(200));
            host.set(false, 0).unwrap();
        }
        let m = 2 + (round % 2) as u8;
        let [a, b] = host.mv_in(m, 1, 4, ONE);
        a.unwrap();
        b.unwrap();
        host.settle();
        check_mirror(&mut host, &h);
    }
    let o = h.outputs();
    assert_eq!(o.timed_stats.unwrap().ring.unwrap().lost, 0);
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

#[test]
fn quick_switch_h7() {
    quick_switch(SimTimedSpec::H7, 300);
}

#[test]
fn quick_switch_g0() {
    quick_switch(SimTimedSpec::G0, 301);
}

impl Host {
    /// Send `body`; the reply within 50 ms, or `None`.
    fn call_or_none<E: EndpointId>(&mut self, body: &E::Request) -> Option<E::Response>
    where
        E::Request: serde::Serialize,
        E::Response: serde::de::DeserializeOwned,
    {
        self.seq = self.seq.wrapping_add(1);
        let mut buf = [0u8; 255];
        let n = kiseki_proto::encode(&mut buf, E::REQ_ID, self.seq, body).unwrap();
        self.link.send(&buf[..n]).unwrap();
        let mut rx = [0u8; 255];
        let until = self.c.now() + Duration::from_millis(50);
        for _ in 0..1000 {
            let left = until.saturating_duration_since(self.c.now());
            let n = self.link.recv_timeout(&mut rx, left).unwrap()?;
            let (hdr, b) = kiseki_proto::split(&rx[..n]).unwrap();
            if hdr.key == E::RESP_ID && hdr.seq_no == VarSeq::Seq1(self.seq) {
                return Some(kiseki_proto::decode(b).unwrap());
            }
        }
        None
    }
}

/// The request hook ([`SimHandle::hook_requests`]): an answer of the
/// test's choosing (the device unchanged), a lost request (unchanged, no
/// reply), a lost reply (applied, no reply); other requests pass, and with
/// the hook removed everything passes.
#[test]
fn request_hook_answers_loses_and_drops_replies() {
    let (mut host, h) = spawn_group_dev(SimTimedSpec::H7, 61);
    let set = |joined| MotorGroupSet {
        group: 0,
        joined,
        invert: 0,
    };
    let fates = std::sync::Arc::new(Mutex::new(std::collections::VecDeque::from([
        RequestFate::answer(&MotorGroupResult::Err(MotorGroupError::Busy)),
        RequestFate::Lose,
        RequestFate::LoseReply,
    ])));
    let f = fates.clone();
    h.hook_requests(Some(Box::new(move |key, _| {
        if key == MotorGroupSetEp::REQ_ID {
            f.lock().unwrap().pop_front().unwrap_or(RequestFate::Pass)
        } else {
            RequestFate::Pass
        }
    })));
    let joined = |host: &mut Host| host.call::<MotorGroupGetEp>(&()).joined;
    assert_eq!(
        host.call_or_none::<MotorGroupSetEp>(&set(true)),
        Some(Err(MotorGroupError::Busy))
    );
    assert_eq!(joined(&mut host), 0, "an answered request changes nothing");
    assert_eq!(host.call_or_none::<MotorGroupSetEp>(&set(true)), None);
    assert_eq!(joined(&mut host), 0, "a lost request changes nothing");
    assert_eq!(host.call_or_none::<MotorGroupSetEp>(&set(true)), None);
    assert_eq!(joined(&mut host), 1, "a lost reply: applied");
    assert!(fates.lock().unwrap().is_empty());
    assert!(host.set(false, 0).is_ok(), "the hook passes the rest");
    h.hook_requests(None);
    assert!(host.set(true, 0).is_ok());
    assert_eq!(joined(&mut host), 1);
}

/// The burst limit table of [`spawn_burst_dev`]: 3 split, 6 joined.
const BURST_LIMITS: [u8; 16] = [3, 6, 3, 6, 3, 6, 3, 6, 3, 6, 3, 6, 3, 6, 3, 6];

/// A simulated burst device with [`GROUP`] and [`BURST_LIMITS`], every
/// motor enabled.
fn spawn_burst_dev(seed: u64) -> (Host, SimHandle) {
    spawn_burst_dev_with(seed, vec![None; 4])
}

fn spawn_burst_dev_with(seed: u64, motors: Vec<Option<SimDriver>>) -> (Host, SimHandle) {
    let c = kiseki_time::World::new(seed);
    let (a, b) = kiseki_link::vlink::link_pair(&c, 255, seed);
    let mut cfg = SimConfig {
        drift_ppm: 0.0,
        motion_tick_ticks: MT,
        step_output: SimStepOutput::Burst,
        motor_groups: [GROUP, 0, 0, 0],
        burst_group_limits: Some(BURST_LIMITS),
        ..SimConfig::default()
    };
    cfg.resources.motors = motors.clone();
    let h = spawn_virtual(b, cfg);
    let mut host = Host {
        c,
        link: a,
        seq: 0,
        faults: Vec::new(),
        mt: MT,
    };
    for (motor, e) in motors.iter().enumerate() {
        if e.is_some() {
            let motor = motor as u8;
            host.call::<DriverRegEp>(&DriverReg {
                motor,
                reg: 0,
                write: Some(0x1C0),
            })
            .unwrap();
            host.call::<DriverConfiguredEp>(&DriverConfigured {
                motor,
                configured: true,
            })
            .unwrap();
        }
    }
    for motor in 0..4 {
        host.call::<MotorEnableEp>(&MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    (host, h)
}

/// Burst: joins and splits with each inversion mask, joined moves both
/// ways across integers (the followers' own streams refused), split moves
/// of each member: the mirror relation on every motor's played steps
/// after every move; while joined, each follower played exactly its
/// leader's steps (the inverted one the opposite); a join and a split
/// play nothing; the limit follows the grouping.
#[test]
fn sim_group_burst_mirror() {
    let (mut host, h) = spawn_burst_dev(21);
    let info = host.call::<Describe>(&());
    let boot = host.call::<MotorGroupGetEp>(&());
    assert_eq!(boot.groups, [GROUP, 0, 0, 0]);
    assert_eq!((boot.limit, boot.limit_joined), (3, 6));
    assert_eq!(info.caps.max_steps_per_tick, 3);
    host.ok_mv(0, 4, ONE / 2);
    host.ok_mv(1, 21, ONE / 2);
    host.ok_mv(2, 13, ONE / 4);
    host.ok_mv(3, 31, -ONE / 4);
    host.settle();
    check_mirror(&mut host, &h);
    let steps = |h: &SimHandle| h.outputs().steps.clone();
    for (inv, d1, n) in [
        (0b1000u8, ONE / 3, 40u32),
        (0b1000, -ONE / 2, 50),
        (0b0100, 2 * ONE + 7, 30),
        (0b1100, -5 * ONE - 3, 17),
        (0, ONE, 9),
    ] {
        let at = steps(&h);
        let s = host.set(true, inv).unwrap();
        assert_eq!((s.joined, s.invert, s.limit), (1, inv, 6));
        host.settle();
        assert_eq!(steps(&h), at, "a join plays nothing");
        check_mirror(&mut host, &h);
        let [a, _] = host.mv(2, 4, ONE);
        assert_eq!(a, Err(EnqueueError::Grouped));
        host.ok_mv(1, n, d1);
        host.settle();
        check_mirror(&mut host, &h);
        let now = steps(&h);
        let lead = now[1] - at[1];
        assert_ne!(lead, 0);
        for f in [2usize, 3] {
            let want = if inv & (1 << f) != 0 { -lead } else { lead };
            assert_eq!(now[f] - at[f], want, "follower {f}, mask {inv:#b}");
        }
        assert_eq!(now[0], at[0]);
        let s = host.set(false, 0).unwrap();
        assert_eq!((s.joined, s.limit), (0, 3));
        assert_eq!(steps(&h), now, "a split plays nothing");
        host.ok_mv(2, 9, ONE / 3);
        host.ok_mv(3, 5, -ONE / 2);
        host.ok_mv(1, 3, ONE / 2);
        host.settle();
        check_mirror(&mut host, &h);
    }
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

/// Burst: the `Late` check follows the grouping in force: joined, a move
/// above the split limit at the joined one is on time; split, the same
/// move on one motor is late.
#[test]
fn late_against_current_limit_burst() {
    let (mut host, h) = spawn_burst_dev(22);
    host.set(true, 0).unwrap();
    host.ok_mv(1, 20, 6 * ONE);
    host.settle();
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    check_mirror(&mut host, &h);
    host.set(false, 0).unwrap();
    host.ok_mv(2, 20, 6 * ONE);
    host.settle();
    host.now();
    assert!(
        host.faults.iter().any(|f| f.code == FaultCode::Late),
        "{:?}",
        host.faults
    );
    drop(host);
    let _ = h.stop();
}

/// Burst: a lock-out mid joined move: every member stops on the same
/// sample (burst has nothing in flight, nothing is dropped), each
/// member's played steps the whole microsteps of its reported position;
/// the grouping stays and every switch is refused `Faulted`.
#[test]
fn lock_out_mid_joined_burst_move() {
    let (mut host, h) = spawn_burst_dev(23);
    host.set(true, 0b0100).unwrap();
    host.ok_mv(1, 2000, ONE / 2);
    host.c.sleep(Duration::from_millis(60));
    h.inject_fault(
        Fault {
            source: FaultSource::System,
            code: FaultCode::InternalError,
            severity: Severity::Shutdown,
            tick: 0,
            detail: 0,
        },
        true,
    );
    host.c.sleep(Duration::from_millis(20));
    let o = h.outputs();
    assert_eq!(o.discarded_steps, 0);
    let moved = o.steps[1];
    assert!(moved > 0 && moved < 1000, "stopped mid-move: {moved}");
    assert_eq!((o.steps[2], o.steps[3]), (-moved, moved));
    for m in 0..4u8 {
        let p = host.pos(m);
        assert!(!p.moving);
        assert_eq!(
            o.steps[usize::from(m)],
            whole_steps(p.position),
            "motor {m}"
        );
    }
    assert_eq!(host.call::<MotorGroupGetEp>(&()).joined, 1);
    assert_eq!(host.set(false, 0), Err(MotorGroupError::Faulted));
    drop(host);
    let _ = h.stop();
}

/// Burst: random joins and splits, moves of every motor below the split
/// limit (followers refused while joined), switch attempts mid-move
/// (`Busy`, nothing changes) and halts: the mirror relation after every
/// action, no fault.
#[test]
fn random_group_burst() {
    for seed in 400..404u64 {
        let (mut host, h) = spawn_burst_dev(seed);
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rnd = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        let (mut joined, mut invert) = (false, 0u8);
        for step in 0..30 {
            let ctx = format!("seed {seed} step {step}");
            match rnd(7) {
                0 | 1 => {
                    let inv = [0u8, 0b0100, 0b1000, 0b1100][rnd(4) as usize];
                    match host.set(true, inv) {
                        Ok(st) => {
                            assert!(!joined || inv == invert, "{ctx}");
                            joined = true;
                            invert = inv;
                            assert_eq!(st.invert, inv);
                        }
                        Err(MotorGroupError::Mismatch) => assert!(joined && inv != invert),
                        Err(e) => panic!("{ctx}: join {e:?}"),
                    }
                }
                2 => {
                    host.set(false, 0).unwrap();
                    joined = false;
                }
                _ => {
                    let m = rnd(4) as u8;
                    let n = 1 + rnd(80) as u32;
                    let num = rnd(6) as i64 - 2;
                    let den = 1 + rnd(5) as i64;
                    let d1 = num * ONE / den / 2 + rnd(1 << 20) as i64;
                    let [a, b] = host.mv_in(m, 5 + rnd(20) as u32, n, d1);
                    if joined && (m == 2 || m == 3) {
                        assert_eq!(a, Err(EnqueueError::Grouped), "{ctx}");
                        assert_eq!(b, Err(EnqueueError::Grouped), "{ctx}");
                        continue;
                    }
                    a.unwrap();
                    b.unwrap();
                    if rnd(5) == 0 {
                        host.c.sleep(Duration::from_micros(rnd(3000)));
                        if host.pos(m).moving {
                            let before = host.call::<MotorGroupGetEp>(&());
                            assert_eq!(host.set(!joined, 0), Err(MotorGroupError::Busy), "{ctx}");
                            assert_eq!(host.call::<MotorGroupGetEp>(&()), before);
                        }
                        if rnd(2) == 0 {
                            host.call::<HaltEp>(&Halt);
                        }
                    }
                    host.settle();
                }
            }
            check_mirror(&mut host, &h);
        }
        assert!(host.faults.is_empty(), "seed {seed}: {:?}", host.faults);
        drop(host);
        let _ = h.stop();
    }
}

/// Burst: a follower's driver (UART) cannot be unconfigured or written
/// while its group moves (`MotorActive`), stays enabled to the end of the
/// leader's stream, and can be after it.
#[test]
fn follower_driver_kept_while_burst_group_moves() {
    let motors = vec![None, None, Some(SimDriver::uart(0, 2)), None];
    let (mut host, h) = spawn_burst_dev_with(24, motors);
    host.set(true, 0).unwrap();
    host.ok_mv(1, 400, ONE / 2);
    host.c.sleep(Duration::from_millis(5));
    assert!(host.pos(2).moving);
    let r = host.call::<DriverConfiguredEp>(&DriverConfigured {
        motor: 2,
        configured: false,
    });
    assert_eq!(r, Err(DriverError::MotorActive));
    assert!(h.outputs().enabled[2]);
    host.settle();
    assert!(h.outputs().enabled[2], "kept to the end of the stream");
    check_mirror(&mut host, &h);
    let r = host.call::<DriverConfiguredEp>(&DriverConfigured {
        motor: 2,
        configured: false,
    });
    assert_eq!(r, Ok(()));
    assert!(!h.outputs().enabled[2]);
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

// ------------------------------------------------------------ precise-dma

/// The dma device's motion tick (the H7's 20 kHz in 10 MHz ticks).
const DMA_MT: u32 = 500;

/// A simulated precise-dma device with [`GROUP`]: each member on its own
/// GPIO port, the leader's DIR on another port than its STEP (the group
/// then keeps the cross-port skew), every motor enabled.
fn spawn_dma_dev(seed: u64) -> (Host, SimHandle) {
    let c = kiseki_time::World::new(seed);
    let (a, b) = kiseki_link::vlink::link_pair(&c, 255, seed);
    let mut cfg = SimConfig {
        drift_ppm: 0.0,
        motion_tick_ticks: DMA_MT,
        step_output: SimStepOutput::PreciseDma(SimDmaSpec::H7),
        motor_groups: [GROUP, 0, 0, 0],
        ..SimConfig::default()
    };
    cfg.resources.motors = vec![None; 4];
    cfg.resources.step_pins = vec![
        SimMotorPins {
            step: ('A', 0, false),
            dir: ('A', 1),
        },
        SimMotorPins {
            step: ('B', 2, false),
            dir: ('C', 3),
        },
        SimMotorPins {
            step: ('C', 4, true),
            dir: ('C', 5),
        },
        SimMotorPins {
            step: ('D', 6, false),
            dir: ('D', 7),
        },
    ];
    check_step_output(&cfg).unwrap();
    let h = spawn_virtual(b, cfg);
    let mut host = Host {
        c,
        link: a,
        seq: 0,
        faults: Vec::new(),
        mt: DMA_MT,
    };
    for motor in 0..4 {
        host.call::<MotorEnableEp>(&MotorEnable {
            motor,
            enable: true,
        })
        .unwrap();
    }
    (host, h)
}

impl Host {
    /// [`Host::ok_mv`] starting 50 of this device's motion ticks from now.
    fn ok_mv_dma(&mut self, motor: u8, n: u32, d1: i64) {
        let [a, b] = self.mv_in(motor, 50, n, d1);
        a.unwrap();
        b.unwrap();
    }
}

/// The played steps of motor `k` from log entry `from` on.
fn played_of(h: &SimHandle, from: usize, k: u8) -> Vec<(Tick, i8)> {
    h.outputs().timed_log[from..]
        .iter()
        .filter(|e| e.1 == k)
        .map(|e| (e.0, e.2))
        .collect()
}

/// Each follower played the leader's steps at the leader's instants, its
/// direction the leader's (the opposite for one of `invert`).
fn followers_follow(h: &SimHandle, from: usize, invert: u8, what: &str) -> usize {
    let lead = played_of(h, from, 1);
    for f in [2u8, 3] {
        let want: Vec<_> = if invert & (1 << f) != 0 {
            lead.iter().map(|(t, d)| (*t, -d)).collect()
        } else {
            lead.clone()
        };
        assert_eq!(played_of(h, from, f), want, "{what}: follower {f}");
    }
    lead.len()
}

/// precise-dma groups on the pins: limits per grouping from the
/// firmware's table; a join and a split play nothing; joined, the
/// members on three other ports step on the leader's slots (the inverted
/// one's DIR opposite), every member's DIR setup and hold kept (the
/// decoder's slot rules: no violation); split, each moves on its own; the
/// mirror relation on every motor's played steps after each move.
#[test]
fn sim_group_dma_pins() {
    let (mut host, h) = spawn_dma_dev(31);
    let boot = host.call::<MotorGroupGetEp>(&());
    assert_eq!(boot.groups, [GROUP, 0, 0, 0]);
    let info = host.call::<Describe>(&());
    assert_eq!(boot.limit, info.caps.max_steps_per_tick);
    assert!(boot.limit > 0 && boot.limit_joined >= boot.limit);
    host.ok_mv_dma(0, 4, ONE / 2);
    host.ok_mv_dma(1, 21, ONE / 2);
    host.ok_mv_dma(2, 13, -ONE / 4);
    host.ok_mv_dma(3, 31, ONE / 4);
    host.settle();
    check_mirror(&mut host, &h);
    for (inv, d1, n) in [
        (0b1000u8, ONE / 3, 40u32),
        (0b1000, -ONE / 2, 50),
        (0b0100, 2 * ONE + 7, 30),
        (0b1100, -5 * ONE - 3, 17),
        (0, ONE, 9),
    ] {
        let at = h.outputs().timed_log.len();
        let s = host.set(true, inv).unwrap();
        assert_eq!((s.joined, s.invert, s.limit), (1, inv, boot.limit_joined));
        host.settle();
        assert_eq!(h.outputs().timed_log.len(), at, "a join plays nothing");
        let [a, _] = host.mv_in(2, 50, 4, ONE);
        assert_eq!(a, Err(EnqueueError::Grouped));
        // Joined moves both ways (a reversal at the second).
        host.ok_mv_dma(1, n, d1);
        host.settle();
        host.ok_mv_dma(1, n / 2 + 1, -d1 / 2);
        host.settle();
        check_mirror(&mut host, &h);
        let k = followers_follow(&h, at, inv, &format!("mask {inv:#b}"));
        assert!(k > 0);
        assert!(played_of(&h, at, 0).is_empty());
        let s = host.set(false, 0).unwrap();
        assert_eq!(s.limit, boot.limit);
        for m in 1..4u8 {
            host.ok_mv_dma(m, 7, ONE / (1 + i64::from(m)));
        }
        host.settle();
        check_mirror(&mut host, &h);
    }
    let st = h.outputs().dma_stats.unwrap();
    assert_eq!((st.violations, st.ring.lost), (0, 0), "{st:?}");
    assert!(host.faults.is_empty(), "{:?}", host.faults);
    drop(host);
    let _ = h.stop();
}

/// A halt mid joined move stops every member on the same slot: the
/// followers' played steps are the leader's to the end, and every
/// member's reported position is its played steps (the halt's exact
/// count per member).
#[test]
fn sim_group_dma_halt_mid_move() {
    for (seed, wait) in [(32u64, 3_100u64), (33, 7_450), (34, 12_020)] {
        let (mut host, h) = spawn_dma_dev(seed);
        host.set(true, 0b0100).unwrap();
        let at = h.outputs().timed_log.len();
        host.ok_mv_dma(1, 4000, 3 * ONE / 2);
        host.c.sleep(Duration::from_micros(wait));
        host.call::<HaltEp>(&Halt);
        host.settle();
        let k = followers_follow(&h, at, 0b0100, &format!("seed {seed}"));
        assert!(k > 0 && k < 6000, "seed {seed}: {k}");
        check_mirror(&mut host, &h);
        let st = h.outputs().dma_stats.unwrap();
        assert_eq!(st.violations, 0);
        // Split and move on: positions stay consistent.
        host.set(false, 0).unwrap();
        host.ok_mv_dma(3, 9, -ONE / 2);
        host.settle();
        check_mirror(&mut host, &h);
        drop(host);
        let _ = h.stop();
    }
}

/// A lock-out mid joined move: playback stops for every member at once
/// and stays stopped (nothing more plays, the grouping can no longer
/// change); what the rings dropped counts once per member.
#[test]
fn sim_group_dma_lock_out_stays_stopped() {
    let (mut host, h) = spawn_dma_dev(35);
    host.set(true, 0b1000).unwrap();
    let before: Vec<i64> = (0..4).map(|m| whole_steps(host.pos(m).position)).collect();
    let at = h.outputs().timed_log.len();
    host.ok_mv_dma(1, 4000, ONE / 2);
    host.c.sleep(Duration::from_millis(60));
    h.inject_fault(
        Fault {
            source: FaultSource::System,
            code: FaultCode::InternalError,
            severity: Severity::Shutdown,
            tick: 0,
            detail: 0,
        },
        true,
    );
    host.c.sleep(Duration::from_millis(20));
    let stopped = h.outputs().timed_log.len();
    host.c.sleep(Duration::from_millis(100));
    assert_eq!(
        h.outputs().timed_log.len(),
        stopped,
        "nothing plays after a lock-out"
    );
    followers_follow(&h, at, 0b1000, "lock-out");
    let after: Vec<i64> = (0..4).map(|m| whole_steps(host.pos(m).position)).collect();
    let o = h.outputs();
    let handed: u64 = (0..4).map(|m| after[m].abs_diff(before[m])).sum();
    assert!(o.discarded_steps > 0, "a lock-out mid-move drops steps");
    assert_eq!((o.timed_log.len() - at) as u64 + o.discarded_steps, handed);
    assert_eq!(host.call::<MotorGroupGetEp>(&()).joined, 1);
    assert_eq!(host.set(false, 0), Err(MotorGroupError::Faulted));
    drop(host);
    let _ = h.stop();
}

/// A hung motion tick mid joined move: the pacer's gate closes (the idle
/// dead-man) and every member stops on the same slot; nothing plays
/// afterwards.
#[test]
fn sim_group_dma_gate_trip() {
    let (mut host, h) = spawn_dma_dev(36);
    host.set(true, 0b0100).unwrap();
    let at = h.outputs().timed_log.len();
    host.ok_mv_dma(1, 4000, ONE);
    host.c.sleep(Duration::from_millis(20));
    h.dma().skip_ticks(200);
    host.c.sleep(Duration::from_millis(30));
    let st = h.outputs().dma_stats.unwrap();
    assert!(st.gate_trips > 0, "{st:?}");
    let stopped = h.outputs().timed_log.len();
    host.c.sleep(Duration::from_millis(5));
    // The hung ticks still skipped: nothing plays.
    assert_eq!(h.outputs().timed_log.len(), stopped);
    let k = followers_follow(&h, at, 0b0100, "gate trip");
    assert!(k > 0);
    drop(host);
    let _ = h.stop();
}
