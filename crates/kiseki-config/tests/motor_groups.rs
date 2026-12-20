// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups from the kinematics roles: inference, `group=`, the
//! errors and their scope (`docs/config.md`, "Motor groups").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{Diagnostic, Drives, Error, LoadOptions, PrinterConfig, Role};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
        include_dirs: vec![root().join("configs")],
        ..Default::default()
    }
}

fn load(test: &str, files: &[(&str, &str)]) -> Result<PrinterConfig, Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mg-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, t) in files {
        std::fs::write(dir.join(n), t).unwrap();
    }
    PrinterConfig::load(dir.join(files[0].0), &opts())
}

fn errors(test: &str, src: &str) -> Vec<Diagnostic> {
    match load(test, &[("p.kdl", src)]) {
        Ok(_) => panic!("{test}: expected errors"),
        Err(e) => {
            println!("{e}");
            e.0
        }
    }
}

/// The one error whose message starts with `start`; its full text.
fn the(e: &[Diagnostic], start: &str) -> (String, String) {
    let m: Vec<&Diagnostic> = e.iter().filter(|d| d.message.starts_with(start)).collect();
    assert_eq!(m.len(), 1, "{start}: {e:#?}");
    (m[0].message.clone(), m[0].help.clone().unwrap_or_default())
}

/// Two Z steppers on the SKR's Z and E sockets.
const TWO_Z: &str = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" sim=#true
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"
    y "stepper-y"
    z "z-left" "z-right"
}
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    run-current 0.5
}
stepper "stepper-y" motor="main:Y" {
    rotation-distance 40
    run-current 0.5
}
stepper "z-right" motor="main:E" {
    rotation-distance 8
    invert-direction #true
    run-current 0.5
}
stepper "z-left" motor="main:Z" {
    rotation-distance 8
    run-current 0.5
}
axis "x" {
    position-min 0
    position-max 200
    endstop "main:X-STOP" trigger="high"
    homing { direction "min"; speed 20; }
}
axis "y" {
    position-min 0
    position-max 200
    endstop "main:Y-STOP" trigger="high"
    homing { direction "min"; speed 20; }
}
axis "z" {
    position-min 0
    position-max 200
    endstop "main:Z-STOP" trigger="high"
    homing { direction "min"; speed 5; }
}
"#;

#[test]
fn a_role_of_several_steppers_is_a_group() {
    // The role names the higher motor first (E = 3 before Z = 2).
    let src = TWO_Z.replace("z \"z-left\" \"z-right\"", "z \"z-right\" \"z-left\"");
    assert_ne!(src, TWO_Z);
    let c = load("infer", &[("p.kdl", &src)]).unwrap();
    assert_eq!(c.motor_groups.len(), 1);
    let g = &c.motor_groups[0];
    assert_eq!((g.drives, g.device), (Drives::Axis(Role::Z), 0));
    let names: Vec<&str> = g
        .members()
        .iter()
        .map(|&i| c.steppers[i].name.as_str())
        .collect();
    // Leader first: the lowest motor index (Z = 2, E = 3), not the role's
    // or the stepper nodes' order.
    assert_eq!(names, ["z-left", "z-right"]);
    assert_eq!(g.mask(&c.steppers), 0b1100);
    // The inverted member, relative to the leader.
    assert_eq!(g.invert_mask(&c.steppers), 0b1000);
    // `group=#true` is the default, written out.
    let c = load(
        "explicit",
        &[(
            "p.kdl",
            &TWO_Z.replace("\"z-right\"\n}", "\"z-right\" group=#true\n}"),
        )],
    )
    .unwrap();
    assert_eq!(c.motor_groups.len(), 1);
    // Roles of one stepper are no group.
    assert!(
        c.motor_groups
            .iter()
            .all(|g| g.drives == Drives::Axis(Role::Z))
    );
}

#[test]
fn inversion_is_relative_to_the_leader() {
    // Both inverted: no member inverted relative to the leader.
    let src = TWO_Z.replace(
        "stepper \"z-left\" motor=\"main:Z\" {",
        "stepper \"z-left\" motor=\"main:Z\" {\n    invert-direction #true",
    );
    let c = load("inv-both", &[("p.kdl", &src)]).unwrap();
    assert_eq!(c.motor_groups[0].invert_mask(&c.steppers), 0);
    // The leader inverted, the member not: the member's bit.
    let src = src.replace(
        "    rotation-distance 8\n    invert-direction #true\n    run-current 0.5\n}\nstepper \"z-left\"",
        "    rotation-distance 8\n    run-current 0.5\n}\nstepper \"z-left\"",
    );
    let c = load("inv-leader", &[("p.kdl", &src)]).unwrap();
    assert!(
        c.steppers
            .iter()
            .find(|s| s.name == "z-left")
            .unwrap()
            .invert
    );
    assert_eq!(c.motor_groups[0].invert_mask(&c.steppers), 0b1000);
}

#[test]
fn opt_out_leaves_the_role_ungrouped_and_checked_as_before() {
    // Unequal microsteps per mm with the opt-out: valid, no group.
    let src = TWO_Z
        .replace("\"z-right\"\n}", "\"z-right\" group=#false\n}")
        .replace(
            "    rotation-distance 8\n    invert-direction #true",
            "    rotation-distance 4\n    invert-direction #true",
        );
    let c = load("optout", &[("p.kdl", &src)]).unwrap();
    assert!(c.motor_groups.is_empty());
}

#[test]
fn group_on_a_role_of_one_is_refused() {
    for v in ["#false", "#true"] {
        let e = errors(
            "one",
            &TWO_Z.replace("x \"stepper-x\"\n", &format!("x \"stepper-x\" group={v}\n")),
        );
        let (m, h) = the(&e, "kinematics role `x`");
        assert_eq!(m, "kinematics role `x`: `group=` on a role of one stepper");
        assert!(h.contains("remove `group=`"), "{h}");
    }
    let e = errors(
        "not-bool",
        &TWO_Z.replace("\"z-right\"\n}", "\"z-right\" group=1\n}"),
    );
    assert!(
        e.iter()
            .any(|d| d.message.contains("expected #true or #false"))
    );
}

#[test]
fn unequal_steps_per_mm_is_an_error_naming_every_member() {
    let src = TWO_Z.replace(
        "    rotation-distance 8\n    invert-direction #true",
        "    rotation-distance 4\n    microsteps 32\n    invert-direction #true",
    );
    let e = errors("unequal", &src);
    let (m, h) = the(&e, "kinematics role `z`");
    assert_eq!(
        m,
        "kinematics role `z`: its steppers form a motor group but step differently: \
         z-left 200 x 16 / 8 mm = 400 per mm; z-right 200 x 32 / 4 mm = 1600 per mm"
    );
    assert!(h.contains("or add `group=#false` to the role"), "{h}");
    // Different microsteps with equal microsteps per mm: one group.
    let src = TWO_Z.replace(
        "    rotation-distance 8\n    invert-direction #true",
        "    rotation-distance 16\n    microsteps 32\n    invert-direction #true",
    );
    let c = load("equal-rate", &[("p.kdl", &src)]).unwrap();
    assert_eq!(c.motor_groups.len(), 1);
}

/// Unequal rates that print alike (200 x 16 / 0.2 and 300 x 16 / 0.3: both
/// 16000 as f64, not as exact rationals of the f64 rotation distances) say
/// that they print alike but are not exactly equal.
#[test]
fn unequal_rates_that_print_alike_are_printed_in_full() {
    let src = TWO_Z
        .replace(
            "stepper \"z-left\" motor=\"main:Z\" {\n    rotation-distance 8",
            "stepper \"z-left\" motor=\"main:Z\" {\n    rotation-distance 0.2",
        )
        .replace(
            "    rotation-distance 8\n    invert-direction #true",
            "    rotation-distance 0.3\n    full-steps-per-rotation 300\n    invert-direction #true",
        );
    let e = errors("unequal-alike", &src);
    let (m, _) = the(&e, "kinematics role `z`");
    assert_eq!(
        m,
        "kinematics role `z`: its steppers form a motor group but step differently: \
         z-left 200 x 16 / 0.2 mm = 16000 per mm; z-right 300 x 16 / 0.3 mm = 16000 per mm \
         (rates that print alike are not exactly equal: a decimal rotation-distance such as 0.1 \
         is not exact in binary, so only members whose full-steps x microsteps / rotation-distance \
         are exactly equal share a stream)"
    );
}

/// A stepper named in two roles gets the "mapped twice" error only, not
/// a motor-group error about the role it is wrongly in.
#[test]
fn a_stepper_in_two_roles_is_only_that_error() {
    let src = TWO_Z.replace("    y \"stepper-y\"\n", "    y \"stepper-y\" \"z-right\"\n");
    assert_ne!(src, TWO_Z);
    let e = errors("two-roles", &src);
    assert!(
        e.iter().any(|d| d.message.contains("mapped twice")),
        "{e:#?}"
    );
    assert!(
        e.iter().all(|d| !d.message.contains("motor group")),
        "{e:#?}"
    );
}

const AUX: &str = r#"device "aux" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="aux" sim=#true
    jumper "X-DIAG" off
    jumper "Y-DIAG" off
    jumper "Z-DIAG" off
}
"#;

#[test]
fn a_group_on_two_devices_is_an_error_naming_both() {
    let src = format!(
        "{}{AUX}",
        TWO_Z.replace(
            "stepper \"z-right\" motor=\"main:E\"",
            "stepper \"z-right\" motor=\"aux:Z\""
        )
    );
    let e = errors("two-devices", &src);
    let (m, h) = the(&e, "kinematics role `z`");
    assert_eq!(
        m,
        "kinematics role `z`: its steppers form a motor group but are on devices `main` (z-left) and `aux` (z-right)"
    );
    assert!(h.starts_with("a motor group must be on one device"), "{h}");
    assert!(h.contains("or add `group=#false` to the role"), "{h}");
    // Opted out: valid as today.
    let c = load(
        "two-devices-optout",
        &[(
            "p.kdl",
            &src.replace("\"z-right\"\n}", "\"z-right\" group=#false\n}"),
        )],
    )
    .unwrap();
    assert!(c.motor_groups.is_empty());
}

#[test]
fn the_errors_hold_whatever_the_step_output() {
    let bad = TWO_Z.replace(
        "    rotation-distance 8\n    invert-direction #true",
        "    rotation-distance 4\n    invert-direction #true",
    );
    for out in ["burst", "precise-interrupt", "precise-ring"] {
        let src = bad.replace(
            "    jumper \"Z-DIAG\" off\n}",
            &format!("    jumper \"Z-DIAG\" off\n    firmware {{ step-output \"{out}\" }}\n}}"),
        );
        let e = errors(&format!("scope-{out}"), &src);
        the(
            &e,
            "kinematics role `z`: its steppers form a motor group but step differently",
        );
    }
}

#[test]
fn a_layer_restates_the_whole_role_line() {
    // `kinematics` merges by type; a role line is a leaf child, replaced
    // whole: `z group=#false` alone names no stepper.
    let top = "format-version 1\ninclude \"base.kdl\"\nkinematics {\n    z group=#false\n}\n";
    let e = match load("layer-bare", &[("p.kdl", top), ("base.kdl", TWO_Z)]) {
        Ok(_) => panic!("expected errors"),
        Err(e) => e.0,
    };
    assert!(
        e.iter().any(|d| d.message == "role `z` names no stepper"),
        "{e:#?}"
    );
    // Restated with the opt-out: no group; the other roles stay.
    let top = "format-version 1\ninclude \"base.kdl\"\nkinematics {\n    z \"z-left\" \"z-right\" group=#false\n}\n";
    let c = load("layer-optout", &[("p.kdl", top), ("base.kdl", TWO_Z)]).unwrap();
    assert!(c.motor_groups.is_empty());
    assert_eq!(c.steppers.len(), 4);
    // And back: a layer over an opted-out role restating it without.
    let base = TWO_Z.replace("\"z-right\"\n}", "\"z-right\" group=#false\n}");
    let top =
        "format-version 1\ninclude \"base.kdl\"\nkinematics {\n    z \"z-left\" \"z-right\"\n}\n";
    let c = load("layer-back", &[("p.kdl", top), ("base.kdl", &base)]).unwrap();
    assert_eq!(c.motor_groups.len(), 1);
}

#[test]
fn shipped_multi_motor_configs_carry_their_groups() {
    for (file, n) in [
        ("configs/printers/trident-manta-ebb36.kdl", 3),
        ("configs/machines/bigfoot.kdl", 3),
        ("configs/sim/corexy-4z-ebb36.kdl", 4),
    ] {
        let c = PrinterConfig::load(root().join(file), &opts()).unwrap();
        assert_eq!(c.motor_groups.len(), 1, "{file}");
        let g = &c.motor_groups[0];
        assert_eq!(
            (g.drives, g.members().len()),
            (Drives::Axis(Role::Z), n),
            "{file}"
        );
        let idx: Vec<u8> = g
            .members()
            .iter()
            .map(|&i| c.steppers[i].motor.index)
            .collect();
        assert!(idx.windows(2).all(|w| w[0] < w[1]), "{file}: {idx:?}");
    }
    for file in [
        "configs/printers/ender3-skr-mini-test-fixture.kdl",
        "configs/machines/deadender.kdl",
        "configs/machines/crankyfrank.kdl",
    ] {
        let c = PrinterConfig::load(root().join(file), &opts()).unwrap();
        assert!(c.motor_groups.is_empty(), "{file}");
    }
}

/// A toolhead extruder's `stepper` line of two or more steppers is a motor
/// group under the rules of a kinematics role, its messages naming the
/// extruder (the Trident with a second extruder motor on the Manta).
#[test]
fn an_extruder_of_two_steppers_is_a_group() {
    let two = |second: &str, line: &str| {
        format!(
            "format-version 1\ninclude \"printers/trident-manta-ebb36.kdl\"\n\
             stepper \"e2\" motor=\"{second}\" {{\n    rotation-distance 4.232\n    run-current 0.5\n    driver \"tmc2209\" sense-ohm=0.11\n}}\n\
             toolhead \"t0\" {{\n    extruder {{\n        {line}\n    }}\n}}\n"
        )
    };
    // On one device: a group, role E, labelled by the toolhead.
    let src = two("main:M6", "stepper \"e2\" \"e3\"")
        + "stepper \"e3\" motor=\"main:M7\" {\n    rotation-distance 4.232\n    run-current 0.5\n    driver \"tmc2209\" sense-ohm=0.11\n}\nremove stepper \"extruder\"\n";
    let c = load("extruder-group", &[("p.kdl", &src)]).unwrap();
    let g = c
        .motor_groups
        .iter()
        .find(|g| g.drives == Drives::Extruder { toolhead: 0 })
        .unwrap();
    assert_eq!(g.label, "`toolhead \"t0\" extruder`");
    assert_eq!(g.members().len(), 2);
    assert_eq!(c.extruder().unwrap().steppers.len(), 2);
    // group=#false: independent motors, noted as an opted-out group.
    let c = load(
        "extruder-group-optout",
        &[("p.kdl", &src.replace("\"e3\"\n", "\"e3\" group=#false\n"))],
    )
    .unwrap();
    assert!(
        c.motor_groups
            .iter()
            .all(|g| g.drives != Drives::Extruder { toolhead: 0 })
    );
    assert!(
        c.opted_out_groups
            .iter()
            .any(|g| g.drives == Drives::Extruder { toolhead: 0 })
    );
    // On two devices: the role's error, naming the extruder and its line.
    let e = errors(
        "extruder-group-two-devices",
        &two("main:M6", "stepper \"extruder\" \"e2\""),
    );
    let (m, h) = the(&e, "`toolhead \"t0\" extruder`");
    assert_eq!(
        m,
        "`toolhead \"t0\" extruder`: its steppers form a motor group but are on devices `main` (e2) and `tool` (extruder)"
    );
    assert!(
        h.contains("or add `group=#false` to the `stepper` line"),
        "{h}"
    );
}
