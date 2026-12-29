// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Trigger inputs on header pins, pull configuration at bring-up, and pull
//! or polarity mistakes caught on the simulator's switch model.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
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
fn eddy_probe_config(test: &str, pull: &str) -> kiseki_config::PrinterConfig {
    let text = ender_z_switch().replace(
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
fn header_pin_eddy_probe_homes_with_the_board_default_pull() {
    let cfg = eddy_probe_config("probe-default", "");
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
fn floating_npn_eddy_probe_is_refused_before_any_motion() {
    let cfg = eddy_probe_config("probe-nopull", " pull=\"none\"");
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
    // on its switch: after the 5 mm hop it backs off once (blind, 2 x
    // retract = 4 mm on this unhomed Z) and fails before any approach.
    let cfg = config_text("polarity", &ender_z_switch());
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
        assert!((moved - 9.0).abs() < 1e-3, "hop and back-off {moved}");
        drop(m);
        sim.stop();
        z0
    };
    let _ = z0;
}

#[test]
fn repeated_homings_on_a_stuck_switch_back_off_only_once() {
    // The back-off alone, without the hop.
    let cfg = no_z_hop(config_text("stuck-repeat", &ender_z_switch()));
    let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 4.0]));
    let idx = usize::from(cfg.axis(Axis::Z).endstop.as_ref().unwrap().index);
    let stuck = |on| {
        sim.device(0)
            .set_input(idx, kiseki_sim::InputSource::Level(on));
    };
    let fail = |what: &str| {
        let err = m.home(&[Axis::Z]).unwrap_err().to_string();
        assert!(err.contains(what), "{err}");
    };
    stuck(true);
    let z0 = sim.toolhead()[2];
    let up = || sim.toolhead()[2] - z0;
    fail("stays triggered after backing off 4 mm");
    assert!((up() - 4.0).abs() < 0.01, "first back-off {}", up());
    let steps = sim.motor_steps();
    for _ in 0..3 {
        fail("does not back off again");
    }
    assert_eq!(sim.motor_steps(), steps, "nothing may move again");

    // Moved back by hand: only up to where the first back-off ended.
    m.force_move([None, None, Some(-1.0)], None).unwrap();
    fail("stays triggered after backing off");
    assert!((up() - 4.0).abs() < 0.01, "second back-off {}", up());

    // The switch reads open to a homing, which finds no endstop: not stuck,
    // so the next one that finds it triggered backs off the whole way.
    stuck(false);
    fail("did not trigger");
    stuck(true);
    let z1 = up();
    fail("stays triggered after backing off 4 mm");
    assert!((up() - z1 - 4.0).abs() < 0.01, "from {z1} to {}", up());
    drop(m);
    sim.stop();
}

#[test]
fn a_homed_axis_that_backed_off_to_its_limit_does_not_pass_it_unhomed() {
    // From just below position-max, and from position-max itself, where the
    // homed axis has no room to back off at all.
    for (from, first) in [(249.0, "after backing off 1 mm"), (250.0, "at the far end")] {
        let cfg = no_z_hop(config_text("stuck-limit", &ender_z_switch()));
        let (m, sim) = bring_up(&cfg, &sim_opts([20.0, 20.0, 4.0]));
        m.home(&[Axis::Z]).unwrap();
        m.move_to([None, None, Some(from)], 5.0).unwrap();
        let idx = usize::from(cfg.axis(Axis::Z).endstop.as_ref().unwrap().index);
        sim.device(0)
            .set_input(idx, kiseki_sim::InputSource::Level(true));
        let err = m.home(&[Axis::Z]).unwrap_err().to_string();
        assert!(err.contains(first), "from {from}: {err}");
        let steps = sim.motor_steps();
        // Z is unhomed now and stands at position-max.
        let err = m.home(&[Axis::Z]).unwrap_err().to_string();
        assert!(
            err.contains("does not back off again"),
            "from {from}: {err}"
        );
        assert_eq!(sim.motor_steps(), steps, "from {from}");
        drop(m);
        sim.stop();
    }
}

#[test]
fn back_off_of_a_homed_axis_stays_inside_its_limits() {
    // The back-off alone: the hop would take the axis to its end first.
    let cfg = no_z_hop(config_text("backoff", &ender_z_switch()));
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
