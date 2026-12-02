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
        "format-version 1\n{extra}\ndevice \"main\" board=\"{board}\" {{\n    link \"usb\" sim=#true\n    jumper \"X-DIAG\" off\n    jumper \"Y-DIAG\" off\n    jumper \"Z-DIAG\" off\n}}\nkinematics \"cartesian\" {{\n    max-velocity 200\n    max-accel 2000\n    x \"x\"\n    y \"y\"\n    z \"z\"\n}}\n\
stepper \"x\" motor=\"main:X\" {{\n    rotation-distance 40\n    run-current 0.5\n}}\n\
stepper \"y\" motor=\"main:Y\" {{\n    rotation-distance 40\n    run-current 0.5\n}}\n\
stepper \"z\" motor=\"main:Z\" {{\n    rotation-distance 8\n    run-current 0.5\n}}\n\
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
    let text = c.summary();
    assert!(
        text.contains("board file:") && text.contains("also exists in"),
        "{text}"
    );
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
fn based_on_is_found_beside_the_board_then_in_the_search_list() {
    let d = dir("basedon");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("lib"), SKR);
    std::fs::write(
        d.join("cfg/mine.board.kdl"),
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n vendor \"V\"\n revision \"1\"\n}\n",
    )
    .unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("mine", "")).unwrap();
    let e = first_error(load(&d.join("cfg/p.kdl"), vec![]));
    assert!(e.contains("base board"), "{e}");
    load(&d.join("cfg/p.kdl"), vec![d.join("lib")])
        .map_err(|e| e.to_string())
        .unwrap();
}

#[test]
fn the_example_configs_load_with_no_option() {
    for f in [
        "printers/ender3-skr-mini.kdl",
        "printers/ender3-hwtest.kdl",
        "printers/trident-octopus-ebb36.kdl",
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
        root().join("configs/printers/ender3-skr-mini.kdl"),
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
