// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Board and include search: `--board-dir` directories, the config's own
//! directory, `boards/` beside it and `../boards/`; includes beside the
//! including file, then `--include-dir`, then the shipped `configs/` the
//! including file is in a child directory of; a release package's `configs/`
//! and `configs/boards/` last.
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

/// A directory `<at>/configs` with the four children that make it a
/// shipped one, `limits.kdl` with the axes in its `printers/`.
fn shipped_configs(at: &Path) -> PathBuf {
    let c = at.join("configs");
    for child in ["boards", "macros", "machines", "printers"] {
        std::fs::create_dir_all(c.join(child)).unwrap();
    }
    put_board(&c.join("boards"), SKR);
    std::fs::write(
        c.join("printers/limits.kdl"),
        format!("format-version 1\n{AXES}"),
    )
    .unwrap();
    c
}

/// The directory above the including file's is searched when it is a
/// shipped `configs/`: from the config, and from an included file reached
/// by `..`.
#[test]
fn an_include_is_found_from_the_shipped_configs_above() {
    let c = shipped_configs(&dir("configs-above"));
    let m = c.join("machines/m.kdl");
    std::fs::write(&m, config(SKR, "include \"printers/limits.kdl\"")).unwrap();
    load(&m, vec![]).map_err(|e| e.to_string()).unwrap();
    assert_eq!(
        PrinterConfig::files(&m, &none())[1],
        c.join("printers/limits.kdl")
    );
    std::fs::write(
        c.join("macros/all.kdl"),
        "format-version 1\ninclude \"printers/limits.kdl\"\n",
    )
    .unwrap();
    std::fs::write(&m, config(SKR, "include \"../macros/all.kdl\"")).unwrap();
    load(&m, vec![]).map_err(|e| e.to_string()).unwrap();
}

/// The rule holds for the config as it is typed: a bare name, `./` and
/// longer relative paths, and through a symlinked directory.
#[test]
fn the_shipped_configs_above_is_found_from_relative_and_symlinked_paths() {
    let d = dir("configs-relative").canonicalize().unwrap();
    let c = shipped_configs(&d);
    std::fs::write(
        c.join("machines/m.kdl"),
        config(SKR, "include \"printers/limits.kdl\""),
    )
    .unwrap();
    std::os::unix::fs::symlink(c.join("machines"), d.join("link")).unwrap();
    let back = std::env::current_dir().unwrap();
    let mut results = Vec::new();
    for (cwd, path) in [
        (c.join("machines"), "m.kdl"),
        (c.join("machines"), "./m.kdl"),
        (c.clone(), "machines/m.kdl"),
        (d.clone(), "configs/machines/m.kdl"),
        (d.clone(), "configs/printers/../machines/m.kdl"),
        (d.clone(), "link/m.kdl"),
    ] {
        std::env::set_current_dir(cwd).unwrap();
        let r = load(Path::new(path), vec![c.join("boards")]);
        results.push((path, r.map(|_| ()).map_err(|e| e.to_string())));
    }
    std::env::set_current_dir(back).unwrap();
    for (path, r) in results {
        assert_eq!(r, Ok(()), "{path}");
    }
}

/// A place that is both above the config and the package's is named once.
#[test]
fn a_place_is_listed_once() {
    let d = dir("configs-once");
    let c = shipped_configs(&d);
    let o = LoadOptions {
        package: Some(d.clone()),
        ..Default::default()
    };
    assert_eq!(
        o.include_places(&c.join("machines")),
        [c.join("machines"), c.clone()]
    );
}

/// Any other parent is not searched: another name, a child directory
/// missing, or `configs/` two levels up.
#[test]
fn only_a_shipped_configs_directly_above_is_searched() {
    let text = config(SKR, "include \"printers/limits.kdl\"");
    let refused = |p: PathBuf| {
        std::fs::write(&p, &text).unwrap();
        let e = first_error(load(&p, vec![]));
        assert!(e.contains("not found"), "{e}");
        let first = p.parent().unwrap().join("printers/limits.kdl");
        assert!(
            e.contains(&format!("searched, in order: {}\n", first.display()))
                || e.ends_with(&format!("searched, in order: {}", first.display())),
            "{e}"
        );
    };
    for child in ["boards", "macros", "machines", "printers"] {
        let c = shipped_configs(&dir(&format!("configs-without-{child}")));
        std::fs::create_dir_all(c.join("mine")).unwrap();
        std::fs::rename(c.join(child), c.join("gone")).unwrap();
        refused(c.join("mine/m.kdl"));
    }
    let d = dir("configs-named");
    let c = shipped_configs(&d);
    std::fs::create_dir_all(c.join("machines/deep")).unwrap();
    refused(c.join("machines/deep/m.kdl"));
    std::fs::rename(&c, d.join("config")).unwrap();
    refused(d.join("config/machines/m.kdl"));
}

/// The order: beside the file, `--include-dir`, the `configs/` above, the
/// release package's.
#[test]
fn the_shipped_configs_above_comes_after_include_dirs_and_before_the_package() {
    let d = dir("configs-order");
    let c = shipped_configs(&d);
    let pkg = shipped_configs(&d.join("pkg"));
    let shared = shipped_configs(&d.join("shared"));
    let m = c.join("machines/m.kdl");
    std::fs::write(&m, config(SKR, "include \"printers/limits.kdl\"")).unwrap();
    let mut o = LoadOptions {
        include_dirs: vec![shared.clone()],
        package: Some(d.join("pkg")),
        ..Default::default()
    };
    let found = |o: &LoadOptions| PrinterConfig::files(&m, o)[1].clone();
    assert_eq!(found(&o), shared.join("printers/limits.kdl"));
    o.include_dirs.clear();
    assert_eq!(found(&o), c.join("printers/limits.kdl"));
    std::fs::remove_file(c.join("printers/limits.kdl")).unwrap();
    assert_eq!(found(&o), pkg.join("printers/limits.kdl"));
}

/// A board's `based-on` base is looked for in the config's board search
/// first, then beside the board file: a board of the user's finds a
/// shipped base in another directory, and loads to the same board (the
/// same hash) as the same text beside its base.
#[test]
fn based_on_is_found_in_the_board_search_then_beside() {
    let d = dir("basedon");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    put_board(&d.join("lib"), SKR);
    let derived = "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n vendor \"V\"\n revision \"1\"\n}\n";
    std::fs::write(d.join("cfg/mine.board.kdl"), derived).unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("mine", "")).unwrap();
    // The base in a `--board-dir`: found there.
    let c = load(&d.join("cfg/p.kdl"), vec![d.join("lib")])
        .map_err(|e| e.to_string())
        .unwrap();
    let dev = &c.devices[0];
    assert_eq!(dev.board.bases.len(), 1);
    assert_eq!(
        dev.board.bases[0].file,
        d.join("lib").join(format!("{SKR}.board.kdl"))
    );
    assert!(!dev.board.bases[0].beside());
    assert!(c.summary().contains(&format!(
        "based on {SKR}: {} (from the board search)",
        d.join("lib").join(format!("{SKR}.board.kdl")).display()
    )));
    // A load with no search path (the firmware build script's) does not
    // find it there.
    assert!(kiseki_board::Board::load(d.join("cfg/mine.board.kdl")).is_err());
    // Not in the search at all: the message names every place looked.
    let e = first_error(load(&d.join("cfg/p.kdl"), vec![]));
    assert!(e.contains("base board") && e.contains("cfg"), "{e}");
    // The same text beside its base hashes the same.
    std::fs::create_dir_all(d.join("lib2")).unwrap();
    put_board(&d.join("lib2"), SKR);
    std::fs::write(d.join("lib2/mine.board.kdl"), derived).unwrap();
    let beside = kiseki_board::Board::load(d.join("lib2/mine.board.kdl")).unwrap();
    assert_eq!(dev.board.hash(), beside.hash());
    assert_eq!(c.expected_build(0).hash, {
        let c2 = load(&d.join("cfg/p.kdl"), vec![d.join("lib2")]).unwrap();
        assert_eq!(c2.devices[0].board_file, d.join("lib2/mine.board.kdl"));
        c2.expected_build(0).hash
    });
}

/// The board search comes before the board file's own directory: a base
/// of the same id earlier in the search replaces the one beside the board
/// file, with a warning naming both, and the check output says where the
/// base came from.
#[test]
fn a_base_in_the_board_search_overrides_the_one_beside() {
    let d = dir("basedon-override");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    let derived =
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n}\n";
    // The derived board and a stock base together in `cfg/boards/`.
    put_board(&d.join("cfg/boards"), SKR);
    std::fs::write(d.join("cfg/boards/mine.board.kdl"), derived).unwrap();
    // An override of the base in the config's own directory, which the
    // search looks at before `cfg/boards/`.
    let skr = std::fs::read_to_string(skr_board()).unwrap();
    let over = skr.replace("revision \"3.0\"", "revision \"9\"");
    assert_ne!(over, skr);
    std::fs::write(d.join("cfg").join(format!("{SKR}.board.kdl")), &over).unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("mine", "")).unwrap();
    let c = load(&d.join("cfg/p.kdl"), vec![])
        .map_err(|e| e.to_string())
        .unwrap();
    let dev = &c.devices[0];
    assert_eq!(dev.board_file, d.join("cfg/boards/mine.board.kdl"));
    // `cfg/` (the config's directory) comes before `cfg/boards/`, beside
    // the board file: its copy of the base wins.
    assert_eq!(dev.board.info.revision, "9");
    assert_eq!(
        dev.board.bases[0].file,
        d.join("cfg").join(format!("{SKR}.board.kdl"))
    );
    assert_eq!(
        dev.board.bases[0].shadowed,
        vec![d.join("cfg/boards").join(format!("{SKR}.board.kdl"))]
    );
    assert!(
        c.warnings.iter().any(|w| w
            .message
            .contains(&format!("base board `{SKR}` also exists in"))),
        "{:?}",
        c.warnings
    );
    assert!(c.summary().contains(&format!(
        "based on {SKR}: {} (from the board search)",
        d.join("cfg").join(format!("{SKR}.board.kdl")).display()
    )));
}

/// A base is looked for in the whole board search, not its first
/// directory: with the base in the second `--board-dir` (the first one
/// holds other boards), and in the config's own `boards/` after both.
#[test]
fn a_base_is_found_in_any_directory_of_the_board_search() {
    let d = dir("basedon-any");
    std::fs::create_dir_all(d.join("cfg")).unwrap();
    std::fs::create_dir_all(d.join("first")).unwrap();
    std::fs::write(d.join("first/other.board.kdl"), "format-version 1\n").unwrap();
    put_board(&d.join("second"), SKR);
    std::fs::write(
        d.join("cfg/mine.board.kdl"),
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n name \"Mine\"\n}\n",
    )
    .unwrap();
    std::fs::write(d.join("cfg/p.kdl"), config("mine", "")).unwrap();
    let c = load(
        &d.join("cfg/p.kdl"),
        vec![d.join("first"), d.join("second")],
    )
    .map_err(|e| e.to_string())
    .unwrap();
    assert_eq!(
        c.devices[0].board.bases[0].file,
        d.join("second").join(format!("{SKR}.board.kdl"))
    );
    // In `boards/` beside the config, after every `--board-dir`.
    put_board(&d.join("cfg/boards"), SKR);
    let c = load(&d.join("cfg/p.kdl"), vec![d.join("first")])
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board.bases[0].file,
        d.join("cfg/boards").join(format!("{SKR}.board.kdl"))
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

/// A release package laid out as `scripts/build-release-package.sh` makes
/// it: `bin/ks-printer`, `fw/Cargo.toml`, `configs/boards/<SKR>`,
/// `configs/printers/axes.kdl`. Returns its root as `package_root` finds it.
fn package(d: &Path) -> PathBuf {
    let pkg = d.join("kiseki");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(pkg.join("fw")).unwrap();
    std::fs::create_dir_all(pkg.join("configs/printers")).unwrap();
    std::fs::write(pkg.join("bin/ks-printer"), "").unwrap();
    std::fs::write(pkg.join("fw/Cargo.toml"), "").unwrap();
    put_board(&pkg.join("configs/boards"), SKR);
    std::fs::write(
        pkg.join("configs/printers/axes.kdl"),
        format!("format-version 1\n{AXES}"),
    )
    .unwrap();
    let found = search::package_root(Some(&pkg.join("bin/ks-printer")));
    assert_eq!(found.as_deref(), Some(pkg.as_path()));
    pkg
}

fn with_package(pkg: &Path, board_dirs: Vec<PathBuf>, include_dirs: Vec<PathBuf>) -> LoadOptions {
    LoadOptions {
        board_dirs,
        include_dirs,
        package: Some(pkg.to_path_buf()),
        ..Default::default()
    }
}

/// A user's config elsewhere (`~/.config/kiseki/printer.kdl`) includes a
/// shipped config by `printers/...` and names a shipped board, with no
/// option: both come from the release package.
#[test]
fn a_release_package_supplies_includes_and_boards_with_no_option() {
    let d = dir("package");
    let pkg = package(&d);
    let user = d.join("home/.config/kiseki");
    std::fs::create_dir_all(&user).unwrap();
    let cfg = user.join("printer.kdl");
    std::fs::write(&cfg, config(SKR, "include \"printers/axes.kdl\"")).unwrap();
    // Without the package nothing is found.
    let e = first_error(PrinterConfig::load(&cfg, &none()));
    assert!(e.contains("axes.kdl") && e.contains("not found"), "{e}");
    let c = PrinterConfig::load(&cfg, &with_package(&pkg, vec![], vec![]))
        .map_err(|e| e.to_string())
        .unwrap();
    let file = pkg.join(format!("configs/boards/{SKR}.board.kdl"));
    assert_eq!(c.devices[0].board_file, file);
    assert!(c.devices[0].board_in_package);
    assert!(
        c.summary().contains(&format!(
            "board file: {} (the release package's)",
            file.display()
        )),
        "{}",
        c.summary()
    );
    // The board hash and the image build hash are those of the same board
    // found anywhere else.
    let other = load(&cfg, vec![root().join("configs/boards")]).map_err(|e| e.to_string());
    assert!(other.is_err(), "the include still needs the package");
    let elsewhere = PrinterConfig::load(
        &cfg,
        &with_package(&pkg, vec![root().join("configs/boards")], vec![]),
    )
    .map_err(|e| e.to_string())
    .unwrap();
    assert!(!elsewhere.devices[0].board_in_package);
    assert_eq!(elsewhere.devices[0].board.hash(), c.devices[0].board.hash());
    assert_eq!(elsewhere.expected_build(0), c.expected_build(0));
    // A board named only in an included file is found there too, and the
    // firmware view and the merged text search the same places.
    let shipped = pkg.join("configs/printers/shipped.kdl");
    std::fs::write(&shipped, config(SKR, "include \"axes.kdl\"")).unwrap();
    std::fs::write(&cfg, "format-version 1\ninclude \"printers/shipped.kdl\"\n").unwrap();
    let o = with_package(&pkg, vec![], vec![]);
    let c = PrinterConfig::load(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(c.devices[0].board_file, file);
    PrinterConfig::load_firmware(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    PrinterConfig::effective(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
}

/// A symlink to the package's binary counts as the package on every
/// platform (the path is resolved, as macOS's `current_exe` does not);
/// a copy elsewhere does not.
#[cfg(unix)]
#[test]
fn a_symlinked_binary_is_the_package_and_a_copy_is_not() {
    let d = dir("package-symlink");
    let pkg = package(&d);
    std::fs::create_dir_all(d.join("home/bin")).unwrap();
    let link = d.join("home/bin/ks-printer");
    std::os::unix::fs::symlink(pkg.join("bin/ks-printer"), &link).unwrap();
    assert_eq!(
        search::package_root(Some(&link)),
        Some(pkg.canonicalize().unwrap())
    );
    let copy = d.join("home/bin/ks-copy");
    std::fs::copy(pkg.join("bin/ks-printer"), &copy).unwrap();
    assert_eq!(search::package_root(Some(&copy)), None);
}

/// A board found in the package by a path that is not the package's
/// `configs/boards` as written (a config inside the package reaching it
/// by `../boards`, a symlinked `--board-dir`) is still marked as the
/// package's.
#[cfg(unix)]
#[test]
fn the_package_mark_compares_resolved_paths() {
    let d = dir("package-mark");
    let pkg = package(&d);
    let cfg = pkg.join("configs/printers/p.kdl");
    std::fs::write(&cfg, config(SKR, "include \"axes.kdl\"")).unwrap();
    let c = PrinterConfig::load(&cfg, &with_package(&pkg, vec![], vec![]))
        .map_err(|e| e.to_string())
        .unwrap();
    assert!(
        c.devices[0].board_in_package,
        "{:?}",
        c.devices[0].board_file
    );
    let user = d.join("user");
    std::fs::create_dir_all(&user).unwrap();
    let link = d.join("boards-link");
    std::os::unix::fs::symlink(pkg.join("configs/boards"), &link).unwrap();
    let ucfg = user.join("printer.kdl");
    std::fs::write(&ucfg, config(SKR, "include \"printers/axes.kdl\"")).unwrap();
    let c = PrinterConfig::load(&ucfg, &with_package(&pkg, vec![link], vec![]))
        .map_err(|e| e.to_string())
        .unwrap();
    assert!(
        c.devices[0].board_in_package,
        "{:?}",
        c.devices[0].board_file
    );
}

/// The package comes last: beside the config, `boards/`, `--board-dir`
/// and `--include-dir` copies all win over it.
#[test]
fn the_release_package_is_searched_after_everything_else() {
    let d = dir("package-order");
    let pkg = package(&d);
    let user = d.join("user");
    std::fs::create_dir_all(&user).unwrap();
    let cfg = user.join("printer.kdl");
    std::fs::write(&cfg, config(SKR, "include \"printers/axes.kdl\"")).unwrap();
    let in_pkg = pkg.join(format!("configs/boards/{SKR}.board.kdl"));
    // `--board-dir` first; the package copy is shadowed (a warning).
    put_board(&d.join("mine"), SKR);
    let c = PrinterConfig::load(&cfg, &with_package(&pkg, vec![d.join("mine")], vec![]))
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        d.join(format!("mine/{SKR}.board.kdl"))
    );
    assert_eq!(c.devices[0].shadowed_boards, vec![in_pkg.clone()]);
    assert!(!c.devices[0].board_in_package);
    // `boards/` beside the config beats the package.
    put_board(&user.join("boards"), SKR);
    let c = PrinterConfig::load(&cfg, &with_package(&pkg, vec![], vec![]))
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        user.join(format!("boards/{SKR}.board.kdl"))
    );
    // An include beside the config, then one in `--include-dir`, beats the
    // package's file of the same name: told apart by an axis limit.
    let axes = |max: u32| {
        format!(
            "format-version 1\n{}",
            AXES.replace("position-max 200", &format!("position-max {max}"))
        )
    };
    let x_max = |c: &PrinterConfig| c.axes.iter().find(|a| a.axis == Axis::X).unwrap().max;
    std::fs::create_dir_all(d.join("inc/printers")).unwrap();
    std::fs::write(d.join("inc/printers/axes.kdl"), axes(150)).unwrap();
    let o = with_package(&pkg, vec![], vec![d.join("inc")]);
    let c = PrinterConfig::load(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(x_max(&c), 150.0);
    std::fs::create_dir_all(user.join("printers")).unwrap();
    std::fs::write(user.join("printers/axes.kdl"), axes(120)).unwrap();
    let c = PrinterConfig::load(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(x_max(&c), 120.0);
}

/// Not found: the messages list the package's directories, last.
#[test]
fn not_found_lists_the_release_package_directories_last() {
    let d = dir("package-notfound");
    let pkg = package(&d);
    std::fs::create_dir_all(d.join("user")).unwrap();
    let cfg = d.join("user/printer.kdl");
    std::fs::write(
        &cfg,
        config("no-such-board", "include \"printers/axes.kdl\""),
    )
    .unwrap();
    let e = first_error(PrinterConfig::load(
        &cfg,
        &with_package(&pkg, vec![], vec![]),
    ));
    let list = &e[e.find("in order:").unwrap()..];
    let boards = pkg.join("configs").join("boards").display().to_string();
    assert!(
        list.trim_end().lines().next().unwrap().ends_with(&boards),
        "{e}"
    );
    std::fs::write(&cfg, config(SKR, "include \"printers/nope.kdl\"")).unwrap();
    let e = first_error(PrinterConfig::load(
        &cfg,
        &with_package(&pkg, vec![], vec![]),
    ));
    let inc = pkg
        .join("configs")
        .join("printers/nope.kdl")
        .display()
        .to_string();
    assert!(e.contains(&format!(", {inc}")), "{e}");
}

/// A program in a deploy tree (`DEPLOY` and `configs/` above its `bin/`,
/// images in `fw/`): the tree's `configs/` is searched last with no option.
/// It is no release package, and without `DEPLOY` it is nothing.
#[test]
fn a_deploy_tree_supplies_includes_and_boards_and_is_no_package() {
    let d = dir("deploy-tree");
    let tree = package(&d);
    let exe = tree.join("bin/ks-printer");
    // A release package is never a deploy, whatever else it holds.
    std::fs::write(tree.join("DEPLOY"), "").unwrap();
    assert_eq!(search::deploy_root(Some(&exe)), None);
    std::fs::remove_file(tree.join("fw/Cargo.toml")).unwrap();
    assert_eq!(search::deploy_root(Some(&exe)), Some(tree.clone()));
    assert_eq!(search::package_root(Some(&exe)), None);
    std::fs::remove_file(tree.join("DEPLOY")).unwrap();
    assert_eq!(search::deploy_root(Some(&exe)), None);
    assert_eq!(search::deploy_root(None), None);

    let user = d.join("home/.config/kiseki");
    std::fs::create_dir_all(&user).unwrap();
    let cfg = user.join("printer.kdl");
    std::fs::write(&cfg, config(SKR, "include \"printers/axes.kdl\"")).unwrap();
    let o = LoadOptions {
        deploy: Some(tree.clone()),
        ..Default::default()
    };
    let c = PrinterConfig::load(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        tree.join(format!("configs/boards/{SKR}.board.kdl"))
    );
    assert!(!c.devices[0].board_in_package);
    // The user's own board still wins.
    put_board(&user.join("boards"), SKR);
    let c = PrinterConfig::load(&cfg, &o)
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(
        c.devices[0].board_file,
        user.join(format!("boards/{SKR}.board.kdl"))
    );
}

/// A checkout (the test binary in `target/`, a deploy tree with images in
/// `fw/`) is no release package: no default is added.
#[test]
fn outside_a_release_package_there_is_no_package_default() {
    let d = dir("no-package");
    assert_eq!(search::release_package(), None);
    assert_eq!(LoadOptions::for_program(vec![], vec![]).tree(), None);
    assert_eq!(search::package_root(None), None);
    assert_eq!(
        search::package_root(Some(&root().join("target/debug/ks-printer"))),
        None
    );
    // configs/ but no fw/Cargo.toml (a deploy tree): not a package.
    std::fs::create_dir_all(d.join("t/bin")).unwrap();
    std::fs::create_dir_all(d.join("t/configs/boards")).unwrap();
    std::fs::create_dir_all(d.join("t/fw")).unwrap();
    assert_eq!(
        search::package_root(Some(&d.join("t/bin/ks-printer"))),
        None
    );
    let e = search::board_dirs(&d, &[], None);
    assert_eq!(e.len(), 3);
}

/// An empty config (the installer's stub, zero bytes, or only
/// `format-version` and includes that add nothing) is one error that says
/// what to do, not a list of everything missing.
#[test]
fn an_empty_config_says_no_printer_is_configured() {
    let d = dir("empty");
    std::fs::write(d.join("nothing.kdl"), "format-version 1\n").unwrap();
    for (name, text) in [
        ("zero", ""),
        ("comments", "// format-version 1\n"),
        (
            "stub",
            "format-version 1\n\n// include \"printers/sovol-zero.kdl\"\n",
        ),
        (
            "include-nothing",
            "format-version 1\ninclude \"nothing.kdl\"\n",
        ),
    ] {
        let p = d.join(format!("{name}.kdl"));
        std::fs::write(&p, text).unwrap();
        let e = first_error(PrinterConfig::load(&p, &none()));
        assert!(e.contains("no printer is configured yet"), "{name}: {e}");
        assert!(e.contains("include \"printers/<name>.kdl\""), "{name}: {e}");
        assert_eq!(e.matches("error").count(), 1, "{name}: {e}");
        let e = PrinterConfig::load_firmware(&p, &none())
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("no printer is configured yet"), "{name}: {e}");
    }
}
