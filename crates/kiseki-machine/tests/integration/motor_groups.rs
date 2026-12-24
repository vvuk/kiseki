// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups on the host, end to end on the simulator in virtual time
//! (`docs/host-architecture.md` "Motor groups", K-841): the
//! Trident's three Z motors as one group on a simulated H7 precise-ring
//! device that carries it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common::*;
use kiseki_config::PrinterConfig;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::{
    EndpointId, MotorGroupError, MotorGroupGetEp, MotorGroupResult, MotorGroupSet, MotorGroupSetEp,
    StartStream, StreamStart, WireKey,
};
use kiseki_sim::{RequestFate, SimStepOutput, SimTimedSpec};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn trident(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let t =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    config_text(test, &edit(t))
}

/// The Trident's devices on burst carrying their groups (the main
/// board's H7 slot-loop limit for every grouping).
fn burst_groups() -> SimOptions {
    SimOptions {
        motor_groups: true,
        bed_tilt: [0.0, 0.004, -0.003],
        ..sim_opts([150.0, 150.0, 50.0])
    }
}

fn ring(groups: bool) -> SimOptions {
    SimOptions {
        step_output: SimStepOutput::PreciseRing(SimTimedSpec::H7),
        motor_groups: groups,
        bed_tilt: [0.0, 0.004, -0.003],
        ..sim_opts([150.0, 150.0, 50.0])
    }
}

/// Every motor's whole microsteps (the host's, bit-exact with the device)
/// equal the steps the simulated pins played, at rest.
fn mirror_holds(m: &Machine, sim: &SimPrinter, what: &str) {
    m.wait_idle().unwrap();
    m.clock().sleep(Duration::from_millis(200));
    let played = sim.motor_steps();
    let p = m.position();
    for (i, mp) in p.motors.iter().enumerate() {
        assert_eq!(
            mp.usteps, played[i],
            "{what}: {} host {} played {}",
            mp.stepper, mp.usteps, played[i]
        );
    }
}

fn z_group(m: &Machine) -> MotorGroupStatus {
    let g = m.motor_groups();
    assert_eq!(g.len(), 1, "{g:?}");
    assert_eq!(g[0].role, "z");
    g[0].clone()
}

/// The device carries the group: `Ready` has it joined, homing and moves
/// run joined, every member's position is what its pins played; `disable`
/// and `enable` keep the invariant.
#[test]
fn ready_has_every_group_joined() {
    let cfg = trident("mg-ready", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    let g = z_group(&m);
    assert!(g.joined);
    assert_eq!(g.members, ["z-front-left", "z-rear", "z-front-right"]);
    // The simulated device's table is the image's (`group_ring_limits`
    // from the board's pins, as `firmware_grouping_limits` and the
    // firmware compute it): 3 split, 13 joined (the Z group's DIR pins on
    // ports B and G, `motor_group::group_extra`).
    assert_eq!(limits(&m), (3, 13));
    m.home(&[]).unwrap();
    mirror_holds(&m, &sim, "homed");
    for z in [20.0, 5.5, 31.25] {
        m.move_to([Some(120.0), Some(140.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
    }
    let p = m.position();
    let zs: Vec<f64> = p
        .motors
        .iter()
        .filter(|q| q.stepper.starts_with("z-"))
        .map(|q| q.mm)
        .collect();
    for z in &zs {
        assert!((z - zs[0]).abs() < 1e-3, "{zs:?}");
    }
    m.disable().unwrap();
    assert!(z_group(&m).joined, "disable leaves the grouping");
    m.enable().unwrap();
    assert!(z_group(&m).joined);
    m.shutdown().unwrap();
    sim.stop();
}

/// The bring-up step-rate check uses the all-joined limit: the Trident's
/// belts and Z need more than an H7 ring's limit with five schedules
/// (3 per tick), and less than the joined limit.
#[test]
fn step_rate_check_uses_joined_limit() {
    let cfg = trident("mg-rate", |t| t);
    let (sim, links) = SimPrinter::spawn(&cfg, &ring(false)).unwrap();
    let e = Machine::start(cfg.clone(), links, MachineOptions::default())
        .err()
        .unwrap();
    assert!(matches!(e, MachineError::StepRate { .. }), "{e}");
    sim.stop();
    let (sim, links) = SimPrinter::spawn(&cfg, &ring(true)).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    // Connected and configured: split until `enable`.
    assert!(!z_group(&m).joined);
    m.shutdown().unwrap();
    sim.stop();
}

/// Z tilt on a tilted bed: each correction runs split (every member its
/// own move), the group joins after, and joined moves follow; every
/// member's position stays what its pins played.
#[test]
fn ztilt_corrections_split_and_rejoin() {
    let cfg = trident("mg-ztilt", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    m.home(&[]).unwrap();
    let r = m.z_tilt_adjust(&mut |e| println!("{e:?}")).unwrap();
    println!("{r:?}");
    assert!(r.total.iter().any(|(_, d)| *d != 0.0), "no correction ran");
    assert!(z_group(&m).joined);
    mirror_holds(&m, &sim, "after Z tilt");
    m.move_to([Some(150.0), Some(150.0), Some(12.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "joined move after Z tilt");
    m.shutdown().unwrap();
    sim.stop();
}

/// A group the device does not carry (burst) runs its motors as today:
/// the streams are those of the same config with `group=#false`.
#[test]
fn unused_group_streams_as_opted_out() {
    let role = "z \"z-front-left\" \"z-rear\" \"z-front-right\"\n";
    let mut logs = Vec::new();
    for (k, edit) in [role.to_string(), role.replace('\n', " group=#false\n")]
        .into_iter()
        .enumerate()
    {
        let cfg = trident(&format!("mg-unused-{k}"), |t| {
            assert!(t.contains(role));
            t.replace(role, &edit)
        });
        assert_eq!(cfg.motor_groups.len(), 1 - k);
        let so = SimOptions {
            record_segments: true,
            ..sim_opts([150.0, 150.0, 50.0])
        };
        let (m, sim) = bring_up(&cfg, &so);
        assert!(m.motor_groups().is_empty());
        m.home(&[]).unwrap();
        m.move_to([Some(100.0), Some(120.0), Some(15.0)], 200.0)
            .unwrap();
        m.wait_idle().unwrap();
        logs.push(format!("{:?}", sim.device(0).outputs().segment_log));
        m.shutdown().unwrap();
        sim.stop();
    }
    assert!(logs[0].len() > 100);
    assert_eq!(logs[0], logs[1]);
}

/// Group and stream requests the main device received while a [`Script`]
/// was installed, in order.
type Log = Arc<Mutex<Vec<(WireKey, Vec<u8>)>>>;

/// Fates queued per request key.
type Fates = Arc<Mutex<Vec<(WireKey, VecDeque<RequestFate>)>>>;

/// A test script on device 0's requests: each motor-group request and
/// stream start is logged; the fates queued per key are used in order
/// (then `Pass`).
struct Script {
    log: Log,
    fates: Fates,
}

impl Script {
    fn install(sim: &SimPrinter, fates: Vec<(WireKey, Vec<RequestFate>)>) -> Script {
        let log = Log::default();
        let fates = Arc::new(Mutex::new(
            fates
                .into_iter()
                .map(|(k, v)| (k, VecDeque::from(v)))
                .collect::<Vec<_>>(),
        ));
        let (l, f) = (log.clone(), fates.clone());
        let watched = [
            MotorGroupSetEp::REQ_ID,
            MotorGroupGetEp::REQ_ID,
            StartStream::REQ_ID,
        ];
        sim.device(0).hook_requests(Some(Box::new(move |key, body| {
            if watched.contains(&key) {
                l.lock().unwrap().push((key, body.to_vec()));
            }
            let mut f = f.lock().unwrap();
            f.iter_mut()
                .find(|(k, _)| *k == key)
                .and_then(|(_, q)| q.pop_front())
                .unwrap_or(RequestFate::Pass)
        })));
        Script { log, fates }
    }

    /// Every queued fate was used.
    fn used_up(&self) -> bool {
        self.fates.lock().unwrap().iter().all(|(_, q)| q.is_empty())
    }

    fn sets(&self) -> Vec<MotorGroupSet> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k == MotorGroupSetEp::REQ_ID)
            .map(|(_, b)| kiseki_proto::decode(b).unwrap())
            .collect()
    }

    fn gets(&self) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k == MotorGroupGetEp::REQ_ID)
            .count()
    }

    /// Device motors a stream started on.
    fn streamed(&self) -> Vec<u8> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k == StartStream::REQ_ID)
            .map(|(_, b)| kiseki_proto::decode::<StreamStart>(b).unwrap().motor)
            .collect()
    }
}

fn refuse(e: MotorGroupError) -> RequestFate {
    RequestFate::answer(&MotorGroupResult::Err(e))
}

/// The Z members (machine motor indices, leader first) and their device
/// motor indices.
fn z_members(m: &Machine) -> (Vec<usize>, Vec<u8>) {
    let p = m.position();
    let g = z_group(m);
    let idx: Vec<usize> = g
        .members
        .iter()
        .map(|n| p.motors.iter().position(|q| &q.stepper == n).unwrap())
        .collect();
    let dev = idx.iter().map(|&i| p.motors[i].index).collect();
    (idx, dev)
}

/// The members' played steps relative to the leader's: unchanged when no
/// member moved apart from the others.
fn skew(sim: &SimPrinter, members: &[usize]) -> Vec<i64> {
    let s = sim.motor_steps();
    members.iter().map(|&i| s[i] - s[members[0]]).collect()
}

/// [`mirror_holds`] for a machine that may be faulted (no `wait_idle`).
fn pins_match(m: &Machine, sim: &SimPrinter, what: &str) {
    m.clock().sleep(Duration::from_millis(300));
    let played = sim.motor_steps();
    for (i, mp) in m.position().motors.iter().enumerate() {
        assert_eq!(
            mp.usteps, played[i],
            "{what}: {} host {} played {}",
            mp.stepper, mp.usteps, played[i]
        );
    }
}

/// A bed tilted enough that each correction reaches the split limit.
fn steep() -> SimOptions {
    SimOptions {
        bed_tilt: [0.0, 0.008, -0.006],
        ..ring(true)
    }
}

fn faulted(m: &Machine) -> bool {
    matches!(m.state(), State::Faulted(_))
}

/// Z tilt, split refused (`Busy`): the round fails before any motion,
/// nothing but the probing moved (no member apart from the others, no
/// member streamed on its own), the group stays joined and the machine
/// `Ready`. A `Faulted` answer takes the device-fault path instead.
#[test]
fn ztilt_split_refused_nothing_moved() {
    let cfg = trident("mg-split-refused", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let (zs, zdev) = z_members(&m);
    let before = skew(&sim, &zs);
    let sc = Script::install(
        &sim,
        vec![(MotorGroupSetEp::REQ_ID, vec![refuse(MotorGroupError::Busy)])],
    );
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
    assert!(
        e.to_string().contains("split refused Busy; nothing moved"),
        "{e}"
    );
    assert!(sc.used_up());
    assert_eq!(sc.sets().len(), 1, "no join after a refused split");
    assert!(!sc.sets()[0].joined);
    assert!(
        !sc.streamed().iter().any(|d| zdev[1..].contains(d)),
        "a follower streamed: {:?}",
        sc.streamed()
    );
    assert_eq!(m.state(), State::Ready);
    assert!(z_group(&m).joined);
    assert_eq!(skew(&sim, &zs), before, "a member moved apart");
    mirror_holds(&m, &sim, "split refused");
    // `Faulted`: the device-fault path; `recover` back to Ready, joined.
    let _sc = Script::install(
        &sim,
        vec![(
            MotorGroupSetEp::REQ_ID,
            vec![refuse(MotorGroupError::Faulted)],
        )],
    );
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("{e}");
    assert!(faulted(&m), "{e}");
    assert!(
        e.to_string()
            .contains("split refused: the device is faulted"),
        "{e}"
    );
    assert_eq!(skew(&sim, &zs), before, "a member moved apart");
    pins_match(&m, &sim, "split refused Faulted");
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(z_group(&m).joined);
    m.home(&[]).unwrap();
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    mirror_holds(&m, &sim, "Z tilt after");
    m.shutdown().unwrap();
    sim.stop();
}

/// Z tilt, the split request lost: the host reads `get`, which shows the
/// group joined: the round fails as refused, nothing moved, `Ready`; with
/// `get` unanswered too: the link-loss path (the machine faults), nothing
/// moved.
#[test]
fn ztilt_split_lost_reads_state() {
    let cfg = trident("mg-split-lost", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let (zs, zdev) = z_members(&m);
    let before = skew(&sim, &zs);
    let sc = Script::install(
        &sim,
        vec![(MotorGroupSetEp::REQ_ID, vec![RequestFate::Lose])],
    );
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("{e}");
    assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
    assert!(e.to_string().contains("reads joined; nothing moved"), "{e}");
    assert!(sc.used_up());
    assert_eq!((sc.sets().len(), sc.gets()), (1, 1));
    assert!(!sc.streamed().iter().any(|d| zdev[1..].contains(d)));
    assert_eq!(m.state(), State::Ready);
    assert!(z_group(&m).joined);
    assert_eq!(skew(&sim, &zs), before);
    mirror_holds(&m, &sim, "split lost");
    let sc = Script::install(
        &sim,
        vec![
            (MotorGroupSetEp::REQ_ID, vec![RequestFate::Lose]),
            (MotorGroupGetEp::REQ_ID, vec![RequestFate::Lose]),
        ],
    );
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("{e}");
    assert!(sc.used_up());
    assert!(faulted(&m), "{e}");
    assert!(e.to_string().contains("and so is `get`"), "{e}");
    assert!(!sc.streamed().iter().any(|d| zdev[1..].contains(d)));
    assert_eq!(skew(&sim, &zs), before, "nothing moved");
    pins_match(&m, &sim, "split and get lost");
    m.shutdown().unwrap();
    sim.stop();
}

/// Z tilt, the split's and the join's replies lost (both applied): the
/// host reads `get` each time, finds the device as it asked, and the run
/// goes on to its end, joined, every member's position its played steps.
#[test]
fn ztilt_split_reply_lost_reads_state() {
    let cfg = trident("mg-reply-lost", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let (zs, zdev) = z_members(&m);
    let before = skew(&sim, &zs);
    let sc = Script::install(
        &sim,
        vec![(
            MotorGroupSetEp::REQ_ID,
            vec![RequestFate::LoseReply, RequestFate::LoseReply],
        )],
    );
    let r = m.z_tilt_adjust(&mut |_| {}).unwrap();
    println!("{r:?}");
    assert!(sc.used_up());
    assert!(sc.gets() >= 2, "each lost reply read back");
    assert!(sc.streamed().iter().any(|d| zdev[1..].contains(d)));
    assert_ne!(skew(&sim, &zs), before, "the corrections ran");
    assert_eq!(m.state(), State::Ready);
    assert!(z_group(&m).joined);
    mirror_holds(&m, &sim, "split and join replies lost");
    m.shutdown().unwrap();
    sim.stop();
}

/// Z tilt, the join after a correction refused (`Busy` at every retry):
/// the machine faults, the correction stays applied and is named, Z is
/// unhomed, the group split; `recover` joins it again (a new `K` from the
/// members' positions) and joined moves keep every member's pins exact. A
/// lost join that `get` reads split faults the same way.
#[test]
fn ztilt_join_refused_faults() {
    let cfg = trident("mg-join-refused", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let (zs, _) = z_members(&m);
    let before = skew(&sim, &zs);
    let busy = vec![refuse(MotorGroupError::Busy); JOIN_BUSY_TRIES];
    for (k, fates) in [busy, vec![RequestFate::Lose]].into_iter().enumerate() {
        let joins = fates.len();
        let mut script = vec![RequestFate::Pass];
        script.extend(fates);
        let sc = Script::install(&sim, vec![(MotorGroupSetEp::REQ_ID, script)]);
        let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
        println!("{e}");
        assert!(sc.used_up());
        let s = sc.sets();
        assert_eq!(s.len(), 1 + joins, "{s:?}");
        assert!(!s[0].joined && s[1..].iter().all(|x| x.joined));
        assert!(faulted(&m), "{e}");
        let t = e.to_string();
        let why = if k == 0 {
            "join refused Busy"
        } else {
            "join unanswered"
        };
        assert!(t.contains(why), "{t}");
        assert!(
            t.contains("this correction was applied (z-front-left"),
            "{t}"
        );
        assert!(t.contains("Z is not homed"), "{t}");
        assert!(!m.homed()[2]);
        assert!(!z_group(&m).joined);
        assert_ne!(skew(&sim, &zs), before, "the correction ran");
        pins_match(&m, &sim, "join refused");
        assert_eq!(m.recover().unwrap(), State::Ready);
        assert!(z_group(&m).joined, "recover joins");
        m.home(&[]).unwrap();
        mirror_holds(&m, &sim, "homed after recover");
        m.move_to([Some(150.0), Some(150.0), Some(14.0)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, "joined move after recover");
    }
    m.shutdown().unwrap();
    sim.stop();
}

/// A fault in the middle of a split correction: the machine faults with
/// the group split (the run's skew unknown); `recover` joins it again and
/// every member's position is what its pins played, before and after a
/// joined move.
#[test]
fn recover_rejoins_split_group() {
    let cfg = trident("mg-recover", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let (zs, _) = z_members(&m);
    let before = skew(&sim, &zs);
    let split = Arc::new(Mutex::new(false));
    let sp = split.clone();
    sim.device(0).hook_requests(Some(Box::new(move |key, body| {
        if key == MotorGroupSetEp::REQ_ID
            && !kiseki_proto::decode::<MotorGroupSet>(body).unwrap().joined
        {
            *sp.lock().unwrap() = true;
        }
        RequestFate::Pass
    })));
    let inj = sim.device(0).fault_injector();
    let out = sim.device(0).outputs_handle();
    let (_, zdev) = z_members(&m);
    let follower = usize::from(zdev[1]);
    let clk = m.clock();
    let r = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "mid-correction", || {
                for _ in 0..20_000 {
                    if *split.lock().unwrap() {
                        break;
                    }
                    clk.sleep(Duration::from_millis(1));
                }
                assert!(*split.lock().unwrap(), "no split");
                // Inside the correction move: a follower's own steps on
                // its pins, then a little more.
                let at = out.lock().unwrap().steps[follower];
                for _ in 0..20_000 {
                    if out.lock().unwrap().steps[follower] != at {
                        break;
                    }
                    clk.sleep(Duration::from_millis(1));
                }
                clk.sleep(Duration::from_millis(20));
                inj.inject(
                    kiseki_proto::Fault {
                        source: kiseki_proto::FaultSource::System,
                        code: kiseki_proto::FaultCode::Late,
                        severity: kiseki_proto::Severity::StopMotion,
                        tick: 0,
                        detail: 0,
                    },
                    false,
                );
            })
            .unwrap();
        let r = m.z_tilt_adjust(&mut |_| {});
        h.join().unwrap();
        r
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(faulted(&m), "{e}");
    assert!(e.to_string().contains("stopped part way"), "{e}");
    assert!(!z_group(&m).joined, "faulted while split");
    let mid = skew(&sim, &zs);
    assert_ne!(mid, before, "the correction had started");
    // The host re-reads the positions at `recover` (the stop's are not
    // known before).
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(z_group(&m).joined, "recover joins");
    assert_eq!(skew(&sim, &zs), mid, "the join moved nothing");
    mirror_holds(&m, &sim, "recovered");
    m.home(&[]).unwrap();
    m.move_to([Some(140.0), Some(150.0), Some(9.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "joined move after recover");
    assert_eq!(skew(&sim, &zs), mid, "joined moves keep the skew");
    m.shutdown().unwrap();
    sim.stop();
}

/// Device 0's limits: (split, all joined), from the device.
fn limits(m: &Machine) -> (u8, u8) {
    m.with_devices(|devs, _| {
        let st = devs[0].client.request::<MotorGroupGetEp>(&()).unwrap();
        (devs[0].info.caps.max_steps_per_tick, st.limit_joined)
    })
}

/// Largest |steps| of one sample of each device motor (needs
/// `record_steps`), from sample `from` of the log on.
fn peak_steps(sim: &SimPrinter, from: usize) -> Vec<i32> {
    let o = sim.device(0).outputs();
    let mut peak = vec![0; o.steps.len()];
    for &(_, motor, steps, _) in &o.sample_log[from.min(o.sample_log.len())..] {
        let p = &mut peak[usize::from(motor)];
        *p = (*p).max(steps.abs());
    }
    peak
}

/// A Z tilt correction runs split, so the planner caps it at the split
/// grouping's limit (no sample of a member above it; the simulated device
/// would fault `Late`), while joined Z moves run above that limit.
#[test]
fn ztilt_correction_capped_at_split_limit() {
    // Corrections run at `probe-speed`: 15 mm/s (4.8 steps per sample)
    // is above the split limit's 9.4 mm/s.
    let cfg = trident("mg-cap", |t| {
        // (not above the Z homing speed)
        assert!(t.contains("    probe-speed 5\n") && t.contains("        speed 5\n"));
        t.replace("    probe-speed 5\n", "    probe-speed 15\n")
            .replace("        speed 5\n", "        speed 15\n")
    });
    let so = SimOptions {
        record_steps: true,
        ..steep()
    };
    let (m, sim) = bring_up(&cfg, &so);
    let (split, joined) = limits(&m);
    assert!(split < joined, "{split} {joined}");
    m.home(&[]).unwrap();
    let (_, zdev) = z_members(&m);
    let from = sim.device(0).outputs().sample_log.len();
    let mut corrected = Vec::new();
    m.z_tilt_adjust(&mut |e| {
        if let ZTiltEvent::Corrected { corrections, .. }
        | ZTiltEvent::CoarseCorrected { corrections, .. } = e
        {
            corrected.extend(corrections.iter().map(|c| c.1.abs()));
        }
    })
    .unwrap();
    assert!(
        corrected.iter().any(|&c| c > 1.0),
        "no correction long enough to cruise: {corrected:?}"
    );
    let peak = peak_steps(&sim, from);
    // The followers have samples of their own only while split.
    let followers: Vec<i32> = zdev[1..].iter().map(|&d| peak[usize::from(d)]).collect();
    println!("split {split} joined {joined} follower peaks {followers:?}");
    assert!(
        followers.iter().all(|&p| p <= i32::from(split)),
        "{followers:?} above the split limit {split}"
    );
    assert!(
        followers.contains(&i32::from(split)),
        "the cap never bound: {followers:?}"
    );
    // A joined Z move at Z's max-velocity runs above the split limit.
    let from = sim.device(0).outputs().sample_log.len();
    m.move_to([None, None, Some(40.0)], 200.0).unwrap();
    m.wait_idle().unwrap();
    let lead = peak_steps(&sim, from)[usize::from(zdev[0])];
    assert!(lead > i32::from(split), "joined Z peak {lead}");
    assert_eq!(m.state(), State::Ready);
    mirror_holds(&m, &sim, "after");
    m.shutdown().unwrap();
    sim.stop();
}

/// A print through the queue at the joined limit: the belts' samples above
/// what the split (ungrouped) grouping allows, Z layers and the extruder
/// with them; no fault, and every member's position is its played steps.
#[test]
fn print_at_the_joined_limit() {
    let cfg = trident("mg-print", |t| t);
    let so = SimOptions {
        record_steps: true,
        ..ring(true)
    };
    let (m, sim) = bring_up(&cfg, &so);
    let (split, _) = limits(&m);
    m.home(&[]).unwrap();
    let from = sim.device(0).outputs().sample_log.len();
    // Diagonals move one belt only, at sqrt(2) times the feed.
    for layer in 1..=3 {
        let z = 0.3 * f64::from(layer);
        m.queue_move([Some(50.0), Some(50.0), Some(z)], None, 15.0)
            .unwrap();
        m.queue_move([Some(250.0), Some(250.0), None], None, 300.0)
            .unwrap();
        m.queue_move([Some(50.0), Some(250.0), None], None, 300.0)
            .unwrap();
        m.queue_move([Some(250.0), Some(50.0), None], None, 300.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    let peak = peak_steps(&sim, from);
    let p = m.position();
    let belts: Vec<i32> = p
        .motors
        .iter()
        .filter(|q| q.stepper.starts_with("belt"))
        .map(|q| peak[usize::from(q.index)])
        .collect();
    println!("split {split} belt peaks {belts:?}");
    assert!(
        belts.iter().any(|&b| b > i32::from(split)),
        "{belts:?}: Late on the split grouping"
    );
    mirror_holds(&m, &sim, "print");
    m.shutdown().unwrap();
    sim.stop();
}

/// The Trident with these Z steppers' `invert-direction` set.
fn inverted(test: &str, members: &[&str]) -> PrinterConfig {
    trident(test, |t| {
        let mut t = t;
        for n in members {
            let head = format!("stepper \"{n}\" motor=");
            let at = t.find(&head).unwrap();
            let end = at + t[at..].find("invert-direction #false").unwrap();
            t.replace_range(
                end..end + "invert-direction #false".len(),
                "invert-direction #true",
            );
        }
        t
    })
}

/// The Z members' physical travel agrees (the bed is not racked), mm.
fn level(m: &Machine, sim: &SimPrinter, what: &str) {
    level_of(&z_members(m).0, sim, what);
}

/// [`level`] for these members (machine motor indices).
fn level_of(zs: &[usize], sim: &SimPrinter, what: &str) {
    let mm = sim.motor_mm();
    for &i in &zs[1..] {
        assert!(
            (mm[i] - mm[zs[0]]).abs() < 1e-3,
            "{what}: racked {:?}",
            zs.iter().map(|&i| mm[i]).collect::<Vec<_>>()
        );
    }
}

/// Session 1 brings `first` up on the simulated printer (wired as
/// `wired`), enables (joins), moves Z when `move_z`, and dies (its links
/// cut, the device keeps running, joined). Session 2 brings `second` up.
/// Returns session 2's machine, unenabled, with the script installed before
/// it connected.
fn restart(
    wired: &PrinterConfig,
    first: &PrinterConfig,
    second: &PrinterConfig,
    move_z: bool,
    before_cut: impl FnOnce(&SimPrinter),
) -> (SimPrinter, Script, Result<Machine, MachineError>) {
    use kiseki_machine::sim::Reattach;
    let (sim, links) = SimPrinter::spawn(wired, &ring(true)).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(first.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert!(z_group(&m).joined);
    if move_z {
        m.home(&[]).unwrap();
        m.move_to([None, None, Some(17.3)], 200.0).unwrap();
        mirror_holds(&m, &sim, "session 1");
    }
    before_cut(&sim);
    for p in &ports {
        p.sever();
    }
    let clk = sim.clock().clone();
    let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
    clk.sleep(Duration::from_millis(50));
    let sc = Script::install(&sim, Vec::new());
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(second.clone(), links, MachineOptions::default());
    (sim, sc, m)
}

fn late_fault() -> kiseki_proto::Fault {
    kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: kiseki_proto::FaultCode::Late,
        severity: kiseki_proto::Severity::StopMotion,
        tick: 0,
        detail: 0,
    }
}

/// A daemon restart with the device still joined (motors holding, a
/// fault latched): the new bring-up clears the fault, then finds the group
/// joined and splits it before reading the positions (each member at its
/// derived position), `enable` joins again; homing and Z moves keep every
/// member's position its played steps.
#[test]
fn bring_up_splits_joined_device() {
    let cfg = trident("mg-restart", |t| t);
    let (sim, sc, m) = restart(&cfg, &cfg, &cfg, true, |sim| {
        sim.device(0).inject_fault(late_fault(), false);
        sim.clock().sleep(Duration::from_millis(20));
    });
    let m = m.unwrap();
    let s = sc.sets();
    assert_eq!(s.len(), 1, "{s:?}");
    assert!(!s[0].joined, "bring-up splits");
    assert!(sc.gets() >= 1);
    assert!(!z_group(&m).joined);
    pins_match(&m, &sim, "after the restart");
    m.enable().unwrap();
    let s = sc.sets();
    assert!(s.len() == 2 && s[1].joined && s[1].invert == 0, "{s:?}");
    m.home(&[]).unwrap();
    for z in [8.0, 23.5] {
        m.move_to([Some(120.0), Some(100.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
        level(&m, &sim, &format!("Z {z}"));
    }
    m.shutdown().unwrap();
    sim.stop();
}

/// The restart with `invert-direction` changed on one Z motor between the
/// runs (the motor is wired reversed; the first run's config was wrong
/// and its run moved no Z): bring-up splits the group the old run joined
/// with mask 0, `enable` joins with the new config's mask, and the first Z
/// moves step every member as the config says: the bed does not rack.
#[test]
fn restart_with_changed_inversion() {
    let old = trident("mg-inv-old", |t| t);
    let new = inverted("mg-inv-new", &["z-rear"]);
    let (sim, sc, m) = restart(&new, &old, &new, false, |_| {});
    let m = m.unwrap();
    assert!(!z_group(&m).joined);
    m.enable().unwrap();
    let (_, zdev) = z_members(&m);
    let s = sc.sets();
    assert!(!s[0].joined, "{s:?}");
    let join = s.last().unwrap();
    assert!(join.joined && join.invert == 1 << zdev[1], "{s:?}");
    m.home(&[]).unwrap();
    level(&m, &sim, "homed");
    let (zs, _) = z_members(&m);
    let s0 = sim.motor_steps();
    for z in [12.0, 30.25, 6.5] {
        m.move_to([Some(150.0), Some(150.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
        level(&m, &sim, &format!("Z {z}"));
    }
    // The reversed member's pins counted exactly the other way.
    let s1 = sim.motor_steps();
    let d = |i: usize| s1[i] - s0[i];
    assert_ne!(d(zs[0]), 0);
    assert_eq!(d(zs[1]), -d(zs[0]));
    assert_eq!(d(zs[2]), d(zs[0]));
    m.shutdown().unwrap();
    sim.stop();
}

/// Inverted members end to end (`inverted` members of the Trident's Z):
/// the join's mask is relative to the leader (`mask`: indices into the
/// group's members), homing, Z moves and Z tilt keep the bed level and
/// every member's position its played steps.
fn inverted_end_to_end(test: &str, members: &[&str], mask: &[usize]) {
    let cfg = inverted(test, members);
    let (sim, links) = SimPrinter::spawn(&cfg, &ring(true)).unwrap();
    let sc = Script::install(&sim, Vec::new());
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let (_, zdev) = z_members(&m);
    let want = mask.iter().fold(0u8, |a, &k| a | 1 << zdev[k]);
    let join = sc.sets().into_iter().rfind(|s| s.joined).unwrap();
    assert_eq!(join.invert, want, "{members:?}");
    m.home(&[]).unwrap();
    level(&m, &sim, "homed");
    m.move_to([Some(150.0), Some(150.0), Some(21.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "Z move");
    level(&m, &sim, "Z move");
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    assert!(z_group(&m).joined);
    mirror_holds(&m, &sim, "Z tilt");
    m.move_to([Some(150.0), Some(150.0), Some(7.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "after Z tilt");
    m.shutdown().unwrap();
    sim.stop();
}

/// The constant part of a Z move gives a joined group's followers too, by
/// their leader, also one that turns the other way.
#[test]
fn a_moves_constant_part_has_the_followers() {
    let cfg = inverted("mg-cruise", &["z-front-right"]);
    let so = SimOptions {
        record_steps: true,
        ..ring(true)
    };
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    assert!(z_group(&m).joined);
    let t = crate::move_times::handle(&m, || {
        m.queue_move([None, None, Some(30.0)], None, 5.0).unwrap();
    });
    let (n, _) = crate::move_times::motors_follow(&m, &sim, &t);
    assert_eq!(n, 3);
}

/// So does the history, joined, and split for a Z tilt correction.
#[test]
fn the_history_has_the_followers() {
    let cfg = inverted("mg-history", &["z-front-right"]);
    let so = SimOptions {
        record_steps: true,
        ..ring(true)
    };
    let (m, sim) = bring_up(&cfg, &so);
    let from = m.clock().now();
    m.home(&[]).unwrap();
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    m.queue_move([None, None, Some(30.0)], None, 5.0).unwrap();
    m.wait_idle().unwrap();
    assert!(z_group(&m).joined);
    let (zs, _) = z_members(&m);
    for i in zs {
        let n = crate::history::follows_the_pins(&m, &sim, i, from);
        println!("  motor {i}: {n} steps");
        assert!(n > 1000);
    }
}

/// One member inverted relative to the leader.
#[test]
fn inverted_member_end_to_end() {
    inverted_end_to_end("mg-inv-member", &["z-front-right"], &[2]);
}

/// An inverted leader: the other two are inverted relative to it.
#[test]
fn inverted_leader_end_to_end() {
    inverted_end_to_end("mg-inv-leader", &["z-front-left"], &[1, 2]);
}

/// The four-Z CoreXY (`configs/sim/corexy-4z-ebb36.kdl`) with its main
/// device on precise-ring, H7 and G0: the four Z motors one group, Z homed
/// on the toolhead's probe (a stop relayed to the joined leader on the
/// other device), Z moves and a print joined; the bed level and every
/// member's position its played steps.
fn four_z(spec: SimTimedSpec) {
    let t = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let cfg = config_text("mg-4z", &t);
    let so = SimOptions {
        step_output: SimStepOutput::PreciseRing(spec),
        motor_groups: true,
        ..sim_opts([150.0, 150.0, 40.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    let g = z_group(&m);
    assert!(g.joined);
    assert_eq!(g.members.len(), 4);
    let (split, joined) = limits(&m);
    println!("{spec:?}: split {split} joined {joined}");
    assert!(split < joined);
    m.home(&[]).unwrap();
    mirror_holds(&m, &sim, "homed");
    level(&m, &sim, "homed");
    for z in [10.0, 3.3, 25.0] {
        m.move_to([Some(120.0), Some(130.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
        level(&m, &sim, &format!("Z {z}"));
    }
    for layer in 1..=2 {
        m.queue_move(
            [Some(60.0), Some(60.0), Some(0.4 * f64::from(layer))],
            None,
            15.0,
        )
        .unwrap();
        m.queue_move([Some(240.0), Some(240.0), None], None, 200.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    mirror_holds(&m, &sim, "print");
    level(&m, &sim, "print");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn four_z_group_h7() {
    four_z(SimTimedSpec::H7);
}

#[test]
fn four_z_group_g0() {
    four_z(SimTimedSpec::G0);
}

/// The four-Z CoreXY on an STM32H723 variant of the simulator's mainboard
/// (written next to the config: the same pins, an H7 chip, so the main
/// device gets precise-dma), its four Z motors one group (two inverted).
fn four_z_dma(test: &str) -> PrinterConfig {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("machine-{test}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let board = std::fs::read_to_string(root().join("configs/sim/kiseki-sim-mainboard.board.kdl"))
        .unwrap()
        .replace("mcu \"STM32G0B1RE\"", "mcu \"STM32H723ZE\"")
        .replace("flash-kib 512", "flash-kib 1024");
    assert!(board.contains("STM32H723ZE"));
    std::fs::write(dir.join("kiseki-sim-mainboard-h7.board.kdl"), board).unwrap();
    let t = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "board=\"kiseki-sim-mainboard\"",
            "board=\"kiseki-sim-mainboard-h7\"",
        );
    let f = dir.join("printer.kdl");
    std::fs::write(&f, t).unwrap();
    let mut o = opts();
    o.board_dirs.push(dir.clone());
    o.board_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

fn dma(groups: bool) -> SimOptions {
    SimOptions {
        step_output: SimStepOutput::PreciseDma(kiseki_sim::SimDmaSpec::H7),
        motor_groups: groups,
        ..sim_opts([150.0, 150.0, 40.0])
    }
}

/// [`four_z`] on precise-dma: the group joined at `Ready`, its limit
/// per grouping the firmware's (`dma_group::dma_grouping_limits`), Z
/// homed on the toolhead's probe through the joined leader, Z moves and a
/// print joined; every member's position its played steps and the bed
/// level; the pacer saw no slot-rule violation (each member's DIR setup
/// and hold) and lost nothing.
#[test]
fn four_z_group_dma() {
    let cfg = four_z_dma("mg-4z-dma");
    let (m, sim) = bring_up(&cfg, &dma(true));
    let g = z_group(&m);
    assert!(g.joined);
    assert_eq!(g.members.len(), 4);
    let (split, joined) = limits(&m);
    println!("dma: split {split} joined {joined}");
    assert!(split <= joined && split > 0);
    m.home(&[]).unwrap();
    mirror_holds(&m, &sim, "homed");
    level(&m, &sim, "homed");
    for z in [10.0, 3.3, 25.0] {
        m.move_to([Some(120.0), Some(130.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
        level(&m, &sim, &format!("Z {z}"));
    }
    for layer in 1..=2 {
        m.queue_move(
            [Some(60.0), Some(60.0), Some(0.4 * f64::from(layer))],
            None,
            15.0,
        )
        .unwrap();
        m.queue_move([Some(240.0), Some(240.0), None], None, 200.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    mirror_holds(&m, &sim, "print");
    level(&m, &sim, "print");
    let st = sim.device(0).outputs().dma_stats.unwrap();
    assert_eq!((st.violations, st.ring.lost), (0, 0), "{st:?}");
    m.shutdown().unwrap();
    sim.stop();
}

/// [`mid_print`] (host loss) with the group joined on precise-dma.
#[test]
fn host_loss_mid_print_with_a_joined_dma_group() {
    mid_print_on(MidPrint::HostLoss, dma(true), four_z_dma("mg-mid-dma"));
}

/// [`mid_print`] (device reset) with the group joined on precise-dma.
#[test]
fn device_reset_mid_print_with_a_joined_dma_group() {
    mid_print_on(MidPrint::Reset, dma(true), four_z_dma("mg-reset-dma"));
}

/// What ends session 1 in the middle of a print.
#[derive(Debug, Clone, Copy, PartialEq)]
enum MidPrint {
    /// The host goes away (links cut); the device keeps its grouping and
    /// positions, and after its host-loss timeout releases the drivers.
    HostLoss,
    /// The main device resets: it boots split, at position 0.
    Reset,
}

/// Session 1 prints joined and ends `how`; session 2 (a new host on the
/// same devices) finds the group split (`HostLoss`: bring-up splits it;
/// `Reset`: it boots split, no split sent), `enable` joins, and homing,
/// Z moves and a print keep every member where the host says (positions
/// counted from session 2's start: a reset device starts at 0) and the bed
/// level.
fn mid_print(how: MidPrint, so: SimOptions) {
    mid_print_on(how, so, trident(&format!("mg-mid-{how:?}"), |t| t));
}

/// [`mid_print`] on `cfg`.
fn mid_print_on(how: MidPrint, so: SimOptions, cfg: PrinterConfig) {
    use kiseki_machine::sim::Reattach;
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut ports: Vec<Reattach> = links
        .into_iter()
        .map(|l| Reattach::new(l).unwrap())
        .collect();
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (zs, _) = z_members(&m);
    for layer in 1..=3 {
        m.queue_move(
            [Some(60.0), Some(60.0), Some(0.3 * f64::from(layer))],
            None,
            15.0,
        )
        .unwrap();
        m.queue_move([Some(240.0), Some(240.0), None], None, 150.0)
            .unwrap();
    }
    let clk = sim.clock().clone();
    let at = sim.motor_steps();
    clk.sleep(Duration::from_millis(600));
    assert_ne!(sim.motor_steps(), at, "printing");
    match how {
        MidPrint::HostLoss => {
            for p in &ports {
                p.sever();
            }
            let _ = clk.spawn_daemon("dead-host-drop", move || drop(m));
            // Past the host-loss timeout: the device stops and releases.
            clk.sleep(Duration::from_secs(7));
            assert!(
                sim.device(0).outputs().enabled.iter().all(|e| !e),
                "host loss released the motors"
            );
        }
        MidPrint::Reset => {
            sim.device(0).reboot();
            let r = m.wait_idle();
            assert!(r.is_err() || faulted(&m), "{r:?} {:?}", m.state());
            for p in &ports {
                p.sever();
            }
            let _ = clk.spawn_daemon("old-host-drop", move || drop(m));
            clk.sleep(Duration::from_millis(200));
        }
    }
    level_of(&zs, &sim, "after session 1");
    let sc = Script::install(&sim, Vec::new());
    let links: Vec<MachineLink> = ports.iter_mut().map(Reattach::link).collect();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    let s = sc.sets();
    match how {
        MidPrint::HostLoss => assert!(s.len() == 1 && !s[0].joined, "{s:?}"),
        MidPrint::Reset => assert!(s.is_empty(), "the device booted split: {s:?}"),
    }
    assert!(!z_group(&m).joined);
    if how == MidPrint::Reset {
        let p = m.position();
        assert!(zs.iter().all(|&i| p.motors[i].usteps == 0), "{p:?}");
    }
    // Host positions against the pins from here on.
    let offset = |m: &Machine| -> Vec<i64> {
        let played = sim.motor_steps();
        let p = m.position();
        p.motors
            .iter()
            .enumerate()
            .map(|(i, q)| played[i] - q.usteps)
            .collect()
    };
    let base = offset(&m);
    m.enable().unwrap();
    assert!(z_group(&m).joined);
    assert!(sc.sets().last().unwrap().joined);
    m.home(&[]).unwrap();
    m.move_to([Some(100.0), Some(200.0), Some(6.0)], 200.0)
        .unwrap();
    m.wait_idle().unwrap();
    clk.sleep(Duration::from_millis(200));
    assert_eq!(offset(&m), base, "Z move");
    m.queue_move([Some(200.0), Some(100.0), Some(4.0)], None, 150.0)
        .unwrap();
    m.wait_idle().unwrap();
    clk.sleep(Duration::from_millis(200));
    assert_eq!(offset(&m), base, "print");
    level_of(&zs, &sim, "session 2");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn host_loss_mid_print_with_a_joined_group() {
    mid_print(MidPrint::HostLoss, ring(true));
}

/// [`mid_print`] with the group on the burst output.
#[test]
fn host_loss_mid_print_with_a_joined_burst_group() {
    mid_print(MidPrint::HostLoss, burst_groups());
}

#[test]
fn device_reset_mid_print_with_a_joined_burst_group() {
    mid_print(MidPrint::Reset, burst_groups());
}

#[test]
fn device_reset_mid_print_with_a_joined_group() {
    mid_print(MidPrint::Reset, ring(true));
}

/// A device without groups (here burst, the Trident's three Z motors an
/// unused group): `get` answers no groups and both limits its
/// `max_steps_per_tick`, a `set` is refused `NoSuchGroup`; the host reads
/// `get` once at bring-up and never sends a `set` through enable, homing,
/// Z tilt and a print, the Z motors streamed one by one.
#[test]
fn device_without_groups_gets_no_group_request() {
    let cfg = trident("mg-plain", |t| t);
    let so = SimOptions {
        bed_tilt: [0.0, 0.004, -0.003],
        ..sim_opts([150.0, 150.0, 50.0])
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let sc = Script::install(&sim, Vec::new());
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    assert!(m.motor_groups().is_empty());
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    m.queue_move([Some(80.0), Some(90.0), Some(2.0)], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    assert_eq!(sc.gets(), 1, "one `get` at bring-up");
    assert!(sc.sets().is_empty(), "{:?}", sc.sets());
    let (zs, zdev) = {
        let p = m.position();
        let zs: Vec<usize> = (0..p.motors.len())
            .filter(|&i| p.motors[i].stepper.starts_with("z-"))
            .collect();
        let d: Vec<u8> = zs.iter().map(|&i| p.motors[i].index).collect();
        (zs, d)
    };
    assert_eq!(zs.len(), 3);
    for d in &zdev {
        assert!(sc.streamed().contains(d), "Z motor {d} streamed on its own");
    }
    let (caps, st, set) = m.with_devices(|devs, _| {
        let caps = devs[0].info.caps.max_steps_per_tick;
        let c = &mut devs[0].client;
        let st = c.request::<MotorGroupGetEp>(&()).unwrap();
        let set = c
            .request::<MotorGroupSetEp>(&MotorGroupSet {
                group: 0,
                joined: true,
                invert: 0,
            })
            .unwrap();
        (caps, st, set)
    });
    assert_eq!(st.groups, [0; 4]);
    assert_eq!((st.joined, st.limit, st.limit_joined), (0, caps, caps));
    assert_eq!(set, Err(MotorGroupError::NoSuchGroup));
    mirror_holds(&m, &sim, "plain");
    m.shutdown().unwrap();
    sim.stop();
}

/// The device halted in the middle of a joined Z homing (a triggered
/// move): the machine faults, the group stays joined (a stop does not
/// split), `recover` reads every member's derived stop position and a
/// re-home and Z moves keep every member's position its played steps.
#[test]
fn halt_during_joined_z_homing() {
    halt_during_joined_z_homing_on(ring(true));
}

/// [`halt_during_joined_z_homing`] with the group on the burst output.
#[test]
fn halt_during_joined_burst_z_homing() {
    halt_during_joined_z_homing_on(burst_groups());
}

fn halt_during_joined_z_homing_on(so: SimOptions) {
    let cfg = trident("mg-halt-home", |t| t);
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(9.0)], 200.0)
        .unwrap();
    let dev = sim.device(0);
    let clk = m.clock();
    let r = std::thread::scope(|s| {
        let h = clk
            .spawn_scoped(s, "halter", || {
                clk.sleep(Duration::from_millis(500));
                dev.halt_device();
            })
            .unwrap();
        let r = m.home(&[kiseki_config::Axis::Z]);
        h.join().unwrap();
        r
    });
    let e = r.unwrap_err();
    println!("{e}");
    assert!(faulted(&m), "{e}");
    assert!(z_group(&m).joined, "a stop leaves the grouping");
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(z_group(&m).joined);
    mirror_holds(&m, &sim, "recovered");
    level(&m, &sim, "recovered");
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(11.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "re-homed");
    level(&m, &sim, "re-homed");
    m.shutdown().unwrap();
    sim.stop();
}

/// A joined device locked out when the old host died: bring-up fails (the
/// lock-out stays latched; a split would be refused `Faulted`), nothing is
/// energised by the new host.
#[test]
fn bring_up_fails_on_a_locked_out_joined_device() {
    let cfg = trident("mg-restart-locked", |t| t);
    let (sim, sc, m) = restart(&cfg, &cfg, &cfg, false, |sim| {
        let f = kiseki_proto::Fault {
            code: kiseki_proto::FaultCode::StepRingOverflow,
            severity: kiseki_proto::Severity::Shutdown,
            detail: 4,
            ..late_fault()
        };
        sim.device(0).inject_fault(f, true);
        sim.clock().sleep(Duration::from_millis(20));
    });
    let e = m.err().unwrap();
    println!("{e}");
    assert!(matches!(e, MachineError::LockedOut { .. }), "{e:?}");
    assert!(sc.sets().is_empty(), "{:?}", sc.sets());
    assert!(
        sim.device(0).outputs().enabled.iter().all(|e| !e),
        "the lock-out released every motor"
    );
    sim.stop();
}

/// Device 0's grouping, and each of its motors' device position (machine
/// motor order, `None` for another device's motor), read directly.
fn device_state(m: &Machine) -> (u8, Vec<Option<i128>>) {
    let p = m.position();
    m.with_devices(|d, _| {
        let joined = d[0].client.request::<MotorGroupGetEp>(&()).unwrap().joined;
        let pos = p
            .motors
            .iter()
            .map(|q| {
                (q.device == "main").then(|| {
                    d[0].client
                        .request::<kiseki_proto::Position>(&kiseki_proto::GetPosition {
                            motor: q.index,
                        })
                        .unwrap()
                        .map(|p| p.position)
                        .unwrap()
                })
            })
            .collect();
        (joined, pos)
    })
}

/// Every main-device motor's host position (whole microsteps) is the
/// device's.
fn host_is_device(m: &Machine, what: &str) {
    let (_, pos) = device_state(m);
    for (q, d) in m.position().motors.iter().zip(pos) {
        if let Some(d) = d {
            let d = (d >> 55) as i64;
            assert_eq!(
                q.usteps, d,
                "{what}: {} host {} device {d}",
                q.stepper, q.usteps
            );
        }
    }
}

/// Device 0's Z group split and joined again behind the host's back, with
/// z-rear inverted relative to the leader: its device `K` and position
/// differ from what the host derives.
fn rejoin_behind_the_hosts_back(m: &Machine) {
    let (_, zdev) = z_members(m);
    m.with_devices(|d, _| {
        let set = |joined, invert| MotorGroupSet {
            group: 0,
            joined,
            invert,
        };
        d[0].client
            .request::<MotorGroupSetEp>(&set(false, 0))
            .unwrap()
            .unwrap();
        d[0].client
            .request::<MotorGroupSetEp>(&set(true, 1 << zdev[1]))
            .unwrap()
            .unwrap();
    });
}

/// `enable`'s join with its reply or request lost (review finding 1 a):
/// a reply lost is read back with `get` and adopted (enable succeeds); a
/// request lost, or the reply and the `get` both lost, leaves the machine
/// Configured with a message naming the group, and the next `enable`
/// re-reads the device's grouping and reaches Ready joined and exact.
#[test]
fn enable_after_a_lost_join_reply() {
    // `get`s: bring-up's, `enable`'s re-read, the one after a lost join.
    let lose_get = || vec![RequestFate::Pass, RequestFate::Pass, RequestFate::Lose];
    for (k, (set, get, first_ok)) in [
        (vec![RequestFate::LoseReply], vec![], true),
        (vec![RequestFate::Lose], vec![], false),
        (vec![RequestFate::LoseReply], lose_get(), false),
    ]
    .into_iter()
    .enumerate()
    {
        let cfg = trident(&format!("mg-enable-lost-{k}"), |t| t);
        let (sim, links) = SimPrinter::spawn(&cfg, &ring(true)).unwrap();
        let sc = Script::install(
            &sim,
            vec![
                (MotorGroupSetEp::REQ_ID, set),
                (MotorGroupGetEp::REQ_ID, get),
            ],
        );
        let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
        let r = m.enable();
        println!("{k}: first enable: {r:?}; state {:?}", m.state());
        assert!(sc.used_up(), "{k}");
        if first_ok {
            r.unwrap();
        } else {
            let t = r.unwrap_err().to_string();
            assert!(
                t.starts_with("enable: motor group `z` on device `main`: join unanswered"),
                "{t}"
            );
            assert_eq!(m.state(), State::Configured);
            m.enable().unwrap();
        }
        assert_eq!(m.state(), State::Ready);
        assert!(z_group(&m).joined);
        assert_ne!(device_state(&m).0, 0);
        host_is_device(&m, "enabled");
        m.home(&[]).unwrap();
        m.move_to([Some(150.0), Some(150.0), Some(13.0)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, "after");
        level(&m, &sim, "after");
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Z tilt's re-join applied but its reply lost, and `get` lost too (review
/// finding 1 b): the machine faults with the device joined and the host
/// not knowing; `recover` re-reads the grouping and gets back to Ready
/// joined, the members where their pins are.
#[test]
fn recover_after_a_lost_join_reply_and_get() {
    let cfg = trident("mg-join-get-lost", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    let sc = Script::install(
        &sim,
        vec![
            (
                MotorGroupSetEp::REQ_ID,
                vec![RequestFate::Pass, RequestFate::LoseReply],
            ),
            (MotorGroupGetEp::REQ_ID, vec![RequestFate::Lose]),
        ],
    );
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
    println!("z tilt: {e}");
    assert!(sc.used_up());
    assert!(faulted(&m));
    assert!(e.to_string().contains("and so is `get`"), "{e}");
    assert_ne!(device_state(&m).0, 0, "the device holds the group joined");
    pins_match(&m, &sim, "faulted");
    assert_eq!(m.recover().unwrap(), State::Ready);
    assert!(z_group(&m).joined);
    host_is_device(&m, "recovered");
    mirror_holds(&m, &sim, "recovered");
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(13.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "after");
    m.shutdown().unwrap();
    sim.stop();
}

/// Z tilt's join refused `Busy` once or a few times (a member's last
/// steps still leaving the step output): the host asks again, a few
/// milliseconds apart, and the round succeeds, `Ready` and joined, every
/// member's pins exact.
#[test]
fn ztilt_join_busy_is_asked_again() {
    for busy in [1, JOIN_BUSY_TRIES - 1] {
        let cfg = trident(&format!("mg-join-busy-{busy}"), |t| t);
        let (m, sim) = bring_up(&cfg, &steep());
        m.home(&[]).unwrap();
        let (zs, _) = z_members(&m);
        let before = skew(&sim, &zs);
        let mut script = vec![RequestFate::Pass];
        script.extend(vec![refuse(MotorGroupError::Busy); busy]);
        let sc = Script::install(&sim, vec![(MotorGroupSetEp::REQ_ID, script)]);
        let t0 = m.clock().now();
        m.z_tilt_adjust(&mut |_| {}).unwrap();
        assert!(sc.used_up());
        let s = sc.sets();
        // The split, the refused joins, the join that passed (and any
        // further rounds' switches, unscripted).
        assert!(s.len() >= 2 + busy, "{s:?}");
        assert!(!s[0].joined && s[1..=busy + 1].iter().all(|x| x.joined));
        assert!(m.clock().elapsed(t0) >= JOIN_BUSY_WAIT * busy as u32);
        assert_eq!(m.state(), State::Ready);
        assert!(z_group(&m).joined);
        mirror_holds(&m, &sim, "join asked again");
        assert_ne!(skew(&sim, &zs), before, "the corrections ran");
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Z tilt's join refused (faults, split), then `recover`'s own join reply
/// lost (review finding 1 c): `recover` reads `get`, finds the group
/// joined and succeeds; with its `get` lost too it fails, and the next
/// `recover` succeeds.
#[test]
fn recover_after_its_own_join_reply_lost() {
    for lose_get in [false, true] {
        let cfg = trident(&format!("mg-recover-lost-{lose_get}"), |t| t);
        let (m, sim) = bring_up(&cfg, &steep());
        m.home(&[]).unwrap();
        // recover: `get` (re-read), the join (reply lost), `get`.
        let gets = if lose_get {
            vec![RequestFate::Pass, RequestFate::Lose]
        } else {
            vec![]
        };
        let sc = Script::install(
            &sim,
            vec![
                (
                    MotorGroupSetEp::REQ_ID,
                    [RequestFate::Pass]
                        .into_iter()
                        .chain(vec![refuse(MotorGroupError::Busy); JOIN_BUSY_TRIES])
                        .chain([RequestFate::LoseReply])
                        .collect(),
                ),
                (MotorGroupGetEp::REQ_ID, gets),
            ],
        );
        let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err();
        println!("z tilt: {e}");
        assert!(faulted(&m));
        let r = m.recover();
        println!("recover 1: {r:?} state {:?}", m.state());
        assert!(sc.used_up());
        if lose_get {
            let t = r.unwrap_err().to_string();
            assert!(t.contains("join unanswered"), "{t}");
            assert!(faulted(&m));
            assert_eq!(m.recover().unwrap(), State::Ready);
        } else {
            assert_eq!(r.unwrap(), State::Ready);
        }
        assert!(z_group(&m).joined);
        host_is_device(&m, "recovered");
        mirror_holds(&m, &sim, "recovered");
        m.home(&[]).unwrap();
        m.move_to([Some(150.0), Some(150.0), Some(13.0)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, "after");
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// A device reset after a Z tilt (followers' `K` not 0), found at the next
/// move (review finding 1 d): `recover`, `configure`, `enable` must not
/// reach Ready with the old `K`: the device booted split at 0, the host
/// re-reads that at `recover` and joins afresh at `enable`; in Ready every
/// member's host position is the device's.
#[test]
fn device_reset_after_ztilt_then_recover_configure_enable() {
    let cfg = trident("mg-reset-ztilt", |t| t);
    let (m, sim) = bring_up(&cfg, &steep());
    m.home(&[]).unwrap();
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(9.3)], 200.0)
        .unwrap();
    m.wait_idle().unwrap();
    let (zs, _) = z_members(&m);
    let p = m.position();
    assert!(
        zs.iter()
            .any(|&i| p.motors[i].usteps != p.motors[zs[0]].usteps),
        "Z tilt left the members apart"
    );
    sim.device(0).reboot();
    m.clock().sleep(Duration::from_millis(500));
    let e = m
        .move_to([Some(150.0), Some(150.0), Some(12.0)], 200.0)
        .unwrap_err();
    println!("move: {e}");
    assert!(faulted(&m));
    let s = m.recover().unwrap();
    println!("recover: {s:?}");
    assert!(!z_group(&m).joined, "the device booted split");
    host_is_device(&m, "recovered");
    if s == State::Connected {
        m.configure().unwrap();
    }
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert!(z_group(&m).joined);
    host_is_device(&m, "enabled");
    assert!(!m.homed()[2], "positions unknown: Z must be homed again");
    m.shutdown().ok();
    sim.stop();
}

/// Every join is followed by a check of every member's device position,
/// also a join the host believed in force (review finding 2, the mutant
/// that skips the check): `enable` again in Ready, with z-rear reported
/// elsewhere by the device from the join on: `enable` refuses (motors
/// released, Configured), Ready is not kept with a wrong follower.
#[test]
fn enable_refuses_when_a_member_stands_elsewhere() {
    let cfg = trident("mg-enable-check", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    let (_, zdev) = z_members(&m);
    let rear = zdev[1];
    // Armed by the join request (after the alignment move).
    let armed = Arc::new(Mutex::new(false));
    let on = armed.clone();
    sim.device(0).hook_requests(Some(Box::new(move |key, body| {
        if key == MotorGroupSetEp::REQ_ID {
            *on.lock().unwrap() = true;
        }
        if key == kiseki_proto::Position::REQ_ID
            && *on.lock().unwrap()
            && kiseki_proto::decode::<kiseki_proto::GetPosition>(body)
                .unwrap()
                .motor
                == rear
        {
            let r: kiseki_proto::PositionResult = Ok(kiseki_proto::PositionReport {
                motor: rear,
                tick: 0,
                stream_ticks: 0,
                last_completed_seq: None,
                position: 1234 << 55,
                moving: false,
                enabled: true,
            });
            return RequestFate::answer(&r);
        }
        RequestFate::Pass
    })));
    let e = m.enable().unwrap_err().to_string();
    sim.device(0).hook_requests(None);
    println!("{e}");
    assert!(
        e.contains("stepper `z-rear` stands at") && e.contains("after the join"),
        "{e}"
    );
    assert_eq!(m.state(), State::Configured);
    m.enable().unwrap();
    assert!(z_group(&m).joined);
    host_is_device(&m, "enabled again");
    m.shutdown().ok();
    sim.stop();
}

/// Followers are checked at every move start (review finding 2): with a
/// follower's device position not the host's (the group re-joined behind
/// the host's back), a joined Z move faults at its start, before any
/// stream, naming the follower.
#[test]
fn move_start_checks_followers() {
    let cfg = trident("mg-follower-check", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(12.0)], 200.0)
        .unwrap();
    rejoin_behind_the_hosts_back(&m);
    let sc = Script::install(&sim, Vec::new());
    let e = m
        .move_to([Some(150.0), Some(150.0), Some(14.0)], 200.0)
        .unwrap_err()
        .to_string();
    println!("{e}");
    assert!(faulted(&m));
    assert!(
        e.contains("z-rear") && e.contains("differs from the host"),
        "{e}"
    );
    assert!(sc.streamed().is_empty(), "{:?}", sc.streamed());
    m.shutdown().ok();
    sim.stop();
}

/// The same for a triggered move (Z homing): the follower is checked
/// before anything is streamed.
#[test]
fn triggered_move_start_checks_followers() {
    let cfg = trident("mg-follower-check-trig", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    m.home(&[]).unwrap();
    m.move_to([Some(150.0), Some(150.0), Some(12.0)], 200.0)
        .unwrap();
    rejoin_behind_the_hosts_back(&m);
    let (_, zdev) = z_members(&m);
    let sc = Script::install(&sim, Vec::new());
    let e = m.home(&[kiseki_config::Axis::Z]).unwrap_err().to_string();
    println!("{e}");
    assert!(faulted(&m));
    assert!(
        e.contains("z-rear") && e.contains("differs from the host"),
        "{e}"
    );
    // X and Y may have moved to the homing point; no Z member streamed.
    let s = sc.streamed();
    assert!(s.iter().all(|k| !zdev.contains(k)), "{s:?}");
    m.shutdown().ok();
    sim.stop();
}

/// The role lists the members out of motor order and the leader (lowest
/// motor index, z-front-left = M3) is inverted with mixed members (review
/// finding 3): the host's leader, join mask, homing, moves and Z tilt.
#[test]
fn leader_is_the_lowest_motor_whatever_the_role_order() {
    let role = "z \"z-front-left\" \"z-rear\" \"z-front-right\"\n";
    let cfg = trident("mg-lead-order", |t| {
        assert!(t.contains(role));
        let mut t = t.replace(role, "z \"z-rear\" \"z-front-right\" \"z-front-left\"\n");
        for n in ["z-front-left", "z-front-right"] {
            let head = format!("stepper \"{n}\" motor=");
            let at = t.find(&head).unwrap();
            let end = at + t[at..].find("invert-direction #false").unwrap();
            t.replace_range(
                end..end + "invert-direction #false".len(),
                "invert-direction #true",
            );
        }
        t
    });
    let (sim, links) = SimPrinter::spawn(&cfg, &ring(true)).unwrap();
    let sc = Script::install(&sim, Vec::new());
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let g = z_group(&m);
    assert_eq!(g.members, ["z-front-left", "z-rear", "z-front-right"]);
    let join = sc.sets().into_iter().rfind(|s| s.joined).unwrap();
    // z-rear (M4) is the only member whose direction differs from the
    // leader's.
    let rear = m
        .position()
        .motors
        .iter()
        .find(|q| q.stepper == "z-rear")
        .unwrap()
        .index;
    assert_eq!(join.invert, 1 << rear);
    m.home(&[]).unwrap();
    level(&m, &sim, "homed");
    mirror_holds(&m, &sim, "homed");
    m.move_to([Some(150.0), Some(150.0), Some(19.0)], 200.0)
        .unwrap();
    mirror_holds(&m, &sim, "Z move");
    level(&m, &sim, "Z move");
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    mirror_holds(&m, &sim, "Z tilt");
    m.shutdown().unwrap();
    sim.stop();
}

/// Two print-queue runs in a row with Z moved in each (a pause between
/// layers): the second run's start check compares every motor, followers
/// included, with the device (review finding 4: followers synced after a
/// run).
#[test]
fn two_queue_runs_with_z() {
    let cfg = trident("mg-two-runs", |t| t);
    let (m, sim) = bring_up(&cfg, &ring(true));
    m.home(&[]).unwrap();
    for layer in 1..=3 {
        m.queue_move(
            [Some(60.0), Some(60.0), Some(0.3 * f64::from(layer))],
            None,
            15.0,
        )
        .unwrap();
        m.queue_move([Some(200.0), Some(180.0), None], None, 150.0)
            .unwrap();
        m.wait_idle().unwrap();
        assert_eq!(m.state(), State::Ready, "layer {layer}");
    }
    mirror_holds(&m, &sim, "after");
    m.shutdown().unwrap();
    sim.stop();
}

/// The Sovol SV08's boards (`configs/sim/sovol-sv08-burst-groups.kdl`):
/// the STM32F103 main board on burst at its 10 kHz motion tick with the
/// four Z motors as one group (Z3 inverted relative to the leader Z1; the
/// simulator checks each member's net steps, not pins or ports), the
/// firmware's limit table (2 split, 8 joined,
/// ESTIMATES). Homing (Z on the main board's probe input, a triggered stop
/// of the joined leader), Z moves, `Z_TILT_ADJUST` on a tilted bed (each
/// correction split, the members moving apart, capped at the split limit;
/// joined after) and a print (belt samples above the split limit, at most
/// the joined one): every motor's host position is the steps its pins
/// played, the members move together while joined, no fault.
#[test]
fn sv08_burst_group_homes_tilts_and_prints() {
    let t =
        std::fs::read_to_string(root().join("configs/sim/sovol-sv08-burst-groups.kdl")).unwrap();
    // Belts faster than the split limit allows: only the joined limit
    // (8 per tick) runs them.
    let t = t.replacen("    max-velocity 240\n", "    max-velocity 300\n", 1);
    assert!(t.contains("max-velocity 300"));
    let cfg = config_text("mg-sv08", &t);
    let so = SimOptions {
        motor_groups: true,
        record_steps: true,
        bed_tilt: [0.0, 0.003, -0.002],
        ..sim_opts([175.0, 175.0, 40.0])
    };
    let (m, sim) = bring_up(&cfg, &so);
    let g = z_group(&m);
    assert!(g.joined);
    assert_eq!(g.members, ["z1", "z2", "z3", "z4"]);
    assert_eq!(limits(&m), (2, 8));
    m.home(&[]).unwrap();
    mirror_holds(&m, &sim, "homed");
    level(&m, &sim, "homed");
    let (zs, _) = z_members(&m);
    // Z3 turns the other way: its played steps count against the leader's.
    let skew = |sim: &SimPrinter, zs: &[usize]| -> Vec<i64> {
        let s = sim.motor_steps();
        let sign = |i: usize| {
            if m.position().motors[i].stepper == "z3" {
                -1
            } else {
                1
            }
        };
        zs.iter().map(|&i| sign(i) * s[i] - s[zs[0]]).collect()
    };
    for z in [10.0, 3.3, 25.0] {
        m.move_to([Some(120.0), Some(130.0), Some(z)], 200.0)
            .unwrap();
        mirror_holds(&m, &sim, &format!("Z {z}"));
        level(&m, &sim, &format!("Z {z}"));
    }
    // Z tilt: the corrections move the members apart (split), capped at
    // the split limit.
    let before = skew(&sim, &zs);
    let from = sim.device(0).outputs().step_log.len();
    let r = m.z_tilt_adjust(&mut |_| {}).unwrap();
    println!("{r:?}");
    assert!(r.total.iter().any(|(_, d)| *d != 0.0), "no correction ran");
    assert!(z_group(&m).joined);
    let tilted = skew(&sim, &zs);
    assert_ne!(tilted, before, "the members moved apart");
    let peak = burst_peak(&sim, from);
    let dev = |i: usize| usize::from(m.position().motors[i].index);
    for &i in &zs[1..] {
        assert!(
            peak[dev(i)] > 0,
            "follower {i} did not step split: {peak:?}"
        );
        assert!(
            peak[dev(i)] <= 2,
            "follower sample above the split limit: {peak:?}"
        );
    }
    mirror_holds(&m, &sim, "Z tilt");
    // A print joined: belt samples above the split limit, the members
    // together.
    let from = sim.device(0).outputs().step_log.len();
    for layer in 1..=3 {
        m.queue_move(
            [Some(60.0), Some(60.0), Some(0.3 * f64::from(layer))],
            None,
            15.0,
        )
        .unwrap();
        m.queue_move([Some(290.0), Some(290.0), None], None, 300.0)
            .unwrap();
        m.queue_move([Some(290.0), Some(60.0), None], None, 300.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    mirror_holds(&m, &sim, "print");
    assert_eq!(skew(&sim, &zs), tilted, "joined: the members together");
    let peak = burst_peak(&sim, from);
    let belts = peak[0].max(peak[1]);
    assert!(belts > 2 && belts <= 8, "{peak:?}");
    m.shutdown().unwrap();
    sim.stop();
}

/// The largest sample per device motor handed to the burst output since
/// log entry `from` (a joined group's under its leader).
fn burst_peak(sim: &SimPrinter, from: usize) -> Vec<i32> {
    let o = sim.device(0).outputs();
    let mut peak = vec![0; o.steps.len()];
    for &(_, motor, steps) in &o.step_log[from.min(o.step_log.len())..] {
        let p = &mut peak[usize::from(motor)];
        *p = (*p).max(steps.abs());
    }
    peak
}
