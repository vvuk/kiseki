// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `device { firmware { } }` node, the link's `previous-id=`, and the
//! firmware view (`PrinterConfig::load_firmware`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        // Temporary configs name boards by bare id: found via `--board-dir`.
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    }
}

fn write(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fwcfg-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (n, t) in files {
        std::fs::write(dir.join(n), t).unwrap();
    }
    dir.join(files[0].0)
}

/// A one-device config (device children are `body`), nothing else: only the
/// firmware view can load it.
fn view(test: &str, body: &str) -> Result<FirmwareView, Error> {
    let text = format!(
        "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {{\n{body}\n}}\n"
    );
    PrinterConfig::load_firmware(write(test, &[("p.kdl", &text)]), &opts())
}

fn view_err(test: &str, body: &str) -> String {
    let e = view(test, body).expect_err("expected an error");
    println!("{e}");
    e.to_string()
}

#[test]
fn firmware_node_keys() {
    let v = view(
        "keys",
        r#"    link "usb" id="abc-1" previous-id="old-1"
    firmware {
        watchdog #false
        tick-in-ram #true
        step-output "precise-ring"
        status-pin "PB9"
        spare-pins "IO.1" "EXP1.3"
        unused-motors "MOTOR7"
        hardware-pwm #false
        log #true
    }"#,
    )
    .unwrap();
    let d = &v.devices[0];
    let f = &d.firmware;
    assert!(!f.watchdog.as_ref().unwrap().value);
    assert!(f.tick_in_ram.as_ref().unwrap().value);
    assert_eq!(f.step_output.as_ref().unwrap().value, "precise-ring");
    assert_eq!(f.status_pin.as_ref().unwrap().value, "PB9");
    assert_eq!(f.spare_pins.as_ref().unwrap().value, ["IO.1", "EXP1.3"]);
    assert_eq!(f.unused_motors.as_ref().unwrap().value, ["MOTOR7"]);
    assert!(!f.hardware_pwm.as_ref().unwrap().value);
    assert!(f.log.as_ref().unwrap().value);
    assert_eq!(f.watchdog.as_ref().unwrap().origin.line, 5);
    assert_eq!(d.link.device_id.as_deref(), Some("abc-1"));
    assert_eq!(d.link.previous_id.as_deref(), Some("old-1"));
}

#[test]
fn a_device_without_a_firmware_node_has_defaults() {
    let v = view("none", r#"    link "usb" id="abc-1""#).unwrap();
    assert!(v.devices[0].firmware.is_empty());
    assert!(v.devices[0].firmware.origin.is_none());
    assert!(v.devices[0].link.previous_id.is_none());
    assert!(v.eddy_probe.is_none() && v.neopixels.is_empty());
}

#[test]
fn firmware_node_errors_have_hints() {
    let e = view_err(
        "unknown",
        "    link \"usb\" id=\"a\"\n    firmware {\n        watchdg #true\n    }",
    );
    assert!(
        e.contains("unknown node `watchdg`") && e.contains("did you mean `watchdog`"),
        "{e}"
    );
    assert!(e.contains(":5:"), "line of the child: {e}");
    let e = view_err(
        "word",
        "    link \"usb\" id=\"a\"\n    firmware {\n        step-output \"fast\"\n    }",
    );
    assert!(
        e.contains("expected burst or precise-dma or precise-ring or precise-pio"),
        "{e}"
    );
    // The removed `precise-interrupt` (user decision 2026-12-20): its own
    // refusal, pointing to precise-ring.
    let e = view_err(
        "removed",
        "    link \"usb\" id=\"a\"\n    firmware {\n        step-output \"precise-interrupt\"\n    }",
    );
    assert!(
        e.contains("`step-output \"precise-interrupt\"` is removed")
            && e.contains("use `step-output \"precise-ring\"` (STM32) or `\"burst\"`"),
        "{e}"
    );
    assert!(!e.contains("expected burst"), "{e}");
    let e = view_err(
        "word2",
        "    link \"usb\" id=\"a\"\n    firmware {\n        hardware-pwm \"board\"\n    }",
    );
    assert!(e.contains("#true or #false"), "{e}");
    // The old name (renamed by user decision 2026-12-04) is refused with
    // the new one in the hint.
    let e = view_err(
        "old",
        "    link \"usb\" id=\"a\"\n    firmware {\n        fan-pwm \"software\"\n    }",
    );
    assert!(
        e.contains("unknown node `fan-pwm`") && e.contains("renamed `hardware-pwm`"),
        "{e}"
    );
    let e = view_err(
        "log",
        "    link \"usb\" id=\"a\"\n    firmware {\n        log \"info\"\n    }",
    );
    assert!(e.contains("#true or #false"), "{e}");
    let e = view_err(
        "bool",
        "    link \"usb\" id=\"a\"\n    firmware {\n        watchdog \"yes\"\n    }",
    );
    assert!(e.contains("#true or #false"), "{e}");
    let e = view_err(
        "empty",
        "    link \"usb\" id=\"a\"\n    firmware {\n        spare-pins\n    }",
    );
    assert!(e.contains("needs at least one name"), "{e}");
    let e = view_err(
        "dup",
        "    link \"usb\" id=\"a\"\n    firmware {\n        unused-motors \"M\" \"M\"\n    }",
    );
    assert!(e.contains("listed twice"), "{e}");
    let e = view_err(
        "prop",
        "    link \"usb\" id=\"a\"\n    firmware foo=1 {\n    }",
    );
    assert!(e.contains("foo"), "{e}");
}

#[test]
fn previous_id_rules() {
    let e = view_err(
        "noid",
        "    link \"usb\" path=\"/dev/ttyACM0\" previous-id=\"old\"",
    );
    assert!(e.contains("`previous-id=` without `id=`"), "{e}");
    let e = view_err("same", "    link \"usb\" id=\"a\" previous-id=\"a\"");
    assert!(e.contains("is the same as `id=`"), "{e}");
    let e = view_err("bad", "    link \"usb\" id=\"a\" previous-id=\"Not Valid\"");
    assert!(e.contains("previous-id"), "{e}");
    // a simulated link may have one (the simulator tests use it)
    view(
        "sim",
        "    link \"usb\" sim=#true id=\"a\" previous-id=\"old\"",
    )
    .unwrap();
    // another device's current id
    let text = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="a" previous-id="b"
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="b"
}
"#;
    let e = PrinterConfig::load_firmware(write("other", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("the current id of device `tool`"), "{e}");
    // two devices with one previous id
    let text = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="a" previous-id="old"
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="b" previous-id="old"
}
"#;
    let e = PrinterConfig::load_firmware(write("dupprev", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("already the previous id of device `main`"),
        "{e}"
    );
    assert!(e.contains("p.kdl:6"), "{e}");
    let e = PrinterConfig::load(write("dupprev-full", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("already the previous id of device `main`"),
        "{e}"
    );
}

/// A typo in a node name the firmware view skips (or in an `eddy-probe`
/// child it does not read) is still found, with file:line; the values stay
/// unread.
#[test]
fn typos_in_skipped_names_are_refused() {
    let head = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"a\"\n}\n";
    for (name, tail, needle, line) in [
        (
            "eddyprob",
            "eddy-prob \"e\" sensor=\"main:I2C1-BUS\"\n",
            "unknown node `eddy-prob`",
            "p.kdl:5",
        ),
        (
            "neopixle",
            "neopixle \"s\" output=\"main:EXP1.1\"\n",
            "unknown node `neopixle`",
            "p.kdl:5",
        ),
        (
            "khtz",
            "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"e\" bus=\"b\" {\n    drive-current \"PLACEHOLDER\"\n    i2c-khtz 100\n}\n",
            "i2c-khtz",
            "p.kdl:8",
        ),
    ] {
        let text = format!("{head}{tail}");
        let e = PrinterConfig::load_firmware(write(name, &[("p.kdl", &text)]), &opts())
            .unwrap_err()
            .to_string();
        println!("{e}");
        assert!(e.contains(needle), "{e}");
        assert!(e.contains(line), "{e}");
    }
    // a known skipped node with a placeholder value is still fine
    let text = format!("{head}heater \"h\" output=\"main:X\" max-power=\"PLACEHOLDER\"\n");
    PrinterConfig::load_firmware(write("known", &[("p.kdl", &text)]), &opts()).unwrap();
    // a stepper is read for its motor and driver only (the SPI bus check):
    // a placeholder in another child is not read
    let text = format!(
        "{head}stepper \"x\" motor=\"main:X\" {{\n    rotation-distance \"PLACEHOLDER\"\n    run-current \"PLACEHOLDER\"\n}}\n"
    );
    PrinterConfig::load_firmware(write("known-stepper", &[("p.kdl", &text)]), &opts()).unwrap();
}

#[test]
fn the_firmware_view_ignores_what_a_build_does_not_read() {
    // A copy of the real Ender 3 with a PLACEHOLDER in the offset: the
    // full load refuses it, the firmware view does not.
    let p = root().join("configs/printers/ender3-skr-mini-eddy.kdl");
    let text = std::fs::read_to_string(&p).unwrap();
    let blank = text.replace(
        "offset x=-40 y=-10",
        "offset x=\"PLACEHOLDER\" y=\"PLACEHOLDER\"",
    );
    assert_ne!(blank, text, "the offset line is not found");
    let p = write("firmware-view-blank", &[("p.kdl", &blank)]);
    let full = PrinterConfig::load(&p, &opts()).unwrap_err().to_string();
    assert!(full.contains("PLACEHOLDER"), "{full}");
    let v = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    assert_eq!(v.devices.len(), 2);
    let probe = v.eddy_probe.unwrap();
    assert_eq!(probe.device, 1);
    assert!(v.neopixels.is_empty());
}

#[test]
fn the_example_printers_load_as_firmware_views() {
    let ender = PrinterConfig::load_firmware(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        &opts(),
    )
    .unwrap();
    let p = ender.eddy_probe.unwrap();
    assert_eq!(p.device, 0);
    assert_eq!(p.pin_refs, Some(("EXP1.4".into(), "EXP1.5".into())));
    assert_eq!(ender.neopixels.len(), 1);
    assert_eq!(ender.neopixels[0].device, 0);
    let trident = PrinterConfig::load_firmware(
        root().join("configs/printers/trident-manta-ebb36.kdl"),
        &opts(),
    )
    .unwrap();
    assert_eq!(trident.devices.len(), 2);
    assert!(trident.eddy_probe.is_none());
}

#[test]
fn the_view_shares_the_full_loads_errors() {
    // a device on an unknown board, an eddy probe's bus naming no device
    let text = r#"format-version 1
device "main" board="no-such-board" {
    link "usb" id="a"
}
"#;
    let e = PrinterConfig::load_firmware(write("noboard", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("board `no-such-board` not found"), "{e}");
    let text = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="a"
}
i2c-bus "b" scl="mian:EXP1.4" sda="main:EXP1.5"
eddy-probe "e" bus="b"
"#;
    let e = PrinterConfig::load_firmware(write("nodev", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("no device named `mian`") && e.contains("did you mean `main`"),
        "{e}"
    );
    // a typo in a skipped node is not this view's business; the full load finds it
    let text = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="a"
}
heater "x" output="main:X" max-powr="PLACEHOLDER"
"#;
    PrinterConfig::load_firmware(write("skipped", &[("p.kdl", text)]), &opts()).unwrap();
}

#[test]
fn includes_layer_in_the_view() {
    let base = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"base-id\"\n}\nstepper \"s\" motor=\"main:X\"\n";
    let top = "format-version 1\ninclude \"base.kdl\"\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"top-id\"\n    firmware {\n        watchdog #false\n    }\n}\nremove \"stepper\" \"s\"\n";
    // `remove` of a node the view skips frees its name as in the full load
    let v = PrinterConfig::load_firmware(
        write("inc", &[("top.kdl", top), ("base.kdl", base)]),
        &opts(),
    );
    let v = v.unwrap();
    assert_eq!(v.devices[0].link.device_id.as_deref(), Some("top-id"));
    assert!(v.devices[0].firmware.watchdog.is_some());
}

#[test]
fn a_remove_of_a_skipped_node_that_is_not_there_is_refused_as_in_the_full_load() {
    let base = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"base-id\"\n}\n";
    let top = "format-version 1\ninclude \"base.kdl\"\nremove \"stepper\" \"nothing-here\"\n";
    let e = PrinterConfig::load_firmware(
        write("rm-missing", &[("top.kdl", top), ("base.kdl", base)]),
        &opts(),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("nothing-here"), "{e}");
}

#[test]
fn the_full_load_reads_the_node_and_the_property_too() {
    let text = std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-eddy.kdl"))
        .unwrap()
        .replace(
            "link \"usb\" id=\"jv4d97r6md1r\"",
            "link \"usb\" id=\"jv4d97r6md1r\" previous-id=\"older-id\"\n    firmware {\n        watchdog #true\n        spare-pins \"EXP1.3\"\n    }",
        );
    let cfg = PrinterConfig::load(write("full", &[("p.kdl", &text)]), &opts()).unwrap();
    let d = &cfg.devices[0];
    assert_eq!(d.link.previous_id.as_deref(), Some("older-id"));
    assert_eq!(d.firmware.spare_pins.as_ref().unwrap().value, ["EXP1.3"]);
    assert!(d.firmware.watchdog.as_ref().unwrap().value);
    // the same nodes through the firmware view
    let v = PrinterConfig::load_firmware(write("full2", &[("p.kdl", &text)]), &opts()).unwrap();
    let f = &v.devices[0].firmware;
    assert_eq!(f.watchdog.as_ref().map(|s| s.value), Some(true));
    assert_eq!(
        f.spare_pins.as_ref().map(|s| s.value.clone()),
        d.firmware.spare_pins.as_ref().map(|s| s.value.clone())
    );
    // a typo in the full load is caught there
    let bad = text.replace("spare-pins", "spare-pin");
    let e = PrinterConfig::load(write("full3", &[("p.kdl", &bad)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("did you mean `spare-pins`"), "{e}");
}

#[test]
fn the_firmware_view_refuses_a_name_clash_with_a_node_it_skips() {
    // `fan "main"` is not read by a firmware build, but its name is in the
    // one namespace: the same refusal as the full load.
    let text = r#"format-version 1
device "main" board="btt-skr-mini-e3-v3.0" {
    link "usb" id="a"
}
fan "main" { pin "main:FAN0"; }
"#;
    let e = PrinterConfig::load_firmware(write("skipclash", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("main"), "{e}");
    assert!(e.contains("p.kdl:5") || e.contains("p.kdl:2"), "{e}");
    // a skipped node of another name is still skipped unread
    let ok = text.replace(
        "fan \"main\" { pin \"main:FAN0\"; }",
        "fan \"f\" { bogus 1 }",
    );
    PrinterConfig::load_firmware(write("skipok", &[("p.kdl", &ok)]), &opts()).unwrap();
}

/// `log`: always derived (the build hash says whether the image logs);
/// the default follows the resolved flash size (off at 128 KiB or less,
/// user decision 2026-12-05), and `firmware { log }` overrides it. The
/// three images have three hashes where they differ.
#[test]
fn log_is_derived_by_flash_size_and_overridden_by_the_firmware_node() {
    use kiseki_board::build_options::OptionKey;
    let log_of = |test: &str, body: &str| {
        let v = view(test, body).unwrap();
        let d = kiseki_config::firmware_options::derive(&v, 0).unwrap();
        let (_, val, from) = d
            .options
            .iter()
            .find(|(k, _, _)| *k == OptionKey::Log)
            .cloned()
            .unwrap();
        (
            val,
            from,
            kiseki_config::firmware_options::expected_build(&v, 0).hash,
        )
    };
    let (on, from, h_on) = log_of("log-default", r#"    link "usb" id="a""#);
    assert_eq!(on, "on");
    assert!(
        from.contains("default for a 504 KiB writable window"),
        "{from}"
    );
    let (off, from, h_small) = log_of("log-small", "    link \"usb\" id=\"a\"\n    flash-kib 128");
    assert_eq!(off, "off");
    assert!(from.contains("120 KiB writable window"), "{from}");
    let (on, from, h_small_on) = log_of(
        "log-small-on",
        "    link \"usb\" id=\"a\"\n    flash-kib 128\n    firmware {\n        log #true\n    }",
    );
    assert_eq!(on, "on");
    assert!(from.contains("log of the firmware node"), "{from}");
    assert_ne!(h_small, h_small_on);
    let (off, _, h_off) = log_of(
        "log-off",
        "    link \"usb\" id=\"a\"\n    firmware {\n        log #false\n    }",
    );
    assert_eq!(off, "off");
    assert_ne!(h_on, h_off);
}

/// `accelerometer`: it names its declared `spi-bus`, which is the device's
/// `spi-bus` option, and gives the `accelerometer` option (the board
/// resource: the image has the task); the bus alone gives no
/// `accelerometer` option; no other device gets either; a device without a declared bus
/// keeps the hash it had (no `off`). The full load's firmware view derives
/// the same.
#[test]
fn the_accelerometer_is_built_into_its_device_only() {
    use kiseki_board::build_options::OptionKey;
    use kiseki_config::firmware_options::{derive, expected_build};
    let two = |accel: &str| {
        format!(
            "format-version 1\n\
             device \"main\" board=\"btt-skr-mini-e3-v3.0\" {{\n    link \"usb\" id=\"m\"\n}}\n\
             device \"tool\" board=\"btt-ebb36-v1.2\" {{\n    link \"can\" interface=\"can0\" id=\"t\"\n}}\n{accel}"
        )
    };
    let with = PrinterConfig::load_firmware(
        write(
            "accel-with",
            &[(
                "p.kdl",
                &two("spi-bus \"accel\" from=\"tool:SPI2-BUS\"\naccelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"\n"),
            )],
        ),
        &opts(),
    )
    .unwrap();
    let without =
        PrinterConfig::load_firmware(write("accel-without", &[("p.kdl", &two(""))]), &opts())
            .unwrap();
    assert_eq!(with.accelerometers.len(), 1);
    assert_eq!(with.accelerometers[0].device, 1);
    let opt = |v: &FirmwareView, i: usize| {
        derive(v, i)
            .unwrap()
            .options
            .into_iter()
            .find(|(k, _, _)| *k == OptionKey::SpiBus)
    };
    let (_, val, from) = opt(&with, 1).unwrap();
    assert_eq!(val, "SPI2-BUS");
    assert!(
        from.starts_with("spi-bus \"accel\" (") && from.ends_with("p.kdl:8)"),
        "{from}"
    );
    assert!(opt(&with, 0).is_none());
    assert!(opt(&without, 1).is_none());
    // The main board's image is unchanged; the tool's is another image.
    assert_eq!(
        expected_build(&with, 0).hash,
        expected_build(&without, 0).hash
    );
    assert_ne!(
        expected_build(&with, 1).hash,
        expected_build(&without, 1).hash
    );
    assert!(
        expected_build(&with, 1)
            .options
            .contains("spi-bus \"SPI2-BUS\""),
        "{}",
        expected_build(&with, 1).options
    );
    // The resource alone, no bus detail; and none from the bus alone.
    let accel = |v: &FirmwareView| {
        derive(v, 1)
            .unwrap()
            .options
            .into_iter()
            .find(|(k, _, _)| *k == OptionKey::Accelerometer)
            .map(|(_, val, _)| val)
    };
    assert_eq!(accel(&with).as_deref(), Some("ADXL345"));
    assert_eq!(accel(&without), None);
    let bus_only = PrinterConfig::load_firmware(
        write(
            "accel-bus-only",
            &[("p.kdl", &two("spi-bus \"accel\" from=\"tool:SPI2-BUS\"\n"))],
        ),
        &opts(),
    )
    .unwrap();
    assert_eq!(opt(&bus_only, 1).unwrap().1, "SPI2-BUS");
    assert_eq!(accel(&bus_only), None);
    assert_ne!(
        expected_build(&bus_only, 1).hash,
        expected_build(&with, 1).hash
    );
    // The simulator example: full load and firmware view agree.
    let p = root().join("configs/sim/corexy-accel-ebb36.kdl");
    let full = PrinterConfig::load(&p, &opts()).unwrap();
    let view = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    let t = view.devices.iter().position(|d| d.name == "tool").unwrap();
    assert_eq!(derive(&full.firmware_view(), t), derive(&view, t));
    assert_eq!(opt(&view, t).unwrap().1, "SPI2-BUS");
}

/// An accelerometer on a chip family whose firmware cannot read one yet
/// (STM32H7, RP2040) is refused with the reason, not built into an image
/// that would claim it.
#[test]
fn an_accelerometer_on_an_h723_or_rp2040_device_is_refused() {
    let boards = root().join("configs/boards");
    let board = |id: &str, extra: &str| {
        let t = std::fs::read_to_string(boards.join(format!("{id}.board.kdl"))).unwrap();
        format!("{t}\n{extra}\n")
    };
    for (id, extra, link, chip) in [
        (
            "btt-manta-m8p-v2.0",
            "accelerometer \"A\" kind=\"adxl345\" spi-bus=\"SPI3-BUS\" cs=\"PA15\"",
            "link \"usb\" id=\"m\"",
            "STM32H7",
        ),
        (
            "btt-eddy-usb",
            "spi-bus \"S\" peripheral=\"SPI0\" sck=\"GPIO2\" miso=\"GPIO4\" mosi=\"GPIO3\"\naccelerometer \"A\" kind=\"adxl345\" spi-bus=\"S\" cs=\"GPIO5\"",
            "link \"usb\" id=\"m\"",
            "RP2040",
        ),
    ] {
        let bus = if id == "btt-eddy-usb" {
            "S"
        } else {
            "SPI3-BUS"
        };
        let text = format!(
            "format-version 1\ndevice \"main\" board=\"accel-{id}\" {{\n    {link}\n}}\nspi-bus \"accel\" from=\"main:{bus}\"\naccelerometer \"a\" from=\"main:A\" bus=\"accel\"\n"
        );
        // The Octopus H723 file extends the Octopus V1.1 file: copied too.
        let base = std::fs::read_to_string(boards.join("btt-octopus-v1.1.board.kdl")).unwrap();
        let p = write(
            &format!("accel-{id}"),
            &[
                ("p.kdl", &text),
                (&format!("accel-{id}.board.kdl"), &board(id, extra)),
                ("btt-octopus-v1.1.board.kdl", &base),
            ],
        );
        let v = PrinterConfig::load_firmware(&p, &opts()).unwrap();
        let e = kiseki_config::firmware_options::derive(&v, 0).unwrap_err();
        assert!(
            e.contains(&format!("is on an {chip} device"))
                && e.contains("STM32G0 and STM32F103 firmware only")
                && e.contains("accelerometer \"a\""),
            "{e}"
        );
        let b = kiseki_config::firmware_options::expected_build(&v, 0);
        assert!(!b.derived);
        assert!(b.error.is_some());
    }
}

// ------------------------------------------------------------------ driver table (socket-modules)

/// The derived `(option, value)` pairs of device `i` of a view.
fn option_of(
    v: &FirmwareView,
    i: usize,
    k: kiseki_board::build_options::OptionKey,
) -> Option<String> {
    kiseki_config::firmware_options::derive(v, i)
        .unwrap()
        .options
        .into_iter()
        .find(|(o, _, _)| *o == k)
        .map(|(_, v, _)| v)
}

/// A Manta M8P config with the given top-level nodes after the device.
fn manta(test: &str, rest: &str) -> Result<FirmwareView, Error> {
    let text = format!(
        "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {{\n    link \"usb\" id=\"m\"\n}}\n{rest}\n"
    );
    PrinterConfig::load_firmware(write(test, &[("p.kdl", &text)]), &opts())
}

/// The Trident's Manta: five TMC2209 modules in board motor order, the
/// three sockets no stepper uses left unused; the EBB36 (soldered driver
/// on its UART bus, its one motor used) gets neither. The full load's view
/// derives the same.
#[test]
fn socket_modules_and_unused_motors_of_the_trident() {
    use kiseki_board::build_options::OptionKey::{SocketModules, UnusedMotors};
    let file = root().join("configs/printers/trident-manta-ebb36.kdl");
    let v = PrinterConfig::load_firmware(&file, &LoadOptions::default()).unwrap();
    assert_eq!(
        option_of(&v, 0, SocketModules).as_deref(),
        Some("M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209")
    );
    assert_eq!(option_of(&v, 0, UnusedMotors).as_deref(), Some("M6,M7,M8"));
    assert_eq!(option_of(&v, 1, SocketModules), None);
    assert_eq!(option_of(&v, 1, UnusedMotors), None);
    let full = PrinterConfig::load(&file, &LoadOptions::default()).unwrap();
    let fv = full.firmware_view();
    for i in 0..2 {
        assert_eq!(
            kiseki_config::firmware_options::derive(&v, i)
                .unwrap()
                .options,
            kiseki_config::firmware_options::derive(&fv, i)
                .unwrap()
                .options
        );
        assert_eq!(
            full.expected_build(i).hash,
            kiseki_config::firmware_options::expected_build(&v, i).hash
        );
    }
    let d = kiseki_config::firmware_options::derive(&v, 0).unwrap();
    let from = &d.options.iter().find(|o| o.0 == SocketModules).unwrap().2;
    assert!(
        from.contains("M1: ") && from.contains("trident-manta-ebb36.kdl:"),
        "{from}"
    );
    let from = &d.options.iter().find(|o| o.0 == UnusedMotors).unwrap().2;
    assert!(
        from.contains("motors no stepper uses (M6, M7, M8)"),
        "{from}"
    );
}

/// `plain` modules and sockets without a module are not listed; a TMC2209
/// address and a TMC5160 module are; the firmware node's unused motors are
/// joined with the derived ones in board order.
#[test]
fn socket_modules_list_only_register_bus_modules() {
    use kiseki_board::build_options::OptionKey::{SocketModules, UnusedMotors};
    let v = manta(
        "sm-kinds",
        r#"spi-bus "drivers" from="main:MOT-SPI-BUS"
stepper "a" motor="main:M5" { driver "tmc2209" sense-ohm=0.11 address=2; }
stepper "b" motor="main:M2" { driver "tmc5160" sense-ohm=0.075 bus="drivers"; }
stepper "c" motor="main:M3" { driver "plain"; }
stepper "d" motor="main:M4" { }
"#,
    )
    .unwrap();
    assert_eq!(
        option_of(&v, 0, SocketModules).as_deref(),
        Some("M2=tmc5160,M5=tmc2209@2")
    );
    assert_eq!(
        option_of(&v, 0, UnusedMotors).as_deref(),
        Some("M1,M6,M7,M8")
    );
    let text = "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {\n    link \"usb\" id=\"m\"\n    firmware { unused-motors \"M7\" \"M2\"; }\n}\nstepper \"a\" motor=\"main:M1\" { }\n";
    let v = PrinterConfig::load_firmware(write("sm-union", &[("p.kdl", text)]), &opts()).unwrap();
    assert_eq!(
        option_of(&v, 0, UnusedMotors).as_deref(),
        Some("M2,M3,M4,M5,M6,M7,M8")
    );
    assert_eq!(option_of(&v, 0, SocketModules), None);
}

/// A module on a board stepper that is no socket is refused by the
/// firmware view as by the full load; so is one motor used twice.
#[test]
fn socket_module_refusals_in_the_firmware_view() {
    let text = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"a\"\n}\nstepper \"x\" motor=\"main:X\" { driver \"tmc2209\" sense-ohm=0.11; }\n";
    let e = PrinterConfig::load_firmware(write("sm-soldered", &[("p.kdl", text)]), &opts())
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("`driver` names a module, but board stepper `X` has a soldered driver"),
        "{e}"
    );
    let e = manta(
        "sm-twice",
        "stepper \"a\" motor=\"main:M1\" { }\nstepper \"b\" motor=\"main:M1\" { }",
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("already used by stepper `a`"), "{e}");
}

/// `socket-modules` in a printer config's firmware node is refused,
/// pointing at the steppers' `driver` lines; the full load refuses it too.
#[test]
fn socket_modules_are_refused_in_a_printer_config() {
    let body =
        "    link \"usb\" id=\"a\"\n    firmware {\n        socket-modules \"M1=tmc2209\"\n    }";
    let e = view_err("sm-printer", body);
    assert!(e.contains("p.kdl:5:"), "{e}");
    assert!(
        e.contains("`socket-modules` is taken in board mode only"),
        "{e}"
    );
    assert!(e.contains("`driver \"tmc2209\" sense-ohm=0.11`"), "{e}");
}

/// Board mode (decision 2): `firmware { socket-modules }` gives the option
/// in board motor order, no `@0`; no motor is left unused; each entry is
/// checked as a config's module.
#[test]
fn socket_modules_in_board_mode() {
    use kiseki_board::build_options::OptionKey::{SocketModules, UnusedMotors};
    let layers = |fw: &str| -> Result<FirmwareView, Error> {
        let base = format!(
            "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {{\n    link \"usb\"\n    firmware {{ {fw} }}\n}}\n"
        );
        PrinterConfig::load_firmware_layers(
            root().join("configs/boards/board mode config"),
            &[(PathBuf::from("board mode config"), base)],
            None,
            &opts(),
        )
    };
    let v = layers(r#"socket-modules "M5=tmc2209@1" "M1=tmc2209@0" "M3=tmc5160""#).unwrap();
    assert_eq!(
        option_of(&v, 0, SocketModules).as_deref(),
        Some("M1=tmc2209,M3=tmc5160,M5=tmc2209@1")
    );
    assert_eq!(option_of(&v, 0, UnusedMotors), None);
    let v = layers(r#"log #true"#).unwrap();
    assert_eq!(option_of(&v, 0, UnusedMotors), None);
    for (fw, want) in [
        (r#"socket-modules "M9=tmc2209""#, "has no stepper `M9`"),
        (r#"socket-modules "M1=tmc2209@4""#, "expected 0 to 3"),
        (r#"socket-modules "M1=plain""#, "`plain` module"),
        (r#"socket-modules "M1=tmc2209" "M1=tmc5160""#, "named twice"),
        (r#"socket-modules "M1""#, "expected `<motor>=<kind>"),
    ] {
        let e = layers(fw).unwrap_err().to_string();
        assert!(e.contains(want), "{fw}: {e}");
    }
    // on a board whose stepper is no socket
    let base = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\"\n    firmware { socket-modules \"X=tmc2209\"; }\n}\n";
    let e = PrinterConfig::load_firmware_layers(
        root().join("configs/boards/board mode config"),
        &[(PathBuf::from("board mode config"), base.to_string())],
        None,
        &opts(),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("board stepper `X` has a soldered driver"), "{e}");
}

/// `unused-motors` naming a motor a stepper uses is refused at the
/// `unused-motors` line, by the firmware view (`cargo fw`) and the
/// full load (`ks-printer check`) alike, naming the stepper.
#[test]
fn unused_motors_naming_a_used_motor_are_refused_by_both_loads() {
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replace(
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {",
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {\n    firmware { unused-motors \"M6\" \"M1\"; }",
        );
    let line = text
        .lines()
        .position(|l| l.contains("unused-motors"))
        .unwrap()
        + 1;
    let p = write("um-used", &[("p.kdl", &text)]);
    let full = PrinterConfig::load(&p, &opts()).unwrap_err().to_string();
    let fw = PrinterConfig::load_firmware(&p, &opts())
        .unwrap_err()
        .to_string();
    for e in [&full, &fw] {
        assert!(e.contains(&format!("p.kdl:{line}:")), "{e}");
        assert!(
            e.contains("device `main`: `unused-motors` names motor `M1`, which stepper `"),
            "{e}"
        );
        assert!(!e.contains("`M6`"), "{e}");
    }
}

/// A board with more than 8 motors: a motor past the 8-bit availability
/// mask that no stepper uses is refused (not left live); with a stepper
/// on it, or in board mode, it builds.
#[test]
fn a_ninth_motor_no_stepper_uses_is_refused() {
    let board = std::fs::read_to_string(root().join("configs/boards/btt-manta-m8p-v2.0.board.kdl"))
        .unwrap()
        + "\nstepper \"M9\" connector=\"M9\" {\n    step \"PG2\"\n    dir \"PG3\"\n    enable \"PG4\" active-low=#true\n}\n";
    let cfg = |rest: &str| {
        format!(
            "format-version 1\ndevice \"main\" board=\"nine\" {{\n    link \"usb\" id=\"m\"\n}}\n{rest}\n"
        )
    };
    let used8 = (1..=8)
        .map(|i| format!("stepper \"s{i}\" motor=\"main:M{i}\" {{ }}\n"))
        .collect::<String>();
    let p = write(
        "nine-free",
        &[("p.kdl", &cfg(&used8)), ("nine.board.kdl", &board)],
    );
    let v = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    let e = kiseki_config::firmware_options::derive(&v, 0).unwrap_err();
    assert!(
        e.contains("motor `M9` (board motor 9) is used by no stepper")
            && e.contains("first 8 motors"),
        "{e}"
    );
    let all = format!("{used8}stepper \"s9\" motor=\"main:M9\" {{ }}\n");
    let p = write(
        "nine-used",
        &[("p.kdl", &cfg(&all)), ("nine.board.kdl", &board)],
    );
    let v = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    assert!(kiseki_config::firmware_options::derive(&v, 0).is_ok());
}

/// `step-output "precise-ring"` on a device whose image drives no motor is
/// refused (the firmware has no step path to time).
#[test]
fn timed_step_output_without_a_driven_motor_is_refused() {
    let v = view(
        "precise-ring-none",
        "    link \"usb\" id=\"a\"\n    firmware { step-output \"precise-ring\"; }",
    )
    .unwrap();
    let e = kiseki_config::firmware_options::derive(&v, 0).unwrap_err();
    assert!(
        e.contains("`step-output \"precise-ring\"`") && e.contains("drives no motor"),
        "{e}"
    );
    let text = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"a\"\n    firmware { step-output \"precise-ring\"; }\n}\nstepper \"e\" motor=\"main:E\" { }\n";
    let v = PrinterConfig::load_firmware(write("precise-ring-one", &[("p.kdl", text)]), &opts())
        .unwrap();
    assert!(kiseki_config::firmware_options::derive(&v, 0).is_ok());
}

/// `comm-pin-idle` (driver table slice 2b): board mode and a printer
/// config give the option in board motor order with the default dropped;
/// the loaders refuse what they can check, at the key's line; the
/// default spelled out does not change the build hash.
#[test]
fn comm_pin_idle_in_both_modes_and_its_refusals() {
    use kiseki_board::build_options::OptionKey::CommPinIdle;
    let layers = |fw: &str| -> Result<FirmwareView, Error> {
        let base = format!(
            "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {{\n    link \"usb\"\n    firmware {{ {fw} }}\n}}\n"
        );
        PrinterConfig::load_firmware_layers(
            root().join("configs/boards/board mode config"),
            &[(PathBuf::from("board mode config"), base)],
            None,
            &opts(),
        )
    };
    let v =
        layers(r#"socket-modules "M1=tmc2209"; comm-pin-idle "M6=float" "M2=high" "M4=pull-up""#)
            .unwrap();
    assert_eq!(
        option_of(&v, 0, CommPinIdle).as_deref(),
        Some("M2=high,M6=float")
    );
    let v = layers(r#"comm-pin-idle "M4=pull-up""#).unwrap();
    assert_eq!(option_of(&v, 0, CommPinIdle), None);
    let h = |v: &FirmwareView| kiseki_config::firmware_options::expected_build(v, 0).hash;
    assert_eq!(h(&v), h(&layers("log #true").unwrap()));
    for (fw, want) in [
        (r#"comm-pin-idle "M9=low""#, "has no stepper `M9`"),
        (r#"comm-pin-idle "M2=up""#, "unknown idle state `up`"),
        (r#"comm-pin-idle "M2=high" "M2=float""#, "named twice"),
        (r#"comm-pin-idle "M2""#, "expected `<motor>=<state>`"),
        (
            r#"socket-modules "M2=tmc2209"; comm-pin-idle "M2=low""#,
            "has a register-bus module",
        ),
        // the Manta's 470 ohm pull-up on every comm line (board file)
        (r#"comm-pin-idle "M2=low""#, "470 ohm pull-up"),
        (r#"comm-pin-idle "M2=pull-down""#, "`pull-up-ohm` in"),
    ] {
        let e = layers(fw).unwrap_err().to_string();
        assert!(e.contains(want), "{fw}: {e}");
    }
    // a soldered driver is no socket
    let base = "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\"\n    firmware { comm-pin-idle \"X=low\"; }\n}\n";
    let e = PrinterConfig::load_firmware_layers(
        root().join("configs/boards/board mode config"),
        &[(PathBuf::from("board mode config"), base.to_string())],
        None,
        &opts(),
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("board stepper `X` has a soldered driver"), "{e}");

    // The Trident's Manta: M7 and M8 are unused sockets, M1..M5 hold modules.
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replace(
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {",
            "device \"main\" board=\"btt-manta-m8p-v2.0\" {\n    firmware { comm-pin-idle \"M7=high\" \"M6=float\" \"M8=pull-up\"; }",
        );
    let p = write("cpi-trident", &[("p.kdl", &text)]);
    let full = PrinterConfig::load(&p, &opts()).unwrap();
    let fw = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    assert_eq!(
        option_of(&fw, 0, CommPinIdle).as_deref(),
        Some("M6=float,M7=high")
    );
    assert_eq!(
        kiseki_config::firmware_options::derive(&fw, 0)
            .unwrap()
            .options,
        kiseki_config::firmware_options::derive(&full.firmware_view(), 0)
            .unwrap()
            .options
    );
    // a socket whose module a stepper uses: refused by both loads, at the line
    let bad = text.replace("\"M7=high\"", "\"M1=high\"");
    let line = bad
        .lines()
        .position(|l| l.contains("comm-pin-idle"))
        .unwrap()
        + 1;
    let p = write("cpi-trident-bad", &[("p.kdl", &bad)]);
    for e in [
        PrinterConfig::load(&p, &opts()).unwrap_err().to_string(),
        PrinterConfig::load_firmware(&p, &opts())
            .unwrap_err()
            .to_string(),
    ] {
        assert!(e.contains(&format!("p.kdl:{line}:")), "{e}");
        assert!(
            e.contains("board stepper `M1` has a register-bus module"),
            "{e}"
        );
    }
}

// ------------------------------------------------------------------ stepper-mirror (K-631)

/// [`opts`] with the representative configs as an include directory.
fn inc_opts() -> LoadOptions {
    LoadOptions {
        include_dirs: vec![root().join("configs/printers")],
        ..opts()
    }
}

/// The representative Sovol Zero config with `extra` (top-level nodes)
/// layered on it, loaded fully and as a firmware view.
fn zero_with(
    test: &str,
    extra: &str,
) -> (Result<PrinterConfig, Error>, Result<FirmwareView, Error>) {
    let text = format!("format-version 1\ninclude \"sovol-zero.kdl\"\n{extra}\n");
    let p = write(test, &[("p.kdl", &text)]);
    (
        PrinterConfig::load(&p, &inc_opts()),
        PrinterConfig::load_firmware(&p, &inc_opts()),
    )
}

/// Both loads refuse `extra`, each with `want` in its message.
fn zero_refused(test: &str, extra: &str, want: &str) {
    let (full, fw) = zero_with(test, extra);
    let full = full.expect_err("full load").to_string();
    assert!(full.contains(want), "full load of {extra}: {full}");
    let fw = fw.expect_err("firmware view").to_string();
    assert!(fw.contains(want), "firmware view of {extra}: {fw}");
}

const ZERO_MIRROR: &str = r#"stepper-mirror {
    motion-tick "main:EXP1.2"
    stepper "belt-y" step="main:EXP1.7" dir="main:PRESSURE.6"
    stepper "stepper-z" step="main:EXP1.1" dir="main:EXP1.4"
    stepper "belt-x" dir="main:PRESSURE.5"
}"#;

/// The user's syntax on the Sovol Zero: the main board's `step-mirror`
/// option in motor order (X DIR only, Y and Z STEP and DIR, the marker
/// first), the same from both loads; the toolhead gets none; the host
/// expects the image hash with the option's term.
#[test]
fn stepper_mirror_on_the_sovol_zero_derives_the_step_mirror_option() {
    use kiseki_board::build_options::OptionKey::StepMirror;
    let (full, fw) = zero_with("mirror-ok", ZERO_MIRROR);
    let full = full.unwrap();
    let fw = fw.unwrap();
    let m = full.stepper_mirror.as_ref().unwrap();
    assert_eq!(m.device, 0);
    assert_eq!(m.motion_tick.as_deref(), Some("PC9"));
    assert_eq!(m.steppers.len(), 3);
    assert_eq!(m.steppers[2].stepper, "belt-x");
    assert_eq!(m.steppers[2].step, None);
    assert_eq!(m.steppers[2].dir.as_deref(), Some("PD10"));
    let want = "PC9,-/PD10,PD8/PD9,PA8/PA9";
    assert_eq!(option_of(&fw, 0, StepMirror).as_deref(), Some(want));
    assert_eq!(
        option_of(&full.firmware_view(), 0, StepMirror).as_deref(),
        Some(want)
    );
    assert_eq!(option_of(&fw, 1, StepMirror), None);
    // The expected hash is the image hash of the derived options, and
    // differs from the config without the mirrors.
    let (plain, _) = zero_with("mirror-none", "");
    let plain = plain.unwrap();
    let with = full.expected_build(0);
    assert_ne!(with.hash, plain.expected_build(0).hash);
    assert!(with.options.contains(&format!("step-mirror \"{want}\"")));
    let mut o = kiseki_board::build_options::BuildOptions::empty();
    for (k, v, _) in kiseki_config::firmware_options::derive(&fw, 0)
        .unwrap()
        .options
    {
        o.set(k, v);
    }
    assert_eq!(with.hash, o.image_build_hash(with.base, &[]));
    assert_eq!(
        full.expected_build(1).hash,
        plain.expected_build(1).hash,
        "the toolhead's image is unchanged"
    );
}

/// K-774 (`docs/proposals/h7-precise-ring-proposal.md` decision 7): with
/// `step-output "precise-ring"` on the Zero's main board, X's STEP mirror
/// may be on another STEP port (PA10, EXP1.3, port A of Z's STEP);
/// crankyfrank's mirrors plus it derive the option. A pin on no STEP
/// port (PC9) is still refused, and so is a DIR mirror off its port.
#[test]
fn stepper_mirror_on_another_step_port_with_precise_ring() {
    use kiseki_board::build_options::OptionKey::StepMirror;
    let base = std::fs::read_to_string(root().join("configs/printers/sovol-zero.kdl")).unwrap();
    let ring = base.replacen(
        "firmware { step-output \"precise-dma\"; }",
        "firmware { step-output \"precise-ring\"; }",
        1,
    );
    assert_ne!(ring, base);
    let load = |test: &str, text: &str, extra: &str| {
        let p = write(test, &[("p.kdl", &format!("{text}\n{extra}\n"))]);
        (
            PrinterConfig::load(&p, &inc_opts()),
            PrinterConfig::load_firmware(&p, &inc_opts()),
        )
    };
    let mirrors = ZERO_MIRROR.replace(
        "stepper \"belt-x\" dir=\"main:PRESSURE.5\"",
        "stepper \"belt-x\" step=\"main:EXP1.3\" dir=\"main:PRESSURE.5\"",
    );
    let (full, fw) = load("mirror-ring-ok", &ring, &mirrors);
    let want = "PC9,PA10/PD10,PD8/PD9,PA8/PA9";
    assert_eq!(
        option_of(&fw.unwrap(), 0, StepMirror).as_deref(),
        Some(want)
    );
    assert!(full.unwrap().stepper_mirror.is_some());
    // precise-dma: the same pin is on the wrong port.
    let (full, _) = load("mirror-dma-x", &base, &mirrors);
    let e = full.unwrap_err().to_string();
    assert!(e.contains("MCU pin PA10 is not on port E"), "{e}");
    // Off every STEP port, and a DIR mirror off its port, with the ring.
    for (extra, want) in [
        (
            r#"stepper-mirror { stepper "belt-x" step="main:EXP1.2"; }"#,
            "or of another STEP port of the device (precise-ring)",
        ),
        (
            r#"stepper-mirror { stepper "stepper-z" dir="main:PRESSURE.6"; }"#,
            "is not on port A of the motor's DIR pin",
        ),
    ] {
        let (full, fw) = load("mirror-ring-bad", &ring, extra);
        let full = full.unwrap_err().to_string();
        assert!(full.contains(want), "{full}");
        let fw = fw.unwrap_err().to_string();
        assert!(fw.contains(want), "{fw}");
    }
}

/// A layer merges into the included mirror: `remove` drops it whole or
/// entry by entry; an empty node (the old way to drop it) is refused.
#[test]
fn stepper_mirror_layers_merge() {
    use kiseki_board::build_options::OptionKey::StepMirror;
    let mid = format!("format-version 1\ninclude \"sovol-zero.kdl\"\n{ZERO_MIRROR}\n");
    for (top, want) in [
        ("remove stepper-mirror", None),
        (
            "stepper-mirror { remove motion-tick; remove stepper \"belt-x\"; remove stepper \"belt-y\"; stepper \"stepper-z\" step=\"main:@PA8\"; }",
            Some("-,-,-,PA8"),
        ),
    ] {
        let top = format!("format-version 1\ninclude \"mid.kdl\"\n{top}\n");
        let p = write("mirror-layers", &[("top.kdl", &top), ("mid.kdl", &mid)]);
        let full = PrinterConfig::load(&p, &inc_opts()).unwrap();
        let fw = PrinterConfig::load_firmware(&p, &inc_opts()).unwrap();
        assert_eq!(full.stepper_mirror.is_some(), want.is_some(), "{top}");
        assert_eq!(option_of(&fw, 0, StepMirror).as_deref(), want, "{top}");
    }
    // An empty block (its contents commented out) merges like any node:
    // over an included mirror it changes nothing; on its own it is no
    // mirror.
    let top = "format-version 1\ninclude \"mid.kdl\"\nstepper-mirror {\n    // motion-tick \"main:PA0\"\n}\n";
    let p = write(
        "mirror-layers-empty",
        &[("top.kdl", top), ("mid.kdl", &mid)],
    );
    let base = p.with_file_name("mid.kdl");
    let full = PrinterConfig::load(&p, &inc_opts()).unwrap();
    let fw = PrinterConfig::load_firmware(&p, &inc_opts()).unwrap();
    let full_base = PrinterConfig::load(&base, &inc_opts()).unwrap();
    let fw_base = PrinterConfig::load_firmware(&base, &inc_opts()).unwrap();
    assert!(full.stepper_mirror.is_some());
    assert_eq!(full.stepper_mirror, full_base.stepper_mirror);
    assert_eq!(
        option_of(&fw, 0, StepMirror),
        option_of(&fw_base, 0, StepMirror)
    );
    let alone = "format-version 1\ninclude \"sovol-zero.kdl\"\nstepper-mirror {}\n";
    let p = write("mirror-empty-alone", &[("top.kdl", alone)]);
    let full = PrinterConfig::load(&p, &inc_opts()).unwrap();
    let fw = PrinterConfig::load_firmware(&p, &inc_opts()).unwrap();
    assert!(full.stepper_mirror.is_none());
    assert_eq!(option_of(&fw, 0, StepMirror), None);
}

/// Each refusal names the reason, in both loads.
#[test]
fn stepper_mirror_refusals() {
    // X STEP is PE1: no header pin of port E.
    zero_refused(
        "mirror-x-step",
        r#"stepper-mirror { stepper "belt-x" step="main:EXP1.7"; }"#,
        "MCU pin PD8 is not on port E of the motor's STEP pin (main:X STEP is PE1)",
    );
    // Z DIR is PA4: PD9 is on port D.
    zero_refused(
        "mirror-z-dir",
        r#"stepper-mirror { stepper "stepper-z" dir="main:PRESSURE.6"; }"#,
        "is not on port A of the motor's DIR pin",
    );
    zero_refused(
        "mirror-unknown",
        r#"stepper-mirror { stepper "belt-q" step="main:EXP1.7"; }"#,
        "stepper-mirror: no stepper named `belt-q`",
    );
    zero_refused(
        "mirror-pin-twice",
        r#"stepper-mirror { motion-tick "main:@PD8"; stepper "belt-y" step="main:EXP1.7"; }"#,
        "MCU pin PD8 is listed twice",
    );
    zero_refused(
        "mirror-no-pin",
        r#"stepper-mirror { stepper "belt-y"; }"#,
        "stepper `belt-y` names no mirror pin",
    );
    zero_refused(
        "mirror-gnd",
        r#"stepper-mirror { motion-tick "main:EXP1.9"; }"#,
        "is not a single MCU pin",
    );
    zero_refused(
        "mirror-devices",
        r#"stepper-mirror { motion-tick "toolhead:@PA0"; stepper "belt-y" step="main:EXP1.7"; }"#,
        "one device per `stepper-mirror`",
    );
    zero_refused(
        "mirror-child",
        r#"stepper-mirror { marker "main:EXP1.2"; }"#,
        "unknown",
    );
    // A header pin another node uses: the full load's claim; the
    // firmware build refuses it at build time.
    let (full, _) = zero_with(
        "mirror-claimed",
        "axis \"y\" {\n    position-min -2\n    position-max 152.5\n    \
         endstop \"main:EXP1.7\" trigger=\"high\"\n    \
         homing { direction \"max\"; speed 50; retract 3; }\n}\n\
         stepper-mirror { stepper \"belt-y\" step=\"main:EXP1.7\"; }",
    );
    let e = full.unwrap_err().to_string();
    assert!(
        e.contains("MCU pin PD8 of device `main` is used twice"),
        "{e}"
    );
}

/// Review of K-631, finding 1: a pin the board uses (link, status LED,
/// inputs, neopixel, heater, a driver's chip select) is refused by both
/// loads, as the firmware build refuses it, naming its user.
#[test]
fn stepper_mirror_refuses_board_pins() {
    for (node, want) in [
        // X STEP is PE1; PE7 is a board input.
        (
            r#"stepper "belt-x" step="main:TWINE_DET""#,
            "MCU pin PE7 is used on board sovol-zero-main by input `TWINE_DET`",
        ),
        // Z STEP is PA5; PA11 is USB D-, the main board's link.
        (
            r#"stepper "stepper-z" step="main:@PA11""#,
            "MCU pin PA11 is used on board sovol-zero-main by link `usb`",
        ),
        // Y STEP is PD3; PD13 is the status LED.
        (
            r#"stepper "belt-y" step="main:@PD13""#,
            "MCU pin PD13 is used on board sovol-zero-main by led `LED1`",
        ),
        // PD14: the neopixel output, unused by the config.
        (
            r#"stepper "belt-y" step="main:RGB1""#,
            "MCU pin PD14 is used on board sovol-zero-main by neopixel `RGB1`",
        ),
        // PD12: the bed heater.
        (
            r#"stepper "belt-y" step="main:@PD12""#,
            "MCU pin PD12 is used on board sovol-zero-main by heater `BED`",
        ),
        // The Y endstop's input, also used by the config.
        (
            r#"stepper "belt-y" step="main:LIMIT_Y""#,
            "by input `LIMIT_Y`",
        ),
        (r#"motion-tick "main:@PD13""#, "by led `LED1`"),
    ] {
        zero_refused(
            "mirror-board-pin",
            &format!("stepper-mirror {{ {node}; }}"),
            want,
        );
    }
}

/// Board mode has no printer steppers: a mirror names a board motor.
#[test]
fn stepper_mirror_in_board_mode_names_board_motors() {
    use kiseki_board::build_options::OptionKey::StepMirror;
    let base =
        "format-version 1\ndevice \"main\" board=\"sovol-zero-main\" {\n    link \"usb\"\n}\n";
    let v = PrinterConfig::load_firmware_layers(
        root().join("configs/boards/board mode config"),
        &[
            (PathBuf::from("board mode config"), base.to_string()),
            (
                PathBuf::from("--config-node #1"),
                r#"stepper-mirror { stepper "Y" step="main:EXP1.7"; }"#.to_string(),
            ),
        ],
        None,
        &opts(),
    )
    .unwrap();
    assert_eq!(option_of(&v, 0, StepMirror).as_deref(), Some("-,-,PD8"));
    // SKR board mode: Z DIR is PC5, PC4 the bed thermistor.
    let base =
        "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\"\n}\n";
    let e = PrinterConfig::load_firmware_layers(
        root().join("configs/boards/board mode config"),
        &[
            (PathBuf::from("board mode config"), base.to_string()),
            (
                PathBuf::from("--config-node #1"),
                r#"stepper-mirror { stepper "Z" dir="main:@PC4"; }"#.to_string(),
            ),
        ],
        None,
        &opts(),
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("MCU pin PC4 is used on board btt-skr-mini-e3-v3.0 by thermistor `THB`"),
        "{e}"
    );
}

/// An RP2040 image mirrors on GPIO0, GPIO1 and GPIO29 only: any other
/// pin is refused by both loads (so at `check`).
#[test]
fn stepper_mirror_on_an_rp2040_device_is_refused_off_its_pins() {
    let text = "format-version 1\ninclude \"ender3-skr-mini-eddy.kdl\"\nstepper-mirror { motion-tick \"eddy:@GPIO10\"; }\n";
    let p = write("mirror-rp", &[("p.kdl", text)]);
    for e in [
        PrinterConfig::load(&p, &inc_opts())
            .unwrap_err()
            .to_string(),
        PrinterConfig::load_firmware(&p, &inc_opts())
            .unwrap_err()
            .to_string(),
    ] {
        assert!(
            e.contains("device `eddy` is an RP2040: GPIO10 cannot be a mirror pin")
                && e.contains("GPIO0, GPIO1, GPIO29 only"),
            "{e}"
        );
    }
}

// ------------------------------------------------------------------ motor groups (slice 4)

/// The shipped configs: every `.kdl` printer config under
/// `configs/printers`, `configs/machines` and `configs/sim`.
fn shipped_configs() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in ["configs/printers", "configs/machines", "configs/sim"] {
        for e in std::fs::read_dir(root().join(dir)).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".kdl") && !name.ends_with(".board.kdl") {
                files.push(p);
            }
        }
    }
    files.sort();
    files
}

/// `motor-groups` is derived only for a device that has a group and whose
/// step output carries groups (precise-ring, burst on an STM32:
/// `carries_motor_groups`); every other device's options and build hash
/// are what they are without the option. The shipped configs with such a
/// device: the Trident's main board (burst and precise-ring), the SV06
/// ACE's GD32F425 main board, the four-Z simulator configs (the
/// simulator's main board and the SV08's). The firmware view (`cargo fw`)
/// derives exactly what the full load's view (the host's expected hash)
/// does.
#[test]
fn motor_groups_option_only_on_devices_whose_output_carries_them() {
    use kiseki_board::build_options::{BuildOptions, OptionKey};
    let o = LoadOptions {
        board_dirs: vec![root().join("configs/sim"), root().join("configs/boards")],
        include_dirs: Vec::new(),
        ..Default::default()
    };
    let mut with_groups = Vec::new();
    for p in shipped_configs() {
        let full = PrinterConfig::load(&p, &o).unwrap();
        let fv = full.firmware_view();
        let v = PrinterConfig::load_firmware(&p, &o).unwrap();
        assert_eq!(v.motor_groups, fv.motor_groups, "{}", p.display());
        for (i, d) in full.devices.iter().enumerate() {
            let derived = kiseki_config::firmware_options::derive(&v, i);
            assert_eq!(
                derived,
                kiseki_config::firmware_options::derive(&fv, i),
                "{} device `{}`",
                p.display(),
                d.name
            );
            let Ok(derived) = derived else { continue };
            let ring = kiseki_config::firmware_options::carries_motor_groups(
                kiseki_board::build_target::build_target(&d.board.mcu.chip)
                    .unwrap()
                    .family,
                d.firmware.step_output.as_ref().map(|s| s.value.as_str()),
            );
            let has_group = full.motor_groups.iter().any(|g| g.device == i);
            let opt = derived
                .options
                .iter()
                .find(|(k, _, _)| *k == OptionKey::MotorGroups);
            assert_eq!(
                opt.is_some(),
                ring && has_group,
                "{} `{}`",
                p.display(),
                d.name
            );
            // Without the option: the hash the device had before slice 4.
            let mut without = BuildOptions::empty();
            for (k, val, _) in &derived.options {
                if *k != OptionKey::MotorGroups {
                    without.set(*k, val.clone());
                }
            }
            let e = full.expected_build(i);
            let base_hash = without.image_build_hash(e.base, &[]);
            if let Some((_, val, from)) = opt {
                assert_ne!(e.hash, base_hash);
                with_groups.push((
                    p.file_name().unwrap().to_owned(),
                    d.name.clone(),
                    val.clone(),
                    from.clone(),
                ));
            } else if !d.board.info.simulated && !matches!(d.link.transport, Transport::Sim) {
                assert_eq!(e.hash, base_hash, "{} `{}`", p.display(), d.name);
            }
        }
    }
    with_groups.sort();
    let got: Vec<(String, &str, &str)> = with_groups
        .iter()
        .map(|(f, d, v, _)| (f.to_string_lossy().into_owned(), d.as_str(), v.as_str()))
        .collect();
    println!("{got:?}");
    for (file, dev, val) in [
        ("trident-manta-ebb36-precise-ring.kdl", "main", "M3+M4+M5"),
        ("trident-manta-ebb36.kdl", "main", "M3+M4+M5"),
        ("sovol-sv08-burst-groups.kdl", "main", "Z1+Z2+Z3+Z4"),
    ] {
        assert!(
            got.contains(&(file.to_string(), dev, val)),
            "{file} {dev}: {got:?}"
        );
    }
    let (_, _, _, from) = with_groups
        .iter()
        .find(|(f, ..)| f == "trident-manta-ebb36-precise-ring.kdl")
        .unwrap();
    assert!(
        from.starts_with("kinematics role `z` (") && from.contains("trident-manta-ebb36.kdl:"),
        "{from}"
    );
    // No RP2040 device carries a group on burst.
    assert!(got.iter().all(|(f, ..)| !f.contains("pico")), "{got:?}");
}

/// A group on an output without groups leaves the options as without
/// it; the same group on burst, precise-ring or precise-dma derives the option in board order (groups by
/// their leader, members ascending, whatever the role lines' order); a
/// role with `group=#false` is no group; a fifth group is refused.
#[test]
fn motor_groups_option_per_output_and_order() {
    use kiseki_board::build_options::OptionKey::MotorGroups;
    let steppers = (1..=8)
        .map(|i| format!("stepper \"s{i}\" motor=\"main:M{i}\" {{ rotation-distance 8; full-steps-per-rotation 200; microsteps 16; }}\n"))
        .collect::<String>();
    let cfg = |output: &str, roles: &str| {
        format!(
            "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {{\n    link \"usb\" id=\"m\"\n    firmware {{ step-output \"{output}\"; }}\n}}\nkinematics \"corexy\" {{\n    max-velocity 300\n    max-accel 3000\n{roles}}}\n{steppers}"
        )
    };
    let load = |test: &str, text: &str| {
        PrinterConfig::load_firmware(write(test, &[("p.kdl", text)]), &opts()).unwrap()
    };
    let roles = "    a \"s6\" \"s2\"\n    b \"s1\"\n    z \"s5\" \"s3\" \"s4\"\n}\ntoolhead \"t0\" {\n    extruder { stepper \"s7\" \"s8\" group=#false; }\n";
    let v = load("mg-precise-pio", &cfg("precise-pio", roles));
    assert_eq!(option_of(&v, 0, MotorGroups), None);
    for out in ["burst", "precise-ring", "precise-dma"] {
        let v = load(&format!("mg-{out}"), &cfg(out, roles));
        assert_eq!(
            option_of(&v, 0, MotorGroups).as_deref(),
            Some("M2+M6,M3+M4+M5"),
            "{out}"
        );
    }
    // A toolhead extruder's two steppers are a group as a role's are.
    let v = load(
        "mg-ring-e",
        &cfg("precise-ring", &roles.replace(" group=#false", "")),
    );
    assert_eq!(
        option_of(&v, 0, MotorGroups).as_deref(),
        Some("M2+M6,M3+M4+M5,M7+M8")
    );
}

/// Board mode's `firmware { motor-groups }` (test configs): one argument
/// per group, the option in board order; with burst (the default) on an
/// STM32 and with precise-dma; refused on an RP2040's burst, outside board mode, and for an unknown motor, a motor above 7, a motor
/// in two groups, a group of one, a fifth group.
#[test]
fn motor_groups_in_board_mode() {
    use kiseki_board::build_options::OptionKey::MotorGroups;
    let layers = |board: &str, fw: &str| -> Result<FirmwareView, Error> {
        let base = format!(
            "format-version 1\ndevice \"main\" board=\"{board}\" {{\n    link \"usb\"\n    firmware {{ {fw} }}\n}}\n"
        );
        PrinterConfig::load_firmware_layers(
            root().join("configs/boards/board mode config"),
            &[(PathBuf::from("board mode config"), base)],
            None,
            &opts(),
        )
    };
    let manta = "btt-manta-m8p-v2.0";
    let v = layers(
        manta,
        r#"step-output "precise-ring"; motor-groups "M5 + M3+M4" "M1+M2""#,
    )
    .unwrap();
    assert_eq!(
        option_of(&v, 0, MotorGroups).as_deref(),
        Some("M1+M2,M3+M4+M5")
    );
    let v = layers(manta, r#"motor-groups "M3+M4""#).unwrap();
    assert_eq!(option_of(&v, 0, MotorGroups).as_deref(), Some("M3+M4"));
    let v = layers(
        "btt-octopus-v1.1-h723",
        r#"step-output "precise-dma"; motor-groups "MOTOR3+MOTOR4""#,
    )
    .unwrap();
    assert_eq!(
        option_of(&v, 0, MotorGroups).as_deref(),
        Some("MOTOR3+MOTOR4")
    );
    for (board, fw) in [("btt-skr-pico-v1.0", r#"motor-groups "X+Y""#)] {
        let e =
            kiseki_config::firmware_options::derive(&layers(board, fw).unwrap(), 0).unwrap_err();
        assert!(
            e.contains("built for `step-output \"burst\"` on an STM32"),
            "{board} {fw}: {e}"
        );
    }
    let e = kiseki_config::firmware_options::derive(
        &layers(
            "btt-octopus-v1.1-h723",
            r#"step-output "precise-ring"; motor-groups "MOTOR0+MOTOR1" "MOTOR2+MOTOR3" "MOTOR4+MOTOR5" "MOTOR6+MOTOR7" "#,
        )
        .unwrap(),
        0,
    );
    assert!(e.is_ok(), "{e:?}");
    for (fw, want) in [
        (r#"motor-groups "M3+M9""#, "has no motor `M9`"),
        (
            r#"motor-groups "M3+M4" "M4+M5""#,
            "in two groups or named twice",
        ),
        (r#"motor-groups "M3""#, "fewer than two motors"),
    ] {
        let e = layers(manta, &format!("step-output \"precise-ring\"; {fw}"))
            .unwrap_err()
            .to_string();
        assert!(e.contains(want), "{fw}: {e}");
    }
    let body = "    link \"usb\" id=\"a\"\n    firmware {\n        motor-groups \"X+Y\"\n    }";
    let e = view_err("mg-printer", body);
    assert!(
        e.contains("`motor-groups` is taken in board mode only"),
        "{e}"
    );
}
