// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-side heater and queue safety on the simulated Ender 3, in virtual
//! time (`docs/thermal.md`, "Host thread health" and "Cold extrusion"):
//! panics in host threads, the no-progress watchdog, the commit-time
//! cold-extrusion stop, abort during M109, a heater disarmed while heating,
//! and no stale queued item after recover.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{ExtrusionGuard, Machine, MachineError, MachineOptions, State};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn config() -> PrinterConfig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn up_with(seed: u64, opts: MachineOptions) -> (Arc<Machine>, SimPrinter) {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([150.0, 150.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, opts).unwrap();
    m.enable().unwrap();
    (Arc::new(m), sim)
}

fn up(seed: u64) -> (Arc<Machine>, SimPrinter) {
    up_with(seed, MachineOptions::default())
}

fn lines(m: &Machine, it: &mut Interpreter, ls: &[&str]) {
    for (i, l) in ls.iter().enumerate() {
        it.run_line(m, l, i + 1).unwrap();
    }
}

fn end(m: Arc<Machine>, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn targets(m: &Machine) -> Vec<f64> {
    m.temperatures().iter().map(|h| h.target).collect()
}

fn hotend_on(sim: &SimPrinter) -> bool {
    let cfg = config();
    let h = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    sim.device(h.output.device)
        .thermal()
        .lock()
        .unwrap()
        .heater_on[usize::from(h.output.index)]
}

/// The hotend's output never on during `secs`.
fn stays_off(m: &Machine, sim: &SimPrinter, secs: u64) {
    for _ in 0..secs * 10 {
        assert!(!hotend_on(sim), "hotend output on");
        m.clock().sleep(Duration::from_millis(100));
    }
}

/// M1: a panic in a print-time action (the motion thread) faults the
/// machine: heaters off, queue dropped, the waiter gets the error; heat
/// stays off.
#[test]
fn motion_thread_panic_faults_and_turns_heaters_off() {
    let (m, sim) = up(11);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "M109 S200"]);
    m.queue_move([Some(50.0), Some(50.0), None], None, 100.0)
        .unwrap();
    m.queue_action(Duration::ZERO, Box::new(|_| panic!("injected bug")))
        .unwrap();
    let t0 = m.clock().now();
    let r = m.wait_idle();
    println!("wait_idle after {:?}: {r:?}", m.clock().elapsed(t0));
    assert!(matches!(r, Err(MachineError::Faulted(ref s)) if s.contains("injected bug")));
    assert!(m.clock().elapsed(t0) < Duration::from_secs(5));
    assert!(matches!(m.state(), State::Faulted(ref s) if s.contains("panicked")));
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    m.clock().sleep(Duration::from_millis(300));
    stays_off(&m, &sim, 20);
    // M109 does not hang either.
    assert!(it.run_line(&m, "M109 S200", 9).is_err());
    end(m, sim);
}

/// M1: a panicking periodic task (the service thread) faults the machine
/// with every heater off.
#[test]
fn service_thread_panic_faults_and_turns_heaters_off() {
    let (m, sim) = up(12);
    m.set_temperature("hotend", 200.0).unwrap();
    m.clock().sleep(Duration::from_secs(20));
    let arm = Arc::new(AtomicBool::new(false));
    let a = arm.clone();
    m.add_periodic(
        Duration::from_millis(50),
        Box::new(move |_| {
            if a.load(Ordering::Relaxed) {
                panic!("periodic bug");
            }
            Ok(())
        }),
    );
    arm.store(true, Ordering::Relaxed);
    m.clock().sleep(Duration::from_millis(200));
    let st = m.state();
    println!("{st}");
    assert!(matches!(st, State::Faulted(ref s) if s.contains("periodic bug")));
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    m.clock().sleep(Duration::from_millis(300));
    stays_off(&m, &sim, 10);
    end(m, sim);
}

/// M1 (c): motion in the window that never starts (a gather wait far
/// beyond any sane setting stands in for an engine bug) trips the host
/// watchdog: a fault, not a silent hang.
#[test]
fn no_progress_watchdog_faults() {
    let mut o = MachineOptions::default();
    o.queue.gather = Duration::from_secs(120);
    let (m, sim) = up_with(13, o);
    let mut it = Interpreter::default();
    // A 3 mm move (G28 ends at the Z homing xy-position X117.5).
    lines(&m, &mut it, &["G28", "G1 X120.5 F3000"]);
    let t0 = m.clock().now();
    // (no M400: a flush would start the run)
    while !matches!(m.state(), State::Faulted(_)) && m.clock().elapsed(t0) < Duration::from_secs(20)
    {
        m.clock().sleep(Duration::from_millis(100));
    }
    let st = m.state();
    assert!(
        matches!(st, State::Faulted(ref s) if s.contains("no motion progress")),
        "{st}"
    );
    let dt = m.clock().elapsed(t0);
    assert!(dt < Duration::from_secs(13), "{dt:?}");
    end(m, sim);
}

/// S1: the target set to 0 during a 120 s extrude-only move: extrusion
/// stops within the guard's bound (1 s pieces + the 250 ms horizon) with a
/// machine fault (user decision 2026-11-27: heaters off, devices halted);
/// after recover, homing and a new move run.
#[test]
fn hotend_target_off_stops_queued_extrusion_cleanly() {
    let (m, sim) = up(14);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    let clk = m.clock().clone();
    let off_at = Arc::new(std::sync::Mutex::new(None));
    let h = {
        let (m, off_at, clk2) = (m.clone(), off_at.clone(), clk.clone());
        clk.spawn("cooler", move || {
            clk2.sleep(Duration::from_secs(5));
            *off_at.lock().unwrap() = Some(clk2.now());
            m.set_temperature("hotend", 0.0).unwrap();
        })
        .unwrap()
    };
    let t0 = clk.now();
    // The pieces are queued as the window takes them (about 2 s ahead):
    // the fault reaches the queueing call or the wait after it.
    let r = it
        .run_line(&m, "G1 E120 F60", 1)
        .map_err(|e| e.to_string())
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    h.join().unwrap();
    let off = off_at.lock().unwrap().unwrap();
    println!("{r:?} after {:?}", clk.elapsed(t0));
    let msg = r.unwrap_err().to_string();
    assert!(msg.contains("cold extrusion"), "{msg}");
    assert!(msg.contains("min-extrude-temp"), "{msg}");
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    let xs = m.config().extruder().unwrap().steppers[0];
    let e = sim.motor_steps()[xs] as f64 / m.config().steppers[xs].steps_per_mm();
    let ran = off.saturating_duration_since(t0).as_secs_f64();
    println!("extruded {e:.3} mm; target off after {ran:.3} s of the move");
    assert!(e < ran + 1.6, "extruded {e} mm, {ran} s before the stop");
    assert!(e > ran - 1.0, "extruded {e} mm, {ran} s before the stop");
    // Recover, home, and a travel move runs (the run start checks every
    // motor's device position against the host's).
    m.recover().unwrap();
    m.enable().unwrap();
    lines(&m, &mut it, &["G28", "G1 X20 Y20 F6000"]);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    end(m, sim);
}

/// Audit finding 4: the all-off (`TURN_OFF_HEATERS` -> `turn_off_heaters`
/// -> every heater's `clear_target`) stops queued extruding moves at
/// commit time exactly like an `M104 S0`, instead of letting the queue
/// extrude while the nozzle cools below `min-extrude-temp`.
#[test]
fn turn_off_heaters_stops_queued_extrusion_cleanly() {
    let (m, sim) = up(17);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    let clk = m.clock().clone();
    let off_at = Arc::new(std::sync::Mutex::new(None));
    let h = {
        let (m, off_at, clk2) = (m.clone(), off_at.clone(), clk.clone());
        clk.spawn("cooler", move || {
            clk2.sleep(Duration::from_secs(5));
            *off_at.lock().unwrap() = Some(clk2.now());
            m.turn_off_heaters().unwrap();
        })
        .unwrap()
    };
    let t0 = clk.now();
    let r = it
        .run_line(&m, "G1 E120 F60", 1)
        .map_err(|e| e.to_string())
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    h.join().unwrap();
    let off = off_at.lock().unwrap().unwrap();
    let msg = r.unwrap_err().to_string();
    assert!(msg.contains("cold extrusion"), "{msg}");
    assert!(msg.contains("min-extrude-temp"), "{msg}");
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    let xs = m.config().extruder().unwrap().steppers[0];
    let e = sim.motor_steps()[xs] as f64 / m.config().steppers[xs].steps_per_mm();
    let ran = off.saturating_duration_since(t0).as_secs_f64();
    assert!(e < ran + 1.6, "extruded {e} mm, {ran} s before the stop");
    assert!(e > ran - 1.0, "extruded {e} mm, {ran} s before the stop");
    // The heaters the all-off cleared are re-armed by a normal set again.
    m.recover().unwrap();
    m.enable().unwrap();
    m.set_temperature("hotend", 50.0).unwrap();
    lines(&m, &mut it, &["G28", "G1 X20 Y20 F6000"]);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    end(m, sim);
}

/// Extruder motor position, mm.
fn e_mm(m: &Machine, sim: &SimPrinter) -> f64 {
    let xs = m.config().extruder().unwrap().steppers[0];
    sim.motor_steps()[xs] as f64 / m.config().steppers[xs].steps_per_mm()
}

/// `G1 E5` on the still-hot nozzle: refused when queued (K-406), nothing
/// moves, the machine stays Ready.
fn feed_is_refused(m: &Machine, sim: &SimPrinter, it: &mut Interpreter) {
    m.wait_idle().unwrap();
    let t = m.temperatures();
    let hot = t.iter().find(|h| h.name == "hotend").unwrap();
    assert!(hot.temp.unwrap() > 170.0, "{hot:?}");
    let e0 = e_mm(m, sim);
    let msg = it.run_line(m, "G1 E5 F300", 1).unwrap_err().to_string();
    println!("{msg}");
    assert!(msg.contains("extrusion refused"), "{msg}");
    assert!(msg.contains("heater `hotend` target is 0 °C"), "{msg}");
    assert!(msg.contains("M109"), "{msg}");
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(e_mm(m, sim), e0);
    // A retraction on the hot nozzle still runs (end G-code retracts
    // after M104 S0), and a new target lets it extrude again.
    lines(m, it, &["G1 E-1 F300", "M109 S200", "G1 E5 F300"]);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert!(
        (e_mm(m, sim) - e0 - 4.0).abs() < 0.01,
        "{}",
        e_mm(m, sim) - e0
    );
}

/// K-406: after `M104 S0` at rest the target in force when a move runs is
/// already 0, so an extruding move is refused when queued, not faulted at
/// commit.
#[test]
fn m104_s0_at_rest_then_extrude_is_refused() {
    let (m, sim) = up(33);
    let mut it = Interpreter::default();
    lines(
        &m,
        &mut it,
        &["G28", "G1 Z5 F600", "M109 S200", "M83", "M104 S0"],
    );
    feed_is_refused(&m, &sim, &mut it);
    end(m, sim);
}

/// K-406: after a fault and recover (every target cleared), an extruding
/// move on the still-hot nozzle is refused when queued. The `M104` is
/// queued behind a travel and the failing action, so it is still in the
/// queue when the fault drops it (not a matter of timing).
#[test]
fn recover_then_extrude_is_refused() {
    let (m, sim) = up(34);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    lines(&m, &mut it, &["G1 X100 F600"]);
    m.queue_action(Duration::ZERO, Box::new(|_| Err("injected".into())))
        .unwrap();
    lines(&m, &mut it, &["G1 X120 F600", "M104 S200"]);
    assert!(m.wait_idle().is_err());
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    m.recover().unwrap();
    m.enable().unwrap();
    lines(&m, &mut it, &["G28", "G1 Z5 F600"]);
    feed_is_refused(&m, &sim, &mut it);
    end(m, sim);
}

/// K-406: a target queued behind a long travel is dropped by
/// `stop_motion`; it no longer counts as pending, so the feed is refused.
#[test]
fn stop_motion_drops_the_queued_target() {
    let (m, sim) = up(37);
    let mut it = Interpreter::default();
    lines(
        &m,
        &mut it,
        &["G28", "G1 Z5 F600", "M109 S200", "M83", "M104 S0", "M400"],
    );
    lines(&m, &mut it, &["G1 X100 F600", "M104 S200"]);
    m.stop_motion("test").unwrap();
    feed_is_refused(&m, &sim, &mut it);
    end(m, sim);
}

/// K-406: a target queued before `TURN_OFF_HEATERS` is a no-op when it
/// comes due and does not count as pending: the feed is refused when
/// queued, not accepted and faulted at commit.
#[test]
fn target_queued_before_all_off_does_not_defer_the_feed() {
    let (m, sim) = up(38);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    lines(&m, &mut it, &["G1 X100 F600", "M104 S210"]);
    m.turn_off_heaters().unwrap();
    // No wait before the line: the stale target is still in the queue.
    let msg = it.run_line(&m, "G1 E5 F300", 1).unwrap_err().to_string();
    assert!(msg.contains("extrusion refused"), "{msg}");
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    end(m, sim);
}

/// K-406: a queued `M104 S0` ahead of an extruding move leaves that move
/// to the commit-time guard (the target is still hot when it is queued):
/// the queue stops there with a fault, exactly as before.
#[test]
fn queued_m104_s0_mid_stream_still_stops_at_commit() {
    let (m, sim) = up(35);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    let e0 = e_mm(&m, &sim);
    // The second move (20 s) outlasts the commit horizon: its pieces
    // still to commit when the M104 S0 is applied stop there.
    let r = ["G1 E3 F300", "M104 S0", "G1 E20 F60"]
        .iter()
        .enumerate()
        .try_for_each(|(i, l)| {
            it.run_line(&m, l, i + 1)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    let msg = r.unwrap_err();
    println!("{msg}");
    assert!(msg.contains("cold extrusion"), "{msg}");
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    let fed = e_mm(&m, &sim) - e0;
    assert!(fed < 3.0 + 1.6, "fed {fed} mm");
    end(m, sim);
}

/// K-406: a queued target ahead of the move that raises it again keeps
/// the move (the queue-time rule only refuses when no queued target of the
/// heater is pending).
#[test]
fn queued_target_ahead_of_the_move_lets_it_extrude() {
    let (m, sim) = up(36);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    m.turn_off_heaters().unwrap();
    let e0 = e_mm(&m, &sim);
    lines(&m, &mut it, &["M104 S200", "G1 E2 F300"]);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert!((e_mm(&m, &sim) - e0 - 2.0).abs() < 0.01);
    end(m, sim);
}

/// Review finding 5 (documented in `docs/thermal.md`, "Cold extrusion"):
/// after an idle `TURN_OFF_HEATERS` with the nozzle still hot, an
/// extruding move is refused as after `M104 S0` (K-406: when queued, no
/// fault); once a hot target is set again (equal, or lower but above the
/// minimum), extrusion runs.
#[test]
fn turn_off_heaters_at_rest_then_extrude_needs_a_new_target() {
    let (m, sim) = up(32);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G1 Z5 F600", "M109 S200", "M83"]);
    m.turn_off_heaters().unwrap();
    feed_is_refused(&m, &sim, &mut it);
    end(m, sim);

    for (first, second) in [(200.0, 200.0), (200.0, 175.0)] {
        let (m, sim) = up(31);
        let mut it = Interpreter::default();
        lines(
            &m,
            &mut it,
            &["G28", "G1 Z5 F600", &format!("M109 S{first}"), "M83"],
        );
        m.turn_off_heaters().unwrap();
        lines(&m, &mut it, &[&format!("M109 S{second}"), "G1 E5 F300"]);
        m.wait_idle().unwrap();
        assert_eq!(m.state(), State::Ready, "{first}->{second}");
        // A target queued as M104 (at print time) before the move.
        m.turn_off_heaters().unwrap();
        let a = format!("M104 S{second}");
        let b = format!("M109 S{second}");
        lines(&m, &mut it, &[&a, "G1 X30 F6000", &b, "G1 E5 F300"]);
        m.wait_idle().unwrap();
        assert_eq!(m.state(), State::Ready, "queued {first}->{second}");
        end(m, sim);
    }
}

struct Flag(Arc<AtomicBool>);

impl ExtrusionGuard for Flag {
    fn may_extrude(&self) -> Result<(), String> {
        if self.0.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err("test guard closed".into())
        }
    }
}

/// S1: the guard closing mid-print at speed: the toolhead decelerates to
/// rest along the path, then the machine faults (user decision 2026-11-27;
/// deceleration first PROPOSED), well before the end of the queued path;
/// after recover and homing printing can go on.
#[test]
fn guard_closing_at_speed_decelerates_to_rest() {
    let (m, sim) = up(15);
    let open = Arc::new(AtomicBool::new(true));
    m.set_extrusion_guard(Arc::new(Flag(open.clone())));
    let mut it = Interpreter::default();
    lines(
        &m,
        &mut it,
        &["G28", "G1 Z1 F600", "M83", "G1 X50 Y50 F6000"],
    );
    let mut prog = String::new();
    for i in 0..30 {
        let x = if i % 2 == 0 { 150 } else { 50 };
        prog.push_str(&format!("G1 X{x} Y{} E2 F6000\n", 50 + i * 2));
    }
    let clk = m.clock().clone();
    let closed_at = Arc::new(std::sync::Mutex::new(None));
    let h = {
        let (open, closed_at, c) = (open.clone(), closed_at.clone(), clk.clone());
        clk.spawn("closer", move || {
            c.sleep(Duration::from_secs(3));
            *closed_at.lock().unwrap() = Some(c.now());
            open.store(false, Ordering::Relaxed);
        })
        .unwrap()
    };
    // The interpreter waits for the queue at the end of its input; here it
    // runs on its own thread while this one samples the toolhead.
    let runner = {
        let m = m.clone();
        clk.spawn("printer", move || {
            let r = it
                .run(&m, prog.as_bytes(), |_| {})
                .map_err(|e| e.to_string());
            (r, it)
        })
        .unwrap()
    };
    let dt = 0.002;
    let mut samples = vec![sim.toolhead()];
    while !matches!(m.state(), State::Faulted(_)) {
        clk.sleep(Duration::from_secs_f64(dt));
        samples.push(sim.toolhead());
    }
    let (r, mut it) = runner.join().unwrap();
    h.join().unwrap();
    // Decelerated to rest along the path before the fault: the last
    // sampled speed while moving is far below the 100 mm/s print speed.
    let speeds: Vec<f64> = samples
        .windows(2)
        .map(|w| ((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])) / dt)
        .collect();
    let last = speeds.iter().rev().find(|v| **v > 1e-6).copied().unwrap();
    let top = speeds.iter().copied().fold(0.0, f64::max);
    println!("top speed {top:.1} mm/s, last moving speed {last:.1} mm/s");
    assert!(top > 80.0, "top {top}");
    assert!(last < 20.0, "halted at {last} mm/s");
    assert!(speeds.last().unwrap().abs() < 1e-9, "moving at the fault");
    let t = closed_at.lock().unwrap().unwrap();
    println!("{r:?} after {:?}", clk.elapsed(t));
    let msg = r.unwrap_err().to_string();
    // The queueing side is about 2 s ahead: the next line is refused at
    // queue time or the commit-time fault reaches the interpreter first;
    // either way the machine faults (commit time) once at rest.
    assert!(
        msg.contains("cold extrusion") || msg.contains("extrusion refused"),
        "{msg}"
    );
    // Stopped well before the end of the queued path (about 30 s of it).
    assert!(m.clock().elapsed(t) < Duration::from_secs(2));
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    let y = sim.toolhead()[1];
    assert!(y < 70.0, "y {y}");
    let steps = sim.motor_steps();
    m.clock().sleep(Duration::from_secs(1));
    assert_eq!(steps, sim.motor_steps(), "still moving");
    open.store(true, Ordering::Relaxed);
    m.recover().unwrap();
    m.enable().unwrap();
    lines(&m, &mut it, &["G28", "G1 Z1 F600", "G1 X100 Y100 E1 F6000"]);
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    end(m, sim);
}

/// S2: abort during M109 ends the wait with every heater off, machine
/// Ready (user decision 2026-11-27: not a fault).
#[test]
fn abort_during_m109_turns_heaters_off() {
    let (m, sim) = up(16);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28"]);
    let clk = m.clock().clone();
    let h = {
        let (m, c) = (m.clone(), clk.clone());
        clk.spawn("aborter", move || {
            c.sleep(Duration::from_secs(10));
            m.abort();
        })
        .unwrap()
    };
    let r = it.run_line(&m, "M109 S200", 2);
    h.join().unwrap();
    println!("{r:?}");
    assert!(r.unwrap_err().to_string().contains("aborted"));
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    m.clock().sleep(Duration::from_millis(300));
    stays_off(&m, &sim, 10);
    end(m, sim);
}

/// S3: the device disarms a heater without a fault (a host disconnect as
/// the device sees it, heater idle) after M104 was queued (and re-armed);
/// when print time applies the target the host faults at the next
/// reports instead of waiting for the "not heating" rule.
#[test]
fn heater_disarmed_under_a_queued_target_faults_at_once() {
    let (m, sim) = up(17);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28", "G4 P3000", "M104 S200"]);
    let dev = config()
        .heaters
        .iter()
        .find(|h| h.name == "hotend")
        .unwrap()
        .output
        .device;
    sim.device(dev).host_disconnect();
    let t = m.clock().now();
    let reason = loop {
        if let State::Faulted(r) = m.state() {
            break r;
        }
        assert!(m.clock().elapsed(t) < Duration::from_secs(10), "no fault");
        m.clock().sleep(Duration::from_millis(10));
    };
    let dt = m.clock().elapsed(t);
    println!("fault after {dt:?}: {reason}");
    assert!(reason.contains("disarmed"), "{reason}");
    // The dwell (3 s) then at most two reports.
    assert!(dt < Duration::from_millis(3700), "{dt:?}");
    assert!(targets(&m).iter().all(|&t| t == 0.0));
    end(m, sim);
}

/// S4: items queued before a fault never run after recover (here the
/// window is still gathering when a periodic task faults the machine and
/// recover follows at once).
#[test]
fn nothing_queued_before_a_fault_runs_after_recover() {
    let mut o = MachineOptions::default();
    o.queue.gather = Duration::from_secs(5);
    let (m, sim) = up_with(18, o);
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["G28"]);
    let fail = Arc::new(AtomicBool::new(false));
    let f = fail.clone();
    m.add_periodic(
        Duration::from_millis(10),
        Box::new(move |_| {
            if f.load(Ordering::Relaxed) {
                Err("injected".into())
            } else {
                Ok(())
            }
        }),
    );
    let steps = sim.motor_steps();
    m.queue_move([Some(15.0), None, None], None, 50.0).unwrap();
    let fired = Arc::new(AtomicBool::new(false));
    let fd = fired.clone();
    m.queue_action(
        Duration::ZERO,
        Box::new(move |_| {
            fd.store(true, Ordering::Relaxed);
            Ok(())
        }),
    )
    .unwrap();
    fail.store(true, Ordering::Relaxed);
    m.clock().sleep(Duration::from_millis(100));
    assert!(matches!(m.state(), State::Faulted(_)));
    fail.store(false, Ordering::Relaxed);
    let st = m.recover().unwrap();
    println!("recovered: {st}");
    m.clock().sleep(Duration::from_secs(10));
    assert!(!fired.load(Ordering::Relaxed), "a stale action fired");
    assert_eq!(steps, sim.motor_steps(), "a stale move ran");
    end(m, sim);
}

/// K-792: M109 and M190 wait as the heater's kind says, not as the
/// command does: the tool heater of kind `other` gets the bed's wait.
#[test]
fn heat_wait_follows_the_heater_kind() {
    let mut cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(31)),
            ..SimOptions::default()
        },
    )
    .unwrap();
    for h in &mut cfg.heaters {
        if h.name == "hotend" {
            h.kind = kiseki_config::HeaterKind::Other;
        }
    }
    let m = Arc::new(Machine::start(cfg, links, MachineOptions::default()).unwrap());
    m.enable().unwrap();
    let mut it = Interpreter::default();
    let (name, w) = it.begin_wait(&m, false, 200.0, false).unwrap().unwrap();
    assert_eq!(name, "hotend");
    assert_eq!(w, kiseki_machine::TempWait::for_heater(true));
    let (name, w) = it.begin_wait(&m, true, 60.0, false).unwrap().unwrap();
    assert_eq!(name, "bed");
    assert_eq!(w, kiseki_machine::TempWait::for_heater(true));
    assert_ne!(w, kiseki_machine::TempWait::for_heater(false));
    lines(&m, &mut it, &["M104 S0", "M140 S0"]);
    end(m, sim);
}

/// A simulated machine on the fixture after `edit` of its config.
fn up_edited(seed: u64, edit: impl FnOnce(&mut PrinterConfig)) -> (Arc<Machine>, SimPrinter) {
    let mut cfg = config();
    edit(&mut cfg);
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Arc::new(Machine::start(cfg, links, MachineOptions::default()).unwrap());
    m.enable().unwrap();
    (m, sim)
}

fn target_of(m: &Machine, name: &str) -> f64 {
    m.temperatures()
        .into_iter()
        .find(|h| h.name == name)
        .unwrap()
        .target
}

/// K-792 (user decision 2026-12-14): M140 addresses the heater of kind
/// `bed` whatever its name; a heater named `bed` of another kind is not
/// the bed.
#[test]
fn m140_addresses_the_heater_of_kind_bed() {
    use kiseki_config::HeaterKind;
    let (m, sim) = up_edited(32, |c| {
        let h = c.heaters.iter_mut().find(|h| h.name == "bed").unwrap();
        h.name = "plate".into();
        assert_eq!(h.kind, HeaterKind::Bed);
    });
    let mut it = Interpreter::default();
    lines(&m, &mut it, &["M140 S60"]);
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "plate"), 60.0);
    assert!(kiseki_gcode::format_temps(&m).contains("B:"));
    lines(&m, &mut it, &["M140 S0"]);
    end(m, sim);

    let (m, sim) = up_edited(33, |c| {
        let h = c.heaters.iter_mut().find(|h| h.name == "bed").unwrap();
        h.kind = HeaterKind::Other;
    });
    let mut it = Interpreter::default();
    let e = it.run_line(&m, "M140 S60", 1).unwrap_err().to_string();
    assert!(
        e.contains("no bed heater in the config (a heater of kind `bed`"),
        "{e}"
    );
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "bed"), 0.0);
    end(m, sim);
}

/// User decision 2026-12-19: M104 addresses the toolhead's heater,
/// whatever its name (here `extruder`); without a toolhead heater it is
/// refused.
#[test]
fn m104_reaches_the_toolheads_heater_by_any_name() {
    let rename = |c: &mut PrinterConfig| {
        let h = c.heaters.iter_mut().find(|h| h.name == "hotend").unwrap();
        h.name = "extruder".into();
        c.toolheads[0].heater = Some("extruder".into());
        for f in &mut c.fans {
            if let Some((n, _)) = f.heater.as_mut() {
                *n = "extruder".into();
            }
        }
    };
    let (m, sim) = up_edited(34, rename);
    assert_eq!(m.tool_heater().as_deref(), Some("extruder"));
    let mut it = Interpreter::default();
    it.run_line(&m, "M104 S200", 1).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(target_of(&m, "extruder"), 200.0);
    end(m, sim);
    let (m, sim) = up_edited(35, |c| {
        rename(c);
        c.toolheads[0].heater = None;
    });
    assert_eq!(m.tool_heater(), None);
    let e = it.run_line(&m, "M104 S200", 1).unwrap_err().to_string();
    assert!(
        e.contains("no tool heater in the config (the toolhead's `heater`)"),
        "{e}"
    );
    end(m, sim);
}

/// The cold-extrusion minimum is checked against the toolhead's heater,
/// whatever its name: with the toolhead's heater `nozzle` cold, a heater
/// named `hotend` (here of kind bed) above the minimum does not allow an
/// extrusion; `nozzle` above it does.
#[test]
fn cold_extrusion_checks_the_toolheads_heater_by_any_name() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text =
        std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replace("heater \"hotend\"", "heater \"nozzle\"")
            .replace(
                "heater \"bed\" output=\"main:HB\" sensor=\"main:THB\" {\n",
                "heater \"hotend\" output=\"main:HB\" sensor=\"main:THB\" {\n    kind \"bed\"\n",
            )
            .replace("min-extrude-temp 170", "min-extrude-temp 60");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gsafety-cold-nozzle");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(cfg.tool_heater(), Some("nozzle"));
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(36)),
            start: Some([150.0, 150.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Arc::new(Machine::start(cfg, links, MachineOptions::default()).unwrap());
    m.enable().unwrap();
    let mut it = Interpreter::default();
    // `hotend` (the bed) at 80, above the minimum; `nozzle` cold.
    lines(&m, &mut it, &["M83", "M190 S80"]);
    let temp = |n: &str| {
        m.temperatures()
            .into_iter()
            .find(|h| h.name == n)
            .unwrap()
            .temp
            .unwrap()
    };
    assert!(temp("hotend") > 60.0 && temp("nozzle") < 60.0);
    let cold = it
        .run_line(&m, "G1 E2 F60", 3)
        .map_err(|e| e.to_string())
        .and_then(|_| m.wait_idle().map_err(|e| e.to_string()));
    let why = cold.unwrap_err();
    assert!(
        why.contains("heater `nozzle`") && why.contains("below `min-extrude-temp` 60"),
        "{why}"
    );
    m.recover().unwrap();
    m.enable().unwrap();
    // `nozzle` above the minimum: the extrusion runs.
    lines(&m, &mut it, &["M83", "M109 S70"]);
    it.run_line(&m, "G1 E2 F60", 3).unwrap();
    m.wait_idle().unwrap();
    let xs = m.config().extruder().unwrap().steppers[0];
    let e = sim.motor_steps()[xs] as f64 / m.config().steppers[xs].steps_per_mm();
    assert!((e - 2.0).abs() < 0.01, "extruded {e} mm");
    lines(&m, &mut it, &["M104 S0", "M140 S0"]);
    end(m, sim);
}
