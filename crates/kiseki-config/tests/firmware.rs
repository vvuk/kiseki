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
        step-output "timed"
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
    assert_eq!(f.step_output.as_ref().unwrap().value, "timed");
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
        "twice",
        "    link \"usb\" id=\"a\"\n    firmware {\n        watchdog #true\n        watchdog #false\n    }",
    );
    assert!(e.contains("duplicate `watchdog`"), "{e}");
    let e = view_err(
        "word",
        "    link \"usb\" id=\"a\"\n    firmware {\n        step-output \"fast\"\n    }",
    );
    assert!(e.contains("expected burst or timed"), "{e}");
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
        "twonodes",
        "    link \"usb\" id=\"a\"\n    firmware {\n    }\n    firmware {\n    }",
    );
    assert!(e.contains("duplicate `firmware`"), "{e}");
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
            "eddy-prob \"e\" sensor=\"main:I2C1\"\n",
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
                &two("spi-bus \"accel\" from=\"tool:SPI2\"\naccelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"\n"),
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
    assert_eq!(val, "SPI2");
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
            .contains("spi-bus \"SPI2\""),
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
            &[("p.kdl", &two("spi-bus \"accel\" from=\"tool:SPI2\"\n"))],
        ),
        &opts(),
    )
    .unwrap();
    assert_eq!(opt(&bus_only, 1).unwrap().1, "SPI2");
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
    assert_eq!(opt(&view, t).unwrap().1, "SPI2");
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
            "accelerometer \"A\" kind=\"adxl345\" spi-bus=\"SPI3\" cs=\"PA15\"",
            "link \"usb\" id=\"m\"",
            "STM32H7",
        ),
        (
            "btt-eddy-usb",
            "spi-bus \"S\" {\n    spi \"SPI0\" sck=\"GPIO2\" miso=\"GPIO4\" mosi=\"GPIO3\"\n}\naccelerometer \"A\" kind=\"adxl345\" spi-bus=\"S\" cs=\"GPIO5\"",
            "link \"usb\" id=\"m\"",
            "RP2040",
        ),
    ] {
        let bus = if id == "btt-eddy-usb" { "S" } else { "SPI3" };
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
                && e.contains("STM32G0 firmware only")
                && e.contains("accelerometer \"a\""),
            "{e}"
        );
        let b = kiseki_config::firmware_options::expected_build(&v, 0);
        assert!(!b.derived);
        assert!(b.error.is_some());
    }
}
