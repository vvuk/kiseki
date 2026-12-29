// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer config loader: the example printers, includes, and error cases.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::probing::ProbeHeight;
use kiseki_config::thermal::RUNAWAY_BOUNDS;
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
        ],
        ..Default::default()
    }
}

/// Writes `files` (name, text) into a fresh directory and loads the first.
fn load(test: &str, files: &[(&str, &str)]) -> Result<PrinterConfig, Error> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("config-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, t) in files {
        std::fs::write(dir.join(n), t).unwrap();
    }
    // The temporary configs name boards by bare id: found through
    // `--board-dir`, as a user would pass the board directory.
    PrinterConfig::load(
        dir.join(files[0].0),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
}

fn errors(test: &str, files: &[(&str, &str)]) -> Vec<Diagnostic> {
    match load(test, files) {
        Ok(_) => panic!("{test}: expected errors"),
        Err(e) => {
            println!("{e}");
            e.0
        }
    }
}

fn has(e: &[Diagnostic], msg: &str) -> bool {
    e.iter()
        .any(|d| d.message.contains(msg) || d.help.as_deref().is_some_and(|h| h.contains(msg)))
}

const MIN: &str = r#"format-version 1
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
    z "stepper-z"
}
stepper "stepper-x" motor="main:X" {
    rotation-distance 40
    run-current 0.5
}
stepper "stepper-y" motor="main:Y" {
    rotation-distance 40
    run-current 0.5
}
stepper "stepper-z" motor="main:Z" {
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
fn example_printers_load() {
    let c = PrinterConfig::load(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        &opts(),
    )
    .unwrap();
    println!("{}", c.summary());
    assert_eq!(c.kinematics.kind, KinematicsKind::Cartesian);
    assert_eq!(c.steppers.len(), 4);
    // Only the deliberate one: the stock "100k 3950" hotend thermistor is
    // modelled by its beta value alone.
    assert!(
        c.warnings
            .iter()
            .all(|w| w.message.contains("beta-only sensor model")),
        "{:?}",
        c.warnings
    );
    assert_eq!((c.heaters.len(), c.fans.len()), (2, 2));
    let x = c.extruder().unwrap();
    assert_eq!(
        c.steppers[x.steppers[0]].drives,
        Drives::Extruder { toolhead: 0 }
    );
    assert_eq!(
        (x.max_only_velocity, x.max_cross_section),
        (40.0, 4.0 * 0.4 * 0.4)
    );
    assert_eq!(c.kinematics.square_corner_velocity, 5.0);
    let x = &c.steppers[0];
    assert_eq!((x.motor.index, x.steps_per_mm()), (0, 80.0));
    assert_eq!(x.driver.as_ref().unwrap().sense_ohm, 0.11);
    assert_eq!(x.driver.as_ref().unwrap().address, 0);
    assert_eq!(c.steppers[1].driver.as_ref().unwrap().address, 2);
    let z = &c.steppers[2];
    assert_eq!(
        (z.motor.index, z.invert, z.steps_per_mm()),
        (2, false, 400.0)
    );
    assert_eq!(z.drives, Drives::Axis(Role::Z));
    // Z homes against the eddy probe (no endstop input).
    assert!(c.axis(Axis::Z).endstop.is_none());
    assert_eq!(c.axis(Axis::Z).eddy_probe.as_deref(), Some("eddy"));
    let h = c.axis(Axis::Z).homing.clone().unwrap();
    assert_eq!(
        (h.speed, h.second_speed, h.retract, h.xy),
        (5.0, None, 2.0, Some((117.5, 117.5)))
    );
    let p = c.eddy_probe.as_ref().unwrap();
    assert_eq!(
        (
            p.address,
            p.channel,
            p.rcount(),
            p.settlecount(),
            p.clock_dividers()
        ),
        (0x2A, 0, 3000, 750, 0x2001)
    );
    // Wired to EXP1.4 (PB8) / EXP1.5 (PB9): raw pins, which the firmware
    // must have been built for (`i2c-bus "@PB8,@PB9"`).
    assert!(matches!(
        &p.bus,
        eddy_probe::EddyProbeBusConfig::Pins { scl, sda } if scl == "PB8" && sda == "PB9"
    ));
    assert_eq!(
        p.wire_bus(),
        kiseki_proto::EddyProbeBus::Pins {
            scl: 0x18,
            sda: 0x19
        }
    );
    assert_eq!(p.calibration_xy, (117.5, 117.5));
    // No calibration is committed for the real machine.
    assert!(p.calibration.is_none());
    assert_eq!(
        p.calibration_problem,
        Some(eddy_probe::CalibrationProblem::Missing)
    );
    assert!(
        c.saved_data
            .ends_with("configs/printers/ender3-skr-mini-test-fixture.saved-data.kdl")
    );
    assert_eq!(
        c.devices[0].link.transport,
        Transport::UsbId {
            id: "replace-with-your-id".into()
        }
    );

    let c = PrinterConfig::load(root().join("configs/sim/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    println!("{}", c.summary());
    assert_eq!(c.kinematics.kind, KinematicsKind::CoreXy);
    assert_eq!(c.devices.len(), 2);
    assert_eq!(c.devices[1].link.kind, LinkClass::Can);
    assert_eq!(
        c.devices[1].link.transport,
        Transport::Can {
            interface: "can0".into(),
            id: "corexy-tool".into(),
            bitrate: 1_000_000
        }
    );
    assert_eq!(c.devices[1].link.device_id.as_deref(), Some("corexy-tool"));
    assert_eq!(
        c.devices[0].link.transport,
        Transport::UsbId {
            id: "corexy-main".into()
        }
    );
    let zs: Vec<&StepperConfig> = c
        .steppers
        .iter()
        .filter(|s| s.drives == Drives::Axis(Role::Z))
        .collect();
    assert_eq!(zs.len(), 4);
    let roles: Vec<(&str, Option<Role>)> = c
        .steppers
        .iter()
        .map(|s| (s.name.as_str(), s.drives.role()))
        .collect();
    assert_eq!(
        &roles[..2],
        &[("belt-a", Some(Role::A)), ("belt-b", Some(Role::B))]
    );
    // The Z probe on the EBB36 Probe header: index after the 3 inputs.
    let e = c.axis(Axis::Z).endstop.as_ref().unwrap();
    assert_eq!(
        (
            e.device,
            e.name.as_str(),
            e.index,
            e.active_high,
            e.min_duration_us
        ),
        (1, "Probe.1", 3, false, 100.0)
    );
    assert_eq!(
        (e.pull, e.pull_from_config, e.external_pull),
        (Pull::Up, true, Pull::Up)
    );
    assert_eq!(
        c.axis(Axis::Z).homing.as_ref().unwrap().xy,
        Some((150.0, 150.0))
    );
    assert_eq!(c.axis(Axis::X).homing.as_ref().unwrap().position, 300.0);
    // Two driver buses on the simulated board: addresses repeat per bus.
    assert_eq!(c.steppers[4].driver.as_ref().unwrap().address, 0);
}

/// Layering (docs/config.md "Includes"): an included node merges with the
/// including file's node of the same type and name; leaf children replace,
/// `remove` works at any depth and in file order.
#[test]
fn include_merge_remove() {
    let base = MIN
        .replace(
            "stepper \"stepper-z\" motor=\"main:Z\" {",
            "stepper \"z1\" motor=\"main:E\" {\n    rotation-distance 8\n    run-current 0.5\n}\nstepper \"stepper-z\" motor=\"main:Z\" {",
        )
        .replace("z \"stepper-z\"\n", "z \"stepper-z\" \"z1\"\n");
    let top = r#"format-version 1
include "base.kdl"
// Only the values that change.
kinematics {
    max-velocity 100
    z "stepper-z"
}
stepper "stepper-x" {
    rotation-distance 32
}
axis "x" {
    endstop "main:X-STOP" trigger="low"
    homing { speed 30; }
}
device "main" {
    remove jumper "Z-DIAG"
}
stepper "z1" {
    run-current 0.6
}
remove "stepper" z1
"#;
    let c = load("include", &[("top.kdl", top), ("base.kdl", &base)]).unwrap();
    assert_eq!(c.steppers.len(), 3);
    assert!(c.steppers.iter().all(|s| s.name != "z1"));
    let x = &c.steppers[0];
    assert_eq!(
        (x.name.as_str(), x.rotation_distance, x.motor.name.as_str()),
        ("stepper-x", 32.0, "X")
    );
    assert_eq!(x.driver.as_ref().unwrap().run_current, 0.5);
    assert_eq!(c.kinematics.kind, KinematicsKind::Cartesian);
    assert_eq!(
        (c.kinematics.max_velocity, c.kinematics.max_accel),
        (100.0, 2000.0)
    );
    // The axes take their defaults from the resolved kinematics node.
    assert_eq!(c.axis(Axis::X).max_velocity, 100.0);
    // `endstop` is a leaf: replaced whole; `homing` merges.
    let ax = c.axis(Axis::X);
    assert!(!ax.endstop.as_ref().unwrap().active_high);
    let h = ax.homing.as_ref().unwrap();
    assert_eq!((h.speed, h.direction), (30.0, Direction::Min));
    assert_eq!(ax.max, 200.0);
    // The removed jumper is no longer stated; a remove of a node this file
    // changed is a warning, at its line in top.kdl.
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("when jumper Z-DIAG is fitted")),
        "{:?}",
        c.warnings
    );
    let w = c
        .warnings
        .iter()
        .find(|w| w.message.contains("which this file changed above"))
        .unwrap();
    assert!(
        w.file.ends_with("top.kdl") && w.location == Some((21, 1)),
        "{w}"
    );

    // Remove then define: a new node, nothing of the included one.
    let top = "format-version 1\ninclude \"base.kdl\"\nremove axis \"x\"\naxis \"x\" {\n    position-min 0\n    position-max 150\n}\n";
    let c = load("include-redefine", &[("top.kdl", top), ("base.kdl", MIN)]).unwrap();
    assert_eq!(c.axis(Axis::X).max, 150.0);
    assert!(c.axis(Axis::X).endstop.is_none() && c.axis(Axis::X).homing.is_none());

    // A value of the including file is reported at its own line, though its
    // node merged into the included one.
    let top = "format-version 1\ninclude \"base.kdl\"\n\nstepper \"stepper-y\" {\n    rotation-distance -1\n}\n";
    let e = errors("include-where", &[("top.kdl", top), ("base.kdl", MIN)]);
    let d = e
        .iter()
        .find(|d| d.message.contains("rotation-distance"))
        .unwrap();
    assert!(
        d.file.ends_with("top.kdl") && d.location == Some((5, 5)),
        "{d}"
    );

    // Stale remove, include cycle, include after a node, missing file.
    let e = errors(
        "include-errors",
        &[
            (
                "a.kdl",
                "format-version 1\ninclude \"b.kdl\"\nremove \"stepper\" \"q\"\n",
            ),
            ("b.kdl", "format-version 1\ninclude \"a.kdl\"\n"),
        ],
    );
    assert!(has(&e, "`include` cycle"));
    let e = errors(
        "include-stale",
        &[
            (
                "a.kdl",
                "format-version 1\ninclude \"b.kdl\"\nremove \"stepper\" \"q\"\n",
            ),
            ("b.kdl", MIN),
        ],
    );
    assert!(
        has(&e, "cannot remove stepper \"q\": there is none here"),
        "{e:?}"
    );
    assert!(e[0].file.ends_with("a.kdl") && e[0].location == Some((3, 1)));
    let e = errors(
        "include-late",
        &[
            (
                "a.kdl",
                "format-version 1\naxis \"x\" { position-min 0; position-max 1; }\ninclude \"b.kdl\"\n",
            ),
            ("b.kdl", MIN),
        ],
    );
    assert!(has(&e, "`include` must come before"));
    let e = errors(
        "include-missing",
        &[("a.kdl", "format-version 1\ninclude \"nope.kdl\"\n")],
    );
    assert!(has(&e, "not found"));
    let e = errors(
        "remove-no-base",
        &[("a.kdl", "format-version 1\nremove \"stepper\" \"x\"\n")],
    );
    assert!(
        has(
            &e,
            "cannot remove stepper \"x\": there is no `stepper` here"
        ),
        "{e:?}"
    );
    // In one file, the same node twice merges like a second layer (K-863).
    let c = load(
        "twice",
        &[(
            "a.kdl",
            &format!("{MIN}stepper \"stepper-x\" {{ run-current 0.6; }}\n"),
        )],
    )
    .unwrap();
    assert_eq!(
        c.steppers
            .iter()
            .find(|s| s.name == "stepper-x")
            .unwrap()
            .driver
            .as_ref()
            .unwrap()
            .run_current,
        0.6
    );
}

/// Errors from checks made after the parse name the file and line that
/// wrote the value, not the included node's: a stepper current, a heater
/// limit, axis and homing values, a value taken out by `remove`, and a
/// changed `control` kind (review of K-805, findings 2 and 7).
#[test]
fn post_parse_errors_name_the_file_that_wrote_the_value() {
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let one = |test: &str, body: &str, msg: &str| -> Diagnostic {
        let top = format!("format-version 1\ninclude \"base.kdl\"\n{body}");
        let e = errors(test, &[("top.kdl", &top), ("base.kdl", &fixture)]);
        let d = e
            .into_iter()
            .find(|d| d.message.contains(msg))
            .unwrap_or_else(|| panic!("{test}: no `{msg}`"));
        assert!(d.file.ends_with("top.kdl"), "{test}: {d}");
        d
    };
    // Stepper: the override's run-current, above the base's max-current.
    let d = one(
        "spot-stepper",
        "stepper \"stepper-x\" {\n    max-current 0.8\n    run-current 0.9\n}\n",
        "run-current 0.9 A is above its max-current 0.8 A",
    );
    assert_eq!(d.location, Some((5, 5)), "{d}");
    // The limit written later than the value: the limit's line.
    let d = one(
        "spot-stepper-limit",
        "stepper \"stepper-x\" { max-current 0.3; }\n",
        "is above its max-current 0.3 A",
    );
    assert_eq!(d.location, Some((3, 23)), "{d}");
    // Thermal limit.
    let d = one(
        "spot-heater",
        "\nheater \"bed\" {\n    max-target 130\n}\n",
        "max-target 130 must be strictly below max-temp 120",
    );
    assert_eq!(d.location, Some((5, 5)), "{d}");
    // Axis and homing values.
    let d = one(
        "spot-axis",
        "axis \"x\" {\n    position-min 300\n}\n",
        "is not below position-max",
    );
    assert_eq!(d.location, Some((4, 5)), "{d}");
    // Both values in one file, in two blocks of one axis: the later line.
    let top = format!("{fixture}\naxis \"x\" {{\n    position-max -50\n}}\n");
    let e = errors("spot-one-file", &[("top.kdl", &top)]);
    let d = e
        .iter()
        .find(|d| d.message.contains("is not below position-max"))
        .unwrap_or_else(|| panic!("{e:?}"));
    let line = fixture.lines().count() + 3;
    assert_eq!(d.location, Some((line, 5)), "{d}");
    let d = one(
        "spot-homing",
        "axis \"y\" {\n    homing { speed 9000; }\n}\n",
        "homing speed 9000 is above the axis limit",
    );
    assert_eq!(d.location, Some((4, 14)), "{d}");
    // A value taken out by `remove`: the "needs" error is at the remove,
    // in the typed parse and in a check after it.
    let d = one(
        "spot-needs",
        "stepper \"stepper-x\" {\n    remove rotation-distance\n}\n",
        "needs `rotation-distance`",
    );
    assert_eq!(d.location, Some((4, 5)), "{d}");
    let d = one(
        "spot-needs-current",
        "stepper \"stepper-x\" {\n    remove run-current\n}\n",
        "needs `run-current`",
    );
    assert_eq!(d.location, Some((4, 5)), "{d}");
    // A changed control kind starts afresh: the error is about the new one
    // alone, not about the included kind's children.
    let top = "format-version 1\ninclude \"base.kdl\"\nheater \"bed\" {\n    control \"model\" { gain 1; }\n}\n";
    let e = errors("spot-control", &[("top.kdl", top), ("base.kdl", &fixture)]);
    assert!(
        has(&e, "needs `gain`, `time-constant` and `dead-time`") && !has(&e, "hysteresis"),
        "{e:?}"
    );
}

/// A board file's layering warning (a `remove` of a node it defined)
/// reaches the printer config's warnings.
#[test]
fn board_layering_warnings_reach_the_config() {
    let skr = std::fs::read_to_string(root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"))
        .unwrap();
    let my = "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard { name \"mine\"; }\noutput \"SPARE\" pin=\"PA8\"\nremove output \"SPARE\"\n";
    let c = load(
        "board-warning",
        &[
            ("p.kdl", &MIN.replace("btt-skr-mini-e3-v3.0", "my-skr")),
            ("my-skr.board.kdl", my),
            ("btt-skr-mini-e3-v3.0.board.kdl", &skr),
        ],
    )
    .unwrap();
    let w = c
        .warnings
        .iter()
        .find(|w| {
            w.message
                .contains("output \"SPARE\", which this file defined above")
        })
        .unwrap_or_else(|| panic!("{:?}", c.warnings));
    assert!(
        w.file.ends_with("my-skr.board.kdl") && w.location == Some((5, 1)),
        "{w}"
    );
    assert_eq!(c.devices[0].board.info.name, "mine");
}

#[test]
fn errors_have_locations_and_suggestions() {
    // Misspelt property, child and top-level node.
    let src = MIN
        .replace(
            "rotation-distance 40\n    run-current 0.5\n}",
            "rotation-distanse 40\n    run-current 0.5\n}",
        )
        .replace("max-accel 2000", "max-acel 2000")
        .replace("axis \"z\" {", "axes \"q\" {}\naxis \"z\" {");
    let e = errors("typos", &[("p.kdl", &src)]);
    assert!(has(&e, "did you mean `rotation-distance`?"));
    assert!(has(&e, "did you mean `max-accel`?"));
    assert!(has(&e, "did you mean `axis`?"));
    let d = e.iter().find(|d| d.message.contains("max-acel")).unwrap();
    assert_eq!(d.location, Some((10, 5)), "{d}");
    assert!(
        d.to_string()
            .contains("p.kdl:10:5: error: unknown node `max-acel`"),
        "{d}"
    );

    // Unknown device, unknown stepper resource, wrong resource kind.
    let e = errors(
        "refs",
        &[(
            "p.kdl",
            &MIN.replace("motor=\"main:X\"", "motor=\"mian:X\"")
                .replace("motor=\"main:Y\"", "motor=\"main:YY\"")
                .replace("motor=\"main:Z\"", "motor=\"main:HE0\""),
        )],
    );
    assert!(has(&e, "no device named `mian`"));
    assert!(has(&e, "did you mean `main`?"));
    assert!(has(&e, "board `btt-skr-mini-e3-v3.0` has no stepper `YY`"));
    assert!(has(&e, "did you mean `Y`?"));
    assert!(has(&e, "`main:HE0` is a heater, not a stepper"));

    // A missing `axis` node that a stepper moves is reported next to
    // another error too (the kinematics, not only an otherwise clean
    // config, decides it).
    let no_x = MIN.replace(
        "axis \"x\" {\n    position-min 0\n    position-max 200\n    endstop \"main:X-STOP\" trigger=\"high\"\n    homing { direction \"min\"; speed 20; }\n}\n",
        "",
    );
    assert!(!no_x.contains("axis \"x\""));
    let e = errors(
        "no-axis-x",
        &[(
            "p.kdl",
            &no_x.replacen("run-current 0.5", "run-current 9", 1),
        )],
    );
    assert!(has(&e, "run-current 9 A is above"), "{e:?}");
    assert!(has(&e, "no `axis \"x\"`"), "{e:?}");

    // Endstop: used pin, unknown input, fitted DIAG jumper.
    let e = errors(
        "endstops",
        &[(
            "p.kdl",
            &MIN.replace("main:X-STOP", "main:SPI1.4")
                .replace("main:Y-STOP", "main:Y-STPO")
                .replace("jumper \"Z-DIAG\" off", "jumper \"Z-DIAG\" on"),
        )],
    );
    assert!(has(&e, "(PA5) is used on-board"), "{e:?}");
    assert!(has(&e, "did you mean `Y-STOP`?"));
    assert!(has(&e, "through jumper Z-DIAG, which is fitted"));
    // Jumper position not stated: a warning.
    let c = load(
        "jumper-warning",
        &[("p.kdl", &MIN.replace("    jumper \"X-DIAG\" off\n", ""))],
    )
    .unwrap();
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("when jumper X-DIAG is fitted"))
    );

    // Driver current.
    let e = errors(
        "current",
        &[(
            "p.kdl",
            &MIN.replacen("    run-current 0.5\n", "", 1).replacen(
                "run-current 0.5",
                "run-current 0.9\n    max-current 0.8",
                1,
            ),
        )],
    );
    assert!(has(&e, "stepper `stepper-x` needs `run-current`"));
    assert!(has(&e, "run-current 0.9 A is above its max-current 0.8 A"));

    // Same motor twice, unmapped stepper, unsupported node.
    let src = MIN.replace("motor=\"main:Y\"", "motor=\"main:X\"")
        + "stepper \"left\" motor=\"main:E\" { rotation-distance 8; }\n";
    let e = errors("misc", &[("p.kdl", &src)]);
    assert!(has(&e, "already used by stepper `stepper-x`"));
    assert!(has(&e, "stepper `left` drives no role"));
    let e = errors("probe", &[("p.kdl", &format!("{MIN}macro \"P\" {{}}\n"))]);
    assert!(has(&e, "gcode-macro"), "{e:?}");
    // A probe needs its bus and chip.
    let e = errors(
        "eddy_probe2",
        &[("p.kdl", &format!("{MIN}eddy-probe \"p\" {{}}\n"))],
    );
    assert!(has(&e, "needs its I2C bus"), "{e:?}");
    assert!(has(&e, "needs `chip`"), "{e:?}");

    // Links.
    let e = errors(
        "links",
        &[(
            "p.kdl",
            &MIN.replace("link \"usb\" sim=#true", "link \"usbb\" path=\"/dev/x\""),
        )],
    );
    assert!(has(&e, "has no link `usbb`"));
    assert!(has(&e, "did you mean `usb`?"));
    let e = errors(
        "link-path",
        &[(
            "p.kdl",
            &MIN.replace("link \"usb\" sim=#true", "link \"usb\" interface=\"can0\""),
        )],
    );
    assert!(has(&e, "it takes `path=`"));
    assert!(has(&e, "needs `path=`"));
    // Unknown board, with a suggestion.
    let e = errors(
        "board",
        &[(
            "p.kdl",
            &MIN.replace("btt-skr-mini-e3-v3.0", "btt-skr-mini-e3-v3"),
        )],
    );
    assert!(has(&e, "board `btt-skr-mini-e3-v3` not found"));
    assert!(has(&e, "did you mean `btt-skr-mini-e3-v3.0`?"));

    // Value ranges and homing consistency.
    let src = MIN
        .replace(
            "rotation-distance 8",
            "rotation-distance -8\n    microsteps 12",
        )
        .replace(
            "homing { direction \"min\"; speed 5; }",
            "homing { direction \"up\"; speed 5; }",
        )
        .replace(
            "homing { direction \"min\"; speed 20; }\n}\naxis \"y\"",
            "homing { direction \"min\"; speed 500; position 300; }\n}\naxis \"y\"",
        );
    let e = errors("values", &[("p.kdl", &src)]);
    assert!(has(&e, "`rotation-distance` must be a positive number"));
    assert!(has(&e, "microsteps 12 is not supported"));
    assert!(has(&e, "unknown value \"up\""));
    let src = MIN.replace(
        "homing { direction \"min\"; speed 20; }\n}\naxis \"y\"",
        "homing { direction \"min\"; speed 500; position 300; }\n}\naxis \"y\"",
    );
    let e = errors("homing", &[("p.kdl", &src)]);
    assert!(has(&e, "homing position 300 is outside 0..200"));
    assert!(has(&e, "homing speed 500 is above the axis limit 200 mm/s"));

    // Syntax error with location.
    let e = errors(
        "syntax",
        &[("p.kdl", "format-version 1\ndevice \"main\" {\n")],
    );
    assert!(e[0].location.is_some());
    assert!(has(&e, "KDL v2 syntax"));
}

#[test]
fn host_loss_timeout() {
    let c = load("hlt-default", &[("p.kdl", MIN)]).unwrap();
    assert_eq!(
        c.devices[0].host_loss_timeout,
        HostLossTimeout::Millis(5_000)
    );
    let with = |v: &str| {
        MIN.replace(
            "    jumper \"X-DIAG\" off\n",
            &format!("    jumper \"X-DIAG\" off\n    host-loss-timeout {v}\n"),
        )
    };
    let c = load("hlt-secs", &[("p.kdl", &with("2.5"))]).unwrap();
    assert_eq!(
        c.devices[0].host_loss_timeout,
        HostLossTimeout::Millis(2_500)
    );
    let c = load("hlt-off", &[("p.kdl", &with("\"off\""))]).unwrap();
    assert_eq!(c.devices[0].host_loss_timeout, HostLossTimeout::Off);
    assert!(c.summary().contains("host-loss timeout off"));
    let e = errors("hlt-small", &[("p.kdl", &with("0.5"))]);
    assert!(has(&e, "outside 1 s to 86400 s"));
    let e = errors("hlt-big", &[("p.kdl", &with("100000"))]);
    assert!(has(&e, "outside 1 s to 86400 s"));
    let e = errors("hlt-word", &[("p.kdl", &with("\"never\""))]);
    assert!(has(&e, "expected seconds or \"off\""));
}

#[test]
fn review_checks() {
    // Insane ranges.
    let e = errors(
        "ranges",
        &[(
            "p.kdl",
            &MIN.replace("rotation-distance 40", "rotation-distance 1e-300")
                .replacen("position-max 200\n", "position-max 1e300\n", 1),
        )],
    );
    assert!(has(
        &e,
        "`rotation-distance` must be a positive number up to 10000 and at least 0.001"
    ));
    assert!(has(&e, "`position-max` 1e300 is outside -100000..=100000"));
    // Run current above what the driver can do with the board's 0.11 Ohm.
    let e = errors(
        "hw-current",
        &[(
            "p.kdl",
            &MIN.replacen("run-current 0.5", "run-current 2.0", 1),
        )],
    );
    assert!(has(&e, "above the TMC2209's 1.768 A"), "{e:?}");
    assert!((tmc2209_max_current(0.11) - 1.768).abs() < 1e-3);
    // xy-position for Z homing outside the X/Y limits.
    let e = errors(
        "xy",
        &[(
            "p.kdl",
            &MIN.replace(
                "homing { direction \"min\"; speed 5; }",
                "homing { direction \"min\"; speed 5; xy-position 1500 -150; }",
            ),
        )],
    );
    assert!(has(&e, "xy-position X 1500 is outside the X limits 0..200"));
    assert!(has(&e, "xy-position Y -150 is outside the Y limits 0..200"));
    // A bad link does not cascade into "no device named" for every stepper.
    let e = errors(
        "cascade",
        &[(
            "p.kdl",
            &MIN.replace("link \"usb\" sim=#true", "link \"usbb\" sim=#true"),
        )],
    );
    assert!(has(&e, "has no link `usbb`"));
    assert!(!has(&e, "no device named"), "{e:?}");
    // The simulator-only board is marked and the summary prints the link plainly.
    let c = PrinterConfig::load(root().join("configs/sim/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    assert!(c.devices[0].board.info.simulated);
    assert!(!c.devices[1].board.info.simulated);
    let sum = c.summary();
    assert!(
        sum.contains("link can (CAN can0 device `corexy-tool`)"),
        "{sum}"
    );
    assert!(!sum.contains("Serial {"), "{sum}");
}

#[test]
fn mutated_configs_never_panic() {
    // Cheap fuzz: random edits of the example configs must give errors or
    // a config, never a panic.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-fuzz");
    std::fs::create_dir_all(&dir).unwrap();
    let toks = [
        "\"",
        "{",
        "}",
        "#true",
        "#nan",
        "#inf",
        "-#inf",
        "0",
        "-1",
        "1e400",
        "99999999999999999999",
        "\\",
        "/*",
        "*/",
        "//",
        ";",
        "=",
        "include",
        "remove",
        "stepper",
        "axis",
        "main:X",
        "\n",
        " ",
        "r#\"",
        "\"#",
        "\u{0}",
        "\u{e9}",
        "z9",
        "-0",
        "1_000",
        "0x10",
        "microsteps",
        "1e-300",
    ];
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |m: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m.max(1) as u64) as usize
    };
    for which in [
        "configs/printers/ender3-skr-mini-test-fixture.kdl",
        "configs/sim/corexy-4z-ebb36.kdl",
    ] {
        let src: Vec<char> = std::fs::read_to_string(root().join(which))
            .unwrap()
            .chars()
            .collect();
        for _ in 0..150 {
            let mut b = src.clone();
            for _ in 0..(1 + next(4)) {
                let p = next(b.len());
                match next(4) {
                    0 => {
                        b.remove(p);
                    }
                    1 => {
                        for (k, c) in toks[next(toks.len())].chars().enumerate() {
                            b.insert((p + k).min(b.len()), c);
                        }
                    }
                    2 => {
                        let q = next(b.len());
                        b.swap(p, q);
                    }
                    _ => {
                        let e = (p + next(40)).min(b.len());
                        b.drain(p..e);
                    }
                }
            }
            let f = dir.join("p.kdl");
            std::fs::write(&f, b.into_iter().collect::<String>()).unwrap();
            let mut o = opts();
            o.board_dirs.push(root().join("configs/sim"));
            let _ = PrinterConfig::load(&f, &o);
        }
    }
}

#[test]
fn stepper_role_mapping() {
    // Free names; several steppers per role.
    let src = MIN
        .replace("stepper \"stepper-x\"", "stepper \"left-belt\"")
        .replace("x \"stepper-x\"\n", "x \"left-belt\"\n")
        .replace(
            "stepper \"stepper-z\" motor=\"main:Z\" {",
            "stepper \"z-right\" motor=\"main:E\" {\n    rotation-distance 8\n    run-current 0.5\n}\nstepper \"stepper-z\" motor=\"main:Z\" {",
        )
        .replace("z \"stepper-z\"\n", "z \"stepper-z\" \"z-right\"\n");
    let c = load("roles", &[("p.kdl", &src)]).unwrap();
    let r: Vec<(&str, Role)> = c
        .steppers
        .iter()
        .filter_map(|s| Some((s.name.as_str(), s.drives.role()?)))
        .collect();
    assert_eq!(
        r,
        [
            ("left-belt", Role::X),
            ("stepper-y", Role::Y),
            ("z-right", Role::Z),
            ("stepper-z", Role::Z)
        ]
    );
    // Errors: unknown stepper (did you mean), twice, missing role, wrong
    // role for the kinematics, endstop on a stepper.
    let e = errors(
        "roles-bad",
        &[(
            "p.kdl",
            &MIN.replace("y \"stepper-y\"\n", "y \"stepper-yy\"\n"),
        )],
    );
    assert!(has(
        &e,
        "kinematics role `y`: no stepper named `stepper-yy`"
    ));
    assert!(has(&e, "did you mean `stepper-y`?"));
    assert!(has(&e, "stepper `stepper-y` drives no role"));
    let e = errors(
        "roles-twice",
        &[(
            "p.kdl",
            &MIN.replace("y \"stepper-y\"\n", "y \"stepper-y\" \"stepper-x\"\n"),
        )],
    );
    assert!(has(
        &e,
        "stepper `stepper-x` is mapped twice (by kinematics role `x` and by kinematics role `y`)"
    ));
    let e = errors(
        "roles-missing",
        &[("p.kdl", &MIN.replace("z \"stepper-z\"\n", ""))],
    );
    assert!(has(&e, "Cartesian kinematics needs role `z`"));
    assert!(has(&e, "e.g. `z \"stepper-z\"`"));
    let e = errors(
        "roles-kind",
        &[(
            "p.kdl",
            &MIN.replace("x \"stepper-x\"\n", "a \"stepper-x\"\n"),
        )],
    );
    assert!(has(&e, "Cartesian kinematics has no role `a`"));
    let e = errors(
        "roles-corexy",
        &[("p.kdl", &MIN.replace("\"cartesian\"", "\"corexy\""))],
    );
    assert!(has(&e, "CoreXy kinematics has no role `x`"));
    assert!(has(&e, "a: belt motor moving x + y"));
    assert!(has(&e, "CoreXy kinematics needs role `a`"));
    let e = errors(
        "stepper-endstop",
        &[(
            "p.kdl",
            &MIN.replacen(
                "run-current 0.5\n}",
                "run-current 0.5\n    endstop \"main:X-STOP\" trigger=\"high\"\n}",
                1,
            ),
        )],
    );
    assert!(has(
        &e,
        "stepper `stepper-x`: endstops belong to the axis now"
    ));
    let e = errors(
        "homing-no-endstop",
        &[(
            "p.kdl",
            &MIN.replace("    endstop \"main:Y-STOP\" trigger=\"high\"\n", ""),
        )],
    );
    assert!(has(&e, "axis Y has `homing` but no `endstop`"));
}

#[test]
fn emergency_stop_buttons() {
    let with = |line: &str| format!("{MIN}\n{line}\n");
    let src = with("emergency-stop \"knob\" input=\"main:EXP1.3\" trigger=\"high\" pull=\"up\"");
    let c = load("stop", &[("p.kdl", &src)]).unwrap();
    let [b] = &c.emergency_stops[..] else {
        panic!("{:?}", c.emergency_stops);
    };
    assert_eq!((b.name.as_str(), b.input.name.as_str()), ("knob", "EXP1.3"));
    assert_eq!((b.input.pull, b.input.active_high), (Pull::Up, true));
    assert!(
        c.summary().contains("emergency stop `knob`: main:EXP1.3"),
        "{}",
        c.summary()
    );
    // Nothing pulls the line: a warning.
    let src = with("emergency-stop \"knob\" input=\"main:EXP1.3\" trigger=\"high\"");
    let c = load("stop-float", &[("p.kdl", &src)]).unwrap();
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("emergency-stop `EXP1.3` has no pull")),
        "{:?}",
        c.warnings
    );
    // An endstop's pin, no level, no such input.
    for (line, want) in [
        (
            "emergency-stop \"knob\" input=\"main:Z-STOP\" trigger=\"high\"",
            "is used twice: by the emergency stop button `knob` and by the endstop of axis Z",
        ),
        ("emergency-stop \"knob\" input=\"main:EXP1.3\"", "trigger"),
        (
            "emergency-stop \"knob\" input=\"main:NOPE\" trigger=\"low\"",
            "emergency-stop `main:NOPE`",
        ),
    ] {
        let e = errors("stop-bad", &[("p.kdl", &with(line))]);
        assert!(has(&e, want), "{line}: {e:?}");
    }
}

#[test]
fn endstop_inputs_and_pulls() {
    // Header pin, raw pin alias, pull override and board default.
    let src = MIN
        .replace(
            "main:Z-STOP\" trigger=\"high\"",
            "main:@PC14\" trigger=\"low\"",
        )
        .replace(
            "main:Y-STOP\" trigger=\"high\"",
            "main:EXP1.3\" trigger=\"low\" pull=\"down\"",
        );
    let c = load("pins", &[("p.kdl", &src)]).unwrap();
    let z = c.axis(Axis::Z).endstop.clone().unwrap();
    assert_eq!(
        (z.pull, z.pull_from_config, z.external_pull),
        (Pull::Up, false, Pull::None)
    );
    let y = c.axis(Axis::Y).endstop.clone().unwrap();
    assert_eq!((y.pull, y.pull_from_config), (Pull::Down, true));
    assert!(
        c.summary().contains("pull up (board default)"),
        "{}",
        c.summary()
    );
    // Floating input: a warning.
    let c = load(
        "float",
        &[(
            "p.kdl",
            &MIN.replace(
                "main:Z-STOP\" trigger=\"high\"",
                "main:EXP1.3\" trigger=\"low\"",
            ),
        )],
    )
    .unwrap();
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("an open switch floats"))
    );
    // Errors: pull against the board's pull-up, input twice, not an input,
    // not broken out, bad pull word.
    // Against the board's resistor: allowed with a warning (a divider).
    let c = load(
        "pull-fight",
        &[(
            "p.kdl",
            &MIN.replace(
                "main:X-STOP\" trigger=\"high\"",
                "main:X-STOP\" trigger=\"high\" pull=\"down\"",
            ),
        )],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).endstop.as_ref().unwrap().pull, Pull::Down);
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("they form a divider")),
        "{:?}",
        c.warnings
    );
    let e = errors(
        "input-twice",
        &[("p.kdl", &MIN.replace("main:Y-STOP", "main:X-STOP"))],
    );
    assert!(
        has(&e, "MCU pin PC0 of device `main` is used twice"),
        "{e:?}"
    );
    let e = errors(
        "not-input",
        &[("p.kdl", &MIN.replace("main:Y-STOP", "main:HE0"))],
    );
    assert!(has(&e, "`HE0` is a heater, not an input"));
    let e = errors(
        "raw-hidden",
        &[("p.kdl", &MIN.replace("main:Y-STOP", "main:@PE9"))],
    );
    assert!(has(&e, "is not broken out on any header or input"));
    let e = errors(
        "pull-word",
        &[(
            "p.kdl",
            &MIN.replace(
                "main:Y-STOP\" trigger=\"high\"",
                "main:Y-STOP\" trigger=\"high\" pull=\"weak\"",
            ),
        )],
    );
    assert!(has(&e, "unknown value \"weak\""), "{e:?}");
}

#[test]
fn single_approach_homing() {
    let src = MIN.replace(
        "homing { direction \"min\"; speed 20; }\n}\naxis \"y\"",
        "homing { direction \"min\"; speed 20; second-approach #false; }\n}\naxis \"y\"",
    );
    let c = load("single", &[("p.kdl", &src)]).unwrap();
    assert_eq!(c.axis(Axis::X).homing.as_ref().unwrap().second_speed, None);
    assert_eq!(
        c.axis(Axis::Y).homing.as_ref().unwrap().second_speed,
        Some(4.0)
    );
    assert!(c.summary().contains("single approach"), "{}", c.summary());
    // `#true` is the default; `second-speed` with `#false` is an error.
    let c = load(
        "single-true",
        &[(
            "p.kdl",
            &MIN.replacen("speed 20; }", "speed 20; second-approach #true; }", 1),
        )],
    )
    .unwrap();
    assert_eq!(
        c.axis(Axis::X).homing.as_ref().unwrap().second_speed,
        Some(4.0)
    );
    let e = errors(
        "single-both",
        &[(
            "p.kdl",
            &MIN.replacen(
                "speed 20; }",
                "speed 20; second-speed 2; second-approach #false; }",
                1,
            ),
        )],
    );
    assert!(has(&e, "`second-speed` with `second-approach #false`"));
}

/// `homing { hop }`: signed, below the axis travel. By default 5 mm for a Z
/// that homes to `min`, at most half its travel; 0 for every other axis.
#[test]
fn homing_hop() {
    let c = load("hop-none", &[("p.kdl", MIN)]).unwrap();
    let hop = |c: &PrinterConfig, a| {
        let h = c.axis(a).homing.as_ref().unwrap();
        (h.hop, h.hop_set)
    };
    assert_eq!(hop(&c, Axis::Z), (5.0, false));
    assert_eq!(hop(&c, Axis::X), (0.0, false));
    assert_eq!(hop(&c, Axis::Y), (0.0, false));
    for (travel, want) in [(12.0, 5.0), (10.0, 5.0), (9.0, 4.5), (0.5, 0.25)] {
        for (d, want) in [(Direction::Min, want), (Direction::Max, 0.0)] {
            assert_eq!(kiseki_config::default_hop(Axis::Z, d, travel), want);
        }
    }
    let z = |hop: &str| MIN.replace("speed 5; }", &format!("speed 5; hop {hop}; }}"));
    let c = load("hop-zero", &[("p.kdl", &z("0"))]).unwrap();
    assert_eq!(hop(&c, Axis::Z), (0.0, true));
    let c = load("hop-up", &[("p.kdl", &z("5"))]).unwrap();
    assert_eq!(hop(&c, Axis::Z), (5.0, true));
    assert_eq!(c.axis(Axis::Z).homing.as_ref().unwrap().hop, 5.0);
    assert_eq!(c.axis(Axis::X).homing.as_ref().unwrap().hop, 0.0);
    let c = load("hop-down", &[("p.kdl", &z("-2.5"))]).unwrap();
    assert_eq!(c.axis(Axis::Z).homing.as_ref().unwrap().hop, -2.5);
    for (n, v) in [("hop-travel", "200"), ("hop-travel-neg", "-250")] {
        let e = errors(n, &[("p.kdl", &z(v))]);
        assert!(has(&e, "is longer than the travel 200 mm"), "{v}");
    }
    let e = errors("hop-text", &[("p.kdl", &z("\"up\""))]);
    assert!(!e.is_empty());
    // On X as on any axis; and with eddy-probe homing (the Sovol Zero's).
    let c = load(
        "hop-x",
        &[(
            "p.kdl",
            &MIN.replacen("speed 20; }", "speed 20; hop -3; }", 1),
        )],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).homing.as_ref().unwrap().hop, -3.0);
    let c = PrinterConfig::load(root().join("configs/printers/sovol-zero.kdl"), &opts()).unwrap();
    assert_eq!(c.axis(Axis::Z).homing.as_ref().unwrap().hop, 5.0);
}

/// `homing { xy-speed }`: Z with `xy-position` only; unset, the slower of
/// X's and Y's homing speeds; the acceleration the smaller of their homing
/// accelerations.
#[test]
fn homing_xy_speed() {
    let src = MIN
        .replacen(
            "homing { direction \"min\"; speed 20; }",
            "homing { direction \"min\"; speed 30; accel 500; }",
            1,
        )
        .replace(
            "homing { direction \"min\"; speed 5; }",
            "homing { direction \"min\"; speed 5; xy-position 100 100; }",
        );
    let c = load("xy-speed-default", &[("p.kdl", &src)]).unwrap();
    let h = c.axis(Axis::Z).homing.clone().unwrap();
    assert_eq!((h.xy_speed, h.xy_accel), (20.0, 500.0));
    let set = src.replace("xy-position 100 100;", "xy-position 100 100; xy-speed 80;");
    let c = load("xy-speed-set", &[("p.kdl", &set)]).unwrap();
    let h = c.axis(Axis::Z).homing.clone().unwrap();
    assert_eq!((h.xy_speed, h.xy_accel), (80.0, 500.0));
    // No `xy-position`: none.
    let c = load("xy-speed-none", &[("p.kdl", MIN)]).unwrap();
    assert_eq!(c.axis(Axis::Z).homing.as_ref().unwrap().xy_speed, 0.0);
    let e = errors(
        "xy-speed-no-xy",
        &[(
            "p.kdl",
            &MIN.replace("speed 5; }", "speed 5; xy-speed 50; }"),
        )],
    );
    assert!(has(&e, "only for homing Z, with `xy-position`"));
    assert!(has(&e, "add `xy-position`, or remove `xy-speed`"));
    let e = errors(
        "xy-speed-on-x",
        &[(
            "p.kdl",
            &MIN.replacen("speed 20; }", "speed 20; xy-speed 50; }", 1),
        )],
    );
    assert!(has(&e, "axis X: `xy-speed`"));
    let e = errors(
        "xy-speed-zero",
        &[("p.kdl", &set.replace("xy-speed 80", "xy-speed 0"))],
    );
    assert!(!e.is_empty());
}

#[test]
fn machine_settings() {
    let c = load("machine-default", &[("p.kdl", MIN)]).unwrap();
    assert_eq!(c.machine.faulted_release, Some(FAULTED_RELEASE_DEFAULT));
    assert_eq!(FAULTED_RELEASE_DEFAULT.as_secs(), 600);
    assert!(c.machine.realtime_priority);
    let c = load(
        "machine-set",
        &[("p.kdl", &format!("{MIN}machine {{\n    faulted-release-timeout 2.5\n    realtime-priority #false\n}}\n"))],
    )
    .unwrap();
    assert_eq!(
        c.machine.faulted_release,
        Some(std::time::Duration::from_millis(2500))
    );
    assert!(!c.machine.realtime_priority);
    assert!(
        c.summary().contains("release drivers after 2.5 s Faulted"),
        "{}",
        c.summary()
    );
    let c = load(
        "machine-off",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ faulted-release-timeout \"off\"; }}\n"),
        )],
    )
    .unwrap();
    assert_eq!(c.machine.faulted_release, None);
    let e = errors(
        "machine-bad",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ faulted-release-timeout 0.2; realtime \"yes\"; }}\n"),
        )],
    );
    assert!(has(
        &e,
        "faulted-release-timeout 0.2 s is outside 1 s to 86400 s"
    ));
    assert!(has(&e, "unknown node `realtime` in `machine`"));
}

#[test]
fn idle_timeout_setting() {
    // Default: no idle timeout (user decision 2026-12-02).
    let c = load("idle-default", &[("p.kdl", MIN)]).unwrap();
    assert_eq!(c.machine.idle_timeout, None);
    assert!(c.summary().contains("no idle release,"), "{}", c.summary());
    let c = load(
        "idle-set",
        &[("p.kdl", &format!("{MIN}machine {{ idle-timeout 1800; }}\n"))],
    )
    .unwrap();
    assert_eq!(
        c.machine.idle_timeout,
        Some(std::time::Duration::from_secs(1800))
    );
    assert!(
        c.summary().contains("idle release after 1800 s"),
        "{}",
        c.summary()
    );
    let c = load(
        "idle-off",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ idle-timeout \"off\"; }}\n"),
        )],
    )
    .unwrap();
    assert_eq!(c.machine.idle_timeout, None);
    let e = errors(
        "idle-bad",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ idle-timeout 100000; }}\n"),
        )],
    );
    assert!(has(&e, "idle-timeout 100000 s is outside 1 s to 86400 s"));
    let e = errors(
        "idle-word",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ idle-timeout \"never\"; }}\n"),
        )],
    );
    assert!(has(&e, "expected seconds or \"off\", found \"never\""));
}

#[test]
fn the_api_password() {
    // Default: on, "kiseki".
    let c = load("password-default", &[("p.kdl", MIN)]).unwrap();
    let p = c.machine.password.as_ref().unwrap();
    assert!(p.is_default());
    assert_eq!(p.credential(), kiseki_api::password_credential("kiseki"));
    let c = load(
        "password-set",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ password \"hunter2\"; }}\n"),
        )],
    )
    .unwrap();
    let p = c.machine.password.as_ref().unwrap();
    assert!(!p.is_default());
    assert_eq!(p.credential(), kiseki_api::password_credential("hunter2"));
    // Neither the text nor the credential is in Debug.
    let d = format!("{c:?}");
    assert!(!d.contains("hunter2") && !d.contains(p.credential()));
    let c = load(
        "password-off",
        &[("p.kdl", &format!("{MIN}machine {{ password #false; }}\n"))],
    )
    .unwrap();
    assert_eq!(c.machine.password, None);
    for (tag, v, msg) in [
        ("password-empty", "\"\"", "the password is empty"),
        ("password-space", "\" x\"", "starts or ends with a space"),
        ("password-tab", "\"x\\t\"", "starts or ends with a space"),
        (
            "password-hex-upper",
            "\"0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef\"",
            "looks like an API token",
        ),
        ("password-true", "#true", "expected a password or #false"),
        (
            "password-hex",
            "\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"",
            "looks like an API token",
        ),
    ] {
        let e = errors(
            tag,
            &[("p.kdl", &format!("{MIN}machine {{ password {v}; }}\n"))],
        );
        assert!(has(&e, msg), "{tag}: {e:?}");
    }
    // Review finding 5: a Unicode space is kept by every client (only
    // ASCII spaces are dropped), so the config takes it as it is.
    let c = load(
        "password-feff",
        &[(
            "p.kdl",
            &format!("{MIN}machine {{ password \"\\u{{feff}}pw\"; }}\n"),
        )],
    )
    .unwrap();
    assert_eq!(
        c.machine.password.as_ref().unwrap().credential(),
        kiseki_api::credential("\u{feff}pw")
    );
}

#[test]
fn unmapped_stepper_hint_names_the_missing_role() {
    let src = MIN.replace("    y \"stepper-y\"\n", "");
    let e = errors("hint-missing", &[("p.kdl", &src)]);
    let d = e
        .iter()
        .find(|d| d.message.contains("stepper `stepper-y` drives no role"))
        .unwrap();
    assert!(
        d.help
            .as_deref()
            .unwrap()
            .contains("role y has no stepper yet: e.g. `y \"stepper-y\"`"),
        "{d}"
    );
}

#[test]
fn link_ids() {
    let ebb = |link: &str| {
        format!("{MIN}\ndevice \"tool\" board=\"btt-ebb36-v1.2\" {{\n    {link}\n}}\n")
    };
    // CAN by id.
    let c = load(
        "can-id",
        &[(
            "p.kdl",
            &ebb("link \"can\" interface=\"can0\" id=\"tool-1\""),
        )],
    )
    .unwrap();
    assert_eq!(
        c.devices[1].link.transport,
        Transport::Can {
            interface: "can0".into(),
            id: "tool-1".into(),
            bitrate: 1_000_000
        }
    );
    // node-id is rejected with a pointer to id=.
    let e = errors(
        "node-id",
        &[("p.kdl", &ebb("link \"can\" interface=\"can0\" node-id=1"))],
    );
    assert!(has(&e, "`node-id=` is not used"), "{e:?}");
    // CAN without id.
    let e = errors(
        "can-noid",
        &[("p.kdl", &ebb("link \"can\" interface=\"can0\""))],
    );
    assert!(has(&e, "needs `interface=` and `id=`"), "{e:?}");
    // Bad ids.
    for bad in ["Tool", "a_b", "-x", "abcdefghijklmnopqrstu"] {
        let e = errors(
            "bad-id",
            &[(
                "p.kdl",
                &ebb(&format!("link \"can\" interface=\"can0\" id=\"{bad}\"")),
            )],
        );
        assert!(has(&e, &format!("`id=\"{bad}\"`")), "{bad}: {e:?}");
    }
    // USB by id, by path, by path with an id to verify.
    let usb = |link: &str| MIN.replace("link \"usb\" sim=#true", link);
    let c = load("usb-id", &[("p.kdl", &usb("link \"usb\" id=\"main\""))]).unwrap();
    assert_eq!(
        c.devices[0].link.transport,
        Transport::UsbId { id: "main".into() }
    );
    let c = load(
        "usb-path-id",
        &[(
            "p.kdl",
            &usb("link \"usb\" path=\"/dev/ttyACM0\" id=\"main\""),
        )],
    )
    .unwrap();
    assert_eq!(
        c.devices[0].link.transport,
        Transport::Serial {
            path: "/dev/ttyACM0".into()
        }
    );
    assert_eq!(c.devices[0].link.device_id.as_deref(), Some("main"));
    let e = errors("usb-none", &[("p.kdl", &usb("link \"usb\""))]);
    assert!(
        has(&e, "needs `path=` (the serial device) or `id=`"),
        "{e:?}"
    );
    // The same id on two devices.
    let e = errors(
        "dup-id",
        &[(
            "p.kdl",
            &format!(
                "{}\ndevice \"tool2\" board=\"btt-ebb36-v1.2\" {{\n    link \"can\" interface=\"can0\" id=\"tool-1\"\n}}\n",
                ebb("link \"can\" interface=\"can0\" id=\"tool-1\"")
            ),
        )],
    );
    assert!(
        has(
            &e,
            "device `tool2` has `id=\"tool-1\"`, already used by device `tool`"
        ),
        "{e:?}"
    );
    // A simulated device may carry an id.
    let c = load(
        "sim-id",
        &[("p.kdl", &usb("link \"usb\" sim=#true id=\"s1\""))],
    )
    .unwrap();
    assert_eq!(c.devices[0].link.device_id.as_deref(), Some("s1"));
}

/// `id-suffix="chip"`: the config names the full id `<prefix>-xxxx`; the
/// host looks for that id, the image gets the prefix and the flag.
#[test]
fn chip_suffixed_link_ids() {
    let ebb = |link: &str| {
        format!("{MIN}\ndevice \"tool\" board=\"btt-ebb36-v1.2\" {{\n    {link}\n}}\n")
    };
    let c = load(
        "chip-suffix",
        &[(
            "p.kdl",
            &ebb("link \"can\" interface=\"can0\" id=\"trident-ebb36-1c5d\" id-suffix=\"chip\""),
        )],
    )
    .unwrap();
    let l = &c.devices[1].link;
    assert!(l.chip_suffix);
    assert_eq!(l.device_id.as_deref(), Some("trident-ebb36-1c5d"));
    assert_eq!(
        l.transport,
        Transport::Can {
            interface: "can0".into(),
            id: "trident-ebb36-1c5d".into(),
            bitrate: 1_000_000
        }
    );
    let d = kiseki_config::firmware_options::derive(&c.firmware_view(), 1).unwrap();
    let get = |k| {
        d.options
            .iter()
            .find(|(o, _, _)| *o == k)
            .map(|(_, v, _)| v.as_str())
    };
    use kiseki_board::build_options::OptionKey;
    assert_eq!(get(OptionKey::DeviceId), Some("trident-ebb36"));
    assert_eq!(get(OptionKey::DeviceIdSuffix), Some("chip"));
    // A plain id has no suffix flag.
    assert!(
        !load(
            "plain",
            &[("p.kdl", &ebb("link \"can\" interface=\"can0\" id=\"t\""))]
        )
        .unwrap()
        .devices[1]
            .link
            .chip_suffix
    );
    // Refusals, each with a clear message.
    for (link, msg) in [
        (
            "id=\"trident-ebb36\" id-suffix=\"chip\"",
            "does not end in `-` and 4 lowercase hex digits",
        ),
        (
            "id=\"trident-ebb36-1c5\" id-suffix=\"chip\"",
            "does not end in `-` and 4 lowercase hex digits",
        ),
        (
            "id=\"trident-ebb36-wxyz\" id-suffix=\"chip\"",
            "does not end in `-` and 4 lowercase hex digits",
        ),
        ("id-suffix=\"chip\"", "needs `interface=` and `id=`"),
        (
            "id=\"t-1c5d\" id-suffix=\"uid\"",
            "the only suffix is \"chip\"",
        ),
        (
            "id=\"abcdefghijklmnop-1c5d\" id-suffix=\"chip\"",
            "the prefix may be at most 15 characters",
        ),
        (
            "id=\"trident-ebb36-1C5D\" id-suffix=\"chip\"",
            "may only contain a-z, 0-9 and -",
        ),
        (
            "id=\"trident-ebb36-1C5D\" id-suffix=\"chip\"",
            "write the chip suffix in lowercase",
        ),
    ] {
        let e = errors(
            "chip-suffix-bad",
            &[(
                "p.kdl",
                &ebb(&format!("link \"can\" interface=\"can0\" {link}")),
            )],
        );
        assert!(has(&e, msg), "{link}: {e:?}");
    }
    // Without `id=` the suffix check says so too.
    let e = errors(
        "chip-suffix-noid",
        &[(
            "p.kdl",
            &ebb("link \"can\" interface=\"can0\" id-suffix=\"chip\""),
        )],
    );
    assert!(has(&e, "`id-suffix=\"chip\"` without `id=`"), "{e:?}");
}

// ------------------------------------------------------------------ heaters and fans

fn with(extra: &str) -> String {
    format!("{MIN}\n{extra}")
}

/// K-792: a heater's kind is `kind` or its name (`bed`, `hotend`,
/// `chamber`, else `other`), never its `max-temp`; every kind but
/// `hotend` takes the bed's defaults; at most one bed.
#[test]
fn heater_kind_is_explicit_or_from_the_name() {
    use kiseki_thermal::monitor::MonitorParams;
    let heater = |name: &str, out: &str, sen: &str, max: u32, kind: &str| {
        format!(
            "heater \"{name}\" output=\"main:{out}\" sensor=\"main:{sen}\" {{\n    {kind}\n    sensor-type \"ntc-100k-3950\"\n    max-temp {max}\n    max-target {}\n}}\n",
            max - 10
        )
    };
    let hot = MonitorParams::hotend().heating_window;
    let bed = MonitorParams::bed().heating_window;
    for (name, max, kind, want, window) in [
        // The old rule's misses: a hot bed and a cool hotend.
        ("bed", 160, "", HeaterKind::Bed, bed),
        ("hotend", 120, "", HeaterKind::Hotend, hot),
        ("chamber", 90, "", HeaterKind::Chamber, bed),
        ("plate", 250, "", HeaterKind::Other, bed),
        ("Bed", 110, "", HeaterKind::Other, bed),
        ("plate", 120, "kind \"bed\"", HeaterKind::Bed, bed),
        ("nozzle", 120, "kind \"hotend\"", HeaterKind::Hotend, hot),
        ("bed", 110, "kind \"other\"", HeaterKind::Other, bed),
        ("heat", 90, "kind \"chamber\"", HeaterKind::Chamber, bed),
    ] {
        let c = load(
            &format!("kind-{name}-{max}-{}", kind.replace([' ', '"'], "")),
            &[("p.kdl", &with(&heater(name, "HE0", "TH0", max, kind)))],
        )
        .unwrap();
        let h = &c.heaters[0];
        assert_eq!(
            (h.kind, h.runaway.heating_window),
            (want, window),
            "{name} {kind}"
        );
    }
    // Two beds: refused, naming both, with a hint.
    let two = format!(
        "{}{}",
        heater("bed", "HB", "THB", 120, ""),
        heater("plate", "HE0", "TH0", 120, "kind \"bed\"")
    );
    let e = errors("kind-two-beds", &[("p.kdl", &with(&two))]);
    assert!(
        has(
            &e,
            "heater `plate` is a second bed (kind \"bed\"); heater `bed` is the first"
        ),
        "{e:?}"
    );
    assert!(has(&e, "give the other one `kind \"other\"`"), "{e:?}");
    // A bed and another bed-like heater (the board has two outputs).
    let many = format!(
        "{}{}",
        heater("bed", "HB", "THB", 120, ""),
        heater("plate", "HE0", "TH0", 120, "kind \"other\"")
    );
    load("kind-many", &[("p.kdl", &with(&many))]).unwrap();
    // An unknown kind.
    let e = errors(
        "kind-unknown",
        &[(
            "p.kdl",
            &with(&heater("bed", "HB", "THB", 120, "kind \"heatbed\"")),
        )],
    );
    assert!(has(&e, "heater `bed`: unknown kind `heatbed`"), "{e:?}");
    assert!(
        has(&e, "use \"bed\", \"hotend\", \"chamber\" or \"other\""),
        "{e:?}"
    );
    // A toolhead's heater is a hotend whatever its name; a written kind
    // other than `hotend` is refused (user decision 2026-12-19).
    let x = |kind: &str| {
        with(
            &("stepper \"ex\" motor=\"main:E\" {\n    rotation-distance 7\n    run-current 0.5\n}\n"
                .to_string()
                + &heater("nozzle", "HE0", "TH0", 300, kind)
                + "toolhead \"t0\" {\n    heater \"nozzle\"\n    extruder { stepper \"ex\"; }\n}\n"),
        )
    };
    let c = load("kind-x-heater", &[("p.kdl", &x(""))]).unwrap();
    assert_eq!(
        (
            c.heaters[0].kind,
            c.tool_heater(),
            c.heaters[0].runaway.heating_window
        ),
        (HeaterKind::Hotend, Some("nozzle"), hot)
    );
    load("kind-x-heater-hotend", &[("p.kdl", &x("kind \"hotend\""))]).unwrap();
    let e = errors("kind-x-heater-bed", &[("p.kdl", &x("kind \"other\""))]);
    assert!(
        has(
            &e,
            "heater `nozzle` is toolhead `t0`'s heater, so a hotend, but its kind is \"other\""
        ),
        "{e:?}"
    );
    // A toolhead naming the heater whose name makes it the bed or the
    // chamber is refused; with `kind "hotend"` written it loads.
    for (name, k) in [("bed", "bed"), ("chamber", "chamber")] {
        let named = |kind: &str| {
            with(
                &("stepper \"ex\" motor=\"main:E\" {\n    rotation-distance 7\n    run-current 0.5\n}\n"
                    .to_string()
                    + &heater(name, "HE0", "TH0", 120, kind)
                    + &format!(
                        "toolhead \"t0\" {{\n    heater \"{name}\"\n    extruder {{ stepper \"ex\"; }}\n}}\n"
                    )),
            )
        };
        let e = errors(&format!("kind-x-{name}"), &[("p.kdl", &named(""))]);
        let d = e
            .iter()
            .find(|d| {
                d.message
                    == format!(
                        "toolhead `t0`: heater `{name}` is the {k} heater (its kind from its name), and a toolhead's heater is a hotend"
                    )
            })
            .unwrap_or_else(|| panic!("{e:?}"));
        assert_eq!(
            d.help.as_deref(),
            Some(
                format!(
                    "name the hotend's heater here; if heater `{name}` really melts filament, write `kind \"hotend\"` in it"
                )
                .as_str()
            )
        );
        let c = load(
            &format!("kind-x-{name}-hotend"),
            &[("p.kdl", &named("kind \"hotend\""))],
        )
        .unwrap();
        assert_eq!(c.tool_heater(), Some(name));
    }
    // A hotend no toolhead names loads with a warning.
    let c = load(
        "kind-lone-hotend",
        &[("p.kdl", &with(&heater("hotend", "HE0", "TH0", 300, "")))],
    )
    .unwrap();
    assert!(
        c.warnings.iter().any(|w| w.message
            == "hotend `hotend` belongs to no toolhead: M104 cannot reach it; set it by name"),
        "{:?}",
        c.warnings
    );
    // The runaway "too strict" help names `kind "hotend"` for a bed-like
    // heater, not for a hotend.
    let strict = |name: &str| {
        heater(name, "HE0", "TH0", 250, "").replace(
            "    max-temp",
            "    runaway { heating-rise 2; heating-window 20; }\n    max-temp",
        )
    };
    let e = errors("kind-strict-other", &[("p.kdl", &with(&strict("plate")))]);
    assert!(has(&e, "is too strict"), "{e:?}");
    assert!(has(&e, "set `kind \"hotend\"`"), "{e:?}");
    let e = errors(
        "kind-strict-hotend",
        &[(
            "p.kdl",
            &with(&strict("hotend").replace(
                "heating-rise 2; heating-window 20",
                "heating-rise 30; heating-window 13",
            )),
        )],
    );
    assert!(has(&e, "is too strict"), "{e:?}");
    assert!(!has(&e, "set `kind \"hotend\"`"), "{e:?}");
}

#[test]
fn heaters_and_fans_resolve() {
    let text = with(
        r#"
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560g104f"
    max-temp 285
    max-target 270
    control "model" { gain 600; time-constant 220; dead-time 2; fan-loss 0.5; fan "part"; }
}
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "points" { point 25 100000; point 60 24161; point 100 6369; }
    max-temp 100
    max-target 90
}
fan "part" output="main:FAN0"
fan "hs" output="main:FAN1" { heater "hotend"; on-above 50; on-duty 0.6; }
toolhead "t0" { heater "hotend"; }
"#,
    );
    let c = load("heaters_ok", &[("p.kdl", &text)]).unwrap();
    assert_eq!(c.heaters.len(), 2);
    let h = &c.heaters[0];
    // HB comes first in the board file: heater index 0; HE0 is 1.
    assert_eq!((h.output.index, h.sensor.index), (1, 0));
    assert!(matches!(
        h.input,
        kiseki_config::thermal::SensorInput::Divider { pullup: 4700.0, .. }
    ));
    assert_eq!(
        (h.kind, c.heaters[1].kind),
        (HeaterKind::Hotend, HeaterKind::Bed)
    );
    assert!(matches!(h.control, ControlConfig::Model { .. }));
    assert_eq!(c.fans[1].heater, Some(("hotend".into(), 50.0)));
    assert_eq!(c.fans[1].on_duty, 0.6);
    // Without `on-duty`: full (of max-power); an unlinked fan: 1.
    assert_eq!(c.fans[0].on_duty, 1.0);
    // The summary names the held duty below 1, and a max-power below 1.
    let sum = c.summary();
    assert!(
        sum.contains("on with heater hotend above 50 °C at 60 % of max-power"),
        "{sum}"
    );
    let c2 = load(
        "heaters_ok_capped",
        &[(
            "p.kdl",
            &text.replace("on-duty 0.6;", "on-duty 0.6; max-power 0.5;"),
        )],
    )
    .unwrap();
    assert!(
        c2.summary()
            .contains("(fan 1), max-power 50 %, on with heater"),
        "{}",
        c2.summary()
    );
    let c = load(
        "heaters_ok_default",
        &[("p.kdl", &text.replace(" on-duty 0.6;", ""))],
    )
    .unwrap();
    assert_eq!(c.fans[1].on_duty, 1.0);
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
}

/// `on-duty`: above 0 up to 1, and only on a heater-linked fan (0 would
/// turn the heat-creep backstop off).
#[test]
fn on_duty_is_refused_when_invalid() {
    let base = r#"
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560g104f"
    max-temp 285
    max-target 270
}
"#;
    for (t, fan, msg) in [
        (
            "on_duty_zero",
            r#"fan "hs" output="main:FAN1" { heater "hotend"; on-above 50; on-duty 0; }"#,
            "`on-duty` 0 is outside 0..=1 (and not 0)",
        ),
        (
            "on_duty_above_one",
            r#"fan "hs" output="main:FAN1" { heater "hotend"; on-above 50; on-duty 1.5; }"#,
            "`on-duty` 1.5 is outside 0..=1",
        ),
        (
            // Rounds to a device duty of 0 (reviewer's case): the link
            // would hold nothing.
            "on_duty_rounds_to_zero",
            r#"fan "hs" output="main:FAN1" { heater "hotend"; on-above 50; on-duty 0.00001; max-power 0.1; }"#,
            "fan `hs`: `on-duty` x `max-power` is 0 on the device",
        ),
        (
            "max_power_rounds_to_zero",
            r#"fan "hs" output="main:FAN1" { max-power 0.000001; }"#,
            "`max-power` 0 would keep the output off for good",
        ),
        (
            "on_duty_unlinked",
            r#"fan "hs" output="main:FAN1" { on-duty 0.5; }"#,
            "fan `hs`: `on-duty` goes with `heater`",
        ),
    ] {
        let e = errors(t, &[("p.kdl", &with(&format!("{base}{fan}\n")))]);
        assert!(has(&e, msg), "{t}: {e:?}");
    }
}

/// A `points` curve read above its highest point is extrapolated: a
/// warning for a heater or a temperature sensor, not a refusal (K-601
/// review, finding 4); none at or below the top point.
#[test]
fn points_above_the_highest_point_warn() {
    let text = with(
        r#"
heater "bed" output="main:HB" sensor="main:THB" {
    sensor-type "points" { point 25 100000; point 60 24161; point 100 6369; }
    max-temp 120
    max-target 100
}
temperature-sensor "box" sensor="main:TH0" {
    sensor-type "points" { point 25 100000; point 60 24161; point 100 6369; }
    max-temp 130
}
"#,
    );
    let c = load("points_extrapolated", &[("p.kdl", &text)]).unwrap();
    let w: Vec<_> = c.warnings.iter().map(|w| w.message.as_str()).collect();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(
        w[0].contains("heater `bed`: max-temp 120 °C is 20 °C above the highest point (100 °C)"),
        "{w:?}"
    );
    assert!(
        w[1].contains("`box`: max-temp 130 °C is 30 °C above the highest point (100 °C)"),
        "{w:?}"
    );
    let c = load(
        "points_not_extrapolated",
        &[(
            "p.kdl",
            &text
                .replace("max-temp 120", "max-temp 100")
                .replace("max-target 100", "max-target 90")
                .replace("max-temp 130", "max-temp 90"),
        )],
    )
    .unwrap();
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
}

/// A rising fit that turns over between max-temp and the device's range
/// margin (max-temp + 40 °C) is refused at load, not by the device at
/// bring-up (K-601 review, finding 3: vertex at 510 °C, max-temp 500).
#[test]
fn rising_points_turning_over_inside_the_device_margin_are_refused() {
    let t = std::fs::read_to_string(root().join("configs/printers/sovol-zero.kdl"))
        .unwrap()
        .replace("point 25 1268.6", "point 0 1500")
        .replace("point 180 1920.98", "point 200 3140")
        .replace("point 300 2398.52", "point 400 3980")
        .replace(
            "max-temp 355\n    max-target 340",
            "max-temp 500\n    max-target 490",
        );
    assert!(t.contains("max-temp 500"));
    let e = errors("rising_vertex", &[("p.kdl", &t)]);
    assert!(has(&e, "does not rise over -100..540"), "{e:?}");
}

/// K-603: the Sovol Zero's stock bed points (100000 Ω at 25 °C, 18085.4 at
/// 50, 5762.6 at 100) fit a Steinhart-Hart curve that turns over near
/// 25 °C. It is refused for the curve, naming the points, not for `jump`;
/// the same for a temperature sensor.
#[test]
fn a_turning_steinhart_hart_fit_is_refused() {
    let zero = std::fs::read_to_string(root().join("configs/printers/sovol-zero.kdl")).unwrap();
    let pts = "sensor-type \"points\" { point 25 100000; point 50 18085.4; point 100 5762.6; }";
    let t = zero.replace("sensor-type \"ntc-100k-3950\"", pts);
    assert!(t.contains("point 50 18085.4"));
    let e = errors("sh_turns_over", &[("p.kdl", &t)]);
    assert!(
        has(
            &e,
            "heater `bed`: the curve through the points 25 °C 100000 Ω, 50 °C 18085.4 Ω, 100 °C 5762.6 Ω is not monotonic over min-temp..max-temp + 40 (the device's range end) (0..155 °C): the curve turns over at 25.0 °C"
        ),
        "{e:?}"
    );
    assert!(!has(&e, "runaway `jump`"), "{e:?}");
    // The chamber sensor with the same points, read 0..80 °C.
    let t = zero.replace(
        "sensor-type \"epcos-b57560g104f\"\n    min-temp 0",
        &format!("{pts}\n    min-temp 0"),
    );
    assert!(t.contains("point 50 18085.4"));
    let e = errors("sh_turns_over_sensor", &[("p.kdl", &t)]);
    assert!(
        has(
            &e,
            "temperature-sensor `chamber`: the curve through the points 25 °C 100000 Ω, 50 °C 18085.4 Ω, 100 °C 5762.6 Ω is not monotonic over min-temp..max-temp (0..80 °C)"
        ),
        "{e:?}"
    );
    // Coefficients given directly are checked the same way.
    let t = zero.replace(
        "sensor-type \"ntc-100k-3950\"",
        "sensor-type \"steinhart-hart\" a=0.0007 b=0.0002 c=-0.000001",
    );
    let e = errors("sh_coeff_turns_over", &[("p.kdl", &t)]);
    assert!(
        has(
            &e,
            "heater `bed`: the Steinhart-Hart curve a=0.0007 b=0.0002 c=-0.000001 is not monotonic"
        ),
        "{e:?}"
    );
}

/// The device's valid range ends at max-temp + 40 °C, which must read at
/// least one ADC code hot-ward of max-temp: a falling curve that reaches
/// raw 0 just past max-temp is refused at load (K-601 delta review, D3:
/// beta r25=1000 B=4000 on 4.7 kΩ, raw(395 °C) 0.275, raw(435 °C) 0;
/// every other range rule passes, and the device would refuse it too).
#[test]
fn a_range_end_not_hot_ward_of_max_temp_is_refused() {
    let zero = std::fs::read_to_string(root().join("configs/printers/sovol-zero.kdl")).unwrap();
    let bed = |max: &str| {
        zero.replace(
            "sensor-type \"ntc-100k-3950\"",
            "sensor-type \"beta\" r25=1000 beta=4000",
        )
        .replace("max-temp 115\n    max-target 105", max)
    };
    let t = bed("max-temp 395\n    max-target 385");
    assert!(t.contains("r25=1000") && t.contains("max-temp 395"));
    let e = errors("range_end_hot_ward", &[("p.kdl", &t)]);
    assert!(
        has(
            &e,
            "heater `bed`: sensor `beta` with a 4700 Ω pull-up cannot tell"
        ),
        "{e:?}"
    );
    // At max-temp 300 the range end is hot-ward: the range rule passes
    // (the steep curve is refused for its `jump` instead).
    let e = errors(
        "range_end_ok",
        &[("p.kdl", &bed("max-temp 300\n    max-target 290"))],
    );
    assert!(
        !has(&e, "cannot tell") && has(&e, "runaway `jump`"),
        "{e:?}"
    );
}

#[test]
fn pid_control_parses_and_refuses_gains_of_another_scale() {
    let bed = |control: &str| {
        with(&format!(
            r#"
heater "bed" output="main:HB" sensor="main:THB" {{
    sensor-type "epcos-b57560g104f"
    max-temp 120
    max-target 110
    {control}
}}
"#
        ))
    };
    let ok = bed("control \"pid\" { kp 0.25; ki 0.0015; kd 0; }");
    let c = load("pid_ok", &[("p.kdl", &ok)]).unwrap();
    assert_eq!(
        c.heaters[0].control,
        ControlConfig::Pid {
            kp: 0.25,
            ki: 0.0015,
            kd: 0.0
        }
    );
    assert!(c.summary().contains("pid (kp 0.25, ki 0.0015, kd 0)"));
    for (control, want) in [
        ("kp 0.25; ki 0.0015;", "needs `kp`, `ki` and `kd`"),
        // Gains for a duty of 0..255.
        ("kp 60; ki 1; kd 900;", "`kp` 60 is outside 0..=2"),
        ("kp 0; ki 0.1; kd 1;", "`kp` 0 is outside"),
        // Without an integral the target is never reached.
        ("kp 0.2; ki 0; kd 1;", "`ki` 0 is outside"),
        ("kp 0.2; ki 0.1; kd -1;", "`kd` -1 is outside"),
        ("kp 0.2; ki 0.1; kd 1; gain 3;", "gain"),
        // Too weak for the rules that need nearly full duty.
        ("kp 0.049; ki 0.001; kd 0;", "kp 0.0490 is below 0.0500"),
        ("kp 0.2; ki 0.00005; kd 1;", "kp / ki is 4000 s"),
        ("kp 0.2; ki 0.01; kd 61;", "kd / kp is 305 s"),
    ] {
        let e = errors(
            "pid_bad",
            &[("p.kdl", &bed(&format!("control \"pid\" {{ {control} }}")))],
        );
        assert!(has(&e, want), "{control}: {e:?}");
    }
}

/// The least `kp` follows `max-power`.
#[test]
fn pid_least_kp_scales_with_max_power() {
    let text = |kp: f64| {
        with(&format!(
            r#"
heater "bed" output="main:HB" sensor="main:THB" {{
    sensor-type "epcos-b57560g104f"
    max-temp 120
    max-target 110
    max-power 0.6
    control "pid" {{ kp {kp}; ki 0.001; kd 0; }}
}}
"#
        ))
    };
    load("pid_least", &[("p.kdl", &text(0.03))]).unwrap();
    let e = errors("pid_less", &[("p.kdl", &text(0.029))]);
    assert!(has(&e, "is below 0.0300"), "{e:?}");
}

#[test]
fn heater_errors_are_explained() {
    let e = errors(
        "heater_errors",
        &[(
            "p.kdl",
            &with(
                r#"
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "epcos-b57560"
}
heater "h2" output="main:TH0" sensor="main:THB" {
    sensor-type "pt1000"
    max-temp 200
    control "model" { gain 3; }
}
fan "f" output="main:FAN9" { heater "nope"; }
"#,
            ),
        )],
    );
    assert!(has(&e, "unknown sensor type `epcos-b57560`"));
    assert!(has(&e, "did you mean `epcos-b57560g104f`"));
    assert!(has(&e, "needs `max-temp`"));
    assert!(has(&e, "needs `max-target`"));
    assert!(has(&e, "needs `gain`, `time-constant` and `dead-time`"));
    assert!(has(&e, "`heater` and `on-above` go together"));
    // A sensor on another device than its heater, a pin used twice.
    let e = errors(
        "heater_errors2",
        &[(
            "p.kdl",
            &with(
                r#"
heater "a" output="main:HE0" sensor="main:TH0" { sensor-type "pt1000"; max-temp 250; max-target 240; }
heater "b" output="main:HE0" sensor="other:TH0" { sensor-type "pt1000"; max-temp 250; max-target 240; }
fan "x" output="main:HE0"
"#,
            ),
        )],
    );
    assert!(has(&e, "no device named `other`"));
    assert!(has(&e, "is a heater, not a pwm-output"));
}

#[test]
fn poor_resolution_is_a_warning() {
    let text = with(
        r#"
heater "hotend" output="main:HE0" sensor="main:TH0" {
    sensor-type "semitec-104nt-4-r025h43g"
    max-temp 350
    max-target 340
}
"#,
    );
    let c = load("resolution", &[("p.kdl", &text)]).unwrap();
    let w: Vec<String> = c.warnings.iter().map(|d| d.message.clone()).collect();
    println!("{w:?}");
    assert!(
        w.iter()
            .any(|m| m.contains("poor resolution near max-temp"))
    );
}

#[test]
fn runaway_numbers_match_the_device_caps() {
    let h = |r: &str| {
        with(&format!(
            "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    sensor-type \"epcos-b57560g104f\"\n    max-temp 285\n    max-target 270\n    runaway {{ {r} }}\n}}\n"
        ))
    };
    for (r, msg) in [
        (
            "device-window 121",
            "runaway `device-window` 121 s is outside 12.5..=120 s",
        ),
        (
            "stuck-time 0",
            "runaway `stuck-time` 0 s is outside 10..=600 s",
        ),
        ("stuck-time 601", "outside 10..=600 s"),
        ("jump 60", "more than a quarter of the sensor's full scale"),
    ] {
        let e = errors(&format!("caps-{}", r.replace(' ', "")), &[("p.kdl", &h(r))]);
        assert!(has(&e, msg), "{r}: {e:?}");
    }
    let c = load(
        "caps-ok",
        &[("p.kdl", &h("device-window 120; stuck-time 600; jump 20"))],
    )
    .unwrap();
    assert_eq!(c.heaters[0].runaway.device_window, 120.0);
}

/// K-402: every runaway key has a range that keeps its rule able to fire;
/// each end is accepted, just outside it is refused with a message naming
/// the heater, the key and the range, and a help saying why.
#[test]
fn runaway_keys_are_bounded() {
    let hc = |max: u32, control: &str, r: &str| {
        with(&format!(
            "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    sensor-type \"epcos-b57560g104f\"\n    max-temp {max}\n    max-target {}\n    {control}\n    runaway {{ {r} }}\n}}\n",
            max - 10
        ))
    };
    let h = |max: u32, r: &str| hc(max, "", r);
    let keys: Vec<&str> = RUNAWAY_BOUNDS.iter().map(|b| b.0).collect();
    assert_eq!(
        keys,
        [
            "heating-window",
            "heating-rise",
            "hold-band",
            "hold-time",
            "stuck-rise",
            "stuck-grace",
            "passive-ceiling",
            "device-window",
            "device-rise",
            "jump",
            "stuck-time"
        ]
    );
    for &(key, lo, hi, unit, why) in RUNAWAY_BOUNDS {
        for v in [lo - 0.01, hi + 1.0] {
            let r = format!("{key} {v}");
            let e = errors(&format!("bound-{key}-{v}"), &[("p.kdl", &h(500, &r))]);
            let msg = format!(
                "heater `hotend`: runaway `{key}` {v} {unit} is outside {lo}..={hi} {unit}"
            );
            assert!(
                e.iter()
                    .any(|d| d.message == msg && d.help.as_deref() == Some(why)),
                "{r}: {e:?}"
            );
        }
        // The ends are accepted, with the other key of a cross-key bound
        // set to fit (at max-temp 500: passive-ceiling at most 490; `jump`
        // within a quarter of the scale; hold-band 2 needs a model
        // controller, bang-bang wants hysteresis + 2).
        for v in [lo, hi] {
            let mut control = "";
            let ctx = match (key, v == hi) {
                ("heating-window", false) => "heating-rise 0.5; ",
                ("heating-rise", true) => "heating-window 500; ",
                ("hold-band", false) => {
                    control = "control \"model\" { gain 600; time-constant 220; dead-time 2; }";
                    ""
                }
                ("stuck-grace", true) => "stuck-rise 50; ",
                ("device-window", false) => "device-rise 0.5; ",
                ("device-rise", true) => "device-window 120; ",
                ("passive-ceiling", true) | ("jump", true) => continue,
                _ => "",
            };
            let r = format!("{ctx}{key} {v}");
            let c = load(
                &format!("bound-ok-{key}-{v}"),
                &[("p.kdl", &hc(500, control, &r))],
            )
            .unwrap_or_else(|e| panic!("{r}: {e}"));
            assert_eq!(c.heaters.len(), 1, "{r}");
        }
    }
    // The cases of the issue: each switched a host rule off.
    for (r, msg) in [
        (
            "heating-rise 0",
            "`heating-rise` 0 °C is outside 0.5..=50 °C",
        ),
        ("stuck-rise 0", "`stuck-rise` 0 °C is outside 10..=50 °C"),
        ("hold-band 3600", "`hold-band` 3600 °C is outside 2..=30 °C"),
        ("hold-time 3600", "`hold-time` 3600 s is outside 5..=600 s"),
        ("device-rise 0", "`device-rise` 0 °C is outside 0.5..=12 °C"),
        ("jump 0", "`jump` 0 °C is outside 5..=100 °C"),
    ] {
        let e = errors(
            &format!("issue-{}", r.replace(' ', "")),
            &[("p.kdl", &h(285, r))],
        );
        assert!(has(&e, msg), "{r}: {e:?}");
    }
    // "Temperature lost" stays live: max-target - hold-band at least
    // 30 °C (a bed at max-target 60: band 30 is the most).
    let bed = |band: u32| {
        with(&format!(
            "heater \"bed\" output=\"main:HB\" sensor=\"main:THB\" {{\n    sensor-type \"ntc-100k-3950\"\n    max-temp 70\n    max-target 55\n    runaway {{ hold-band {band}; passive-ceiling 60 }}\n}}\n"
        ))
    };
    let e = errors("band-target", &[("p.kdl", &bed(26))]);
    assert!(
        e.iter().any(|d| d.message
            == "heater `bed`: max-target 55 °C - runaway `hold-band` 26 °C is below 30 °C"
            && d.help
                .as_deref()
                .is_some_and(|h| h.contains("use `hold-band 25` or less"))),
        "{e:?}"
    );
    load("band-target-ok", &[("p.kdl", &bed(25))]).unwrap();
}

/// `stuck-grace` is also the window of the stuck-on rate rule: below 10 s
/// it would switch the rule off, so it is refused (review of ksk-mxbp,
/// finding 2). `passive-ceiling` is bounded by `max-temp` - `stuck-rise`;
/// the default (75 °C) is lowered to that bound on a low `max-temp`.
#[test]
fn stuck_on_numbers_cannot_switch_the_rule_off() {
    // At max-temp 150 and below, a bed-like heater (the bed's defaults).
    let h = |max: u32, r: &str| {
        let kind = if max <= 150 { "bed" } else { "hotend" };
        with(&format!(
            "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    kind \"{kind}\"\n    sensor-type \"epcos-b57560g104f\"\n    max-temp {max}\n    max-target {}\n    runaway {{ {r} }}\n}}\n",
            max - 10
        ))
    };
    for (max, r, msg) in [
        (
            285,
            "stuck-grace 0",
            "`stuck-grace` 0 s is outside 10..=300 s",
        ),
        (
            285,
            "stuck-grace 2",
            "`stuck-grace` 2 s is outside 10..=300 s",
        ),
        (285, "stuck-grace 9.5", "would switch the rule off"),
        (
            285,
            "passive-ceiling 276",
            "`passive-ceiling` 276 °C is above max-temp 285 - stuck-rise 10 = 275 °C",
        ),
        (
            120,
            "stuck-rise 15; passive-ceiling 106",
            "above max-temp 120 - stuck-rise 15 = 105 °C",
        ),
    ] {
        let e = errors(
            &format!("stuck-{}", r.replace([' ', ';', '.'], "")),
            &[("p.kdl", &h(max, r))],
        );
        assert!(has(&e, msg), "{r}: {e:?}");
    }
    for (max, r, grace, ceiling) in [
        (285, "stuck-grace 10", 10.0, 75.0),
        (285, "passive-ceiling 275", 20.0, 275.0),
        (285, "passive-ceiling 60", 20.0, 60.0),
        (120, "", 60.0, 75.0),
        (120, "passive-ceiling 110", 60.0, 110.0),
        // Defaults lowered to the bound.
        (80, "", 60.0, 70.0),
    ] {
        let c = load(
            &format!("stuck-ok-{max}-{}", r.replace(' ', "")),
            &[("p.kdl", &h(max, r))],
        )
        .unwrap();
        let ra = &c.heaters[0].runaway;
        assert_eq!(
            (ra.stuck_grace, ra.passive_ceiling),
            (grace, ceiling),
            "{r}"
        );
        // A lowered default is warned about (delta review, finding 2: a
        // chamber heater with a low max-temp); nothing else is.
        let warned = c
            .warnings
            .iter()
            .any(|w| w.message.contains("`passive-ceiling` lowered"));
        assert_eq!(warned, max == 80, "{max} {r}: {:?}", c.warnings);
    }
    let c = load("stuck-warn-80", &[("p.kdl", &h(80, ""))]).unwrap();
    assert!(
        c.warnings.iter().any(|w| w.message
            == "heater `hotend`: runaway `passive-ceiling` lowered from the default 75 °C to max-temp 80 - stuck-rise 10 = 70 °C"
            && w.help.as_deref().is_some_and(|h| h.contains("raise `max-temp`"))),
        "{:?}",
        c.warnings
    );
}

/// The K-402 review's in-range values that switched a rule off or faulted
/// an idle or healthy heater, and the cross-key bounds added for them
/// (`tests/runaway_corners.rs` runs the accepted corners on plants).
#[test]
fn runaway_review_cases_are_refused() {
    let heater = |name: &str, max: u32, target: u32, control: &str, r: &str| {
        let (out, sen, st) = if name == "bed" {
            ("HB", "THB", "ntc-100k-3950")
        } else {
            ("HE0", "TH0", "epcos-b57560g104f")
        };
        with(&format!(
            "heater \"{name}\" output=\"main:{out}\" sensor=\"main:{sen}\" {{\n    sensor-type \"{st}\"\n    max-temp {max}\n    max-target {target}\n    {control}\n    runaway {{ {r} }}\n}}\n"
        ))
    };
    let bed = |r: &str| heater("bed", 130, 120, "", r);
    let hot = |r: &str| heater("hotend", 285, 270, "", r);
    let model = "control \"model\" { gain 600; time-constant 220; dead-time 2; }";
    for (n, text, msg) in [
        // Finding 1: a band that puts the threshold below room temperature.
        (
            "hb99",
            bed("hold-band 99"),
            "`hold-band` 99 °C is outside 2..=30 °C",
        ),
        (
            "hb100h",
            hot("hold-band 100"),
            "`hold-band` 100 °C is outside 2..=30 °C",
        ),
        (
            "hb-target",
            heater("bed", 70, 45, "", "hold-band 20"),
            "max-target 45 °C - runaway `hold-band` 20 °C is below 30 °C",
        ),
        // Finding 5: the default band is named as the default.
        (
            "hb-default",
            heater("bed", 50, 35, "", ""),
            "max-target 35 °C - the default runaway `hold-band` 10 °C is below 30 °C",
        ),
        (
            "hb-hysteresis",
            heater(
                "bed",
                130,
                120,
                "control \"bang-bang\" { hysteresis 10; }",
                "",
            ),
            "heater `bed`: the default runaway `hold-band` 10 °C is less than the bang-bang hysteresis 10 °C + 2 °C",
        ),
        (
            "hb-hysteresis-set",
            heater("hotend", 285, 270, "", "hold-band 3"),
            "runaway `hold-band` 3 °C is less than the bang-bang hysteresis 2 °C + 2 °C",
        ),
        // Finding 2: stuck on, too sensitive for an idle heater.
        (
            "sr2sg600",
            hot("stuck-rise 2; stuck-grace 600"),
            "`stuck-rise` 2 °C is outside 10..=50 °C",
        ),
        (
            "sr10sg120",
            hot("stuck-rise 10; stuck-grace 120"),
            "runaway `stuck-grace` 120 s is longer than 6 s per °C of runaway `stuck-rise` 10 °C",
        ),
        (
            "sg-default-rise",
            hot("stuck-grace 61"),
            "runaway `stuck-grace` 61 s is longer than 6 s per °C of the default runaway `stuck-rise` 10 °C",
        ),
        (
            "model-window",
            heater("hotend", 285, 270, model, "heating-window 41"),
            "the model divergence window 41 s (the longer of `heating-window` and 2 x dead-time) is longer than 4 s per °C of the default runaway `stuck-rise` 10 °C",
        ),
        (
            "model-window-help",
            heater("hotend", 285, 270, model, "heating-window 41"),
            "use `stuck-rise` at least 10.3 °C or `heating-window` at most 40 s",
        ),
        (
            "model-dead-time",
            heater(
                "hotend",
                285,
                270,
                "control \"model\" { gain 600; time-constant 220; dead-time 61; }",
                "",
            ),
            "the model divergence window 122 s",
        ),
        (
            "pc0",
            hot("passive-ceiling 0"),
            "`passive-ceiling` 0 °C is outside 60..=500 °C",
        ),
        ("pc59", hot("passive-ceiling 59"), "outside 60..=500 °C"),
        // Finding 3 and delta D1: healthy heaters tripped.
        (
            "st025",
            hot("stuck-time 0.25"),
            "`stuck-time` 0.25 s is outside 10..=600 s",
        ),
        (
            "dw1",
            hot("device-window 1; device-rise 50"),
            "`device-window` 1 s is outside 12.5..=120 s",
        ),
        (
            "dw30dr5",
            hot("device-window 30; device-rise 5"),
            "runaway `device-rise` 5 °C within runaway `device-window` 30 s is too strict: a hotend needs at least 50 s for that rise (10 s per °C, or 10 s + 5 s per °C, whichever is longer)",
        ),
        (
            "hr50hw5",
            hot("heating-rise 50; heating-window 5"),
            "`heating-window` 5 s is outside 12.5..=600 s",
        ),
        (
            "hr50hw60",
            hot("heating-rise 50; heating-window 60"),
            "a hotend needs at least 500 s for that rise",
        ),
        (
            "hr1hw14",
            hot("heating-rise 1; heating-window 14"),
            "a hotend needs at least 15 s for that rise",
        ),
        (
            "bed-rate",
            bed("heating-rise 2.5; heating-window 60"),
            "a bed needs at least 75 s for that rise (30 s per °C, or 30 s + 15 s per °C, whichever is longer)",
        ),
        // D1: 1 °C in 30 s tripped a healthy simulated bed.
        (
            "bed-hr1-hw30",
            bed("heating-rise 1; heating-window 30"),
            "runaway `heating-rise` 1 °C within runaway `heating-window` 30 s is too strict: a bed needs at least 45 s",
        ),
        (
            "bed-dr1-dw30",
            bed("device-rise 1; device-window 30"),
            "runaway `device-rise` 1 °C within runaway `device-window` 30 s is too strict: a bed needs at least 45 s",
        ),
        (
            "bed-window",
            bed("heating-rise 0.5; heating-window 20"),
            "a bed needs at least 37.5 s for that rise",
        ),
        ("jump1", hot("jump 1"), "`jump` 1 °C is outside 5..=100 °C"),
    ] {
        let e = errors(&format!("rv-{n}"), &[("p.kdl", &text)]);
        assert!(has(&e, msg), "{n}: {e:?}");
    }
    // D4: a window set by the dead-time is not shortened by heating-window,
    // so the help does not suggest it.
    let e = errors(
        "rv-d4",
        &[(
            "p.kdl",
            &heater(
                "hotend",
                285,
                270,
                "control \"model\" { gain 600; time-constant 220; dead-time 61; }",
                "",
            ),
        )],
    );
    let help = e[0].help.as_deref().unwrap();
    assert!(
        help.ends_with("use `stuck-rise` at least 30.5 °C"),
        "{help}"
    );
    // Just inside: each pair at its bound loads.
    for (n, text) in [
        ("hb30", bed("hold-band 30")),
        ("hb-target-ok", heater("bed", 70, 50, "", "hold-band 20")),
        (
            "hb-model-2",
            heater("hotend", 285, 270, model, "hold-band 2"),
        ),
        ("hb-hyst-4", hot("hold-band 4")),
        ("sr10sg60", hot("stuck-rise 10; stuck-grace 60")),
        ("sr50sg300", hot("stuck-rise 50; stuck-grace 300")),
        (
            "model-40",
            heater("hotend", 285, 270, model, "heating-window 40"),
        ),
        (
            "model-dt61-fixed",
            heater(
                "hotend",
                285,
                270,
                "control \"model\" { gain 600; time-constant 220; dead-time 61; }",
                "stuck-rise 30.5",
            ),
        ),
        ("pc60", hot("passive-ceiling 60")),
        ("dw30dr3", hot("device-window 30; device-rise 3")),
        ("hr6hw60", hot("heating-rise 6; heating-window 60")),
        ("hr1hw15", hot("heating-rise 1; heating-window 15")),
        ("hr05hw12.5", hot("heating-rise 0.5; heating-window 12.5")),
        ("bed-rate-ok", bed("heating-rise 2; heating-window 60")),
        (
            "bed-window-ok",
            bed("heating-rise 1; heating-window 45; device-rise 1; device-window 45"),
        ),
        (
            "bed-hr05-hw37.5",
            bed("heating-rise 0.5; heating-window 37.5"),
        ),
        ("st10", hot("stuck-time 10")),
        ("jump5", hot("jump 5")),
    ] {
        load(&format!("rv-ok-{n}"), &[("p.kdl", &text)]).unwrap_or_else(|e| panic!("{n}: {e}"));
    }
}

/// Delta review D3: a pair written exactly at a bound between keys loads
/// despite float rounding, and the values a refusal suggests are rounded
/// to 0.1 on the safe side and load.
#[test]
fn runaway_bounds_round_and_suggest_loadable_values() {
    let hot = |r: &str| {
        with(&format!(
            "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    sensor-type \"epcos-b57560g104f\"\n    max-temp 285\n    max-target 270\n    runaway {{ {r} }}\n}}\n"
        ))
    };
    // Exactly at the bound (6 x 10.1 = 60.599999..., 10 x 3.3 = 33.000...).
    for (n, r) in [
        ("sr10.1", "stuck-rise 10.1; stuck-grace 60.6"),
        ("sr10.7", "stuck-rise 10.7; stuck-grace 64.2"),
        ("hr3.3", "heating-rise 3.3; heating-window 33"),
        ("hr1.1", "heating-rise 1.1; heating-window 15.5"),
        ("dr2.3", "device-rise 2.3; device-window 23"),
    ] {
        load(&format!("round-{n}"), &[("p.kdl", &hot(r))]).unwrap_or_else(|e| panic!("{r}: {e}"));
    }
    // Refused: the help's suggestions load.
    for (n, r, help, fixes) in [
        (
            "sg",
            "stuck-rise 10.1; stuck-grace 61",
            "use `stuck-grace` at most 60.6 s or `stuck-rise` at least 10.2 °C",
            [
                "stuck-rise 10.1; stuck-grace 60.6",
                "stuck-rise 10.2; stuck-grace 61",
            ],
        ),
        (
            "hw",
            "heating-rise 3.3; heating-window 32.9",
            "use `heating-window` at least 33 s or `heating-rise` at most 3.2 °C",
            [
                "heating-rise 3.3; heating-window 33",
                "heating-rise 3.2; heating-window 32.9",
            ],
        ),
    ] {
        let e = errors(&format!("suggest-{n}"), &[("p.kdl", &hot(r))]);
        assert!(
            e.iter()
                .any(|d| d.help.as_deref().is_some_and(|h| h.ends_with(help))),
            "{r}: {e:?}"
        );
        for f in fixes {
            load(
                &format!("suggest-ok-{n}-{}", f.len()),
                &[("p.kdl", &hot(f))],
            )
            .unwrap_or_else(|e| panic!("{f}: {e}"));
        }
    }
}

/// Delta review 2, D2-2: a help text never suggests a value outside the
/// key's own range. Walks refusals (bed and hotend, bang-bang and model,
/// including the two reviewed cases), reads every "`key` at least|most V"
/// out of the help, checks V is in the key's range and that the config
/// with that one value changed loads.
#[test]
fn refusal_help_suggests_only_values_in_range() {
    let heater = |bed: bool, control: &str, r: &[(&str, &str)]| {
        let (name, max, target, out, sen, st) = if bed {
            ("bed", 130, 120, "HB", "THB", "ntc-100k-3950")
        } else {
            ("hotend", 285, 270, "HE0", "TH0", "epcos-b57560g104f")
        };
        let r: String = r.iter().map(|(k, v)| format!("{k} {v}; ")).collect();
        with(&format!(
            "heater \"{name}\" output=\"main:{out}\" sensor=\"main:{sen}\" {{\n    sensor-type \"{st}\"\n    max-temp {max}\n    max-target {target}\n    {control}\n    runaway {{ {r}}}\n}}\n"
        ))
    };
    let model =
        |dt: u32| format!("control \"model\" {{ gain 600; time-constant 220; dead-time {dt}; }}");
    type Case<'a> = (&'a str, bool, String, Vec<(&'a str, &'a str)>);
    let cases: Vec<Case> = vec![
        // The reviewed bed: a window of 150 s is beyond the device's 120 s.
        (
            "bed-device-rise-5",
            true,
            String::new(),
            vec![("device-rise", "5")],
        ),
        // The reviewed model: stuck-rise 60 is beyond 50.
        ("model-dead-time-120", false, model(120), vec![]),
        (
            "bed-heating-rise-5",
            true,
            String::new(),
            vec![("heating-rise", "5")],
        ),
        (
            "hot-heating-rise-40",
            false,
            String::new(),
            vec![("heating-rise", "40")],
        ),
        (
            "hot-device-rise-12",
            false,
            String::new(),
            vec![("device-rise", "12")],
        ),
        (
            "hot-stuck-grace-300",
            false,
            String::new(),
            vec![("stuck-grace", "300")],
        ),
        (
            "bed-stuck-grace-61",
            true,
            String::new(),
            vec![("stuck-grace", "61")],
        ),
        (
            "hot-model-window-41",
            false,
            model(2),
            vec![("heating-window", "41")],
        ),
        ("hot-model-dead-time-25", false, model(25), vec![]),
        (
            "bed-model-window-150",
            true,
            model(2),
            vec![("heating-window", "150")],
        ),
    ];
    let mut suggested = 0;
    for (n, bed, control, r) in cases {
        let e = errors(
            &format!("range-{n}"),
            &[("p.kdl", &heater(bed, &control, &r))],
        );
        for d in &e {
            let Some(help) = d.help.as_deref() else {
                continue;
            };
            let mut rest = help;
            while let Some(i) = rest.find(" at ") {
                let before = &rest[..i];
                let after = &rest[i + 4..];
                rest = after;
                let Some(key) = before
                    .rsplit_once('`')
                    .and_then(|(b, _)| b.rsplit_once('`'))
                    .map(|(_, k)| k)
                else {
                    continue;
                };
                let Some(&(_, lo, hi, _, _)) = RUNAWAY_BOUNDS.iter().find(|b| b.0 == key) else {
                    continue;
                };
                let (least, val) = if let Some(v) = after.strip_prefix("least ") {
                    (true, v)
                } else if let Some(v) = after.strip_prefix("most ") {
                    (false, v)
                } else {
                    continue;
                };
                let _ = least;
                let v: f64 = val.split(' ').next().unwrap().parse().unwrap();
                assert!(
                    (lo..=hi).contains(&v),
                    "{n}: `{key}` {v} suggested outside {lo}..={hi}: {help}"
                );
                let mut fixed: Vec<(&str, String)> =
                    r.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
                match fixed.iter_mut().find(|(k, _)| *k == key) {
                    Some(f) => f.1 = v.to_string(),
                    None => fixed.push((
                        RUNAWAY_BOUNDS.iter().find(|b| b.0 == key).unwrap().0,
                        v.to_string(),
                    )),
                }
                let fr: Vec<(&str, &str)> = fixed.iter().map(|(k, v)| (*k, v.as_str())).collect();
                load(
                    &format!("range-ok-{n}-{key}"),
                    &[("p.kdl", &heater(bed, &control, &fr))],
                )
                .unwrap_or_else(|e| panic!("{n}: `{key}` {v}: {e}"));
                suggested += 1;
            }
        }
    }
    assert!(
        suggested >= 6,
        "the walk found only {suggested} suggestions"
    );
    // The reviewed cases, by text: the bed is told only about the rise,
    // the model hotend about nothing it can set alone.
    let e = errors(
        "range-bed",
        &[("p.kdl", &heater(true, "", &[("device-rise", "5")]))],
    );
    assert!(
        e.iter().any(|d| {
            let h = d.help.as_deref().unwrap_or("");
            h.contains("`device-rise` at most") && !h.contains("`device-window` at least")
        }),
        "{e:?}"
    );
    let e = errors(
        "range-model",
        &[("p.kdl", &heater(false, &model(120), &[]))],
    );
    assert!(
        e.iter().any(|d| {
            let h = d.help.as_deref().unwrap_or("");
            h.contains("no value of these keys alone") && !h.contains("`stuck-rise` at least")
        }),
        "{e:?}"
    );
}

/// Every key of `RUNAWAY_BOUNDS` sets its own field (review finding 6:
/// the resolve match used to fall through to `stuck-time`).
#[test]
fn every_runaway_key_has_its_own_field() {
    let mut r = kiseki_config::thermal::RunawayConfig {
        heating_window: 0.0,
        heating_rise: 0.0,
        hold_band: 0.0,
        hold_time: 0.0,
        stuck_rise: 0.0,
        stuck_grace: 0.0,
        passive_ceiling: 0.0,
        device_window: 0.0,
        device_rise: 0.0,
        jump: 0.0,
        stuck_time: 0.0,
    };
    for (i, b) in RUNAWAY_BOUNDS.iter().enumerate() {
        let slot = kiseki_config::thermal::runaway_slot(&mut r, b.0)
            .unwrap_or_else(|| panic!("{} has no field", b.0));
        *slot = i as f64 + 1.0;
    }
    let mut v = [
        r.heating_window,
        r.heating_rise,
        r.hold_band,
        r.hold_time,
        r.stuck_rise,
        r.stuck_grace,
        r.passive_ceiling,
        r.device_window,
        r.device_rise,
        r.jump,
        r.stuck_time,
    ];
    v.sort_by(f64::total_cmp);
    assert_eq!(v, std::array::from_fn(|i| i as f64 + 1.0));
    assert!(kiseki_config::thermal::runaway_slot(&mut r, "nope").is_none());
}

/// A heater `hotend` on the SKR Mini E3's hotend output.
const HOTEND: &str = "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {\n    sensor-type \"pt1000\"\n    max-temp 280\n    max-target 270\n}\n";

/// `MIN` with an extruder stepper `ex`, a heater `hotend` and a fan
/// `part`, then `extra`.
fn with_parts(extra: &str) -> String {
    with(&format!(
        "stepper \"ex\" motor=\"main:E\" {{\n    rotation-distance 7\n    run-current 0.5\n}}\n\
         heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    sensor-type \"pt1000\"\n    max-temp 280\n    max-target 270\n}}\n\
         fan \"part\" output=\"main:FAN0\"\n{extra}"
    ))
}

const TOOLHEAD: &str = "toolhead \"t0\" {\n    heater \"hotend\"\n    part-fan \"part\"\n    extruder {\n        stepper \"ex\"\n        max-velocity 30\n    }\n}\n";

#[test]
fn toolhead_owns_the_extruder() {
    let c = load("th-ok", &[("p.kdl", &with_parts(TOOLHEAD))]).unwrap();
    let t = c.toolhead().unwrap();
    assert_eq!(
        (
            t.name.as_str(),
            t.tool,
            t.heater.as_deref(),
            t.part_fan.as_deref()
        ),
        ("t0", 0, Some("hotend"), Some("part"))
    );
    let x = c.extruder().unwrap();
    assert_eq!(
        (
            x.steppers
                .iter()
                .map(|&i| c.steppers[i].name.as_str())
                .collect::<Vec<_>>(),
            x.max_velocity,
            x.max_only_velocity,
            x.min_extrude_temp
        ),
        (vec!["ex"], 30.0, 30.0, 170.0)
    );
    assert_eq!(
        c.steppers[x.steppers[0]].drives,
        Drives::Extruder { toolhead: 0 }
    );
    // The heater carries its extruder's minimum.
    assert_eq!(c.heaters[0].min_extrude_temp, Some(170.0));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    // `min-extrude-temp` on the extruder; a heater without an extruder.
    let c = load(
        "th-min",
        &[(
            "p.kdl",
            &with_parts(&TOOLHEAD.replace("max-velocity 30", "min-extrude-temp 190")),
        )],
    )
    .unwrap();
    assert_eq!(c.extruder().unwrap().min_extrude_temp, 190.0);
    let c = load(
        "th-heater-only",
        &[(
            "p.kdl",
            &with_parts("toolhead \"t0\" {\n    heater \"hotend\"\n}\nstepper \"spare\" motor=\"main:E\" { rotation-distance 7; }\n")
                .replace("stepper \"ex\" motor=\"main:E\" {\n    rotation-distance 7\n    run-current 0.5\n}\n", ""),
        )],
    );
    // The spare stepper drives nothing: refused as any unmapped stepper.
    assert!(c.is_err());
    let c = load(
        "th-heater-only-ok",
        &[(
            "p.kdl",
            &with_parts("toolhead \"t0\" {\n    heater \"hotend\"\n}\n").replace(
                "stepper \"ex\" motor=\"main:E\" {\n    rotation-distance 7\n    run-current 0.5\n}\n",
                "",
            ),
        )],
    )
    .unwrap();
    assert!(c.extruder().is_none() && c.tool_heater() == Some("hotend"));
    // Without a toolhead: no extruder, M104 and M106 address nothing.
    let c = load("th-none", &[("p.kdl", MIN)]).unwrap();
    assert!(c.toolhead().is_none() && c.extruder().is_none() && c.part_fan().is_none());
}

/// The old forms are refused, each at its line, all in one run, with the
/// toolhead block to write from the config's own names.
#[test]
fn old_extruder_forms_are_refused() {
    let old = MIN.replace(
        "    z \"stepper-z\"\n",
        "    z \"stepper-z\"\n    e \"ex\"\n",
    ) + "stepper \"ex\" motor=\"main:E\" {\n    rotation-distance 7\n    run-current 0.5\n}\n\
           heater \"nozzle\" output=\"main:HE0\" sensor=\"main:TH0\" {\n    sensor-type \"pt1000\"\n    max-temp 280\n    max-target 270\n    min-extrude-temp 185\n}\n\
           extruder {\n    heater \"nozzle\"\n    max-velocity 30\n}\n";
    let e = errors("th-old", &[("p.kdl", &old)]);
    let msg = |m: &str| {
        e.iter()
            .find(|d| d.message == m)
            .unwrap_or_else(|| panic!("{m}: {e:?}"))
    };
    let d = msg("kinematics: role `e` is gone: the extruder belongs to a toolhead");
    assert_eq!(
        d.help.as_deref(),
        Some(
            "write `toolhead \"t0\" { heater \"nozzle\"; extruder { stepper \"ex\" } }` and take `e` out of kinematics"
        )
    );
    assert_eq!(d.location.map(|l| l.0), Some(14));
    let d = msg("`extruder` belongs inside a `toolhead` now");
    assert_eq!(
        d.help.as_deref(),
        Some(
            "move this block into `toolhead \"t0\" { ... }`, add `stepper \"ex\"` to it, and move its `heater \"nozzle\"` up to the toolhead"
        )
    );
    assert_eq!(d.location.map(|l| l.0), Some(56));
    let d = msg("`min-extrude-temp` belongs to the extruder");
    assert_eq!(
        d.help.as_deref(),
        Some("write it in `toolhead \"t0\" { extruder { min-extrude-temp 185 } }`")
    );
    assert_eq!(d.location.map(|l| l.0), Some(54));
    assert_eq!(e.len(), 3, "{e:?}");
    // Without a heater line the heater named `hotend` is suggested; a
    // declared toolhead's name is used; a group=#false role is kept.
    let old = with_parts(
        "toolhead \"tool\" {\n    heater \"hotend\"\n}\nextruder {\n    max-velocity 30\n}\n",
    )
    .replace(
        "    z \"stepper-z\"\n",
        "    z \"stepper-z\"\n    e \"ex\" \"ex2\" group=#false\n",
    );
    let e = errors("th-old-2", &[("p.kdl", &old)]);
    assert!(
        has(
            &e,
            "write `toolhead \"tool\" { heater \"hotend\"; part-fan \"part\"; extruder { stepper \"ex\" \"ex2\" group=#false } }` and take `e` out of kinematics"
        ),
        "{e:?}"
    );
    assert!(
        has(
            &e,
            "move this block into `toolhead \"tool\" { ... }`, add `stepper \"ex\" \"ex2\" group=#false` to it, and name the heater in the toolhead: `heater \"hotend\"`, and name the part fan in it: `part-fan \"part\"`"
        ),
        "{e:?}"
    );
    // The part fan suggested is the one M106 without `P` drove before:
    // the manual fan named `part`, else the first manual fan (a
    // heater-linked, `with-motors` or `cool` fan is not one); none is
    // suggested when the declared toolhead names one already.
    let fans = |fans: &str, toolhead: &str| {
        let old = with_parts(&format!("{toolhead}extruder {{\n    max-velocity 30\n}}\n"))
            .replace("fan \"part\" output=\"main:FAN0\"\n", fans)
            .replace(
                "    z \"stepper-z\"\n",
                "    z \"stepper-z\"\n    e \"ex\"\n",
            );
        errors("th-old-fan", &[("p.kdl", &old)])
            .into_iter()
            .find(|d| d.message.starts_with("kinematics: role `e` is gone"))
            .and_then(|d| d.help)
            .unwrap()
    };
    let heat_sink = "fan \"hs\" output=\"main:FAN1\" {\n    heater \"hotend\"\n}\n";
    let bay = "fan \"bay\" output=\"main:FAN2\" { with-motors; }\n";
    let h = fans(
        &format!("{heat_sink}{bay}fan \"f0\" output=\"main:FAN0\"\n"),
        "",
    );
    assert!(
        h.contains("heater \"hotend\"; part-fan \"f0\"; extruder"),
        "{h}"
    );
    let h = fans(
        "fan \"f0\" output=\"main:FAN0\"\nfan \"part\" output=\"main:FAN1\"\n",
        "",
    );
    assert!(h.contains("part-fan \"part\";"), "{h}");
    let h = fans(heat_sink, "");
    assert!(!h.contains("part-fan"), "{h}");
    let h = fans(
        "fan \"part\" output=\"main:FAN0\"\n",
        "toolhead \"t0\" {\n    heater \"hotend\"\n    part-fan \"part\"\n}\n",
    );
    assert!(!h.contains("part-fan"), "{h}");
    // A heater's minimum where the extruder writes its own: the
    // extruder's holds, the heater's line goes.
    let e = errors(
        "th-old-min",
        &[(
            "p.kdl",
            &with_parts(&TOOLHEAD.replace(
                "        max-velocity 30\n",
                "        max-velocity 30\n        min-extrude-temp 200\n",
            ))
            .replace(
                "    max-target 270\n",
                "    max-target 270\n    min-extrude-temp 190\n",
            ),
        )],
    );
    assert!(
        has(
            &e,
            "the extruder writes its own `min-extrude-temp 200`, which holds: remove this line"
        ),
        "{e:?}"
    );
    // `cargo fw` (the firmware-mode load) refuses the old forms too.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-th-old-fw");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), &old).unwrap();
    let e = PrinterConfig::load_firmware(
        dir.join("p.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap_err()
    .0;
    assert!(
        has(
            &e,
            "kinematics: role `e` is gone: the extruder belongs to a toolhead"
        ) && has(&e, "`extruder` belongs inside a `toolhead` now"),
        "{e:?}"
    );
    // `heater` inside a toolhead's extruder.
    let e = errors(
        "th-x-heater",
        &[(
            "p.kdl",
            &with_parts(&TOOLHEAD.replace(
                "        stepper \"ex\"\n",
                "        stepper \"ex\"\n        heater \"hotend\"\n",
            )),
        )],
    );
    let d = e
        .iter()
        .find(|d| d.message == "the extruder's heater is the toolhead's")
        .unwrap();
    assert_eq!(
        d.help.as_deref(),
        Some("write `heater \"hotend\"` in the toolhead")
    );
}

#[test]
fn toolhead_rules() {
    let err = |test: &str, text: &str, want: &str| {
        let e = errors(test, &[("p.kdl", text)]);
        assert!(has(&e, want), "{test}: {want}: {e:?}");
    };
    // References, with did-you-mean.
    err(
        "th-ref-heater",
        &with_parts(&TOOLHEAD.replace("heater \"hotend\"", "heater \"hotnd\"")),
        "toolhead `t0`: no heater named `hotnd`",
    );
    err(
        "th-ref-heater-dym",
        &with_parts(&TOOLHEAD.replace("heater \"hotend\"", "heater \"hotnd\"")),
        "did you mean `hotend`?",
    );
    err(
        "th-ref-fan",
        &with_parts(&TOOLHEAD.replace("part-fan \"part\"", "part-fan \"prt\"")),
        "toolhead `t0`: no fan named `prt`",
    );
    err(
        "th-ref-stepper",
        &with_parts(&TOOLHEAD.replace("stepper \"ex\"", "stepper \"ex\" \"ey\"")),
        "`toolhead \"t0\" extruder`: no stepper named `ey`",
    );
    // A bound fan as the part fan.
    let bound = with_parts(TOOLHEAD).replace(
        "fan \"part\" output=\"main:FAN0\"",
        "fan \"part\" output=\"main:FAN0\" {\n    heater \"hotend\"\n    on-above 50\n}",
    );
    err(
        "th-bound-fan",
        &bound,
        "toolhead `t0`: fan `part` is set by its `heater` link rule, so it cannot be the part fan",
    );
    // A heater only, no extruder: fine. Neither: refused. An extruder
    // without heater or stepper: refused.
    err(
        "th-empty",
        &with_parts("toolhead \"t0\" {\n    part-fan \"part\"\n}\n"),
        "toolhead `t0` has neither a heater nor an extruder",
    );
    err(
        "th-no-heater",
        &with_parts(&TOOLHEAD.replace("    heater \"hotend\"\n", "")),
        "toolhead `t0` has an extruder but no `heater`",
    );
    err(
        "th-no-stepper",
        &with_parts(&TOOLHEAD.replace("        stepper \"ex\"\n", "")),
        "toolhead `t0`: its extruder has no `stepper`",
    );
    // A stepper in a role and in an extruder.
    err(
        "th-twice",
        &with_parts(&TOOLHEAD.replace("stepper \"ex\"", "stepper \"stepper-z\"")),
        "stepper `stepper-z` is mapped twice (by kinematics role `z` and by `toolhead \"t0\" extruder`)",
    );
    // The extruder stepper unmapped: the hint names the toolhead.
    err(
        "th-unmapped",
        &with_parts(""),
        "or in a toolhead's `extruder { stepper \"ex\" }`",
    );
    // tool= rules: range, the `t<n>` name.
    err(
        "th-tool-range",
        &with_parts(&TOOLHEAD.replace("toolhead \"t0\"", "toolhead \"t0\" tool=100")),
        "`tool=100`: a tool number is 0 to 99",
    );
    err(
        "th-tool-name",
        &with_parts(&TOOLHEAD.replace("toolhead \"t0\"", "toolhead \"t0\" tool=1")),
        "toolhead `t0` is tool 1: its name reads as tool 0",
    );
    err(
        "th-tool-name-2",
        &with_parts(&TOOLHEAD.replace("toolhead \"t0\"", "toolhead \"t2\"")),
        "toolhead `t2` is tool 0: its name reads as tool 2",
    );
    let c = load(
        "th-tool-1",
        &[(
            "p.kdl",
            &with_parts(&TOOLHEAD.replace("toolhead \"t0\"", "toolhead \"left\" tool=1")),
        )],
    )
    .unwrap();
    assert_eq!(
        (
            c.toolhead().unwrap().name.as_str(),
            c.toolhead().unwrap().tool
        ),
        ("left", 1)
    );
    // Unknown children.
    err(
        "th-unknown",
        &with_parts(&TOOLHEAD.replace(
            "    part-fan \"part\"\n",
            "    part-fan \"part\"\n    nozzle 0.4\n",
        )),
        "unknown node `nozzle` in `toolhead`",
    );
}

/// Two toolheads: every check runs on both, then the load is refused
/// (tool changing is not built; user decision 2026-12-19).
#[test]
fn two_toolheads_are_checked_then_refused() {
    let two = with_parts(
        "fan \"part1\" output=\"main:FAN1\"\n\
         toolhead \"left\" tool=0 {\n    heater \"hotend\"\n    part-fan \"part\"\n    extruder { stepper \"ex\"; }\n}\n\
         toolhead \"right\" tool=1 {\n    heater \"hotend\"\n    part-fan \"part1\"\n}\n",
    );
    let e = errors("th-two", &[("p.kdl", &two)]);
    assert!(
        has(
            &e,
            "toolhead `right`: heater `hotend` is already toolhead `left`'s heater"
        ),
        "{e:?}"
    );
    let d = e
        .iter()
        .find(|d| d.message.starts_with("two toolheads"))
        .unwrap();
    assert_eq!(
        d.message,
        "two toolheads (`left`, tool 0; `right`, tool 1): tool changing is not built, so a config may declare one toolhead"
    );
    assert_eq!(
        d.help.as_deref(),
        Some(
            "keep the toolhead you print with; `remove toolhead \"right\"` in a layer above takes the other out"
        )
    );
    assert_eq!(e.len(), 2, "{e:?}");
    // Each checked: tool= required, numbers once, a fan once.
    let bad = with_parts(
        "toolhead \"a\" {\n    heater \"hotend\"\n    part-fan \"part\"\n}\n\
         toolhead \"b\" tool=0 {\n    part-fan \"part\"\n}\n\
         toolhead \"c\" tool=0 {\n    heater \"hotend\"\n}\n",
    );
    let e = errors("th-two-bad", &[("p.kdl", &bad)]);
    for want in [
        "toolhead `a` needs `tool=`: the config has more than one toolhead",
        "toolhead `c`: tool 0 is already toolhead `b`'s",
        "toolhead `b`: fan `part` is already toolhead `a`'s part fan",
        "toolhead `b` has neither a heater nor an extruder",
        "toolhead `c`: heater `hotend` is already toolhead `a`'s heater",
        "three toolheads (`a`; `b`, tool 0; `c`, tool 0)",
    ] {
        assert!(has(&e, want), "{want}: {e:?}");
    }
    // A layer above takes one out: loads.
    let dir_files = [
        (
            "p.kdl",
            "format-version 1\ninclude \"base.kdl\"\nremove toolhead \"right\"\n",
        ),
        ("base.kdl", two.as_str()),
    ];
    let c = load("th-two-removed", &dir_files).unwrap();
    assert_eq!(c.toolheads.len(), 1);
}

/// Layering: a machine file changes the extruder's values and removes the
/// part fan; the extruder and its retraction merge recursively.
#[test]
fn toolhead_layers() {
    let base = with_parts(
        "toolhead \"t0\" {\n    heater \"hotend\"\n    part-fan \"part\"\n    extruder {\n        stepper \"ex\"\n        max-velocity 30\n        retraction { length 1; speed 20; }\n    }\n}\n",
    );
    let top = "format-version 1\ninclude \"base.kdl\"\ntoolhead \"t0\" {\n    remove part-fan\n    extruder {\n        pressure-advance 0.035\n        retraction { speed 25; }\n    }\n}\n";
    let c = load("th-layers", &[("p.kdl", top), ("base.kdl", &base)]).unwrap();
    let x = c.extruder().unwrap();
    assert_eq!(
        (
            x.max_velocity,
            x.pressure_advance,
            x.retraction.map(|r| (r.length, r.speed)),
            c.part_fan()
        ),
        (30.0, 0.035, Some((1.0, 25.0)), None)
    );
    // `depends-on toolhead "t0" extruder` guards a block by the
    // extruder's values.
    let guarded = |v: &str| {
        format!(
            "format-version 1\ninclude \"base.kdl\"\naxis \"x\" {{\n    depends-on toolhead \"t0\" extruder {{ max-velocity {v}; }}\n    position-max 190\n}}\n"
        )
    };
    let c = load(
        "th-depends",
        &[("p.kdl", &guarded("30")), ("base.kdl", &base)],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).max, 190.0);
    let c = load(
        "th-depends-no",
        &[("p.kdl", &guarded("31")), ("base.kdl", &base)],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).max, 200.0);
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("depends on `toolhead \"t0\" extruder`")),
        "{:?}",
        c.warnings
    );
}

#[test]
fn max_target_must_be_below_max_temp() {
    let heater = |t: &str| {
        with(&format!(
            "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {{\n    sensor-type \"pt1000\"\n    max-temp 280\n    max-target {t}\n}}\n"
        ))
    };
    for t in ["280", "300"] {
        let e = errors("max_target_bad", &[("p.kdl", &heater(t))]);
        assert!(has(&e, "must be strictly below max-temp"), "{t}");
    }
    let c = load("max_target_ok", &[("p.kdl", &heater("279"))]).unwrap();
    assert_eq!(c.heaters[0].max_target, 279.0);
    // Missing: the diagnostic names the setting and suggests a value.
    let text = with(
        "heater \"hotend\" output=\"main:HE0\" sensor=\"main:TH0\" {\n    sensor-type \"pt1000\"\n    max-temp 280\n}\n",
    );
    let e = errors("max_target_missing", &[("p.kdl", &text)]);
    assert!(has(&e, "needs `max-target`"));
    assert!(has(&e, "max-target 270"));
}

// ------------------------------------------------------------------ socketed drivers

const OCTO: &str = r#"format-version 1
device "main" board="btt-octopus-v1.1-h723" {
    link "usb" sim=#true
    jumper "MOTOR0-DIAG" off
    jumper "MOTOR1-DIAG" off
    jumper "MOTOR2-DIAG" off
}
kinematics "cartesian" {
    max-velocity 200
    max-accel 2000
    x "stepper-x"
    y "stepper-y"
    z "stepper-z"
}
stepper "stepper-x" motor="main:MOTOR0" {
    rotation-distance 40
    driver "tmc2209" sense-ohm=0.11
    run-current 0.8
}
stepper "stepper-y" motor="main:MOTOR1" {
    rotation-distance 40
    driver "tmc2209" sense-ohm=0.11 address=2
    run-current 0.6
}
stepper "stepper-z" motor="main:MOTOR2" {
    rotation-distance 8
}
axis "x" {
    position-min 0
    position-max 200
    endstop "main:DIAG0" trigger="high"
    homing { direction "min"; speed 20; }
}
axis "y" {
    position-min 0
    position-max 200
    endstop "main:DIAG1" trigger="high"
    homing { direction "min"; speed 20; }
}
axis "z" {
    position-min 0
    position-max 200
    endstop "main:DIAG2" trigger="high"
    homing { direction "min"; speed 5; }
}
"#;

#[test]
fn socketed_tmc2209_modules() {
    let c = load("octo_ok", &[("p.kdl", OCTO)]).unwrap();
    let x = &c.steppers[0];
    assert_eq!(
        x.module,
        Some(DriverModule {
            kind: ModuleKind::Tmc2209,
            sense_ohm: Some(0.11),
            address: 0,
        })
    );
    // Configured over the socket's line, like a soldered TMC2209.
    let d = x.driver.as_ref().unwrap();
    assert_eq!((d.address, d.sense_ohm, d.run_current), (0, 0.11, 0.8));
    assert_eq!(d.socket.as_deref(), Some("MOTOR0"));
    let y = c.steppers[1].driver.as_ref().unwrap();
    assert_eq!((y.address, y.socket.as_deref()), (2, Some("MOTOR1")));
    assert!(c.steppers[2].module.is_none() && c.steppers[2].driver.is_none());

    // A tmc2209 module must get its current.
    let t = OCTO.replacen("    run-current 0.8\n", "", 1);
    assert!(has(
        &errors("octo_nocurrent", &[("p.kdl", &t)]),
        "needs `run-current`"
    ));
    // Above the module's maximum with its sense resistor.
    let t = OCTO.replacen("run-current 0.8", "run-current 2.5", 1);
    assert!(has(
        &errors("octo_hw", &[("p.kdl", &t)]),
        "above the TMC2209"
    ));
    // Address range.
    let t = OCTO.replacen("address=2", "address=4", 1);
    assert!(has(
        &errors("octo_addr", &[("p.kdl", &t)]),
        "address must be 0..=3"
    ));
    // A socket with run-current but no module named.
    let t = OCTO.replacen(
        "rotation-distance 8\n",
        "rotation-distance 8\n    run-current 0.8\n",
        1,
    );
    assert!(has(
        &errors("octo_nomodule", &[("p.kdl", &t)]),
        "module socket"
    ));
    // sense-ohm is required; module kinds are a closed list.
    let t = OCTO.replacen("driver \"tmc2209\" sense-ohm=0.11", "driver \"tmc2209\"", 1);
    assert!(has(&errors("octo_nosense", &[("p.kdl", &t)]), "sense-ohm"));
    // A TMC5160 module in an Octopus socket (SPI1, the line its chip
    // select): no `address`, and a run current within its full scale.
    let t = OCTO.replacen(
        "driver \"tmc2209\" sense-ohm=0.11",
        "driver \"tmc5160\" sense-ohm=0.075 address=1",
        1,
    );
    assert!(has(
        &errors("octo_5160_addr", &[("p.kdl", &t)]),
        "no `address`"
    ));
    let t = OCTO.replacen("driver \"tmc2209\"", "driver \"tmc4242\"", 1);
    errors("octo_kind", &[("p.kdl", &t)]);
    // A module on a soldered driver is refused.
    let t = MIN.replacen(
        "rotation-distance 40\n",
        "rotation-distance 40\n    driver \"tmc2209\" sense-ohm=0.11\n",
        1,
    );
    assert!(has(
        &errors("skr_module", &[("p.kdl", &t)]),
        "soldered driver"
    ));
}

#[test]
fn unconfigurable_socket_modules_refuse_settings_and_warn_about_current() {
    let c = load("octo_warn", &[("p.kdl", OCTO)]).unwrap();
    // Only z (no module named) warns: x and y are configured over UART.
    let w: Vec<String> = c
        .warnings
        .iter()
        .map(|w| w.message.clone())
        .filter(|m| m.contains("VREF"))
        .collect();
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("MOTOR2"));
    // Driver settings on a tmc2209 socket module are accepted.
    let t = OCTO.replacen(
        "run-current 0.8\n",
        "run-current 0.8\n    hold-fraction 0.3\n    driver-mode \"spreadcycle\"\n    interpolate #false\n    max-current 1.0\n",
        1,
    );
    let c = load("octo_settings", &[("p.kdl", &t)]).unwrap();
    let d = c.steppers[0].driver.as_ref().unwrap();
    assert_eq!((d.hold_fraction, d.interpolate), (0.3, false));

    // Refused on a socket without a module and on a `plain` module.
    for line in [
        "hold-fraction 0.3",
        "driver-mode \"spreadcycle\"",
        "interpolate #false",
    ] {
        let t = OCTO.replacen(
            "rotation-distance 8\n",
            &format!("rotation-distance 8\n    {line}\n"),
            1,
        );
        let e = errors("octo_ignored", &[("p.kdl", &t)]);
        assert!(
            has(&e, "silently ignored") && has(&e, "names no module"),
            "{line}: {e:?}"
        );
        let t = OCTO.replacen(
            "rotation-distance 8\n",
            &format!("rotation-distance 8\n    driver \"plain\"\n    {line}\n"),
            1,
        );
        let e = errors("octo_plain", &[("p.kdl", &t)]);
        assert!(has(&e, "`plain` module"), "{line}: {e:?}");
    }
    let t = OCTO.replacen(
        "rotation-distance 8\n",
        "rotation-distance 8\n    driver \"plain\"\n    run-current 0.5\n",
        1,
    );
    assert!(has(
        &errors("octo_plain_i", &[("p.kdl", &t)]),
        "`plain` module"
    ));
    // A plain module loads, warns about VREF, has no driver config.
    let t = OCTO.replacen(
        "rotation-distance 8\n",
        "rotation-distance 8\n    driver \"plain\"\n",
        1,
    );
    let c = load("octo_plain_ok", &[("p.kdl", &t)]).unwrap();
    assert_eq!(
        c.steppers[2].module.as_ref().unwrap().kind,
        ModuleKind::Plain
    );
    assert!(c.steppers[2].driver.is_none());
    let t = OCTO.replacen(
        "rotation-distance 8\n",
        "rotation-distance 8\n    driver \"plain\" sense-ohm=0.1\n",
        1,
    );
    assert!(has(
        &errors("octo_plain_s", &[("p.kdl", &t)]),
        "no `sense-ohm`"
    ));
    // sense-ohm outside the stepper-module range.
    for v in ["0.001", "2.5"] {
        let t = OCTO.replacen("sense-ohm=0.11", &format!("sense-ohm={v}"), 1);
        assert!(has(&errors("octo_sense", &[("p.kdl", &t)]), "sense-ohm"));
    }
}

/// The Sovol Zero main board (ksk-on50): X/Y soldered TMC5160s on the
/// bit-banged `DRV-SPI`, Z a soldered TMC2209 on its own line PA6.
const SOVOL: &str = r#"format-version 1
device "main" board="sovol-zero-main" {
    link "usb" id="sovol-main"
}
spi-bus "drivers" from="main:DRV-SPI-BUS"
kinematics "corexy" {
    max-velocity 300
    max-accel 3000
    a "belt-a"
    b "belt-b"
    z "stepper-z"
}
stepper "belt-a" motor="main:X" {
    rotation-distance 40
    driver bus="drivers"
    run-current 1.5
}
stepper "belt-b" motor="main:Y" {
    rotation-distance 40
    driver bus="drivers"
    run-current 1.5
}
stepper "stepper-z" motor="main:Z" {
    rotation-distance 8
    run-current 0.8
}
axis "x" {
    position-min 0
    position-max 150
    endstop "main:LIMIT_X" trigger="low"
    homing { direction "min"; speed 20; }
}
axis "y" {
    position-min 0
    position-max 150
    endstop "main:LIMIT_Y" trigger="low"
    homing { direction "min"; speed 20; }
}
axis "z" {
    position-min 0
    position-max 150
    endstop "main:DOOR_DET" trigger="low"
    homing { direction "min"; speed 5; }
}
"#;

#[test]
fn soldered_tmc2209_on_its_own_line() {
    let c = load("sovol_ok", &[("p.kdl", SOVOL)]).unwrap();
    let z = &c.steppers[2];
    assert!(z.module.is_none());
    let d = z.driver.as_ref().unwrap();
    assert_eq!(
        (d.kind, d.address, d.sense_ohm, d.socket.as_deref()),
        (ModuleKind::Tmc2209, 3, 0.150, Some("Z"))
    );
    assert!(c.warnings.iter().all(|w| !w.message.contains("VREF")));
    // Board facts: a printer config cannot name a module there (address
    // and sense resistor are the board's).
    let t = SOVOL.replacen(
        "rotation-distance 8\n",
        "rotation-distance 8\n    driver \"tmc2209\" sense-ohm=0.11 address=0\n",
        1,
    );
    assert!(has(
        &errors("sovol_module", &[("p.kdl", &t)]),
        "a soldered driver"
    ));
    // It must get its current; above the chip's maximum with 0.150 Ohm
    // (1.35 A RMS) is refused.
    let t = SOVOL.replacen("    run-current 0.8\n", "", 1);
    assert!(has(
        &errors("sovol_nocurrent", &[("p.kdl", &t)]),
        "needs `run-current`"
    ));
    let t = SOVOL.replacen("run-current 0.8", "run-current 1.5", 1);
    assert!(has(
        &errors("sovol_hw", &[("p.kdl", &t)]),
        "above the TMC2209"
    ));
    // The line is the stepper's pin: nothing else may use it.
    let t = SOVOL.replace("main:DOOR_DET", "main:@PA6");
    let e = errors("sovol_pin", &[("p.kdl", &t)]);
    assert!(has(&e, "PA6"), "{e:?}");
}

/// `MIN` with Z homing against probe `p` (`probe` text appended).
fn eddy_probe_cfg(probe: &str, homing: &str) -> String {
    let z = MIN.replace(
        "    endstop \"main:Z-STOP\" trigger=\"high\"\n    homing { direction \"min\"; speed 5; }",
        &format!("    endstop eddy-probe=\"p\"\n    homing {{ {homing} }}"),
    );
    assert!(z.contains("endstop eddy-probe"), "MIN changed");
    // Inside the probe-at reading window (1.5..4 with the default
    // calibration height 5), which `probe.at` checks at run time.
    format!("{z}{probe}\nprobing {{ scan-height 2.5; }}\n")
}

const CHIP: &str = "chip \"ldc1612\"; reference-clock \"external\" hz=12_000_000;";

#[test]
fn eddy_probe_config_forms_and_checks() {
    let ok_h = "direction \"min\"; speed 5; xy-position 100 100;";
    // Raw header pins: EXP1.4 = PB8 (SCL), EXP1.5 = PB9 (SDA).
    let c = load(
        "probe-pins",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!("i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"),
                ok_h,
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!(
        p.wire_bus(),
        kiseki_proto::EddyProbeBus::Pins {
            scl: 0x18,
            sda: 0x19
        }
    );
    // A board bus that does not exist.
    let e = errors(
        "probe-nobus",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C2-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
                ),
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "no i2c-bus `I2C2-BUS`") && has(&e, "I2C1"), "{e:?}");
    // SCL and SDA on one pin.
    let e = errors(
        "probe-same",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.4\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
                ),
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "same pin"), "{e:?}");
    // External clock without its frequency.
    let e = errors(
        "probe-hz",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" { chip \"ldc1612\"; }",
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "needs `reference-clock`"), "{e:?}");
    let e = errors(
        "probe-hz2",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" { chip \"ldc1612\"; reference-clock \"external\"; }",
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "needs `hz=`"), "{e:?}");
    // far-flags: default amplitude-high; none = all fatal; data-invalidating
    // flags cannot be tolerated.
    assert_eq!(p.far_status, kiseki_proto::EDDY_PROBE_STATUS_AHE);
    let c = load(
        "probe-far0",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!("i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} far-flags; }}"),
                ok_h,
            ),
        )],
    )
    .unwrap();
    assert_eq!(c.eddy_probe.unwrap().far_status, 0);
    for bad in ["under-range", "amplitude-low", "watchdog", "zero-count"] {
        let e = errors(
            &format!("probe-far-{bad}"),
            &[(
                "p.kdl",
                &eddy_probe_cfg(
                    &format!(
                        "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} far-flags \"{bad}\"; }}"
                    ),
                    ok_h,
                ),
            )],
        );
        assert!(has(&e, "stays fatal"), "{bad}: {e:?}");
    }
    // Unhomed approach bound: unset by default (the Z travel), settable, above the trigger.
    assert_eq!(p.max_approach, None);
    let c = load(
        "probe-approach",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} home-max-approach 25; }}"
                ),
                ok_h,
            ),
        )],
    )
    .unwrap();
    assert_eq!(c.eddy_probe.unwrap().max_approach, Some(25.0));
    let e = errors(
        "probe-approach-low",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} home-max-approach 2; }}"
                ),
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "not above home-trigger-height"), "{e:?}");
    // CLKIN below the datasheet's 2 MHz.
    let e = errors(
        "probe-clk-low",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" { chip \"ldc1612\"; reference-clock \"external\" hz=1_500_000; }",
                ok_h,
            ),
        )],
    );
    assert!(has(&e, "outside 2..40 MHz"), "{e:?}");
    // The coil goes to xy-position, the nozzle to xy-position - offset:
    // both must be inside the X/Y limits (0..200 here).
    let e = errors(
        "probe-coil-xy",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} offset x=-30 y=0; }}"
                ),
                "direction \"min\"; speed 5; xy-position 180 100;",
            ),
        )],
    );
    assert!(has(&e, "the nozzle is at X210"), "{e:?}");
    // Homing too fast for the latency budget, without xy-position, with
    // a second approach.
    let e = errors(
        "probe-fast",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
                ),
                "direction \"min\"; speed 20; second-speed 2;",
            ),
        )],
    );
    assert!(has(&e, "above the eddy probe's limit"), "{e:?}");
    // No `xy-position` is allowed (homing in place, user decision
    // 2026-12-02), but then calibration needs its own `calibration-xy`.
    assert!(!has(&e, "needs `xy-position`"), "{e:?}");
    assert!(has(&e, "give `calibration-xy`"), "{e:?}");
    assert!(has(&e, "do not apply to eddy-probe homing"), "{e:?}");
    // In place with `calibration-xy`: loads.
    let c = load(
        "probe-in-place",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} calibration-xy 100 100; }}"
                ),
                "direction \"min\"; speed 5;",
            ),
        )],
    )
    .unwrap();
    assert_eq!(
        c.axis(kiseki_config::Axis::Z).homing.as_ref().unwrap().xy,
        None
    );
    assert_eq!(c.eddy_probe.unwrap().calibration_xy, (100.0, 100.0));
    // Only Z, and the probe must exist.
    let e = errors(
        "probe-x",
        &[(
            "p.kdl",
            &MIN.replace(
                "    endstop \"main:X-STOP\" trigger=\"high\"",
                "    endstop eddy-probe=\"nope\"",
            ),
        )],
    );
    assert!(has(&e, "only Z homes against an eddy probe"), "{e:?}");
}

/// The eddy calibration is read from the saved data: a block written by
/// `FreqMap::saved_block` loads back to the same map; a changed chip
/// setting the config writes skips it (`depends-on`, a warning naming the
/// saved data); other settings (the `settings` line) leave it unused with
/// a warning; a damaged block or the old `calibration "<file>"` is an
/// error; an old `<stem>.eddy-probe.kdl` is reported as no longer read
/// (K-864).
#[test]
fn eddy_probe_calibration_is_read_from_saved_data() {
    let ok_h = "direction \"min\"; speed 5; xy-position 100 100;";
    let text = eddy_probe_cfg(
        &format!(
            "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} drive-current 15; }}"
        ),
        ok_h,
    );
    let c = load("probe-cal", &[("p.kdl", &text)]).unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!(
        p.chip_settings,
        [
            "chip \"ldc1612\"",
            "reference-clock \"external\" hz=12000000",
            "drive-current 15"
        ]
    );
    let pts: Vec<(f64, f64)> = (0..=50)
        .map(|i| {
            let h = f64::from(i) * 0.1;
            (h, 3.0e6 + 3.0e5 * (-(h + 2.75) / 2.0).exp())
        })
        .collect();
    let (m, _) = eddy_probe::FreqMap::fit(&pts, p.settings()).unwrap();
    let block = m.saved_block(&p);
    assert!(
        block.starts_with(
            "eddy-probe \"p\" {\n    depends-on eddy-probe \"p\" {\n        chip \"ldc1612\"\n"
        ),
        "{block}"
    );
    let saved = format!("format-version 1\n{block}");
    let c = load(
        "probe-cal2",
        &[("p.kdl", &text), ("p.saved-data.kdl", &saved)],
    )
    .unwrap();
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    let p2 = c.eddy_probe.unwrap();
    assert_eq!(p2.calibration, Some(m.clone()));
    assert_eq!(p2.calibration_problem, None);
    // A changed drive current: the block is skipped, not calibrated.
    let changed = text.replace("drive-current 15;", "drive-current 20;");
    let c = load(
        "probe-cal3",
        &[("p.kdl", &changed), ("p.saved-data.kdl", &saved)],
    )
    .unwrap();
    let p3 = c.eddy_probe.unwrap();
    assert!(p3.calibration.is_none());
    assert_eq!(
        p3.calibration_problem,
        Some(eddy_probe::CalibrationProblem::Missing)
    );
    assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
    let w = &c.warnings[0];
    assert!(
        w.message.contains("skipped this `eddy-probe \"p\"` block")
            && w.message
                .contains("`drive-current 15`, but here it is `drive-current 20`"),
        "{w:?}"
    );
    assert!(w.file.ends_with("p.saved-data.kdl"), "{w:?}");
    // Other settings the config does not write (a default changed, or the
    // block edited): the `settings` line leaves it unused, with a warning.
    let (m2, _) = eddy_probe::FreqMap::fit(&pts, "other".into()).unwrap();
    let c = load(
        "probe-cal4",
        &[
            ("p.kdl", &text),
            (
                "p.saved-data.kdl",
                &format!("format-version 1\n{}", m2.saved_block(&p)),
            ),
        ],
    )
    .unwrap();
    let p4 = c.eddy_probe.unwrap();
    assert!(p4.calibration.is_none());
    assert!(matches!(
        p4.calibration_problem,
        Some(eddy_probe::CalibrationProblem::Mismatch { .. })
    ));
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("other chip settings")
                && w.message.contains("p.saved-data.kdl")),
        "{:?}",
        c.warnings
    );
    // A damaged block is an error at its line.
    let e = errors(
        "probe-cal5",
        &[
            ("p.kdl", &text),
            ("p.saved-data.kdl", &saved.replace("rms", "rmz")),
        ],
    );
    assert!(has(&e, "rmz"), "{e:?}");
    assert!(e[0].file.ends_with("p.saved-data.kdl"), "{e:?}");
    // The old file option.
    let e = errors(
        "probe-cal6",
        &[(
            "p.kdl",
            &text.replace(
                "drive-current 15;",
                "drive-current 15; calibration \"x.kdl\";",
            ),
        )],
    );
    assert!(has(&e, "`calibration \"<file>\"` was removed"), "{e:?}");
    // An old calibration file beside the config is no longer read.
    let c = load(
        "probe-cal7",
        &[("p.kdl", &text), ("p.eddy-probe.kdl", "anything\n")],
    )
    .unwrap();
    assert!(c.eddy_probe.unwrap().calibration.is_none());
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("p.eddy-probe.kdl is no longer read")
                && w.help
                    .as_deref()
                    .unwrap_or("")
                    .contains("calibrate the probe again")),
        "{:?}",
        c.warnings
    );
}

/// `endstop stall=`: sensorless homing on a TMC2209's DIAG.
#[test]
fn sensorless_homing() {
    let stall = |s: &str| {
        MIN.replace("jumper \"X-DIAG\" off", "jumper \"X-DIAG\" on")
            .replacen("endstop \"main:X-STOP\" trigger=\"high\"", s, 1)
            .replacen("speed 20; }", "speed 40; }", 1)
    };
    let c = load(
        "stall-ok",
        &[("p.kdl", &stall("endstop stall=\"stepper-x\" threshold=70"))],
    )
    .unwrap();
    let a = c.axis(Axis::X);
    let st = a.stall.as_ref().unwrap();
    assert_eq!(
        (c.steppers[st.stepper].name.as_str(), st.threshold),
        ("stepper-x", 70)
    );
    assert_eq!(st.jumper.as_deref(), Some("X-DIAG"));
    let es = a.endstop.as_ref().unwrap();
    assert!(es.active_high && es.name == "X-STOP" && es.min_duration_us == 0.0);
    assert_eq!(
        a.homing.as_ref().unwrap().second_speed,
        None,
        "one approach"
    );
    assert!(
        c.summary().contains("jumper X-DIAG must be fitted"),
        "{}",
        c.summary()
    );
    for (name, src, msg) in [
        (
            "stall-unknown",
            stall("endstop stall=\"xx\" threshold=70"),
            "no such stepper",
        ),
        (
            "stall-axis",
            stall("endstop stall=\"stepper-y\" threshold=70"),
            "does not move axis",
        ),
        (
            "stall-thr0",
            stall("endstop stall=\"stepper-x\" threshold=0"),
            "not in 1..=255",
        ),
        (
            "stall-thr",
            stall("endstop stall=\"stepper-x\" threshold=256"),
            "not in 1..=255",
        ),
        (
            "stall-nothr",
            stall("endstop stall=\"stepper-x\""),
            "threshold",
        ),
        (
            "stall-jumper-off",
            stall("endstop stall=\"stepper-x\" threshold=70")
                .replace("jumper \"X-DIAG\" on", "jumper \"X-DIAG\" off"),
            "set `off`",
        ),
        (
            "stall-jumper-unstated",
            stall("endstop stall=\"stepper-x\" threshold=70")
                .replace("    jumper \"X-DIAG\" on\n", ""),
            "state that it is fitted",
        ),
        (
            "stall-slow",
            stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "speed 40; }",
                "speed 10; }",
                1,
            ),
            "it needs at least 0.5 rev/s there",
        ),
        (
            // 25 mm/s on 40 mm: 0.625 rev/s, DIAG enabled from 0.31 rev/s.
            "stall-enable-slow",
            stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "speed 40; }",
                "speed 25; }",
                1,
            ),
            "raise `speed` to at least 40 mm/s",
        ),
        (
            // 40 mm/s at 50 mm/s^2: 16 mm to speed, back-off 2 x 5 mm.
            "stall-accel",
            stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "speed 40; }",
                "speed 40; accel 50; }",
                1,
            ),
            "not less than the back-off of 2 x retract",
        ),
        (
            "stall-two-axes",
            stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "endstop \"main:Y-STOP\" trigger=\"high\"",
                "endstop stall=\"stepper-x\" threshold=70",
                1,
            ),
            "already the stall stepper of axis X",
        ),
        (
            "stall-second",
            stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "speed 40; }",
                "speed 40; second-speed 5; }",
                1,
            ),
            "one approach",
        ),
        (
            "stall-two-endstops",
            stall(
                "endstop stall=\"stepper-x\" threshold=70\n    endstop \"main:X-STOP\" trigger=\"high\"",
            ),
            "",
        ),
    ] {
        let e = errors(name, &[("p.kdl", &src)]);
        assert!(has(&e, msg), "{name}: {e:?}");
    }
    // At 1 rev/s (DIAG from 0.5 rev/s) and with a back-off beyond the
    // acceleration distance: accepted, no warning.
    let c = load(
        "stall-floor",
        &[(
            "p.kdl",
            &stall("endstop stall=\"stepper-x\" threshold=70").replacen(
                "speed 40; }",
                "speed 40; accel 100; }",
                1,
            ),
        )],
    )
    .unwrap();
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
}

/// `endstop stall=... current=A`: the homing current, validated like
/// `run-current` against every motor of the axis.
#[test]
fn sensorless_homing_current() {
    let stall = |s: &str| {
        MIN.replace("jumper \"X-DIAG\" off", "jumper \"X-DIAG\" on")
            .replacen("endstop \"main:X-STOP\" trigger=\"high\"", s, 1)
            .replacen("speed 20; }", "speed 40; }", 1)
    };
    let c = load(
        "stall-cur-ok",
        &[(
            "p.kdl",
            &stall("endstop stall=\"stepper-x\" threshold=70 current=0.3"),
        )],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).stall.as_ref().unwrap().current, Some(0.3));
    assert!(
        c.summary().contains("at 0.3 A while homing"),
        "{}",
        c.summary()
    );
    // Absent: homes at the run current.
    let c = load(
        "stall-cur-none",
        &[("p.kdl", &stall("endstop stall=\"stepper-x\" threshold=70"))],
    )
    .unwrap();
    assert_eq!(c.axis(Axis::X).stall.as_ref().unwrap().current, None);
    // The Trident example: 0.4 A on X and Y (both belt motors).
    let c = load("stall-cur-trident", &[("p.kdl", &trident_text())]).unwrap();
    for ax in [Axis::X, Axis::Y] {
        assert_eq!(c.axis(ax).stall.as_ref().unwrap().current, Some(0.4));
    }
    for (name, src, msg) in [
        (
            "stall-cur-zero",
            stall("endstop stall=\"stepper-x\" threshold=70 current=0"),
            "homing `current` must be a positive number",
        ),
        (
            "stall-cur-neg",
            stall("endstop stall=\"stepper-x\" threshold=70 current=-0.4"),
            "homing `current` must be a positive number",
        ),
        (
            "stall-cur-hw",
            stall("endstop stall=\"stepper-x\" threshold=70 current=5"),
            "is above the TMC2209's",
        ),
        (
            "stall-cur-max",
            stall("endstop stall=\"stepper-x\" threshold=70 current=0.7").replacen(
                "    run-current 0.5\n",
                "    run-current 0.5\n    max-current 0.6\n",
                1,
            ),
            "above stepper `stepper-x`'s max-current 0.6 A",
        ),
        (
            // Above the run current (0.5 A), within every limit: refused.
            "stall-cur-above-run",
            stall("endstop stall=\"stepper-x\" threshold=70 current=0.55"),
            "is above stepper `stepper-x`'s run-current 0.5 A",
        ),
        (
            // A switch endstop takes no homing current.
            "stall-cur-switch",
            MIN.replacen(
                "endstop \"main:X-STOP\" trigger=\"high\"",
                "endstop \"main:X-STOP\" trigger=\"high\" current=0.4",
                1,
            ),
            "current",
        ),
    ] {
        let e = errors(name, &[("p.kdl", &src)]);
        assert!(has(&e, msg), "{name}: {e:?}");
    }
    // A CoreXY motor of the axis without a UART driver: its current cannot
    // be set (belt-a as a plain STEP/DIR socket driver).
    let t = trident_text();
    let i = t.find("stepper \"belt-a\"").unwrap();
    let j = i + t[i..].find("\n}\n").unwrap();
    let plain = format!(
        "{}stepper \"belt-a\" motor=\"main:M2\" {{\n    rotation-distance 40\n    microsteps 32\n{}",
        &t[..i],
        &t[j + 1..]
    );
    let e = errors("stall-cur-nouart", &[("p.kdl", &plain)]);
    assert!(
        has(&e, "stepper `belt-a` moves axis X but has no TMC2209"),
        "{e:?}"
    );
    // Exactly the run current is accepted (Trident X/Y: 0.85 A).
    let t = trident_text().replace("threshold=100 current=0.4", "threshold=100 current=0.85");
    let c = load("stall-cur-at-run", &[("p.kdl", &t)]).unwrap();
    assert_eq!(c.axis(Axis::X).stall.as_ref().unwrap().current, Some(0.85));
}

/// Sensorless homing on Z loads like on X and Y (ksk-cibe, user decision
/// 2026-12-06): the homing keeps every motor enabled while it changes the
/// chopper and the current (ksk-k5sd), so neither a SpreadCycle DIAG
/// stepper nor `current=` releases a Z motor. Accepted: a SpreadCycle DIAG
/// stepper with and without `current=`, and a StealthChop one with and
/// without; the homing current is still checked against the run current.
#[test]
fn sensorless_homing_on_z_is_accepted() {
    // The Trident with Z homing on z-rear's DIAG (M4 jumper fitted), and
    // without the Z probe, z-tilt and bed-mesh need: drop them.
    let z = |endstop: &str| {
        let mut src = trident_text()
            .replace("jumper \"M4-DIAG\" off", "jumper \"M4-DIAG\" on")
            .replace("endstop \"tool:ENDSTOP-PB6\" trigger=\"high\"", endstop)
            .replace(
                "speed 5\n        second-speed 2\n        retract 3",
                "speed 12\n        retract 3",
            )
            .replace("    probe-offset x=0 y=0\n", "");
        for block in ["\nz-tilt {", "\nbed-mesh {"] {
            let i = src.find(block).unwrap();
            let j = i + src[i..].find("\n}\n").unwrap() + 2;
            src.replace_range(i..j, "");
        }
        assert!(src.contains(endstop), "the Z endstop was replaced");
        src
    };
    let stealth = |src: String| {
        let i = src.find("stepper \"z-rear\"").unwrap();
        let j = i + src[i..].find("driver-mode \"spreadcycle\"").unwrap();
        format!(
            "{}driver-mode \"stealthchop\"{}",
            &src[..j],
            &src[j + "driver-mode \"spreadcycle\"".len()..]
        )
    };
    for (name, src, current) in [
        (
            "stall-z-spread-cur",
            z("endstop stall=\"z-rear\" threshold=50 current=0.3"),
            Some(0.3),
        ),
        (
            "stall-z-spread",
            z("endstop stall=\"z-rear\" threshold=50"),
            None,
        ),
        (
            "stall-z-stealth-cur",
            stealth(z("endstop stall=\"z-rear\" threshold=50 current=0.3")),
            Some(0.3),
        ),
        (
            "stall-z-stealth",
            stealth(z("endstop stall=\"z-rear\" threshold=50")),
            None,
        ),
    ] {
        let c = load(name, &[("p.kdl", &src)]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let st = c.axis(Axis::Z).stall.as_ref().unwrap();
        assert_eq!(c.steppers[st.stepper].name, "z-rear", "{name}");
        assert_eq!(st.current, current, "{name}");
    }
    // The homing current on Z is checked as on X and Y: above the Z run
    // current (0.6 A) is refused.
    let e = errors(
        "stall-z-cur-above-run",
        &[(
            "p.kdl",
            &z("endstop stall=\"z-rear\" threshold=50 current=0.7"),
        )],
    );
    assert!(
        has(&e, "is above stepper `z-rear`'s run-current 0.6 A"),
        "{e:?}"
    );
    // Every Z motor is checked, not only the DIAG one: a lower run current
    // (0.5 A) on any one Z stepper refuses `current=0.55`.
    for name in ["z-front-left", "z-rear", "z-front-right"] {
        let mut src = z("endstop stall=\"z-rear\" threshold=50 current=0.55");
        let i = src.find(&format!("stepper \"{name}\"")).unwrap();
        let j = i + src[i..].find("run-current 0.6").unwrap();
        src.replace_range(j..j + "run-current 0.6".len(), "run-current 0.5");
        let e = errors("stall-z-cur-one-motor", &[("p.kdl", &src)]);
        assert!(
            has(
                &e,
                &format!("is above stepper `{name}`'s run-current 0.5 A")
            ),
            "{name}: {e:?}"
        );
        assert!(
            !has(&e, "run-current 0.6 A"),
            "{name}: only that stepper: {e:?}"
        );
    }
}

fn trident_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap()
}

fn ender_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

fn trident_errors(test: &str, edit: impl Fn(String) -> String) -> Vec<Diagnostic> {
    let t = edit(trident_text());
    errors(test, &[("printer.kdl", &t)])
}

#[test]
fn trident_z_tilt_loads() {
    let c = PrinterConfig::load(
        root().join("configs/printers/trident-manta-ebb36.kdl"),
        &opts(),
    )
    .unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    // One pivot per Z stepper, and enough points to fit a plane.
    let z_motors = c
        .steppers
        .iter()
        .filter(|s| s.drives == Drives::Axis(Role::Z))
        .count();
    assert!(z_motors >= 3);
    assert_eq!(t.pivots.len(), z_motors);
    assert!(t.points.len() >= 3);
    assert!(c.summary().contains(&format!("z-tilt: {z_motors} motors")));
}

#[test]
fn z_tilt_diagnostics() {
    let e = trident_errors("zt-missing-pivot", |t| {
        t.replace("    pivot \"z-rear\" 150.66 344.10\n", "")
    });
    assert!(has(&e, "`z-rear` has no `pivot`"));
    let e = trident_errors("zt-unknown", |t| {
        t.replace("pivot \"z-rear\"", "pivot \"z-reer\"")
    });
    assert!(has(&e, "no stepper named `z-reer`") && has(&e, "did you mean `z-rear`"));
    let e = trident_errors("zt-not-z", |t| {
        t.replace("pivot \"z-rear\"", "pivot \"belt-a\"")
    });
    assert!(has(&e, "`belt-a` does not drive Z"));
    let e = trident_errors("zt-collinear", |t| {
        t.replace(
            "pivot \"z-rear\" 150.66 344.10",
            "pivot \"z-rear\" 150 -32.64",
        )
    });
    assert!(has(&e, "pivots are (nearly) on one line"));
    let e = trident_errors("zt-points", |t| t.replace("    point 150 240\n", ""));
    assert!(has(&e, "2 probe `point`s; at least 3"));
    let e = trident_errors("zt-point-collinear", |t| {
        t.replace("point 150 240", "point 150 40")
    });
    assert!(has(&e, "probe points are (nearly) on one line"));
    let e = trident_errors("zt-outside", |t| t.replace("point 290 40", "point 310 40"));
    assert!(has(&e, "point X310 Y40 (nozzle) is outside the X/Y limits"));
    let e = trident_errors("zt-offset", |t| t.replace("    probe-offset x=0 y=0\n", ""));
    assert!(has(&e, "has no `probe-offset`"));
    let e = trident_errors("zt-lift", |t| t.replace("lift 5 ", "lift 3 "));
    assert!(has(&e, "less than the largest racking 4"));
    let e = trident_errors("zt-tol", |t| {
        t.replace(" tolerance 0.025 ", " tolerance 0.015 ")
    });
    assert!(has(
        &e,
        "tolerance 0.015 is below the probing sample-tolerance 0.02"
    ));
    let e = trident_errors("zt-tol0", |t| {
        t.replace(" tolerance 0.025 ", " tolerance 0 ")
    });
    assert!(has(&e, "`tolerance` 0 is outside"));
    let e = trident_errors("zt-skew", |t| t.replace("max-skew 4 ", "max-skew 1 "));
    assert!(has(&e, "max-correction 2 is above max-skew 1"));
    let e = trident_errors("zt-skew-top", |t| {
        t.replace("position-max 250\n", "position-max 8\n")
    });
    assert!(has(&e, "lift 5 plus max-skew 4 is above position-max 8"));
    let e = trident_errors("zt-maxcorr", |t| {
        t.replace("max-correction 2 ", "max-correction 5 ")
    });
    assert!(has(&e, "max-correction 5 is above max-total-correction 4"));
    let e = trident_errors("zt-floor", |t| {
        t.replace("xy-position 150 100", "xy-position 5 5")
    });
    assert!(has(&e, "below the homing point, past the descent floor"));
    let e = trident_errors("zt-speed", |t| t.replace("probe-speed 5", "probe-speed 9"));
    assert!(has(&e, "probe-speed 9 is above the Z homing speed"));
    let e = trident_errors("zt-unknown-child", |t| {
        t.replace("probe-speed 5", "probe-sped 5")
    });
    assert!(has(&e, "probe-sped"));
    let e = trident_errors("zt-offset-x", |t| {
        t.replace(
            "    position-min 0\n    position-max 300\n",
            "    position-min 0\n    position-max 300\n    probe-offset x=1\n",
        )
    });
    assert!(has(&e, "`probe-offset` is only for Z"));
    // One Z motor: nothing to level against.
    let t = format!("{MIN}z-tilt {{ pivot \"z\" 0 0; point 0 0; point 100 0; point 0 100; }}\n");
    let e = errors("zt-one-motor", &[("printer.kdl", &t)]);
    assert!(has(&e, "at least two Z motors"));
}

fn sv06_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/sovol-sv06-ace.kdl")).unwrap()
}

fn sv06_errors(test: &str, edit: impl Fn(String) -> String) -> Vec<Diagnostic> {
    let t = sv06_text();
    let e = edit(t.clone());
    assert_ne!(e, t, "{test}: the edit changed nothing");
    errors(test, &[("printer.kdl", &e)])
}

/// A switch endstop on an input the board wires to a driver's DIAG
/// output with no jumper (the SV06 ACE's `X-DIAG`): a warning that says
/// so, with no jumper to state.
#[test]
fn a_switch_on_a_wired_diag_input_warns_without_a_jumper() {
    let t = sv06_text().replace(
        "endstop stall=\"stepper-x\" threshold=95",
        "endstop \"main:X-DIAG\" trigger=\"low\"",
    );
    assert_ne!(t, sv06_text());
    let c = load("wired-diag", &[("printer.kdl", &t)]).unwrap();
    let w = c
        .warnings
        .iter()
        .find(|w| w.message.contains("DIAG output of stepper X"))
        .expect("a warning on the shared DIAG");
    assert!(w.message.contains("wired together on the board"), "{w:?}");
    let help = w.help.as_deref().unwrap_or_default();
    assert!(!help.contains("jumper"), "{help}");
    assert!(help.contains("endstop stall="), "{help}");
}

/// Two Z motors (a gantry lifted at its ends): the SV06 ACE's `z-tilt`.
#[test]
fn two_motor_z_tilt_loads_and_its_rules() {
    let c =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    assert_eq!(t.pivots.len(), 2);
    assert_eq!(t.points, vec![(10.0, 110.0), (210.0, 110.0)]);
    assert_eq!(t.coarse_off, None);
    assert_eq!(t.pivot_centre(), (110.0, 110.0));
    // The racking slope is over the distance between the screws.
    assert!((t.racking_slope_pct() - 2.0 / 260.0 * 100.0).abs() < 1e-9);
    // A first-round tilt of max-correction at a screw is 1 mm over the
    // 130 mm from the centre: the points, 100 mm from the homing point,
    // lie at most 100/130 mm from it; a tilt across the line is not one
    // Z tilt corrects, so it adds nothing.
    let d = t.probe_depth((110.0, 110.0), (0.0, 0.0));
    assert!((d - 100.0 / 130.0).abs() < 1e-9, "{d}");
    assert!(t.probe_depth((110.0, 10.0), (0.0, 0.0)) - d < 1e-9);
    // The caps' bound (max-total-correction 2 at a screw, max-skew 2
    // between them: a slope of at most 2/260) and the eddy path's bound of
    // the correction move, with the same line.
    let cap = t.cap_depth((110.0, 110.0), (0.0, 0.0));
    assert!((cap - 200.0 / 260.0).abs() < 1e-9, "{cap}");
    let (h, at) = t.correction_height((110.0, 110.0), (0.0, 0.0));
    assert!((h - 100.0 / 130.0).abs() < 1e-9, "{h} at {at:?}");
    // Two points are enough; one is not.
    let e = sv06_errors("zt2-one-point", |t| t.replace("    point 210 110\n", ""));
    assert!(has(
        &e,
        "1 probe `point`s; at least 2 needed (one per Z motor)"
    ));
    // Points on one line are fine for two motors, but not spread across it.
    let e = sv06_errors("zt2-points-across", |t| {
        t.replace("point 10 110", "point 110 10")
            .replace("point 210 110", "point 120 200")
    });
    assert!(has(
        &e,
        "the probe points spread 10.0 mm along the line between the two pivots"
    ));
    // Two pivots at one place.
    let e = sv06_errors("zt2-pivots-close", |t| {
        t.replace(
            "pivot \"stepper-z1\" 240 110",
            "pivot \"stepper-z1\" -10 110",
        )
    });
    assert!(has(&e, "the two pivots are 10.0 mm apart"));
    // The descent floor: homing at the gantry's end puts the far point
    // 200/130 mm below it with max-correction at the screws.
    let e = sv06_errors("zt2-floor", |t| {
        t.replace("xy-position 110 110", "xy-position 10 110")
    });
    assert!(has(&e, "below the homing point, past the descent floor"));
    // The lift clears the racking.
    let e = sv06_errors("zt2-lift", |t| t.replace("lift 5 ", "lift 2.5 "));
    assert!(has(&e, "less than the largest racking 2"));
    // The points measure the gantry's tilt on one line; the description
    // says what is not measured.
    assert_eq!(t.cross_slope_pct, 2.5);
    let d = c.summary();
    assert!(
        d.contains("z-tilt: two Z motors: the points lie on one line along the pivots"),
        "{d}"
    );
    // Review nit 8 of K-917: with max-skew 2 = twice max-correction 1 the
    // description says when coarse steps can act.
    assert!(
        d.contains("on, but with two Z motors a need over max-correction 1 is past max-skew 2"),
        "{d}"
    );
}

/// Review finding 1 of K-917: with two Z motors the probe points must lie
/// on one line along the pivots or span a plane that tells a slope along
/// the pivot line from one across it.
#[test]
fn two_motor_z_tilt_points_line_or_plane() {
    use kiseki_config::ztilt::{TwoPivotPoints, two_pivot_points};
    let piv = [(-20.0, 110.0), (240.0, 110.0)];
    assert_eq!(
        two_pivot_points(piv, &[(10.0, 110.0), (210.0, 110.0)]),
        TwoPivotPoints::Line
    );
    // Within 1 % of the spread along: still one line.
    assert_eq!(
        two_pivot_points(piv, &[(10.0, 110.0), (210.0, 112.0)]),
        TwoPivotPoints::Line
    );
    assert_eq!(
        two_pivot_points(piv, &[(10.0, 20.0), (210.0, 20.0), (110.0, 200.0)]),
        TwoPivotPoints::Plane
    );
    assert_eq!(
        two_pivot_points(piv, &[(10.0, 20.0), (210.0, 200.0), (10.0, 200.0)]),
        TwoPivotPoints::Plane
    );
    // Two diagonal points: one slanted line.
    assert!(matches!(
        two_pivot_points(piv, &[(10.0, 20.0), (210.0, 200.0)]),
        TwoPivotPoints::Confounded { r2, .. } if (r2 - 1.0).abs() < 1e-12
    ));
    // Three points near one slanted line.
    assert!(matches!(
        two_pivot_points(piv, &[(10.0, 20.0), (110.0, 115.0), (210.0, 200.0)]),
        TwoPivotPoints::Confounded { r2, .. } if r2 > 0.75
    ));
    // Off one line by more than 1 %, less than 20 mm.
    assert!(matches!(
        two_pivot_points(piv, &[(10.0, 110.0), (210.0, 110.0), (110.0, 120.0)]),
        TwoPivotPoints::Confounded { across, .. } if (across - 10.0).abs() < 1e-9
    ));
    // The config: the reviewer's diagonal points load no longer.
    let e = sv06_errors("zt2-diagonal", |t| {
        t.replace("point 10 110", "point 10 20")
            .replace("point 210 110", "point 210 200")
    });
    assert!(has(
        &e,
        "with two Z motors the probe points must lie on one line along the line between the pivots, or span a plane: they lie (nearly) on one line at an angle to it"
    ));
    let e = sv06_errors("zt2-off-line", |t| {
        t.replace(
            "    point 210 110\n",
            "    point 210 110\n    point 110 120\n",
        )
    });
    assert!(has(&e, "they spread 10.0 mm across it"));
    // Points that span a plane load, and the description says so.
    let t = sv06_text().replace(
        "    point 10 110\n    point 210 110\n",
        "    point 10 20\n    point 210 20\n    point 110 200\n",
    );
    let c = load("zt2-plane", &[("printer.kdl", &t)]).unwrap();
    assert!(
        c.summary()
            .contains("z-tilt: two Z motors: the points span a plane"),
        "{}",
        c.summary()
    );
}

/// The simulated eddy Trident (`configs/sim/trident-eddy.kdl`) with `edit`
/// applied, next to the real Trident config it includes.
fn eddy_trident(test: &str, edit: impl Fn(String) -> String) -> Result<PrinterConfig, Error> {
    let t = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl"))
        .unwrap()
        .replace("../printers/trident-manta-ebb36.kdl", "trident.kdl");
    let e = edit(t.clone());
    load(
        test,
        &[("printer.kdl", &e), ("trident.kdl", &trident_text())],
    )
}

fn eddy_trident_errors(test: &str, edit: impl Fn(String) -> String) -> Vec<Diagnostic> {
    match eddy_trident(test, edit) {
        Ok(_) => panic!("{test}: expected errors"),
        Err(e) => {
            println!("{e}");
            e.0
        }
    }
}

/// Z tilt with the eddy probe as the Z endstop (bed probing slice b): the
/// fixture loads (coil offset, no descent-floor check), and each eddy rule
/// refuses: no `xy-position`, a coil point outside the X/Y limits, the
/// travel clearance above Z 0, the reading window (both ends), and the
/// lift above position-max.
#[test]
fn z_tilt_with_the_eddy_probe() {
    let c = eddy_trident("zte-ok", |t| t).unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    assert_eq!(c.probe_xy_offset(), (0.0, 20.0));
    assert_eq!(c.axis(Axis::Z).probe_offset, None);
    let d = t.probe_depth((150.0, 100.0), (0.0, 20.0));
    assert!(d > 0.5 && d < 1.0, "{d}");
    // The switch descent floor is not an eddy rule: homing far from the
    // pivots' centre (which the switch Trident refuses, `zt-floor`) only
    // widens the window.
    let c = eddy_trident("zte-far-home", |t| {
        t.replace("xy-position 150 100", "xy-position 150 40")
    })
    .unwrap();
    let t = c.z_tilt.as_ref().unwrap();
    assert!(t.probe_depth((150.0, 40.0), (0.0, 20.0)) > d);
    // Z homing in place: refused for Z tilt (and the mesh).
    let e = eddy_trident_errors("zte-no-xy", |t| {
        t.replace(
            "        xy-position 150 100\n",
            "        remove xy-position\n",
        )
    });
    assert!(has(
        &e,
        "z-tilt with the eddy probe needs Z homing toward the bed on the probe at an `xy-position`"
    ));
    // A coil point outside the X/Y limits (nozzle Y 290, coil Y 310).
    let e = eddy_trident_errors("zte-coil-out", |t| {
        t.replace("point 150 240", "point 150 290")
    });
    assert!(has(
        &e,
        "for point X150 Y290 (nozzle) the eddy coil is at X150 Y310, outside the X/Y limits"
    ));
    // A nozzle point outside: the hint names the coil.
    let e = eddy_trident_errors("zte-nozzle-out", |t| {
        t.replace("point 290 40", "point 310 40")
    });
    assert!(has(&e, "point X310 Y40 (nozzle) is outside the X/Y limits"));
    assert!(has(
        &e,
        "the eddy coil measures at point + the eddy-probe `offset` (here X310 Y60)"
    ));
    // Travel clearance: with the travel guard on, max-skew 2.5 is a 0.70 %
    // slope over the pivots, inside the guard's 2.5 %: no clearance needed
    // (eddy travel guard slice 3). With the guard off, scan-height 3 needs
    // max-skew at most 2.
    eddy_trident("zte-clearance-guarded", |t| {
        t.replace("max-skew 2\n", "max-skew 2.5\n")
    })
    .unwrap();
    let e = eddy_trident_errors("zte-clearance", |t| {
        t.replace("max-skew 2\n", "max-skew 2.5\n").replace(
            "    scan-height 3 ",
            "    guard-height \"off\"\n    scan-height 3 ",
        )
    });
    assert!(has(
        &e,
        "z-tilt: probing scan-height 3 is only 3 mm above the bed at the homing point (Z 0), less than the largest racking 2.5"
    ));
    // The reading window, top: a lower calibration.
    let e = eddy_trident_errors("zte-window-top", |t| {
        t.replace("        height 5\n", "        height 3.5\n")
    });
    assert!(has(
        &e,
        "z-tilt: probing scan-height 3 (the eddy reading height) +- 0.69 mm"
    ));
    assert!(has(&e, "must stay within 0.5..3.5 mm"));
    assert!(has(
        &e,
        "set `probing { scan-height }` between 1.2 and 2.8 mm, or raise `calibrate { height }` and recalibrate"
    ));
    // The reading window, bottom: homing far from the pivots' centre
    // (coil at X10 Y-40) with max-correction 2 widens it to 3.08 mm, past
    // the scan-height 3 (the clearance still holds: max-skew 2; a calibration up
    // to 10 mm keeps the top inside).
    let e = eddy_trident_errors("zte-window-bottom", |t| {
        t.replace("xy-position 150 100", "xy-position 10 -40")
            .replace("max-correction 1\n", "max-correction 2\n")
            .replace("        height 5\n", "        height 10\n")
    });
    assert!(
        has(
            &e,
            "z-tilt: probing scan-height 3 (the eddy reading height) +- 3.08 mm"
        ),
        "{e:?}"
    );
    assert!(
        has(&e, "set `probing { scan-height }` between 3.59 and 6.91 mm"),
        "{e:?}"
    );
    // The same with the calibration to 6 mm: no scan-height fits.
    let e = eddy_trident_errors("zte-window-none", |t| {
        t.replace("xy-position 150 100", "xy-position 10 -40")
            .replace("max-correction 1\n", "max-correction 2\n")
            .replace("        height 5\n", "        height 6\n")
    });
    assert!(
        has(
            &e,
            "no scan-height fits: raise `calibrate { height }` to at least 6.67 mm"
        ),
        "{e:?}"
    );
}

/// One `ranged` rule for every node: 0 is accepted only where it means
/// something. The eddy probe already accepts `calibrate { settle-ms 0 }`
/// (no wait after a step). Every other key, `probing { settle-ms }`
/// included, keeps refusing 0 with the one message, the "(and not 0)"
/// suffix.
#[test]
fn ranged_zero_is_accepted_only_where_it_means_something() {
    let ender = ender_text();
    let cal = ender.replace(
        "        speed 2\n",
        "        speed 2\n        settle-ms 0\n",
    );
    assert_ne!(cal, ender);
    load("zero-calibrate", &[("printer.kdl", &cal)]).unwrap();

    // A fade that starts at bed level means something too.
    let t = trident_text();
    assert!(t.contains("fade-start 0 "));
    load("zero-fade-start", &[("printer.kdl", &t)]).unwrap();

    for (t, from, to, key) in [
        ("zero-settle", "settle-ms 50", "settle-ms 0", "settle-ms"),
        ("zero-dwell", "dwell-ms 100", "dwell-ms 0", "dwell-ms"),
        (
            "zero-spread",
            "sample-tolerance 0.01",
            "sample-tolerance 0",
            "sample-tolerance",
        ),
    ] {
        let e = ender.replace(from, to);
        assert_ne!(e, ender, "{t}");
        let e = errors(t, &[("printer.kdl", &e)]);
        assert!(
            has(&e, &format!("`{key}` 0 is outside")) && has(&e, "and not 0"),
            "{t}: {e:?}"
        );
    }
    for (t, from, to, key) in [
        ("zero-speed", "speed 200", "speed 0", "speed"),
        ("zero-lift", "    lift 5 ", "    lift 0 ", "lift"),
        (
            "zero-probe-speed",
            "probe-speed 5",
            "probe-speed 0",
            "probe-speed",
        ),
        (
            "zero-retract",
            "sample-retract 2",
            "sample-retract 0",
            "sample-retract",
        ),
        (
            "zero-ztilt-tol",
            "    tolerance 0.025",
            "    tolerance 0",
            "tolerance",
        ),
        (
            "zero-max-correction",
            "max-correction 2 ",
            "max-correction 0 ",
            "max-correction",
        ),
        (
            "zero-max-total",
            "max-total-correction 4 ",
            "max-total-correction 0 ",
            "max-total-correction",
        ),
        ("zero-max-skew", "max-skew 4 ", "max-skew 0 ", "max-skew"),
        (
            "zero-max-range",
            "max-range 1 ",
            "max-range 0 ",
            "max-range",
        ),
        ("zero-fade-end", "fade-end 10 ", "fade-end 0 ", "fade-end"),
        (
            "zero-mesh-tol",
            "    tolerance 0.005 ",
            "    tolerance 0 ",
            "tolerance",
        ),
    ] {
        let e = trident_errors(t, |s| s.replace(from, to));
        assert!(
            has(&e, &format!("`{key}` 0 is outside")) && has(&e, "and not 0"),
            "{t}: {e:?}"
        );
    }

    // Out of range says that 0 is refused as well.
    for (t, from, to, msg) in [
        (
            "neg-ztilt-tol",
            "    tolerance 0.025",
            "    tolerance -1",
            "`tolerance` -1 is outside 0..=1 (and not 0)",
        ),
        (
            "big-max-range",
            "max-range 1 ",
            "max-range 20 ",
            "`max-range` 20 is outside 0..=10 (and not 0)",
        ),
    ] {
        let e = trident_errors(t, |s| s.replace(from, to));
        assert!(has(&e, msg), "{t}: {e:?}");
    }
}

#[test]
fn bed_mesh_loads_and_diagnostics() {
    let c = PrinterConfig::load(
        root().join("configs/printers/trident-manta-ebb36.kdl"),
        &opts(),
    )
    .unwrap();
    let m = c.bed_mesh.as_ref().unwrap();
    // Only what the loaded config says; the edits below are built from it,
    // so a recalibration does not break them.
    assert!(m.count.0 >= 2 && m.count.1 >= 2);
    assert!(m.min.0 < m.max.0 && m.min.1 < m.max.1);
    assert!(
        c.summary()
            .contains(&format!("bed-mesh: {} x {}", m.count.0, m.count.1))
    );
    let (min, max, count) = (m.min, m.max, m.count);
    let (max_range, fade_start, fade_end) = (m.max_range, m.fade_start, m.fade_end);
    let ProbeHeight::Lift(lift) = c.probing.height else {
        panic!("the Trident lifts between samples");
    };
    let retract = c.probing.sample_retract;
    // Replace `from` by `to` in the config text; the text must change.
    let sub = |t: String, from: String, to: String| {
        assert!(t.contains(&from), "`{from}` is not in the config text");
        t.replace(&from, &to)
    };
    let min_line = format!("min {} {}\n", min.0, min.1);
    let max_line = format!("max {} {}\n", max.0, max.1);
    let count_line = format!("count {} {}", count.0, count.1);
    let e = trident_errors("bm-reach", |t| {
        sub(t, max_line.clone(), format!("max {} 1000\n", max.0))
    });
    assert!(has(&e, "not reachable by the probe"), "{e:?}");
    let e = trident_errors("bm-reach-low", |t| {
        sub(t, min_line.clone(), format!("min {} -1000\n", min.0))
    });
    assert!(has(&e, "not reachable by the probe"));
    let e = trident_errors("bm-order", |t| {
        sub(
            t,
            min_line.clone(),
            format!("min {} {}\n", max.0 + 5.0, min.1),
        )
    });
    assert!(has(&e, "must be below max"));
    let e = trident_errors("bm-count", |t| {
        sub(t, count_line.clone(), format!("count 1 {}", count.1))
    });
    assert!(has(&e, "`count` 1 is outside 2..=100"));
    let e = trident_errors("bm-count-high", |t| {
        sub(t, count_line.clone(), "count 100 101".into())
    });
    assert!(has(&e, "`count` 101 is outside 2..=100"));
    assert!(!has(&e, "`count` 100 "));
    let fade_end_text = format!("fade-end {fade_end} ");
    let fade_start_text = format!("fade-start {fade_start} ");
    let max_range_text = format!("max-range {max_range} ");
    let e = trident_errors("bm-fade", |t| {
        sub(
            t,
            fade_end_text.clone(),
            format!("fade-end {} ", max_range * 1.5),
        )
    });
    assert!(has(&e, "less than twice max-range"));
    let e = trident_errors("bm-fade2", |t| {
        let t = sub(t, fade_start_text.clone(), "fade-start 1 ".into());
        sub(t, fade_end_text.clone(), "fade-end 0.5 ".into())
    });
    assert!(has(&e, "must be above fade-start"));
    let big = lift + 4.5;
    let e = trident_errors("bm-lift", |t| {
        let t = sub(t, max_range_text.clone(), format!("max-range {big} "));
        sub(t, fade_end_text.clone(), format!("fade-end {} ", big * 4.0))
    });
    assert!(
        has(&e, &format!("less than max-range {big} plus 1 mm")),
        "{e:?}"
    );
    let e = trident_errors("bm-min", |t| {
        sub(t, format!("    {min_line}"), "    //\n".into())
    });
    assert!(has(&e, "min"));
    let e = trident_errors("bm-child", |t| {
        sub(
            t,
            count_line.clone(),
            format!("cuont {} {}", count.0, count.1),
        )
    });
    assert!(has(&e, "cuont"));
    let e = trident_errors("probing-child", |t| {
        sub(
            t,
            format!("sample-retract {retract}"),
            format!("sample-retrakt {retract}"),
        )
    });
    assert!(has(&e, "sample-retrakt"));
    // The eddy probe on the Ender: the reading height must stay inside the
    // calibration.
    let ender =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let c = load("bm-ender", &[("printer.kdl", &ender)]).unwrap();
    assert_eq!(c.bed_mesh.as_ref().unwrap().count, (5, 5));
    let e = errors(
        "bm-ender-lift",
        &[(
            "printer.kdl",
            &ender.replace("scan-height 2.5 ", "scan-height 4.5 "),
        )],
    );
    assert!(has(&e, "must stay within 0.5..5 mm"), "{e:?}");
    // Without a bed mesh (and no Z tilt) nothing checks the scan height
    // at load: any loads, at an `xy-position` or in place; `probe.at`
    // refuses one outside the window at run time (kiseki-machine
    // tests/integration/probe.rs).
    let start = ender.find("bed-mesh {").unwrap();
    let end = start + ender[start..].find("\n}\n").unwrap() + 3;
    let no_mesh = format!("{}{}", &ender[..start], &ender[end..]);
    let c = load("pa-ender", &[("printer.kdl", &no_mesh)]).unwrap();
    assert!(c.bed_mesh.is_none() && c.z_tilt.is_none());
    for scan in ["5", "4.5", "4", "1.5", "1.4", "0.3"] {
        let t = no_mesh.replace("scan-height 2.5 ", &format!("scan-height {scan} "));
        assert_ne!(t, no_mesh);
        let name = format!("pa-ender-scan-{scan}");
        let c = load(&name, &[("printer.kdl", &t)]).unwrap();
        assert_eq!(
            c.probing.height,
            ProbeHeight::ScanHeight(scan.parse().unwrap())
        );
        let in_place = t.replace("        xy-position 117.5 117.5\n", "").replace(
            "    home-trigger-height 2 ",
            "    calibration-xy 117.5 117.5\n    home-trigger-height 2 ",
        );
        assert!(in_place.contains("calibration-xy"));
        load(&format!("{name}-in-place"), &[("printer.kdl", &in_place)]).unwrap();
    }
    // Homing Z in place (no `xy-position`) with a bed mesh: refused, the
    // mesh is zero at the homing point (ksk-k3gr).
    let no_xy = ender.replace("        xy-position 117.5 117.5\n", "");
    assert_ne!(no_xy, ender);
    let e = errors("bm-ender-in-place", &[("printer.kdl", &no_xy)]);
    assert!(
        has(
            &e,
            "bed-mesh needs Z homing on the probe at an `xy-position`"
        ),
        "{e:?}"
    );
}

/// `probing { lift }` is the switch probe's travel and descent height,
/// `probing { scan-height }` the eddy probe's travel and reading height:
/// each resolves only for its probe kind (the other is refused, both
/// together are refused), each with its own default.
#[test]
fn probing_lift_and_scan_height_by_probe_kind() {
    let ender =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let line = "    scan-height 2.5 ";
    assert!(ender.contains(line));
    let c = load("ph-eddy", &[("printer.kdl", &ender)]).unwrap();
    assert_eq!(c.probing.height, ProbeHeight::ScanHeight(2.5));
    assert_eq!(c.probing.height.setting(), "scan-height");
    // Eddy Z endstop with `lift`: refused, pointing at `scan-height`.
    let e = errors(
        "ph-eddy-lift",
        &[("printer.kdl", &ender.replace(line, "    lift 2.5 "))],
    );
    assert!(
        has(
            &e,
            "`lift` is for a switch probe; the Z endstop is an eddy probe: use `scan-height`"
        ),
        "{e:?}"
    );
    // Both in one node: refused whatever the probe.
    let e = errors(
        "ph-both",
        &[(
            "printer.kdl",
            &ender.replace(line, "    lift 2.5\n    scan-height 2.5 "),
        )],
    );
    assert!(
        has(&e, "`lift` and `scan-height` cannot both be set"),
        "{e:?}"
    );
    let t = trident_text();
    let e = trident_errors("ph-both-switch", |t| {
        t.replace("    lift 5 ", "    lift 5\n    scan-height 3 ")
    });
    assert!(has(&e, "`lift` and `scan-height` cannot both be set"));
    // Not set: the eddy default 3 (inside the default calibration's
    // window for max-range 1: 1.5..4), never the switch default 5.
    let unset = ender.replace(line, "    //");
    let c = load("ph-eddy-default", &[("printer.kdl", &unset)]).unwrap();
    assert_eq!(
        c.probing.height,
        ProbeHeight::ScanHeight(kiseki_config::probing::DEFAULT_SCAN_HEIGHT)
    );
    assert_eq!(kiseki_config::probing::DEFAULT_SCAN_HEIGHT, 3.0);
    // The default outside a smaller calibration: the message says it is
    // the default and where to set it.
    let e = errors(
        "ph-eddy-default-out",
        &[(
            "printer.kdl",
            &unset.replace("        height 5 ", "        height 3.5 "),
        )],
    );
    assert!(
        has(
            &e,
            "bed-mesh: probing scan-height 3 (the eddy reading height)"
        ) && has(&e, "(`scan-height` is not set: 3 is its default)")
            && has(&e, "set `probing { scan-height }` between 1.5 and 2.5 mm"),
        "{e:?}"
    );
    // A switch probe with `scan-height`: refused, pointing at `lift`.
    assert!(t.contains("    lift 5 "));
    let e = trident_errors("ph-switch-scan", |t| {
        t.replace("    lift 5 ", "    scan-height 5 ")
    });
    assert!(
        has(
            &e,
            "`scan-height` is for an eddy probe as the Z endstop; this Z endstop is not one: with a switch probe use `lift`"
        ),
        "{e:?}"
    );
    // Not set with a switch probe: lift 5.
    let c = load(
        "ph-switch-default",
        &[("printer.kdl", &t.replace("    lift 5 ", "    //"))],
    )
    .unwrap();
    assert_eq!(c.probing.height, ProbeHeight::Lift(5.0));
    // No probe in use (MIN: no z-tilt, no mesh): `lift` loads as before,
    // `scan-height` is refused; no `probing` node at all: lift 5.
    let c = load("ph-min", &[("printer.kdl", MIN)]).unwrap();
    assert_eq!(c.probing.height, ProbeHeight::Lift(5.0));
    let c = load(
        "ph-min-lift",
        &[("printer.kdl", &format!("{MIN}probing {{ lift 4; }}\n"))],
    )
    .unwrap();
    assert_eq!(c.probing.height, ProbeHeight::Lift(4.0));
    let e = errors(
        "ph-min-scan",
        &[(
            "printer.kdl",
            &format!("{MIN}probing {{ scan-height 4; }}\n"),
        )],
    );
    assert!(has(&e, "with a switch probe use `lift`"), "{e:?}");
    // Eddy Z endstop with no `probing` node: scan-height 3.
    let t = eddy_probe_cfg(
        &format!("i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"),
        "direction \"min\"; speed 5; xy-position 100 100;",
    )
    .replace("probing { scan-height 2.5; }\n", "");
    assert!(!t.contains("probing"));
    let c = load("ph-eddy-no-node", &[("printer.kdl", &t)]).unwrap();
    assert_eq!(c.probing.height, ProbeHeight::ScanHeight(3.0));
}

/// One reading-window depth per procedure (review finding of the
/// scan-height branch): Z tilt checks its own depth, the mesh `max-range`,
/// and `probe.at` is not checked at load. The Trident eddy fixture without
/// the Trident's `bed-mesh`, `calibrate { height 3.5 }`, `max-skew 1`,
/// `max-total-correction 1`: Z tilt's window is 1.19..2.81 and its hint names
/// 1.2..2.8; every height in the hint loads (2.7 was refused before by a
/// load check with the probe-at depth 1); below 2 the travel clearance
/// (max-skew + 1) refuses. `scan-height` above `position-max` is refused
/// at load for every eddy Z endstop, once.
#[test]
fn eddy_window_depth_is_per_procedure() {
    let t = std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl"))
        .unwrap()
        .replace("../printers/trident-manta-ebb36.kdl", "trident.kdl");
    let tri = {
        let tt = trident_text();
        let s = tt.find("\nbed-mesh {").unwrap() + 1;
        let e = s + tt[s..].find("\n}\n").unwrap() + 3;
        format!("{}{}", &tt[..s], &tt[e..])
    };
    let cfg = |sh: &str| {
        let x = t
            .replace("max-skew 2\n", "max-skew 1\n")
            .replace("max-total-correction 2\n", "max-total-correction 1\n")
            .replace("        height 5\n", "        height 3.5\n")
            .replace("    scan-height 3 ", &format!("    scan-height {sh} "));
        for w in ["max-skew 1\n", "max-total-correction 1\n", "height 3.5\n"] {
            assert!(x.contains(w), "{w}: fixture changed");
        }
        assert!(x.contains(&format!("scan-height {sh} ")));
        load(
            &format!("depth-per-proc-{sh}"),
            &[("printer.kdl", &x), ("trident.kdl", &tri)],
        )
    };
    for sh in ["3", "2.81"] {
        let e = cfg(sh).unwrap_err().0;
        assert!(
            has(
                &e,
                &format!("z-tilt: probing scan-height {sh} (the eddy reading height)")
            ) && has(&e, "set `probing { scan-height }` between 1.2 and 2.8 mm"),
            "{sh}: {e:?}"
        );
    }
    for sh in ["2.8", "2.7", "2.5", "2"] {
        let c = cfg(sh).unwrap_or_else(|e| panic!("{sh}: {e}"));
        assert!(c.bed_mesh.is_none() && c.z_tilt.is_some());
    }
    for sh in ["1.5", "1.2"] {
        let e = cfg(sh).unwrap_err().0;
        assert!(!has(&e, "probe-at"), "{sh}: {e:?}");
        assert!(!e.is_empty());
    }
    // position-max: with neither z-tilt nor bed-mesh, and with a mesh
    // (one error, not one per procedure).
    let neither = eddy_probe_cfg(
        &format!(
            "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
        ),
        "direction \"min\"; speed 5; xy-position 100 100;",
    );
    assert!(neither.contains("probing { scan-height 2.5; }"));
    let c = load("depth-neither-ok", &[("printer.kdl", &neither)]).unwrap();
    assert!(c.bed_mesh.is_none() && c.z_tilt.is_none());
    let low = neither
        .replace(
            "    position-max 200\n    endstop eddy-probe",
            "    position-max 50\n    endstop eddy-probe",
        )
        .replace("scan-height 2.5;", "scan-height 60;");
    assert!(low.contains("position-max 50\n") && low.contains("scan-height 60;"));
    let e = errors("depth-neither-max", &[("printer.kdl", &low)]);
    assert!(
        has(&e, "probing scan-height 60 is above position-max 50"),
        "{e:?}"
    );
    let ender =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let low = ender
        .replace("    position-max 250\n", "    position-max 50\n")
        .replace("    scan-height 2.5 ", "    scan-height 60 ");
    assert!(low.contains("position-max 50\n") && low.contains("scan-height 60 "));
    let e = errors("depth-mesh-max", &[("printer.kdl", &low)]);
    assert_eq!(
        e.iter()
            .filter(|d| d.message.contains("is above position-max"))
            .count(),
        1,
        "{e:?}"
    );
}

/// `input-shaper` in an axis and `pressure-advance` in the extruder
/// (`docs/config.md`, "Input shaping", "Pressure advance").
#[test]
fn input_shaper_and_pressure_advance() {
    use kiseki_config::ShaperKind;
    let with_e = |x_axis: &str, extruder: &str| -> String {
        MIN.replacen(
            "axis \"x\" {\n",
            &format!("axis \"x\" {{\n    {x_axis}\n"),
            1,
        ) + &format!(
            "stepper \"e\" motor=\"main:E\" {{ rotation-distance 8; run-current 0.5; }}\n{HOTEND}\
                 toolhead \"t0\" {{ heater \"hotend\"; extruder {{ stepper \"e\"; allow-cold-extrusion #true; {extruder} }}; }}\n"
        )
    };
    // Off by default.
    let c = load("shp0", &[("p.kdl", &with_e("", ""))]).unwrap();
    assert!(c.axes.iter().all(|a| a.input_shaper.is_none()));
    let x = c.extruder().cloned().unwrap();
    assert_eq!(x.pressure_advance, 0.0);
    assert_eq!(
        x.pressure_advance_smooth_time,
        kiseki_config::PRESSURE_ADVANCE_SMOOTH_DEFAULT
    );
    let c = load(
        "shp1",
        &[(
            "p.kdl",
            &with_e(
                "input-shaper \"MZV\" frequency=42.5",
                "pressure-advance 0.045; pressure-advance-smooth-time 0.02",
            ),
        )],
    )
    .unwrap();
    let s = c.axes[0].input_shaper.unwrap();
    assert_eq!(
        (s.kind, s.frequency, s.damping),
        (ShaperKind::Mzv, 42.5, 0.1)
    );
    assert!(c.axes[1].input_shaper.is_none());
    let x = c.extruder().cloned().unwrap();
    assert_eq!(
        (x.pressure_advance, x.pressure_advance_smooth_time),
        (0.045, 0.02)
    );
    for (n, axis, extruder, msg) in [
        (
            2,
            "input-shaper \"ei\" frequency=40",
            "",
            "unknown input shaper type `ei`",
        ),
        (3, "input-shaper \"zv\"", "", "needs `frequency=<Hz>`"),
        (4, "input-shaper \"zv\" frequency=2", "", "outside 5..=500"),
        (
            5,
            "input-shaper \"zv\" frequency=40 damping=0.9",
            "",
            "damping 0.9 is outside",
        ),
        (
            6,
            "",
            "pressure-advance 3",
            "pressure advance 3 s is outside",
        ),
        (
            7,
            "",
            "pressure-advance-smooth-time 0.001",
            "smooth time 0.001 s is outside",
        ),
    ] {
        let e = errors(&format!("shp{n}"), &[("p.kdl", &with_e(axis, extruder))]);
        assert!(has(&e, msg), "{msg}: {e:?}");
    }
    // Z cannot be shaped; the old top-level spellings get a hint.
    let src = MIN.replacen(
        "axis \"z\" {\n",
        "axis \"z\" {\n    input-shaper \"zv\" frequency=40\n",
        1,
    );
    let e = errors("shp8", &[("p.kdl", &src)]);
    assert!(has(&e, "`input-shaper` is only for X and Y"), "{e:?}");
    let e = errors("shp9", &[("p.kdl", &format!("{MIN}input-shaper \"zv\"\n"))]);
    assert!(has(&e, "`input-shaper` is not a top-level node"), "{e:?}");
}

// ------------------------------------------------------------------ neopixel

#[test]
fn neopixel_loads_with_defaults_and_options() {
    use kiseki_config::neopixel::ColorOrder;
    let c = load(
        "neo_ok",
        &[(
            "p.kdl",
            &with(
                r#"neopixel "bar" output="main:Neopixel1" { count 10; color-order "GRBW"; max-brightness 0.5; default 1 0 0.25 0.5; }"#,
            ),
        )],
    )
    .unwrap();
    let n = &c.neopixels[0];
    assert_eq!((n.count, n.order, n.chain), (10, ColorOrder::Grbw, 0));
    assert_eq!(n.max_brightness, 0.5);
    assert_eq!(n.default, [1.0, 0.0, 0.25, 0.5]);
    assert_eq!(n.frame_bytes(), 40);
    let c = load(
        "neo_min",
        &[(
            "p.kdl",
            &with(r#"neopixel "bar" output="main:Neopixel1" { count 3; }"#),
        )],
    )
    .unwrap();
    let n = &c.neopixels[0];
    assert_eq!(
        (n.order, n.max_brightness, n.default),
        (ColorOrder::Grb, 1.0, [0.0; 4])
    );
    assert_eq!(n.frame_bytes(), 9);
}

#[test]
fn neopixel_errors_are_explained() {
    let cases: &[(&str, &str)] = &[
        (
            r#"neopixel "n" output="main:Neopixel1""#,
            "needs a `count` child",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 0; }"#,
            "outside 1..=1024",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; color-order "BGR"; }"#,
            "BGR",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; max-brightness 0; }"#,
            "keep the chain dark",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; default 1 2 0; }"#,
            "outside 0..=1",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; default 1 0; }"#,
            "three or four values",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; default 1 0 0 1; }"#,
            "no white channel",
        ),
        (
            r#"neopixel "n" output="main:Neopixel" { count 3; }"#,
            "did you mean `Neopixel1`",
        ),
        (
            r#"neopixel "n" output="main:FAN0" { count 3; }"#,
            "not a neopixel",
        ),
        (
            r#"neopixel "n" output="main:Neopixel1" { count 3; speed 2; }"#,
            "count, color-order",
        ),
        (
            "led \"n\" output=\"main:FAN0\"\nneopixel \"n\" output=\"main:Neopixel1\" { count 3; }",
            "an `led` has the same name",
        ),
        (
            "neopixel \"a\" output=\"main:Neopixel1\" { count 3; }\nneopixel \"b\" output=\"main:Neopixel1\" { count 3; }",
            "already neopixel `a`",
        ),
    ];
    for (i, (text, msg)) in cases.iter().enumerate() {
        let e = errors(&format!("neo_err{i}"), &[("p.kdl", &with(text))]);
        assert!(has(&e, msg), "case {i} `{text}`: want `{msg}` in {e:#?}");
    }
}

/// The real Ender 3 (`ender3-skr-mini-eddy.kdl`, user decision 2026-12-03)
/// loads as committed, with Z homed by the Eddy USB probe. The placeholder
/// mechanism still stops the loader at its line.
#[test]
fn ender3_skr_mini_eddy_loads_and_a_placeholder_still_stops_the_loader() {
    let path = root().join("configs/printers/ender3-skr-mini-eddy.kdl");
    let text = std::fs::read_to_string(&path).unwrap();
    let c = PrinterConfig::load(&path, &opts()).unwrap();
    // Structure only: Z homes on the eddy probe; measured values (rotation
    // distances, directions, offsets) are not pinned.
    let p = c.eddy_probe.as_ref().unwrap();
    assert!(c.axis(Axis::Z).eddy_probe.is_some());
    // The offset line to blank out is built from the loaded offset.
    let line = format!("offset x={} y={}", p.offset.0, p.offset.1);
    let blank = text.replace(&line, "offset x=\"PLACEHOLDER\" y=\"PLACEHOLDER\"");
    assert_ne!(blank, text, "the offset line is not found");
    let e = load("skr-mini-eddy-blank", &[("p.kdl", &blank)]).unwrap_err();
    let line = blank
        .lines()
        .position(|l| l.contains("\"PLACEHOLDER\"") && !l.trim_start().starts_with("//"))
        .unwrap()
        + 1;
    assert!(e.to_string().contains(&format!("p.kdl:{line}:")), "{e}");
}

/// The Sovol Zero (`sovol-zero.kdl`, K-601) loads as committed, with its
/// structure: the main board as the CAN bridge, the toolhead on it, the
/// devices and their transports, the endstop devices, Z homing on the
/// toolhead's eddy probe (K-608), the heaters and the accelerometer.
#[test]
fn sovol_zero_loads_with_its_structure() {
    let c = PrinterConfig::load(root().join("configs/printers/sovol-zero.kdl"), &opts()).unwrap();
    println!("{}", c.summary());
    assert_eq!(c.kinematics.kind, KinematicsKind::CoreXy);
    assert_eq!(c.devices.len(), 2);
    assert!(c.devices[0].bridge.is_some());
    assert_eq!(
        c.devices[0].link.transport,
        Transport::UsbId {
            id: "zero-main".into()
        }
    );
    assert_eq!(
        c.devices[1].link.transport,
        Transport::Can {
            interface: "can0".into(),
            id: "zero-toolhead".into(),
            bitrate: 1_000_000
        }
    );
    // Structure only: calibrated numbers (steps/mm, currents, offsets,
    // limits, sensor curves) change with the machine and are not pinned.
    let st = |n: &str| c.steppers.iter().find(|s| s.name == n).unwrap();
    assert_eq!(st("stepper-z").drives, Drives::Axis(Role::Z));
    // The extruder (K-639) is the toolhead's E, heated by the hotend.
    let e = st("extruder");
    assert_eq!(
        (e.drives, e.motor.device),
        (Drives::Extruder { toolhead: 0 }, 1)
    );
    let x = c.extruder().unwrap();
    assert_eq!(c.steppers[x.steppers[0]].name, "extruder");
    assert_eq!(c.tool_heater(), Some("hotend"));
    // X on the toolhead's switch, Y on the main board's.
    let e = c.axis(Axis::X).endstop.as_ref().unwrap();
    assert_eq!((e.device, e.name.as_str()), (1, "X-STOP"));
    let e = c.axis(Axis::Y).endstop.as_ref().unwrap();
    assert_eq!((e.device, e.name.as_str()), (0, "LIMIT_Y"));
    // Z homes on the toolhead's eddy probe (K-608), at the probe's
    // calibration position.
    let z = c.axis(Axis::Z);
    assert!(z.endstop.is_none() && z.eddy_probe.as_deref() == Some("probe"));
    let h = z.homing.as_ref().unwrap();
    assert_eq!(h.direction, Direction::Min);
    let p = c.eddy_probe.as_ref().unwrap();
    assert_eq!(p.device, 1);
    assert_eq!(p.calibration_xy, h.xy.unwrap());
    assert!(c.heaters.iter().any(|h| h.name == "hotend"));
    assert!(
        c.heaters
            .iter()
            .any(|h| h.name == "bed" && h.kind == HeaterKind::Bed)
    );
    assert_eq!(c.accelerometers[0].device, 1);
}

/// The old eddy-probe names (before the rename, ksk-hycy) are refused with
/// a diagnostic that names the new ones.
#[test]
fn old_probe_names_say_they_were_renamed() {
    let e = errors(
        "old-probe-node",
        &[(
            "p.kdl",
            &format!("{MIN}probe \"p\" sensor=\"main:I2C1-BUS\" {{ {CHIP} }}\n"),
        )],
    );
    assert!(has(&e, "`probe` was renamed to `eddy-probe`"), "{e:?}");
    let t = MIN.replace(
        "    endstop \"main:Z-STOP\" trigger=\"high\"\n    homing { direction \"min\"; speed 5; }",
        "    endstop probe=\"p\"\n    homing { direction \"min\"; speed 5; }",
    );
    let e = errors("old-probe-prop", &[("p.kdl", &t)]);
    assert!(
        has(&e, "`probe=` of `endstop` was renamed to `eddy-probe=`"),
        "{e:?}"
    );
}

/// ksk-i5di: an eddy probe's bus is a printer `i2c-bus` (pins or a board
/// bus by `from=`) with its clock and pull-ups; the old forms on the probe
/// are refused with the new one.
#[test]
fn eddy_probe_bus_is_a_printer_i2c_bus() {
    let ok_h = "direction \"min\"; speed 5; xy-position 100 100;";
    // Pins with the defaults (400 kHz, no internal pull-ups).
    let c = load(
        "bus-pins-default",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!("i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"),
                ok_h,
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (400, false));
    assert_eq!(p.pin_refs, Some(("EXP1.4".into(), "EXP1.5".into())));
    // Pins with both settings.
    let c = load(
        "bus-pins-set",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!("i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {{ speed-khz 100; internal-pull-ups #true; }}\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"),
                ok_h,
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (100, true));
    // One I2C bus per device (the firmware drives one, the eddy probe's;
    // an unused bus on another device loads: tests/board_probe.rs).
    let e = errors(
        "bus-two",
        &[(
            "p.kdl",
            &eddy_probe_cfg(
                &format!(
                    "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\ni2c-bus \"c\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
                ),
                ok_h,
            ),
        )],
    );
    assert!(
        has(
            &e,
            "device `main` already has i2c-bus `b`; one I2C bus per device"
        ),
        "{e:?}"
    );
    // Refusals: an unknown bus name, a bus without wiring, an unknown
    // child, the old forms on the probe.
    for (name, text, needle) in [
        (
            "bus-unknown-name",
            format!(
                "i2c-bus \"probe\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"p\" bus=\"prob\" {{ {CHIP} }}"
            ),
            "no i2c-bus `prob` in the printer config",
        ),
        (
            "bus-no-wiring",
            format!("i2c-bus \"b\" {{ speed-khz 100; }}\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"),
            "needs its wiring",
        ),
        (
            "bus-bad-child",
            format!(
                "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {{ speed 100; }}\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
            ),
            "speed",
        ),
        (
            "bus-bad-khz",
            format!(
                "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {{ speed-khz 1000; }}\neddy-probe \"p\" bus=\"b\" {{ {CHIP} }}"
            ),
            "`speed-khz` 1000",
        ),
        (
            "probe-no-bus",
            format!("eddy-probe \"p\" {{ {CHIP} }}"),
            "needs its I2C bus",
        ),
        (
            "probe-old-sensor",
            format!("eddy-probe \"p\" sensor=\"main:I2C1-BUS\" {{ {CHIP} }}"),
            "`sensor=` moved to an `i2c-bus` node",
        ),
        (
            "probe-old-pins",
            format!("eddy-probe \"p\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {{ {CHIP} }}"),
            "`scl=` and `sda=` moved to an `i2c-bus` node",
        ),
        (
            "probe-old-khz",
            format!(
                "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"p\" bus=\"b\" {{ {CHIP} i2c-khz 100; }}"
            ),
            "`i2c-khz` moved to the bus",
        ),
    ] {
        let e = errors(name, &[("p.kdl", &eddy_probe_cfg(&text, ok_h))]);
        assert!(has(&e, needle), "{name}: {e:?}");
    }
}

// ------------------------------------------------------------------ one namespace (ksk-xnrj)

/// User decision 2026-12-02: one namespace per printer config.
#[test]
fn namespace_clash_names_both_nodes_and_lines() {
    let src = format!("{MIN}fan \"stepper-x\" output=\"main:FAN0\"\n");
    let e = errors("ns-clash", &[("p.kdl", &src)]);
    let d = e
        .iter()
        .find(|d| d.message.contains("name `stepper-x` is used twice"))
        .expect("clash");
    assert!(
        d.message.contains("stepper \"stepper-x\" at "),
        "{}",
        d.message
    );
    assert!(d.message.contains("p.kdl:"), "{}", d.message);
    assert!(
        d.message.contains("fan \"stepper-x\" here"),
        "{}",
        d.message
    );
    // The old example shape: a stepper named like its axis.
    let src = MIN
        .replace("stepper \"stepper-x\"", "stepper \"x\"")
        .replace("x \"stepper-x\"\n", "x \"x\"\n");
    let e = errors("ns-axis", &[("p.kdl", &src)]);
    assert!(has(&e, "name `x` is used twice: stepper \"x\" at"));
}

/// The switch probe's id is `probes.z`: no other node may be named `z`
/// (`capabilities::probes` relies on it).
#[test]
fn an_eddy_probe_cannot_be_named_like_the_z_axis() {
    let src = format!(
        "{MIN}i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"z\" bus=\"b\" {{ {CHIP} }}\n"
    );
    let e = errors("ns-eddy-z", &[("p.kdl", &src)]);
    assert!(has(&e, "name `z` is used twice: axis \"z\" at"));
}

#[test]
fn namespace_follows_include_replace_remove() {
    // A replace of the same type and name is one node.
    let top = "format-version 1\ninclude \"base.kdl\"\nfan \"part\" output=\"main:FAN1\"\n";
    let base = format!("{MIN}fan \"part\" output=\"main:FAN0\"\n");
    load("ns-replace", &[("top.kdl", top), ("base.kdl", &base)]).unwrap();
    // Another type under an included name: a clash across files.
    let top = "format-version 1\ninclude \"base.kdl\"\nled \"part\" output=\"main:FAN1\"\n";
    let e = errors("ns-across", &[("top.kdl", top), ("base.kdl", &base)]);
    let m = &e
        .iter()
        .find(|d| d.message.contains("used twice"))
        .expect("clash")
        .message;
    assert!(m.contains("base.kdl:"), "{m}");
    assert!(m.contains("led \"part\" here"), "{m}");
    // Removed, then reused under another type: no clash.
    let top = "format-version 1\ninclude \"base.kdl\"\nremove \"fan\" \"part\"\nled \"part\" output=\"main:FAN1\"\n";
    load("ns-reuse", &[("top.kdl", top), ("base.kdl", &base)]).unwrap();
}

#[test]
fn a_reference_to_another_kind_says_what_it_found() {
    let src = MIN.replace("x \"stepper-x\"\n", "x \"x\"\n");
    let e = errors("ns-kind", &[("p.kdl", &src)]);
    assert!(has(&e, "no stepper named `x` (`x` is an axis)"), "{e:?}");
    let src = MIN.replace("motor=\"main:X\"", "motor=\"main:SPI1-BUS\"");
    let e = errors("ns-board-kind", &[("p.kdl", &src)]);
    assert!(has(&e, "`SPI1-BUS` is a spi-bus"), "{e:?}");
}

#[test]
fn gcode_offset_node() {
    let c = load("go-none", &[("p.kdl", &with(""))]).unwrap();
    assert_eq!(c.gcode_offset.max_change, 0.5);
    assert!(c.gcode_offset.origin.is_none());
    let c = load(
        "go-set",
        &[("p.kdl", &with("gcode-offset { max-change 5.0 }"))],
    )
    .unwrap();
    assert_eq!(c.gcode_offset.max_change, 5.0);
    for (t, bad, msg) in [
        ("go-zero", "gcode-offset { max-change 0 }", "outside"),
        ("go-neg", "gcode-offset { max-change -1 }", "outside"),
        ("go-unk", "gcode-offset { max-total 1 }", "max-total"),
    ] {
        let e = errors(t, &[("p.kdl", &with(bad))]);
        assert!(has(&e, msg), "{t}: {e:?}");
    }
}

/// `bed-bounds` (`docs/config.md`, "Bed bounds").
#[test]
fn bed_bounds_node() {
    let c = load("bb-none", &[("p.kdl", &with(""))]).unwrap();
    assert!(c.bed_bounds.is_none());
    assert!(!c.summary().contains("bed-bounds:"));

    // MIN's X and Y axes travel 0..200: the limits themselves are inside.
    let whole = with("bed-bounds { min 0 0; max 200 200; }");
    let c = load("bb-whole", &[("p.kdl", &whole)]).unwrap();
    assert_eq!(c.bed_bounds.unwrap().max, (200.0, 200.0));

    let node = "bed-bounds {\n    min 5 10.5\n    max 190 180\n}\n";
    let c = load("bb-set", &[("p.kdl", &with(node))]).unwrap();
    assert!(
        c.summary()
            .contains("bed-bounds: printable area X5..190 Y10.5..180\n"),
        "{}",
        c.summary()
    );
    let b = c.bed_bounds.unwrap();
    assert_eq!((b.min, b.max), ((5.0, 10.5), (190.0, 180.0)));
    let line = with("").lines().count() + 1;
    assert_eq!((b.origin.line, b.origin.column), (line, 1));
    assert_eq!((b.min_origin.line, b.min_origin.column), (line + 1, 5));
    assert_eq!((b.max_origin.line, b.max_origin.column), (line + 2, 5));

    for (t, bad, msg) in [
        ("bb-empty", "bed-bounds", "`bed-bounds` needs a `min` child"),
        (
            "bb-no-min",
            "bed-bounds { max 9 9; }",
            "needs a `min` child",
        ),
        (
            "bb-no-max",
            "bed-bounds { min 0 0; }",
            "needs a `max` child",
        ),
        (
            "bb-order-x",
            "bed-bounds { min 50 0; max 50 90; }",
            "min X50 Y0 must be below max X50 Y90",
        ),
        (
            "bb-order-y",
            "bed-bounds { min 0 91; max 50 90; }",
            "min X0 Y91 must be below max X50 Y90",
        ),
        (
            "bb-min-x",
            "bed-bounds { min -1 0; max 200 200; }",
            "min X-1 is outside the axis limits 0..200",
        ),
        (
            "bb-min-y",
            "bed-bounds { min 0 -0.5; max 200 200; }",
            "min Y-0.5 is outside the axis limits 0..200",
        ),
        (
            "bb-max-x",
            "bed-bounds { min 0 0; max 200.5 200; }",
            "max X200.5 is outside the axis limits 0..200",
        ),
        (
            "bb-max-y",
            "bed-bounds { min 0 0; max 200 201; }",
            "max Y201 is outside the axis limits 0..200",
        ),
        (
            "bb-unk",
            "bed-bounds { min 0 0; max 9 9; margin 5; }",
            "margin",
        ),
        ("bb-nan", "bed-bounds { min #nan 0; max 9 9; }", "finite"),
        ("bb-inf", "bed-bounds { min 0 0; max 9 #inf; }", "finite"),
        (
            "bb-one",
            "bed-bounds { min 0; max 9 9; }",
            "the corner's Y as argument 2",
        ),
        ("bb-three", "bed-bounds { min 0 0 0; max 9 9; }", "`min`"),
        (
            "bb-text",
            "bed-bounds { min \"a\" 0; max 9 9; }",
            "a number",
        ),
        (
            "bb-arg",
            "bed-bounds 5 { min 0 0; max 9 9; }",
            "`bed-bounds`",
        ),
    ] {
        let e = errors(t, &[("p.kdl", &with(bad))]);
        assert!(has(&e, msg), "{t}: {e:?}");
        // One mistake, one message.
        let want = if t == "bb-empty" { 2 } else { 1 };
        assert_eq!(e.len(), want, "{t}: {e:?}");
    }
}

/// `bed-bounds` merges, is overridden and is removed across includes like
/// the other singletons, and errors name the file that wrote the corner.
#[test]
fn bed_bounds_layers() {
    let base = with("bed-bounds {\n    min 0 0\n    max 200 200\n}\n");
    let over = |body: &str| format!("format-version 1\ninclude \"base.kdl\"\n{body}\n");
    let get = |t: &str, body: &str| {
        load(t, &[("top.kdl", &over(body)), ("base.kdl", &base)])
            .unwrap()
            .bed_bounds
    };
    let b = get("bb-keep", "").unwrap();
    assert!(b.origin.file.ends_with("base.kdl"));
    let b = get("bb-merge", "bed-bounds { max 150 160; }").unwrap();
    assert_eq!((b.min, b.max), ((0.0, 0.0), (150.0, 160.0)));
    assert!(b.min_origin.file.ends_with("base.kdl"));
    assert!(b.max_origin.file.ends_with("top.kdl"));
    assert!(get("bb-remove", "remove bed-bounds").is_none());
    let b = get(
        "bb-anew",
        "remove bed-bounds\nbed-bounds { min 1 2; max 3 4; }",
    )
    .unwrap();
    assert_eq!((b.min, b.max), ((1.0, 2.0), (3.0, 4.0)));

    for (t, body, msg, location) in [
        (
            "bb-l-order",
            "bed-bounds {\n    min 200 0\n}",
            "must be below max",
            (4, 5),
        ),
        (
            "bb-l-limit",
            "bed-bounds {\n    max 200 300\n}",
            "max Y300 is outside",
            (4, 5),
        ),
        (
            "bb-l-gone",
            "bed-bounds {\n    remove max\n}",
            "needs a `max` child",
            (4, 5),
        ),
    ] {
        let e = errors(t, &[("top.kdl", &over(body)), ("base.kdl", &base)]);
        assert_eq!(e.len(), 1, "{t}: {e:?}");
        assert!(has(&e, msg), "{t}: {e:?}");
        assert!(e[0].file.ends_with("top.kdl"), "{t}: {e:?}");
        assert_eq!(e[0].location, Some(location), "{t}");
    }
    // An including file that only narrows an axis: the error is at the
    // included corner, and its help names where the limit was written.
    let narrow = "axis \"x\" {\n    position-max 150\n}";
    let e = errors(
        "bb-l-narrow",
        &[("top.kdl", &over(narrow)), ("base.kdl", &base)],
    );
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(has(&e, "max X200 is outside"), "{e:?}");
    assert!(e[0].file.ends_with("base.kdl"), "{e:?}");
    let help = e[0].help.as_deref().unwrap();
    assert!(help.contains("X `position-max` is set at "), "{help}");
    assert!(help.contains("top.kdl:4:5"), "{help}");
    // Both remedies in the including file load.
    let fixed = format!("{narrow}\nbed-bounds {{ max 150 200; }}");
    assert_eq!(get("bb-l-fit", &fixed).unwrap().max, (150.0, 200.0));
    assert!(get("bb-l-drop", &format!("{narrow}\nremove bed-bounds")).is_none());
    // Written twice in one file: the later one holds, as for every node.
    let twice = with("bed-bounds { min 0 0; min 1 1; max 9 9; }\nbed-bounds { max 8 8; }");
    let b = load("bb-twice", &[("p.kdl", &twice)]).unwrap().bed_bounds;
    let b = b.unwrap();
    assert_eq!((b.min, b.max), ((1.0, 1.0), (8.0, 8.0)));
    let e = errors("bb-stale", &[("p.kdl", &with("remove bed-bounds"))]);
    assert!(has(&e, "cannot remove bed-bounds"), "{e:?}");
}

/// A shipped config's area holds with the ones that include it.
#[test]
fn bed_bounds_of_the_shipped_configs() {
    for (f, max) in [
        ("printers/trident-manta-ebb36.kdl", 300.0),
        ("machines/bigfoot.kdl", 300.0),
        ("sim/sovol-zero-sim.kdl", 152.0),
    ] {
        let c = PrinterConfig::load(root().join("configs").join(f), &opts()).unwrap();
        let b = c.bed_bounds.unwrap();
        assert_eq!((b.min, b.max), ((0.0, 0.0), (max, max)), "{f}");
    }
}

#[test]
fn exclude_object_node() {
    let c = load("eo-none", &[("p.kdl", &with(""))]).unwrap();
    assert!(c.exclude_object.retraction_correction);
    assert!(c.exclude_object.origin.is_none());
    for (t, src, want) in [
        ("eo-empty", "exclude-object { }", true),
        (
            "eo-true",
            "exclude-object { retraction-correction #true }",
            true,
        ),
        (
            "eo-false",
            "exclude-object { retraction-correction #false }",
            false,
        ),
    ] {
        let c = load(t, &[("p.kdl", &with(src))]).unwrap();
        assert_eq!(c.exclude_object.retraction_correction, want, "{t}");
        assert!(c.exclude_object.origin.is_some());
    }
    for (t, bad, msg) in [
        ("eo-unk", "exclude-object { replay #false }", "replay"),
        (
            "eo-str",
            "exclude-object { retraction-correction \"no\" }",
            "#true or #false",
        ),
        (
            "eo-num",
            "exclude-object { retraction-correction 0 }",
            "#true or #false",
        ),
        (
            "eo-noarg",
            "exclude-object { retraction-correction }",
            "retraction-correction",
        ),
        ("eo-arg", "exclude-object #false", "exclude-object"),
    ] {
        let e = errors(t, &[("p.kdl", &with(bad))]);
        assert!(has(&e, msg), "{t}: {e:?}");
    }
}

/// `retraction` in the extruder (`docs/config.md`, "Firmware retraction").
#[test]
fn firmware_retraction() {
    use kiseki_config::RetractionConfig;
    let with_e = |extruder: &str| -> String {
        MIN.to_string()
            + &format!(
                "stepper \"e\" motor=\"main:E\" {{ rotation-distance 8; run-current 0.5; }}\n{HOTEND}\
                 toolhead \"t0\" {{ heater \"hotend\"; extruder {{ stepper \"e\"; max-extrude-only-velocity 40; {extruder} }}; }}\n"
            )
    };
    // Not configured by default.
    let c = load("rtr0", &[("p.kdl", &with_e(""))]).unwrap();
    assert_eq!(c.extruder().cloned().unwrap().retraction, None);
    // Defaults: unretract speed = speed, no extra, no hop.
    let c = load(
        "rtr1",
        &[("p.kdl", &with_e("retraction { length 0.8; speed 40; }"))],
    )
    .unwrap();
    assert_eq!(
        c.extruder().cloned().unwrap().retraction,
        Some(RetractionConfig {
            length: 0.8,
            speed: 40.0,
            unretract_speed: 40.0,
            unretract_extra_length: 0.0,
            z_hop: 0.0,
        })
    );
    let c = load(
        "rtr2",
        &[(
            "p.kdl",
            &with_e(
                "retraction { length 6; speed 30; unretract-speed 20; unretract-extra-length 0.1; z-hop 0.4; }",
            ),
        )],
    )
    .unwrap();
    assert_eq!(
        c.extruder().cloned().unwrap().retraction,
        Some(RetractionConfig {
            length: 6.0,
            speed: 30.0,
            unretract_speed: 20.0,
            unretract_extra_length: 0.1,
            z_hop: 0.4,
        })
    );
    for (n, body, msg) in [
        (3, "retraction { speed 30; }", "`retraction` needs `length`"),
        (4, "retraction { length 1; }", "`retraction` needs `speed`"),
        (
            5,
            "retraction { length 0; speed 30; }",
            "`length` must be above 0 to 50 mm, not 0",
        ),
        (
            6,
            "retraction { length 51; speed 30; }",
            "`length` must be above 0 to 50 mm",
        ),
        (7, "retraction { length -1; speed 30; }", "`length` must be"),
        (
            8,
            "retraction { length 1; speed 0; }",
            "`speed` must be above 0",
        ),
        (
            9,
            "retraction { length 1; speed 41; }",
            "retraction `speed` 41 mm/s is above the extruder's extrude-only velocity limit 40",
        ),
        (
            10,
            "retraction { length 1; speed 30; unretract-speed 50; }",
            "retraction `unretract-speed` 50 mm/s is above",
        ),
        (
            11,
            "retraction { length 1; speed 30; unretract-extra-length -0.1; }",
            "`unretract-extra-length` must be 0 to 10 mm",
        ),
        (
            12,
            "retraction { length 1; speed 30; z-hop 11; }",
            "`z-hop` must be 0 to 10 mm",
        ),
        (
            13,
            "retraction { length 1; speed 30; zhop 1; }",
            "unknown node `zhop` in `retraction`",
        ),
        (15, "retraction { length \"1\"; speed 30; }", "number"),
        (
            16,
            "retraction 1 { length 1; speed 30; }",
            "takes 0 arguments",
        ),
    ] {
        let e = errors(&format!("rtr{n}"), &[("p.kdl", &with_e(body))]);
        assert!(has(&e, msg), "{n} {msg}: {e:?}");
    }
    // Unknown-node help names the new child.
    let e = errors(
        "rtr17",
        &[("p.kdl", &with_e("retracton { length 1; speed 30; }"))],
    );
    assert!(has(&e, "retraction"), "{e:?}");
}

// ------------------------------------------------------------------ accelerometer

/// The simulator example with the accelerometer, written as a layer over the
/// repository's corexy-4z-ebb36.kdl (found through `--include-dir`).
fn accel_cfg(test: &str, extra: &str) -> Result<PrinterConfig, Error> {
    let text = format!("format-version 1\ninclude \"corexy-4z-ebb36.kdl\"\n{extra}\n");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("config-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), text).unwrap();
    PrinterConfig::load(
        dir.join("p.kdl"),
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards"), root().join("configs/sim")],
            include_dirs: vec![root().join("configs/sim")],
            ..Default::default()
        },
    )
}

#[test]
fn accelerometer_example_loads_with_its_settings() {
    let c =
        PrinterConfig::load(root().join("configs/sim/corexy-accel-ebb36.kdl"), &opts()).unwrap();
    assert_eq!(c.accelerometers.len(), 1);
    let a = &c.accelerometers[0];
    assert_eq!(
        (a.name.as_str(), a.resource.as_str(), a.index),
        ("toolhead", "ADXL345", 0)
    );
    assert_eq!(c.devices[a.device].name, "tool");
    let r = &c.resonance_test;
    assert_eq!(r.max_accel, 6000.0);
    assert_eq!(r.frequency_range, (5.0, 130.0));
    assert_eq!(r.sample_rate, 1600);
    assert_eq!(r.accels.len(), 1);
    assert_eq!(r.accels[0].axes, [Axis::X, Axis::Y]);
    // A firmware build reads neither node (no option is derived yet).
    let f =
        PrinterConfig::load_firmware(root().join("configs/sim/corexy-accel-ebb36.kdl"), &opts());
    assert!(f.is_ok());
}

#[test]
fn resonance_test_defaults_follow_the_kinematics_and_decision_4() {
    let c = accel_cfg(
        "rt_defaults",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#,
    )
    .unwrap();
    assert_eq!(c.resonance_test.max_accel, c.kinematics.max_accel);
    assert_eq!(c.resonance_test.sample_rate, 1600);
    assert_eq!(c.resonance_test.frequency_range, (5.0, 130.0));
    assert_eq!(c.resonance_test.accel_per_hz, 75.0);
    let c150 = accel_cfg(
        "rt_per_hz",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test { accel-per-hz 150; }"#,
    )
    .unwrap();
    assert_eq!(c150.resonance_test.accel_per_hz, 150.0);
    let glide = |c: &PrinterConfig| {
        (
            c.resonance_test.glide_distance,
            c.resonance_test.glide_accel,
        )
    };
    assert_eq!(glide(&c), (40.0, 400.0));
    assert_eq!(glide(&c150), (40.0, 400.0));
    for (mm, a) in [(0.0, 400.0), (5.0, 5000.0), (200.0, 100.0)] {
        let g = accel_cfg(
            "rt_glide",
            &format!(
                r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test {{ glide-distance {mm}; glide-accel {a}; }}"#
            ),
        )
        .unwrap();
        assert_eq!(glide(&g), (mm, a));
    }
    assert!(c.resonance_test.accels.is_empty());
    let c = accel_cfg(
        "rt_800",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test { sample-rate 800; accel "t" axes="y"; }"#,
    )
    .unwrap();
    assert_eq!(c.resonance_test.frequency_range, (5.0, 130.0));
    assert_eq!(c.resonance_test.accels[0].axes, [Axis::Y]);
    // Configs without the nodes: none, defaults.
    let c = PrinterConfig::load(root().join("configs/sim/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    assert!(c.accelerometers.is_empty());
    assert_eq!(c.resonance_test.sample_rate, 1600);
}

#[test]
fn accelerometer_refusals_are_explained() {
    let a = r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#;
    let cases: Vec<(String, &str)> = vec![
        (
            r#"accelerometer "t" from="main:ADXL345" bus="accel""#.into(),
            "has no accelerometer",
        ),
        (
            r#"accelerometer "t" from="tool:ADXL34" bus="accel""#.into(),
            "did you mean",
        ),
        (
            r#"accelerometer "t" from="tool:TH0" bus="accel""#.into(),
            "not an accelerometer",
        ),
        (r#"accelerometer "t""#.into(), "from"),
        (
            format!("{a}\naccelerometer \"u\" from=\"tool:ADXL345\" bus=\"accel\""),
            "one per device",
        ),
        (
            r#"accelerometer "t" from="tool:ADXL345" bus="accel" { rate 5; }"#.into(),
            "unknown",
        ),
        // Its bus (user decision 2026-12-08): named, declared, the one it
        // is on, by name.
        (
            r#"accelerometer "t" from="tool:ADXL345""#.into(),
            "needs its SPI bus",
        ),
        (
            r#"accelerometer "t" from="tool:ADXL345" bus="accel""#.into(),
            "no spi-bus `accel`",
        ),
        (
            r#"spi-bus "accel" from="tool:SPI1-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#
                .into(),
            "is not the bus the sensor is on",
        ),
        (
            r#"spi-bus "accel" sck="tool:@PB10" miso="tool:@PB2" mosi="tool:@PB11"
accelerometer "t" from="tool:ADXL345" bus="accel""#
                .into(),
            "the pin form is only the board's driver SPI bus",
        ),
        (
            format!("{a}\nresonance-test {{ max-accel 0; }}"),
            "outside 0 (exclusive)",
        ),
        (
            format!("{a}\nresonance-test {{ max-accel 60000; }}"),
            "outside 0 (exclusive)",
        ),
        (
            format!("{a}\nresonance-test {{ accel-per-hz 501; }}"),
            "outside 10..=500",
        ),
        (
            format!("{a}\nresonance-test {{ accel-per-hz 9; }}"),
            "outside 10..=500",
        ),
        (
            format!("{a}\nresonance-test {{ glide-distance 4; }}"),
            "`glide-distance` 4 is neither 0 (no glide) nor in 5..=200 mm",
        ),
        (
            format!("{a}\nresonance-test {{ glide-distance 201; }}"),
            "nor in 5..=200",
        ),
        (
            format!("{a}\nresonance-test {{ glide-distance -5; }}"),
            "nor in 5..=200",
        ),
        (
            format!("{a}\nresonance-test {{ glide-accel 0; }}"),
            "outside 100..=5000",
        ),
        (
            format!("{a}\nresonance-test {{ frequency-range 4 100; }}"),
            "5 <= min < max",
        ),
        (
            format!("{a}\nresonance-test {{ frequency-range 50 40; }}"),
            "5 <= min < max",
        ),
        (
            format!("{a}\nresonance-test {{ frequency-range 5 160; }}"),
            "at most 150",
        ),
        (
            format!("{a}\nresonance-test {{ sample-rate 800; frequency-range 5 201; }}"),
            "<= 150",
        ),
        (
            format!("{a}\nresonance-test {{ frequency-range 5; }}"),
            "two values",
        ),
        (
            format!("{a}\nresonance-test {{ sample-rate 400; }}"),
            "800, 1600 or 3200",
        ),
        (
            format!("{a}\nresonance-test {{ accel \"x\" axes=\"x\"; }}"),
            "no accelerometer `x`",
        ),
        (
            format!("{a}\nresonance-test {{ accel \"t\" axes=\"z\"; }}"),
            "only x and y",
        ),
        (
            format!("{a}\nresonance-test {{ accel \"t\"; }}"),
            "needs `axes=",
        ),
        (
            format!("{a}\nresonance-test {{ accel \"t\" axes=\"x x\"; }}"),
            "twice",
        ),
        (
            format!("{a}\nresonance-test {{ accel \"t\" axes=\"\"; }}"),
            "is empty",
        ),
        (format!("{a}\nresonance-test {{ speed 3; }}"), "unknown"),
    ];
    for (i, (extra, want)) in cases.iter().enumerate() {
        let e = match accel_cfg(&format!("acc_err_{i}"), extra) {
            Ok(_) => panic!("{extra}: expected errors"),
            Err(e) => e.0,
        };
        assert!(has(&e, want), "{extra}: want `{want}` in {e:?}");
    }
}

/// The simulator example with its toolhead on the LIS2DW12 fixture board
/// (`fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl`: the EBB36 with a
/// LIS2DW12 where its ADXL345 is), plus `extra`.
fn lis2dw_cfg(test: &str, extra: &str) -> Result<PrinterConfig, Error> {
    let base = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "device \"tool\" board=\"btt-ebb36-v1.2\"",
            "device \"tool\" board=\"stm32g0b1-lis2dw-check\"",
        );
    assert!(base.contains("stm32g0b1-lis2dw-check"));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("config-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), format!("{base}\n{extra}\n")).unwrap();
    PrinterConfig::load(
        dir.join("p.kdl"),
        &LoadOptions {
            board_dirs: vec![
                root().join("configs/boards"),
                root().join("configs/sim"),
                root().join("fw/test-configs/boards"),
            ],
            include_dirs: vec![root().join("configs/sim")],
            ..Default::default()
        },
    )
}

/// A LIS2DW12 (`kind="lis2dw12"`) loads with its kind; a sample rate it
/// lacks (3200 Hz) is refused naming it; the ADXL345's kind is carried too.
#[test]
fn a_lis2dw12_accelerometer_loads_and_its_rates_are_checked() {
    let a = r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:LIS2DW" bus="accel""#;
    let c = lis2dw_cfg(
        "lis_ok",
        &format!("{a}\nresonance-test {{ accel \"t\" axes=\"x y\"; }}"),
    )
    .unwrap();
    assert_eq!(c.accelerometers[0].kind, kiseki_proto::AccelKind::Lis2dw12);
    assert_eq!(c.accelerometers[0].resource, "LIS2DW");
    assert_eq!(c.resonance_test.sample_rate, 1600);
    lis2dw_cfg(
        "lis_800",
        &format!("{a}\nresonance-test {{ sample-rate 800; }}"),
    )
    .unwrap();
    let e = match lis2dw_cfg(
        "lis_3200",
        &format!("{a}\nresonance-test {{ sample-rate 3200; }}"),
    ) {
        Ok(_) => panic!("3200 Hz on a LIS2DW12 loads"),
        Err(e) => e.0,
    };
    assert!(has(&e, "LIS2DW12, whose highest rate is 1600 Hz"), "{e:?}");
    let c = accel_cfg(
        "adxl_kind",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#,
    )
    .unwrap();
    assert_eq!(c.accelerometers[0].kind, kiseki_proto::AccelKind::Adxl345);
}

/// A sensor on a bit-banged bus (the SV06 ACE toolhead's) loads, marked so;
/// 3200 Hz is refused there even for an ADXL345, which has the rate.
#[test]
fn an_accelerometer_on_a_bit_banged_bus_is_limited_to_1600_hz() {
    let c =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    let t = c
        .accelerometers
        .iter()
        .find(|a| a.name == "toolhead-accel")
        .unwrap();
    assert_eq!(c.devices[t.device].name, "toolhead");
    assert!(t.bit_banged);
    assert!(!c.accelerometers[0].bit_banged, "the host's spidev");

    let text = |rate: u16| {
        sv06_text()
            .replace("sample-rate 1600", &format!("sample-rate {rate}"))
            .replace("board=\"sovol-sv06-ace-toolhead\"", "board=\"adxl\"")
            .replace("toolhead:LIS2DW", "toolhead:ADXL345")
            .replace(
                "accelerometer \"bed-accel\" from=\"host:BED-LIS2DW\" bus=\"bed-spi\"",
                "",
            )
            .replace("    accel \"bed-accel\" axes=\"y\"\n", "")
    };
    let board = "format-version 1\nbased-on \"sovol-sv06-ace-toolhead\"\n\
                 board { name \"adxl\"; }\nremove accelerometer \"LIS2DW\"\n\
                 accelerometer \"ADXL345\" kind=\"adxl345\" spi-bus=\"ACCEL-SPI-BUS\" cs=\"PB8\"\n";
    let load_at = |test: &str, rate| {
        load(
            test,
            &[("printer.kdl", &text(rate)), ("adxl.board.kdl", board)],
        )
    };
    assert!(load_at("bb-1600", 1600).unwrap().accelerometers[0].bit_banged);
    let e = load_at("bb-3200", 3200).unwrap_err().0;
    assert!(
        has(
            &e,
            "`toolhead-accel` is on a bit-banged SPI bus, read at 1600 Hz at most"
        ),
        "{e:?}"
    );
}

#[test]
fn a_can_bus_that_cannot_carry_the_rate_is_refused() {
    use kiseki_config::accelerometer::can_share;
    assert!((can_share(1600, 1_000_000) - 0.25).abs() < 1e-9);
    assert!((can_share(3200, 1_000_000) - 0.5).abs() < 1e-9);
    // 3200 Hz fits a 1 Mbit/s bus (50 %).
    accel_cfg(
        "can_3200",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test { sample-rate 3200; }"#,
    )
    .unwrap();
    // On a 500 kbit/s bus 3200 Hz is refused, 1600 Hz fits.
    let slow = r#"device "tool" board="btt-ebb36-v1.2" {
    jumper "PT1000" off
    link "can" interface="can0" id="corexy-tool" bitrate=500000
}
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#;
    let e = accel_cfg(
        "can_slow",
        &format!("{slow}\nresonance-test {{ sample-rate 3200; }}"),
    )
    .unwrap_err()
    .0;
    assert!(
        has(&e, "100 % of device `tool`'s 500 kbit/s CAN bus"),
        "{e:?}"
    );
    accel_cfg(
        "can_slow_ok",
        &format!("{slow}\nresonance-test {{ sample-rate 1600; }}"),
    )
    .unwrap();
}

#[test]
fn a_can_rate_above_the_known_fit_is_accepted_with_a_warning() {
    // Delta review of ksk-qrcv (ksk-dq4h): 1600 Hz at 1 Mbit/s is the CAN
    // rate known to fit the firmware's transmit path; 3200 Hz at 1 Mbit/s
    // and 1600 Hz at 500 kbit/s are accepted (the device too) with a
    // warning that they are expected to lose samples.
    let warns = |c: &PrinterConfig| {
        c.warnings
            .iter()
            .filter(|w| w.message.contains("expected to lose samples"))
            .map(|w| w.message.clone())
            .collect::<Vec<_>>()
    };
    let c = accel_cfg(
        "can_fit_1600",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test { sample-rate 1600; }"#,
    )
    .unwrap();
    assert!(warns(&c).is_empty(), "{:?}", c.warnings);
    let c = accel_cfg(
        "can_warn_3200",
        r#"spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
resonance-test { sample-rate 3200; }"#,
    )
    .unwrap();
    let w = warns(&c);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(
        w[0].contains("3200 Hz takes 50 % of device `tool`'s 1000 kbit/s CAN bus")
            && w[0].contains("1600 Hz at 1 Mbit/s is the CAN rate known to fit"),
        "{w:?}"
    );
    let slow = r#"device "tool" board="btt-ebb36-v1.2" {
    jumper "PT1000" off
    link "can" interface="can0" id="corexy-tool" bitrate=500000
}
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel""#;
    let c = accel_cfg(
        "can_warn_slow",
        &format!("{slow}\nresonance-test {{ sample-rate 1600; }}"),
    )
    .unwrap();
    assert_eq!(warns(&c).len(), 1, "{:?}", c.warnings);
}

#[test]
fn accelerometers_on_one_can_bus_share_its_half() {
    // Review F8: two sensors on one bus are checked together (each device
    // still holds its own stream to 50 %).
    let two = r#"device "tool2" board="btt-ebb36-v1.2" {
    jumper "PT1000" off
    link "can" interface="can0" id="corexy-tool2"
}
spi-bus "accel" from="tool:SPI2-BUS"
accelerometer "t" from="tool:ADXL345" bus="accel"
spi-bus "accel2" from="tool2:SPI2-BUS"
accelerometer "t2" from="tool2:ADXL345" bus="accel2""#;
    let rt = |rate: u16| {
        format!(
            "{two}\nresonance-test {{ accel \"t\" axes=\"x\"; accel \"t2\" axes=\"y\"; sample-rate {rate}; }}"
        )
    };
    // 2 x 25 % at 1600 Hz on 1 Mbit/s: exactly half.
    accel_cfg("can_two_ok", &rt(1600)).unwrap();
    let e = accel_cfg("can_two", &rt(3200)).unwrap_err().0;
    assert!(
        has(
            &e,
            "accelerometers `t`, `t2` share CAN bus `can0`: 3200 Hz each would take 100 % of its 1000 kbit/s together on average"
        ),
        "{e:?}"
    );
}

/// TMC5160 modules in Octopus sockets (ksk-fu66): accepted with a sense
/// resistor and a run current up to the chip's full scale; refused above
/// it and for sensorless homing.
#[test]
fn tmc5160_modules() {
    let t = OCTO.replacen(
        "driver \"tmc2209\" sense-ohm=0.11",
        "driver \"tmc5160\" sense-ohm=0.075 bus=\"drivers\"",
        1,
    ) + "spi-bus \"drivers\" from=\"main:SPI1-BUS\"\n";
    let c = load("tmc5160_ok", &[("p.kdl", &t)]).unwrap();
    let d = c.steppers[0].driver.as_ref().unwrap();
    assert_eq!(
        (d.kind, d.address, d.sense_ohm),
        (kiseki_config::ModuleKind::Tmc5160, 0, 0.075)
    );
    assert!((kiseki_config::tmc5160_max_current(0.075) - 3.064).abs() < 0.001);
    // Above full scale (3.06 A with 0.075 Ohm).
    let big = t.replacen("run-current 0.8", "run-current 3.2", 1);
    if big != t {
        assert!(has(&errors("tmc5160_big", &[("p.kdl", &big)]), "TMC5160's"));
    }
    // Sensorless homing on a TMC5160: refused.
    let stall = t
        .replacen("jumper \"MOTOR0-DIAG\" off", "jumper \"MOTOR0-DIAG\" on", 1)
        .replacen(
            "endstop \"main:DIAG0\" trigger=\"high\"",
            "endstop stall=\"stepper-x\" threshold=50",
            1,
        );
    assert!(has(
        &errors("tmc5160_stall", &[("p.kdl", &stall)]),
        "TMC5160"
    ));
}

/// The SPI bus of a TMC5160 is declared in the printer config (`spi-bus`)
/// and named by the driver (`bus=`); user decision 2026-12-08.
#[test]
fn spi_bus_declared_and_named() {
    let module = |bus: &str| {
        OCTO.replacen(
            "driver \"tmc2209\" sense-ohm=0.11",
            &format!("driver \"tmc5160\" sense-ohm=0.075{bus}"),
            1,
        )
    };
    let decl = "spi-bus \"drivers\" from=\"main:SPI1-BUS\"\n";
    // Declared and named: the bus is in the config.
    let c = load("spi_ok", &[("p.kdl", &(module(" bus=\"drivers\"") + decl))]).unwrap();
    assert_eq!(c.spi_buses.len(), 1);
    assert_eq!(c.spi_buses[0].option_value(), "SPI1-BUS");
    assert_eq!(c.spi_buses[0].pins, ["PA5", "PA6", "PA7"].map(String::from));
    // Not declared: an error naming the spi-bus to declare.
    let e = errors("spi_undeclared", &[("p.kdl", &module(""))]);
    assert!(
        has(
            &e,
            "its TMC5160 is on board spi-bus `SPI1-BUS` of device `main`"
        ) && e.iter().any(|d| d
            .help
            .as_deref()
            .is_some_and(|h| h.contains("spi-bus \"drivers\" from=\"main:SPI1-BUS\""))),
        "{e:?}"
    );
    // Declared but not named by the driver: still an error.
    let e = errors("spi_unnamed", &[("p.kdl", &(module("") + decl))]);
    assert!(has(&e, "declared here as spi-bus `drivers`"), "{e:?}");
    // A name the config does not declare.
    let e = errors(
        "spi_typo",
        &[("p.kdl", &(module(" bus=\"driver\"") + decl))],
    );
    assert!(
        has(&e, "no spi-bus `driver` in the printer config"),
        "{e:?}"
    );
    // `bus=` on a module without SPI.
    let t = OCTO.replacen(
        "driver \"tmc2209\" sense-ohm=0.11",
        "driver \"tmc2209\" sense-ohm=0.11 bus=\"drivers\"",
        1,
    ) + decl;
    assert!(has(
        &errors("spi_2209", &[("p.kdl", &t)]),
        "`bus=` names the SPI bus of a TMC5160"
    ));
    // A declared bus no driver names: accepted silently (as an unused
    // `i2c-bus`); it still opens the bus in the image.
    let c = load("spi_unused", &[("p.kdl", &(OCTO.to_string() + decl))]).unwrap();
    assert_eq!(c.spi_buses.len(), 1);
    // The pin form on the same wires (bit-banged).
    let pins = "spi-bus \"drivers\" sck=\"main:@PA5\" miso=\"main:@PA6\" mosi=\"main:@PA7\"\n";
    let c = load(
        "spi_pins",
        &[("p.kdl", &(module(" bus=\"drivers\"") + pins))],
    )
    .unwrap();
    assert_eq!(c.spi_buses[0].option_value(), "@PA5,@PA6,@PA7");
    // Refused: a bus that is not the drivers' bus, a board bus that does
    // not exist, two buses on one device, from= with pins, missing pins.
    for (name, text, needle) in [
        (
            "spi_other",
            "spi-bus \"d\" sck=\"main:@PB13\" miso=\"main:@PB14\" mosi=\"main:@PB15\"\n",
            "the pin form is only the board's driver SPI bus",
        ),
        (
            "spi_nobus",
            "spi-bus \"d\" from=\"main:SPI9-BUS\"\n",
            "has no spi-bus `SPI9-BUS`",
        ),
        (
            "spi_two",
            "spi-bus \"d\" from=\"main:SPI1-BUS\"\nspi-bus \"e\" sck=\"main:@PA5\" miso=\"main:@PA6\" mosi=\"main:@PA7\"\n",
            "is on the same wires as spi-bus `d`",
        ),
        (
            "spi_both",
            "spi-bus \"d\" from=\"main:SPI1-BUS\" sck=\"main:@PA5\"\n",
            "`from=` gives the wiring",
        ),
        (
            "spi_half",
            "spi-bus \"d\" sck=\"main:@PA5\"\n",
            "needs its wiring",
        ),
    ] {
        let e = errors(name, &[("p.kdl", &(OCTO.to_string() + text))]);
        assert!(has(&e, needle), "{name}: {e:?}");
    }
    // Any board SPI bus may be declared (user decision 2026-12-08), used or
    // not: the EBB36's SPI1 (the PT100 amplifier's), the SKR's SD card bus.
    for (name, board, bus) in [
        ("spi_ebb", "btt-ebb36-v1.2", "SPI1-BUS"),
        ("spi_skr", "btt-skr-mini-e3-v3.0", "SPI1-BUS"),
    ] {
        let t = format!(
            "{OCTO}device \"other\" board=\"{board}\" {{\n    link \"usb\" sim=#true\n}}\nspi-bus \"d\" from=\"other:{bus}\"\n"
        );
        let c = load(name, &[("p.kdl", &t)]).unwrap();
        assert_eq!(c.spi_buses[0].option_value(), bus);
    }
}

/// The saved data (`<stem>.saved-data.kdl` beside the top-level config)
/// is the last layer: after the top file and all its includes, so its
/// values win; it may `remove`; it takes no `include`; its diagnostics
/// name it (K-864).
#[test]
fn saved_data_is_the_last_layer() {
    let top = "format-version 1\ninclude \"base.kdl\"\nstepper \"stepper-x\" { run-current 0.6 }\n";
    let saved =
        "format-version 1\nstepper \"stepper-x\" { run-current 0.7 }\nremove fan \"part\"\n";
    let base = format!("{MIN}fan \"part\" output=\"main:FAN0\"\n");
    let c = load(
        "saved-last",
        &[
            ("p.kdl", top),
            ("base.kdl", &base),
            ("p.saved-data.kdl", saved),
        ],
    )
    .unwrap();
    assert_eq!(
        c.steppers[0].driver.as_ref().map(|d| d.run_current),
        Some(0.7)
    );
    assert!(c.fans.is_empty());
    assert_eq!(c.saved_data, c.file.with_file_name("p.saved-data.kdl"));
    // Only the top-level config's saved data: an included file's is not
    // read.
    let c = load(
        "saved-only-top",
        &[
            ("p.kdl", top),
            ("base.kdl", &base),
            ("base.saved-data.kdl", "format-version 1\nbad-node\n"),
        ],
    )
    .unwrap();
    assert_eq!(
        c.steppers[0].driver.as_ref().map(|d| d.run_current),
        Some(0.6)
    );
    // Errors name the saved data's file and line.
    let e = errors(
        "saved-errors",
        &[
            ("p.kdl", MIN),
            (
                "p.saved-data.kdl",
                "format-version 1\n\nremove fan \"part\"\n",
            ),
        ],
    );
    assert!(has(&e, "cannot remove fan \"part\""), "{e:?}");
    assert!(e[0].file.ends_with("p.saved-data.kdl"), "{e:?}");
    assert_eq!(e[0].location, Some((3, 1)));
    assert!(has(&e, "the config and its includes"), "{e:?}");
    let e = errors(
        "saved-include",
        &[
            ("p.kdl", MIN),
            ("p.saved-data.kdl", "format-version 1\ninclude \"x.kdl\"\n"),
        ],
    );
    assert!(has(&e, "the saved data takes no `include`"), "{e:?}");
    // The typed parse checks it like any layer.
    let e = errors(
        "saved-typed",
        &[
            ("p.kdl", MIN),
            (
                "p.saved-data.kdl",
                "format-version 1\nstepper \"stepper-x\" { run-curent 1 }\n",
            ),
        ],
    );
    assert!(has(&e, "did you mean `run-current`?"), "{e:?}");
    assert!(e[0].file.ends_with("p.saved-data.kdl"), "{e:?}");
}

/// A saved data with no nodes (emptied by hand, `touch`ed) is no saved
/// data; one with a node still needs its version.
#[test]
fn an_empty_or_comment_only_saved_data_is_no_saved_data() {
    for saved in ["", "\n", "// nothing\n", "/* gone */\n/-a { b 1; }\n"] {
        load(
            "saved-empty",
            &[("p.kdl", MIN), ("p.saved-data.kdl", saved)],
        )
        .unwrap_or_else(|e| panic!("{saved:?}: {e:?}"));
    }
    let e = errors(
        "saved-no-version",
        &[
            ("p.kdl", MIN),
            ("p.saved-data.kdl", "remove fan \"part\"\n"),
        ],
    );
    assert!(has(&e, "missing `format-version`"), "{e:?}");
}

/// `depends-on` in a printer config: a block of the saved data whose node
/// changed is skipped with a warning naming the saved data; in user files
/// a node a later include defines is not there yet (K-864).
#[test]
fn depends_on_in_printer_configs() {
    let saved = |v: &str| {
        format!(
            "format-version 1\nstepper \"stepper-x\" {{\n    depends-on stepper \"stepper-x\" {{ rotation-distance {v} }}\n    run-current 0.7\n}}\n"
        )
    };
    let c = load(
        "dep-holds",
        &[("p.kdl", MIN), ("p.saved-data.kdl", &saved("40"))],
    )
    .unwrap();
    assert_eq!(
        c.steppers[0].driver.as_ref().map(|d| d.run_current),
        Some(0.7)
    );
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    let c = load(
        "dep-skips",
        &[("p.kdl", MIN), ("p.saved-data.kdl", &saved("32"))],
    )
    .unwrap();
    assert_eq!(
        c.steppers[0].driver.as_ref().map(|d| d.run_current),
        Some(0.5)
    );
    let w = &c.warnings[0];
    assert!(
        w.message
            .contains("skipped this `stepper \"stepper-x\"` block")
            && w.message
                .contains("`rotation-distance 32`, but here it is `rotation-distance 40`"),
        "{w:?}"
    );
    assert!(w.file.ends_with("p.saved-data.kdl"), "{w:?}");
    assert_eq!(w.location, Some((3, 5)));
    // Two results for the same node, each its own block (K-863: a node
    // repeated in one file merges in order).
    let two = format!(
        "{}stepper \"stepper-x\" {{\n    depends-on stepper \"stepper-x\"\n    hold-fraction 0.3\n}}\n",
        saved("40")
    );
    let c = load("dep-two", &[("p.kdl", MIN), ("p.saved-data.kdl", &two)]).unwrap();
    let d = c.steppers[0].driver.as_ref().unwrap();
    assert_eq!((d.run_current, d.hold_fraction), (0.7, 0.3));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    // The order rule: the top file includes `a.kdl` then `b.kdl`; a block
    // in `a.kdl` that depends on a node `b.kdl` defines is skipped, one in
    // the top file is not.
    let a = "format-version 1\naxis \"x\" { homing { depends-on fan \"part\"; speed 22 } }\n";
    let b = "format-version 1\nfan \"part\" output=\"main:FAN0\"\n";
    let top = MIN
        .replacen(
            "format-version 1\n",
            "format-version 1\ninclude \"a.kdl\"\ninclude \"b.kdl\"\n",
            1,
        )
        .replacen(
            "homing { direction \"min\"; speed 20; }\n}\naxis \"z\"",
            "homing { depends-on fan \"part\"; direction \"min\"; speed 21; }\n}\naxis \"z\"",
            1,
        );
    assert!(top.contains("speed 21"), "MIN changed");
    let c = load("dep-order", &[("p.kdl", &top), ("a.kdl", a), ("b.kdl", b)]).unwrap();
    let speed = |i: usize| c.axes[i].homing.as_ref().map(|h| h.speed);
    assert_eq!((speed(0), speed(1)), (Some(20.0), Some(21.0)));
    assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
    assert!(c.warnings[0].file.ends_with("a.kdl"));
    assert!(
        c.warnings[0]
            .help
            .as_deref()
            .unwrap_or("")
            .contains("a later include defines is not there yet"),
        "{:?}",
        c.warnings
    );
}

/// A UART link's `baud=`: the default, a set rate, and what is refused
/// (`bitrate=` on a UART link, `baud=` on USB and CAN, a rate out of range).
#[test]
fn uart_link_baud() {
    let c =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    let main = c.devices.iter().find(|d| d.name == "main").unwrap();
    assert_eq!(main.link.kind, kiseki_config::LinkClass::Uart);
    assert_eq!(main.uart_baud, Some(250_000));
    assert_eq!(main.can_bitrate, None);
    let tool = c.devices.iter().find(|d| d.name == "toolhead").unwrap();
    assert_eq!(tool.uart_baud, None);
    let link = r#"link "uart" path="/dev/ttyS1" id="sv06-main""#;
    let t = sv06_text().replace(
        link,
        r#"link "uart" path="/dev/ttyS1" id="sv06-main" baud=1000000"#,
    );
    let c = load("uart-1m", &[("printer.kdl", &t)]).unwrap();
    let main = c.devices.iter().find(|d| d.name == "main").unwrap();
    assert_eq!(main.uart_baud, Some(1_000_000));
    for (test, node, msg) in [
        (
            "uart-bitrate",
            r#"link "uart" path="/dev/ttyS1" bitrate=250000"#,
            "it takes no `bitrate=`",
        ),
        (
            "uart-slow",
            r#"link "uart" path="/dev/ttyS1" baud=1200"#,
            "`baud=1200` is outside 57600 to 12000000",
        ),
        // 38 400 baud: a 512-byte request and its reply take 153 ms of the
        // 500 ms request timeout on the wire, more than the quarter allowed.
        (
            "uart-38400",
            r#"link "uart" path="/dev/ttyS1" baud=38400"#,
            "`baud=38400` is outside 57600 to 12000000",
        ),
    ] {
        let e = sv06_errors(test, |t| t.replace(link, node));
        assert!(has(&e, msg), "{test}: {e:?}");
    }
    let e = sv06_errors("usb-baud", |t| {
        t.replace(
            r#"link "usb" id="sv06-toolhead""#,
            r#"link "usb" id="sv06-toolhead" baud=250000"#,
        )
    });
    assert!(has(&e, "is not a UART link: it takes no `baud=`"), "{e:?}");
}

/// `host-loss-timeout "off"` on a UART device loads, with a warning: a
/// restarted daemon would meet the old session (nothing on a UART ends it).
#[test]
fn uart_device_without_a_host_loss_timeout_warns() {
    let link = r#"link "uart" path="/dev/ttyS1" id="sv06-main""#;
    let t = sv06_text().replace(link, &format!("{link}\n    host-loss-timeout \"off\""));
    let c = load("uart-off", &[("printer.kdl", &t)]).unwrap();
    assert!(
        c.warnings.iter().any(|w| w
            .to_string()
            .contains("`host-loss-timeout \"off\"` on a UART link")),
        "{:?}",
        c.warnings
    );
    let c = load("uart-5", &[("printer.kdl", &sv06_text())]).unwrap();
    assert!(
        !c.warnings
            .iter()
            .any(|w| w.to_string().contains("on a UART link"))
    );
}

/// The SV06 ACE config with its `load-cell` node replaced by `node`, on a
/// toolhead board whose cell converts at `rate` per second.
fn sv06_load_cell(test: &str, rate: u16, node: &str) -> Result<PrinterConfig, Error> {
    let base = std::fs::read_to_string(root().join("configs/printers/sovol-sv06-ace.kdl")).unwrap();
    let a = base.find("load-cell \"nozzle\"").unwrap();
    let b = a + base[a..].find("\n}\n").unwrap() + 3;
    let text = format!("{}{node}\n{}", &base[..a], &base[b..]).replace(
        "board=\"sovol-sv06-ace-toolhead\"",
        "board=\"sv06-tool-rate\"",
    );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("config-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), text).unwrap();
    std::fs::write(
        dir.join("sv06-tool-rate.board.kdl"),
        format!(
            "format-version 1\nbased-on \"sovol-sv06-ace-toolhead\"\n\
             load-cell \"HX711\" chip=\"hx711\" sck=\"PB13\" dout=\"PB15\" dout-pull=\"down\" rate-sps={rate}\n"
        ),
    )
    .unwrap();
    PrinterConfig::load(
        dir.join("p.kdl"),
        &LoadOptions {
            board_dirs: vec![dir.clone(), root().join("configs/boards")],
            ..Default::default()
        },
    )
}

const LOAD_CELL: &str = r#"load-cell "nozzle" from="toolhead:HX711" {
    direction "either"
    threshold 34000
    limit 150000
    tare-spread 2000
    probe-speed 2
}"#;

#[test]
fn the_sv06_load_cell_loads_with_its_settings_and_option() {
    let c =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    let l = &c.load_cells[0];
    assert_eq!((l.resource.as_str(), l.rate_sps), ("HX711", 80));
    assert_eq!((l.threshold, l.limit, l.count), (34_000, 150_000, 2));
    assert_eq!(l.gain, kiseki_proto::LoadCellGain::A128);
    assert_eq!(l.direction, kiseki_proto::LoadCellDirection::Either);
    assert!((l.sample_delay_s - 0.00625).abs() < 1e-12);
    assert!((l.max_overtravel - 0.3).abs() < 1e-12);
    let v = c.firmware_view();
    let tool = v.devices.iter().position(|d| d.name == "toolhead").unwrap();
    let lc = |i: usize| {
        kiseki_config::firmware_options::derive(&v, i)
            .unwrap()
            .options
            .into_iter()
            .find(|o| o.0 == kiseki_board::build_options::OptionKey::LoadCell)
            .map(|o| o.1)
    };
    assert_eq!(lc(tool).as_deref(), Some("HX711"));
    let main = v.devices.iter().position(|d| d.name == "main").unwrap();
    assert_eq!(lc(main), None);
}

#[test]
fn a_probe_speed_too_fast_for_the_rate_is_refused() {
    // The SV06's Z motors are on the main board, the cell on the
    // toolhead: the stop is relayed. At 80 per second with count 2 the
    // check takes 3 periods, the settling time (4 periods) as the sample
    // delay and the 50 ms relay: 137.5 ms, 0.28 mm at 2 mm/s, 0.41 mm at 3.
    sv06_load_cell("lc-80", 80, LOAD_CELL).unwrap();
    let e = sv06_load_cell(
        "lc-80-3",
        80,
        &LOAD_CELL.replace("probe-speed 2", "probe-speed 3"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("the Z axis can move 0.41 mm") && e.contains("probe-speed to 2.18"),
        "{e}"
    );
    // At 10 per second: 750 ms, 1.5 mm at 2 mm/s.
    let e = sv06_load_cell("lc-10", 10, LOAD_CELL)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("move 1.50 mm") && e.contains("probe-speed to 0.40"),
        "{e}"
    );
    // Slow enough, or a larger allowance, loads.
    sv06_load_cell(
        "lc-10-slow",
        10,
        &LOAD_CELL.replace("probe-speed 2", "probe-speed 0.35"),
    )
    .unwrap();
    sv06_load_cell(
        "lc-10-allow",
        10,
        &LOAD_CELL.replace("probe-speed 2", "probe-speed 2; max-overtravel 2"),
    )
    .unwrap();
    // A measured sample delay longer than the settling time counts as
    // it is: count 8 and 200 ms is 112.5 + 200 + 50 ms, 0.36 mm at 1 mm/s.
    let e = sv06_load_cell(
        "lc-80-delay",
        80,
        &LOAD_CELL.replace("probe-speed 2", "probe-speed 1; count 8; sample-delay 0.2"),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("move 0.36 mm"), "{e}");
    // A shorter one does not shorten the check: 2 mm/s still loads, 3
    // still does not, with a measured delay of zero.
    let e = sv06_load_cell(
        "lc-80-zero",
        80,
        &LOAD_CELL.replace("probe-speed 2", "probe-speed 3; sample-delay 0"),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("move 0.41 mm"), "{e}");
    // The firmware view (what `cargo fw` builds from) refuses it too.
    let e = PrinterConfig::load_firmware(
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-lc-80-3/p.kdl"),
        &LoadOptions {
            board_dirs: vec![
                Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-lc-80-3"),
                root().join("configs/boards"),
            ],
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("the Z axis can move 0.41 mm"), "{e}");
}

#[test]
fn a_load_cell_on_the_z_motors_device_needs_no_relay() {
    // One device drives Z and reads the cell: a local stop, 87.5 ms at 80
    // per second, so 3 mm/s (0.26 mm) loads and 4 mm/s (0.35 mm) does not.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-lc-local");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("mini-lc.board.kdl"),
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\n\
         load-cell \"HX711\" chip=\"hx711\" sck=\"PB8\" dout=\"PB9\" dout-pull=\"down\" rate-sps=80\n",
    )
    .unwrap();
    let base =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replace("board=\"btt-skr-mini-e3-v3.0\"", "board=\"mini-lc\"");
    let load = |speed: &str| {
        let node = LOAD_CELL
            .replace("toolhead:HX711", "main:HX711")
            .replace("probe-speed 2", speed);
        std::fs::write(dir.join("p.kdl"), format!("{base}\n{node}\n")).unwrap();
        PrinterConfig::load(
            dir.join("p.kdl"),
            &LoadOptions {
                board_dirs: vec![dir.clone(), root().join("configs/boards")],
                ..Default::default()
            },
        )
    };
    load("probe-speed 3").unwrap();
    let e = load("probe-speed 4").unwrap_err().to_string();
    assert!(e.contains("the Z axis can move 0.35 mm"), "{e}");
}

#[test]
fn load_cell_refusals_are_explained() {
    let cases: Vec<(String, &str)> = vec![
        (
            LOAD_CELL.replace("toolhead:HX711", "main:HX711"),
            "has no load-cell",
        ),
        (
            LOAD_CELL.replace("toolhead:HX711", "toolhead:TH"),
            "not a load-cell",
        ),
        (
            LOAD_CELL.replace("    threshold 34000\n", ""),
            "needs `threshold`",
        ),
        (
            LOAD_CELL.replace("    direction \"either\"\n", ""),
            "needs `direction`",
        ),
        (
            LOAD_CELL.replace("limit 150000", "limit 30000"),
            "must be above `threshold`",
        ),
        (
            LOAD_CELL.replace("threshold 34000", "threshold 34000; count 17"),
            "count",
        ),
        (
            LOAD_CELL.replace("threshold 34000", "threshold 34000; gain \"b16\""),
            "b16",
        ),
        (
            format!(
                "{LOAD_CELL}\n{}",
                LOAD_CELL.replace("\"nozzle\"", "\"other\"")
            ),
            "one per device",
        ),
        (
            LOAD_CELL.replace("tare-spread 2000", "tare-spread 34000"),
            "`tare-spread` 34000 must be below `threshold` 34000",
        ),
    ];
    for (i, (node, want)) in cases.iter().enumerate() {
        let e = sv06_load_cell(&format!("lc-refuse-{i}"), 80, node)
            .err()
            .unwrap_or_else(|| panic!("{node} loads"))
            .to_string();
        assert!(e.contains(want), "{node}: {e}");
    }
    // A required child with a bad value gives its own error only, not a
    // second one saying it is missing.
    for bad in ["probe-speed 0", "probe-speed -1", "probe-speed #nan"] {
        let e = sv06_load_cell(
            "lc-refuse-bad",
            80,
            &LOAD_CELL.replace("probe-speed 2", bad),
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("error"), "{bad}: {e}");
        assert!(!e.contains("needs `probe-speed`"), "{bad}: {e}");
    }
    let e = sv06_load_cell(
        "lc-refuse-thr",
        80,
        &LOAD_CELL.replace("threshold 34000", "threshold 16777216"),
    )
    .unwrap_err()
    .to_string();
    assert!(!e.contains("needs `threshold`"), "{e}");
}

/// The SV06 ACE (its own board files) with `edit` applied to its text,
/// and `saved` as its saved data when given.
fn sv06_edited(
    test: &str,
    edit: impl Fn(String) -> String,
    saved: Option<&str>,
) -> Result<PrinterConfig, Error> {
    let base = std::fs::read_to_string(root().join("configs/printers/sovol-sv06-ace.kdl")).unwrap();
    let text = edit(base.clone());
    assert_ne!(text, base, "the edit changed nothing");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("config-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), text).unwrap();
    if let Some(s) = saved {
        std::fs::write(dir.join("p.saved-data.kdl"), s).unwrap();
    }
    PrinterConfig::load(dir.join("p.kdl"), &opts())
}

const PB6: &str = "endstop \"toolhead:PROBE\" trigger=\"low\" pull=\"down\"";

/// Z through the load cell: the PB6 line replaced, the switch-only lines
/// (`probe-offset`, `second-speed`) taken out.
fn to_load_cell(t: String) -> String {
    t.replace(PB6, "endstop load-cell=\"nozzle\"")
        .replace("    probe-offset x=0 y=0\n", "")
        .replace("        second-speed 1\n", "")
}

#[test]
fn z_homes_through_the_load_cell() {
    let c = PrinterConfig::load(
        root().join("configs/sim/sovol-sv06-ace-load-cell.kdl"),
        &opts(),
    )
    .unwrap();
    let z = c.axis(Axis::Z);
    assert_eq!(z.load_cell.as_deref(), Some("nozzle"));
    assert!(z.endstop.is_none() && z.probe_offset.is_none());
    // Two approaches (the second only says there is one).
    assert!(z.homing.as_ref().unwrap().second_speed.is_some());
    assert!(
        c.summary()
            .contains("through load cell nozzle (2 mm/s, two approaches"),
        "{}",
        c.summary()
    );
    // The representative config keeps the PB6 trigger line.
    let p =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    assert!(p.axis(Axis::Z).load_cell.is_none() && p.axis(Axis::Z).endstop.is_some());
    sv06_edited("lc-z-ok", to_load_cell, None).unwrap();
}

#[test]
fn load_cell_endstop_refusals_are_explained() {
    type Edit = Box<dyn Fn(String) -> String>;
    let cases: Vec<(&str, Edit, &str)> = vec![
        (
            "unknown",
            Box::new(|t| to_load_cell(t).replace("load-cell=\"nozzle\"", "load-cell=\"nozle\"")),
            "axis Z: no load-cell `nozle`",
        ),
        (
            "both",
            Box::new(|t| {
                to_load_cell(t).replace(
                    "endstop load-cell=\"nozzle\"",
                    "endstop load-cell=\"nozzle\"\n    endstop eddy-probe=\"p\"",
                )
            }),
            "",
        ),
        (
            "second-speed",
            Box::new(|t| {
                t.replace(PB6, "endstop load-cell=\"nozzle\"")
                    .replace("    probe-offset x=0 y=0\n", "")
            }),
            "`second-speed` does not apply to load-cell homing",
        ),
        (
            "probe-offset",
            Box::new(|t| {
                t.replace(PB6, "endstop load-cell=\"nozzle\"")
                    .replace("        second-speed 1\n", "")
            }),
            "a load cell measures at the nozzle",
        ),
        (
            "on-x",
            Box::new(|t| {
                to_load_cell(t).replace(
                    "endstop stall=\"stepper-x\" threshold=95",
                    "endstop load-cell=\"nozzle\"",
                )
            }),
            "only Z homes against a load cell",
        ),
        (
            "fast",
            Box::new(|t| {
                to_load_cell(t).replace(
                    "max-velocity 10                 // stock 15",
                    "max-velocity 1.5",
                )
            }),
            "probe-speed 2 mm/s is above the Z axis limit 1.5 mm/s",
        ),
        (
            "random-far",
            Box::new(|t| {
                to_load_cell(t).replace(
                    "xy-position 110 110",
                    "xy-position 110 2\n        random-distance 10",
                )
            }),
            "within 10 mm (`random-distance`) of `xy-position` X110 Y2 is not all inside the X/Y limits",
        ),
        (
            "random-switch",
            Box::new(|t| {
                t.replace(
                    "xy-position 110 110",
                    "xy-position 110 110\n        random-distance 5",
                )
            }),
            "or through a load cell",
        ),
    ];
    for (name, edit, want) in cases {
        let e = sv06_edited(&format!("lc-z-{name}"), edit, None)
            .expect_err(name)
            .to_string();
        assert!(e.contains(want), "{name}: {e}");
    }
}

#[test]
fn the_saved_sample_delay_is_what_the_speed_check_uses() {
    // 50 ms: under the settling time (4 periods at 80 SPS, 50 ms), which
    // the check takes as the worst case: loads, back-dated by 50 ms.
    let c = sv06_edited(
        "lc-saved-ok",
        to_load_cell,
        Some("format-version 1\nload-cell \"nozzle\" { sample-delay 0.05; }\n"),
    )
    .unwrap();
    assert!((c.load_cells[0].sample_delay_s - 0.05).abs() < 1e-12);
    // 100 ms: 3 periods + 100 ms + the 50 ms relay is 187.5 ms, 0.375 mm
    // at 2 mm/s, over max-overtravel 0.3.
    let e = sv06_edited(
        "lc-saved-slow",
        to_load_cell,
        Some("format-version 1\nload-cell \"nozzle\" { sample-delay 0.1; }\n"),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("can move 0.38 mm in the 188 ms"), "{e}");
    // The error names the saved delay and where it was written.
    assert!(e.contains("`sample-delay` 100.00 ms, written at"), "{e}");
    assert!(e.contains("p.saved-data.kdl"), "{e}");
}

#[test]
fn load_cell_approach_starts_must_leave_the_free_travel() {
    // At 2 mm/s and 50 mm/s^2 the SV06 needs 0.04 + 6 x 0.025 = 0.19 mm,
    // 0.2375 with the spare: its own values (retract 2, lift 5,
    // sample-retract 2) load.
    sv06_edited("lc-free-ok", to_load_cell, None).unwrap();
    for (test, from, to, says) in [
        // 1 mm/s^2: 2 mm to reach 2 mm/s, over retract 2.
        (
            "lc-free-accel",
            "    probe-accel 50\n",
            "    probe-accel 1\n",
            "Z homing `retract`",
        ),
        (
            "lc-free-sample-retract",
            "    sample-retract 2\n",
            "    sample-retract 0.1\n",
            "`probing { sample-retract }`",
        ),
        (
            "lc-free-lift",
            "    lift 5 ",
            "    lift 0.23 ",
            "`probing { lift }`",
        ),
    ] {
        let e = sv06_edited(test, |t| to_load_cell(t).replacen(from, to, 1), None)
            .unwrap_err()
            .to_string();
        assert!(e.contains(says), "{test}: {e}");
        assert!(
            e.contains("of free travel the load cell's approach needs"),
            "{test}: {e}"
        );
    }
}

#[test]
fn a_saved_sample_delay_of_a_renamed_load_cell_is_skipped() {
    // The block the calibration writes, for a cell since renamed: skipped
    // with a warning at its `depends-on`, the config loads.
    let block = kiseki_config::load_cell::saved_block("nozzle", 0.02);
    assert!(block.contains("depends-on load-cell \"nozzle\""), "{block}");
    let c = sv06_edited(
        "lc-saved-renamed",
        |t| {
            to_load_cell(t)
                .replace("load-cell \"nozzle\" from=", "load-cell \"cell\" from=")
                .replace("endstop load-cell=\"nozzle\"", "endstop load-cell=\"cell\"")
        },
        Some(&format!("format-version 1\n{block}")),
    )
    .unwrap();
    assert_eq!(c.load_cells[0].name, "cell");
    assert!((c.load_cells[0].sample_delay_s - 0.00625).abs() < 1e-12);
    assert!(
        c.warnings
            .iter()
            .any(|w| w.to_string().contains("depends on `load-cell \"nozzle\"`")),
        "{:?}",
        c.warnings
    );
    // And it applies while the cell is there.
    let c = sv06_edited(
        "lc-saved-block",
        to_load_cell,
        Some(&format!("format-version 1\n{block}")),
    )
    .unwrap();
    assert!((c.load_cells[0].sample_delay_s - 0.02).abs() < 1e-12);
}

/// The most a move can ask of a motor: an axis motor has its axis's limits, a
/// belt motor of a CoreXY turns sqrt(2) times faster than the toolhead moves
/// when both axes allow it, and twice an axis's limit when that is lower.
#[test]
fn the_limits_of_a_motor_are_those_of_the_moves_that_turn_it() {
    let mut c =
        PrinterConfig::load(root().join("configs/sim/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    c.kinematics.max_velocity = 200.0;
    c.kinematics.max_accel = 4000.0;
    for (a, v) in c.axes.iter_mut().zip([500.0, 500.0, 20.0]) {
        (a.max_velocity, a.max_accel) = (v, 10.0 * v);
    }
    let near = |got: (f64, f64), v: f64, a: f64| {
        assert!(
            (got.0 - v).abs() < 1e-9 && (got.1 - a).abs() < 1e-9,
            "{got:?}"
        );
    };
    let belt = [1.0, -1.0, 0.0];
    let root2 = std::f64::consts::SQRT_2;
    near(c.motor_limits(belt, None), 200.0 * root2, 4000.0 * root2);
    near(c.motor_limits(belt, Some(3000.0)), 200.0 * root2, 3000.0);
    near(c.motor_limits([0.0, 0.0, 1.0], None), 20.0, 200.0);
    c.axes[0].max_velocity = 60.0;
    c.axes[1].max_velocity = 60.0;
    near(c.motor_limits(belt, None), 120.0, 4000.0 * root2);
}

/// A device that is a process of the Linux host: a sensor on the host's own
/// SPI. Nothing is built for it, and its link says nothing but its name.
#[test]
fn a_device_on_the_linux_host_loads() {
    let c =
        PrinterConfig::load(root().join("configs/printers/sovol-sv06-ace.kdl"), &opts()).unwrap();
    let i = c.devices.iter().position(|d| d.name == "host").unwrap();
    let d = &c.devices[i];
    assert_eq!(
        (d.link.kind, &d.link.transport),
        (LinkClass::Process, &Transport::Process)
    );
    assert!(!d.has_image());
    assert!(c.devices.iter().filter(|d| d.has_image()).count() == 2);
    assert_eq!(c.accelerometers[0].device, i);
    let b = c.expected_build(i);
    assert_eq!((b.hash, b.derived, &b.error), (b.base, false, &None));

    let cfg =
        |link: &str| format!("{MIN}device \"host\" board=\"sovol-sv06-ace-host\" {{ {link}; }}\n");
    load("linux-ok", &[("p.kdl", &cfg("link \"process\""))]).unwrap();
    for key in [
        "path=\"/dev/spidev1.0\"",
        "id=\"bed\"",
        "interface=\"can0\"",
        "bitrate=500000",
    ] {
        let e = errors(
            "linux-key",
            &[("p.kdl", &cfg(&format!("link \"process\" {key}")))],
        );
        assert!(has(&e, "is a process of this host: it takes no"), "{key}");
    }
    let e = errors(
        "linux-baud",
        &[("p.kdl", &cfg("link \"process\" baud=115200"))],
    );
    assert!(has(&e, "a process link has no speed setting"));
    let e = errors(
        "linux-flash",
        &[(
            "p.kdl",
            &cfg("link \"process\"; bootloader \"none\"; flash-kib 128"),
        )],
    );
    assert!(has(&e, "no flash and no bootloader"));
    let e = errors(
        "linux-firmware",
        &[(
            "p.kdl",
            &cfg("link \"process\"; firmware { watchdog #false; }"),
        )],
    );
    assert!(has(&e, "it takes no `firmware`"));
    let twice: String = ["a", "b"]
        .iter()
        .map(|n| {
            format!(
                "device \"{n}\" board=\"sovol-sv06-ace-host\" {{ link \"process\"; }}\nspi-bus \"s{n}\" from=\"{n}:SPI1-BUS\"\naccelerometer \"acc-{n}\" from=\"{n}:BED-LIS2DW\" bus=\"s{n}\"\n"
            )
        })
        .collect();
    let e = errors("linux-twice", &[("p.kdl", &format!("{MIN}{twice}"))]);
    assert!(has(&e, "is the same sensor of this host"));
}

// ------------------------------------------------- saved calibration results

/// Every kind of control in the config under every kind a calibration
/// saves: the saved one is in force whole, with nothing of another kind;
/// of the same kind, what the calibration does not measure (`response`)
/// stays and a fan loss it did not measure is gone.
#[test]
fn a_saved_control_replaces_any_config_control() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-saved-control");
    let was = "control \"bang-bang\" { hysteresis 2; }";
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    assert!(fixture.contains(was));
    let configs = [
        "",
        "control \"bang-bang\" { hysteresis 3; lead 4; }",
        "control \"model\" { gain 500; time-constant 200; dead-time 2; fan-loss 0.4; fan \"part\"; response 33; ambient 30; }",
        "control \"pid\" { kp 0.2; ki 0.01; kd 0.5; }",
    ];
    let model = "control \"model\" { gain 607; time-constant 230; dead-time 1.7; fan-loss 0.00; ambient 22; }";
    let with_fan = "control \"model\" { gain 607; time-constant 230; dead-time 1.7; fan-loss 0.51; ambient 22; fan \"part\"; }";
    let falling = "control \"model\" { gain 607; time-constant 230; dead-time 1.7; fan-loss 0.51; power-fall 0.613; ambient 22; fan \"part\"; }";
    let pid = "control \"pid\" { kp 0.1673; ki 0.006861; kd 0.294; }";
    for (i, config) in configs.iter().enumerate() {
        for (saved, fan) in [
            (model, None),
            (with_fan, Some("part")),
            (falling, Some("part")),
            (pid, None),
        ] {
            let c = load(
                "saved-control",
                &[("p.kdl", &fixture.replacen(was, config, 1))],
            )
            .unwrap();
            let (control, edit) = c.with_saved_control("hotend", saved, fan).unwrap();
            assert!(!edit.path.exists(), "checked, not written");
            edit.write().unwrap();
            // What it says is what the next load gives.
            let c = PrinterConfig::load(dir.join("p.kdl"), &opts()).unwrap();
            let h = c.heaters.iter().find(|h| h.name == "hotend").unwrap();
            assert_eq!(h.control, control, "{config} under {saved}");
            assert!(c.warnings.iter().all(|w| !w.message.contains("depends-on")));
            match &h.control {
                ControlConfig::Pid { kp, ki, kd } => {
                    assert_eq!((*kp, *ki, *kd), (0.1673, 0.006861, 0.294));
                }
                ControlConfig::Model {
                    gain,
                    fan_loss,
                    power_fall,
                    response,
                    ambient,
                    fan: f,
                    ..
                } => {
                    assert_eq!((*gain, *ambient), (607.0, 22.0));
                    assert_eq!(*power_fall, if saved == falling { 0.613 } else { 0.0 });
                    assert_eq!(*fan_loss, if fan.is_some() { 0.51 } else { 0.0 });
                    assert_eq!(*response, if i == 2 { 33.0 } else { 11.5 });
                    // The config's own fan stays named, with no loss.
                    assert_eq!(f.as_deref(), if i == 2 { Some("part") } else { fan });
                }
                c => panic!("{c:?}"),
            }
            // A second result of the heater takes the first one's place.
            let (_, edit) = c.with_saved_control("hotend", pid, None).unwrap();
            assert_eq!(edit.text.matches("heater \"hotend\" {").count(), 1);
        }
    }
}

/// A result the config would refuse, or would not run, is not saved: out of
/// range, below the lowest `kp`, overridden by another block, a config that
/// does not load any more.
#[test]
fn a_control_that_would_not_be_in_force_is_refused() {
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let pid = "control \"pid\" { kp 0.1673; ki 0.006861; kd 0.294; }";
    let c = load("saved-refused", &[("p.kdl", &fixture)]).unwrap();
    let refused = |control: &str, fan: Option<&str>| {
        let e = c.with_saved_control("hotend", control, fan).unwrap_err();
        println!("{e}");
        e
    };
    let model = |gain: &str, dead: &str| {
        format!("control \"model\" {{ gain {gain}; time-constant 230; dead-time {dead}; }}")
    };
    assert!(refused(&model("0", "1.7"), None).contains("gain"));
    // The divergence window of so long a dead time.
    assert!(refused(&model("600", "500"), None).contains("model divergence window"));
    assert!(refused("control \"pid\" { kp 0.01; ki 0.001; kd 0.1; }", None).contains("max-power"));
    let lost = "control \"model\" { gain 600; time-constant 230; dead-time 1.7; fan \"nope\"; }";
    assert!(refused(lost, Some("nope")).contains("another `control`"));
    // A user's block after it in the saved data has the last word.
    std::fs::write(
        &c.saved_data,
        "format-version 1\nheater \"hotend\" { max-power 1; control \"bang-bang\"; }\n",
    )
    .unwrap();
    assert!(
        c.with_saved_control("hotend", pid, None).is_ok(),
        "ours is later"
    );
    std::fs::write(
        &c.saved_data,
        "format-version 1\nheater \"hotend\" { control \"pid\" { kp 1; ki 0.1; kd 1; }; }\nheater \"hotend\" { max-power 1; control \"bang-bang\"; }\n",
    )
    .unwrap();
    assert!(refused(pid, None).contains("overrides it"));
    std::fs::remove_file(&c.saved_data).unwrap();
    std::fs::write(&c.file, fixture.replace("kinematics", "kinematic")).unwrap();
    assert!(refused(pid, None).contains("would not load"));
}

/// The block of a model measured with a fan is skipped, not an error, once
/// that fan or the heater is gone from the config.
#[test]
fn a_saved_control_whose_fan_is_gone_is_skipped() {
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let c = load("saved-fan-gone", &[("p.kdl", &fixture)]).unwrap();
    let control = "control \"model\" { gain 607; time-constant 230; dead-time 1.7; fan \"part\"; }";
    let (_, edit) = c
        .with_saved_control("hotend", control, Some("part"))
        .unwrap();
    edit.write().unwrap();
    std::fs::write(&c.file, fixture.replace("\"part\"", "\"nozzle-fan\"")).unwrap();
    let c = PrinterConfig::load(&c.file, &opts()).unwrap();
    assert!(matches!(
        c.heaters
            .iter()
            .find(|h| h.name == "hotend")
            .unwrap()
            .control,
        ControlConfig::BangBang { .. }
    ));
    assert!(
        c.warnings.iter().any(|w| w.message.contains("part")),
        "{:?}",
        c.warnings
    );
}

/// A shaper replaces the config's whole and nothing else of the axis.
#[test]
fn a_saved_shaper_replaces_the_config_s() {
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let c = load("saved-shaper", &[("p.kdl", &fixture)]).unwrap();
    let max = c.axis(Axis::X).max;
    let line = "input-shaper \"zvd\" frequency=47.8 damping=0.08";
    let (s, edit) = c.with_saved_shaper(Axis::X, line).unwrap();
    edit.write().unwrap();
    let c = PrinterConfig::load(&c.file, &opts()).unwrap();
    assert_eq!(c.axis(Axis::X).input_shaper, Some(s));
    assert_eq!(
        (s.kind, s.frequency, s.damping),
        (ShaperKind::Zvd, 47.8, 0.08)
    );
    assert_eq!(c.axis(Axis::X).max, max);
    assert!(
        c.with_saved_shaper(Axis::X, "input-shaper \"zvd\" frequency=9000")
            .is_err()
    );
}

/// The saved data's values that replace others of the config are named
/// with both places, never quoted; what it repeats, adds, or leaves is
/// not. The value not used is not checked, so it cannot stop a load.
#[test]
fn a_config_value_the_saved_data_overrides_is_noted() {
    let fixture =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let was = "control \"bang-bang\" { hysteresis 2; }";
    let at = 1 + fixture[..fixture.find(was).unwrap()].matches('\n').count();
    // The notes with `control` in the config and `saved` in the saved data.
    let notes = |control: &str, saved: &str| {
        let c = load(
            "overridden",
            &[
                ("p.kdl", &fixture.replacen(was, control, 1)),
                ("p.saved-data.kdl", &format!("format-version 1\n{saved}\n")),
            ],
        )
        .unwrap();
        assert!(!c.warnings.iter().any(|w| w.message.contains("overridden")));
        c.overridden
    };
    let heater = |control: &str| {
        format!("heater \"hotend\" {{\n    depends-on heater \"hotend\"\n    {control}\n}}")
    };
    let model = "control \"model\" { gain 607; time-constant 230; dead-time 1.7; }";
    let pid = "control \"pid\" { kp 0.5; ki 0.01; kd 1; }";

    // Another kind; the same kind; the same kind, out of range.
    for own in [
        was,
        "control \"model\" { gain 500; time-constant 230; dead-time 1.7; response 33; }",
        "control \"model\" { gain 99999; time-constant 230; dead-time 1.7; }",
    ] {
        let n = notes(own, &heater(model));
        assert_eq!(n.len(), 1, "{own}: {n:?}");
        assert!(
            n[0].contains(&format!("p.kdl:{at}: `control` of heater \"hotend\""))
                && n[0].contains("(p.saved-data.kdl:4)"),
            "{n:?}"
        );
        assert!(!n[0].contains("gain") && !n[0].contains("607"), "{n:?}");
    }
    assert_eq!(notes(pid, &heater(model)).len(), 1);
    // The same values (`1` is `1.0`), with a child of the config's own the
    // saved data does not write; only an addition; nothing in the config.
    let same = "control \"model\" { gain 607.0; time-constant 230; dead-time 1.7; response 33; }";
    let none: [String; 0] = [];
    assert_eq!(notes(same, &heater(model)), none);
    assert_eq!(
        notes(model, &heater("control \"model\" { response 33; }")),
        none
    );
    assert_eq!(notes("", &heater(model)), none);
    assert_eq!(
        notes(was, "axis \"x\" { input-shaper \"mzv\" frequency=40; }"),
        none
    );
    assert_eq!(
        notes(
            model,
            &heater(
                "remove control; control \"model\" { gain 607; time-constant 230; dead-time 1.7; }"
            )
        ),
        none
    );
    // A part taken out of a value is an override of it.
    let part = heater("control \"model\" { remove response; }");
    assert_eq!(notes(same, &part).len(), 1);
    // A block `depends-on` skips overrides nothing.
    let skipped = heater(model).replace("depends-on heater \"hotend\"", "depends-on heater \"x\"");
    assert_eq!(notes(was, &skipped), none);

    // Not only calibrations: any value, here a property and a child.
    let n = notes(
        was,
        "heater \"hotend\" sensor=\"main:TH0\" output=\"main:HB\"\nheater \"bed\" output=\"main:HE0\" { max-target 90; }",
    );
    assert_eq!(n.len(), 3, "{n:?}");
    assert!(n[0].contains("`output=` of heater \"hotend\""), "{n:?}");
    assert!(n[1].contains("`output=` of heater \"bed\""), "{n:?}");
    assert!(n[2].contains("`max-target` of heater \"bed\""), "{n:?}");
}

/// A control of another kind has nothing of the earlier one to remove: a
/// `remove` of its child is an error, `remove control` before it is not.
#[test]
fn a_control_of_another_kind_has_no_old_child_to_remove() {
    let base =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let with = |name: &str, body: &str| {
        let top =
            format!("format-version 1\ninclude \"base.kdl\"\nheater \"hotend\" {{\n{body}\n}}\n");
        load(name, &[("top.kdl", &top), ("base.kdl", &base)])
    };
    let model = "gain 500; time-constant 200; dead-time 2; }";
    let e = with(
        "kind-remove-child",
        &format!("control \"model\" {{ remove hysteresis; {model}"),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("cannot remove hysteresis"), "{e}");
    let c = with(
        "kind-remove-control",
        &format!("remove control; control \"model\" {{ {model}"),
    )
    .unwrap();
    assert!(matches!(c.heaters[0].control, ControlConfig::Model { .. }));
}
