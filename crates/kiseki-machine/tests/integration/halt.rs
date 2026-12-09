// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `Machine::halt` is never starved: the halt-pending marker, the urgent
//! machine lock, every place that clears the abort flag, the recover gate,
//! `try_status` and the enable abort (docs/host-architecture.md "Halt and
//! exit paths"). Virtual time, the simulated Ender 3.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;

use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::sync::Arc;
use std::time::Duration;

/// The simulator target for a halt (request to return), virtual time.
const TARGET: Duration = Duration::from_millis(100);

fn ender() -> (Arc<Machine>, SimPrinter) {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([100.0, 100.0, 10.0]));
    (Arc::new(m), sim)
}

fn faulted_reason(m: &Machine) -> String {
    match m.state() {
        State::Faulted(r) => r,
        s => panic!("not faulted: {s:?}"),
    }
}

/// Regression for the review's blocker: a halt requested at the end of one
/// operation of a back-to-back series is not overtaken by the next ones
/// (`Lock` is not fair, and `begin_op` used to clear the abort flag). The
/// instants are swept densely across the boundary of two `home X`.
#[test]
fn halt_is_not_starved_by_back_to_back_operations() {
    let (m, sim) = ender();
    let clk = m.clock().clone();
    m.home(&[Axis::X]).unwrap();
    let t0 = clk.now();
    m.home(&[Axis::X]).unwrap();
    // One homing of X from a homed X.
    let one = clk.elapsed(t0);
    let mut worst = Duration::ZERO;
    // From 3 ms before to 2 ms after the end of the first homing, 250 us.
    for k in 0..20u64 {
        let at = one - Duration::from_millis(3) + Duration::from_micros(250 * k);
        let (m2, c2) = (m.clone(), clk.clone());
        let ops = clk
            .spawn("ops", move || {
                (0..4)
                    .map(|_| (c2.now(), m2.home(&[Axis::X]).is_ok()))
                    .collect::<Vec<_>>()
            })
            .unwrap();
        clk.sleep(at);
        let t = clk.now();
        m.halt("test stop");
        let took = clk.elapsed(t);
        worst = worst.max(took);
        let steps = sim.motor_steps();
        let done = ops.join().unwrap();
        assert!(took <= TARGET, "at {at:?}: halt took {took:?}");
        // No operation begun after the request succeeded; at most the
        // first two (the one ending, the one starting) began before it.
        assert!(
            done.iter().all(|(start, ok)| !ok || *start < t),
            "at {at:?}: {done:?}"
        );
        assert!(done[2..].iter().all(|(_, ok)| !ok), "at {at:?}: {done:?}");
        clk.sleep(Duration::from_millis(200));
        assert_eq!(sim.motor_steps(), steps, "at {at:?}: moved after the halt");
        assert_eq!(faulted_reason(&m), "test stop", "at {at:?}");
        assert_eq!(m.halt_pending(), None);
        m.recover().unwrap();
        m.enable().unwrap();
        m.home(&[Axis::X]).unwrap();
    }
    println!("worst halt across the boundary: {worst:?}");
}

/// While a halt is pending, no operation starts: each is refused before
/// it moves, and the machine faults at once with the halt's reason.
#[test]
fn a_pending_halt_refuses_every_operation_kind() {
    let (m, sim) = ender();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    type Op = Box<dyn Fn(&Machine) -> Result<(), MachineError>>;
    let ops: Vec<(&str, Op)> = vec![
        ("home", Box::new(|m| m.home(&[Axis::X]).map(|_| ()))),
        (
            "move",
            Box::new(|m| m.move_to([Some(50.0), None, None], 50.0).map(|_| ())),
        ),
        ("enable", Box::new(|m| m.enable())),
        (
            "probe",
            Box::new(|m| m.probe_point(100.0, 100.0).map(|_| ())),
        ),
        (
            "mesh",
            Box::new(|m| m.bed_mesh_calibrate(&mut |_| {}).map(|_| ())),
        ),
    ];
    for (name, op) in ops {
        let steps = sim.motor_steps();
        let enabled = sim.device(0).outputs().enabled.to_vec();
        {
            let _h = m.hold_halt_pending("pending stop");
            assert_eq!(m.halt_pending().as_deref(), Some("pending stop"));
            let r = op(&m);
            assert!(r.is_err(), "{name}: ran with a halt pending");
            assert_eq!(faulted_reason(&m), "pending stop", "{name}");
        }
        assert_eq!(m.halt_pending(), None);
        m.clock().sleep(Duration::from_millis(100));
        assert_eq!(sim.motor_steps(), steps, "{name}: moved");
        assert_eq!(sim.device(0).outputs().enabled.to_vec(), enabled, "{name}");
        // Recover is refused while a halt is pending, too.
        {
            let _h = m.hold_halt_pending("pending stop");
            assert!(
                m.recover().is_err(),
                "{name}: recovered with a halt pending"
            );
        }
        m.recover().unwrap();
        m.enable().unwrap();
    }
}

/// Every clear of the abort flag keeps it raised while a halt is pending:
/// a heat wait (which clears the flag when it starts) ends at once.
#[test]
fn a_pending_halt_keeps_the_abort_flag_raised() {
    let (m, sim) = ender();
    m.set_temperature("hotend", 60.0).unwrap();
    let t = m.clock().now();
    let r = {
        let _h = m.hold_halt_pending("pending stop");
        m.wait_temperature("hotend", TempWait::for_heater(false))
    };
    assert!(
        matches!(&r, Err(MachineError::Thermal(e)) if e.contains("aborted")),
        "{r:?}"
    );
    assert!(m.clock().elapsed(t) <= Duration::from_millis(150));
    m.clock().sleep(Duration::from_millis(300));
    let th = sim.device(0).thermal();
    assert!(th.lock().unwrap().heater_on.iter().all(|on| !on));
}

/// A halt during an operation ends it with the halt's own reason (not a
/// bare "aborted").
#[test]
fn a_halt_during_homing_faults_with_its_reason() {
    let (m, _sim) = ender();
    let m2 = m.clone();
    let clk = m.clock().clone();
    let j = clk.spawn("home", move || m2.home(&[Axis::X])).unwrap();
    clk.sleep(Duration::from_millis(300));
    let t = clk.now();
    m.halt("stop button");
    assert!(clk.elapsed(t) <= TARGET);
    assert!(j.join().unwrap().is_err());
    assert_eq!(faulted_reason(&m), "stop button");
}

/// A halt at any instant of a recover: answered within the target (the
/// recover checks for it between its device requests and before its
/// alignment move), no step, the machine Faulted.
#[test]
fn a_halt_during_recover_is_prompt() {
    let (m, sim) = ender();
    let clk = m.clock().clone();
    m.halt("first");
    let t0 = clk.now();
    m.recover().unwrap();
    let total = clk.elapsed(t0);
    m.halt("again");
    // 24 instants across the recover, denser in its first 25 ms.
    let mut ats: Vec<Duration> = (0..12).map(|k| Duration::from_micros(2_000 * k)).collect();
    ats.extend((0..12).map(|k| total * k / 12 + Duration::from_micros(500)));
    for at in ats {
        let steps = sim.motor_steps();
        let m2 = m.clone();
        let j = clk.spawn("recover", move || m2.recover()).unwrap();
        clk.sleep(at);
        let t = clk.now();
        m.halt("stop");
        let took = clk.elapsed(t);
        let _ = j.join().unwrap();
        assert!(took <= Duration::from_millis(30), "at {at:?}: {took:?}");
        assert!(matches!(m.state(), State::Faulted(_)), "at {at:?}");
        clk.sleep(Duration::from_millis(100));
        assert_eq!(sim.motor_steps(), steps, "at {at:?}: stepped");
        m.recover().unwrap();
        m.halt("again");
    }
}

/// The recover gate: asked by every recover of a faulted machine; while it
/// answers false nothing is cleared.
#[test]
fn the_recover_gate_refuses_and_allows() {
    let (m, _sim) = ender();
    m.halt("latched");
    let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let o = open.clone();
    m.set_recover_gate(Some(Arc::new(move || {
        o.load(std::sync::atomic::Ordering::SeqCst)
    })));
    assert!(matches!(m.recover(), Err(MachineError::RecoverRefused)));
    assert_eq!(faulted_reason(&m), "latched");
    open.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(m.recover().unwrap(), State::Ready);
    m.set_recover_gate(None);
    m.halt("again");
    assert_eq!(m.recover().unwrap(), State::Ready);
}

/// `try_status` never waits: `None` while an operation holds the machine.
#[test]
fn try_status_does_not_wait_for_the_lock() {
    let (m, _sim) = ender();
    assert!(m.try_status().is_some());
    let m2 = m.clone();
    let clk = m.clock().clone();
    let c2 = clk.clone();
    let j = clk
        .spawn("holder", move || {
            m2.with_devices(|_, _| c2.sleep(Duration::from_millis(50)));
        })
        .unwrap();
    clk.sleep(Duration::from_millis(10));
    let t = clk.now();
    assert!(m.try_status().is_none());
    assert_eq!(clk.elapsed(t), Duration::ZERO);
    j.join().unwrap();
    let (st, _fans) = m.try_status().unwrap();
    assert_eq!(st.state, State::Ready);
}

/// A halt (or abort) during the enable settle wait ends it within one
/// 20 ms step and faults the machine: intended for every front end (the
/// CLI's Ctrl-C included), so a stop never sits out the settle time.
#[test]
fn a_halt_ends_the_enable_settle_wait() {
    let (m, _sim) = ender();
    m.disable().unwrap();
    let clk = m.clock().clone();
    let m2 = m.clone();
    let j = clk.spawn("enable", move || m2.enable()).unwrap();
    clk.sleep(Duration::from_millis(50));
    let t = clk.now();
    m.halt("stop");
    assert!(
        clk.elapsed(t) <= Duration::from_millis(25),
        "{:?}",
        clk.elapsed(t)
    );
    assert!(j.join().unwrap().is_err());
    assert_eq!(faulted_reason(&m), "stop");
    // A plain abort (a signal handler's) does the same.
    m.recover().unwrap();
    m.disable().unwrap();
    let m2 = m.clone();
    let j = clk.spawn("enable", move || m2.enable()).unwrap();
    clk.sleep(Duration::from_millis(50));
    m.abort();
    assert!(j.join().unwrap().is_err());
    assert_eq!(faulted_reason(&m), "aborted");
}

/// Review delta 2, finding 2: the marker is lowered by a guard, so code
/// that unwinds while it is raised (a panic under the halt's lock) cannot
/// leave every later operation refused. `Machine::halt` holds the same
/// guard across its lock; this drives the guard through an unwind.
#[test]
fn the_halt_marker_is_lowered_when_its_holder_unwinds() {
    let (m, _sim) = ender();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _h = m.hold_halt_pending("unwinding stop");
        assert!(m.halt_pending().is_some());
        panic!("injected panic while the marker is raised");
    }));
    assert!(r.is_err());
    assert_eq!(m.halt_pending(), None);
    // Normal operation goes on: a home is not refused by a stale marker.
    m.home(&[Axis::X]).unwrap();
    // And a real halt lowers it too.
    m.halt("after the unwind");
    assert_eq!(m.halt_pending(), None);
    assert_eq!(faulted_reason(&m), "after the unwind");
}

/// Review delta 2, finding 3: count and reason change together, so a
/// pending halt is always reported with a real reason, even while other
/// halts are raised and lowered around it. Plain threads: the gate does
/// not touch the clock.
#[test]
#[allow(clippy::disallowed_methods)] // real threads racing a lock-free marker; no clock involved
fn concurrent_halts_always_report_a_real_reason() {
    let (m, _sim) = ender();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let racers: Vec<_> = ["stop A", "stop B"]
        .into_iter()
        .map(|why| {
            let (m, stop) = (m.clone(), stop.clone());
            std::thread::spawn(move || {
                for _ in 0..20_000 {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    let _h = m.hold_halt_pending(why);
                }
            })
        })
        .collect();
    let mut seen = 0;
    for _ in 0..200_000 {
        if let Some(r) = m.halt_pending() {
            seen += 1;
            assert!(r == "stop A" || r == "stop B", "reported {r:?}");
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for t in racers {
        t.join().unwrap();
    }
    assert_eq!(m.halt_pending(), None);
    let _ = seen;
}
