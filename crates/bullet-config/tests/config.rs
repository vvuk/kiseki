// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer config loader: the example printers, includes, and error cases.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("boards")],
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
    PrinterConfig::load(dir.join(files[0].0), &opts())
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
}
stepper "x" motor="main:X" {
    rotation-distance 40
    run-current 0.5
    endstop "main:X-STOP" trigger="high"
}
stepper "y" motor="main:Y" {
    rotation-distance 40
    run-current 0.5
    endstop "main:Y-STOP" trigger="high"
}
stepper "z" motor="main:Z" {
    rotation-distance 8
    run-current 0.5
    endstop "main:Z-STOP" trigger="high"
}
axis "x" {
    position-min 0
    position-max 200
    homing { direction "min"; speed 20; }
}
axis "y" {
    position-min 0
    position-max 200
    homing { direction "min"; speed 20; }
}
axis "z" {
    position-min 0
    position-max 200
    homing { direction "min"; speed 5; }
}
"#;

#[test]
fn example_printers_load() {
    let c = PrinterConfig::load(root().join("printers/ender3-skr-mini.kdl"), &opts()).unwrap();
    println!("{}", c.summary());
    assert_eq!(c.kinematics.kind, KinematicsKind::Cartesian);
    assert_eq!(c.steppers.len(), 3);
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    let x = &c.steppers[0];
    assert_eq!((x.motor.index, x.steps_per_mm()), (0, 80.0));
    assert_eq!(x.driver.as_ref().unwrap().sense_ohm, 0.11);
    assert_eq!(x.driver.as_ref().unwrap().address, 0);
    assert_eq!(c.steppers[1].driver.as_ref().unwrap().address, 2);
    let z = &c.steppers[2];
    assert_eq!(
        (z.motor.index, z.invert, z.steps_per_mm()),
        (2, true, 400.0)
    );
    assert_eq!(z.endstop.as_ref().unwrap().index, 2);
    let h = c.axis(Axis::Z).homing.clone().unwrap();
    assert_eq!(
        (h.position, h.speed, h.second_speed, h.retract),
        (0.0, 5.0, 1.0, 2.0)
    );
    assert_eq!(
        c.devices[0].link.transport,
        Transport::Serial {
            path: "/dev/serial/by-id/usb-Bullet_Bullet_device_000000000000000000000000-if00".into()
        }
    );

    let c = PrinterConfig::load(root().join("printers/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    println!("{}", c.summary());
    assert_eq!(c.kinematics.kind, KinematicsKind::CoreXy);
    assert_eq!(c.devices.len(), 2);
    assert_eq!(c.devices[1].link.kind, LinkClass::Can);
    assert_eq!(
        c.devices[1].link.transport,
        Transport::Can {
            interface: "can0".into(),
            node_id: 1
        }
    );
    let zs: Vec<&StepperConfig> = c.steppers.iter().filter(|s| s.axis == Axis::Z).collect();
    assert_eq!(zs.len(), 4);
    let e = zs[0].endstop.as_ref().unwrap();
    assert_eq!(
        (e.device, e.index, e.active_high, e.min_duration_us),
        (1, 0, false, 100.0)
    );
    assert_eq!(
        c.axis(Axis::Z).homing.as_ref().unwrap().xy,
        Some((150.0, 150.0))
    );
    assert_eq!(c.axis(Axis::X).homing.as_ref().unwrap().position, 300.0);
    // Two driver buses on the simulated board: addresses repeat per bus.
    assert_eq!(c.steppers[4].driver.as_ref().unwrap().address, 0);
}

#[test]
fn include_replace_remove() {
    let base = MIN.replace(
        "stepper \"z\" motor=\"main:Z\" {",
        "stepper \"z1\" motor=\"main:E\" {\n    rotation-distance 8\n    run-current 0.5\n}\nstepper \"z\" motor=\"main:Z\" {",
    );
    let top = r#"format-version 1
include "base.kdl"
remove "stepper" "z1"
// Replaces the base's stepper "x" whole: no endstop line means no endstop,
// so the homing of axis x must go too.
stepper "x" motor="main:X" {
    rotation-distance 32
    run-current 0.7
    endstop "main:X-STOP" trigger="low"
}
kinematics "cartesian" {
    max-velocity 100
    max-accel 1000
}
"#;
    let c = load("include", &[("top.kdl", top), ("base.kdl", &base)]).unwrap();
    assert_eq!(c.steppers.len(), 3);
    assert!(c.steppers.iter().all(|s| s.name != "z1"));
    let x = &c.steppers[0];
    assert_eq!((x.name.as_str(), x.rotation_distance), ("x", 32.0));
    assert!(!x.endstop.as_ref().unwrap().active_high);
    assert_eq!(c.kinematics.max_velocity, 100.0);
    // The axes keep the base's velocity default? No: defaults are taken at
    // build time from the resolved kinematics node.
    assert_eq!(c.axis(Axis::X).max_velocity, 100.0);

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
    assert!(has(
        &e,
        "cannot remove stepper \"q\": the included files has no such node"
    ));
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
    assert!(has(&e, "`remove` needs an included file"));
}

#[test]
fn errors_have_locations_and_suggestions() {
    // Misspelt property, child and top-level node.
    let src = MIN
        .replace(
            "rotation-distance 40\n    run-current 0.5\n    endstop \"main:X-STOP\"",
            "rotation-distanse 40\n    run-current 0.5\n    endstop \"main:X-STOP\"",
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

    // Endstop: header pin, unknown input, fitted DIAG jumper.
    let e = errors(
        "endstops",
        &[(
            "p.kdl",
            &MIN.replace("main:X-STOP", "main:EXP1.3")
                .replace("main:Y-STOP", "main:Y-STPO")
                .replace("jumper \"Z-DIAG\" off", "jumper \"Z-DIAG\" on"),
        )],
    );
    assert!(has(
        &e,
        "is a header pin; trigger inputs must be board `input` resources"
    ));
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
    assert!(has(&e, "stepper `x` needs `run-current`"));
    assert!(has(&e, "run-current 0.9 A is above its max-current 0.8 A"));

    // Same motor twice, bad stepper name, extruder, unsupported node.
    let src = MIN.replace("motor=\"main:Y\"", "motor=\"main:X\"")
        + "stepper \"left\" motor=\"main:E\" { rotation-distance 8; }\nstepper \"e\" motor=\"main:E\" { rotation-distance 8; }\n";
    let e = errors("misc", &[("p.kdl", &src)]);
    assert!(has(&e, "already used by stepper `x`"));
    assert!(has(&e, "stepper `left`: not an axis stepper name"));
    assert!(has(&e, "extruders are not supported yet"));
    let e = errors(
        "heater",
        &[("p.kdl", &format!("{MIN}heater \"hotend\" {{}}\n"))],
    );
    assert!(has(&e, "`heater` is not supported yet"));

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
    let e = errors("ranges", &[("p.kdl", &MIN.replace("rotation-distance 40", "rotation-distance 1e-300").replace("position-max 200\n    homing { direction \"min\"; speed 20; }\n}\naxis \"y\"", "position-max 1e300\n    homing { direction \"min\"; speed 20; }\n}\naxis \"y\""))]);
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
    let c = PrinterConfig::load(root().join("printers/corexy-4z-ebb36.kdl"), &opts()).unwrap();
    assert!(c.devices[0].board.info.simulated);
    assert!(!c.devices[1].board.info.simulated);
    let sum = c.summary();
    assert!(sum.contains("link can (CAN can0 node 1)"), "{sum}");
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
        "printers/ender3-skr-mini.kdl",
        "printers/corexy-4z-ebb36.kdl",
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
            o.board_dirs.push(root().join("printers/boards"));
            let _ = PrinterConfig::load(&f, &o);
        }
    }
}
