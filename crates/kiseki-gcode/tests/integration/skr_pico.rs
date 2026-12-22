// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The simulated cartesian printer on the BigTreeTech SKR Pico V1.0
//! (`configs/sim/cartesian-skr-pico.kdl`, RP2040) end to end, in virtual
//! time: the device runs at the RP2040 firmware's rates (1 MHz device
//! tick, 10 kHz motion tick) and advertises its burst limit (16, the cap
//! until measured); bring-up configures the four TMC2209s at their board
//! addresses (X 0, Y 2, Z 1, E 3); a heated test print homes X, Y and Z on
//! their switches, moves all four motors, runs the fans, and ends with the
//! simulated motors, the host's bit-exact mirror and the kinematic targets
//! equal.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, State};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/cartesian-skr-pico.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    )
}

#[test]
fn heated_print_on_the_skr_pico() {
    let cfg = config();
    assert_eq!(cfg.devices[0].board.id, "btt-skr-pico-v1.0");
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(41)),
            start: Some([110.0, 110.0, 20.0]),
            record_steps: true,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();

    // The RP2040 firmware's rates and limit, as the device reports them.
    let caps = m.with_devices(|d, _| d[0].info.caps);
    assert_eq!(caps.tick_rate_hz, 1_000_000);
    assert_eq!(caps.motion_tick_ticks, 100);
    assert_eq!(caps.motors, 4);
    assert_eq!(caps.unavailable_motors, 0);
    // `kiseki_fw_support::step::rp2040_max_steps_per_tick(4)`.
    assert_eq!(caps.max_steps_per_tick, 25);

    m.enable().unwrap();
    // Driver setup on the shared UART: one chip per motor at its board
    // address, each written and enabled.
    {
        let t = sim.device(0).tmc();
        let t = t.lock().unwrap();
        let addrs: Vec<u8> = t.chips.iter().map(|c| c.address).collect();
        assert_eq!(addrs, [0, 2, 1, 3]);
        for (i, c) in t.chips.iter().enumerate() {
            assert!(!c.writes.is_empty(), "motor {i}: never configured");
            assert!(c.enabled, "motor {i}: not enabled");
        }
    }
    // FAN3, the controller fan, runs while the motors are enabled.
    m.clock().sleep(Duration::from_millis(500));
    assert!(sim.device(0).thermal().lock().unwrap().pwm_on[2], "FAN3");
    // The status LED (one GRB LED on the RGB chain, GPIO24) shows its
    // default colour: the device offers the chain and took the frame.
    {
        let o = sim.device(0).outputs();
        assert_eq!(o.leds.errors, 0, "waveform or timing errors");
        assert_eq!(o.leds.shown.len(), 3, "{:?}", o.leds.frames);
        assert_ne!(o.leds.shown, [0, 0, 0], "default colour not shown");
    }

    // The hand-written test print (heat, home, prime, perimeters, infill,
    // retractions, part fan, speed factor), without its final M84 so the
    // motors can be checked against the targets.
    let prog: String = std::fs::read_to_string(root().join("data/test-data/small-print.gcode"))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("M84"))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(&m, prog.as_bytes(), |s| out.push(s.to_string()));
    println!("skr-pico: {stats}; {out:?}");
    assert_eq!(stats.error, None, "{out:?}");
    assert_eq!(m.state(), State::Ready);
    let st = m.motion_stats();
    assert_eq!(st.last_fault, None);
    // All three axes homed on their switches.
    let homed = m.homed();
    assert!(homed.iter().all(|h| *h), "{homed:?}");

    // Every motor moved, and the device = host mirror = targets.
    let o = sim.device(0).outputs();
    for (i, n) in o
        .step_log
        .iter()
        .fold([0u64; 4], |mut a, e| {
            a[usize::from(e.1)] += u64::from(e.2.unsigned_abs());
            a
        })
        .iter()
        .enumerate()
    {
        assert!(*n > 0, "motor {i} never stepped");
    }
    // No sample above the advertised limit. (The shipped print peaks far
    // below it, so this is not a limit check: `the_step_limit_binds` is.)
    let most = o.step_log.iter().map(|e| e.2.unsigned_abs()).max().unwrap();
    assert!(most <= u32::from(caps.max_steps_per_tick), "{most}");
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    let x = m.config().extruder().cloned().unwrap();
    let e = &m.config().steppers[x.steppers[0]];
    let sign = if e.invert { -1.0 } else { 1.0 };
    want[x.steppers[0]] = (sign * q[3] * e.steps_per_mm()).round() as i64;
    assert_eq!(host, want);

    // Both heaters held their targets while printing; the hotend fan
    // (FAN2, bound to the hotend) runs while it is warm.
    for h in m.temperatures() {
        let hold = h.hold.unwrap_or_else(|| panic!("{} never settled", h.name));
        assert!(
            hold.min >= -4.0 && hold.max <= 4.0 && hold.samples > 50,
            "{}: {hold:?}",
            h.name
        );
    }
    assert!(sim.device(0).thermal().lock().unwrap().pwm_on[1], "FAN2");
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// The sim config with `extra` layered over it, loaded from a file in the
/// target directory.
fn config_with(name: &str, extra: &str) -> PrinterConfig {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("skr-pico");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(format!("{name}.kdl"));
    std::fs::write(
        &p,
        format!("format-version 1\ninclude \"cartesian-skr-pico.kdl\"\n{extra}\n"),
    )
    .unwrap();
    let lo = LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        include_dirs: vec![root().join("configs/sim")],
        ..LoadOptions::default()
    };
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&p, &lo).unwrap())
}

/// X at 800 steps/mm: the limit of 25 steps per 100 us tick is about
/// 249 520 steps/s (311.9 mm/s). Above it the machine refuses to start; at
/// 311 mm/s a move peaks at exactly 25 steps in one tick, and the device
/// still equals the host mirror.
#[test]
fn the_step_limit_binds() {
    let layer = |v: u32| {
        format!(
            "stepper \"stepper-x\" {{ rotation-distance 4; }}\n\
             kinematics \"cartesian\" {{ max-velocity {v}; max-accel 20000; }}"
        )
    };

    // Just above the limit (311.9 mm/s): refused at start.
    let cfg = config_with("above", &layer(312));
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(7)),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let e = Machine::start(cfg, links, MachineOptions::default())
        .expect_err("a velocity above the step limit must be refused");
    let e = format!("{e:?}");
    assert!(e.contains("StepRate") && e.contains("limit: 249519"), "{e}");
    sim.stop();

    // At the limit: accepted, peaks at exactly 25, device = host.
    let cfg = config_with("at", &layer(311));
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(7)),
            start: Some([110.0, 110.0, 20.0]),
            record_steps: true,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let limit = m.with_devices(|d, _| d[0].info.caps.max_steps_per_tick);
    assert_eq!(limit, 25);
    m.enable().unwrap();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(
        &m,
        b"G28 X\nG1 X200 F18660\nG1 X5 F18660\nM400\n".as_slice(),
        |s| out.push(s.to_string()),
    );
    assert_eq!(stats.error, None, "{out:?}");
    let most = sim
        .device(0)
        .outputs()
        .step_log
        .iter()
        .map(|e| e.2.unsigned_abs())
        .max()
        .unwrap();
    assert_eq!(most, u32::from(limit), "the move should peak at the limit");
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// K-1014: the bare bench board has nothing on TH0 and THB. An open
/// thermistor reads full scale, far below `min-temp`: enabling the
/// printer configures the heaters, the device's range check latches
/// `SensorRange` at once, and the machine faults, so no move runs. A
/// daemon bring-up of the bench config needs a 100 kOhm resistor (25 C)
/// on each input, or its heaters removed (the hardware tests say which).
#[test]
fn open_thermistors_fault_the_bring_up() {
    let cfg = config();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(43)),
            start: Some([110.0, 110.0, 20.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    {
        let th = sim.device(0).thermal();
        let mut th = th.lock().unwrap();
        for f in th.channel_fault.iter_mut() {
            *f = Some(kiseki_sim::ChannelFault::Open);
        }
    }
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Configured);
    let e = format!("{:?}", m.enable().expect_err("open thermistors must fault"));
    assert!(e.contains("SensorRange"), "{e}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    let mut it = Interpreter::default();
    let stats = it.run_timed(&m, b"G91\nG1 X10 F600\nM400\n".as_slice(), |_| {});
    let e = stats.error.expect("no move while faulted");
    assert!(e.contains("machine faulted"), "{e}");
    assert_eq!(sim.motor_steps(), [0, 0, 0, 0]);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// The same printer with the RP2040's precise step output
/// (`configs/sim/cartesian-skr-pico-precise-pio.kdl`): the config loads,
/// the option enters the build hash, and the simulator runs the device
/// burst-shaped. It does not model the PIO output's step timing: the
/// device advertises burst's limit (25, equal to the precise output's for
/// one to four motors), and a homed move ends with the simulated motors,
/// the host's bit-exact mirror and the kinematic targets equal, exactly
/// as for the burst printer. Nothing here measures when a step comes.
#[test]
fn precise_pio_printer_runs_burst_shaped_in_the_simulator() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/sim/cartesian-skr-pico-precise-pio.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    assert_ne!(
        cfg.expected_build(0).hash,
        config().expected_build(0).hash,
        "the step output enters the build hash"
    );
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(47)),
            start: Some([110.0, 110.0, 20.0]),
            record_steps: true,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let caps = m.with_devices(|d, _| d[0].info.caps);
    assert_eq!(caps.max_steps_per_tick, 25);
    m.enable().unwrap();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(
        &m,
        b"G28\nG1 Z5 F600\nG1 X50 Y60 F6000\nG1 X150 Y120 F12000\nG1 X20 Y30 F9000\nM400\n"
            .as_slice(),
        |s| out.push(s.to_string()),
    );
    assert_eq!(stats.error, None, "{out:?}");
    assert_eq!(m.motion_stats().last_fault, None);
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    let q = m.queued_pose().unwrap();
    let want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    assert_eq!(host[..3], want[..3]);
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}

/// An RP2040 on a CAN link (the SKR Pico with a made-up transceiver on its
/// Pi header): the printer comes up over the simulated bus with a warning
/// for the LED chain its image does not drive, takes a colour for it, and
/// homes and moves.
#[test]
fn an_rp2040_on_can_comes_up_with_a_dark_led_chain() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("skr-pico-can");
    std::fs::create_dir_all(&dir).unwrap();
    let board =
        std::fs::read_to_string(root().join("configs/boards/btt-skr-pico-v1.0.board.kdl")).unwrap();
    std::fs::write(
        dir.join("pico-can.board.kdl"),
        format!("{board}\nlink \"can\" {{ can \"PIO1\" rx=\"GPIO1\" tx=\"GPIO0\"; }}\n"),
    )
    .unwrap();
    let base = std::fs::read_to_string(root().join("configs/sim/cartesian-skr-pico.kdl")).unwrap();
    let text = base
        .replace("board=\"btt-skr-pico-v1.0\"", "board=\"pico-can\"")
        .replace(
            "link \"usb\" id=\"skr-pico\"",
            "link \"can\" interface=\"can0\" id=\"skr-pico\"",
        );
    let p = dir.join("printer.kdl");
    std::fs::write(&p, text).unwrap();
    let lo = LoadOptions {
        board_dirs: vec![dir.clone(), root().join("configs/boards")],
        ..LoadOptions::default()
    };
    let cfg = kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&p, &lo).unwrap());
    let dark: Vec<&str> = cfg
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .filter(|m| m.contains("stays dark"))
        .collect();
    assert_eq!(dark.len(), 1, "{dark:?}");
    assert!(!config().warnings.iter().any(|w| w.message.contains("dark")));

    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(47)),
            start: Some([110.0, 110.0, 20.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    let mut it = Interpreter::default();
    let mut out = Vec::new();
    let stats = it.run_timed(
        &m,
        b"SET_LED LED=status RED=1\nG28\nG1 X100 Y100 F6000\nM400\n".as_slice(),
        |s| out.push(s.to_string()),
    );
    assert_eq!(stats.error, None, "{out:?}");
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    // The simulated image has no LED driver either.
    assert!(sim.device(0).outputs().leds.shown.is_empty());
    m.shutdown().unwrap();
    drop(m);
    sim.stop();
}
