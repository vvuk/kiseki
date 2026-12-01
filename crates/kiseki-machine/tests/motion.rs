// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Cross-device synchronisation, fault injection and homing outcomes on
//! the simulator.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::*;
use kiseki_sim::InputSource;
use std::time::Duration;

/// CoreXY with motor A on the mainboard and motor B on the toolhead: every
/// X or Y move runs on two devices with different clocks.
const SPLIT: &str = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" sim=#true
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" sim=#true
}
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "x"
    b "y"
    z "z"
}
stepper "x" motor="main:X" {
    rotation-distance 40
    run-current 0.5
}
stepper "y" motor="tool:E" {
    rotation-distance 40
    run-current 0.5
}
stepper "z" motor="main:Z" {
    rotation-distance 8
    run-current 0.5
}
axis "x" {
    position-min 0
    position-max 200
    endstop "main:X-STOP" trigger="high"
    homing { direction "min"; speed 40; second-speed 5; retract 3; }
}
axis "y" {
    position-min 0
    position-max 200
    endstop "main:Y-STOP" trigger="high"
    homing { direction "min"; speed 40; second-speed 5; retract 3; }
}
axis "z" {
    position-min 0
    position-max 100
    max-velocity 10
    max-accel 200
    endstop "main:Z-STOP" trigger="high"
    homing { direction "min"; speed 5; second-speed 1; retract 1; }
}
"#;

#[test]
fn motors_on_two_devices_start_and_end_together() {
    let cfg = config_text("split", SPLIT);
    let mut so = sim_opts([12.0, 10.0, 2.0]);
    so.drift_ppm = vec![90.0, -130.0];
    // Clock skew between devices, not the step limit: the SKR's firmware
    // limit (1 step per tick, PROPOSED) would refuse this test config's
    // 300 mm/s on 160 steps/mm belts.
    so.max_steps_per_tick = Some(25);
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[]).unwrap();
    let mut worst_start = 0.0f64;
    let mut worst_end = 0.0f64;
    for (i, t) in [
        [150.0, 20.0],
        [30.0, 170.0],
        [180.0, 180.0],
        [20.0, 40.0],
        [100.0, 60.0],
    ]
    .iter()
    .enumerate()
    {
        let r = m.move_to([Some(t[0]), Some(t[1]), None], 200.0).unwrap();
        // Motor 0 (A) on device 0, motor 1 (B) on device 1.
        let a = r.motors.iter().find(|x| x.0 == 0).unwrap();
        let b = r.motors.iter().find(|x| x.0 == 1).unwrap();
        assert_eq!((a.1, b.1), (0, 1));
        let ca = sim.device(0).clock();
        let cb = sim.device(1).clock();
        let mt = 500u32; // sim device ticks per motion tick
        let sa = ca.instant_of(a.2);
        let sb = cb.instant_of(b.2);
        let ea = ca.instant_of(a.2.wrapping_add((a.4 as u32).wrapping_mul(mt)));
        let eb = cb.instant_of(b.2.wrapping_add((b.4 as u32).wrapping_mul(mt)));
        let skew = |x: std::time::Instant, y: std::time::Instant| {
            if x > y {
                (x - y).as_secs_f64()
            } else {
                -(y - x).as_secs_f64()
            }
        };
        let (s, e) = (skew(sa, sb), skew(ea, eb));
        // The clock models' stated uncertainty, plus the rounding of each
        // start instant to a whole device tick (exact clock models in
        // virtual time make the rounding visible: ~0.1 us).
        let bound: f64 = r
            .start_uncertainty
            .iter()
            .map(|u| u.1.as_secs_f64())
            .sum::<f64>()
            + 1.0 / ca.true_rate()
            + 1.0 / cb.true_rate();
        // One motion tick of the slower device (phase lengths are whole
        // motion ticks of each device's own clock).
        let tick = f64::from(mt) / ca.true_rate().min(cb.true_rate());
        println!(
            "move {i}: start skew {:+.1} us (bound {:.1} us), end skew {:+.1} us (bound {:.1} us), {} vs {} motion ticks",
            s * 1e6,
            bound * 1e6,
            e * 1e6,
            (bound + 2.0 * tick) * 1e6,
            a.4,
            b.4
        );
        assert!(s.abs() <= bound, "start skew {s} > {bound}");
        assert!(e.abs() <= bound + 2.0 * tick, "end skew {e}");
        worst_start = worst_start.max(s.abs());
        worst_end = worst_end.max(e.abs());
        let p = m.position();
        assert_eq!(
            sim.motor_steps(),
            p.motors.iter().map(|x| x.usteps).collect::<Vec<_>>()
        );
    }
    println!(
        "worst start skew {:.1} us, worst end skew {:.1} us",
        worst_start * 1e6,
        worst_end * 1e6
    );
    drop(m);
    sim.stop();
}

#[test]
fn device_vanishing_mid_move_faults_and_halts_the_others() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([280.0, 280.0, 5.0]));
    m.home(&[]).unwrap();
    let target = [Some(20.0), Some(30.0), Some(40.0)];
    let want = m.motor_targets([20.0, 30.0, 40.0]);
    let t0 = m.clock().now();
    let (r, muted_at) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || m.move_to(target, 30.0))
            .unwrap();
        m.clock().sleep(Duration::from_millis(600));
        let at = m.clock().now();
        sim.device(1).mute(true);
        (h.join().unwrap(), at)
    });
    let failed_after = m.clock().elapsed(muted_at);
    println!(
        "move failed {:?} after the toolhead vanished: {r:?}",
        failed_after
    );
    match r {
        Err(MachineError::Faulted(msg)) => assert!(msg.contains("tool"), "{msg}"),
        r => panic!("{r:?}"),
    }
    assert!(matches!(m.state(), State::Faulted(_)));
    assert_eq!(m.homed(), [false; 3]);
    // Detected by the 500 ms request timeout of a clock sample (taken
    // every 100 ms during the move).
    assert!(
        failed_after >= Duration::from_millis(500),
        "{failed_after:?}"
    );
    assert!(
        failed_after <= Duration::from_millis(605),
        "{failed_after:?}"
    );
    assert!(m.clock().elapsed(t0) < Duration::from_secs(5));
    // The mainboard was halted: its motors stand short of the target.
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(200));
    let b = sim.motor_steps();
    assert_eq!(a, b, "mainboard motors still moving");
    assert_ne!(a, want, "the move ran to the end");
    // Moves are refused while faulted.
    assert!(matches!(
        m.move_to([Some(1.0), None, None], 10.0),
        Err(MachineError::Faulted(_))
    ));
    // Recovery needs the device back.
    assert!(m.recover().is_err());
    sim.device(1).mute(false);
    assert_eq!(m.recover().unwrap(), State::Ready);
    // Re-anchored: the host's motors equal the device's.
    assert_eq!(
        sim.motor_steps(),
        m.position()
            .motors
            .iter()
            .map(|x| x.usteps)
            .collect::<Vec<_>>()
    );
    assert!(matches!(
        m.move_to([Some(1.0), None, None], 10.0),
        Err(MachineError::NotHomed { .. })
    ));
    m.home(&[]).unwrap();
    m.move_to([Some(100.0), Some(100.0), Some(5.0)], 100.0)
        .unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn homing_outcomes() {
    let mut cfg = config("ender3-skr-mini.kdl");
    // Short travel so a missing trigger is found quickly.
    cfg.axes[0].max = 20.0;
    // Physically past the X endstop: already triggered at arm.
    let (m, sim) = bring_up(&cfg, &sim_opts([-1.0, 10.0, 3.0]));
    let r = m.home(&[Axis::X]).unwrap();
    assert!(r[0].approaches[0].backed_off, "{r:?}");
    assert!(!r[0].approaches[1].backed_off);
    assert!((sim.toolhead()[0] - 5.0).abs() < 1e-9);
    // Endstop broken open: not triggered within 1.5 x travel.
    sim.device(0).set_input(0, InputSource::Level(false));
    match m.home(&[Axis::X]) {
        Err(e @ MachineError::Homing { axis: Axis::X, .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("did not trigger within 30.0 mm"));
        }
        r => panic!("{r:?}"),
    }
    assert_eq!(m.state(), State::Ready, "a missed trigger is not a fault");
    assert!(!m.homed()[0]);
    // Endstop stuck closed.
    sim.device(0).set_input(0, InputSource::Level(true));
    match m.home(&[Axis::X]) {
        Err(e @ MachineError::Homing { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("stays triggered"));
        }
        r => panic!("{r:?}"),
    }
    // Z with its xy position needs X and Y.
    let mut cfg2 = config("corexy-4z-ebb36.kdl");
    cfg2.axes[2].homing.as_mut().unwrap().speed = 4.0;
    drop(m);
    sim.stop();
    let (m, sim) = bring_up(&cfg2, &sim_opts([150.0, 150.0, 3.0]));
    match m.home(&[Axis::Z]) {
        Err(e @ MachineError::Homing { axis: Axis::Z, .. }) => {
            assert!(e.to_string().contains("home X and Y first"))
        }
        r => panic!("{r:?}"),
    }
    drop(m);
    sim.stop();
}

/// Physical travel of every Z motor (sign-corrected microsteps): the
/// motors of one gantry must agree exactly.
fn z_steps(cfg: &kiseki_config::PrinterConfig, sim: &kiseki_machine::sim::SimPrinter) -> Vec<i64> {
    cfg.steppers
        .iter()
        .zip(sim.motor_steps())
        .filter(|(s, _)| s.role == kiseki_config::Role::Z)
        .map(|(s, n)| if s.invert { -n } else { n })
        .collect()
}

#[test]
fn four_z_relayed_reference_accuracy() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let mut so = sim_opts([280.0, 280.0, 4.0]);
    // Toolhead CAN path slower than the mainboard's USB, both symmetric.
    so.delay = vec![Duration::from_micros(1000), Duration::from_micros(1500)];
    let (m, sim) = bring_up(&cfg, &so);
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let zspm = spm(&cfg, Axis::Z);
    let mut worst = 0.0f64;
    for k in 0..4 {
        let r = m.home(&[Axis::Z]).unwrap();
        let slow = &r[0].approaches[1];
        // After the final retract host and physics see the same motors:
        // their difference is the reference error.
        let err = m.position().toolhead[2].unwrap() - sim.toolhead()[2];
        let zs = z_steps(&cfg, &sim);
        println!(
            "Z home {k}: reference error {:+.2} um ({:+.2} usteps), stated uncertainty {:.3} um, latency {:.2} ms, overshoot {:.2} um, Z motors {zs:?}",
            err * 1e3,
            err * zspm,
            slow.uncertainty * 1e3,
            slow.stop_latency.unwrap_or(f64::NAN) * 1e3,
            slow.overshoot * 1e3
        );
        assert!(
            slow.stop_latency.unwrap() > 0.002,
            "relayed: about 2.5 ms of injected delay"
        );
        // Under one microstep (the trigger sample quantises to a step)
        // plus the clock error's travel.
        assert!(
            err.abs() * zspm < 1.0 + slow.uncertainty * zspm,
            "error {err}"
        );
        // Two of the four motors are inverted: all four agree physically.
        assert!(zs.iter().all(|z| *z == zs[0]), "{zs:?}");
        worst = worst.max(err.abs());
        m.move_to([None, None, Some(4.0 + k as f64)], 10.0).unwrap();
        let zs = z_steps(&cfg, &sim);
        assert!(zs.iter().all(|z| *z == zs[0]), "after a move: {zs:?}");
    }
    println!("worst Z reference error {:.2} um", worst * 1e3);
    drop(m);
    sim.stop();
}

/// Two Z motors, one inverted, homed on a local endstop: the reference
/// is exact and both motors stand on the same physical microstep.
#[test]
fn mixed_inversion_local_reference_is_exact() {
    // On the Z-STOP switch (a local endstop reference).
    let full = ender_z_switch();
    // The second Z motor takes the extruder's port: drop the extruder.
    let (a, b) = full.split_once("// Extruder: stock").unwrap();
    let b = &b[b.find("axis \"x\" {").unwrap()..];
    let text = format!("{a}{b}")
        .replace("    e \"extruder\"            // the extruder stepper (limits: `extruder` node)\n", "")
        .replace(
            "axis \"x\" {",
            "stepper \"z1\" motor=\"main:E\" {\n    rotation-distance 8\n    microsteps 16\n    run-current 0.58\n}\naxis \"x\" {",
        )
        .replace("    z \"z\"\n", "    z \"z\" \"z1\"\n");
    let cfg = config_text("mixed-z", &text);
    let zspm = spm(&cfg, Axis::Z);
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 3.0]));
    m.home(&[]).unwrap();
    for z in [2.0, 7.3, 0.4, 11.0] {
        let err = m.position().toolhead[2].unwrap() - sim.toolhead()[2];
        let zs = z_steps(&cfg, &sim);
        println!("Z {z}: error {:+.3} usteps, motors {zs:?}", err * zspm);
        assert!(err.abs() * zspm < 1e-9, "error {err}");
        assert_eq!(zs[0], zs[1], "inverted and plain Z motor apart");
        m.move_to([None, None, Some(z)], 5.0).unwrap();
    }
    drop(m);
    sim.stop();
}
