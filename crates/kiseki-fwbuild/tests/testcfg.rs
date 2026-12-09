// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test config mode (`docs/fw-test-configs-proposal.md`): a test config's
//! plan is the plan of its `same as:` command; no cargo is run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

fn plan_argv(v: &[String]) -> Result<Plan, String> {
    plan::plan(&args::parse(v)?, &at())
}

fn plan_line(line: &str) -> Result<Plan, String> {
    plan_argv(&shell_split(line))
}

/// Split a shell line of plain words and single-quoted parts (what
/// `same as:` writes).
fn shell_split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut word = false;
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                word = true;
            }
            ' ' if !quoted => {
                if word {
                    out.push(std::mem::take(&mut cur));
                }
                word = false;
            }
            c => {
                cur.push(c);
                word = true;
            }
        }
    }
    assert!(!quoted, "unbalanced quotes in {line}");
    if word {
        out.push(cur);
    }
    out
}

/// The plan of the `same as:` line, run from the repository root.
fn same_as(p: &Plan) -> Plan {
    let t = p.test.as_ref().expect("a test config plan");
    let argv = shell_split(&t.same_as);
    assert_eq!(&argv[..2], ["cargo", "build-fw"], "{}", t.same_as);
    plan_argv(&argv[2..]).unwrap_or_else(|e| panic!("`{}` does not plan: {e}", t.same_as))
}

/// Write `text` as `fw/...`-like test config `name` in a directory of its
/// own; returns its path.
fn write(test: &str, name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("testcfg-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

fn plan_file(p: &Path, extra: &str) -> Result<Plan, String> {
    plan_line(&format!("{} {extra}", p.display()))
}

#[test]
fn a_board_mode_test_config_is_its_same_as_command() {
    let f = write(
        "board",
        "t.kdl",
        "// EBB36 with the probe bus and the accelerometer\n\
         test-build board=\"btt-ebb36-v1.2\" {\n    tick-code\n    clippy\n}\n\
         i2c-bus \"probe\" scl=\"main:I2C.3\" sda=\"main:I2C.4\"\n\
         spi-bus \"accel\" from=\"main:SPI2\"\n\
         accelerometer \"a\" from=\"main:ADXL345\" bus=\"accel\"\n",
    );
    let p = plan_file(&f, "").unwrap();
    let t = p.test.clone().unwrap();
    assert_eq!(t.checks(), "clippy tick-code");
    assert!(
        t.same_as
            .starts_with("cargo build-fw btt-ebb36-v1.2 --board --config-node 'i2c-bus"),
        "{}",
        t.same_as
    );
    let q = same_as(&p);
    assert_eq!(p.options_text, q.options_text);
    assert_eq!(p.build_hash, q.build_hash);
    assert_eq!(p.cargo_args, q.cargo_args);
    assert!(p.options_text.contains("accelerometer \"ADXL345\""));
    let d = p.describe();
    assert!(d.contains("\ntest:     clippy tick-code\n"), "{d}");
    assert!(
        d.contains("\nsame as:  cargo build-fw btt-ebb36-v1.2 --board"),
        "{d}"
    );
    // the hash line comes first, then the test lines
    assert!(d.find("hash:").unwrap() < d.find("test:").unwrap());
}

#[test]
fn features_and_bench_options_carry_over() {
    let f = write(
        "bench",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\" {\n    features \"bench-stream\"\n    set \"step-mirror\" \"PB5,PB8,PB9\"\n}\nfirmware { step-output \"timed\"; }\n",
    );
    let p = plan_file(&f, "").unwrap();
    assert_eq!(p.test.as_ref().unwrap().checks(), "none");
    let q = same_as(&p);
    assert_eq!(p.options_text, q.options_text);
    assert_eq!(p.build_hash, q.build_hash);
    assert!(p.cargo_args.join(" ").contains("--features bench-stream"));
    assert!(p.options_text.contains("step-mirror \"PB5,PB8,PB9\""));
    // a bench option changes the hash
    let plain = plan_line(
        "btt-skr-mini-e3-v3.0 --board --config-node 'firmware { step-output \"timed\"; }' --features bench-stream",
    )
    .unwrap();
    assert_ne!(plain.build_hash, p.build_hash);
}

#[test]
fn a_printer_config_test_config_and_its_relative_path() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-printer/sub");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // relative to the test config file, not the caller
    let rel = pathdiff(
        &repo().join("configs/printers/trident-manta-ebb36.kdl"),
        &dir,
    );
    let f = dir.join("t.kdl");
    std::fs::write(
        &f,
        format!("test-build config=\"{}\" device=\"tool\"\n", rel.display()),
    )
    .unwrap();
    let p = plan_file(&f, "").unwrap();
    let direct = plan_line("configs/printers/trident-manta-ebb36.kdl --device tool").unwrap();
    assert_eq!(p.build_hash, direct.build_hash);
    assert_eq!(p.options_text, direct.options_text);
    assert_eq!(p.copy_name, direct.copy_name);
    let q = same_as(&p);
    assert_eq!(p.build_hash, q.build_hash);
    // a printer config is no test config: no test lines
    assert!(direct.test.is_none());
    assert!(!direct.describe().contains("same as:"));
}

/// `to` relative to `from` (both absolute).
fn pathdiff(to: &Path, from: &Path) -> PathBuf {
    let from = std::fs::canonicalize(from).unwrap();
    let common = from
        .ancestors()
        .find(|a| to.starts_with(a))
        .unwrap()
        .to_path_buf();
    let mut p = PathBuf::new();
    for _ in from.strip_prefix(&common).unwrap().components() {
        p.push("..");
    }
    p.join(to.strip_prefix(&common).unwrap())
}

#[test]
fn a_board_by_path_is_relative_to_the_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-boardpath");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("boards")).unwrap();
    std::fs::copy(
        repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
        dir.join("boards/btt-skr-mini-e3-v3.0.board.kdl"),
    )
    .unwrap();
    std::fs::write(
        dir.join("t.kdl"),
        "test-build board=\"boards/btt-skr-mini-e3-v3.0.board.kdl\"\n",
    )
    .unwrap();
    let p = plan_file(&dir.join("t.kdl"), "").unwrap();
    assert!(
        p.board_file
            .ends_with("boards/btt-skr-mini-e3-v3.0.board.kdl")
    );
    // the copied board hashes as the original (content, not path)
    let orig = plan_line("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert_eq!(p.build_hash, orig.build_hash);
    assert_eq!(same_as(&p).build_hash, p.build_hash);
    // a missing board names the resolved path
    std::fs::write(
        dir.join("u.kdl"),
        "test-build board=\"boards/none.board.kdl\"\n",
    )
    .unwrap();
    let e = plan_file(&dir.join("u.kdl"), "").unwrap_err();
    assert!(e.contains("testcfg-boardpath/boards/none.board.kdl"), "{e}");
}

#[test]
fn flags_the_file_names_itself_are_refused() {
    let f = write(
        "flags",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n",
    );
    for extra in [
        "--board",
        "--set step-mirror=PB5",
        "--features bench-stream",
        "--board-dir /tmp",
        "--include-dir /tmp",
        "--device main",
    ] {
        let e = plan_file(&f, extra).unwrap_err();
        assert!(
            e.contains("is a test config: it names its board"),
            "{extra}: {e}"
        );
    }
    // print, clippy and out are the caller's
    let p = plan_file(&f, "--clippy --print --out /tmp/x").unwrap();
    assert_eq!(p.cargo_args[0], "clippy");
}

#[test]
fn node_errors_name_the_test_config_line() {
    let f = write(
        "nodes",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n\nfirmware { step-output \"timed\"; }\nfirmware { watchdog #false; }\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("t.kdl:4:1: duplicate `firmware`"), "{e}");
    let f = write(
        "nodes2",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\n\ndevice \"x\" board=\"b\"\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("t.kdl:3:1: `device` is not taken"), "{e}");
    let f = write(
        "nodes3",
        "t.kdl",
        "test-build board=\"btt-skr-mini-e3-v3.0\"\nspi-bus \"s\" from=\"main:NOPE\"\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(e.contains("t.kdl:2:"), "{e}");
}

#[test]
fn tick_code_is_for_g0_and_f1_images() {
    let f = write(
        "tick",
        "t.kdl",
        "test-build board=\"btt-manta-m8p-v2.0\" { tick-code; }\n",
    );
    let e = plan_file(&f, "").unwrap_err();
    assert!(
        e.contains("the tick code guard covers the STM32G0 and STM32F1"),
        "{e}"
    );
    let f = write(
        "tick2",
        "t.kdl",
        "test-build board=\"sovol-zero-toolhead\" { tick-code; }\nfirmware { status-pin \"PC13\"; unused-motors \"E\"; }\n",
    );
    assert!(plan_file(&f, "").unwrap().test.unwrap().tick_code);
}

#[test]
fn opt_level_goes_to_cargo_as_a_profile_config() {
    let p = plan_line("btt-ebb36-v1.2 --board --set opt-level=z").unwrap();
    let a = p.cargo_args.join(" ");
    assert!(
        a.contains("--config profile.release-small.opt-level=\"z\""),
        "{a}"
    );
    let p = plan_line("btt-skr-mini-e3-v3.0 --board --set opt-level=2").unwrap();
    assert!(
        p.cargo_args
            .join(" ")
            .contains("--config profile.release.opt-level=2")
    );
    let p = plan_line("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert!(!p.cargo_args.contains(&"--config".to_string()));
    let e = plan_line("btt-skr-mini-e3-v3.0 --board --set opt-level=3").unwrap_err();
    assert!(e.contains("expected 2, s or z"), "{e}");
}

#[test]
fn a_printer_config_that_is_not_a_test_config_is_unchanged() {
    let a = plan_line("configs/printers/ender3-skr-mini-eddy.kdl --device main");
    let b = plan_line("configs/printers/ender3-skr-mini-eddy.kdl --device main --print");
    assert_eq!(a.unwrap().build_hash, b.unwrap().build_hash);
}
