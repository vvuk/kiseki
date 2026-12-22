// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer-config mode: the derivation of build options from a printer
//! config's device. No cargo is run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use kiseki_board::build_options::OptionKey;
use kiseki_fwbuild::args;
use kiseki_fwbuild::plan::{self, Plan, Where};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn at() -> Where {
    Where {
        repo: repo(),
        cwd: repo(),
        target_dir: None,
    }
}

/// The subcommands; an argument list without one is a `build`.
const SUBCOMMANDS: [&str; 6] = [
    "build",
    "flash",
    "debug-run",
    "plan",
    "clippy",
    "options-file",
];

fn parse(v: &[String]) -> Result<args::Args, String> {
    let mut v = v.to_vec();
    if !v.first().is_some_and(|w| SUBCOMMANDS.contains(&w.as_str())) {
        v.insert(0, "build".into());
    }
    common::parse(&v)
}

fn plan_of(line: &str) -> Result<Plan, String> {
    let v: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    plan::plan(&parse(&v)?, &at())
}

fn write(test: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fwbuild-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("p.kdl");
    std::fs::write(&p, text).unwrap();
    p
}

/// A printer file with one SKR device whose children are `device`, plus `rest`.
fn skr(test: &str, device: &str, rest: &str) -> PathBuf {
    write(
        test,
        &format!(
            "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {{\n{device}\n}}\n{rest}\n"
        ),
    )
}

fn plan_file(p: &Path, extra: &str) -> Result<Plan, String> {
    // The temporary configs name boards by bare id: found via `--board-dir`.
    plan_of(&format!(
        "{} {extra} --board-dir {}",
        p.display(),
        repo().join("configs/boards").display()
    ))
}

fn opt(p: &Plan, k: OptionKey) -> Option<&str> {
    p.options.get(k)
}

fn text(p: &Plan) -> &str {
    &p.options_text
}

#[test]
fn a_device_with_nothing_special() {
    let f = skr("plain", "    link \"usb\" id=\"my-skr\"", "");
    // one device: --device may be left out
    let p = plan_file(&f, "").unwrap();
    // no stepper: every motor is left unused (user decision 2026-12-08)
    assert_eq!(
        text(&p),
        "board \"btt-skr-mini-e3-v3.0\"\nlink \"usb\"\ndevice-id \"my-skr\"\nunused-motors \"X,Y,Z,E\"\nneopixel \"off\"\nlog \"on\"\n"
    );
    assert_eq!(p.copy_name, "p-main");
    assert_eq!(p.profile, "release");
    // each option names the node it came from
    assert!(
        p.sources.iter().any(|s| s.starts_with("device-id")
            && s.contains("id= of link \"usb\"")
            && s.contains("p.kdl:3")),
        "{:?}",
        p.sources
    );
    assert!(p.describe().contains("derived from the config:"));
}

#[test]
fn no_id_bakes_no_id() {
    let f = skr("noid", "    link \"usb\" path=\"/dev/ttyACM0\"", "");
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::DeviceId), None);
}

#[test]
fn the_probe_and_the_led_driver_are_built_only_when_used() {
    let probe = "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\" {\n    speed-khz 100\n    internal-pull-ups #true\n}\neddy-probe \"e\" bus=\"b\" {\n}\n";
    let neo = "neopixel \"s\" output=\"main:Neopixel1\" {\n    count 8\n}\n";
    let f = skr(
        "both",
        "    link \"usb\" id=\"a\"",
        &format!("{probe}{neo}"),
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::I2cBus), Some("@PB8,@PB9"));
    assert!(
        p.sources
            .iter()
            .any(|s| s.starts_with("i2c-bus") && s.contains("i2c-bus \"b\"")),
        "{:?}",
        p.sources
    );
    // The bus's clock and pull-ups are run-time settings: no option, no
    // hash term (user decision 2026-12-02).
    assert!(!p.options_text.contains("khz") && !p.options_text.contains("pullups"));
    assert_eq!(opt(&p, OptionKey::Neopixel), Some("board"));
    // a board bus named by a printer bus
    let probe = "i2c-bus \"b\" from=\"main:I2C1-BUS\"\neddy-probe \"e\" bus=\"b\" {\n}\n";
    let f = skr("bus", "    link \"usb\" id=\"a\"", probe);
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::I2cBus), Some("I2C1-BUS"));
    assert_eq!(opt(&p, OptionKey::Neopixel), Some("off"));
    // A declared bus with no probe on it is built in all the same.
    let f = skr(
        "bus-unused",
        "    link \"usb\" id=\"a\"",
        "i2c-bus \"b\" from=\"main:I2C1-BUS\"\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::I2cBus), Some("I2C1-BUS"));
    // No declaration: no bus (no default bus, no `off`).
    let f = skr("bus-none", "    link \"usb\" id=\"a\"", "");
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::I2cBus), None);
    assert!(
        !text_has(&p, "i2c-bus") && !text_has(&p, "eddy-probe"),
        "{}",
        text(&p)
    );
}

#[test]
fn the_accelerometer_is_built_only_into_the_device_that_carries_it() {
    let cfg = "format-version 1\n\
        device \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"m\"\n}\n\
        device \"tool\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"t\"\n}\n\
        spi-bus \"accel\" from=\"tool:SPI2-BUS\"\n\
        accelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"\n";
    let f = write("accel", cfg);
    let p = plan_file(&f, "--device tool").unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI2-BUS"));
    assert!(text_has(&p, "spi-bus \"SPI2-BUS\"\n"), "{}", text(&p));
    assert!(text_has(&p, "accelerometer \"ADXL345\"\n"), "{}", text(&p));
    // The bus alone: opened, no accelerometer option; the EBB36's other
    // SPI bus too.
    for (name, bus) in [("accel-bus-only", "SPI2-BUS"), ("spi-unused", "SPI1-BUS")] {
        let t = cfg
            .replace(
                "accelerometer \"toolhead\" from=\"tool:ADXL345\" bus=\"accel\"\n",
                "",
            )
            .replace("tool:SPI2-BUS", &format!("tool:{bus}"));
        let p = plan_file(&write(name, &t), "--device tool").unwrap();
        assert_eq!(opt(&p, OptionKey::SpiBus), Some(bus), "{name}");
        assert_eq!(opt(&p, OptionKey::Accelerometer), None, "{name}");
    }
    assert!(
        p.sources
            .iter()
            .any(|s| s.starts_with("spi-bus") && s.contains("spi-bus \"accel\"")),
        "{:?}",
        p.sources
    );
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), None);
    // The accelerometer without its bus: refused by the firmware view.
    let e = plan_file(
        &write(
            "accel-nobus",
            &cfg.replace("spi-bus \"accel\" from=\"tool:SPI2-BUS\"\n", ""),
        ),
        "--device tool",
    )
    .unwrap_err();
    assert!(e.contains("no spi-bus `accel`"), "{e}");
    let e = plan_file(
        &write("accel-unnamed", &cfg.replace(" bus=\"accel\"", "")),
        "--device tool",
    )
    .unwrap_err();
    assert!(e.contains("needs its SPI bus"), "{e}");
    // Board mode: the same option from --config-node.
    let v: Vec<String> = [
        "btt-ebb36-v1.2",
        "--board",
        "--config-node",
        "spi-bus \"accel\" from=\"main:SPI2-BUS\"",
        "--config-node",
        "accelerometer \"a\" from=\"main:ADXL345\" bus=\"accel\"",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let p = plan::plan(&parse(&v).unwrap(), &at()).unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI2-BUS"));
}

/// The SPI bus is built only into the image of a device the config
/// declares an `spi-bus` on (user decision 2026-12-08), never inferred from
/// the steppers: no declaration, no `spi-bus` option, and the image never
/// touches SPI1 or its pins.
#[test]
fn the_spi_bus_is_built_only_when_declared() {
    let octopus = |rest: &str| {
        format!(
            "format-version 1\n\
             device \"main\" board=\"btt-octopus-v1.1-h723\" {{\n    link \"usb\" id=\"m\"\n}}\n\
             stepper \"y\" motor=\"main:MOTOR1\" {{\n    rotation-distance 40\n    driver \"tmc2209\" sense-ohm=0.11\n}}\n{rest}"
        )
    };
    // No declaration: no option (TMC2209 only, or nothing else at all).
    for (name, cfg) in [
        ("spi-none", octopus("")),
        (
            "spi-none-empty",
            "format-version 1\ndevice \"main\" board=\"btt-octopus-v1.1-h723\" {\n    link \"usb\" id=\"m\"\n}\n"
                .to_string(),
        ),
    ] {
        let p = plan_file(&write(name, &cfg), "").unwrap();
        assert_eq!(opt(&p, OptionKey::SpiBus), None, "{name}");
        assert!(!text_has(&p, "spi-bus"), "{name}: {}", text(&p));
    }
    // A TMC5160 module whose bus is not declared: refused, as the host's
    // full load refuses it (no bus-less image for it).
    let e = plan_file(
        &write(
            "spi-undeclared",
            &octopus("stepper \"x\" motor=\"main:MOTOR0\" {\n    rotation-distance 40\n    driver \"tmc5160\" sense-ohm=0.075\n}\n"),
        ),
        "",
    )
    .unwrap_err();
    assert!(
        e.contains("stepper `x`: its TMC5160 is on board spi-bus `SPI1-BUS`")
            && e.contains("declare the bus"),
        "{e}"
    );
    // Declared but not named on the driver, or another name: refused too.
    let e = plan_file(
        &write(
            "spi-unnamed",
            &octopus("spi-bus \"drivers\" from=\"main:SPI1-BUS\"\nstepper \"x\" motor=\"main:MOTOR0\" {\n    rotation-distance 40\n    driver \"tmc5160\" sense-ohm=0.075\n}\n"),
        ),
        "",
    )
    .unwrap_err();
    assert!(e.contains("declared here as spi-bus `drivers`"), "{e}");
    let e = plan_file(
        &write(
            "spi-misnamed",
            &octopus("spi-bus \"drivers\" from=\"main:SPI1-BUS\"\nstepper \"x\" motor=\"main:MOTOR0\" {\n    rotation-distance PLACEHOLDER\n    driver \"tmc5160\" sense-ohm=0.075 bus=\"drvers\"\n}\n"),
        ),
        "",
    )
    .unwrap_err();
    assert!(e.contains("no spi-bus `drvers`"), "{e}");
    // Named: builds, and a placeholder elsewhere in the stepper is not read.
    let p = plan_file(
        &write(
            "spi-named",
            &octopus("spi-bus \"drivers\" from=\"main:SPI1-BUS\"\nstepper \"x\" motor=\"main:MOTOR0\" {\n    rotation-distance PLACEHOLDER\n    driver \"tmc5160\" sense-ohm=0.075 bus=\"drivers\"\n}\n"),
        ),
        "",
    )
    .unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI1-BUS"));
    // Declared: the option, and where it came from.
    let p = plan_file(
        &write(
            "spi-decl",
            &octopus("spi-bus \"drivers\" from=\"main:SPI1-BUS\"\n"),
        ),
        "",
    )
    .unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI1-BUS"));
    assert!(text_has(&p, "spi-bus \"SPI1-BUS\"\n"), "{}", text(&p));
    assert!(
        p.sources
            .iter()
            .any(|s| s.starts_with("spi-bus") && s.contains("spi-bus \"drivers\"")),
        "{:?}",
        p.sources
    );
    // Declared by pins: the same wires bit-banged.
    let p = plan_file(
        &write(
            "spi-pins",
            &octopus(
                "spi-bus \"drivers\" sck=\"main:@PA5\" miso=\"main:@PA6\" mosi=\"main:@PA7\"\n",
            ),
        ),
        "",
    )
    .unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("@PA5,@PA6,@PA7"));
    // A bus that is not the drivers' bus: refused by the firmware view too.
    let e = plan_file(
        &write(
            "spi-wrong",
            &octopus("spi-bus \"d\" sck=\"main:@PB13\" miso=\"main:@PB14\" mosi=\"main:@PB15\"\n"),
        ),
        "",
    )
    .unwrap_err();
    assert!(
        e.contains("the pin form is only the board's driver SPI bus"),
        "{e}"
    );
    // The repo's Trident (Manta, TMC2209 modules): no bus.
    let p = plan_of("configs/printers/trident-manta-ebb36.kdl --device main").unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), None);
    // Board mode: none from the board alone; an `spi-bus` --config-node
    // builds it in.
    let board = |nodes: &[&str]| {
        let mut v: Vec<String> = vec!["btt-manta-m8p-v2.0".into(), "--board".into()];
        for n in nodes {
            v.push("--config-node".into());
            v.push((*n).into());
        }
        plan::plan(&parse(&v).unwrap(), &at()).unwrap()
    };
    assert_eq!(opt(&board(&[]), OptionKey::SpiBus), None);
    let p = board(&["spi-bus \"drivers\" from=\"main:MOT-SPI-BUS\""]);
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("MOT-SPI-BUS"));
}

/// ksk-nadl: the Sovol Zero toolhead (STM32F103) opens its board SPI2 when
/// a config declares it, checked against the F1's own pin table.
#[test]
fn the_f1_toolhead_opens_a_declared_spi_bus() {
    let v: Vec<String> = [
        "sovol-zero-toolhead",
        "--board",
        "--config-node",
        "spi-bus \"accel\" from=\"main:SPI2-BUS\"",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let p = plan::plan(&parse(&v).unwrap(), &at()).unwrap();
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI2-BUS"));
}

fn toolhead_plan(nodes: &[&str]) -> Result<Plan, String> {
    let mut v = vec!["sovol-zero-toolhead".to_string(), "--board".to_string()];
    for n in nodes {
        v.push("--config-node".into());
        v.push(n.to_string());
    }
    plan::plan(&parse(&v).unwrap(), &at())
}

/// ksk-fxtx, K-639: the toolhead's extruder TMC2209 is on its own line
/// (PA12), which the F1 image builds (TIM1_ETR): the board plans with the
/// motor in use, and still with it left unused. Its I2C2 and its LIS2DW12
/// on SPI2 are built (both: the DMA channels shared, K-553).
#[test]
fn the_f1_toolhead_builds_its_extruder_line_and_buses() {
    let p = toolhead_plan(&[]).unwrap();
    assert_eq!(opt(&p, OptionKey::UnusedMotors), None);
    let unused = "firmware { unused-motors \"E\"; }";
    let p = toolhead_plan(&[unused]).unwrap();
    assert_eq!(opt(&p, OptionKey::UnusedMotors), Some("E"));
    // Its I2C2 is built (K-553), without internal pull-ups (the F103's
    // GPIO has none on an open-drain pin).
    let p = toolhead_plan(&["i2c-bus \"b\" from=\"main:I2C2-BUS\""]).unwrap();
    assert_eq!(opt(&p, OptionKey::I2cBus), Some("I2C2-BUS"));
    let e = toolhead_plan(&["i2c-bus \"b\" from=\"main:I2C2-BUS\" { internal-pull-ups #true; }"])
        .unwrap_err();
    assert!(
        e.contains("internal-pull-ups") && e.contains("STM32F103"),
        "{e}"
    );
    // The LIS2DW12 on SPI2 is read (ksk-iwoq): the plan names it and its
    // bus (the build script's own checks run in the F1 image build).
    let p = toolhead_plan(&[
        "spi-bus \"s\" from=\"main:SPI2-BUS\"",
        "accelerometer \"a\" from=\"main:LIS2DW\" bus=\"s\"",
    ])
    .unwrap();
    assert_eq!(opt(&p, OptionKey::Accelerometer), Some("LIS2DW"));
    assert_eq!(opt(&p, OptionKey::SpiBus), Some("SPI2-BUS"));
}

/// A board with no `led` and no `status-pin` builds an image with no
/// status LED; `status-pin` is still an override.
#[test]
fn a_board_without_a_status_led_resolves() {
    let p = toolhead_plan(&[]).unwrap();
    assert_eq!(opt(&p, OptionKey::StatusPin), None);
    assert!(
        p.describe()
            .contains("status LED: none (the board has no `led` and no status-pin)")
    );
    let p = toolhead_plan(&["firmware { status-pin \"PC13\"; }"]).unwrap();
    assert_eq!(opt(&p, OptionKey::StatusPin), Some("PC13"));
    assert!(!p.describe().contains("status LED: none"));
}

/// The F103 image (stack below the statics, K-618) gets the stack frame
/// check after its link, and `plan` says so; the G0 image does not, nor
/// a prebuilt `--elf` (nothing is built).
#[test]
fn only_the_stack_below_statics_image_gets_the_frame_check() {
    let line = "checks:   stack frames after the link";
    let p = toolhead_plan(&[]).unwrap();
    assert!(p.frame_check);
    assert!(p.describe().contains(line), "{}", p.describe());
    let pre = plan::into_prebuilt(p, PathBuf::from("x.elf"));
    assert!(!pre.frame_check);
    let skr = plan_file(&skr("framecheck", "    link \"usb\" id=\"s\"", ""), "").unwrap();
    assert!(!skr.frame_check);
    assert!(!skr.describe().contains(line));
}

/// A precise-ring image on a 20 KiB STM32F103: `plan` cannot size the
/// statics, so it says the link decides whether the ring fits (the Sovol
/// Zero toolhead's link refuses it); a burst image, a high-density F103
/// or a prebuilt image gets no such line.
#[test]
fn a_ring_on_a_small_f103_plans_with_the_ram_note() {
    let line = "ram:      step-output precise-ring on an STM32F103 with 20 KiB of RAM";
    let ring = toolhead_plan(&["firmware { step-output \"precise-ring\"; }"]).unwrap();
    assert!(ring.describe().contains(line), "{}", ring.describe());
    assert!(
        ring.describe()
            .contains("does not fit the RAM of this image; build it with burst")
    );
    let burst = toolhead_plan(&[]).unwrap();
    assert!(!burst.describe().contains("ram:"), "{}", burst.describe());
    let pre = plan::into_prebuilt(ring, PathBuf::from("x.elf"));
    assert!(!pre.describe().contains(line));
    let mut v: Vec<String> = ["sovol-sv08-main", "--board", "--config-node"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.push("firmware { step-output \"precise-ring\"; }".into());
    let main = plan::plan(&parse(&v).unwrap(), &at()).unwrap();
    assert!(main.frame_check);
    assert!(!main.describe().contains("ram:"), "{}", main.describe());
}

fn text_has(p: &Plan, s: &str) -> bool {
    p.options_text.contains(s)
}

#[test]
fn the_firmware_node_keys_become_options() {
    let f = skr(
        "keys",
        "    link \"usb\" id=\"a\"\n    heat-without-watchdog #true\n    firmware {\n        watchdog #false\n        tick-in-ram #false\n        step-output \"precise-ring\"\n        status-pin \"PC8\"\n        spare-pins \"IO.1\" \"EXP1.3\"\n        unused-motors \"E\"\n        hardware-pwm #false\n    }",
        // timed step output needs a driven motor
        "stepper \"x\" motor=\"main:X\" { }",
    );
    let e = plan_file(&f, "").unwrap_err();
    // PB9 is used on this board: the build script's own check, run by the tool
    assert!(e.contains("`status-pin`") && e.contains("p.kdl:9"), "{e}");
    let f = skr(
        "keys2",
        "    link \"usb\" id=\"a\"\n    heat-without-watchdog #true\n    firmware {\n        watchdog #false\n        tick-in-ram #false\n        step-output \"precise-ring\"\n        spare-pins \"IO.1\" \"EXP1.3\"\n        hardware-pwm #false\n    }",
        // timed step output needs a driven motor
        "stepper \"x\" motor=\"main:X\" { }",
    );
    let p = plan_file(&f, "").unwrap();
    let t = text(&p);
    for line in [
        "heat-without-watchdog \"1\"",
        "watchdog \"off\"",
        "tick-in-ram \"off\"",
        "step-output \"precise-ring\"",
        "spare-pins \"IO.1,EXP1.3\"",
        "hardware-pwm \"off\"",
    ] {
        assert!(t.contains(line), "{line} in\n{t}");
    }
}

#[test]
fn board_checks_use_the_build_scripts_functions() {
    let bad = |fw: &str| {
        plan_file(
            &skr(
                "bad",
                &format!("    link \"usb\" id=\"a\"\n    firmware {{\n        {fw}\n    }}"),
                "",
            ),
            "",
        )
        .unwrap_err()
    };
    let e = bad("unused-motors \"NOPE\"");
    assert!(
        e.contains("no stepper `NOPE`") && e.contains("p.kdl:5"),
        "{e}"
    );
    let e = bad("spare-pins \"EXP1.99\"");
    assert!(e.contains("p.kdl:5"), "{e}");
}

#[test]
fn the_sv06_toolhead_never_drives_pb5() {
    // PB5 (the load-cell front end's own trigger line, maybe tied to the
    // PB6 probe input) is in no resource and no header: no spare pin can
    // name it.
    let base = std::fs::read_to_string(repo().join("configs/printers/sovol-sv06-ace.kdl")).unwrap();
    for (i, pin) in ["LC-TRIG.1", "@PB5"].iter().enumerate() {
        let text = base.replace(
            "    link \"usb\" id=\"sv06-toolhead\"\n",
            &format!(
                "    link \"usb\" id=\"sv06-toolhead\"\n    firmware {{ spare-pins \"{pin}\" }}\n"
            ),
        );
        assert_ne!(text, base);
        let p = write(&format!("sv06-pb5-{i}"), &text);
        let e = plan_file(&p, "--device toolhead").unwrap_err();
        assert!(
            e.contains("spare") || e.contains(pin.trim_start_matches('@')),
            "{pin}: {e}"
        );
    }
    // Without it the toolhead plans, with the reader.
    let p = write("sv06-pb5-none", &base);
    let plan = plan_file(&p, "--device toolhead").unwrap();
    assert_eq!(opt(&plan, OptionKey::LoadCell), Some("HX711"));
}

#[test]
fn the_id_is_baked_unless_the_link_is_simulated() {
    let f = skr("simlink", "    link \"usb\" sim=#true id=\"x\"", "");
    let e = plan_file(&f, "").unwrap_err();
    assert!(
        e.contains("`sim=#true` link") && e.contains("p.kdl:3"),
        "{e}"
    );
}

#[test]
fn a_malformed_id_is_an_error_with_the_config_line() {
    let f = skr("badid", "    link \"usb\" id=\"Not Valid!\"", "");
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("p.kdl:3") && e.contains("device ids are"), "{e}");
}

#[test]
fn can_devices_get_the_bit_rate_and_previous_id_is_never_in_the_image() {
    let f = write(
        "can",
        "format-version 1\ndevice \"tool\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"new-tool\" previous-id=\"old-tool\" bitrate=500000\n}\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::CanBitrate), Some("500000"));
    assert_eq!(opt(&p, OptionKey::DeviceId), Some("new-tool"));
    assert!(!text(&p).contains("old-tool") && !p.options_text.contains("previous"));
    assert_eq!(p.profile, "release-small");
}

/// Katapult over CAN (slice 4): the method, interface, bit rate, locks and
/// the bus-wide commands in the plan; --katapult-uuid; refusals.
#[test]
fn can_flash_plan() {
    use kiseki_flash::{ExitKind, Finding, Method};
    let f = write(
        "canflash",
        "format-version 1\ndevice \"tool\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"new-tool\" previous-id=\"old-tool\" bitrate=500000\n}\n",
    );
    let plan = plan_file(&f, "").unwrap();
    let fp = |rest: &str| {
        let mut v = vec!["flash".into(), f.display().to_string()];
        v.extend(rest.split_whitespace().map(str::to_string));
        let a = parse(&v).unwrap();
        kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap())
    };
    let p = fp("").unwrap();
    assert_eq!(p.method, Method::Katapult);
    assert_eq!(p.target.can_interface.as_deref(), Some("can0"));
    assert_eq!(p.target.can_bitrate, Some(500_000));
    assert_eq!(
        p.finding,
        Finding::Can {
            interface: "can0".into(),
            id: "new-tool".into(),
            previous: Some("old-tool".into())
        }
    );
    let d = p.describe();
    for want in [
        "method        katapult over CAN (bootloader katapult, CAN link)",
        "interface     can0",
        "interface `can0`, device id `new-tool`, device id `old-tool`",
        "resets the node ids of EVERY Kiseki device on can0",
        "NEVER clear [0x12]",
        "0x200 host->node, 0x201 node->host",
        "low 6 bytes of uid_hash",
    ] {
        assert!(d.contains(want), "{want}:\n{d}");
    }
    let p = fp("--katapult-uuid 90A4AE022DFC").unwrap();
    assert_eq!(
        p.finding,
        Finding::KatapultUuid {
            interface: "can0".into(),
            uuid: [0x90, 0xa4, 0xae, 0x02, 0x2d, 0xfc]
        }
    );
    assert!(p.describe().contains("ALREADY waiting in Katapult"));
    for (flags, want) in [
        ("--port /dev/ttyACM0", "do not apply to Katapult on CAN"),
        ("--dead-board", "do not apply to Katapult on CAN"),
        ("--can-interface can1", "the config puts"),
    ] {
        let e = fp(flags).unwrap_err();
        assert_eq!(e.kind, ExitKind::Refused);
        assert!(
            e.message.to_string().contains(want),
            "{flags}: {}",
            e.message
        );
    }
    assert!(fp("--can-interface can0").is_ok());
}

/// Chip-suffixed ids (ksk-mxnz): two toolheads with one prefix resolve to
/// the same options file and the same build hash (one image); the flash
/// plan carries the full id and the suffix flag and `plan` says how the
/// id is formed; board mode takes the same link node.
#[test]
fn chip_suffixed_devices_share_one_image() {
    let f = write(
        "chip-suffix",
        "format-version 1\n\
         device \"t0\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"trident-ebb36-1c5d\" id-suffix=\"chip\"\n}\n\
         device \"t1\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"trident-ebb36-7572\" id-suffix=\"chip\"\n}\n",
    );
    let p0 = plan_file(&f, "--device t0").unwrap();
    let p1 = plan_file(&f, "--device t1").unwrap();
    assert_eq!(opt(&p0, OptionKey::DeviceId), Some("trident-ebb36"));
    assert_eq!(opt(&p0, OptionKey::DeviceIdSuffix), Some("chip"));
    assert!(!text(&p0).contains("1c5d"), "{}", text(&p0));
    assert_eq!(text(&p0), text(&p1));
    assert_eq!(p0.build_hash, p1.build_hash);
    assert!(
        p0.sources
            .iter()
            .any(|s| s.starts_with("device-id-suffix") && s.contains("id-suffix=")),
        "{:?}",
        p0.sources
    );

    let plan = plan_file(&f, "--device t0").unwrap();
    let a = parse(&[
        "flash".into(),
        f.display().to_string(),
        "--device".into(),
        "t0".into(),
    ])
    .unwrap();
    let fp = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()).unwrap();
    assert_eq!(fp.target.id.as_deref(), Some("trident-ebb36-1c5d"));
    assert!(fp.target.chip_suffix);
    let d = fp.describe();
    assert!(
        d.contains("device id     `trident-ebb36-1c5d`: the image carries prefix `trident-ebb36`"),
        "{d}"
    );
    assert!(d.contains("finds `trident-ebb36-1c5d`"), "{d}");

    // Board mode: the same link node.
    let v: Vec<String> = [
        "btt-ebb36-v1.2",
        "--board",
        "--config-node",
        "link \"can\" interface=\"can0\" id=\"trident-ebb36-7572\" id-suffix=\"chip\"",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let b = plan::plan(&parse(&v).unwrap(), &at()).unwrap();
    assert_eq!(opt(&b, OptionKey::DeviceId), Some("trident-ebb36"));
    assert_eq!(opt(&b, OptionKey::DeviceIdSuffix), Some("chip"));
    assert_eq!(b.flash.id.as_deref(), Some("trident-ebb36-7572"));
    assert!(b.flash.chip_suffix);
}

#[test]
fn refusals() {
    // an unknown device, with a suggestion
    let f = repo().join("configs/printers/trident-manta-ebb36.kdl");
    let e = plan_file(&f, "--device tol").unwrap_err();
    assert!(
        e.contains("no device `tol`")
            && e.contains("did you mean `tool`")
            && e.contains("devices: main, tool"),
        "{e}"
    );
    // two devices: --device is required
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("2 devices") && e.contains("--device"), "{e}");
    // a device on a simulator-only board
    let sim = repo().join("configs/sim/corexy-4z-ebb36.kdl");
    let e = plan_file(&sim, "--device main").unwrap_err();
    assert!(
        e.contains("simulated #true") && e.contains("simulator only"),
        "{e}"
    );
    // a sim link on a real board is also refused (the EBB36 of that config is real)
    let e = plan_file(&sim, "--device tool").map(|_| ()).err();
    assert!(
        e.is_none(),
        "the EBB36 of the simulator config is a real board with a CAN link"
    );
    // the removed generic flags are refused with the node that replaces them,
    // and --config-node belongs to board mode
    let e = plan_file(&f, "--device main --link usb").unwrap_err();
    assert!(
        e.contains("--link is gone") && e.contains("edit the config"),
        "{e}"
    );
    let e = plan_file(&f, "--device main --eddy-probe-khz 100").unwrap_err();
    assert!(e.contains("speed-khz") && e.contains("run time"), "{e}");
    let e = plan_file(&f, "--device main --neopixel off").unwrap_err();
    assert!(e.contains("--neopixel is gone"), "{e}");
    // a missing file and a config that does not load
    assert!(
        plan_of("/no/such/p.kdl --device main")
            .unwrap_err()
            .contains("no printer config")
    );
    let bad = skr(
        "badcfg",
        "    link \"usb\" id=\"a\"\n    firmware {\n        watchdg #true\n    }",
        "",
    );
    let e = plan_file(&bad, "").unwrap_err();
    assert!(
        e.contains("does not load")
            && e.contains("did you mean `watchdog`")
            && e.contains("p.kdl:5"),
        "{e}"
    );
}

#[test]
fn the_tool_needs_only_the_firmware_part_of_the_config() {
    // The real Ender 3: its `main` firmware builds from the same file as
    // the host runs (the tool reads only its firmware part).
    let f = repo().join("configs/printers/ender3-skr-mini-eddy.kdl");
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::Neopixel), Some("off"));
    assert_eq!(opt(&p, OptionKey::DeviceId), Some("jv4d97r6md1r"));
}

#[test]
fn bench_options_work_in_printer_mode() {
    let f = repo().join("configs/printers/ender3-skr-mini-eddy.kdl");
    let p = plan_file(
        &f,
        "--device main --set step-mirror=PB5,PB8,PB9 --features bench-stream",
    )
    .unwrap();
    assert!(text(&p).contains("step-mirror \"PB5,PB8,PB9\""));
    assert!(
        p.cargo_args
            .join(" ")
            .ends_with("--features stm32g0b1re,bench-stream")
    );
    assert!(
        p.sources
            .iter()
            .any(|s| s.starts_with("step-mirror") && s.contains("--set"))
    );
}

/// A representative printer with devices that have no firmware: only the
/// SV06 ACE, and only with these refusals: its main board's drivers sit on
/// single-wire lines the STM32F4 firmware does not build, and its `host` is
/// a process of the Linux host, which never has any. Any other
/// failure, or another printer refused, still fails the caller.
fn no_firmware_yet(path: &std::path::Path, err: &str) -> bool {
    path.file_name().is_some_and(|n| n == "sovol-sv06-ace.kdl")
        && (err.contains("a driver on its own line") || err.contains("no firmware to build"))
}

#[test]
fn every_device_of_every_example_printer_resolves() {
    let dir = repo().join("configs/printers");
    let mut n = 0;
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        let path = f.path();
        // Printer configs only: the saved data a hardware session leaves
        // beside one (ignored by the repository) is not a config.
        if path.extension().is_none_or(|e| e != "kdl")
            || path.to_string_lossy().ends_with(".saved-data.kdl")
        {
            continue;
        }
        let view = kiseki_config::PrinterConfig::load_firmware(
            &path,
            &kiseki_config::LoadOptions {
                board_dirs: vec![
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
                ],
                ..Default::default()
            },
        )
        .unwrap();
        for d in &view.devices {
            let p = match plan_file(&path, &format!("--device {}", d.name)) {
                Ok(p) => p,
                Err(e) if d.board.mcu.is_linux() => {
                    assert!(e.contains("no firmware to build or flash"), "{e}");
                    continue;
                }
                // Printers with no firmware yet (the SV06 ACE) run on the
                // simulator only.
                Err(e) if no_firmware_yet(&path, &e) => continue,
                Err(e) => panic!("{} {}: {e}", path.display(), d.name),
            };
            n += 1;
            // The Eddy USB of `ender3-skr-mini-eddy.kdl` is the one
            // RP2040 device; every other example device is an STM32.
            let krate = if p.board_file.to_string_lossy().contains("btt-eddy-usb") {
                "-p kiseki-fw-rp"
            } else {
                "-p kiseki-fw-stm32"
            };
            assert!(
                p.cargo_args.join(" ").contains(krate),
                "{}",
                p.command_line()
            );
        }
    }
    assert!(
        n >= 5,
        "the ender3 fixture, the Ender 3's two and the Trident's two devices: {n}"
    );
}

/// Slice 4: the hash the firmware build script reports for a tool build (the
/// plan's options folded onto the board's base hash, by the one function) is
/// the hash the host expects from the config, for every device of every
/// example printer, from the firmware view and, where the config loads in
/// full, from the full load (the host's path).
#[test]
fn tool_build_hash_is_the_hash_the_host_expects() {
    let dir = repo().join("configs/printers");
    let opts = kiseki_config::LoadOptions {
        board_dirs: vec![
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards"),
        ],
        ..Default::default()
    };
    let mut n = 0;
    let mut full = 0;
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        let path = f.path();
        // Printer configs only: the saved data a hardware session leaves
        // beside one (ignored by the repository) is not a config.
        if path.extension().is_none_or(|e| e != "kdl")
            || path.to_string_lossy().ends_with(".saved-data.kdl")
        {
            continue;
        }
        let view = kiseki_config::PrinterConfig::load_firmware(&path, &opts).unwrap();
        let loaded = kiseki_config::PrinterConfig::load(&path, &opts).ok();
        for (i, d) in view.devices.iter().enumerate() {
            let p = match plan_file(&path, &format!("--device {}", d.name)) {
                Ok(p) => p,
                Err(e) if no_firmware_yet(&path, &e) => continue,
                Err(e) => panic!("{} {}: {e}", path.display(), d.name),
            };
            let board = kiseki_board::Board::load(&p.board_file).unwrap();
            let base = board
                .resolve(&kiseki_board::DeviceChoices {
                    link: Some(p.link.clone()),
                    bootloader: d.choices.bootloader.clone(),
                    flash_kib: d.choices.flash_kib,
                    jumpers: Default::default(),
                })
                .unwrap()
                .build_hash();
            let built = p.options.build_hash(base);
            let want = kiseki_config::firmware_options::expected_build(&view, i);
            assert!(want.derived);
            assert_eq!(built, want.hash, "{} {}", path.display(), d.name);
            assert_ne!(built, want.base);
            // (a device whose only hashed option is its default `log`, the
            // Eddy USB since its bus mode left the options, ksk-i5di, has
            // the no-options hash: a direct build hashes its resolved `log`)
            let mut only_log = kiseki_board::build_options::BuildOptions::empty();
            if let Some(l) = p.options.get(OptionKey::Log) {
                only_log.set(OptionKey::Log, l);
            }
            if p.options.shaping_text() != only_log.shaping_text() {
                assert_ne!(built, want.no_options);
            } else {
                assert_eq!(built, want.no_options, "{} {}", path.display(), d.name);
            }
            if let Some(cfg) = &loaded {
                assert_eq!(cfg.expected_build(i), want, "{} {}", path.display(), d.name);
                full += 1;
            }
            n += 1;
        }
    }
    assert!(n >= 5 && full >= 4, "{n} devices, {full} from a full load");
}

/// What both firmware build scripts compute from the options file a plan
/// writes: parse it, resolve the board with the choices it states
/// (`build_options::device_choices`), `image_build_hash` (no extra
/// features).
fn script_hash(p: &Plan) -> u64 {
    let opts = kiseki_board::build_options::BuildOptions::parse(
        Path::new("/options.kdl"),
        &p.options.render(),
    )
    .unwrap();
    let board = kiseki_board::Board::load(&p.board_file).unwrap();
    let device = board
        .resolve(&kiseki_board::build_options::device_choices(&opts).unwrap())
        .unwrap();
    opts.with_resolved_log(device.mcu.window_kib())
        .unwrap()
        .image_build_hash(device.build_hash(), &[])
}

/// The Ender 3 config with `extra` added to its `eddy` device (RP2040).
fn eddy_with(test: &str, extra: &str) -> PathBuf {
    let src =
        std::fs::read_to_string(repo().join("configs/printers/ender3-skr-mini-eddy.kdl")).unwrap();
    let anchor = "    link \"usb\" id=\"eddy\"\n";
    assert!(src.contains(anchor));
    write(
        test,
        &src.replacen(anchor, &format!("{anchor}{extra}\n"), 1),
    )
}

/// The RP2040 build script resolves the board with the config's
/// `bootloader`, `flash-kib` and `link` (through the options file), as the
/// plan and the host do: the image's hash, the plan's and the host's
/// expectation agree for an eddy device with a non-default bootloader and
/// flash size; a bootloader offset, which the RP2040 image cannot have, is
/// refused by the plan and by the config's expected build (K-622 review
/// finding 1).
#[test]
fn rp2040_overrides_give_the_hash_the_host_expects() {
    let opts = kiseki_config::LoadOptions {
        board_dirs: vec![repo().join("configs/boards")],
        ..Default::default()
    };
    let idx = |view: &kiseki_config::FirmwareView| {
        view.devices.iter().position(|d| d.name == "eddy").unwrap()
    };
    let f = eddy_with(
        "rp-override",
        "    bootloader \"rom\" offset=0\n    flash-kib 1024",
    );
    let p = plan_file(&f, "--device eddy").unwrap();
    assert_eq!(opt(&p, OptionKey::Bootloader), Some("rom@0x0"));
    assert_eq!(opt(&p, OptionKey::FlashKib), Some("1024"));
    let view = kiseki_config::PrinterConfig::load_firmware(&f, &opts).unwrap();
    let want = kiseki_config::firmware_options::expected_build(&view, idx(&view));
    assert!(want.error.is_none(), "{:?}", want.error);
    assert_eq!(p.build_hash, want.hash);
    assert_eq!(script_hash(&p), p.build_hash);
    // The override is in the image's hash (its config half).
    let plain = plan_file(
        &repo().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        "--device eddy",
    )
    .unwrap();
    assert_ne!(p.build_hash, plain.build_hash);
    assert_eq!(p.build_hash >> 32, plain.build_hash >> 32);

    let f = eddy_with("rp-offset", "    bootloader \"katapult\" offset=0x4000");
    let e = plan_file(&f, "--device eddy").unwrap_err();
    assert!(
        e.contains("beginning of flash") && e.contains("0x4000"),
        "{e}"
    );
    let view = kiseki_config::PrinterConfig::load_firmware(&f, &opts).unwrap();
    let want = kiseki_config::firmware_options::expected_build(&view, idx(&view));
    let e = want.error.unwrap();
    assert!(
        e.contains("beginning of flash") && e.contains("p.kdl"),
        "{e}"
    );
}

/// Bench options (`--set`) do not enter the shaping text (a config never
/// names them); each one that changes the image adds its own term on top
/// (`BuildOptions::image_build_hash`), in the plan's hash as in the hash the
/// build script computes from the options file the plan writes, so a bench
/// image never matches a config's expectation and `flash --elf` with the
/// same `--set` expects exactly the hash the image carries (review of
/// ksk-uxyw, finding 2).
#[test]
fn bench_options_enter_the_plan_hash_as_the_build_script_computes_it() {
    let f = skr("benchhash", "    link \"usb\" id=\"my-skr\"", "");
    let plain = plan_file(&f, "--device main").unwrap();
    let bench = plan_file(
        &f,
        "--device main --set test-pwm-outputs=PB1 --set steps-per-tick-limit=12",
    )
    .unwrap();
    assert_eq!(plain.options.shaping_text(), bench.options.shaping_text());
    assert_eq!(plain.options.build_hash(1), bench.options.build_hash(1));
    assert!(!plain.options.shaping_text().contains("board"));
    assert!(!plain.options.shaping_text().contains("device-id"));
    assert!(!plain.options.shaping_text().contains("link"));
    // What `fw/*/build.rs` computes: parse the options file, resolve the
    // board with its link, `image_build_hash` with the extra features.
    let script = |p: &Plan, features: &[&str]| {
        let opts = kiseki_board::build_options::BuildOptions::parse(
            Path::new("/options.kdl"),
            &p.options.render(),
        )
        .unwrap();
        let board = kiseki_board::Board::load(&p.board_file).unwrap();
        let device = board
            .resolve(&kiseki_board::build_options::device_choices(&opts).unwrap())
            .unwrap();
        let features: Vec<String> = features.iter().map(|s| s.to_string()).collect();
        opts.image_build_hash(device.build_hash(), &features)
    };
    assert_eq!(script(&plain, &[]), plain.build_hash);
    let mut seen = vec![plain.build_hash];
    for (set, features) in [
        ("--set test-pwm-outputs=PB1", ""),
        ("--set test-neopixel=PB1", ""),
        ("--set steps-per-tick-limit=12", ""),
        ("--set boot-marker=PB1", ""),
        ("--set motors-only=1", ""),
        (
            "--set step-mirror=PB5,PB8,PB9 --features bench-stream",
            "bench-stream",
        ),
        (
            "--set test-pwm-outputs=PB1 --set steps-per-tick-limit=12",
            "",
        ),
    ] {
        let p = plan_file(&f, &format!("--device main {set}")).unwrap();
        let fs: Vec<&str> = features.split(',').filter(|s| !s.is_empty()).collect();
        assert_eq!(script(&p, &fs), p.build_hash, "{set}");
        assert!(!seen.contains(&p.build_hash), "{set}: hash not its own");
        seen.push(p.build_hash);
    }
    // The bench options that change no byte of an image stay out.
    for set in [
        "--set allow-placeholder=1",
        "--set opt-level=z",
        "--set size-budget-pct=95",
    ] {
        let p = plan_file(&f, &format!("--device main {set}")).unwrap();
        assert_eq!(p.build_hash, plain.build_hash, "{set}");
    }
    assert_eq!(
        kiseki_board::build_options::IMAGE_BENCH_OPTIONS.len(),
        6,
        "a new bench option that changes the image: add it to the loop above"
    );
}

/// `--board-dir DIR` finds a board the way `ks-printer --board-dir` does
/// (finding 9).
#[test]
fn boards_flag_adds_a_board_directory() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-boards-flag");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("mine")).unwrap();
    std::fs::copy(
        repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
        dir.join("mine/my-skr.board.kdl"),
    )
    .unwrap();
    let cfg = dir.join("p.kdl");
    std::fs::write(
        &cfg,
        "format-version 1\ndevice \"main\" board=\"my-skr\" {\n    link \"usb\" id=\"x\"\n}\n",
    )
    .unwrap();
    let e = plan_of(&cfg.display().to_string()).unwrap_err();
    assert!(e.contains("my-skr"), "{e}");
    let p = plan_of(&format!(
        "{} --board-dir {}",
        cfg.display(),
        dir.join("mine").display()
    ))
    .unwrap();
    assert!(
        p.board_file.ends_with("mine/my-skr.board.kdl"),
        "{:?}",
        p.board_file
    );
    let e = plan_of("btt-skr-mini-e3-v3.0 --board --board-dir /x").unwrap_err();
    assert!(e.contains("--board-dir"), "{e}");
}

/// A derived board found through `--board-dir` (finding 1): the tool and
/// `Board::load` (what the firmware build script runs) resolve it alike, the
/// plan hands the build script the resolved board FILE, and where the file
/// was found changes neither the build hash nor the options that shape the
/// image (the `board` option is outside the hash).
#[test]
fn a_derived_board_found_by_board_dir_builds_and_its_location_is_not_in_the_hash() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-derived");
    let _ = std::fs::remove_dir_all(&dir);
    let base = repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl");
    let derived = "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n vendor \"V\"\n revision \"1\"\n}\n";
    for sub in ["one", "two", "lonely"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for sub in ["one", "two"] {
        std::fs::copy(&base, dir.join(sub).join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
        std::fs::write(dir.join(sub).join("mine.board.kdl"), derived).unwrap();
    }
    // A derived board whose base is NOT beside it.
    std::fs::write(dir.join("lonely/mine.board.kdl"), derived).unwrap();
    let cfg = dir.join("p.kdl");
    std::fs::write(
        &cfg,
        "format-version 1\ndevice \"main\" board=\"mine\" {\n    link \"usb\" id=\"x\"\n}\n",
    )
    .unwrap();
    let plan = |sub: &str| {
        plan_of(&format!(
            "{} --board-dir {}",
            cfg.display(),
            dir.join(sub).display()
        ))
    };
    let (a, b) = (plan("one").unwrap(), plan("two").unwrap());
    // The build script gets the resolved file, which `Board::load` loads.
    for (p, sub) in [(&a, "one"), (&b, "two")] {
        assert_eq!(p.board_file, dir.join(sub).join("mine.board.kdl"));
        assert_eq!(
            opt(p, OptionKey::Board).unwrap(),
            std::fs::canonicalize(&p.board_file)
                .unwrap()
                .display()
                .to_string()
        );
        let b = kiseki_board::Board::load(&p.board_file).unwrap();
        assert_eq!(b.id, p.board_id);
    }
    // Same content, other place: same hash and same hash-relevant options.
    assert_eq!(a.build_hash, b.build_hash);
    assert_eq!(a.options.shaping_text(), b.options.shaping_text());
    // Neither beside the derived file nor in the search: refused, naming
    // the directories looked in.
    let e = plan("lonely").unwrap_err();
    assert!(e.contains("base board") && e.contains("lonely"), "{e}");
    assert!(kiseki_board::Board::load(dir.join("lonely/mine.board.kdl")).is_err());
}

/// The plan of a config on a derived board, with cargo's target directory
/// in the test's own directory.
fn plan_in(cfg: &Path, target: &Path, dirs: &[&Path]) -> Result<Plan, String> {
    let mut v = vec!["plan".to_string(), cfg.display().to_string()];
    for d in dirs {
        v.push("--board-dir".into());
        v.push(d.display().to_string());
    }
    let w = Where {
        target_dir: Some(target.to_path_buf()),
        ..at()
    };
    plan::plan(&parse(&v)?, &w)
}

/// A derived board whose base comes from the board search, not from beside
/// it: the build script (which looks beside only) gets the merged board,
/// written by the build under the target directory, which loads to the
/// same board, so the image's build hash is the one of the same board kept
/// beside its base. The saved-image key names the merged file, so another
/// base found gives another key.
#[test]
fn a_derived_board_with_its_base_in_the_search_builds_from_its_merged_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-derived-merged");
    let _ = std::fs::remove_dir_all(&dir);
    let skr_file = "btt-skr-mini-e3-v3.0.board.kdl";
    let base = repo().join("configs/boards").join(skr_file);
    let shipped = repo().join("configs/boards");
    let derived =
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n}\n";
    for sub in ["together", "lonely", "over", "target"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::copy(&base, dir.join("together").join(skr_file)).unwrap();
    std::fs::write(dir.join("together/mine.board.kdl"), derived).unwrap();
    std::fs::write(dir.join("lonely/mine.board.kdl"), derived).unwrap();
    let over = std::fs::read_to_string(&base)
        .unwrap()
        .replace("revision \"3.0\"", "revision \"9\"");
    std::fs::write(dir.join("over").join(skr_file), over).unwrap();
    let cfg = dir.join("p.kdl");
    std::fs::write(
        &cfg,
        "format-version 1\ndevice \"main\" board=\"mine\" {\n    link \"usb\" id=\"x\"\n}\n",
    )
    .unwrap();
    let target = dir.join("target");
    let together = plan_in(&cfg, &target, &[&dir.join("together")]).unwrap();
    assert_eq!(together.board_text, None);
    assert_eq!(together.board_file, dir.join("together/mine.board.kdl"));
    let lonely = plan_in(&cfg, &target, &[&dir.join("lonely"), &shipped]).unwrap();
    // The merged copy: under the target directory, named by its id, not
    // written by `plan`.
    let text = lonely.board_text.clone().unwrap();
    assert!(!text.contains("\nbased-on "), "{text}");
    assert!(
        lonely
            .board_file
            .starts_with(target.join("kiseki-build/boards"))
    );
    assert!(lonely.board_file.ends_with("mine.board.kdl"));
    assert!(!lonely.board_file.exists());
    assert_eq!(
        lonely.board_source.as_deref(),
        Some(dir.join("lonely/mine.board.kdl").as_path())
    );
    assert_eq!(
        opt(&lonely, OptionKey::Board).unwrap(),
        lonely.board_file.display().to_string()
    );
    assert!(
        lonely.describe().contains("merged:   "),
        "{}",
        lonely.describe()
    );
    // The line says the cause: a base found only through the search.
    assert!(
        lonely
            .describe()
            .contains("because a base is found only through the board search"),
        "{}",
        lonely.describe()
    );
    assert!(lonely.describe().contains(&format!(
        "({})",
        dir.join("lonely/mine.board.kdl").display()
    )));
    // Same board, same image identity as the same text beside its base.
    assert_eq!(lonely.build_hash, together.build_hash);
    assert_eq!(
        lonely.options.shaping_text(),
        together.options.shaping_text()
    );
    // The build writes it, and the build script's load of it is that board.
    kiseki_fwbuild::run::write_options(&lonely).unwrap();
    let flat = kiseki_board::Board::load(&lonely.board_file).unwrap();
    let host = kiseki_board::Board::load(dir.join("together/mine.board.kdl")).unwrap();
    assert_eq!(flat.hash(), host.hash());
    assert_eq!(flat.id, "mine");
    // The saved-image key names the merged file alone.
    let key = kiseki_fwbuild::saved::key("src", &lonely).unwrap();
    let lines: Vec<&str> = key
        .lines()
        .filter(|l| l.starts_with("board-file "))
        .collect();
    assert_eq!(lines.len(), 1, "{key}");
    assert!(lines[0].starts_with("board-file mine.board.kdl "), "{key}");
    let together_key = kiseki_fwbuild::saved::key("src", &together).unwrap();
    assert_eq!(
        together_key
            .lines()
            .filter(|l| l.starts_with("board-file "))
            .count(),
        2
    );
    // An override of the base earlier in the search: another board, another
    // merged file, another key (a saved image of the old base is not taken).
    let overridden = plan_in(
        &cfg,
        &target,
        &[&dir.join("over"), &dir.join("lonely"), &shipped],
    )
    .unwrap();
    assert!(
        overridden
            .board_text
            .as_deref()
            .unwrap()
            .contains("revision \"9\"")
    );
    assert_ne!(overridden.board_file, lonely.board_file);
    assert_ne!(overridden.build_hash, lonely.build_hash);
    assert_ne!(kiseki_fwbuild::saved::key("src", &overridden).unwrap(), key);
    // A base beside the board overridden through the search: merged too,
    // since the build script would take the one beside.
    let beside_over = plan_in(&cfg, &target, &[&dir.join("over"), &dir.join("together")]).unwrap();
    assert!(beside_over.board_text.is_some());
    assert!(
        beside_over
            .describe()
            .contains("because a base beside the file is replaced by a file of its id earlier"),
        "{}",
        beside_over.describe()
    );
    assert_eq!(beside_over.build_hash, overridden.build_hash);
    assert!(
        beside_over
            .sources
            .iter()
            .any(|l| l.contains("also exists in")),
        "{:?}",
        beside_over.sources
    );
    // Built on another machine: the request carries the merged file alone,
    // and the desktop plans the same image from it.
    let req = kiseki_fwbuild::remote::make_request(
        &[("main".to_string(), Ok(lonely.clone()))],
        "src",
        "checkout",
        "p.kdl",
    )
    .unwrap();
    assert_eq!(req.boards.len(), 1);
    assert!(req.boards.keys().all(|k| k.ends_with("/mine.board.kdl")));
    let desk = Where {
        target_dir: Some(dir.join("desk")),
        ..at()
    };
    let dps = kiseki_fwbuild::remote::plan_request(&req, "src", "checkout", &desk).unwrap();
    assert_eq!(dps[0].plan.build_hash, lonely.build_hash);
    assert_eq!(dps[0].plan.board_text, None);
}

/// A board id present in two searched directories: `plan` says which file
/// is used and which one is shadowed (finding 4).
#[test]
fn print_notes_a_shadowed_board() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-shadow");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("mine")).unwrap();
    let skr = repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl");
    std::fs::copy(&skr, dir.join("mine/btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    std::fs::copy(&skr, dir.join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let cfg = dir.join("p.kdl");
    std::fs::write(
        &cfg,
        "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"x\"\n}\n",
    )
    .unwrap();
    let p = plan_of(&format!(
        "{} --board-dir {}",
        cfg.display(),
        dir.join("mine").display()
    ))
    .unwrap();
    let t = p.describe();
    assert!(t.contains("also exists in") && t.contains("using"), "{t}");
    // Explicit directories that are not directories are refused (finding 3).
    let e = plan_of(&format!(
        "{} --board-dir {}",
        cfg.display(),
        dir.join("missing").display()
    ))
    .unwrap_err();
    assert!(
        e.contains("--board-dir") && e.contains("does not exist"),
        "{e}"
    );
    let e = plan_of(&format!(
        "{} --include-dir {}",
        cfg.display(),
        cfg.display()
    ))
    .unwrap_err();
    assert!(
        e.contains("--include-dir") && e.contains("not a directory"),
        "{e}"
    );
}

/// `flash`: the device's ids, chip, bootloader and link reach the flash
/// step; the method follows the board's bootloader unless overridden.
#[test]
fn flash_facts_and_plan_from_the_config() {
    use kiseki_flash::{ExitKind, Finding, Method};
    let p = skr(
        "flashfacts",
        "link \"usb\" id=\"skr-new\" previous-id=\"skr-old\"",
        "",
    );
    let plan = plan_file(&p, "").unwrap();
    assert_eq!(plan.flash.device.as_deref(), Some("main"));
    assert_eq!(plan.flash.id.as_deref(), Some("skr-new"));
    assert_eq!(plan.flash.previous_id.as_deref(), Some("skr-old"));
    assert_eq!(plan.flash.chip, "STM32G0B1RE");
    assert_eq!(plan.flash.bootloader, "katapult");
    assert_eq!(plan.flash.link_kind, "usb");
    let a = parse(
        &format!(
            "flash {} --flash-method probe-rs --probe 1366:0101 --force-release --accept-unknown-state",
            p.display()
        )
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>(),
    )
    .unwrap();
    let fp = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()).unwrap();
    assert_eq!(fp.method, Method::ProbeRs);
    assert!(fp.request.force_release);
    assert!(fp.request.accept_unknown_state);
    assert!(
        fp.describe()
            .contains("state unknown: proceed after the warning (--accept-unknown-state)")
    );
    assert!(
        fp.describe().contains("b32 0x1fff7590 3"),
        "{}",
        fp.describe()
    );
    assert_eq!(
        fp.finding,
        Finding::ById {
            id: "skr-new".into(),
            previous: Some("skr-old".into())
        }
    );
    assert_eq!(fp.target.build_hash, plan.build_hash);
    assert_eq!(fp.target.elf, plan.elf);
    assert!(fp.describe().contains("--probe 1366:0101"));
    // The firmware-change tiers (K-622): refused without the flags,
    // named in the plan; each flag is a flash flag;
    // --allow-firmware-mismatch is not one.
    assert!(
        fp.describe()
            .contains("another link kind refused (--allow-link-change)")
            && fp.describe().contains("refused (--force-firmware-change)"),
        "{}",
        fp.describe()
    );
    let flags = |extra: &str| {
        parse(
            &format!("flash {} {extra}", p.display())
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    };
    let a = flags("--allow-link-change --force-firmware-change").unwrap();
    let fp = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()).unwrap();
    assert!(fp.request.allow_link_change && fp.request.force_firmware_change);
    assert!(
        fp.describe()
            .contains("goes on after a warning (--force-firmware-change)"),
        "{}",
        fp.describe()
    );
    let e = flags("--allow-firmware-mismatch").unwrap_err();
    assert!(
        e.contains("unexpected argument '--allow-firmware-mismatch'"),
        "{e}"
    );
    let e = parse(&[p.display().to_string(), "--allow-link-change".into()]).unwrap_err();
    assert!(
        e.contains("unexpected argument '--allow-link-change'"),
        "{e}"
    );
    // Without the override: Katapult over USB (slice 2), from the board
    // file's bootloader and offset.
    assert_eq!(plan.flash.app_start, 0x0800_2000);
    assert_eq!(plan.flash.flash_end, 0x0808_0000);
    let a = parse(&["flash".into(), p.display().to_string()]).unwrap();
    let fp = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()).unwrap();
    assert_eq!(fp.method, Method::Katapult);
    let d = fp.describe();
    assert!(
        d.contains("method        katapult (bootloader katapult, USB link)"),
        "{d}"
    );
    assert!(d.contains("SAME USB port path"), "{d}");
    assert!(d.contains("from 0x08002000"), "{d}");
    // --dead-board does not apply to Katapult
    let a = parse(&[
        "flash".into(),
        p.display().to_string(),
        "--dead-board".into(),
    ])
    .unwrap();
    let e = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    // `bootloader "none"` on the device: probe-rs by itself.
    let p = skr(
        "flashnone",
        "link \"usb\" id=\"skr\"\nbootloader \"none\"",
        "",
    );
    let plan = plan_file(&p, "").unwrap();
    assert_eq!(plan.flash.bootloader, "none");
    let a = parse(&["flash".into(), p.display().to_string()]).unwrap();
    assert_eq!(
        kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap())
            .unwrap()
            .method,
        Method::ProbeRs
    );
}

#[test]
fn flash_flags_are_checked() {
    let p = skr("flashflags", "link \"usb\" id=\"skr\"", "");
    let f = p.display().to_string();
    let e = |cmd: &str, rest: &str| {
        let mut v = vec![cmd.to_string(), f.clone()];
        v.extend(rest.split_whitespace().map(str::to_string));
        parse(&v).unwrap_err()
    };
    assert!(e("build", "--port /dev/ttyACM0").contains("unexpected argument '--port'"));
    assert!(e("clippy", "--yes").contains("unexpected argument '--yes'"));
    assert!(
        e("flash", "--flash-method dfu")
            .contains("[possible values: probe-rs, katapult, rp2040-rom]")
    );
    assert!(e("flash", "--uuid 1").contains("unexpected argument '--uuid'"));
    assert!(e("flash", "--katapult-uuid 12345").contains("12 hex digits"));
    assert!(e("build", "--katapult-uuid 90a4ae022dfc").contains("unexpected argument"));
    assert!(e("plan", "--usb-path 1-1").contains("unexpected argument '--usb-path'"));
    assert!(e("flash", "--flash-only x").contains("unexpected argument '--flash-only'"));
    assert!(e("flash", "--yes=1").contains("unexpected value '1' for '--yes'"));
}

/// The writable flash window is one fact (`Mcu::window_end_kib`): for every
/// shipped board with a bootloader, the plan's flash end, the `flash
/// --dry-run` text (and so the flash step's `Target`) and the logging default
/// all follow it (ksk-b7tb).
#[test]
fn the_writable_window_is_the_same_in_plan_print_and_flash_target() {
    let mut n = 0;
    for f in std::fs::read_dir(repo().join("configs/boards"))
        .unwrap()
        .flatten()
    {
        let path = f.path();
        let Some(id) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".board.kdl"))
        else {
            continue;
        };
        // Abstract base files have no `mcu` node.
        let Ok(board) = kiseki_board::Board::load(&path) else {
            continue;
        };
        if matches!(board.mcu.bootloader, kiseki_board::model::Bootloader::None) {
            continue;
        }
        let plan = match plan_of(&format!("{id} --board")) {
            Ok(p) => p,
            // Boards whose chip has no firmware crate yet cannot be planned,
            // nor the SV06 ACE main board (its drivers' lines are not built
            // on the STM32F4).
            Err(e)
                if e.contains("has no firmware crate")
                    || (id == "sovol-sv06-ace-main" && e.contains("a driver on its own line")) =>
            {
                continue;
            }
            Err(e) => panic!("{id}: {e}"),
        };
        n += 1;
        let end = 0x0800_0000 + board.mcu.window_end_kib() * 1024;
        assert_eq!(plan.flash.flash_end, end, "{id}");
        assert_eq!(
            plan.flash.app_start,
            0x0800_0000 + board.mcu.app_offset(),
            "{id}"
        );
        let target = kiseki_fwbuild::flash::target(&plan);
        assert_eq!(target.flash_end, end, "{id}");
        let a = parse(&["flash".into(), id.into(), "--board".into()]).unwrap();
        if let Ok(fp) = kiseki_fwbuild::flash::plan(&plan, a.flash.as_ref().unwrap()) {
            assert!(
                fp.describe().contains(&format!("end before {end:#010x}")),
                "{id}: {}",
                fp.describe()
            );
        }
        assert_eq!(
            opt(&plan, OptionKey::Log),
            Some(if board.mcu.window_kib() > 128 {
                "on"
            } else {
                "off"
            }),
            "{id}"
        );
    }
    assert!(n >= 2, "{n} boards checked");
    // The H723 behind Katapult: the chip's flash after the offset, 384 KiB,
    // flashed to 0x08020000..0x08080000, logging on (user decision
    // 2026-12-05).
    let h =
        kiseki_board::Board::load(repo().join("configs/boards/btt-octopus-v1.1-h723.board.kdl"))
            .unwrap();
    assert_eq!((h.mcu.window_end_kib(), h.mcu.window_kib()), (512, 384));
    let p = plan_of("btt-octopus-v1.1-h723 --board").unwrap();
    assert_eq!(p.flash.flash_end, 0x0808_0000);
    assert_eq!(opt(&p, OptionKey::Log), Some("on"));
}

/// `flash-size=` on a `bootloader` node is refused, in the config as in a
/// board file (removed by the user decision of 2026-12-05: the window is
/// the chip's flash).
#[test]
fn a_bootloader_flash_size_is_refused() {
    let v: Vec<String> = [
        "btt-octopus-v1.1-h723",
        "--board",
        "--config-node",
        "bootloader \"katapult\" offset=0x20000 flash-size=0x80000",
    ]
    .map(String::from)
    .to_vec();
    let e = plan::plan(&parse(&v).unwrap(), &at()).unwrap_err();
    assert!(e.contains("flash-size"), "{e}");
}

/// `bridge "can"`: `can-bridge` is derived
/// from the config, in printer-config and board mode alike, for the chip
/// the bridge firmware exists for (the STM32H723); any other chip is
/// refused with the firmware build scripts' own reason (so no image claims
/// a bridge it lacks).
#[test]
fn a_bridge_is_derived_on_the_h723_and_h750_and_refused_elsewhere() {
    let f = write(
        "bridge",
        "format-version 1\ndevice \"main\" board=\"btt-manta-m8p-v2.0\" {\n    link \"usb\" id=\"manta\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::CanBridge), Some("can"));
    assert!(p.sources.iter().any(|s| s.starts_with("can-bridge")));
    // Board mode goes through the same derivation.
    let board = |id: &str| {
        let v: Vec<String> = [
            id,
            "--board",
            "--config-node",
            r#"bridge "can" interface="can0""#,
        ]
        .map(str::to_string)
        .to_vec();
        parse(&v).and_then(|a| plan::plan(&a, &at()))
    };
    let p = board("btt-manta-m8p-v2.0").unwrap();
    assert_eq!(opt(&p, OptionKey::CanBridge), Some("can"));
    // A G0 board: the chip has no bridge firmware.
    let f = write(
        "bridge-g0",
        "format-version 1\ndevice \"main\" board=\"btt-ebb36-v1.2\" {\n    link \"usb\" id=\"e\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("STM32H723, STM32H743 and STM32H750 only"), "{e}");
    // The Sovol Zero's H750 (ksk-px0s): its FDCAN1 link bridged, from a
    // config and in board mode.
    let f = write(
        "bridge-h750",
        "format-version 1\ndevice \"main\" board=\"sovol-zero-main\" {\n    link \"usb\" id=\"z\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(opt(&p, OptionKey::CanBridge), Some("can"));
    let p = board("sovol-zero-main").unwrap();
    assert_eq!(opt(&p, OptionKey::CanBridge), Some("can"));
}

/// K-650: `step-output "precise-dma"` reaches the build on an STM32H7
/// (the Sovol Zero's H750) and is refused on the G0, with the
/// precise-ring hint; the removed `precise-interrupt` is refused on the H7
/// as everywhere, with the same hint.
#[test]
fn precise_dma_is_an_h7_option() {
    // The Sovol Zero config: the option is its main board's default.
    let zero = std::fs::read_to_string(repo().join("configs/printers/sovol-zero.kdl")).unwrap();
    assert!(zero.contains("firmware { step-output \"precise-dma\"; }"));
    let with = |value: &str| {
        zero.replacen(
            "firmware { step-output \"precise-dma\"; }",
            &format!("firmware {{ step-output \"{value}\"; }}"),
            1,
        )
    };
    let f = write("precise-dma-h750", &with("precise-dma"));
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::StepOutput), Some("precise-dma"));
    let f = write("precise-interrupt-h750", &with("precise-interrupt"));
    let e = plan_file(&f, "--device main").unwrap_err();
    assert!(
        e.contains("`step-output \"precise-interrupt\"` is removed") && e.contains("precise-ring"),
        "{e}"
    );
    // The Ender 3's SKR Mini (STM32G0B1).
    let ender = std::fs::read_to_string(repo().join("configs/printers/ender3-skr-mini-eddy.kdl"))
        .unwrap()
        .replacen(
            "device \"main\" board=\"btt-skr-mini-e3-v3.0\" {",
            "device \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    firmware { step-output \"precise-dma\"; }",
            1,
        );
    assert!(ender.contains("precise-dma"));
    let f = write("precise-dma-g0", &ender);
    let e = plan_file(&f, "--device main").unwrap_err();
    assert!(
        e.contains("built for the STM32H7 only") && e.contains("precise-ring"),
        "{e}"
    );
}

/// `step-output "precise-ring"` reaches the build on an STM32G0 (the
/// Ender 3's SKR Mini), an STM32H7 (the Sovol Zero's H750) and an
/// STM32F103 (the Zero's toolhead).
#[test]
fn precise_ring_is_an_stm32_option() {
    let ender = std::fs::read_to_string(repo().join("configs/printers/ender3-skr-mini-eddy.kdl"))
        .unwrap()
        .replacen(
            "device \"main\" board=\"btt-skr-mini-e3-v3.0\" {",
            "device \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    firmware { step-output \"precise-ring\"; }",
            1,
        );
    assert!(ender.contains("precise-ring"));
    let f = write("precise-ring-g0", &ender);
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::StepOutput), Some("precise-ring"));
    let zero = std::fs::read_to_string(repo().join("configs/printers/sovol-zero.kdl"))
        .unwrap()
        .replacen(
            "firmware { step-output \"precise-dma\"; }",
            "firmware { step-output \"precise-ring\"; }",
            1,
        );
    assert!(zero.contains("precise-ring"));
    let f = write("precise-ring-h750", &zero);
    let p = plan_file(&f, "--device main").unwrap();
    assert_eq!(opt(&p, OptionKey::StepOutput), Some("precise-ring"));
    let tool = zero.replacen(
        "device \"toolhead\" board=\"sovol-zero-toolhead\" {",
        "device \"toolhead\" board=\"sovol-zero-toolhead\" {\n    firmware { step-output \"precise-ring\"; }",
        1,
    );
    assert_ne!(tool, zero);
    // The STM32F103 toolhead plans it too (every STM32 family builds the
    // ring; whether the image fits its RAM is the link's check).
    let f = write("precise-ring-f103", &tool);
    let p = plan_file(&f, "--device toolhead").unwrap();
    assert_eq!(opt(&p, OptionKey::StepOutput), Some("precise-ring"));
}

/// `step-output "precise-pio"` on the SKR Pico: planned for a printer's
/// image as for a bench image; refused on a device without motors (the
/// Eddy USB) and on an STM32 board.
#[test]
fn precise_pio_for_printers_and_bench_images() {
    let run = |extra: &[&str]| {
        let mut v: Vec<String> = [
            "plan",
            "--board",
            "btt-skr-pico-v1.0",
            "--config-node",
            "firmware { step-output \"precise-pio\"; }",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.extend(extra.iter().map(|s| s.to_string()));
        plan::plan(&parse(&v)?, &at())
    };
    for extra in [
        &[][..],
        &["--set", "motors-only=1"],
        &["--set", "motors-only=1", "--features", "bench-stream"],
    ] {
        let p = run(extra).unwrap();
        assert_eq!(
            opt(&p, OptionKey::StepOutput),
            Some("precise-pio"),
            "{extra:?}"
        );
    }
    let refused = |board: &str| {
        let v: Vec<String> = [
            "plan",
            "--board",
            board,
            "--config-node",
            "firmware { step-output \"precise-pio\"; }",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        plan::plan(&parse(&v).unwrap(), &at()).unwrap_err()
    };
    let e = refused("btt-eddy-usb");
    assert!(e.contains("drives no motor"), "{e}");
    let e = refused("btt-skr-mini-e3-v3.0");
    assert!(e.contains("built for the RP2040 only"), "{e}");
    // A board the PIO program cannot drive is refused by the plan, as by
    // the config check and the firmware build: an active-low STEP pin, a
    // fifth stepper (counted on the board, used or not).
    let real =
        std::fs::read_to_string(repo().join("configs/boards/btt-skr-pico-v1.0.board.kdl")).unwrap();
    let low = real.replacen("step \"GPIO11\" ", "step \"GPIO11\" active-low=#true ", 1);
    assert_ne!(low, real);
    let mut five: String = real
        .lines()
        .filter(|l| !l.starts_with("pwm-output \"FAN"))
        .collect::<Vec<_>>()
        .join("\n");
    five.push_str(
        "\nstepper \"E1\" connector=\"E1\" {\n    step \"GPIO17\"\n    dir \"GPIO18\"\n    enable \"GPIO20\" active-low=#true\n}\n",
    );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-precise-pio-boards");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (id, text, want) in [
        (
            "skr-pico-al",
            &low,
            "board skr-pico-al has an active-low STEP pin (stepper `X`), which the PIO program \
             does not drive",
        ),
        (
            "skr-pico-5",
            &five,
            "board skr-pico-5 has 5 steppers, more than 4 (one PIO0 state machine each, used \
             or not)",
        ),
    ] {
        let f = dir.join(format!("{id}.board.kdl"));
        std::fs::write(&f, text).unwrap();
        let f = f.to_string_lossy().into_owned();
        let e = refused(&f);
        assert!(e.contains(want), "{id}: {e}");
        // `burst` on the same board plans.
        let v: Vec<String> = ["plan", "--board", f.as_str()]
            .iter()
            .map(|s| s.to_string())
            .collect();
        plan::plan(&parse(&v).unwrap(), &at()).unwrap_or_else(|e| panic!("{id} burst: {e}"));
    }
}

/// ksk-pirk: an STM32F103 USB image (the build-check fixture board, no
/// real board): planned as a USB link flashed by Katapult over USB from
/// 0x0800_2000; a CAN bridge beside it is refused for the shared packet
/// SRAM.
#[test]
fn an_f103_usb_device_is_planned_and_a_bridge_beside_it_refused() {
    let v = |nodes: &[&str]| {
        let mut v: Vec<String> = vec![
            "fw/test-configs/boards/stm32f103-usb-check.board.kdl".into(),
            "--board".into(),
        ];
        for n in nodes {
            v.push("--config-node".into());
            v.push((*n).into());
        }
        plan::plan(&parse(&v).unwrap(), &at())
    };
    let p = v(&[
        "link \"usb\" id=\"f1\"",
        "firmware { status-pin \"PC13\"; }",
    ])
    .unwrap();
    assert_eq!(p.link, "usb");
    assert_eq!(p.flash.link_kind, "usb");
    assert_eq!(p.flash.bootloader, "katapult");
    assert_eq!(p.flash.app_start, 0x0800_2000);
    let e = v(&[
        "link \"usb\"",
        "bridge \"can\" interface=\"can0\"",
        "firmware { status-pin \"PC13\"; }",
    ])
    .unwrap_err();
    assert!(e.contains("512-byte packet SRAM"), "{e}");
}

/// The flash method the daemon's Setup page names for a device
/// (`kiseki_printer::setup_firmware::methods`, written again there since
/// the daemon does not link the flasher) is `ks-fw`'s own choice
/// (`kiseki_flash::choose_method`): for every shipped board in board mode,
/// and for every device of the shipped printer configs.
#[test]
fn the_daemons_flash_method_is_ks_fws_choice() {
    use kiseki_flash::{LinkClass as FlashLink, Method};
    use kiseki_printer::setup_firmware;
    let ks_fw = |p: &Plan| -> Option<String> {
        let t = kiseki_fwbuild::flash::target(p);
        match kiseki_flash::choose_method(&t, None) {
            // The daemon holds a UART device's port while it runs it: the
            // Setup page names no method, `ks-fw flash` runs with the
            // daemon stopped.
            Ok((Method::Katapult, _)) if t.link == FlashLink::Uart => None,
            Ok((Method::Katapult, _)) => Some(
                match t.link {
                    FlashLink::Can => "katapult-can",
                    _ => "katapult-usb",
                }
                .into(),
            ),
            Ok((m, _)) => Some(m.name().into()),
            Err(_) => None,
        }
    };
    let auto = |v: &[kiseki_api::setup_firmware::FlashMethod]| -> Option<String> {
        v.iter().find(|m| m.auto).map(|m| m.id.clone())
    };
    let mut checked = 0;
    // Every shipped board, in board mode.
    for e in std::fs::read_dir(repo().join("configs/boards")).unwrap() {
        let name = e.unwrap().file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".board.kdl") else {
            continue;
        };
        let Ok(p) = plan_of(&format!("{id} --board")) else {
            continue; // no firmware crate for its chip
        };
        let f = &p.flash;
        let link = match f.link_kind {
            "can" => kiseki_config::LinkClass::Can,
            "uart" => kiseki_config::LinkClass::Uart,
            _ => kiseki_config::LinkClass::Usb,
        };
        let (m, _) = setup_firmware::methods(&f.bootloader, link, &f.chip, f.rp2040, false);
        assert_eq!(auto(&m), ks_fw(&p), "board {id}");
        checked += 1;
    }
    // Every device of the shipped printer configs.
    for dir in ["configs/printers", "configs/machines"] {
        for e in std::fs::read_dir(repo().join(dir)).unwrap() {
            let path = e.unwrap().path();
            let n = path.file_name().unwrap().to_string_lossy().into_owned();
            if !n.ends_with(".kdl") || n.ends_with(".board.kdl") {
                continue;
            }
            let opts = kiseki_config::LoadOptions {
                board_dirs: vec![repo().join("configs/boards")],
                include_dirs: vec![repo().join("configs")],
                ..Default::default()
            };
            let Ok(cfg) = kiseki_config::PrinterConfig::load(&path, &opts) else {
                continue;
            };
            let devices = setup_firmware::devices(&cfg, &Default::default(), None);
            for d in devices.iter().filter(|d| !d.simulated) {
                let Ok(p) = plan_of(&format!("{} --device {}", path.display(), d.name)) else {
                    continue;
                };
                assert_eq!(auto(&d.methods), ks_fw(&p), "{n} device {}", d.name);
                checked += 1;
            }
        }
    }
    assert!(checked >= 20, "only {checked} boards and devices compared");
}

/// A board file given alone (board mode) finds its base in its own
/// directory, then in the shipped boards; one based on a shipped board
/// builds from its merged file with the hash of the same text beside its
/// base.
#[test]
fn board_mode_finds_a_shipped_base() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-board-mode-base");
    let _ = std::fs::remove_dir_all(&dir);
    let skr_file = "btt-skr-mini-e3-v3.0.board.kdl";
    let derived =
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n}\n";
    for sub in ["together", "lonely"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        std::fs::write(dir.join(sub).join("mine.board.kdl"), derived).unwrap();
    }
    std::fs::copy(
        repo().join("configs/boards").join(skr_file),
        dir.join("together").join(skr_file),
    )
    .unwrap();
    let together = plan_of(&format!(
        "plan {} --board",
        dir.join("together/mine.board.kdl").display()
    ))
    .unwrap();
    let lonely = plan_of(&format!(
        "plan {} --board",
        dir.join("lonely/mine.board.kdl").display()
    ))
    .unwrap();
    assert_eq!(together.board_text, None);
    assert!(lonely.board_text.is_some());
    assert_eq!(lonely.build_hash, together.build_hash);
}

/// An override of a shipped board based on its own id is merged, and the
/// `merged:` line names that cause, not a base from the search.
#[test]
fn the_merged_line_names_a_self_named_override() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fwbuild-self-override");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("mine")).unwrap();
    std::fs::create_dir_all(dir.join("target")).unwrap();
    std::fs::write(
        dir.join("mine/btt-skr-mini-e3-v3.0.board.kdl"),
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n revision \"9\"\n}\n",
    )
    .unwrap();
    let cfg = dir.join("p.kdl");
    std::fs::write(
        &cfg,
        "format-version 1\ndevice \"main\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"x\"\n}\n",
    )
    .unwrap();
    let p = plan_in(
        &cfg,
        &dir.join("target"),
        &[&dir.join("mine"), &repo().join("configs/boards")],
    )
    .unwrap();
    let d = p.describe();
    assert!(d.contains("merged:   "), "{d}");
    assert!(
        d.contains("because the board is based on its own id"),
        "{d}"
    );
    assert!(!d.contains("a base comes from the board search"), "{d}");
}
