// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Board and include search: `--board-dir` directories, the config's own
//! directory, `boards/` beside it and `../boards/`; includes beside the
//! including file, then `--include-dir`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(test: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("search-{test}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn skr_board() -> PathBuf {
    root().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl")
}

const AXES: &str = "axis \"x\" {\n position-min 0\n position-max 200\n}\naxis \"y\" {\n position-min 0\n position-max 200\n}\naxis \"z\" {\n position-min 0\n position-max 200\n}\n";

fn config(board: &str, extra: &str) -> String {
    format!(
        "format-version 1\n{extra}\ndevice \"main\" board=\"{board}\" {{\n    link \"usb\" sim=#true\n    jumper \"X-DIAG\" off\n    jumper \"Y-DIAG\" off\n    jumper \"Z-DIAG\" off\n}}\nkinematics \"cartesian\" {{\n    max-velocity 200\n    max-accel 2000\n    x \"stepper-x\"\n    y \"stepper-y\"\n    z \"stepper-z\"\n}}\n\
stepper \"stepper-x\" motor=\"main:X\" {{\n    rotation-distance 40\n    run-current 0.5\n}}\n\
stepper \"stepper-y\" motor=\"main:Y\" {{\n    rotation-distance 40\n    run-current 0.5\n}}\n\
stepper \"stepper-z\" motor=\"main:Z\" {{\n    rotation-distance 8\n    run-current 0.5\n}}\n\
{}",
        if extra.contains("include") { "" } else { AXES }
    )
}

fn none() -> LoadOptions {
    LoadOptions::default()
}

fn first_error(r: Result<PrinterConfig, Error>) -> String {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.to_string(),
    }
}

fn load(p: &Path, board_dirs: Vec<PathBuf>) -> Result<PrinterConfig, Error> {
    PrinterConfig::load(
        p,
        &LoadOptions {
            board_dirs,
            ..Default::default()
        },
    )
}

fn put_board(dir: &Path, id: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(skr_board(), dir.join(format!("{id}.board.kdl"))).unwrap();
}

const SKR: &str = "btt-skr-mini-e3-v3.0";

#[test]
fn the_three_defaults_find_a_board_and_the_id_and_hash_do_not_depend_on_where() {
    let mut hashes = Vec::new();
    for (test, board_at) in [
        ("own", "cfg"),
        ("boards", "cfg/boards"),
        ("sibling", "boards"),
    ] {
        let d = dir(&format!("defaults-{test}"));
        std::fs::create_dir_all(d.join("cfg")).unwrap();
        put_board(&d.join(board_at), SKR);
        std::fs::write(d.join("cfg/p.kdl"), config(SKR, "")).unwrap();
        let c = load(&d.join("cfg/p.kdl"), vec![])
            .map_err(|e| e.to_string())
            .unwrap();
        assert_eq!(c.devices[0].board.id, SKR);
        assert_eq!(
            std::fs::canonicalize(&c.devices[0].board_file).unwrap(),
            std::fs::canonicalize(d.join(board_at).join(format!("{SKR}.board.kdl"))).unwrap()
        );
        hashes.push((c.devices[0].board.hash(), c.expected_build(0)));
    }
    assert!(hashes.windows(2).all(|w| w[0] == w[1]));
}

#[test]
fn defaults_are_relative_to_the_config_file_not_the_working_directory() {
    // The test process runs with its working directory in the crate; a
    // `boards/` there must not matter, and `../boards` is taken from the
    // config file's directory.
    let d = dir("relative");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config(SKR, "")).unwrap();
    let e = first_error(load(&d.join("cfg/p.kdl"), vec![]));
    assert!(e.contains("not found"), "{e}");
    put_board(&d.join("boards"), SKR);
    load(&d.join("cfg/p.kdl"), vec![])
        .map_err(|e| e.to_string())
        .unwrap();
}

#[test]
fn board_dirs_come_first_in_the_order_given_and_the_shadowed_copy_is_reported() {
    let d = dir("order");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("cfg"), SKR);
    put_board(&d.join("one"), SKR);
    put_board(&d.join("two"), SKR);
    std::fs::write(d.join("cfg/p.kdl"), config(SKR, "")).unwrap();
    let c = load(&d.join("cfg/p.kdl"), vec![d.join("one"), d.join("two")])
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        d.join("one").join(format!("{SKR}.board.kdl"))
    );
    assert_eq!(c.devices[0].shadowed_boards.len(), 2);
    assert!(c.summary().contains("board file:"), "{}", c.summary());
    // The shadowed copy is a warning, which the program prints in its own
    // style (not repeated inside the summary).
    let warnings = c
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(warnings.contains("also exists in"), "{warnings}");
    let c = load(&d.join("cfg/p.kdl"), vec![d.join("two"), d.join("one")])
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        d.join("two").join(format!("{SKR}.board.kdl"))
    );
}

#[test]
fn a_path_or_suffix_as_a_board_is_an_error() {
    let d = dir("paths");
    put_board(&d.join("boards"), SKR);
    for bad in [
        "../boards/btt-skr-mini-e3-v3.0",
        "boards/btt-skr-mini-e3-v3.0",
        "btt-skr-mini-e3-v3.0.board.kdl",
        "/abs/btt-skr-mini-e3-v3.0",
    ] {
        std::fs::write(d.join("p.kdl"), config(bad, "")).unwrap();
        let e = first_error(load(&d.join("p.kdl"), vec![]));
        assert!(e.contains("bare board id"), "{bad}: {e}");
    }
}

#[test]
fn not_found_lists_the_directories_in_order_marking_missing_ones() {
    let d = dir("notfound");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("b"), SKR);
    std::fs::create_dir_all(d.join("nope")).unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("btt-skr-mini-e3-v3", "")).unwrap();
    let e = first_error(load(
        &d.join("cfg/p.kdl"),
        vec![d.join("b"), d.join("nope")],
    ));
    let list = &e[e.find("in order:").unwrap()..];
    let at = |p: PathBuf| list.find(&p.display().to_string()).unwrap_or(usize::MAX);
    let (b, nope, cfg, boards) = (
        at(d.join("b")),
        at(d.join("nope")),
        at(d.join("cfg")),
        at(d.join("cfg/boards")),
    );
    assert!(b < nope && nope < cfg && cfg <= boards, "{e}");
    assert!(e.contains("(does not exist)"), "{e}");
    assert!(e.contains(SKR), "did you mean: {e}");
    assert!(e.contains("--board-dir"), "{e}");
}

#[test]
fn includes_try_the_including_file_then_include_dirs_and_refuse_absolute() {
    let d = dir("include");
    std::fs::create_dir_all(d.join("shared")).unwrap();
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("cfg"), SKR);
    std::fs::write(
        d.join("shared/limits.kdl"),
        format!("format-version 1\n{AXES}"),
    )
    .unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config(SKR, "include \"limits.kdl\"")).unwrap();
    let e = first_error(load(&d.join("cfg/p.kdl"), vec![]));
    assert!(
        e.contains("limits.kdl") && e.contains("searched, in order"),
        "{e}"
    );
    PrinterConfig::load(
        d.join("cfg/p.kdl"),
        &LoadOptions {
            include_dirs: vec![d.join("shared")],
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
    .unwrap();
    std::fs::write(
        d.join("cfg/q.kdl"),
        config(
            SKR,
            &format!("include \"{}\"", d.join("shared/limits.kdl").display()),
        ),
    )
    .unwrap();
    let e = first_error(load(&d.join("cfg/q.kdl"), vec![]));
    assert!(e.contains("absolute path"), "{e}");
}

#[test]
fn based_on_is_found_beside_the_board_only_as_the_build_script_does() {
    let d = dir("basedon");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("lib"), SKR);
    let derived = "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n vendor \"V\"\n revision \"1\"\n}\n";
    std::fs::write(d.join("cfg/mine.board.kdl"), derived).unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("mine", "")).unwrap();
    // The base is in another searched directory: not enough (the firmware
    // build script, `Board::load`, would not find it either).
    let e = first_error(load(&d.join("cfg/p.kdl"), vec![d.join("lib")]));
    assert!(e.contains("base board") && e.contains("cfg"), "{e}");
    assert!(kiseki_board::Board::load(d.join("cfg/mine.board.kdl")).is_err());
    // Beside the derived file it works, and host and `Board::load` agree.
    put_board(&d.join("cfg"), SKR);
    let c = load(&d.join("cfg/p.kdl"), vec![])
        .map_err(|e| e.to_string())
        .unwrap();
    let direct = kiseki_board::Board::load(d.join("cfg/mine.board.kdl")).unwrap();
    assert_eq!(c.devices[0].board.hash(), direct.hash());
    // Derived and base together in a `--board-dir`: found, same hash.
    std::fs::create_dir_all(d.join("lib2")).unwrap();
    put_board(&d.join("lib2"), SKR);
    std::fs::write(d.join("lib2/mine2.board.kdl"), derived).unwrap();
    std::fs::write(d.join("cfg/q.kdl"), config("mine2", "")).unwrap();
    let c2 = load(&d.join("cfg/q.kdl"), vec![d.join("lib2")])
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(c2.devices[0].board_file, d.join("lib2/mine2.board.kdl"));
    assert_eq!(
        c2.devices[0].board.hash(),
        kiseki_board::Board::load(d.join("lib2/mine2.board.kdl"))
            .unwrap()
            .hash()
    );
}

#[test]
fn an_explicit_board_or_include_dir_that_is_not_a_directory_is_an_error() {
    let d = dir("baddirs");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("cfg"), SKR);
    std::fs::write(d.join("cfg/p.kdl"), config(SKR, "")).unwrap();
    std::fs::write(d.join("afile"), "x").unwrap();
    // The board is found beside the config, yet a bad explicit directory fails.
    for bad in [d.join("nonexistent"), d.join("afile")] {
        let e = first_error(load(&d.join("cfg/p.kdl"), vec![bad.clone()]));
        assert!(
            e.contains("--board-dir") && e.contains(&bad.display().to_string()),
            "{e}"
        );
        let r = PrinterConfig::load(
            d.join("cfg/p.kdl"),
            &LoadOptions {
                include_dirs: vec![bad.clone()],
                ..Default::default()
            },
        );
        assert!(first_error(r).contains("--include-dir"));
        let r = PrinterConfig::load_firmware(
            d.join("cfg/p.kdl"),
            &LoadOptions {
                board_dirs: vec![bad],
                ..Default::default()
            },
        );
        assert!(r.err().unwrap().to_string().contains("--board-dir"));
    }
    // The built-in defaults may be absent (no `boards/` here).
    load(&d.join("cfg/p.kdl"), vec![])
        .map_err(|e| e.to_string())
        .unwrap();
}

#[test]
fn a_shadowed_board_is_a_load_warning() {
    let d = dir("shadowwarn");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("cfg"), SKR);
    put_board(&d.join("one"), SKR);
    std::fs::write(d.join("cfg/p.kdl"), config(SKR, "")).unwrap();
    let c = load(&d.join("cfg/p.kdl"), vec![d.join("one")])
        .map_err(|e| e.to_string())
        .unwrap();
    let w: Vec<String> = c.warnings.iter().map(|w| w.to_string()).collect();
    assert!(
        w.iter()
            .any(|w| w.contains("also exists in") && w.contains("using")),
        "{w:?}"
    );
    // No shadow, no warning.
    let c = load(&d.join("cfg/p.kdl"), vec![])
        .map_err(|e| e.to_string())
        .unwrap();
    assert!(
        c.warnings
            .iter()
            .all(|w| !w.to_string().contains("also exists"))
    );
}

#[test]
fn a_missing_board_does_not_cascade_into_homing_errors() {
    let d = dir("cascade");
    std::fs::create_dir_all(&d).unwrap();
    let extra = "axis \"x\" {\n position-min 0\n position-max 200\n homing {\n  direction \"min\"\n  speed 20\n  second-speed 5\n  retract 5\n }\n}\naxis \"y\" {\n position-min 0\n position-max 200\n}\naxis \"z\" {\n position-min 0\n position-max 200\n}\n";
    let text = config("nope", "").replace(AXES, extra);
    std::fs::write(d.join("p.kdl"), text).unwrap();
    let e = first_error(load(&d.join("p.kdl"), vec![]));
    assert!(e.contains("board `nope` not found"), "{e}");
    assert!(
        !e.contains("but no `endstop`") && !e.contains("no eddy-probe"),
        "{e}"
    );
}

#[test]
fn the_example_configs_load_with_no_option() {
    for f in [
        "printers/ender3-skr-mini-test-fixture.kdl",
        "printers/ender3-skr-mini-eddy.kdl",
        "printers/trident-manta-ebb36.kdl",
        "sim/corexy-4z-ebb36.kdl",
        "sim/sovol-zero-sim.kdl",
    ] {
        PrinterConfig::load(root().join("configs").join(f), &none())
            .map_err(|e| format!("{f}: {e}"))
            .unwrap();
    }
}

#[test]
fn a_config_copied_outside_the_repo_needs_board_dir() {
    let d = dir("copied");
    std::fs::copy(
        root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        d.join("p.kdl"),
    )
    .unwrap();
    let e = first_error(PrinterConfig::load(d.join("p.kdl"), &none()));
    assert!(e.contains("not found"), "{e}");
    let c = load(&d.join("p.kdl"), vec![root().join("configs/boards")])
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(c.devices[0].board.id, SKR);
}
