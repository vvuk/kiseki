// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Heated prints end to end on the simulated example printers, in virtual
//! time, under the default policies: thermal control during continuous
//! motion, print-time thermal G-code, the cold-extrusion guard, and a
//! thermal fault mid-print.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::testprint::{Heat, TestPrint, generate};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root()
                .join(if name.starts_with("corexy") || name.starts_with("sovol") {
                    "configs/sim"
                } else {
                    "configs/printers"
                })
                .join(name),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn up(cfg: &PrinterConfig, seed: u64, can_bus: bool) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([150.0, 150.0, 10.0]),
            can_bus,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    (m, sim)
}

/// Device and output index of a heater.
fn heater_out(cfg: &PrinterConfig, name: &str) -> (usize, usize, usize) {
    let h = cfg.heaters.iter().find(|h| h.name == name).unwrap();
    (
        h.output.device,
        usize::from(h.output.index),
        usize::from(h.sensor.index),
    )
}

/// The control band of a heater: its bang-bang hysteresis plus 2 °C of
/// overshoot and sensor lag (PROPOSED test band).
fn band(cfg: &PrinterConfig, name: &str) -> f64 {
    let h = cfg.heaters.iter().find(|h| h.name == name).unwrap();
    match &h.control {
        kiseki_config::ControlConfig::BangBang { hysteresis, .. } => hysteresis + 2.0,
        _ => 2.0,
    }
}

fn small_print() -> String {
    generate(&TestPrint {
        layers: 3,
        centre: [120.0, 120.0],
        radius: 8.0,
        chord: 0.4,
        heat: Some(Heat {
            bed: 60.0,
            hotend: 205.0,
        }),
    })
}

/// Home, heat bed and hotend, wait, three layers of perimeters and infill
/// with retractions and fan changes, cool down; asserted: temperatures held
/// within the control band during motion, no fault (no underrun), least
/// queued time at or above the guarantee, motors exactly on the targets,
/// heaters off at the end.
fn heated_print(printer: &str, can_bus: bool) {
    heated_print_with(printer, config(printer), can_bus, f64::INFINITY);
}

/// [`heated_print`] on a (modified) config; `max_s` bounds the virtual
/// duration of the print, to catch a gross over-throttle of the speed
/// limits (a limit that is too cautious slows the print down silently).
fn heated_print_with(printer: &str, cfg: PrinterConfig, can_bus: bool, max_s: f64) {
    let (m, sim) = up(&cfg, 7, can_bus);
    let prog = small_print();
    // Drop the final M84 to check the motors against the targets.
    let prog: String = prog
        .lines()
        .filter(|l| *l != "M84")
        .map(|l| format!("{l}\n"))
        .collect();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(&m, prog.as_bytes(), |s| out.push(s.to_string()));
    let st = m.motion_stats();
    println!("{printer}: {stats}; {out:?}");
    println!(
        "{printer}: simulated {:.2} s, planned {:.2} s",
        stats.simulated.as_secs_f64(),
        st.planned_s
    );
    assert!(
        stats.simulated.as_secs_f64() <= max_s,
        "{printer}: print took {:.2} s, above {max_s} s (over-throttled?)",
        stats.simulated.as_secs_f64()
    );
    assert_eq!(stats.error, None, "{out:?}");
    assert_eq!(m.state(), State::Ready);
    assert_eq!(st.last_fault, None);
    assert_eq!(it.skipped, 6, "M73 x5 and M117 skipped as harmless");
    // Queued-time guarantee on every device.
    let g = m.queue_options().min_queue_time.as_secs_f64();
    for (i, b) in st.min_buffered.iter().enumerate() {
        assert!(*b >= g, "device {i}: least queued {b} s below {g} s");
    }
    // Every heater held its target within its band while printing.
    for h in m.temperatures() {
        let hold = h.hold.unwrap_or_else(|| panic!("{} never settled", h.name));
        let b = band(&cfg, &h.name);
        println!("{}: {hold:?} (band {b})", h.name);
        assert!(
            hold.min >= -b && hold.max <= b && hold.samples > 50,
            "{}: {hold:?} outside +-{b} °C",
            h.name
        );
        assert_eq!(h.target, 0.0, "{} off at the end", h.name);
    }
    // Final motor positions: simulated motors = host mirror = kinematic
    // targets of the queued pose (E included).
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    let x = m.config().extruder.clone().unwrap();
    let e = &m.config().steppers[x.stepper];
    let sign = if e.invert { -1.0 } else { 1.0 };
    want[x.stepper] = (sign * q[3] * e.steps_per_mm()).round() as i64;
    assert_eq!(host, want);
    // Heaters off on the device (the off commands are on the wire).
    m.clock().sleep(Duration::from_millis(300));
    for name in ["hotend", "bed"] {
        let (dev, out, _) = heater_out(&cfg, name);
        assert!(
            !sim.device(dev).thermal().lock().unwrap().heater_on[out],
            "{name} output still on"
        );
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

#[test]
fn heated_print_on_the_cartesian_printer() {
    heated_print("ender3-skr-mini-test-fixture.kdl", false);
}

/// CoreXY: hotend and extruder on the toolhead over the simulated CAN bus,
/// bed on the main board.
#[test]
fn heated_print_on_the_corexy_printer_with_the_can_toolhead() {
    heated_print("corexy-4z-ebb36.kdl", true);
}

/// The Voron Trident example (configs/printers/trident-manta-ebb36.kdl): Manta
/// M8P V2.0 (H723) with three Z socket motors (TMC2209 modules configured
/// over their own lines) on USB, EBB36 toolhead with extruder, hotend and
/// the Z probe on the simulated CAN bus; X and Y home sensorless (StallGuard
/// on the A/B modules' DIAG, local to the Manta). Asserted: the Z probe is
/// on another device than the motors it stops and its homing reports a
/// measured stop latency; X and Y home on DIAG; then a
/// heated print (at 32 microsteps and finer on A/B the arc moves need the
/// corner floor of the segment-rate limit, ksk-7dhw; the printer runs 32). Not covered: motion
/// at the configured 300 mm/s and 3000 mm/s^2 limits (the test print is slow).
#[test]
fn heated_print_on_the_trident_example() {
    use kiseki_config::Axis;
    let cfg = config("trident-manta-ebb36.kdl");
    assert_eq!(cfg.devices.len(), 2);
    let z = cfg
        .steppers
        .iter()
        .filter(|s| crate::role_moves(s.role, Axis::Z))
        .count();
    assert_eq!(z, 3, "three Z motors on one axis");
    // ksk-7dhw: 32 microsteps on A/B (160 per mm), what the printer runs,
    // once missed the queued-time guarantee in the print's short arc moves.
    for s in cfg
        .steppers
        .iter()
        .filter(|s| crate::role_moves(s.role, Axis::X))
    {
        assert_eq!(s.steps_per_mm(), 160.0, "{}: 32 microsteps", s.name);
    }
    for axis in [Axis::X, Axis::Y] {
        assert!(cfg.axis(axis).stall.is_some(), "{axis:?} sensorless");
    }
    // Cross-device homing: the Z probe is on the toolhead.
    for axis in [Axis::Z] {
        let es = cfg.axis(axis).endstop.as_ref().unwrap();
        for s in cfg
            .steppers
            .iter()
            .filter(|s| crate::role_moves(s.role, axis))
        {
            assert_ne!(es.device, s.motor.device, "{axis:?} endstop is local");
        }
    }
    let (m, sim) = up(&cfg, 11, true);
    for r in m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap() {
        if r.axis != Axis::Z {
            continue;
        }
        let s = r.approaches.last().unwrap();
        let l = s.stop_latency.expect("relayed stop latency measured");
        assert!(l > 0.0 && l < 0.05, "{:?}: stop latency {l} s", r.axis);
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
    // 239.6 s: the bed heats at max-power 0.9 (221.4 s at full power;
    // 220.2 s with the corner floor at 32 microsteps, 218.7 s before it):
    // a few percent of slack, a gross over-throttle fails.
    heated_print_with("trident-manta-ebb36.kdl", cfg, true, 247.0);
}

/// ksk-7dhw: the queued-time guarantee also holds when X/Y motors run at
/// 64 microsteps (Ender 3, one USB device) and at 32 (CoreXY with the CAN
/// toolhead): fine microstepping makes the velocity steps at arc corners
/// exceed the merge tolerance.
#[test]
fn heated_print_at_finer_microsteps() {
    use kiseki_config::Axis;
    for (printer, can_bus, ms) in [
        ("ender3-skr-mini-test-fixture.kdl", false, 64),
        ("corexy-4z-ebb36.kdl", true, 32),
    ] {
        let mut cfg = config(printer);
        for s in cfg
            .steppers
            .iter_mut()
            .filter(|s| crate::role_moves(s.role, Axis::X) || crate::role_moves(s.role, Axis::Y))
        {
            s.microsteps = ms;
        }
        heated_print_with(printer, cfg, can_bus, f64::INFINITY);
    }
}

/// The cold-extrusion guard: refused below `min-extrude-temp` (default
/// 170 °C) at queue time; `allow-cold-extrusion` bypasses; the threshold
/// is per extruder.
#[test]
fn cold_extrusion_is_refused_unless_allowed() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    assert_eq!(cfg.extruder.as_ref().unwrap().min_extrude_temp, 170.0);
    assert_eq!(
        cfg.extruder.as_ref().unwrap().heater.as_deref(),
        Some("hotend")
    );
    let prog = "G28\nG1 Z1 F600\nM83\nG1 X20 Y20 E1 F1200\n";
    let run = |cfg: &PrinterConfig| {
        let (m, sim) = up(cfg, 3, false);
        let r = Interpreter::default().run(&m, prog.as_bytes(), |_| {});
        let e = m.queued_pose().unwrap()[3];
        m.shutdown().unwrap();
        drop(m);
        sim.stop();
        (r, e)
    };
    let (r, e) = run(&cfg);
    let msg = r.unwrap_err().to_string();
    assert!(msg.contains("min-extrude-temp"), "{msg}");
    assert_eq!(e, 0.0);
    let mut allow = cfg.clone();
    allow.extruder.as_mut().unwrap().allow_cold = true;
    assert_eq!(run(&allow).1, 1.0);
    let mut low = cfg.clone();
    low.extruder.as_mut().unwrap().min_extrude_temp = 15.0;
    assert_eq!(run(&low).1, 1.0);
}

/// M104/M106 take effect at their point of the print (print time), not
/// when the command thread reads them.
#[test]
fn thermal_gcode_takes_effect_at_print_time() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.extruder.as_mut().unwrap().allow_cold = true;
    let (m, sim) = up(&cfg, 4, false);
    let mut it = Interpreter::default();
    for (i, l) in [
        "G28",
        "G1 Z5 F600",
        "G1 X200 Y200 F1200",
        "M106 S255",
        "M104 S100",
    ]
    .iter()
    .enumerate()
    {
        it.run_line(&m, l, i + 1).unwrap();
    }
    // The long move (about 7 s) runs: fan and target not applied yet.
    let part = |m: &Machine| m.fans().iter().find(|f| f.name == "part").unwrap().duty;
    let hot = |m: &Machine| {
        m.temperatures()
            .iter()
            .find(|h| h.name == "hotend")
            .unwrap()
            .target
    };
    assert_eq!((part(&m), hot(&m)), (0.0, 0.0));
    m.clock().sleep(Duration::from_secs(2));
    assert_eq!((part(&m), hot(&m)), (0.0, 0.0), "applied before print time");
    m.wait_idle().unwrap();
    assert_eq!((part(&m), hot(&m)), (1.0, 100.0));
    // M109 flushes motion, then waits with control running.
    it.run_line(&m, "G1 X100 F3000", 6).unwrap();
    it.run_line(&m, "M109 S60", 7).unwrap();
    let pos = m.position().toolhead;
    assert_eq!(pos[0], Some(100.0), "M109 waited for the queue first");
    let t = m.temperatures();
    let h = t.iter().find(|h| h.name == "hotend").unwrap();
    assert!((h.temp.unwrap() - 60.0).abs() < 3.0, "{h:?}");
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// A device-latched thermal fault mid-print (hotend sensor shorted at a
/// point of the print): heaters off, machine Faulted, motion halted, the
/// queue dropped, and the queued actions after the fault never fire (the
/// part fan, queued on after it, stays off).
#[test]
fn thermal_fault_mid_print_stops_everything() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, 5, false);
    let (dev, out, sensor) = heater_out(&cfg, "hotend");
    let mut it = Interpreter::default();
    for (i, l) in ["G28", "M109 S200", "G1 Z1 F600", "M83"].iter().enumerate() {
        it.run_line(&m, l, i + 1).unwrap();
    }
    // At print time after the first extruding move: the sensor shorts.
    it.run_line(&m, "G1 X50 Y50 E1 F3000", 10).unwrap();
    let th = sim.device(dev).thermal();
    let th2 = th.clone();
    m.queue_action(
        Duration::ZERO,
        Box::new(move |_| {
            th2.lock().unwrap().channel_fault[sensor] = Some(ChannelFault::Short);
            Ok(())
        }),
    )
    .unwrap();
    let rest = "G1 X150 Y50 E3 F1200\nM106 S255\nG1 X150 Y150 E3\nG1 X50 Y150 E3\nM400\n";
    let r = it.run(&m, rest.as_bytes(), |_| {});
    let st = m.state();
    println!("{r:?}; {st}");
    assert!(r.is_err(), "the print must stop");
    let State::Faulted(reason) = st else {
        panic!("not faulted: {st}")
    };
    println!("fault: {reason}");
    // Heaters off: targets 0, device outputs low; the fan action after the
    // fault never fired.
    m.clock().sleep(Duration::from_millis(300));
    assert!(m.temperatures().iter().all(|h| h.target == 0.0));
    assert!(!th.lock().unwrap().heater_on[out]);
    assert_eq!(
        m.fans().iter().find(|f| f.name == "part").unwrap().duty,
        0.0
    );
    // Halted short of the queued path's end (X150 Y150 / X50 Y150).
    let phys = sim.toolhead();
    assert!(phys[1] < 150.0 - 1.0, "{phys:?}");
    assert!(m.queued_pose().is_err(), "queued pose errors while Faulted");
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The full Trident sequence on a tilted simulated bed: G28, Z_TILT_ADJUST
/// (levels the three Z motors from switch-probe heights on the CAN
/// toolhead), then a short heated print that homes again with G28: the
/// correction survives re-homing and every print move, and logical Z is
/// the nozzle-to-bed gap everywhere afterwards.
#[test]
fn trident_home_z_tilt_adjust_then_print() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(13)),
            start: Some([150.0, 150.0, 10.0]),
            can_bus: true,
            bed_tilt: [0.0, 0.004, -0.003],
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let prog = format!("G28\nZ_TILT_ADJUST\n{}", small_print())
        .lines()
        .filter(|l| *l != "M84")
        .map(|l| format!("{l}\n"))
        .collect::<String>();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(&m, prog.as_bytes(), |s| out.push(s.to_string()));
    for l in &out {
        println!("{l}");
    }
    assert_eq!(stats.error, None, "{out:?}");
    assert!(
        out.iter()
            .any(|l| l.contains("z-tilt: round 1 corrections"))
    );
    assert!(
        out.iter()
            .any(|l| l.contains("z-tilt: done") && l.contains("Z homed again"))
    );
    assert_eq!(m.state(), State::Ready);
    // The three Z motors stand apart physically (the correction kept
    // through G28 and the print) and the bed is level under the nozzle.
    let t = cfg.z_tilt.clone().unwrap();
    let mm = sim.motor_mm();
    let z: Vec<f64> = t.pivots.iter().map(|p| mm[p.0]).collect();
    assert!((z[0] - z[2]).abs() > 0.5, "{z:?}");
    let us = 1.0 / cfg.steppers[t.pivots[0].0].steps_per_mm();
    for (x, y) in [(30.0, 5.0), (270.0, 5.0), (150.0, 270.0)] {
        m.move_to([Some(x), Some(y), Some(1.0)], 100.0).unwrap();
        let g = sim.bed_gap().unwrap();
        assert!((g - 1.0).abs() <= t.tolerance + us, "X{x} Y{y}: gap {g}");
    }
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The example printer with input shapers on X and Y and pressure advance
/// (`docs/host-architecture.md`, "Input shaping and pressure advance").
fn shaped(name: &str) -> PrinterConfig {
    use kiseki_config::{ShaperConfig, ShaperKind};
    let mut cfg = config(name);
    cfg.axes[0].input_shaper = Some(ShaperConfig {
        kind: ShaperKind::Mzv,
        frequency: 45.0,
        damping: 0.1,
    });
    cfg.axes[1].input_shaper = Some(ShaperConfig {
        kind: ShaperKind::Zvd,
        frequency: 38.0,
        damping: 0.08,
    });
    let x = cfg.extruder.as_mut().unwrap();
    x.pressure_advance = 0.04;
    x.pressure_advance_smooth_time = 0.03;
    cfg
}

/// The heated test print with input shaping and pressure advance on: the
/// same assertions as without (no fault, queued-time guarantee, motors
/// exactly on the targets), and not grossly slower (measured, heating
/// included: 221.7 s and 218.3 s unshaped, 223.2 s and 219.8 s shaped).
#[test]
fn shaped_heated_print_on_the_cartesian_printer() {
    heated_print_with(
        "ender3-skr-mini-test-fixture.kdl",
        shaped("ender3-skr-mini-test-fixture.kdl"),
        false,
        228.0,
    );
}

/// As above on CoreXY (each belt motor sums both axes' shapers) with the
/// advanced extruder on the CAN toolhead.
#[test]
fn shaped_heated_print_on_the_corexy_printer_with_the_can_toolhead() {
    heated_print_with(
        "corexy-4z-ebb36.kdl",
        shaped("corexy-4z-ebb36.kdl"),
        true,
        225.0,
    );
}

/// `SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE` and `M900` set the machine's
/// shaping between moves; bad values stop the job.
#[test]
fn shaping_gcode_sets_the_machine() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(&cfg, 3, false);
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let prog = "G28\nG1 X100 Y100 F6000\nSET_INPUT_SHAPER TYPE=mzv FREQUENCY=42\n\
                SET_INPUT_SHAPER AXIS=Y TYPE=zv DAMPING=0.05\nM900 K0.05\n\
                SET_PRESSURE_ADVANCE SMOOTH_TIME=0.02\nG1 X140 Y120\nG1 X100 Y100\nM400\n\
                SET_INPUT_SHAPER\n";
    let stats = it.run_timed(&m, prog.as_bytes(), |s| out.push(s.to_string()));
    assert_eq!(stats.error, None, "{out:?}");
    let s = m.shaping();
    let (x, y) = (s.x.unwrap(), s.y.unwrap());
    assert_eq!((x.kind.name(), x.frequency, x.damping), ("mzv", 42.0, 0.1));
    assert_eq!((y.kind.name(), y.frequency, y.damping), ("zv", 42.0, 0.05));
    assert_eq!((s.advance, s.smooth_time), (0.05, 0.02));
    assert!(
        out.last()
            .unwrap()
            .contains("pressure advance 0.05 s (smooth time 0.02 s)")
            && out.last().unwrap().contains("X: mzv 42 Hz damping 0.1"),
        "{out:?}"
    );
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    for bad in [
        "SET_INPUT_SHAPER AXIS=X FREQUENCY=2",
        "SET_PRESSURE_ADVANCE ADVANCE=9",
        "M900 K-1",
    ] {
        let mut out = Vec::new();
        let stats = it.run_timed(&m, bad.as_bytes(), |s| out.push(s.to_string()));
        assert!(stats.error.is_some(), "{bad}: {out:?}");
    }
    assert_eq!(m.shaping(), s);
    m.set_input_shaper(kiseki_config::Axis::X, None).unwrap();
    m.set_input_shaper(kiseki_config::Axis::Y, None).unwrap();
    let mut out = Vec::new();
    let stats = it.run_timed(&m, "SET_INPUT_SHAPER AXIS=X DAMPING=0.2".as_bytes(), |s| {
        out.push(s.to_string())
    });
    assert!(stats.error.is_some(), "no shaper to modify: {out:?}");
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
