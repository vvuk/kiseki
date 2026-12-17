// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A board's `eddy-probe` node named by a printer config with `from=`
//!: merge, child override,
//! refusals, an unnamed board probe staying invisible.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::eddy_probe::EddyProbeBusConfig;
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A board based on the Eddy USB whose probe node is `probe`.
fn eddy_board(probe: &str) -> String {
    format!(
        "format-version 1\nbased-on \"btt-eddy-usb\"\nboard {{ name \"t\"; vendor \"t\"; revision \"1\"; }}\n{probe}\n"
    )
}

/// The Eddy USB's probe bus, declared (a device opens a bus only when the
/// config declares it, user decision 2026-12-08).
const LDC_BUS: &str = "i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\"\n";

/// The Ender 3 without a probe (`tests/data/ender3-no-probe.kdl`) plus an Eddy USB device on `board`, then `tail`.
fn printer(board: &str, tail: &str) -> String {
    format!(
        "include \"ender3-no-probe.kdl\"\nformat-version 1\ndevice \"eddy\" board=\"{board}\" {{\n    link \"usb\" id=\"eddy\"\n}}\n{tail}\n"
    )
}

fn dir(test: &str, files: &[(&str, &str)]) -> (PathBuf, LoadOptions) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("board-probe-{test}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (n, t) in files {
        std::fs::write(d.join(n), t).unwrap();
    }
    // a test board's base is looked up beside it
    std::fs::copy(
        root().join("configs/boards/btt-eddy-usb.board.kdl"),
        d.join("btt-eddy-usb.board.kdl"),
    )
    .unwrap();
    let opts = LoadOptions {
        board_dirs: vec![d.clone(), root().join("configs/boards")],
        include_dirs: vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")],
        ..Default::default()
    };
    (d, opts)
}

fn load(test: &str, files: &[(&str, &str)]) -> Result<PrinterConfig, Error> {
    let (d, opts) = dir(test, files);
    PrinterConfig::load(d.join(files[0].0), &opts)
}

fn view(test: &str, files: &[(&str, &str)]) -> Result<FirmwareView, Error> {
    let (d, opts) = dir(test, files);
    PrinterConfig::load_firmware(d.join(files[0].0), &opts)
}

fn errs(r: Result<impl std::fmt::Debug, Error>) -> Vec<Diagnostic> {
    match r {
        Ok(v) => panic!("expected errors, loaded {v:?}"),
        Err(e) => {
            println!("{e}");
            e.0
        }
    }
}

fn has(e: &[Diagnostic], msg: &str) -> bool {
    e.iter().any(|d| d.message.contains(msg))
}

#[test]
fn from_takes_the_boards_bus_and_children() {
    let c = load(
        "plain",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("{LDC_BUS}eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" {{ calibration-xy 100 100;  }}"),
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!(c.devices[p.device].name, "eddy");
    assert!(matches!(&p.bus, EddyProbeBusConfig::Board { name, .. } if name == "LDC-I2C-BUS"));
    // the board's facts: 400 kHz, no internal pull-ups, 12 MHz external clock
    assert_eq!(p.i2c_khz, 400);
    assert!(!p.i2c_internal_pull_ups);
    assert_eq!(p.clock_hz, 12_000_000.0);
    assert_eq!(p.address, 0x2A);
}

#[test]
fn a_printer_child_replaces_the_board_child_whole() {
    let c = load(
        "override",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("{LDC_BUS}eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" {{\ncalibration-xy 100 100;\n    reference-clock \"external\" hz=20_000_000\n    offset x=1 y=2\n}}"),
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    // `hz=` of the board's reference-clock is not merged into the printer's
    assert_eq!(p.clock_hz, 20e6);
    assert_eq!(p.offset, (1.0, 2.0));
}

/// ksk-i5di: the bus's clock and pull-ups are the bus's; a printer
/// `i2c-bus ... from=` overrides a board bus child by child, and the
/// probe on that board bus (by its board probe) gets them.
#[test]
fn a_printer_bus_overrides_the_board_bus_child_by_child() {
    let probe = "eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" { calibration-xy 100 100; }";
    let c = load(
        "bus-both",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\" {{ speed-khz 100; internal-pull-ups #true; }}\n{probe}"),
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (100, true));
    // Only the clock: the pull-ups stay the board file's (#false).
    let c = load(
        "bus-speed",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\" {{ speed-khz 100; }}\n{probe}"),
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (100, false));
    // No children: the board's values.
    let c = load(
        "bus-none",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\"\n{probe}"),
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (400, false));
    // A board bus without settings: the defaults (400, #false).
    let board = "format-version 1\nbased-on \"btt-eddy-usb\"\nboard { name \"t\"; vendor \"t\"; revision \"1\"; }\ni2c-bus \"LDC-I2C-BUS\" peripheral=\"I2C0\" scl=\"GPIO21\" sda=\"GPIO20\" { internal-pull-ups #true; }\n";
    let c = load(
        "bus-board-partial",
        &[
            ("p.kdl", &printer("t-eddy", &format!("{LDC_BUS}{probe}"))),
            ("t-eddy.board.kdl", board),
        ],
    );
    let p = c.unwrap().eddy_probe.unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (400, true));
    // Two printer buses on one board bus: refused.
    let e = errs(load(
        "bus-twice",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!(
                    "i2c-bus \"a\" from=\"eddy:LDC-I2C-BUS\"\ni2c-bus \"b\" from=\"eddy:LDC-I2C-BUS\"\n{probe}"
                ),
            ),
        )],
    ));
    assert!(has(&e, "already named by i2c-bus `a`"));
    // A bus named from= may not restate the wiring; an unknown board bus.
    let e = errs(load(
        "bus-wiring",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!(
                    "i2c-bus \"a\" from=\"eddy:LDC-I2C-BUS\" scl=\"eddy:@GPIO21\" sda=\"eddy:@GPIO20\"\n{probe}"
                ),
            ),
        )],
    ));
    assert!(has(&e, "`from=` gives the wiring (the board's bus)"));
    let e = errs(load(
        "bus-unknown",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"a\" from=\"eddy:LCD\"\n{probe}"),
            ),
        )],
    ));
    assert!(has(&e, "has no i2c-bus `LCD`"));
    // the firmware view reads the same nodes (and needs none of the mode)
    let v = view(
        "bus-view",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\" {{ speed-khz 100; }}\n{probe}"),
            ),
        )],
    )
    .unwrap();
    let fp = v.eddy_probe.unwrap();
    assert!(
        matches!(&fp.bus, EddyProbeBusConfig::Board { name, index: 0, .. } if name == "LDC-I2C-BUS")
    );
}

#[test]
fn the_old_bus_children_are_refused_with_the_new_form() {
    for child in ["i2c-khz 100", "i2c-internal-pull-ups #true"] {
        let e = errs(load(
            "old-child",
            &[(
                "p.kdl",
                &printer(
                    "btt-eddy-usb",
                    &format!(
                        "eddy-probe \"e\" from=\"eddy:LDC\" {{ calibration-xy 100 100; {child}; }}"
                    ),
                ),
            )],
        ));
        assert!(has(&e, "moved to the bus"), "{child}");
        assert!(
            e.iter()
                .any(|d| d.help.as_deref().unwrap_or("").contains("i2c-bus")),
            "{child}"
        );
        // and in a board file's probe node
        let board = eddy_board(&format!(
            "eddy-probe \"LDC\" bus=\"LDC-I2C-BUS\" {{ chip \"ldc1612\"; {child}; }}"
        ));
        let (d, _) = dir("old-child-board", &[("t-eddy.board.kdl", &board)]);
        let r = kiseki_board::Board::load_with_search_path(
            d.join("t-eddy.board.kdl"),
            &[d.clone(), root().join("configs/boards")],
        );
        let e = r.unwrap_err().to_string();
        assert!(e.contains("moved to the bus"), "{e}");
    }
}

fn helped(e: &[Diagnostic], want: &str) {
    assert!(
        e.iter()
            .any(|d| d.help.as_deref().unwrap_or("").contains(want)),
        "{e:?}"
    );
}

#[test]
fn from_refuses_wiring_and_unknown_probes() {
    for (k, extra) in [
        ("sensor", "sensor=\"eddy:LDC\""),
        ("scl", "scl=\"eddy:@GPIO21\" sda=\"eddy:@GPIO20\""),
    ] {
        let e = errs(load(
            &format!("wiring-{k}"),
            &[(
                "p.kdl",
                &printer(
                    "btt-eddy-usb",
                    &format!(
                        "eddy-probe \"e\" from=\"eddy:LDC\" {extra} {{ calibration-xy 100 100; }}"
                    ),
                ),
            )],
        ));
        assert!(has(&e, "moved to an `i2c-bus` node"), "{k}");
        helped(
            &e,
            "`i2c-bus \"e\" from=\"eddy:<board i2c-bus>\"`, and write `eddy-probe \"e\" from=\"eddy:LDC\" bus=\"e\"`",
        );
    }
    // Without `from=`, the help is the declaration of what the node says.
    for (k, extra, want) in [
        (
            "sensor",
            "sensor=\"main:I2C1-BUS\"",
            "`i2c-bus \"e\" from=\"main:I2C1-BUS\"` and `eddy-probe \"e\" bus=\"e\"`",
        ),
        (
            "pins",
            "scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"",
            "`i2c-bus \"e\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"` and `eddy-probe \"e\" bus=\"e\"`",
        ),
    ] {
        let node = format!("eddy-probe \"e\" {extra} {{ calibration-xy 100 100; }}");
        let e = errs(load(
            &format!("old-{k}"),
            &[("p.kdl", &printer("btt-eddy-usb", &node))],
        ));
        helped(&e, want);
    }
    // A board probe names its declared bus (user decision 2026-12-08):
    // without `bus=`, the error names the declaration to write.
    for t in ["wiring-nobus", "wiring-nobus-view"] {
        let files: &[(&str, &str)] = &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100; }",
            ),
        )];
        let e = if t.ends_with("view") {
            errs(view(t, files))
        } else {
            errs(load(t, files))
        };
        assert!(
            has(
                &e,
                "is on board i2c-bus `LDC-I2C-BUS`, which the config does not declare"
            ),
            "{e:?}"
        );
        assert!(
            e.iter().any(|d| d.help.as_deref().unwrap_or("").contains(
                "`i2c-bus \"ldc-i2c\" from=\"eddy:LDC-I2C-BUS\"` and `eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc-i2c\"`"
            )),
            "{e:?}"
        );
    }
    // Its bus must be the board probe's.
    let e = errs(load(
        "wiring-otherbus",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\neddy-probe \"e\" from=\"eddy:LDC\" bus=\"b\" { calibration-xy 100 100; }",
            ),
        )],
    ));
    assert!(
        has(
            &e,
            "i2c-bus `b` is not the bus the board's probe is on (board i2c-bus `LDC-I2C-BUS` of device `eddy`)"
        ),
        "{e:?}"
    );
    let e = errs(load(
        "unknown",
        &[(
            "p.kdl",
            &printer("btt-eddy-usb", "eddy-probe \"e\" from=\"eddy:LCD\" { }"),
        )],
    ));
    assert!(has(&e, "board `btt-eddy-usb` has no eddy-probe `LCD`"));
    assert!(
        e.iter()
            .any(|d| d.help.as_deref().unwrap_or("").contains("LDC"))
    );
    // a board without a probe
    let e = errs(load(
        "none",
        &[(
            "p.kdl",
            &printer("btt-eddy-usb", "eddy-probe \"e\" from=\"main:LDC\" { }"),
        )],
    ));
    assert!(has(&e, "has no eddy-probe `LDC`"));
    // and the same in the firmware view
    let e = errs(view(
        "unknown-view",
        &[(
            "p.kdl",
            &printer("btt-eddy-usb", "eddy-probe \"e\" from=\"eddy:LCD\" { }"),
        )],
    ));
    assert!(has(&e, "has no eddy-probe `LCD`"));
}

#[test]
fn a_bad_board_value_is_reported_at_the_board_files_line() {
    let board = eddy_board(
        "eddy-probe \"LDC\" bus=\"LDC-I2C-BUS\" {\n    reference-clock \"external\" hz=12_000_000\n    chip \"ldc1612\" address=0x30\n}",
    );
    let e = errs(load(
        "bad-value",
        &[
            (
                "p.kdl",
                &printer(
                    "t-eddy",
                    "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  reference-clock \"external\" hz=20_000_000; }",
                ),
            ),
            ("t-eddy.board.kdl", &board),
        ],
    ));
    let d = e
        .iter()
        .find(|d| d.message.contains("address 0x30"))
        .unwrap();
    assert!(d.file.ends_with("t-eddy.board.kdl"), "{}", d.file.display());
    assert_eq!(d.location.unwrap().0, 6);
    // the printer may replace the bad child: then it is never read
    load(
        "bad-value-replaced",
        &[
            (
                "p.kdl",
                &printer(
                    "t-eddy",
                    &format!("{LDC_BUS}eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" {{ calibration-xy 100 100;  reference-clock \"external\" hz=20_000_000; chip \"ldc1612\"; }}"),
                ),
            ),
            ("t-eddy.board.kdl", &board),
        ],
    )
    .unwrap();
    // `board check`'s reader finds it without a printer config
    let (d, _) = dir("bad-value-check", &[("t-eddy.board.kdl", &board)]);
    let b = kiseki_board::Board::load_with_search_path(
        d.join("t-eddy.board.kdl"),
        &[d.clone(), root().join("configs/boards")],
    )
    .unwrap();
    let ce = eddy_probe::check_board_probes(&b);
    assert!(has(&ce, "address 0x30"), "{ce:?}");
    // the shipped board reads clean
    let b =
        kiseki_board::Board::load(root().join("configs/boards/btt-eddy-usb.board.kdl")).unwrap();
    assert!(eddy_probe::check_board_probes(&b).is_empty());
}

#[test]
fn chip_is_needed_from_one_side() {
    // A new node (the base's, with its chip, removed first).
    let board = eddy_board(
        "remove eddy-probe \"LDC\"\neddy-probe \"LDC\" bus=\"LDC-I2C-BUS\" { reference-clock \"external\" hz=12_000_000; }",
    );
    let e = errs(load(
        "no-chip",
        &[
            (
                "p.kdl",
                &printer(
                    "t-eddy",
                    "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  reference-clock \"external\" hz=20_000_000; }",
                ),
            ),
            ("t-eddy.board.kdl", &board),
        ],
    ));
    assert!(has(&e, "needs `chip`"));
    load(
        "chip-from-printer",
        &[
            (
                "p.kdl",
                &printer(
                    "t-eddy",
                    &format!("{LDC_BUS}eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" {{ calibration-xy 100 100;  chip \"ldc1612\"; reference-clock \"external\" hz=20_000_000; }}"),
                ),
            ),
            ("t-eddy.board.kdl", &board),
        ],
    )
    .unwrap();
}

#[test]
fn an_unnamed_board_probe_is_invisible() {
    let c = load("unnamed", &[("p.kdl", &printer("btt-eddy-usb", ""))]).unwrap();
    assert!(c.eddy_probe.is_none());
    let v = view("unnamed-view", &[("p.kdl", &printer("btt-eddy-usb", ""))]).unwrap();
    assert!(v.eddy_probe.is_none());
}

/// ksk-i5di review: one wire pair has one `i2c-bus`; an unused one warns;
/// the summary shows the clock and pull-ups in force.
#[test]
fn one_description_per_wire_pair_unused_bus_silent_summary_shows_mode() {
    let probe = "eddy-probe \"e\" from=\"eddy:LDC\" bus=\"ldc\" { calibration-xy 100 100; }";
    // A pin-form bus on the wires of a named board bus: refused.
    let e = errs(load(
        "wires-named",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!(
                    "i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\" {{ speed-khz 100; internal-pull-ups #true; }}\ni2c-bus \"alias\" scl=\"eddy:@GPIO21\" sda=\"eddy:@GPIO20\" {{ speed-khz 400; }}\n{probe}"
                ),
            ),
        )],
    ));
    assert!(
        has(&e, "i2c-bus `alias` is on the same wires as i2c-bus `ldc`"),
        "{e:?}"
    );
    // On the wires of a board bus no printer bus names: refused too.
    let e = errs(load(
        "wires-unnamed",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"alias\" scl=\"eddy:@GPIO21\" sda=\"eddy:@GPIO20\"\n{probe}"),
            ),
        )],
    ));
    assert!(has(&e, "of the board's i2c-bus `LDC-I2C-BUS`"), "{e:?}");
    // Two pin-form buses on the same pins: refused.
    let e = errs(load(
        "wires-pins",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "i2c-bus \"a\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\ni2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\n",
            ),
        )],
    ));
    assert!(
        has(&e, "i2c-bus `b` is on the same wires as i2c-bus `a`"),
        "{e:?}"
    );
    // An i2c-bus no probe uses: accepted without a warning (user 2026-12-02).
    let c = load(
        "unused",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!(
                    "i2c-bus \"spare\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"\n{LDC_BUS}{probe}"
                ),
            ),
        )],
    )
    .unwrap();
    assert!(
        !c.warnings.iter().any(|w| w.message.contains("spare")),
        "{:?}",
        c.warnings
    );
    // The summary carries the mode.
    let c = load(
        "used",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                &format!("i2c-bus \"ldc\" from=\"eddy:LDC-I2C-BUS\" {{ speed-khz 100; internal-pull-ups #true; }}\n{probe}"),
            ),
        )],
    )
    .unwrap();
    assert!(
        !c.warnings
            .iter()
            .any(|w| w.message.contains("not used by any probe"))
    );
    assert!(
        c.summary().contains(", 100 kHz, internal pull-ups on"),
        "{}",
        c.summary()
    );
}

#[test]
fn a_reference_to_a_node_that_failed_to_build_makes_no_kind_claim() {
    // The bus exists but its pin is wrong: its own error is reported, the
    // probe's reference to it never says "`probe` is an i2c-bus".
    let e = errs(load(
        "failed-bus",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "i2c-bus \"probe\" scl=\"main:EXP9.4\" sda=\"main:EXP1.5\"\neddy-probe \"e\" bus=\"probe\" { chip \"ldc1612\" address=0x2a; calibration-xy 100 100; }",
            ),
        )],
    ));
    assert!(has(&e, "no resource named `EXP9`"), "{e:?}");
    assert!(!has(&e, "`probe` is an i2c-bus"), "{e:?}");
}

/// ksk-nbu7: `calibrate { max-descent }` went with the jog; an old config
/// gets a specific message, not the generic unknown-child one.
#[test]
fn calibrate_max_descent_has_a_specific_removal_error() {
    let e = errs(load(
        "max-descent",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100; calibrate { max-descent 3 } }",
            ),
        )],
    ));
    assert!(has(&e, "max-descent` was removed"), "{e:?}");
    assert!(has(&e, "delete this line"), "{e:?}");
}
