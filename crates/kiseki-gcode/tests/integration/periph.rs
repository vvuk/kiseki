// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer peripherals through G-code on the simulator, in virtual time:
//! LEDs on PWM outputs (`led`, `SET_LED`), and fans bound to a rule
//! (`with-motors`, `cool`) among `M106` / `M107`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobState};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example with `extra` appended.
fn load(test: &str, extra: &str) -> Result<PrinterConfig, String> {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    text.push_str(extra);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gperiph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
        },
    )
    .map_err(|e| format!("{e:?}"))
}

/// Board fan index of FAN2 on the SKR.
const FAN2: usize = 2;

fn pin(sim: &SimPrinter) -> bool {
    sim.device(0).thermal().lock().unwrap().pwm_on[FAN2]
}

/// Fraction of 2000 samples, 0.7 ms apart, with the output active.
fn duty(m: &Machine, sim: &SimPrinter) -> f64 {
    let clk = m.clock().clone();
    let mut on = 0u32;
    for _ in 0..2000 {
        clk.sleep(Duration::from_micros(700));
        on += u32::from(pin(sim));
    }
    f64::from(on) / 2000.0
}

/// An `led` comes up at its default brightness, follows `SET_LED` (also
/// on a cold machine and while Faulted), is no fan to M106 or `set_fan`,
/// and keeps its state through a machine fault.
#[test]
fn led_default_set_led_and_fault() {
    let cfg = load(
        "led",
        "\nled \"case\" output=\"main:FAN2\" { default 0.25; }\n",
    )
    .unwrap();
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(2)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let mut it = Interpreter::default();
    let clk = m.clock().clone();
    clk.sleep(Duration::from_millis(300));
    assert_eq!(m.leds()[0].brightness, 0.25);
    let d = duty(&m, &sim);
    assert!((d - 0.25).abs() < 0.06, "default brightness: duty {d}");

    it.run_line(&m, "SET_LED BRIGHTNESS=1", 1).unwrap();
    clk.sleep(Duration::from_millis(100));
    assert_eq!(m.leds()[0].brightness, 1.0);
    assert_eq!(duty(&m, &sim), 1.0);
    it.run_line(&m, "set_led led=case brightness=0", 2).unwrap();
    clk.sleep(Duration::from_millis(100));
    assert_eq!(duty(&m, &sim), 0.0);

    // Not a fan, and bad commands are errors, not silence.
    assert!(m.set_fan("case", 1.0).is_err());
    assert!(m.fans().iter().all(|f| f.name != "case"));
    assert!(it.run_line(&m, "SET_LED LED=nope BRIGHTNESS=1", 3).is_err());
    assert!(it.run_line(&m, "SET_LED BRIGHTNESS=2", 4).is_err());
    assert!(it.run_line(&m, "SET_LED", 5).is_err());
    assert!(it.run_line(&m, "SET_LED LED=case", 6).is_err());

    // At print time when Ready: after the move queued before it.
    it.run_line(&m, "M17", 7).unwrap();
    it.run_line(&m, "G28 X Y", 8).unwrap();
    it.run_line(&m, "G1 X50 Y50 F3000", 9).unwrap();
    it.run_line(&m, "SET_LED BRIGHTNESS=0.5", 10).unwrap();
    m.wait_idle().unwrap();
    clk.sleep(Duration::from_millis(100));
    assert_eq!(m.leds()[0].brightness, 0.5);

    // A fault leaves the LED as it is, and it can still be set.
    m.halt("test fault");
    assert!(matches!(m.state(), State::Faulted(_)));
    clk.sleep(Duration::from_secs(2));
    let d = duty(&m, &sim);
    assert!((d - 0.5).abs() < 0.06, "kept through the fault: duty {d}");
    m.set_led("case", 1.0).unwrap();
    clk.sleep(Duration::from_millis(100));
    assert_eq!(duty(&m, &sim), 1.0);
    m.shutdown().unwrap();
    assert!(m.set_led("case", 0.0).is_err());
}

#[test]
fn led_config_errors() {
    let e = load("led-status", "\nled \"case\" output=\"main:STATUS\"\n").unwrap_err();
    assert!(
        e.contains("status LED") && e.contains("firmware drives itself"),
        "{e}"
    );
    // FAN0 is the part fan's output already.
    let e = load("led-dup", "\nled \"case\" output=\"main:FAN0\"\n").unwrap_err();
    assert!(e.contains("PC6"), "{e}");
    let e = load(
        "led-range",
        "\nled \"case\" output=\"main:FAN2\" { default 1.5; }\n",
    )
    .unwrap_err();
    assert!(e.contains("outside 0..=1"), "{e}");
    let e = load(
        "led-child",
        "\nled \"case\" output=\"main:FAN2\" { colour 1; }\n",
    )
    .unwrap_err();
    assert!(e.contains("default, max-power"), "{e}");
}

fn spawn(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(2)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    (m, sim)
}

/// `max-power` caps the LED on every path: the default at connect,
/// `set_led`, `SET_LED` at once and queued. A queued `SET_LED` takes effect
/// at its print time, after the move before it, not when the line is read.
#[test]
fn led_max_power_caps_every_path_and_queued_state_waits_for_its_move() {
    let cfg = load(
        "led-cap",
        "\nled \"case\" output=\"main:FAN2\" { default 1; max-power 0.5; }\n",
    )
    .unwrap();
    let (m, sim) = spawn(&cfg);
    let mut it = Interpreter::default();
    let clk = m.clock().clone();
    clk.sleep(Duration::from_millis(300));
    let near_half = |d: f64, what: &str| assert!((d - 0.5).abs() < 0.06, "{what}: duty {d}");
    near_half(duty(&m, &sim), "default 1 x max-power 0.5");
    m.set_led("case", 0.0).unwrap();
    clk.sleep(Duration::from_millis(100));
    assert_eq!(duty(&m, &sim), 0.0);
    m.set_led("case", 1.0).unwrap();
    near_half(duty(&m, &sim), "set_led 1");
    it.run_line(&m, "SET_LED BRIGHTNESS=0", 1).unwrap();
    clk.sleep(Duration::from_millis(100));
    it.run_line(&m, "SET_LED BRIGHTNESS=1", 2).unwrap();
    clk.sleep(Duration::from_millis(100));
    near_half(duty(&m, &sim), "SET_LED 1, not Ready");

    // Ready: a long move, then the LED off; the line returns at once, the
    // LED changes when the move is over.
    it.run_line(&m, "M17", 3).unwrap();
    it.run_line(&m, "G28 X Y", 4).unwrap();
    it.run_line(&m, "G1 X120 Y30 F600", 5).unwrap();
    it.run_line(&m, "SET_LED BRIGHTNESS=0", 6).unwrap();
    clk.sleep(Duration::from_millis(500));
    near_half(duty(&m, &sim), "before the move is done");
    m.wait_idle().unwrap();
    clk.sleep(Duration::from_millis(200));
    assert_eq!(duty(&m, &sim), 0.0, "after the move");
    it.run_line(&m, "SET_LED BRIGHTNESS=1", 7).unwrap();
    m.wait_idle().unwrap();
    clk.sleep(Duration::from_millis(200));
    near_half(duty(&m, &sim), "SET_LED 1, queued");
    m.shutdown().unwrap();
}

/// `M106 P<n>` counts manual fans only: a bound fan (first in the config
/// here) is not P0, cannot be set by name, and is left alone by `M107`
/// and by the job end's "free fans off".
#[test]
fn m106_numbering_skips_bound_fans_and_job_end_leaves_them() {
    let mut text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    text = text.replace(
        "fan \"part\" output=\"main:FAN0\"",
        "fan \"bay\" output=\"main:FAN2\" { with-motors }\nfan \"part\" output=\"main:FAN0\"",
    );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gperiph-m106");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    let cfg = PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
            ],
            ..Default::default()
        },
    )
    .unwrap();
    let (m, _sim) = spawn(&cfg);
    let mut it = Interpreter::default();
    let clk = m.clock().clone();
    let duty_of = |m: &Machine, n: &str| m.fans().into_iter().find(|f| f.name == n).unwrap().duty;
    it.run_line(&m, "M17", 1).unwrap();
    clk.sleep(Duration::from_millis(600));
    assert_eq!(duty_of(&m, "bay"), 1.0, "motors enabled");
    it.run_line(&m, "M106 P0 S255", 2).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty_of(&m, "part"), 1.0, "P0 is the first manual fan");
    assert_eq!(duty_of(&m, "bay"), 1.0);
    let e = it.run_line(&m, "M106 P1 S255", 3).unwrap_err().to_string();
    assert!(e.contains("no such fan") && e.contains("part"), "{e}");
    it.run_line(&m, "M107 P0", 4).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty_of(&m, "part"), 0.0);
    assert_eq!(duty_of(&m, "bay"), 1.0, "M107 leaves the bound fan");
    assert!(m.set_fan("bay", 0.0).is_err());
    assert!(m.queue_fan("bay", 0.0).is_err());

    // Job end switches the free fans off and leaves the bound one.
    let job = Job::from_text(
        "t.gcode",
        "M106 S255\nG4 P100\n".to_string(),
        JobOptions::default(),
    );
    let r = job.run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    clk.sleep(Duration::from_millis(600));
    assert_eq!(duty_of(&m, "part"), 0.0, "free fan off at the job end");
    assert_eq!(duty_of(&m, "bay"), 1.0, "bound fan untouched");
    m.shutdown().unwrap();
}

/// `text` written as a config of its own and loaded.
fn load_text(test: &str, text: &str) -> Result<PrinterConfig, kiseki_config::Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gperiph-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    PrinterConfig::load(
        &p,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
}

fn fixture() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

/// The fixture's text with its `toolhead` node cut out.
fn cut_toolhead(text: &str) -> String {
    let at = text.find("toolhead \"t0\" {").unwrap();
    let end = at + text[at..].find("\n}\n").unwrap() + 3;
    format!("{}{}", &text[..at], &text[end..])
}

/// The toolhead block that `ks-printer check` suggests for a config of
/// the old form (role `e`, a top-level `extruder`) names the fan M106
/// without `P` drove before (the manual fan `part`, else the first manual
/// fan): pasted in, the config loads without a part-fan warning and
/// M106/M107 drive that fan.
#[test]
fn the_suggested_toolhead_block_keeps_the_part_fan() {
    // The old form, with the manual fan not named `part` and a bound fan
    // before it.
    let text = cut_toolhead(&fixture());
    let old =
        text.replace(
            "    z \"stepper-z\"\n",
            "    z \"stepper-z\"\n    e \"extruder\"\n",
        )
        .replace(
            "fan \"part\" output=\"main:FAN0\"",
            "fan \"bay\" output=\"main:FAN2\" { with-motors }\nfan \"fan0\" output=\"main:FAN0\"",
        ) + "extruder {\n    heater \"hotend\"\n}\n";
    let e = load_text("migrate-old", &old).unwrap_err().0;
    let help = e
        .iter()
        .find(|d| d.message == "kinematics: role `e` is gone: the extruder belongs to a toolhead")
        .and_then(|d| d.help.clone())
        .unwrap_or_else(|| panic!("{e:?}"));
    let block = help
        .strip_prefix("write `")
        .and_then(|h| h.strip_suffix("` and take `e` out of kinematics"))
        .unwrap_or_else(|| panic!("{help}"));
    assert_eq!(
        block,
        "toolhead \"t0\" { heater \"hotend\"; part-fan \"fan0\"; extruder { stepper \"extruder\" } }"
    );
    let migrated = old
        .replace("    e \"extruder\"\n", "")
        .replace("extruder {\n    heater \"hotend\"\n}\n", "")
        + block
        + "\n";
    let cfg = load_text("migrate-new", &migrated).unwrap();
    assert!(
        !cfg.warnings.iter().any(|w| w.message.contains("part-fan")),
        "{:?}",
        cfg.warnings
    );
    assert_eq!(cfg.part_fan(), Some("fan0"));
    let (m, _sim) = spawn(&cfg);
    let duty_of = |m: &Machine, n: &str| m.fans().into_iter().find(|f| f.name == n).unwrap().duty;
    let mut it = Interpreter::default();
    it.run_line(&m, "M106 S255", 1).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty_of(&m, "fan0"), 1.0);
    it.run_line(&m, "M107", 2).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(duty_of(&m, "fan0"), 0.0);
    m.shutdown().unwrap();
}

/// A toolhead with an extruder and no `part-fan` loads with a warning
/// naming the fan to write.
#[test]
fn a_toolhead_without_a_part_fan_warns() {
    let cfg = load_text(
        "no-part-fan",
        &fixture().replace("    part-fan \"part\"\n", ""),
    )
    .unwrap();
    let w = cfg
        .warnings
        .iter()
        .find(|w| {
            w.message == "toolhead `t0` names no `part-fan`: M106/M107 without `P` are refused"
        })
        .unwrap_or_else(|| panic!("{:?}", cfg.warnings));
    assert_eq!(
        w.help.as_deref(),
        Some("name its part-cooling fan: `part-fan \"part\"` in the toolhead (manual fans: part)")
    );
}

/// M106/M107 without `P` drive the toolhead's `part-fan` even when it is
/// neither the first manual fan nor named `part`; the others stay off.
#[test]
fn m106_without_p_drives_the_part_fan_not_the_first_manual_fan() {
    let text = fixture()
        .replace("    part-fan \"part\"\n", "    part-fan \"aux\"\n")
        .replace(
            "fan \"part\" output=\"main:FAN0\"",
            "fan \"part\" output=\"main:FAN0\"\nfan \"aux\" output=\"main:FAN2\"",
        );
    let cfg = load_text("m106-aux", &text).unwrap();
    assert_eq!(cfg.part_fan(), Some("aux"));
    let (m, _sim) = spawn(&cfg);
    let duty_of = |m: &Machine, n: &str| m.fans().into_iter().find(|f| f.name == n).unwrap().duty;
    let mut it = Interpreter::default();
    it.run_line(&m, "M106 S255", 1).unwrap();
    m.wait_idle().unwrap();
    assert_eq!((duty_of(&m, "aux"), duty_of(&m, "part")), (1.0, 0.0));
    it.run_line(&m, "M106 P0 S255", 2).unwrap();
    m.wait_idle().unwrap();
    it.run_line(&m, "M107", 3).unwrap();
    m.wait_idle().unwrap();
    assert_eq!((duty_of(&m, "aux"), duty_of(&m, "part")), (0.0, 1.0));
    m.shutdown().unwrap();
}
