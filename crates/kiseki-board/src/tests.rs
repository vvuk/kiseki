// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

fn boards_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards")
}

/// A fresh scratch directory holding the given `(file name, text)` pairs.
fn dir_with(files: &[(&str, &str)]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "kiseki-board-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (name, text) in files {
        std::fs::write(d.join(name), text).unwrap();
    }
    d
}

const MINI: &str = r#"
format-version 1
board {
    name "Test board"
    vendor "Test"
    revision "1"
}
mcu "STM32G0B1RE" {
    hse-hz 8_000_000
    bootloader "sd-card" offset=0x2000
    flash-kib 512
}
link "usb" { usb dp="PA12" dm="PA11"; }
uart-bus "TMC" peripheral="USART4" tx="PC10" rx="PC11"
stepper "X" connector="XM" {
    step "PB13"; dir "PB12"; enable "PB14" active-low=#true
    driver "tmc2209" {
        uart-bus "TMC" address=0
        sense-ohm 0.11
        diag "PC0" jumper="X-DIAG"
    }
}
input "X-STOP" pin="PC0" external-pull="up" filter="rc"
heater "HE0" pin="PC8" connector="E0" active-low=#false
pwm-output "FAN0" pin="PC6" active-low=#false
header "EXP1" {
    pin 1 power="5V"
    pin 2 gnd=#true
    pin 8 "PA9" label="TX1"
}
jumper "X-DIAG" connects="X.diag" to="X-STOP"
"#;

const LINUX: &str = r#"
format-version 1
board {
    name "Test host"
    vendor "Test"
    revision "1"
}
mcu "linux"
link "process" { process; }
spi-bus "SPI" peripheral="spidev1"
accelerometer "A" kind="lis2dw12" spi-bus="SPI" cs="CS0"
"#;

/// A board that is the Linux host: a process link, a spidev bus, a chip
/// select in place of a pin, and nothing of a microcontroller.
#[test]
fn a_linux_host_board_loads_and_mixes_with_no_microcontroller() {
    let b = load_text(LINUX).unwrap();
    assert!(b.mcu.is_linux());
    assert_eq!(b.links[0].kind, LinkKind::Process);
    assert_eq!(b.buses[0].kind, BusKind::Spidev { number: 1 });
    let d = b.resolve(&DeviceChoices::default()).unwrap();
    assert_eq!(d.build_hash(), d.build_hash());
    let refused = |from: &str, to: &str, want: &str| {
        assert!(LINUX.contains(from), "{from}");
        let e = errors(&LINUX.replace(from, to));
        assert!(e.iter().any(|d| d.message.contains(want)), "{to}: {e:?}");
    };
    refused(
        "mcu \"linux\"",
        "mcu \"linux\" { flash-kib 64; }",
        "takes no `flash-kib`",
    );
    refused(
        "{ process; }",
        "{ usb dp=\"PA12\" dm=\"PA11\"; }",
        "has only a `process` link",
    );
    refused(
        "\"spidev1\"",
        "\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"",
        "peripheral=\"spidev<number>\"",
    );
    refused("\"spidev1\"", "\"spidev1\" sck=\"PA5\"", "takes no `sck=`");
    for bad in ["spidev", "spidev01", "spidev256", "spidevX"] {
        refused(
            "\"spidev1\"",
            &format!("\"{bad}\""),
            "a spidev bus is `spidev<number>`",
        );
    }
    refused("\"CS0\"", "\"PA4\"", "`CS<number>`");
    refused("\"CS0\"", "\"CS10\"", "not a well-formed MCU pin");
    refused(
        "mcu",
        "input \"I\" pin=\"CS1\" external-pull=\"none\"\nmcu",
        "accelerometers only",
    );
    assert_eq!(b.spidev_node("A"), Some("/dev/spidev1.0".into()));
    // A chip select is its bus's: CS0 of another bus is another sensor.
    let more = |bus: &str, cs: &str| {
        format!(
            "{LINUX}spi-bus \"S2\" peripheral=\"{bus}\"\naccelerometer \"B\" kind=\"adxl345\" spi-bus=\"{cs}\" cs=\"CS0\"\n"
        )
    };
    let two = load_text(&more("spidev0", "S2")).unwrap();
    assert_eq!(two.spidev_node("B"), Some("/dev/spidev0.0".into()));
    let e = errors(&more("spidev1", "S2"));
    assert!(
        e.iter().any(|d| d.message.contains("is declared twice")),
        "{e:?}"
    );
    let e = errors(&more("spidev0", "SPI"));
    assert!(
        e.iter().any(|d| d.message.contains("already has a sensor")),
        "{e:?}"
    );
    // And the other way round.
    let on_mcu = |line: &str, want: &str| {
        let e = errors(&format!("{MINI}\n{line}\n"));
        assert!(e.iter().any(|d| d.message.contains(want)), "{line}: {e:?}");
    };
    on_mcu("link \"p\" { process; }", "is a `process` link: it is for");
    on_mcu(
        "spi-bus \"S\" peripheral=\"spidev0\"",
        "is a spidev bus: it is for",
    );
    on_mcu(
        "input \"I\" pin=\"CS1\" external-pull=\"none\"",
        "is a spidev chip select",
    );
}

fn load_text(text: &str) -> Result<Board, Error> {
    let d = dir_with(&[("t.board.kdl", text)]);
    Board::load(d.join("t.board.kdl"))
}

/// Loads `text` and returns the error messages, panicking if it loads.
fn errors(text: &str) -> Vec<Diagnostic> {
    match load_text(text) {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.0,
    }
}

fn has(errs: &[Diagnostic], needle: &str) -> bool {
    errs.iter().any(|d| d.message.contains(needle))
}

#[test]
fn shipped_boards_load() {
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert_eq!(skr.id, "btt-skr-mini-e3-v3.0");
    assert_eq!(skr.mcu.chip, "STM32G0B1RE");
    assert_eq!(skr.mcu.flash_kib, 512);
    assert_eq!(skr.mcu.app_offset(), 0x2000);
    assert_eq!(skr.mcu.hse_hz, Some(8_000_000));
    assert_eq!(skr.links[0].name, "usb");
    assert_eq!(skr.status_led().unwrap().1.pin.as_str(), "PD8");
    let ebb = Board::load(boards_dir().join("btt-ebb36-v1.2.board.kdl")).unwrap();
    assert_eq!(ebb.mcu.flash_kib, 128);
    assert_eq!(ebb.links[0].name, "can");
    assert_ne!(skr.hash(), ebb.hash());
}

#[test]
fn lookup_references() {
    let b = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert!(matches!(b.lookup("X").unwrap(), Target::Resource(r) if r.name == "X"));
    assert_eq!(b.lookup("EXP1.8").unwrap().pin().unwrap().as_str(), "PA9");
    assert_eq!(b.lookup("X.diag").unwrap().pin().unwrap().as_str(), "PC0");
    assert_eq!(b.lookup("HE0").unwrap().pin().unwrap().as_str(), "PC8");
    assert_eq!(
        b.lookup("@PB9").unwrap(),
        Target::RawPin(Pin::parse("PB9").unwrap())
    );
    assert!(b.lookup("EXP1.1").unwrap().pin().is_none()); // power pin
    assert!(b.lookup("NOPE").is_err());
    assert!(b.lookup("EXP1.99").is_err());
    assert!(b.lookup("X.bogus").is_err());
    assert!(b.lookup("HE0.x").is_err());
    assert!(b.lookup("@PZ1").is_err());
}

#[test]
fn pin_syntax() {
    for ok in ["PA0", "PC15", "PK9"] {
        assert!(Pin::parse(ok).is_some(), "{ok}");
    }
    for bad in ["", "PA", "PA16", "PA01", "pa1", "PL1", "A1", "PA1x"] {
        assert!(Pin::parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn mini_loads() {
    let b = load_text(MINI).unwrap();
    assert_eq!(b.id, "t");
    assert_eq!(b.resources.len(), 5);
}

// ------------------------------------------------------------------ based-on

const DERIVED: &str = r#"
format-version 1
based-on "base"
board {
    name "Derived"
    vendor "Test"
    revision "2"
}
heater "HE0" pin="PC9" active-low=#false
neopixel "RGB" pin="PA8"
remove "pwm-output" "FAN0"
"#;

#[test]
fn based_on_merge_add_remove() {
    let d = dir_with(&[("base.board.kdl", MINI), ("derived.board.kdl", DERIVED)]);
    let b = Board::load(d.join("derived.board.kdl")).unwrap();
    assert_eq!(b.id, "derived");
    assert_eq!(b.info.name, "Derived");
    // Merged: the pin replaced, connector= kept from the base.
    match &b.resource("HE0").unwrap().kind {
        ResourceKind::Heater(h) => {
            assert_eq!(h.pin.as_str(), "PC9");
            assert_eq!(h.connector.as_deref(), Some("E0"));
        }
        k => panic!("{k:?}"),
    }
    assert!(b.resource("RGB").is_some());
    assert!(b.resource("FAN0").is_none());
    assert!(b.resource("X").is_some()); // inherited
    assert_eq!(b.mcu.flash_kib, 512); // mcu inherited
    // A merged node keeps its position, added nodes go last.
    let names: Vec<&str> = b.resources.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["X", "X-STOP", "HE0", "EXP1", "RGB"]);
    // Origins point at the file that first defined the node.
    assert!(
        b.origin("heater", "HE0")
            .unwrap()
            .file
            .ends_with("base.board.kdl")
    );
    assert!(
        b.origin("neopixel", "RGB")
            .unwrap()
            .file
            .ends_with("derived.board.kdl")
    );
    assert!(
        b.origin("stepper", "X")
            .unwrap()
            .file
            .ends_with("base.board.kdl")
    );
    // The files `load` reads: the board, then its base.
    assert_eq!(
        Board::files(d.join("derived.board.kdl")).unwrap(),
        [d.join("derived.board.kdl"), d.join("base.board.kdl")]
    );
    assert_eq!(
        Board::files(d.join("base.board.kdl")).unwrap(),
        [d.join("base.board.kdl")]
    );
    std::fs::remove_file(d.join("base.board.kdl")).unwrap();
    assert!(Board::files(d.join("derived.board.kdl")).is_err());
}

/// `depends-on` in a board file: the same rule as in a printer config
/// (K-864).
#[test]
fn based_on_depends_on() {
    let text = DERIVED.replace(
        "heater \"HE0\" pin=\"PC9\" active-low=#false",
        "heater \"HE0\" pin=\"PC9\" active-low=#false { depends-on heater \"HE0\" }\nneopixel \"RGB2\" pin=\"PA9\" { depends-on heater \"HE9\" }",
    );
    assert!(text.contains("RGB2"), "DERIVED changed");
    let d = dir_with(&[("base.board.kdl", MINI), ("derived.board.kdl", &text)]);
    let b = Board::load(d.join("derived.board.kdl")).unwrap();
    match &b.resource("HE0").unwrap().kind {
        ResourceKind::Heater(h) => assert_eq!(h.pin.as_str(), "PC9"),
        k => panic!("{k:?}"),
    }
    assert!(b.resource("RGB2").is_none());
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
    assert!(
        b.warnings[0]
            .message
            .contains("depends on `heater \"HE9\"`")
            && b.warnings[0]
                .help
                .as_deref()
                .unwrap_or("")
                .contains("did you mean `HE0`?"),
        "{:?}",
        b.warnings
    );
}

#[test]
fn based_on_bad_remove() {
    let text = DERIVED.replace(
        r#"remove "pwm-output" "FAN0""#,
        r#"remove "pwm-output" "FAN9""#,
    );
    let d = dir_with(&[("base.board.kdl", MINI), ("derived.board.kdl", &text)]);
    let e = Board::load(d.join("derived.board.kdl")).unwrap_err().0;
    assert!(has(&e, "cannot remove pwm-output \"FAN9\""), "{e:?}");
    assert!(e[0].file.ends_with("derived.board.kdl"));
    assert_eq!(e[0].location.unwrap().0, 11);
}

#[test]
fn based_on_cycle_and_missing_base() {
    let a = MINI.replace("format-version 1", "format-version 1\nbased-on \"b\"");
    let b = MINI.replace("format-version 1", "format-version 1\nbased-on \"a\"");
    let d = dir_with(&[("a.board.kdl", &a), ("b.board.kdl", &b)]);
    let e = Board::load(d.join("a.board.kdl")).unwrap_err().0;
    assert!(has(&e, "cycle: a -> b -> a"), "{e:?}");
    let selfref = MINI.replace("format-version 1", "format-version 1\nbased-on \"t\"");
    assert!(has(&errors(&selfref), "cycle"));
    let missing = MINI.replace("format-version 1", "format-version 1\nbased-on \"nope\"");
    assert!(has(&errors(&missing), "base board `nope` not found"));
}

#[test]
fn based_on_rules() {
    let late = MINI.replace("pwm-output \"FAN0\"", "based-on \"x\"\npwm-output \"FAN0\"");
    assert!(has(&errors(&late), "must come before"));
    // A remove of the file's own node: a warning, the node gone.
    let own = format!("{MINI}\nremove \"pwm-output\" \"FAN0\"\n");
    let b = load_text(&own).unwrap();
    assert!(b.resource("FAN0").is_none());
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
    assert!(
        b.warnings[0]
            .message
            .contains("which this file defined above")
    );
    let no_base = format!("{MINI}\nremove \"pwm-output\" \"FAN9\"\n");
    assert!(has(&errors(&no_base), "cannot remove pwm-output \"FAN9\""));
    let bad_type = format!("{MINI}\nremove \"mcu\" \"x\"\n");
    assert!(has(&errors(&bad_type), "`mcu` is not named here"));
    // A singleton is removable: the board then has no `mcu`.
    let no_mcu = format!("{MINI}\nremove mcu\n");
    assert!(has(&errors(&no_mcu), "missing `mcu` node"));
}

// ------------------------------------------------------------------ validation

/// The board resource kind was `fan` before it became the generic
/// `pwm-output` (ksk-m0d6): the old keyword is an error, with a hint, and
/// no alias.
#[test]
fn old_fan_keyword_is_an_error() {
    let text = MINI.replace(r#"pwm-output "FAN0""#, r#"fan "FAN0""#);
    let e = errors(&text);
    assert!(has(&e, "unknown node `fan`"), "{e:?}");
    assert!(
        e[0].help
            .as_deref()
            .is_some_and(|h| h.contains("`pwm-output`")),
        "{e:?}"
    );
    let text = DERIVED.replace(r#"remove "pwm-output""#, r#"remove "fan""#);
    let d = dir_with(&[("base.board.kdl", MINI), ("derived.board.kdl", &text)]);
    let e = Board::load(d.join("derived.board.kdl"))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("cannot remove nodes of type `fan`")
            && e.contains("`pwm-output`s")
            && e.contains("remove pwm-output \"<name>\""),
        "{e}"
    );
}

#[test]
fn unknown_node_and_property_have_locations() {
    let e = errors(&format!("{MINI}heatr \"HB\" pin=\"PC9\"\n"));
    assert!(has(&e, "unknown node `heatr`"));
    let line = MINI.lines().count() + 1;
    assert_eq!(e[0].location, Some((line, 1)));
    let text = MINI.replace(
        r#"pwm-output "FAN0" pin="PC6" active-low=#false"#,
        r#"pwm-output "FAN0" pin="PC6" active-low=#false colour="red""#,
    );
    let e = errors(&text);
    assert!(has(&e, "unknown property `colour` on `pwm-output`"));
    assert!(
        e[0].help
            .as_ref()
            .unwrap()
            .contains("pin, connector, active-low")
    );
    let (l, c) = e[0].location.unwrap();
    let at: String = text
        .lines()
        .nth(l - 1)
        .unwrap()
        .chars()
        .skip(c - 1)
        .collect();
    assert!(at.trim_start().starts_with("colour"), "{at}");
    assert!(has(
        &errors(&MINI.replace("sense-ohm 0.11", "sense-ohms 0.11")),
        "unknown node `sense-ohms` in `driver`"
    ));
    assert!(has(
        &errors(&MINI.replace("filter=\"rc\"", "filter=\"lc\"")),
        "unknown value \"lc\""
    ));
    assert!(has(
        &errors(&MINI.replace("tmc2209", "tmc9999")),
        "unknown value \"tmc9999\""
    ));
}

#[test]
fn syntax_error_reported() {
    let e = errors(&MINI.replace("flash-kib 512", "flash-kib 512 {"));
    assert!(has(&e, "KDL v2 syntax"), "{e:?}");
    // KDL v1 booleans are not v2.
    assert!(!errors(&MINI.replace("#true", "true")).is_empty());
}

#[test]
fn file_and_board_node_rules() {
    let d = dir_with(&[("t.kdl", MINI)]);
    let e = Board::load(d.join("t.kdl")).unwrap_err().0;
    assert!(has(&e, "named `<id>.board.kdl`"));
    assert!(has(
        &errors(&MINI.replace("board {", "board \"t\" {")),
        "`board` takes no arguments"
    ));
    // Written twice in one file, a node merges (K-863).
    let two = format!("{MINI}board {{\n name \"a\"\n}}\n");
    assert_eq!(load_text(&two).unwrap().info.name, "a");
    let none = MINI.replace("board {", "/-board {");
    assert!(has(&errors(&none), "missing `board` node"));
    assert!(has(
        &errors(&MINI.replace("revision \"1\"", "")),
        "needs a `revision` child"
    ));
    assert!(has(
        &errors(&MINI.replace("format-version 1", "")),
        "missing `format-version`"
    ));
    assert!(has(
        &errors(&MINI.replace("format-version 1", "format-version 2")),
        "unsupported format-version"
    ));
}

#[test]
fn mcu_rules() {
    assert!(has(
        &errors(&MINI.replace("flash-kib 512", "")),
        "`mcu` needs `flash-kib`"
    ));
    assert!(has(
        &errors(&MINI.replace("offset=0x2000", "offset=0x80000")),
        "not below the flash size"
    ));
    assert!(has(
        &errors(&MINI.replace(
            "bootloader \"sd-card\" offset=0x2000",
            "bootloader \"sd-card\""
        )),
        "needs `offset=`"
    ));
    let e = errors(&MINI.replace("bootloader \"sd-card\" offset=0x2000", ""));
    let d = e
        .iter()
        .find(|d| d.message == "`mcu` needs `bootloader`")
        .unwrap();
    // The help says what each answer means (a blank board leaves it out).
    let h = d.help.as_deref().unwrap();
    assert!(
        h.contains("as the board ships") && h.contains("overwrites"),
        "{h}"
    );
    let b = load_text(&MINI.replace(
        "bootloader \"sd-card\" offset=0x2000",
        "bootloader \"none\"",
    ))
    .unwrap();
    assert_eq!(b.mcu.app_offset(), 0);
    assert!(has(
        &errors(&MINI.replace("link \"usb\" { usb dp=\"PA12\" dm=\"PA11\"; }", "")),
        "at least one `link`"
    ));
}

#[test]
fn pin_conflicts() {
    // Without the jumper, X.diag and X-STOP collide on PC0.
    let e = errors(
        &MINI
            .replace("jumper \"X-DIAG\" connects=\"X.diag\" to=\"X-STOP\"", "")
            .replace(" jumper=\"X-DIAG\"", ""),
    );
    assert!(has(&e, "MCU pin PC0 is used by X.diag and X-STOP"), "{e:?}");
    // Two plain resources on one pin.
    assert!(has(
        &errors(&MINI.replace("pin=\"PC6\"", "pin=\"PC8\"")),
        "MCU pin PC8 is used by HE0 and FAN0"
    ));
    // A header pin is an alias and never conflicts.
    load_text(&MINI.replace("\"PA9\" label", "\"PC8\" label")).unwrap();
    // A `shared` node declares a fixed shared path.
    let shared = format!(
        "{}shared \"S\" connects=\"HE0\" to=\"@PC8\"\n",
        MINI.replace("pin=\"PC6\"", "pin=\"PC8\"")
    );
    load_text(&shared).unwrap();
    // A shared path joins one pin, not two.
    assert!(has(
        &errors(&format!(
            "{MINI}shared \"S\" connects=\"HE0\" to=\"FAN0\"\n"
        )),
        "a shared path is one MCU pin"
    ));
}

#[test]
fn references_resolve() {
    assert!(has(
        &errors(&MINI.replace("uart-bus \"TMC\" address=0", "uart-bus \"TMX\" address=0")),
        "no uart-bus named `TMX`"
    ));
    assert!(has(
        &errors(&MINI.replace("jumper=\"X-DIAG\"", "jumper=\"Y-DIAG\"")),
        "no jumper named `Y-DIAG`"
    ));
    assert!(has(
        &errors(&MINI.replace("to=\"X-STOP\"", "to=\"Q-STOP\"")),
        "no resource named `Q-STOP`"
    ));
    assert!(has(
        &errors(&MINI.replace("to=\"X-STOP\"", "to=\"X\"")),
        "is not a single pin"
    ));
    let sd = format!(
        "{MINI}spi-bus \"SPI1\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"\nsd-card \"SD\" spi-bus=\"SPI1\" cs=\"PA4\" detect=\"HE0\"\n"
    );
    assert!(has(&errors(&sd), "detect=`HE0` is not an `input`"));
    assert!(has(
        &errors(&sd.replace("spi-bus=\"SPI1\" cs", "spi-bus=\"SPI2\" cs")),
        "no spi-bus named `SPI2`"
    ));
}

#[test]
fn bad_values() {
    assert!(has(
        &errors(&MINI.replace("\"PB13\"", "\"PB16\"")),
        "`PB16` is not a well-formed MCU pin"
    ));
    assert!(has(
        &errors(&MINI.replace("pin=\"PC6\"", "pin=6")),
        "expected a string"
    ));
    assert!(has(
        &errors(&MINI.replace("address=0", "address=300")),
        "out of range"
    ));
    assert!(has(
        &errors(&MINI.replace("pwm-output \"FAN0\"", "pwm-output \"FAN.0\"")),
        "invalid name `FAN.0`"
    ));
    assert!(has(
        &errors(&MINI.replace("pwm-output \"FAN0\"", "pwm-output \"HE0\"")),
        "name `HE0` is used twice: heater \"HE0\" at"
    ));
    assert!(has(
        &errors(&MINI.replace("pin 2 gnd=#true", "pin 2")),
        "needs exactly one of"
    ));
}

// ------------------------------------------------------------------ hash

#[test]
fn hash_ignores_formatting() {
    let h = load_text(MINI).unwrap().hash();
    let reformatted = MINI
        .replace("8_000_000", "8000000")
        .replace("offset=0x2000", "offset=8192")
        .replace("    ", "\t")
        .replace(
            "pin=\"PC8\" connector=\"E0\"",
            "connector=\"E0\" /* swapped */ pin=\"PC8\"",
        )
        .replace("format-version 1", "// a comment\nformat-version 1\n\n");
    assert_eq!(load_text(&reformatted).unwrap().hash(), h);
}

#[test]
fn hash_changes_with_facts() {
    let h = load_text(MINI).unwrap().hash();
    for (a, b) in [
        ("\"PC8\"", "\"PC9\""),
        ("sense-ohm 0.11", "sense-ohm 0.1"),
        ("revision \"1\"", "revision \"2\""),
        ("flash-kib 512", "flash-kib 256"),
        ("enable \"PB14\" active-low=#true", "enable \"PB14\""),
    ] {
        assert_ne!(
            load_text(&MINI.replace(a, b)).unwrap().hash(),
            h,
            "{a} -> {b}"
        );
    }
}

#[test]
fn hash_is_over_resolved_model() {
    let d = dir_with(&[
        ("base.board.kdl", MINI),
        (
            "derived.board.kdl",
            r#"
format-version 1
based-on "base"
board {
    name "Test board"
    vendor "Test"
    revision "1"
}
"#,
        ),
        ("base2.board.kdl", MINI),
    ]);
    let derived = Board::load(d.join("derived.board.kdl")).unwrap();
    let flat = Board::load(d.join("base2.board.kdl")).unwrap();
    // Same facts, different ids: the id is part of the hash.
    assert_ne!(derived.hash(), flat.hash());
    let mut renamed = flat.clone();
    renamed.id = "derived".into();
    assert_eq!(derived.hash(), renamed.hash());
}

// ------------------------------------------------------------------ device instance

const TWO_LINKS: &str = "link \"can\" { can \"FDCAN1\" rx=\"PA11\" tx=\"PA12\"; }\n";

#[test]
fn links_may_share_pins() {
    let b = load_text(&format!("{MINI}{TWO_LINKS}")).unwrap();
    // Link vs. non-link overlap is still an error.
    let bad = format!("{MINI}output \"O\" pin=\"PA11\"\n");
    assert!(has(
        &errors(&bad),
        "MCU pin PA11 is used by link `usb` dm and O"
    ));
    let usb = b.resolve(&DeviceChoices::default()).unwrap();
    assert_eq!(usb.link.name, "usb");
    assert!(usb.reserved_pins.contains(&Pin::parse("PA11").unwrap()));
    let can = b
        .resolve(&DeviceChoices {
            link: Some("can".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(can.link.name, "can");
    assert!(can.reserved_pins.contains(&Pin::parse("PC0").unwrap()));
    assert!(!can.reserved_pins.contains(&Pin::parse("PA9").unwrap())); // header only
}

#[test]
fn device_choices() {
    let b = load_text(&format!("{MINI}{TWO_LINKS}")).unwrap();
    let mut c = DeviceChoices {
        link: Some("tft".into()),
        ..Default::default()
    };
    assert!(b.resolve(&c).unwrap_err().contains("no link `tft`"));
    c.link = None;
    c.bootloader = Some(model::Bootloader::None);
    c.flash_kib = Some(256);
    let d = b.resolve(&c).unwrap();
    assert_eq!((d.mcu.app_offset(), d.mcu.flash_kib), (0, 256));
    c.bootloader = Some(model::Bootloader::Kind {
        kind: "can".into(),
        offset: 0x40000,
    });
    assert!(b.resolve(&c).unwrap_err().contains("not below"));
    c.bootloader = None;
    c.jumpers.insert("X-DIAG".into(), false);
    assert!(!b.resolve(&c).unwrap().jumpers["X-DIAG"]);
    c.jumpers.insert("NOPE".into(), true);
    assert!(b.resolve(&c).unwrap_err().contains("no jumper `NOPE`"));
}

#[test]
fn jumper_shorthand() {
    assert_eq!(
        parse_jumper_setting("jumper \"X-DIAG\" on").unwrap(),
        ("X-DIAG".into(), true)
    );
    assert_eq!(
        parse_jumper_setting("jumper \"X-DIAG\" off").unwrap(),
        ("X-DIAG".into(), false)
    );
    assert_eq!(
        parse_jumper_setting("jumper \"X-DIAG\" fitted=#true").unwrap(),
        ("X-DIAG".into(), true)
    );
    assert!(
        parse_jumper_setting("jumper \"X-DIAG\" on fitted=#false")
            .unwrap_err()
            .contains("not both")
    );
    assert!(parse_jumper_setting("jumper \"X-DIAG\" maybe").is_err());
    assert!(parse_jumper_setting("jumper \"X-DIAG\"").is_err());
}

// ------------------------------------------------------------------ review fixes

#[test]
fn flash_layout_checked() {
    assert!(has(
        &errors(&MINI.replace("offset=0x2000", "offset=0x2001")),
        "not a multiple of 0x800"
    ));
    assert!(has(
        &errors(&MINI.replace("flash-kib 512", "flash-kib 4194304")),
        "out of range"
    ));
    assert!(has(
        &errors(&MINI.replace("flash-kib 512", "flash-kib 0")),
        "out of range"
    ));
    let b = load_text(MINI).unwrap();
    let mut c = DeviceChoices {
        flash_kib: Some(4_194_304),
        ..Default::default()
    };
    assert!(b.resolve(&c).unwrap_err().contains("out of range"));
    c.flash_kib = None;
    c.bootloader = Some(model::Bootloader::Kind {
        kind: "sd-card".into(),
        offset: 0x2001,
    });
    assert!(b.resolve(&c).unwrap_err().contains("not a multiple"));
}

#[test]
fn positive_values() {
    for v in ["0", "-0.1", "0.0", "#nan", "#inf"] {
        let e = errors(&MINI.replace("sense-ohm 0.11", &format!("sense-ohm {v}")));
        assert!(has(&e, "sense-ohm must be a positive number"), "{v}: {e:?}");
    }
    assert!(has(
        &errors(&MINI.replace("hse-hz 8_000_000", "hse-hz 0")),
        "must be positive"
    ));
    let th = format!("{MINI}thermistor \"TH0\" pin=\"PA0\" pullup-ohm=0\n");
    assert!(has(&errors(&th), "must be positive"));
    assert!(has(
        &errors(&th.replace("pullup-ohm=0", "pullup-ohm=-5")),
        "out of range"
    ));
    let thj = format!(
        "{MINI}thermistor \"TH0\" pin=\"PA0\" pullup-ohm=4700 {{ jumper \"J\" pullup-ohm=0; }}\n"
    );
    assert!(has(&errors(&thj), "must be positive"));
}

#[test]
fn tmc_addresses() {
    assert!(has(
        &errors(&MINI.replace("address=0", "address=4")),
        "TMC2209 address 4 is not 0..=3"
    ));
    let y = "stepper \"Y\" connector=\"YM\" {\n step \"PB10\"; dir \"PB2\"; enable \"PB11\"\n driver \"tmc2209\" { uart-bus \"TMC\" address=0; }\n}\n";
    assert!(has(
        &errors(&format!("{MINI}{y}")),
        "address 0 on uart-bus `TMC` is already used by `X`"
    ));
    load_text(&format!("{MINI}{}", y.replace("address=0", "address=1"))).unwrap();
}

#[test]
fn based_on_must_be_plain_id() {
    for bad in [
        "../base",
        "/abs/base",
        "sub/base",
        "a\\\\b",
        "..",
        "base.board.kdl",
        "",
    ] {
        let t = MINI.replace(
            "format-version 1",
            &format!("format-version 1\nbased-on \"{bad}\""),
        );
        assert!(
            has(&errors(&t), "is not a plain board id") || bad.is_empty(),
            "{bad}"
        );
    }
}

#[test]
fn joins_and_jumper_names() {
    let same = MINI.replace("to=\"X-STOP\"", "to=\"X.diag\"");
    assert!(has(&errors(&same), "connects `X.diag` to itself"));
    let clash = format!(
        "{MINI}thermistor \"TH0\" pin=\"PA0\" pullup-ohm=4700 {{ jumper \"X-DIAG\" pullup-ohm=2200; }}\n"
    );
    assert!(has(
        &errors(&clash),
        "jumper name `X-DIAG` is declared twice"
    ));
}

#[test]
fn duplicate_properties() {
    let e = errors(&MINI.replace(
        "pwm-output \"FAN0\" pin=\"PC6\"",
        "pwm-output \"FAN0\" pin=\"PC6\" pin=\"PC7\"",
    ));
    assert!(has(&e, "duplicate property `pin`"), "{e:?}");
    assert!(
        parse_jumper_setting("jumper \"X\" fitted=#true fitted=#false")
            .unwrap_err()
            .contains("duplicate property")
    );
}

#[test]
fn missing_base_shows_current_dir() {
    assert_eq!(show_dir(Path::new("")), ".");
    let d = dir_with(&[(
        "t.board.kdl",
        &MINI.replace("format-version 1", "format-version 1\nbased-on \"nope\""),
    )]);
    let e = Board::load_with_search_path(d.join("t.board.kdl"), &[PathBuf::new()])
        .unwrap_err()
        .0;
    assert!(has(&e, "in ."), "{e:?}");
}

#[test]
fn deep_nesting_is_an_error() {
    let deep = format!("format-version 1\nboard {}", "{a ".repeat(50_000));
    assert!(has(&errors(&deep), "nesting deeper than"));
    let balanced = format!("{}{}", "a {".repeat(50_000), "}".repeat(50_000));
    assert!(has(&errors(&balanced), "nesting deeper than"));
    let comments = format!("{MINI}{}", "/*".repeat(50_000));
    assert!(has(&errors(&comments), "nesting deeper than"));
    // Braces inside strings and comments do not count.
    load_text(&format!(
        "{MINI}// {}\n/* {} */\n",
        "{".repeat(100),
        "{".repeat(100)
    ))
    .unwrap();
}

// ------------------------------------------------------------------ pulls and the input table

#[test]
fn pull_vocabulary() {
    let b = load_text(&format!(
        "{MINI}input \"P\" pin=\"PC12\" external-pull=\"none\" pull=\"up\"\n\
         header \"H\" {{ pin 1 \"PD2\" pull=\"down\"; pin 2 \"PD3\" external-pull=\"up\"; }}\n"
    ))
    .unwrap();
    let (_, p) = b.inputs().find(|(r, _)| r.name == "P").unwrap();
    assert_eq!((p.external_pull, p.pull), (Pull::None, Pull::Up));
    let (_, x) = b.inputs().next().unwrap();
    assert_eq!((x.external_pull, x.pull), (Pull::Up, Pull::None));
    // Old spelling points at the new property.
    let e = errors(&format!(
        "{MINI}input \"P\" pin=\"PC12\" pull=\"up-external\"\n"
    ));
    assert!(has(&e, "needs the property `external-pull=`"));
    assert!(e.iter().any(|d| {
        d.help
            .as_deref()
            .is_some_and(|h| h.contains("external-pull"))
    }));
    // MCU pull against the board's pull, bad words, pull on a power pin.
    assert!(has(
        &errors(&format!(
            "{MINI}input \"P\" pin=\"PC12\" external-pull=\"up\" pull=\"down\"\n"
        )),
        "MCU pull `down` works against the board's external pull `up`"
    ));
    assert!(has(
        &errors(&format!(
            "{MINI}input \"P\" pin=\"PC12\" external-pull=\"sideways\"\n"
        )),
        "pull `sideways` is not one of none, up, down"
    ));
    assert!(has(
        &errors(&format!(
            "{MINI}header \"H\" {{ pin 1 gnd=#true pull=\"up\"; }}\n"
        )),
        "only signal pins take `pull=`"
    ));
}

#[test]
fn pull_defaults_are_in_the_hash() {
    let a = load_text(&format!("{MINI}header \"H\" {{ pin 1 \"PD2\"; }}\n")).unwrap();
    let b = load_text(&format!(
        "{MINI}header \"H\" {{ pin 1 \"PD2\" pull=\"up\"; }}\n"
    ))
    .unwrap();
    let c = load_text(&format!(
        "{MINI}header \"H\" {{ pin 1 \"PD2\" external-pull=\"up\"; }}\n"
    ))
    .unwrap();
    assert_ne!(a.hash(), b.hash());
    assert_ne!(a.hash(), c.hash());
    assert_ne!(b.hash(), c.hash());
}

#[test]
fn input_table_order_and_free_pins() {
    // EXP1.8 (PA9) is free; a second header aliasing PA9 adds nothing; a
    // header pin on a used pin (PC8 = heater) is left out.
    let b = load_text(&format!(
        "{MINI}{TWO_LINKS}input \"P\" pin=\"PC12\" external-pull=\"none\"\n\
         header \"H\" {{ pin 1 \"PA9\"; pin 2 \"PC8\"; pin 3 \"PD2\" pull=\"up\"; pin 4 \"PA11\"; }}\n"
    ))
    .unwrap();
    let usb = b.resolve(&DeviceChoices::default()).unwrap();
    let names: Vec<String> = usb.input_table().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["X-STOP", "P", "EXP1.8", "H.3"]);
    // PA11 is used by both links, so it is never free.
    let can = b
        .resolve(&DeviceChoices {
            link: Some("can".into()),
            ..Default::default()
        })
        .unwrap();
    let names: Vec<String> = can.input_table().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["X-STOP", "P", "EXP1.8", "H.3"]);
    // References: resource, header pin, alias, raw pin.
    assert_eq!(usb.input_slot("X-STOP").unwrap().0, 0);
    assert_eq!(usb.input_slot("EXP1.8").unwrap().0, 2);
    assert_eq!(usb.input_slot("H.1").unwrap().0, 2);
    let (i, s) = usb.input_slot("@PD2").unwrap();
    assert_eq!((i, s.pull, s.dedicated), (3, Pull::Up, false));
    // Errors.
    let e = |r: &str| usb.input_slot(r).unwrap_err();
    assert!(e("H.2").contains("used on-board"), "{}", e("H.2"));
    assert!(e("@PE7").contains("not broken out"), "{}", e("@PE7"));
    assert!(
        e("HE0").contains("is a heater, not an input"),
        "{}",
        e("HE0")
    );
    assert!(e("X.step").contains("stepper step pin"), "{}", e("X.step"));
    assert!(e("EXP1.1").contains("not a signal pin"), "{}", e("EXP1.1"));
}

#[test]
fn real_boards_input_tables() {
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let d = skr.resolve(&DeviceChoices::default()).unwrap();
    let t = d.input_table();
    assert!(t.len() <= MAX_INPUTS, "{}", t.len());
    let (_, probe) = d.input_slot("Z-PROBE.2").unwrap();
    assert_eq!((probe.pull, probe.external_pull), (Pull::Up, Pull::None));
    assert_eq!(
        d.input_slot("@PC14").unwrap().0,
        d.input_slot("Z-PROBE.2").unwrap().0
    );
    // USB link chosen: the TFT UART pins are free.
    assert!(d.input_slot("TFT.2").is_ok());
    assert!(
        d.input_slot("SPI1.4")
            .unwrap_err()
            .contains("used on-board")
    );
    let ebb = Board::load(boards_dir().join("btt-ebb36-v1.2.board.kdl")).unwrap();
    let d = ebb
        .resolve(&DeviceChoices {
            link: Some("can".into()),
            ..Default::default()
        })
        .unwrap();
    let (_, probe) = d.input_slot("Probe.1").unwrap();
    assert_eq!((probe.pull, probe.external_pull), (Pull::None, Pull::Up));
    assert!(d.input_slot("@PA13").unwrap_err().contains("used on-board"));
}

#[test]
fn build_hash_covers_the_chosen_link() {
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let usb = skr.resolve(&DeviceChoices::default()).unwrap();
    let tft = skr
        .resolve(&DeviceChoices {
            link: Some("tft-uart".into()),
            ..Default::default()
        })
        .unwrap();
    assert_ne!(usb.build_hash(), tft.build_hash());
    assert_ne!(usb.build_hash(), skr.hash());
    // Two links of the same kind still differ by name.
    let b = load_text(&format!(
        "{MINI}link \"usb2\" {{ usb dp=\"PA12\" dm=\"PA11\"; }}\n"
    ))
    .unwrap();
    let a = b.resolve(&DeviceChoices::default()).unwrap();
    let c = b
        .resolve(&DeviceChoices {
            link: Some("usb2".into()),
            ..Default::default()
        })
        .unwrap();
    assert_ne!(a.build_hash(), c.build_hash());
}

/// The must-match word of a device (K-622): the SKR's USB and TFT-UART
/// links share CPU, flash, bootloader and board and differ in link kind;
/// the options never touch the word.
#[test]
fn build_word_is_the_upper_half() {
    use crate::build_word::{Difference, LinkCode, Word, difference};
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let usb = skr.resolve(&DeviceChoices::default()).unwrap();
    let tft = skr
        .resolve(&DeviceChoices {
            link: Some("tft-uart".into()),
            ..Default::default()
        })
        .unwrap();
    let w = Word::decode(usb.build_hash()).unwrap();
    assert_eq!(w, usb.build_word());
    assert_eq!((w.cpu, w.variant, w.link), (2, 5, LinkCode::Usb));
    assert_eq!(
        difference(usb.build_hash(), tft.build_hash()),
        Difference::LinkKind
    );
    let mut o = crate::build_options::BuildOptions::empty();
    o.set(crate::build_options::OptionKey::Watchdog, "off");
    let h = o.image_build_hash(usb.build_hash(), &["watchdog-test".into()]);
    assert_eq!(h >> 32, usb.build_hash() >> 32);
    assert_eq!(difference(usb.build_hash(), h), Difference::Config);
    // The Eddy USB: RP2040, the embassy GENERIC_03h boot2 row.
    let eddy = Board::load(boards_dir().join("btt-eddy-usb.board.kdl")).unwrap();
    let e = eddy
        .resolve(&DeviceChoices::default())
        .unwrap()
        .build_word();
    assert_eq!((e.cpu, e.variant, e.bootloader), (5, 1, 0));
}

/// No two board files of the repo with the same CPU share a board-name hash
/// (K-622: the 8-bit hash would not tell them apart).
#[test]
fn board_name_hashes_do_not_collide_per_cpu() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dirs: Vec<PathBuf> = ["configs/boards", "configs/sim", "fw/test-configs/boards"]
        .iter()
        .map(|d| root.join(d))
        .collect();
    let mut seen: std::collections::BTreeMap<(u8, u8), String> = Default::default();
    let mut n = 0;
    for id in crate::build_word::known_board_ids(&dirs) {
        let Some(path) = dirs
            .iter()
            .map(|d| d.join(format!("{id}{}", crate::FILE_SUFFIX)))
            .find(|p| p.exists())
        else {
            continue;
        };
        // An abstract base (no `mcu`) does not load: no image has its id.
        let Ok(b) = Board::load_with_search_path(&path, &dirs) else {
            continue;
        };
        let Some(cpu) = crate::build_word::cpu_of_chip(&b.mcu.chip) else {
            continue;
        };
        let h = crate::build_word::board_name_hash(cpu.code, &id);
        if let Some(other) = seen.insert((cpu.code, h), id.clone()) {
            panic!(
                "{id} and {other} share board-name hash {h:#04x} on {}",
                cpu.name
            );
        }
        n += 1;
    }
    assert!(n >= 12, "only {n} board files checked");
}

#[test]
fn thermal_pins_are_never_input_slots() {
    // Heater, PWM output and thermistor (ADC) pins are used on-board: no input
    // slot may name them (an input configuration would fight the output
    // driver or the analog divider).
    let b = Board::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
    ))
    .unwrap();
    let d = b.resolve(&DeviceChoices::default()).unwrap();
    let t = d.input_table();
    for p in ["PC9", "PC8", "PC6", "PC7", "PB15", "PA0", "PC4"] {
        assert!(
            !t.iter().any(|s| s.pin.as_str() == p),
            "{p} is an input slot"
        );
        assert!(d.input_slot(&format!("@{p}")).is_err(), "{p}");
    }
    assert_eq!(b.thermal_index("HE0"), Some(1));
    assert_eq!(b.thermal_index("THB"), Some(1));
    assert_eq!(b.thermal_index("X"), None);
}

#[test]
fn power_outputs_need_an_explicit_polarity() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
    ))
    .unwrap()
    .replacen(
        "heater \"HB\" pin=\"PC9\" active-low=#false",
        "heater \"HB\" pin=\"PC9\"",
        1,
    );
    let dir = dir_with(&[("x.board.kdl", &src)]);
    let p = dir.join("x.board.kdl");
    let e = Board::load(&p).unwrap_err().to_string();
    assert!(e.contains("`heater` needs `active-low=`"), "{e}");
}

#[test]
fn octopus_base_is_abstract_and_variants_load() {
    let e = Board::load(boards_dir().join("btt-octopus-v1.1.board.kdl"))
        .unwrap_err()
        .0;
    assert!(has(&e, "missing `mcu` node"), "{e:?}");
    let help = e[0].help.as_deref().unwrap();
    assert!(help.contains("abstract base"), "{help}");
    for v in ["f446", "f429", "f407", "h723"] {
        assert!(help.contains(&format!("`btt-octopus-v1.1-{v}`")), "{help}");
    }
    let mut hashes = Vec::new();
    for (v, chip, off, can) in [
        ("f446", "STM32F446ZE", 0x8000, "CAN1"),
        ("f429", "STM32F429ZG", 0x8000, "CAN1"),
        ("f407", "STM32F407ZE", 0x8000, "CAN1"),
        ("h723", "STM32H723ZE", 0x20000, "FDCAN1"),
    ] {
        let b = Board::load(boards_dir().join(format!("btt-octopus-v1.1-{v}.board.kdl"))).unwrap();
        assert_eq!(b.mcu.chip, chip);
        assert_eq!(b.mcu.app_offset(), off);
        assert_eq!(b.links[0].name, "usb");
        let l = b.links.iter().find(|l| l.name == "can").unwrap();
        assert!(format!("{:?}", l.kind).contains(can), "{:?}", l.kind);
        assert_eq!(b.steppers().count(), 8);
        assert_eq!(
            b.lookup("MOTOR0.comm").unwrap().pin().unwrap().as_str(),
            "PC4"
        );
        assert_eq!(
            b.lookup("MOTOR7.dir").unwrap().pin().unwrap().as_str(),
            "PA14"
        );
        hashes.push(b.hash());
    }
    hashes.dedup();
    assert_eq!(hashes.len(), 4);
}

/// The Manta M8P V2.0 (configs/boards/btt-manta-m8p-v2.0.board.kdl):
/// H723 with a 25 MHz crystal behind Katapult, eight sockets with their
/// own UART lines (DIAG on M1..M6 only), and an input table within the
/// wire's 32 slots on either link.
#[test]
fn manta_m8p_loads() {
    let b = Board::load(boards_dir().join("btt-manta-m8p-v2.0.board.kdl")).unwrap();
    assert_eq!(b.mcu.chip, "STM32H723ZE");
    assert_eq!(b.mcu.hse_hz, Some(25_000_000));
    assert_eq!(b.mcu.app_offset(), 0x20000);
    assert_eq!(b.links[0].name, "usb");
    let l = b.links.iter().find(|l| l.name == "can").unwrap();
    assert!(format!("{:?}", l.kind).contains("FDCAN1"), "{:?}", l.kind);
    assert_eq!(b.steppers().count(), 8);
    let pin = |r: &str| b.lookup(r).unwrap().pin().unwrap().as_str().to_string();
    assert_eq!(pin("M1.comm"), "PC13");
    assert_eq!(pin("M1.enable"), "PC14");
    assert_eq!(pin("M6.diag"), "PC15");
    assert!(b.lookup("M7.diag").is_err());
    assert_eq!(pin("BED"), "PF5");
    assert_eq!(pin("FAN6"), "PA2");
    assert_eq!(pin("TB"), "PB1");
    assert_eq!(b.thermal_index("TH0"), Some(1));
    for link in ["usb", "can"] {
        let d = b
            .resolve(&DeviceChoices {
                link: Some(link.into()),
                ..Default::default()
            })
            .unwrap();
        let t = d.input_table();
        assert!(t.len() <= MAX_INPUTS, "{link}: {}", t.len());
        assert_eq!(d.input_slot("M1-STOP").unwrap().0, 0);
        let (_, probe) = d.input_slot("Probe.1").unwrap();
        assert_eq!((probe.pull, probe.external_pull), (Pull::None, Pull::Up));
        // PD9 (the compute module's GPIO4) is in no node.
        assert!(d.input_slot("@PD9").is_err());
    }
}

#[test]
fn socket_comm_pin_rules() {
    let sock = |body: &str| {
        MINI.replace(
            "driver \"tmc2209\" {\n        uart-bus \"TMC\" address=0\n        sense-ohm 0.11\n",
            &format!("driver \"socket\" {{\n{body}\n"),
        )
    };
    // A dedicated line is a claimed pin.
    let b = load_text(&sock("comm-pin \"PA3\"")).unwrap();
    assert_eq!(b.lookup("X.comm").unwrap().pin().unwrap().as_str(), "PA3");
    assert!(has(&errors(&sock("comm-pin \"PC8\"")), "PC8"));
    assert!(has(
        &errors(&sock("comm-pin \"PA3\"\nsense-ohm 0.11")),
        "module"
    ));
    assert!(has(
        &errors(&sock("uart-bus \"TMC\" address=0")),
        "socket has no `uart-bus`"
    ));
    // Older boards keep their hash: an absent comm-pin is not serialized.
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert!(!serde_json::to_string(&skr).unwrap().contains("comm_pin"));
}

/// A soldered TMC2209 on its own line (ksk-on50): `comm-pin "<pin>"
/// address=`, the address and sense resistor board facts.
#[test]
fn soldered_tmc2209_line_rules() {
    let drv = |body: &str| {
        MINI.replace(
            "driver \"tmc2209\" {\n        uart-bus \"TMC\" address=0\n        sense-ohm 0.11\n",
            &format!("driver {body}\n"),
        )
    };
    let b = load_text(&drv(
        "\"tmc2209\" {\ncomm-pin \"PA3\" address=3\nsense-ohm 0.150",
    ))
    .unwrap();
    let ResourceKind::Stepper(s) = &b.resources.iter().find(|r| r.name == "X").unwrap().kind else {
        panic!()
    };
    let d = s.driver.as_ref().unwrap();
    assert_eq!(
        (
            d.kind,
            d.comm_pin.as_ref().map(|p| p.as_str()),
            d.comm_address,
            d.sense_ohm
        ),
        (DriverKind::Tmc2209, Some("PA3"), Some(3), Some(0.150))
    );
    assert_eq!(b.lookup("X.comm").unwrap().pin().unwrap().as_str(), "PA3");
    for (body, msg) in [
        (
            "\"tmc2209\" {\ncomm-pin \"PA3\"\nsense-ohm 0.15",
            "needs its UART address",
        ),
        (
            "\"tmc2209\" {\ncomm-pin \"PA3\" address=4\nsense-ohm 0.15",
            "0..3",
        ),
        (
            "\"socket\" {\ncomm-pin \"PA3\" address=1",
            "takes no `address=`",
        ),
        (
            "\"tmc2209\" {\ncomm-pin \"PA3\" address=1\nuart-bus \"TMC\" address=0",
            "not both",
        ),
    ] {
        let e = errors(&drv(body));
        assert!(has(&e, msg), "{body}: {e:?}");
    }
    // Older boards keep their hash: an absent address is not serialized.
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert!(
        !serde_json::to_string(&skr)
            .unwrap()
            .contains("comm_address")
    );
}

/// `comm-pin "<pin>" idle=`: the default pull-up, `driven` on a soldered
/// TMC2209's line (in the hash only when driven), refused on a socket and
/// for an unknown value.
#[test]
fn comm_pin_idle_driven() {
    let drv = |body: &str| {
        MINI.replace(
            "driver \"tmc2209\" {\n        uart-bus \"TMC\" address=0\n        sense-ohm 0.11\n",
            &format!("driver {body}\n"),
        )
    };
    let idle = |b: &Board| {
        let ResourceKind::Stepper(s) = &b.resources.iter().find(|r| r.name == "X").unwrap().kind
        else {
            panic!()
        };
        s.driver.as_ref().unwrap().comm_idle
    };
    let plain = load_text(&drv("\"tmc2209\" {\ncomm-pin \"PA3\" address=0")).unwrap();
    let up = load_text(&drv(
        "\"tmc2209\" {\ncomm-pin \"PA3\" address=0 idle=\"pull-up\"",
    ))
    .unwrap();
    let driven = load_text(&drv(
        "\"tmc2209\" {\ncomm-pin \"PA3\" address=0 idle=\"driven\"",
    ))
    .unwrap();
    assert_eq!(idle(&plain), LineIdle::PullUp);
    assert_eq!(idle(&up), LineIdle::PullUp);
    assert_eq!(idle(&driven), LineIdle::Driven);
    // The default is the same board; driven changes the hash.
    assert_eq!(plain.hash(), up.hash());
    assert_ne!(plain.hash(), driven.hash());
    assert!(!serde_json::to_string(&plain).unwrap().contains("comm_idle"));
    for (body, msg) in [
        (
            "\"socket\" {\ncomm-pin \"PA3\" idle=\"driven\"",
            "not a socket's",
        ),
        (
            "\"tmc2209\" {\ncomm-pin \"PA3\" address=0 idle=\"high\"",
            "high",
        ),
    ] {
        let e = errors(&drv(body));
        assert!(has(&e, msg), "{body}: {e:?}");
    }
    // The SV06 ACE main board's four lines are driven.
    let sv06 = Board::load(boards_dir().join("sovol-sv06-ace-main.board.kdl")).unwrap();
    let lines: Vec<_> = sv06
        .steppers()
        .filter_map(|(_, s)| s.driver.as_ref())
        .map(|d| d.comm_idle)
        .collect();
    assert_eq!(lines, vec![LineIdle::Driven; 4]);
}

/// `uart-bus ... { idle .. }`: the default pull-up, `driven` on a
/// single-wire bus (in the hash only when driven), refused on a
/// single-wire-resistor bus and for an unknown value.
#[test]
fn uart_bus_idle_driven() {
    let uart = "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"";
    let single = "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\"";
    let bus = |line: &str, body: &str| MINI.replace(uart, &format!("{line} {{ {body} }}"));
    let idle = |b: &Board| match &b.buses[0].kind {
        BusKind::Uart { idle, .. } => *idle,
        k => panic!("{k:?}"),
    };
    let plain = load_text(&bus(single, "mode \"single-wire\";")).unwrap();
    let up = load_text(&bus(single, "mode \"single-wire\"; idle \"pull-up\";")).unwrap();
    let driven = load_text(&bus(single, "mode \"single-wire\"; idle \"driven\";")).unwrap();
    assert_eq!(idle(&plain), LineIdle::PullUp);
    assert_eq!(idle(&up), LineIdle::PullUp);
    assert_eq!(idle(&driven), LineIdle::Driven);
    assert_eq!(plain.hash(), up.hash());
    assert_ne!(plain.hash(), driven.hash());
    assert!(!serde_json::to_string(&plain).unwrap().contains("idle"));
    for (body, line, msg) in [
        (
            "mode \"single-wire-resistor\"; idle \"driven\";",
            uart,
            "is for a `mode \"single-wire\"` bus",
        ),
        (
            "idle \"driven\";",
            single,
            "is for a `mode \"single-wire\"` bus",
        ),
        ("mode \"single-wire\"; idle \"high\";", single, "high"),
    ] {
        let e = errors(&bus(line, body));
        assert!(has(&e, msg), "{body}: {e:?}");
    }
    // A single-wire-resistor bus may say the default.
    let r = load_text(&bus(
        uart,
        "mode \"single-wire-resistor\"; idle \"pull-up\";",
    ))
    .unwrap();
    assert_eq!(idle(&r), LineIdle::PullUp);
    // The SV06 ACE toolhead's extruder bus is driven.
    let th = Board::load(boards_dir().join("sovol-sv06-ace-toolhead.board.kdl")).unwrap();
    assert!(matches!(
        &th.buses[0].kind,
        BusKind::Uart {
            mode: Some(UartMode::SingleWire),
            idle: LineIdle::Driven,
            ..
        }
    ));
}

/// SPI drivers (ksk-fu66, ksk-4jik): a bit-banged spi-bus, a
/// soldered TMC5160 with its chip select, a socket's SPI bus, and the
/// refusals.
#[test]
fn spi_driver_rules() {
    let drv = |bus: &str, body: &str| {
        MINI.replace(
            "driver \"tmc2209\" {\n        uart-bus \"TMC\" address=0\n        sense-ohm 0.11\n",
            &format!("driver {body}\n"),
        )
        .replace("format-version 1\n", &format!("format-version 1\n{bus}\n"))
    };
    let gpio = "spi-bus \"DRV\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"";
    let b = load_text(&drv(
        gpio,
        "\"tmc5160\" {\nspi-bus \"DRV\" cs=\"PA3\"\nsense-ohm 0.075",
    ))
    .unwrap();
    let ResourceKind::Stepper(s) = &b.resources.iter().find(|r| r.name == "X").unwrap().kind else {
        panic!()
    };
    let d = s.driver.as_ref().unwrap();
    assert_eq!(d.kind, DriverKind::Tmc5160);
    let sp = d.spi.as_ref().unwrap();
    assert_eq!(
        (sp.bus.as_str(), sp.cs.as_ref().unwrap().as_str()),
        ("DRV", "PA3")
    );
    let bus = b.buses.iter().find(|x| x.name == "DRV").unwrap();
    assert!(matches!(&bus.kind, BusKind::Spi { periph: None, .. }));
    // The chip select is a claimed pin: a clash is an error.
    assert!(has(
        &errors(&drv(
            gpio,
            "\"tmc5160\" {\nspi-bus \"DRV\" cs=\"PB4\"\nsense-ohm 0.075"
        )),
        "PB4"
    ));
    // A gpio bus's pins are claimed too, and must be pins.
    assert!(has(
        &errors(&drv(
            "spi-bus \"DRV\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PZ99\"",
            "\"tmc5160\" {\nspi-bus \"DRV\" cs=\"PA3\"\nsense-ohm 0.075"
        )),
        "PZ99"
    ));
    for (body, why) in [
        ("\"tmc5160\" {\nsense-ohm 0.075", "needs `spi-bus"),
        (
            "\"tmc5160\" {\nspi-bus \"DRV\"\nsense-ohm 0.075",
            "chip select",
        ),
        (
            "\"tmc5160\" {\nspi-bus \"NOPE\" cs=\"PA3\"\nsense-ohm 0.075",
            "NOPE",
        ),
        (
            "\"tmc2209\" {\nspi-bus \"DRV\" cs=\"PA3\"\nsense-ohm 0.11",
            "talks UART",
        ),
        ("\"socket\" {\nspi-bus \"DRV\"", "needs its `comm-pin`"),
        (
            "\"socket\" {\ncomm-pin \"PA3\"\nspi-bus \"DRV\" cs=\"PA2\"",
            "takes no `cs=`",
        ),
    ] {
        assert!(has(&errors(&drv(gpio, body)), why), "{body}");
    }
    // A socket's SPI bus: the comm-pin is the module's chip select.
    let b = load_text(&drv(
        gpio,
        "\"socket\" {\ncomm-pin \"PA3\"\nspi-bus \"DRV\"",
    ))
    .unwrap();
    let ResourceKind::Stepper(s) = &b.resources.iter().find(|r| r.name == "X").unwrap().kind else {
        panic!()
    };
    assert_eq!(s.driver.as_ref().unwrap().spi.as_ref().unwrap().cs, None);
    // An spi-bus takes no children.
    assert!(has(
        &errors(&drv(
            "spi-bus \"DRV\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\" { speed-khz 400; }",
            "\"tmc5160\" {\nspi-bus \"DRV\" cs=\"PA3\"\nsense-ohm 0.075"
        )),
        "takes no children"
    ));
    // Older boards keep their hash: a hardware bus serialises its
    // peripheral as before, and no driver serialises an absent `spi`.
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let j = serde_json::to_string(&skr).unwrap();
    assert!(j.contains("\"periph\":\"SPI1\"") && !j.contains("\"spi\":"));
}

/// User decision 2026-12-16 (K-987): a bus's peripheral and pins are on
/// its own line. The earlier inner node (`uart`, `spi`, `gpio`, `i2c`) is
/// refused with the line it becomes, and nothing else is reported on that
/// bus. `peripheral=` is required on every bus; `peripheral="none"` is a
/// bit-banged spi-bus (user decision 2026-12-16) and refused elsewhere.
#[test]
fn bus_peripheral_on_the_bus_line() {
    let uart = "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"";
    for (old, line) in [
        (
            "uart-bus \"TMC\" {\n    uart \"USART4\" tx=\"PC10\" rx=\"PC11\"\n    mode \"single-wire\"\n}",
            "write `uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"`",
        ),
        (
            "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"\nspi-bus \"S\" { spi \"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"; }",
            "write `spi-bus \"S\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"`",
        ),
        (
            "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"\nspi-bus \"S\" { gpio sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"; }",
            "write `spi-bus \"S\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"`",
        ),
        (
            "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"\ni2c-bus \"I\" { i2c \"I2C1\" scl=\"PB6\" sda=\"PB7\"; speed-khz 400; }",
            "write `i2c-bus \"I\" peripheral=\"I2C1\" scl=\"PB6\" sda=\"PB7\"`",
        ),
    ] {
        let d = errors(&MINI.replace(uart, old));
        assert_eq!(d.len(), 1, "{old}: {d:?}");
        assert!(
            d[0].message
                .contains("is no longer read: the peripheral and pins go on the bus line"),
            "{}",
            d[0].message
        );
        assert_eq!(d[0].help.as_deref(), Some(line), "{old}");
    }
    // The new form with a child.
    let b = load_text(&MINI.replace(uart, &format!("{uart} {{ mode \"single-wire\"; }}"))).unwrap();
    assert!(matches!(
        &b.buses[0].kind,
        BusKind::Uart { pins, mode: Some(UartMode::SingleWire), .. } if pins.periph == "USART4"
    ));
    // `peripheral=` is required on a uart-bus and an i2c-bus.
    let e = errors(&MINI.replace(uart, "uart-bus \"TMC\" tx=\"PC10\" rx=\"PC11\""));
    assert!(has(&e, "peripheral"), "{e:?}");
    let e = errors(&MINI.replace(
        uart,
        &format!("{uart}\ni2c-bus \"I\" scl=\"PB6\" sda=\"PB7\""),
    ));
    assert!(has(&e, "peripheral"), "{e:?}");
    let e = errors(&MINI.replace(uart, "uart-bus \"TMC\" peripheral=\"USART4\""));
    assert!(has(&e, "needs `tx=`, `rx=` or both"), "{e:?}");
    let with = |extra: &str| MINI.replace(uart, &format!("{uart}\n{extra}"));
    // And on an spi-bus: the help names both forms.
    let d = errors(&with("spi-bus \"S\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\""));
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].message, "`spi-bus` needs the property `peripheral=`");
    let help = d[0].help.as_deref().unwrap_or("");
    assert!(
        help.contains("`peripheral=\"SPI1\"`") && help.contains("`peripheral=\"none\"`"),
        "{help}"
    );
    // "none" is bit-banged on an spi-bus, refused on the others.
    let b = load_text(&with(
        "spi-bus \"S\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"",
    ))
    .unwrap();
    let bus = b.buses.iter().find(|x| x.name == "S").unwrap();
    assert!(matches!(&bus.kind, BusKind::Spi { periph: None, .. }));
    let e = errors(&MINI.replace(
        uart,
        "uart-bus \"TMC\" peripheral=\"none\" tx=\"PC10\" rx=\"PC11\"",
    ));
    assert!(has(&e, "is for an spi-bus only"), "{e:?}");
    let e = errors(&with(
        "i2c-bus \"I\" peripheral=\"none\" scl=\"PB6\" sda=\"PB7\"",
    ));
    assert!(has(&e, "is for an spi-bus only"), "{e:?}");
    // An empty value is refused, not read as bit-banged.
    for extra in [
        "spi-bus \"S\" peripheral=\"\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"",
        "i2c-bus \"I\" peripheral=\"\" scl=\"PB6\" sda=\"PB7\"",
    ] {
        let e = errors(&with(extra));
        assert!(has(&e, "`peripheral=` is empty"), "{extra}: {e:?}");
    }
    // The help line of an old node: the bus line's own entries kept (its
    // `peripheral=` first), only the first argument, KDL quoting.
    for (extra, line) in [
        (
            "spi-bus \"B\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\" { spi \"SPI2\"; }",
            "write `spi-bus \"B\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"`",
        ),
        (
            "i2c-bus \"I\" scl=\"PB6\" { i2c \"I2C1\" \"x\" sda=\"PB7\"; }",
            "write `i2c-bus \"I\" peripheral=\"I2C1\" scl=\"PB6\" sda=\"PB7\"`",
        ),
        (
            "i2c-bus \"I\" { i2c \"I2C\\\"1\" scl=\"PB6\" sda=\"PB7\"; }",
            "write `i2c-bus \"I\" peripheral=\"I2C\\\"1\" scl=\"PB6\" sda=\"PB7\"`",
        ),
    ] {
        let d = errors(&with(extra));
        assert_eq!(d.len(), 1, "{extra}: {d:?}");
        assert_eq!(d[0].help.as_deref(), Some(line), "{extra}");
    }
}

/// User decision 2026-12-16 (K-987): a board based on another switches a
/// base's hardware spi-bus to bit-banged with `peripheral="none"`, and
/// back by naming a peripheral. Pins given alone keep the base's
/// `peripheral=`, as any property merges.
#[test]
fn based_on_switches_an_spi_bus_between_hardware_and_bit_banged() {
    let uart = "uart-bus \"TMC\" peripheral=\"USART4\" tx=\"PC10\" rx=\"PC11\"";
    let base = |bus: &str| MINI.replace(uart, &format!("{uart}\n{bus}"));
    let derived = |bus: &str| format!("format-version 1\nbased-on \"base\"\n{bus}\n");
    let hw = "spi-bus \"S-BUS\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"";
    let bb = "spi-bus \"S-BUS\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"";
    let load = |b: &str, t: &str| {
        let d = dir_with(&[("base.board.kdl", &base(b)), ("t.board.kdl", &derived(t))]);
        let b = Board::load(d.join("t.board.kdl")).unwrap();
        b.buses
            .into_iter()
            .find(|x| x.name == "S-BUS")
            .unwrap()
            .kind
    };
    // Hardware to bit-banged.
    let k = load(
        hw,
        "spi-bus \"S-BUS\" peripheral=\"none\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"",
    );
    assert!(
        matches!(&k, BusKind::Spi { periph: None, sck, .. } if sck.as_str() == "PB3"),
        "{k:?}"
    );
    // Bit-banged to hardware.
    let k = load(
        bb,
        "spi-bus \"S-BUS\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"",
    );
    assert!(
        matches!(&k, BusKind::Spi { periph: Some(p), sck, .. } if p == "SPI1" && sck.as_str() == "PA5"),
        "{k:?}"
    );
    // `peripheral=` alone switches, the pins stay.
    let k = load(bb, "spi-bus \"S-BUS\" peripheral=\"SPI1\"");
    assert!(
        matches!(&k, BusKind::Spi { periph: Some(p), sck, .. } if p == "SPI1" && sck.as_str() == "PB3"),
        "{k:?}"
    );
    // Pins alone keep the base's peripheral.
    let k = load(
        hw,
        "spi-bus \"S-BUS\" sck=\"PB3\" miso=\"PB4\" mosi=\"PB5\"",
    );
    assert!(
        matches!(&k, BusKind::Spi { periph: Some(p), .. } if p == "SPI1"),
        "{k:?}"
    );
}

/// The hashes of the boards that existed before the Octopus, as computed on
/// `main` before this branch. A format change that alters them breaks every
/// firmware flashed against them: bump these only on purpose. Bumped on
/// purpose: the EBB36's TMC UART pin PA15 is now named as the USART2 RX pin
/// it is (`rx=`, was `tx=`; no EBB36 image existed yet). Bumped on purpose
/// again (2026-11-27, user decision "every board has Katapult"): SKR,
/// EBB36 and the Octopus variants declare `bootloader "katapult"`. Bumped
/// on purpose (2026-11-30, ksk-l3nj, user decision "hardware PWM for
/// fans"): the SKR's FAN2 and the H723's FAN0..FAN3 declare `pwm=`. Bumped again (2026-11-30, ksk-8syf): the SKR's FAN0 and FAN1 declare `pwm=` (TIM3).
/// Bumped on purpose (2026-11-30, ksk-qlgv, user request "neopixel"): the
/// SKR's and the EBB36's `neopixel` declare `timer=`; the Octopus variants
/// (no `timer=`) keep theirs. Bumped on purpose (2026-12-02, ksk-xnrj, user
/// decision "one namespace per board"): the SKR's `spi-bus "SPI1"` is
/// `"SPI1-BUS"` and the EBB36's inputs `PB5`/`PB6`/`PB7` are `ENDSTOP-PB5`..
/// Bumped on purpose (2026-12-04, ksk-m0d6, user decision "generic PWM
/// outputs"): every board's `fan` resources are `pwm-output`s. Added
/// (2026-12-05, ksk-jszm): the Manta M8P V2.0. Bumped (2026-12-08,
/// ksk-fu66/ksk-4jik, a consequence of the SPI driver work, not a
/// decision of its own): the Octopus variants' and the Manta's sockets
/// name their SPI bus (`spi-bus`), the Manta's a new `gpio` bus
/// `MOT-SPI`; a Manta or Octopus flashed before must be flashed again.
/// Added (2026-12-14, K-806, `based-on` by merging): every other board of
/// `configs/boards` and `configs/sim`, at its hash before that change.
/// Bumped on purpose (2026-12-16, K-987, user decision "every bus named
/// `<X>-BUS`"): every board's buses are renamed (`TMC` -> `TMC-UART-BUS`,
/// `SPI1` -> `SPI1-BUS`, ...); every board must be flashed again.
/// Added (2026-12-17, K-957): the SKR Pico V1.0.
/// Bumped on purpose: the Sovol Zero toolhead's thermistor pull-up is
/// 10 000 ohm, not the stock setup's 11 500; a Zero toolhead must be flashed
/// again.
#[test]
fn existing_board_hashes_are_pinned() {
    let sim = boards_dir().join("../sim");
    for (dir, id, hash) in [
        (
            boards_dir(),
            "btt-skr-mini-e3-v3.0",
            0x5177_c789_2f5d_cbef_u64,
        ),
        (boards_dir(), "btt-ebb36-v1.2", 0xecc9_7a3c_f096_be87),
        (boards_dir(), "btt-octopus-v1.1-f446", 0x436d_a2eb_5542_57df),
        (boards_dir(), "btt-octopus-v1.1-f407", 0x34c9_3701_8c18_4252),
        (boards_dir(), "btt-octopus-v1.1-f429", 0x0d80_e88b_1ed9_87df),
        (boards_dir(), "btt-octopus-v1.1-h723", 0xd9c6_6a12_2434_e986),
        (boards_dir(), "btt-manta-m8p-v2.0", 0x0942_d67e_f2dd_5c06),
        (boards_dir(), "btt-eddy-usb", 0x0078_a7bd_5489_a25a),
        (boards_dir(), "cartographer-v3", 0xd09b_db55_5a86_7cc9),
        (boards_dir(), "btt-skr-pico-v1.0", 0xbff3_6260_ead0_101f),
        (boards_dir(), "sovol-zero-main", 0x105c_184d_8492_e7b2),
        (boards_dir(), "sovol-zero-toolhead", 0xb3ce_d38d_2d65_ce3d),
        (sim.clone(), "kiseki-sim-mainboard", 0x1b36_ae7f_fdcc_c3b4),
        (sim.clone(), "sovol-zero-sim-main", 0xef67_c0d4_851d_da3d),
        (sim, "sovol-zero-sim-tool", 0x0f78_59cd_0a0a_cc55),
    ] {
        let b = Board::load(dir.join(format!("{id}.board.kdl"))).unwrap();
        assert_eq!(b.hash(), hash, "{id}: {:#018x}", b.hash());
    }
}

#[test]
fn tick_in_ram_is_a_build_option_outside_the_hash() {
    let plain = load_text(MINI).unwrap();
    assert_eq!(plain.mcu.tick_in_ram, None);
    for (v, want) in [("#true", Some(true)), ("#false", Some(false))] {
        let text = MINI.replace(
            "flash-kib 512",
            &format!("flash-kib 512\n    tick-in-ram {v}"),
        );
        let b = load_text(&text).unwrap();
        assert_eq!(b.mcu.tick_in_ram, want);
        // A build choice, not a board fact: the host's board check is unchanged.
        assert_eq!(b.hash(), plain.hash());
    }
    let bad = MINI.replace("flash-kib 512", "flash-kib 512\n    tick-in-ram 1");
    assert!(load_text(&bad).is_err());
}

/// `bootloader "katapult" baud=`: Katapult's own UART rate, on a board
/// with a UART link, in the UART link's range, outside the board hash.
#[test]
fn katapult_baud_on_a_uart_board() {
    let uart = MINI
        .replace(
            "bootloader \"sd-card\" offset=0x2000",
            "bootloader \"katapult\" offset=0x2000",
        )
        .replace(
            "link \"usb\" { usb dp=\"PA12\" dm=\"PA11\"; }",
            "link \"uart\" { uart \"USART1\" tx=\"PA9\" rx=\"PA10\"; }",
        );
    let plain = load_text(&uart).unwrap();
    assert_eq!(plain.mcu.katapult_baud, None);
    let with = uart.replace(
        "bootloader \"katapult\" offset=0x2000",
        "bootloader \"katapult\" offset=0x2000 baud=250_000",
    );
    let b = load_text(&with).unwrap();
    assert_eq!(b.mcu.katapult_baud, Some(250_000));
    // A fact of the installed Katapult, not of the image: the host's board
    // check is unchanged.
    assert_eq!(b.hash(), plain.hash());

    let e = errors(&uart.replace("offset=0x2000", "offset=0x2000 baud=9600"));
    assert!(has(&e, "`baud=9600` is outside 57600 to 12000000"), "{e:?}");
    let e = errors(&uart.replace(
        "bootloader \"katapult\" offset=0x2000",
        "bootloader \"sd-card\" offset=0x2000 baud=250000",
    ));
    assert!(
        has(
            &e,
            "`baud=` is only for `bootloader \"katapult\"`, not \"sd-card\""
        ),
        "{e:?}"
    );
    // No UART link: refused.
    let e = errors(&MINI.replace(
        "bootloader \"sd-card\" offset=0x2000",
        "bootloader \"katapult\" offset=0x2000 baud=250000",
    ));
    assert!(
        has(
            &e,
            "`bootloader \"katapult\" baud=250000`: the board has no UART link"
        ),
        "{e:?}"
    );
}

/// The SV06 ACE main board's Katapult runs at 250 000 baud.
#[test]
fn sv06_main_names_its_katapult_rate() {
    let b = Board::load(boards_dir().join("sovol-sv06-ace-main.board.kdl")).unwrap();
    assert_eq!(b.mcu.katapult_baud, Some(250_000));
}

#[test]
fn pwm_output_hardware_pwm() {
    // PC6 has TIM3_CH1 (AF1) and TIM2_CH3 (AF2) on the G0B1.
    let ok = MINI.replace(
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false",
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\" pwm-hz=25000",
    );
    let b = load_text(&ok).unwrap();
    let pwm = b
        .resources
        .iter()
        .find_map(|r| match &r.kind {
            ResourceKind::PwmOutput(f) => f.pwm.clone(),
            _ => None,
        })
        .unwrap();
    assert_eq!((pwm.timer, pwm.channel, pwm.hz), (3, 1, 25000));
    // The hash changes with the fact, and a board without `pwm=` keeps
    // its hash (the field is left out of the hash input).
    assert_ne!(b.hash(), load_text(MINI).unwrap().hash());
    let default_hz = MINI.replace(
        "pin=\"PC6\" active-low=#false",
        "pin=\"PC6\" active-low=#false pwm=\"TIM2_CH3\"",
    );
    let b = load_text(&default_hz).unwrap();
    assert!(b.resources.iter().any(|r| matches!(&r.kind,
        ResourceKind::PwmOutput(f) if f.pwm == Some(HwPwm { timer: 2, channel: 3, hz: HwPwm::DEFAULT_HZ, slice: false }))));
    // A channel the pin does not have.
    assert!(has(
        &errors(&MINI.replace(
            "pin=\"PC6\" active-low=#false",
            "pin=\"PC6\" active-low=#false pwm=\"TIM15_CH2\""
        )),
        "pin PC6 has no TIM15_CH2; its timer channels: TIM3_CH1, TIM2_CH3"
    ));
    // A pin not in the table.
    assert!(has(
        &errors(&MINI.replace(
            "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false",
            "pwm-output \"FAN0\" pin=\"PC1\" active-low=#false pwm=\"TIM1_CH1\""
        )),
        "pin PC1 has no timer channel in the STM32G0B1RE table"
    ));
    // Syntax, range, heaters, pwm-hz alone.
    assert!(has(
        &errors(&MINI.replace(
            "pin=\"PC6\" active-low=#false",
            "pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1N\""
        )),
        "is not a timer channel"
    ));
    assert!(has(
        &errors(&MINI.replace(
            "pin=\"PC6\" active-low=#false",
            "pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\" pwm-hz=5"
        )),
        "`pwm-hz=5` is outside 10..=50000"
    ));
    assert!(has(
        &errors(&MINI.replace(
            "connector=\"E0\" active-low=#false",
            "connector=\"E0\" active-low=#false pwm=\"TIM3_CH3\""
        )),
        "`heater` takes no `pwm=`"
    ));
    assert!(has(
        &errors(&MINI.replace(
            "pin=\"PC6\" active-low=#false",
            "pin=\"PC6\" active-low=#false pwm-hz=1000"
        )),
        "`pwm-hz=` without `pwm=`"
    ));
}

#[test]
fn pwm_output_hardware_pwm_conflicts() {
    // PC7 has TIM3_CH2; PC6 TIM3_CH1: one timer, two channels.
    let two = |a: &str, b: &str| {
        MINI.replace(
            "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false",
            &format!(
                "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false {a}\npwm-output \"FAN1\" pin=\"PC7\" active-low=#false {b}"
            ),
        )
    };
    load_text(&two("pwm=\"TIM3_CH1\"", "pwm=\"TIM3_CH2\"")).unwrap();
    assert!(has(
        &errors(&two(
            "pwm=\"TIM3_CH1\" pwm-hz=100",
            "pwm=\"TIM3_CH2\" pwm-hz=200"
        )),
        "one frequency per timer"
    ));
    // Same channel twice (PC6 TIM2_CH3 and PC6 again would be a pin
    // conflict; use the table entry of another pin on the same channel
    // by declaring the duplicate on a second pwm-output node).
    let dup = MINI.replace(
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false",
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\"\npwm-output \"FAN1\" pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\"",
    );
    assert!(has(
        &errors(&dup),
        "TIM3_CH1 is already the PWM channel of pwm-output `FAN0`"
    ));
    // A chip without a table.
    let f4 = MINI.replace("STM32G0B1RE", "STM32F446ZE").replace(
        "pin=\"PC6\" active-low=#false",
        "pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\"",
    );
    assert!(has(
        &errors(&f4),
        "no timer-channel table for chip STM32F446ZE"
    ));
}

#[test]
fn timer_tables() {
    use crate::timers::*;
    assert_eq!(parse_channel("TIM15_CH2"), Some((15, 2)));
    assert_eq!(parse_channel("TIM1_CH1N"), None);
    assert_eq!(parse_channel("TIM15_CH5"), None);
    assert_eq!(parse_channel("tim3_ch1"), None);
    assert_eq!(resolve("STM32G0B1RC", "PB15", 15, 2), Ok(5));
    assert_eq!(resolve("STM32G0B1RC", "PB9", 17, 1), Ok(2));
    assert_eq!(resolve("STM32G0B1RC", "PB8", 4, 3), Ok(9));
    assert_eq!(resolve("STM32H723ZE", "PE5", 15, 1), Ok(4));
    assert_eq!(resolve("STM32H723ZE", "PD14", 4, 3), Ok(2));
    assert_eq!(resolve("STM32H723ZE", "PA8", 1, 1), Ok(1));
    // Neopixel data lines: complementary outputs are named with `N`;
    // a pwm-output never gets one.
    assert_eq!(parse_output("TIM1_CH1"), Some((1, 1, false)));
    assert_eq!(parse_output("TIM1_CH2N"), Some((1, 2, true)));
    assert_eq!(parse_output("TIM1_CH2NN"), None);
    assert_eq!(parse_output("PA8"), None);
    assert_eq!(resolve_output("STM32G0B1RE", "PA8", 1, 1, false), Ok(2));
    assert_eq!(resolve_output("STM32G0B1CB", "PD3", 1, 2, true), Ok(2));
    assert_eq!(resolve_output("STM32G0B1RE", "PB9", 17, 1, false), Ok(2));
    let e = resolve_output("STM32G0B1CB", "PD3", 1, 2, false).unwrap_err();
    assert!(
        e.contains("has no TIM1_CH2; its timer channels: TIM1_CH2N"),
        "{e}"
    );
    let e = resolve("STM32G0B1CB", "PD3", 1, 2).unwrap_err();
    assert!(e.contains("has no timer channel"), "{e}");
    let e = resolve_output("STM32F446ZE", "PB0", 1, 2, true).unwrap_err();
    assert!(e.contains("no timer-channel table"), "{e}");
    // Every listed entry is a unique (pin, timer, channel).
    for chip in ["STM32G0B1RC", "STM32H723ZE"] {
        let (t, _) = table(chip).unwrap();
        for (i, (p, list)) in t.iter().enumerate() {
            assert!(t.iter().skip(i + 1).all(|(q, _)| q != p), "{p} twice");
            for c in *list {
                assert!((1..=4).contains(&c.channel) && c.af <= 15, "{p}");
            }
        }
    }
}

#[test]
fn neopixel_timer_function() {
    use crate::model::{LedTimer, ResourceKind};
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let ebb = Board::load(boards_dir().join("btt-ebb36-v1.2.board.kdl")).unwrap();
    let timer = |b: &Board, n: &str| match &b.resource(n).unwrap().kind {
        ResourceKind::Neopixel { timer, .. } => *timer,
        _ => panic!(),
    };
    assert_eq!(
        timer(&skr, "Neopixel1"),
        Some(LedTimer {
            timer: 1,
            channel: 1,
            n: false
        })
    );
    assert_eq!(
        timer(&ebb, "RGB"),
        Some(LedTimer {
            timer: 1,
            channel: 2,
            n: true
        })
    );
    // Errors: not a timer output; an output the pin does not have.
    let e = load_text(&format!(
        "{MINI}\nneopixel \"RGB\" pin=\"PA8\" timer=\"PWM1\"\n"
    ))
    .unwrap_err();
    assert!(format!("{e:?}").contains("is not a timer output"), "{e:?}");
    let e = load_text(&format!(
        "{MINI}\nneopixel \"RGB\" pin=\"PA8\" timer=\"TIM3_CH1\"\n"
    ))
    .unwrap_err();
    assert!(
        format!("{e:?}").contains("pin PA8 has no TIM3_CH1; its timer channels: TIM1_CH1"),
        "{e:?}"
    );
    // The timer function is a fact: it enters the hash.
    let a = load_text(&format!("{MINI}\nneopixel \"RGB\" pin=\"PA8\"\n"))
        .unwrap()
        .hash();
    let b = load_text(&format!(
        "{MINI}\nneopixel \"RGB\" pin=\"PA8\" timer=\"TIM1_CH1\"\n"
    ))
    .unwrap()
    .hash();
    assert_ne!(a, b);
}

#[test]
fn rp2040_board_pins_and_placeholder() {
    let eddy = Board::load(boards_dir().join("btt-eddy-usb.board.kdl")).unwrap();
    assert_eq!(eddy.mcu.chip, "RP2040");
    assert_eq!(eddy.mcu.app_offset(), 0);
    assert_eq!(eddy.info.placeholder, None);
    let bus = &eddy.buses[0];
    assert!(
        matches!(&bus.kind, BusKind::I2c { periph, scl, sda } if periph == "I2C0" && scl.as_str() == "GPIO21" && sda.as_str() == "GPIO20")
    );
    // RP pin names: GPIO0..=47 without a leading zero, the USB pins.
    for ok in ["GPIO0", "GPIO29", "GPIO47", "USB_DP", "USB_DM", "PA0"] {
        assert!(Pin::parse(ok).is_some(), "{ok}");
    }
    for bad in ["GPIO", "GPIO01", "GPIO48", "GPIO-1", "USB_D", "gpio3"] {
        assert!(Pin::parse(bad).is_none(), "{bad}");
    }
    // placeholder; `clock-out` belongs in an `eddy-probe`, and a UART bus takes
    // no pull-up child (an `i2c-bus` takes `internal-pull-ups`).
    let text = MINI.replace("board {", "board {\n    placeholder \"pins unknown\"");
    let b = load_text(&text).unwrap();
    assert_eq!(b.info.placeholder.as_deref(), Some("pins unknown"));
    assert!(
        !errors(&MINI.replace(
            "board {",
            "clock-out \"CLK\" pin=\"PA8\" hz=12_000_000\nboard {"
        ))
        .is_empty()
    );
    let e = errors(&MINI.replace("rx=\"PC11\"\n", "rx=\"PC11\" { internal-pull-up #true; }\n"));
    assert!(has(&e, "internal-pull-up"), "{e:?}");
}

/// The pins an STM32F042 image holds and the clock it makes: read, reserved,
/// and refused on a chip whose firmware would ignore them.
#[test]
fn held_pins_and_clock_output() {
    let file = boards_dir().join("cartographer-v3.board.kdl");
    let b = Board::load(&file).unwrap();
    let link = |n: &str| b.links.iter().find(|l| l.name == n).unwrap().hold.clone();
    assert_eq!(
        link("can").map(|h| (h.pin.to_string(), h.high)),
        Some(("PA1".into(), true))
    );
    assert_eq!(
        link("usb").map(|h| (h.pin.to_string(), h.high)),
        Some(("PA1".into(), false))
    );
    let p = &b.eddy_probes[0];
    assert_eq!(p.clock_out.as_ref().map(|c| c.hz), Some(24_000_000));
    assert_eq!(p.hold.as_ref().map(|h| h.high), Some(false));
    let d = b
        .resolve(&DeviceChoices {
            link: Some("can".into()),
            ..Default::default()
        })
        .unwrap();
    for pin in ["PA1", "PA15", "PB4", "PA11", "PB6"] {
        assert!(d.pin_user(&Pin::parse(pin).unwrap()).is_some(), "{pin}");
    }

    let text = std::fs::read_to_string(&file).unwrap();
    // Each value is part of the board's hash, so of the build hash.
    for (from, to) in [
        ("level=\"high\"", "level=\"low\""),
        (
            "clock-out \"PB4\" hz=24_000_000",
            "clock-out \"PB4\" hz=12_000_000",
        ),
        ("hold \"PA15\" level=\"low\"", ""),
    ] {
        assert!(text.contains(from), "{from}");
        let other = load_text(&text.replace(from, to)).unwrap();
        assert_ne!(other.hash(), load_text(&text).unwrap().hash(), "{to}");
    }
    for bad in [
        "hold \"PA15\"",
        "hold \"PA15\" level=\"on\"",
        "hold level=\"low\"",
    ] {
        let t = text.replace("hold \"PA15\" level=\"low\"", bad);
        assert!(!errors(&t).is_empty(), "{bad}");
    }
    // A held pin or the clock's on a pin with another use is a conflict; the
    // two links' holds share PA1, as an image has one link.
    for (from, to, users) in [
        ("hold \"PA15\"", "hold \"PB6\"", "LDC-I2C-BUS` scl"),
        ("hold \"PA15\"", "hold \"PB4\"", "LDC clock-out"),
        ("hold \"PA15\"", "hold \"PA1\"", "link `can` hold"),
        ("hold \"PA15\"", "hold \"PB5\"", "STATUS"),
        ("hold \"PA15\"", "hold \"PA11\"", "link `can` rx"),
        (
            "hold \"PA1\" level=\"high\"",
            "hold \"PA12\" level=\"high\"",
            "link `can` tx",
        ),
        (
            "hold \"PA1\" level=\"high\"",
            "hold \"PB7\" level=\"high\"",
            "LDC-I2C-BUS` sda",
        ),
        (
            "hold \"PA1\" level=\"high\"",
            "hold \"PA15\" level=\"high\"",
            "LDC hold",
        ),
        ("clock-out \"PB4\"", "clock-out \"PB5\"", "STATUS"),
    ] {
        assert!(text.contains(from), "{from}");
        let e = errors(&text.replace(from, to));
        assert!(has(&e, "is used by") && has(&e, users), "{to}: {e:?}");
    }
    let e = errors(&text.replace("STM32F042G6\"", "STM32G0B1CB\""));
    assert!(
        has(&e, "link `can`: `hold` is built for the STM32F042 only"),
        "{e:?}"
    );
    assert!(
        has(&e, "eddy-probe `LDC`: `clock-out` is built for"),
        "{e:?}"
    );
}

// ------------------------------------------------------------------ eddy-probe

const PROBE_BOARD: &str = r#"
format-version 1
board { name "P"; vendor "T"; revision "1"; }
mcu "RP2040" { hse-hz 12_000_000; bootloader "none"; flash-kib 2048; }
link "usb" { usb dp="USB_DP" dm="USB_DM"; }
i2c-bus "LDC-I2C" peripheral="I2C0" scl="GPIO21" sda="GPIO20"
spi-bus "S" peripheral="SPI0" sck="GPIO2" miso="GPIO4" mosi="GPIO3"
"#;

#[test]
fn board_eddy_probe_parses_names_only() {
    let b = load_text(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{\n    chip \"ldc1612\" address=0x2a // a comment\n    reference-clock \"external\" hz=12_000_000\n}}\n"
    ))
    .unwrap();
    let p = &b.eddy_probes[0];
    assert_eq!((p.name.as_str(), p.bus.as_str()), ("LDC", "LDC-I2C"));
    assert_eq!(
        p.children,
        [
            "chip ldc1612 address=42",
            "reference-clock external hz=12000000"
        ]
    );
    // values are not read here: a bad one loads (kiseki-config reads it)
    load_text(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ reference-clock \"bogus\"; }}\n"
    ))
    .unwrap();
    // formatting does not change the hash; a fact does
    let h = |t: &str| load_text(&format!("{PROBE_BOARD}{t}")).unwrap().hash();
    assert_eq!(
        h("eddy-probe \"LDC\" bus=\"LDC-I2C\" { reference-clock \"external\" hz=12_000_000; }"),
        h(
            "eddy-probe \"LDC\" bus=\"LDC-I2C\" {\n  reference-clock \"external\" hz=0xB71B00 // x\n}"
        )
    );
    assert_ne!(
        h("eddy-probe \"LDC\" bus=\"LDC-I2C\" { reference-clock \"external\" hz=12_000_000; }"),
        h("eddy-probe \"LDC\" bus=\"LDC-I2C\" { reference-clock \"external\" hz=40_000_000; }")
    );
    // a board without one keeps its hash (no field in the serialization)
    let plain = load_text(PROBE_BOARD).unwrap();
    assert!(
        !serde_json::to_string(&plain)
            .unwrap()
            .contains("eddy_probes")
    );
}

#[test]
fn board_eddy_probe_refusals() {
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ offset x=1; drive-current 15; }}\n"
    ));
    assert!(has(&e, "`offset` is a printer setting"));
    assert!(has(&e, "`drive-current` is a printer setting"));
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ reference-clok \"internal\"; }}\n"
    ));
    assert!(has(&e, "reference-clok"));
    // the bus settings moved to the bus (ksk-i5di)
    for c in ["i2c-khz 400", "i2c-internal-pull-ups #false"] {
        let e = errors(&format!(
            "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ {c}; }}\n"
        ));
        assert!(has(&e, "moved to the bus"), "{c}: {e:?}");
    }
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" scl=\"GPIO21\" {{ }}\n"
    ));
    assert!(has(&e, "scl"));
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LCD\" {{ }}\n"
    ));
    assert!(has(&e, "has no i2c-bus named `LCD`"));
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"S\" {{ }}\n"
    ));
    assert!(has(&e, "is a spi-bus, not an i2c-bus"));
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"A\" bus=\"LDC-I2C\" {{ }}\neddy-probe \"B\" bus=\"LDC-I2C\" {{ }}\n"
    ));
    assert!(has(&e, "at most one eddy-probe"));
    let e = errors(&format!("{PROBE_BOARD}eddy-probe \"LDC\" {{ }}\n"));
    assert!(has(&e, "bus"));
}

#[test]
fn board_eddy_probe_based_on_merge_and_remove() {
    let base = format!("{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ chip \"ldc1612\"; }}\n");
    let d = dir_with(&[
        ("base.board.kdl", &base),
        (
            "merge.board.kdl",
            "format-version 1\nbased-on \"base\"\nboard { name \"R\"; }\neddy-probe \"LDC\" { reference-clock \"internal\"; }\n",
        ),
        (
            "repl.board.kdl",
            "format-version 1\nbased-on \"base\"\nremove eddy-probe \"LDC\"\neddy-probe \"LDC\" bus=\"LDC-I2C\" { reference-clock \"internal\"; }\n",
        ),
        (
            "rm.board.kdl",
            "format-version 1\nbased-on \"base\"\nboard { name \"R\"; vendor \"T\"; revision \"1\"; }\nremove \"eddy-probe\" \"LDC\"\n",
        ),
    ]);
    // Merged: the base's chip and the variant's clock; each child keeps
    // its file; `board` merged too (vendor and revision from the base).
    let r = Board::load(d.join("merge.board.kdl")).unwrap();
    assert_eq!(r.info.name, "R");
    assert_eq!(r.eddy_probes.len(), 1);
    let p = &r.eddy_probes[0];
    assert_eq!(p.children, ["chip ldc1612", "reference-clock internal"]);
    let files: Vec<_> = kiseki_kdl::children(&p.source.node)
        .iter()
        .map(|c| {
            p.source
                .map
                .locate(c.span().offset())
                .unwrap()
                .0
                .to_path_buf()
        })
        .collect();
    assert!(files[0].ends_with("base.board.kdl") && files[1].ends_with("merge.board.kdl"));
    // Remove then define: the base's children gone.
    let r = Board::load(d.join("repl.board.kdl")).unwrap();
    assert_eq!(r.eddy_probes[0].children, ["reference-clock internal"]);
    let m = Board::load(d.join("rm.board.kdl")).unwrap();
    assert!(m.eddy_probes.is_empty());
}

/// ksk-i5di: an `i2c-bus` carries its clock and pull-ups (`speed-khz`
/// 100|400, `internal-pull-ups`), set by the device at run time: parsed,
/// checked, outside the board hash; other buses do not take them.
#[test]
fn i2c_bus_settings() {
    let with = |c: &str| {
        PROBE_BOARD.replace(
            "i2c-bus \"LDC-I2C\" peripheral=\"I2C0\" scl=\"GPIO21\" sda=\"GPIO20\"",
            &format!(
                "i2c-bus \"LDC-I2C\" peripheral=\"I2C0\" scl=\"GPIO21\" sda=\"GPIO20\" {{ {c} }}"
            ),
        )
    };
    let plain = load_text(PROBE_BOARD).unwrap();
    assert_eq!(
        (plain.buses[0].speed_khz, plain.buses[0].internal_pull_ups),
        (None, None)
    );
    let b = load_text(&with("speed-khz 100; internal-pull-ups #true;")).unwrap();
    assert_eq!(
        (b.buses[0].speed_khz, b.buses[0].internal_pull_ups),
        (Some(100), Some(true))
    );
    assert_eq!(b.hash(), plain.hash());
    let b = load_text(&with("speed-khz 400;")).unwrap();
    assert_eq!(
        (b.buses[0].speed_khz, b.buses[0].internal_pull_ups),
        (Some(400), None)
    );
    for (c, needle) in [
        ("speed-khz 1000;", "`speed-khz` 1000"),
        ("speed-khz \"fast\";", "expected an integer"),
        ("internal-pull-ups 1;", "expected #true or #false"),
        ("pull-ups #true;", "pull-ups"),
    ] {
        let e = errors(&with(c));
        assert!(has(&e, needle), "{c}: {e:?}");
    }
    let e = errors(&PROBE_BOARD.replace("mosi=\"GPIO3\"", "mosi=\"GPIO3\" { speed-khz 400; }"));
    assert!(has(&e, "speed-khz"), "{e:?}");
    // the shipped Eddy USB board states 400 kHz, external pull-ups
    let eddy = Board::load(boards_dir().join("btt-eddy-usb.board.kdl")).unwrap();
    assert_eq!(
        (eddy.buses[0].speed_khz, eddy.buses[0].internal_pull_ups),
        (Some(400), Some(false))
    );
}

// ------------------------------------------------------------------ one namespace (ksk-xnrj)

/// User decision 2026-12-02: one namespace per board, across node types.
#[test]
fn namespace_clash_across_types_names_both_lines() {
    let text = format!("{PROBE_BOARD}eddy-probe \"S\" bus=\"LDC-I2C\" {{ }}\n");
    let e = errors(&text);
    let d = e
        .iter()
        .find(|d| d.message.contains("name `S` is used twice"))
        .expect("clash reported");
    assert!(d.message.contains("spi-bus \"S\" at "), "{}", d.message);
    assert!(d.message.contains("t.board.kdl:7:1"), "{}", d.message);
    assert!(d.message.contains("eddy-probe \"S\" here"), "{}", d.message);
    assert_eq!(d.location.map(|l| l.0), Some(8));
}

#[test]
fn namespace_refuses_mcu_pin_names() {
    let e = errors(&MINI.replace("pwm-output \"FAN0\"", "pwm-output \"PA9\""));
    assert!(has(&e, "pwm-output name `PA9` is an MCU pin name"));
    let e = errors(&format!(
        "{PROBE_BOARD}i2c-bus \"GPIO5\" peripheral=\"I2C1\" scl=\"GPIO7\" sda=\"GPIO6\"\n"
    ));
    assert!(has(&e, "i2c-bus name `GPIO5` is an MCU pin name"));
}

#[test]
fn namespace_survives_based_on_layering() {
    let d = dir_with(&[
        ("base.board.kdl", PROBE_BOARD),
        // Same type and name: a replace, not a duplicate.
        (
            "repl.board.kdl",
            "format-version 1\nbased-on \"base\"\nboard { name \"R\"; vendor \"T\"; revision \"1\"; }\nspi-bus \"S\" peripheral=\"SPI1\" sck=\"GPIO10\" miso=\"GPIO12\" mosi=\"GPIO11\"\n",
        ),
        // Another type under a name the base already uses: a clash across files.
        (
            "clash.board.kdl",
            "format-version 1\nbased-on \"base\"\nboard { name \"R\"; vendor \"T\"; revision \"1\"; }\ni2c-bus \"S\" peripheral=\"I2C1\" scl=\"GPIO7\" sda=\"GPIO6\"\n",
        ),
        // Removed first, then reused under another type: no clash.
        (
            "reuse.board.kdl",
            "format-version 1\nbased-on \"base\"\nboard { name \"R\"; vendor \"T\"; revision \"1\"; }\nremove \"spi-bus\" \"S\"\ni2c-bus \"S\" peripheral=\"I2C1\" scl=\"GPIO7\" sda=\"GPIO6\"\n",
        ),
    ]);
    Board::load(d.join("repl.board.kdl")).unwrap();
    let e = Board::load(d.join("clash.board.kdl")).unwrap_err().0;
    let m = &e
        .iter()
        .find(|d| d.message.contains("used twice"))
        .expect("clash")
        .message;
    assert!(m.contains("base.board.kdl:7:1"), "{m}");
    assert!(m.contains("i2c-bus \"S\" here"), "{m}");
    Board::load(d.join("reuse.board.kdl")).unwrap();
}

#[test]
fn references_resolve_by_name_and_check_the_kind() {
    let b = load_text(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"LDC-I2C\" {{ }}\n"
    ))
    .unwrap();
    assert_eq!(b.kind_of("LDC"), Some("eddy-probe"));
    assert_eq!(b.kind_of("S"), Some("spi-bus"));
    assert_eq!(b.kind_of("GPIO3"), Some("MCU pin"));
    assert_eq!(b.kind_of("nothing"), None);
    let e = b.lookup("S").unwrap_err();
    assert!(
        e.contains("`S` is a spi-bus on board t, not a resource"),
        "{e}"
    );
    let e = b.lookup("GPIO3").unwrap_err();
    assert!(e.contains("write") || e.contains("`@GPIO3`"), "{e}");
    let e = errors(&format!(
        "{PROBE_BOARD}eddy-probe \"LDC\" bus=\"S\" {{ }}\n"
    ));
    assert!(has(&e, "is a spi-bus") || has(&e, "not an i2c-bus"));
}

/// The writable flash window is the chip's flash after the bootloader's
/// offset on every board (user decision 2026-12-05; ksk-b7tb): the H723
/// behind Katapult writes 0x0802_0000..0x0808_0000 (384 KiB).
#[test]
fn the_window_is_the_chips_flash_after_the_offset() {
    let h = Board::load(boards_dir().join("btt-octopus-v1.1-h723.board.kdl")).unwrap();
    assert_eq!((h.mcu.window_end_kib(), h.mcu.window_kib()), (512, 384));
    let skr = Board::load(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert_eq!((skr.mcu.window_end_kib(), skr.mcu.window_kib()), (512, 504));
    let ebb = Board::load(boards_dir().join("btt-ebb36-v1.2.board.kdl")).unwrap();
    assert_eq!((ebb.mcu.window_end_kib(), ebb.mcu.window_kib()), (128, 120));
}

/// `flash-size=` is not a property of `bootloader` (removed with the user
/// decision of 2026-12-05).
#[test]
fn the_bootloader_takes_no_flash_size() {
    let e = errors(&MINI.replace("offset=0x2000", "offset=0x2000 flash-size=0x80000"));
    assert!(
        has(&e, "unknown property `flash-size` on `bootloader`"),
        "{e:?}"
    );
}

/// `build_word::RP2040_IMAGE_BOOT2` claims the boot2 every RP2040 image
/// carries: embassy-rp 0.10.0's `boot2-generic-03h`, the blob of
/// rp2040-boot2 0.3.0 (assembled with flash clock divider 2). Nothing in
/// the build connects the two, so this pins the firmware's choice of
/// feature and versions next to the constant: a change of any of them
/// (K-623, an embassy-rp or rp2040-boot2 update) fails here until the
/// boot2 row is checked and, if needed, a new row added (K-622 review
/// finding 4).
#[test]
fn rp2040_boot2_row_matches_the_firmware_build() {
    use crate::build_word::{RP_BOOT2_ROWS, RP2040_IMAGE_BOOT2};
    let fw = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fw");
    let manifest = std::fs::read_to_string(fw.join("kiseki-fw-rp/Cargo.toml")).unwrap();
    let features = manifest
        .lines()
        .find(|l| l.trim_start().starts_with("rp2040 ="))
        .expect("the rp2040 feature of kiseki-fw-rp");
    let boot2: Vec<&str> = features
        .split('"')
        .filter(|s| s.starts_with("embassy-rp/boot2-"))
        .collect();
    assert_eq!(boot2, ["embassy-rp/boot2-generic-03h"], "{features}");
    let lock = std::fs::read_to_string(fw.join("Cargo.lock")).unwrap();
    let version = |name: &str| -> Vec<String> {
        lock.split("[[package]]")
            .filter(|p| p.lines().any(|l| l.trim() == format!("name = \"{name}\"")))
            .filter_map(|p| {
                p.lines()
                    .find_map(|l| l.trim().strip_prefix("version = "))
                    .map(|v| v.trim_matches('"').to_string())
            })
            .collect()
    };
    assert_eq!(version("embassy-rp"), ["0.10.0"]);
    assert_eq!(version("rp2040-boot2"), ["0.3.0"]);
    assert_eq!(
        RP_BOOT2_ROWS
            .iter()
            .find(|r| r.0 == RP2040_IMAGE_BOOT2)
            .map(|r| r.1),
        Some("GENERIC_03h boot2, flash clock divider 2")
    );
}

#[test]
fn led_normal_steady() {
    let with = |node: &str| load_text(&format!("{MINI}{node}\n"));
    let plain = with("led \"L\" pin=\"PA5\"").unwrap();
    let blink = with("led \"L\" pin=\"PA5\" normal=\"blink\"").unwrap();
    let steady = with("led \"L\" pin=\"PA5\" normal=\"steady\"").unwrap();
    assert!(!plain.status_led().unwrap().1.steady);
    assert_eq!(plain.hash(), blink.hash());
    assert!(steady.status_led().unwrap().1.steady);
    assert_ne!(plain.hash(), steady.hash());
    // Meaningless on an `output`, and only two values.
    assert!(has(
        &errors(&format!(
            "{MINI}output \"O\" pin=\"PA5\" normal=\"steady\"\n"
        )),
        "normal"
    ));
    assert!(!errors(&format!("{MINI}led \"L\" pin=\"PA5\" normal=\"on\"\n")).is_empty());
    // Only the status LED (named STATUS, else the first) may be steady.
    let two = |a: &str, b: &str| load_text(&format!("{MINI}{a}\n{b}\n"));
    let e = two(
        "led \"A\" pin=\"PA5\"",
        "led \"B\" pin=\"PA6\" normal=\"steady\"",
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("led `B`") && e.contains("status LED"), "{e}");
    let ok = two(
        "led \"A\" pin=\"PA5\"",
        "led \"STATUS\" pin=\"PA6\" normal=\"steady\"",
    )
    .unwrap();
    assert_eq!(ok.status_led().unwrap().0.name, "STATUS");
    assert!(ok.status_led().unwrap().1.steady);
    let zero = Board::load(boards_dir().join("sovol-zero-main.board.kdl")).unwrap();
    assert!(zero.status_led().unwrap().1.steady);
}

// ------------------------------------------------------------------ effective

/// Every board file (stock and simulator-only) that loads, printed merged
/// (`Board::effective`) and saved under its own name alone in a directory,
/// loads to the same board: the same hash and the same values.
#[test]
fn effective_board_files_load_to_the_same_board() {
    let mut n = 0;
    for dir in [boards_dir(), boards_dir().join("../sim")] {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().ends_with(FILE_SUFFIX))
            .collect();
        files.sort();
        for f in files {
            let text = Board::effective(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            assert!(!text.contains("\nbased-on "), "{text}");
            let name = f.file_name().unwrap().to_str().unwrap();
            let d = dir_with(&[(name, &text)]);
            let b = Board::load(d.join(name));
            // An abstract base (no `mcu`) loads in neither form.
            let Ok(a) = Board::load(&f) else {
                assert!(b.is_err(), "{name}");
                let _ = std::fs::remove_dir_all(d);
                continue;
            };
            let b = b.unwrap_or_else(|e| panic!("{name}: {e}\n{text}"));
            assert_eq!(a.hash(), b.hash(), "{name}\n{text}");
            let values = |x: &Board| {
                format!(
                    "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
                    x.info,
                    x.mcu,
                    x.links,
                    x.buses,
                    x.resources,
                    x.jumpers,
                    x.shared,
                    x.eddy_probes
                        .iter()
                        .map(|p| (&p.name, &p.bus, &p.children))
                        .collect::<Vec<_>>()
                )
            };
            assert_eq!(values(&a), values(&b), "{name}");
            let _ = std::fs::remove_dir_all(d);
            n += 1;
        }
    }
    assert!(n >= 13, "{n} board files");
}

/// A derived board names the base file's lines and its own.
#[test]
fn effective_board_file_names_both_layers() {
    let my = "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard { name \"mine\"; }\n";
    let skr = std::fs::read_to_string(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let d = dir_with(&[
        ("my-skr.board.kdl", my),
        ("btt-skr-mini-e3-v3.0.board.kdl", &skr),
    ]);
    let text = Board::effective(d.join("my-skr.board.kdl")).unwrap();
    assert!(
        text.contains("    name \"mine\"  // my-skr.board.kdl:3\n"),
        "{text}"
    );
    assert!(
        text.contains("board {  // btt-skr-mini-e3-v3.0.board.kdl:"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(d);
}

/// Pin names are in the chip's notation: an `STM32` board refuses `GPIO<n>`
/// names and the USB pins, an RP2040 board refuses `P<port><n>` names and
/// `GPIO30` and up.
#[test]
fn pin_names_must_fit_the_chip() {
    // STM32 board: the SKR's STEP and ENABLE pins renamed to RP names.
    let e = errors(&MINI.replace("step \"PB13\"", "step \"GPIO5\""));
    assert!(
        has(&e, "pin `GPIO5` does not exist on the STM32G0B1RE"),
        "{e:?}"
    );
    let e = errors(&MINI.replace("\"PB14\"", "\"GPIO21\""));
    assert!(has(&e, "pin `GPIO21` does not exist"), "{e:?}");
    let e = errors(&MINI.replace("rx=\"PC11\"", "rx=\"USB_DP\""));
    assert!(has(&e, "pin `USB_DP` does not exist"), "{e:?}");
    // The real SKR file with a STEP pin renamed.
    let skr = std::fs::read_to_string(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    assert!(skr.contains("step \"PB13\""));
    let e = errors(&skr.replacen("step \"PB13\"", "step \"GPIO5\"", 1));
    assert!(has(&e, "pin `GPIO5` does not exist"), "{e:?}");

    // RP2040 board: the Eddy's file with a P-name, and a GPIO past 29.
    let eddy = std::fs::read_to_string(boards_dir().join("btt-eddy-usb.board.kdl")).unwrap();
    assert!(eddy.contains("\"GPIO21\""));
    let e = errors(&eddy.replacen("\"GPIO21\"", "\"PB13\"", 1));
    assert!(has(&e, "pin `PB13` does not exist on the RP2040"), "{e:?}");
    let e = errors(&eddy.replacen("\"GPIO21\"", "\"GPIO30\"", 1));
    assert!(
        has(&e, "pin `GPIO30` does not exist on the RP2040"),
        "{e:?}"
    );
    assert!(Board::load(boards_dir().join("btt-eddy-usb.board.kdl")).is_ok());
}

/// A timer channel the pin has but the firmware keeps for itself (G0B1:
/// TIM2 the device tick, TIM16 the CAN entropy source) loads with a
/// warning; a channel the firmware drives loads clean.
#[test]
fn firmware_reserved_timer_channels_warn() {
    let with = |extra: &str| {
        load_text(&MINI.replace("pwm-output \"FAN0\" pin=\"PC6\" active-low=#false", extra))
            .unwrap()
    };
    let b = with("pwm-output \"FAN0\" pin=\"PA0\" active-low=#false pwm=\"TIM2_CH1\"");
    assert_eq!(b.warnings.len(), 1, "{:?}", b.warnings);
    let w = &b.warnings[0];
    assert!(
        w.message
            .contains("pwm-output `FAN0`: TIM2_CH1: TIM2 is the firmware's device tick"),
        "{w:?}"
    );
    assert!(w.location.is_some());
    let h = b.hash();
    // The warning is not part of the board: the hash is the one without it.
    assert_eq!(
        h,
        with("pwm-output \"FAN0\" pin=\"PA0\" active-low=#false pwm=\"TIM2_CH1\"").hash()
    );
    assert!(
        with("pwm-output \"FAN0\" pin=\"PC6\" active-low=#false pwm=\"TIM3_CH1\"")
            .warnings
            .is_empty()
    );
    let b = with(
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false\nneopixel \"RGB\" pin=\"PB8\" timer=\"TIM16_CH1\"",
    );
    assert!(
        has(
            &b.warnings,
            "neopixel `RGB`: TIM16_CH1: the firmware does not drive the LED line from it: TIM16 is the firmware's CAN nonce entropy"
        ),
        "{:?}",
        b.warnings
    );
    let b = with(
        "pwm-output \"FAN0\" pin=\"PC6\" active-low=#false\nneopixel \"RGB\" pin=\"PB9\" timer=\"TIM17_CH1\"",
    );
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
}

/// The chip select of an on-board SPI device (eeprom, sd-card,
/// accelerometer, rtd) is a pin use: listed by `pin_map`, and a clash
/// with another use is the pin-conflict error naming `<name> cs`.
#[test]
fn device_chip_selects_are_pin_uses() {
    let bus = "spi-bus \"SPI1-BUS\" peripheral=\"SPI1\" sck=\"PA5\" miso=\"PA6\" mosi=\"PA7\"";
    for dev in [
        "eeprom \"DEV\" kind=\"at25\"",
        "sd-card \"DEV\"",
        "accelerometer \"DEV\" kind=\"adxl345\"",
        "rtd \"DEV\" kind=\"max31865\"",
    ] {
        let text = |cs: &str| format!("{MINI}\n{bus}\n{dev} spi-bus=\"SPI1-BUS\" cs=\"{cs}\"\n");
        let b = load_text(&text("PA4")).unwrap_or_else(|e| panic!("{dev}: {e:?}"));
        let pa4 = b
            .pin_map()
            .into_iter()
            .find(|p| p.pin.as_str() == "PA4")
            .unwrap();
        assert_eq!(pa4.users, ["DEV cs"], "{dev}");
        let e = errors(&text("PC8"));
        assert!(has(&e, "MCU pin PC8 is used by"), "{dev}: {e:?}");
        assert!(has(&e, "DEV cs"), "{dev}: {e:?}");
    }
}
