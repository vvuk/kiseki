// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Trigger inputs on header pins, pull configuration at bring-up, and pull
//! or polarity mistakes caught on the simulator's switch model.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::{Axis, Pull};
use kiseki_machine::sim::{EndstopWiring, SimPrinter};
use kiseki_machine::*;
use kiseki_proto::InputPull;

#[test]
fn bring_up_configures_the_used_inputs() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 6.0]));
    // Toolhead probe on the EBB36 Probe header (input 3): MCU pull-up from
    // the config. Mainboard X/Y-STOP: board default (no MCU pull, the
    // board has 10K pull-ups). Z-STOP is not used: left unconfigured.
    assert_eq!(sim.device(1).input_pull(3), Some(InputPull::Up));
    assert_eq!(sim.device(0).input_pull(0), Some(InputPull::None));
    assert_eq!(sim.device(0).input_pull(1), Some(InputPull::None));
    assert_eq!(sim.device(0).input_pull(2), None);
    let es = m.endstops().unwrap();
    let z = es.iter().find(|e| e.axis == Axis::Z).unwrap();
    assert_eq!(
        (
            z.device.as_str(),
            z.input.as_str(),
            z.pull,
            z.pull_from_config,
            z.external_pull
        ),
        ("tool", "Probe.1", Pull::Up, true, Pull::Up)
    );
    // Open probe: the line is pulled up, not triggered.
    assert!(z.level_high && !z.triggered, "{z:?}");
    drop(m);
    sim.stop();
}

/// Ender 3 with its Z sensor on the SKR's Z-PROBE header (PC14, no
/// pull-up on the board) as an NPN probe: a contact to GND, closing at Z0.
fn probe_config(test: &str, pull: &str) -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl"))
        .unwrap()
        .replace(
            "endstop \"main:Z-STOP\" trigger=\"high\"",
            &format!("endstop \"main:Z-PROBE.2\" trigger=\"low\"{pull}"),
        );
    config_text(test, &text)
}

const NPN: EndstopWiring = EndstopWiring::Contact {
    to_gnd: true,
    normally_open: true,
};

fn home_z(
    cfg: &kiseki_config::PrinterConfig,
    wiring: EndstopWiring,
) -> (Result<Vec<HomingReport>, MachineError>, Machine, SimPrinter) {
    let mut so = sim_opts([20.0, 20.0, 4.0]);
    so.wiring[2] = Some(wiring);
    let (m, sim) = bring_up(cfg, &so);
    let r = m.home(&[Axis::Z]);
    (r, m, sim)
}

#[test]
fn header_pin_probe_homes_with_the_board_default_pull() {
    let cfg = probe_config("probe-default", "");
    let e = cfg.axis(Axis::Z).endstop.clone().unwrap();
    assert_eq!((e.pull, e.pull_from_config), (Pull::Up, false));
    let (r, m, sim) = home_z(&cfg, NPN);
    let r = r.unwrap();
    println!("{r:?}");
    assert!((m.position().toolhead[2].unwrap() - sim.toolhead()[2]).abs() < 0.01);
    drop(m);
    sim.stop();
}

#[test]
fn floating_npn_probe_is_refused_before_any_motion() {
    let cfg = probe_config("probe-nopull", " pull=\"none\"");
    // The loader warns: nothing pulls the line.
    assert!(
        cfg.warnings
            .iter()
            .any(|w| w.message.contains("an open switch floats"))
    );
    let mut so = sim_opts([20.0, 20.0, 4.0]);
    so.wiring[2] = Some(NPN);
    let (m, sim) = bring_up(&cfg, &so);
    // Bring-up repeats the warning for the input in use.
    assert!(
        m.warnings()
            .iter()
            .any(|w| w.contains("Z-PROBE.2") && w.contains("no pull anywhere")),
        "{:?}",
        m.warnings()
    );
    let before = sim.motor_steps();
    let r = m.home(&[Axis::Z]);
    let err = r.unwrap_err();
    println!("{err}");
    assert!(
        matches!(err, MachineError::Refused(ref s) if s.contains("floating input")),
        "{err}"
    );
    assert_eq!(sim.motor_steps(), before, "nothing may move");
    let z = m
        .endstops()
        .unwrap()
        .into_iter()
        .find(|e| e.axis == Axis::Z)
        .unwrap();
    assert!(!z.level_high && z.triggered && z.floating, "{z:?}");
    drop(m);
    sim.stop();
}

#[test]
fn wrong_trigger_polarity_fails_after_one_bounded_back_off() {
    // A normally-open switch to GND with the board's pull-up reads high
    // when open; `trigger="high"` (wrong) sees it triggered all the time.
    // The input is pulled, so homing cannot tell this from an axis resting
    // on its switch: it backs off once (blind, 2 x retract = 4 mm on this
    // unhomed Z) and fails before any approach.
    let text = std::fs::read_to_string(root().join("printers/ender3-skr-mini.kdl")).unwrap();
    let cfg = config_text("polarity", &text);
    let z0 = {
        let mut so = sim_opts([20.0, 20.0, 4.0]);
        so.wiring[2] = Some(NPN);
        let (m, sim) = bring_up(&cfg, &so);
        let z0 = sim.toolhead()[2];
        let err = m.home(&[Axis::Z]).unwrap_err().to_string();
        println!("{err}");
        assert!(
            err.contains("stays triggered after backing off 4 mm"),
            "{err}"
        );
        let moved = sim.toolhead()[2] - z0;
        assert!((moved - 4.0).abs() < 1e-3, "back-off {moved}");
        drop(m);
        sim.stop();
        z0
    };
    let _ = z0;
}

#[test]
fn back_off_of_a_homed_axis_stays_inside_its_limits() {
    let cfg = config("ender3-skr-mini.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 4.0]));
    m.home(&[Axis::Z]).unwrap();
    m.move_to([None, None, Some(249.0)], 5.0).unwrap();
    // The Z switch now reads triggered at the far end (a wiring fault).
    let idx = cfg.axis(Axis::Z).endstop.as_ref().unwrap().index;
    sim.device(0)
        .set_input(usize::from(idx), kiseki_sim::InputSource::Level(true));
    let z0 = sim.toolhead()[2];
    let err = m.home(&[Axis::Z]).unwrap_err().to_string();
    println!("{err}");
    let moved = sim.toolhead()[2] - z0;
    // 2 x retract would be 4 mm; only 1 mm is left below position-max.
    assert!((moved - 1.0).abs() < 1e-3, "back-off {moved}");
    assert!(err.contains("after backing off 1 mm"), "{err}");
    drop(m);
    sim.stop();
}
