// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A board's `eddy-probe` node named by a printer config with `from=`
//! (docs/board-mode-config-proposal.md section 3): merge, child override,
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

/// The Ender 3 bench machine plus an Eddy USB device on `board`, then `tail`.
fn printer(board: &str, tail: &str) -> String {
    format!(
        "include \"ender3-hwtest.kdl\"\nformat-version 1\ndevice \"eddy\" board=\"{board}\" {{\n    link \"usb\" id=\"eddy\"\n}}\n{tail}\n"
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
        include_dirs: vec![root().join("configs/printers")],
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
                "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  }",
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!(c.devices[p.device].name, "eddy");
    assert!(matches!(&p.bus, EddyProbeBusConfig::Board { name, .. } if name == "LDC"));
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
                "eddy-probe \"e\" from=\"eddy:LDC\" {\ncalibration-xy 100 100;\n    i2c-khz 100\n    i2c-internal-pull-ups #true\n    reference-clock \"external\" hz=20_000_000\n    offset x=1 y=2\n}",
            ),
        )],
    )
    .unwrap();
    let p = c.eddy_probe.unwrap();
    assert_eq!(p.i2c_khz, 100);
    assert!(p.i2c_internal_pull_ups);
    // `hz=` of the board's reference-clock is not merged into the printer's
    assert_eq!(p.clock_hz, 20e6);
    assert_eq!(p.offset, (1.0, 2.0));
    // the firmware view merges the bus mode the same way
    let v = view(
        "override-view",
        &[(
            "p.kdl",
            &printer(
                "btt-eddy-usb",
                "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  i2c-khz 100; }",
            ),
        )],
    )
    .unwrap();
    let fp = v.eddy_probe.unwrap();
    assert_eq!(fp.i2c_khz, 100);
    assert!(!fp.i2c_internal_pull_ups);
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
        assert!(has(&e, "`from=` gives the wiring"), "{k}");
        assert!(has(&e, &format!("drop `{k}=`")), "{k}");
    }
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
    let board =
        eddy_board("eddy-probe \"LDC\" bus=\"LDC\" {\n    chip \"ldc1612\"\n    i2c-khz 300\n}");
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
        .find(|d| d.message.contains("`i2c-khz` 300"))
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
                    "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  reference-clock \"external\" hz=20_000_000; i2c-khz 100; }",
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
    assert!(has(&ce, "`i2c-khz` 300"), "{ce:?}");
    // the shipped board reads clean
    let b =
        kiseki_board::Board::load(root().join("configs/boards/btt-eddy-usb.board.kdl")).unwrap();
    assert!(eddy_probe::check_board_probes(&b).is_empty());
}

#[test]
fn chip_is_needed_from_one_side() {
    let board = eddy_board("eddy-probe \"LDC\" bus=\"LDC\" { i2c-khz 100; }");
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
                    "eddy-probe \"e\" from=\"eddy:LDC\" { calibration-xy 100 100;  chip \"ldc1612\"; reference-clock \"external\" hz=20_000_000; }",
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
