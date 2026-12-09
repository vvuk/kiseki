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

/// Every test config: `(name, path)`, the normal set then the full set.
fn test_configs() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for d in ["fw/test-configs", "fw/test-configs/full"] {
        let mut set: Vec<(String, PathBuf)> = std::fs::read_dir(repo().join(d))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "kdl"))
            .map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), p))
            .collect();
        set.sort();
        v.extend(set);
    }
    v
}

/// Every file in `fw/test-configs/` (normal and full) plans to the options,
/// build hash and cargo command of its `same as:` line, and its `test:`
/// checks are what the header says (section 12).
#[test]
fn every_test_config_is_its_same_as_command() {
    let all = test_configs();
    assert_eq!(all.len(), 29, "the proposal's section 7 table");
    let mut names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len(), "a name is in both sets");
    for (name, f) in &all {
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{name}: file names are [a-z0-9-]+.kdl"
        );
        let p = plan_file(f, "").unwrap_or_else(|e| panic!("{name}: {e}"));
        let q = same_as(&p);
        assert_eq!(p.options_text, q.options_text, "{name}");
        assert_eq!(p.build_hash, q.build_hash, "{name}");
        assert_eq!(p.cargo_args, q.cargo_args, "{name}");
        let c = plan_file(f, "--clippy").unwrap();
        assert_eq!(c.cargo_args[0], "clippy", "{name}");
    }
}

/// One-time migration check (slice 2 of ksk-kxs9, removed with the
/// variables in slice 4): each test config resolves to the options and the
/// build hash the old `scripts/check-fw.sh` step's `KISEKI_*` variables gave
/// through the firmware build script's path (`BuildOptions::from_env_with`,
/// the crate's default board, `log` resolved, the cargo features).
#[test]
fn migration_each_test_config_reproduces_its_old_variable_set() {
    use kiseki_board::build_options::{BuildOptions, OptionKey};
    use kiseki_board::{Board, DeviceChoices};
    const EBB: &str = "KISEKI_BOARD=btt-ebb36-v1.2";
    const MANTA: &str = "KISEKI_BOARD=btt-manta-m8p-v2.0";
    const OCT: &str = "KISEKI_BOARD=btt-octopus-v1.1-h723";
    const ZM: &str = "KISEKI_BOARD=sovol-zero-main";
    const ZT: &str =
        "KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E";
    const F1: &str = "KISEKI_BOARD=fw/test-configs/boards/stm32f103-usb-check.board.kdl";
    const LIS: &str = "KISEKI_BOARD=fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl";
    // (file, the old step's variables, its cargo features beyond the chip's)
    let old: &[(&str, String, &[&str])] = &[
        ("skr", String::new(), &[]),
        ("skr-timed", "KISEKI_STEP_OUTPUT=timed".into(), &[]),
        ("skr-i2c-exp1-4", "KISEKI_I2C_BUS=EXP1.4,EXP1.5".into(), &[]),
        ("skr-i2c-exp1-8", "KISEKI_I2C_BUS=EXP1.8,EXP1.6".into(), &[]),
        (
            "skr-bench-timed-mirror",
            "KISEKI_STEP_OUTPUT=timed KISEKI_STEP_MIRROR=PB5,PB8,PB9".into(),
            &["bench-stream"],
        ),
        (
            "ebb36-i2c-spi-adxl",
            format!(
                "{EBB} KISEKI_I2C_BUS=I2C.3,I2C.4 KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345"
            ),
            &[],
        ),
        (
            "ebb36-adxl345",
            format!("{EBB} KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345"),
            &[],
        ),
        (
            "g0-lis2dw",
            format!("{LIS} KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW"),
            &[],
        ),
        ("ebb36", EBB.into(), &[]),
        ("ebb36-usb", format!("{EBB} KISEKI_LINK=usb"), &[]),
        (
            "ebb36-i2c",
            format!("{EBB} KISEKI_I2C_BUS=I2C.3,I2C.4"),
            &[],
        ),
        ("ebb36-spi1", format!("{EBB} KISEKI_SPI_BUS=SPI1"), &[]),
        (
            "ebb36-unused-e",
            format!("{EBB} KISEKI_UNUSED_MOTORS=E"),
            &[],
        ),
        (
            "manta-sockets",
            format!("{MANTA} KISEKI_SPI_BUS=MOT-SPI KISEKI_SOCKET_MODULES=M1=tmc2209,M2=tmc5160"),
            &[],
        ),
        (
            "manta-can-bridge",
            format!("{MANTA} KISEKI_CAN_BRIDGE=can"),
            &[],
        ),
        ("octopus", OCT.into(), &[]),
        ("manta", MANTA.into(), &[]),
        ("octopus-spi1", format!("{OCT} KISEKI_SPI_BUS=SPI1"), &[]),
        ("manta-spi3", format!("{MANTA} KISEKI_SPI_BUS=SPI3"), &[]),
        (
            "zero-main-drv-spi",
            format!("{ZM} KISEKI_SPI_BUS=DRV-SPI"),
            &[],
        ),
        ("zero-main", ZM.into(), &[]),
        (
            "zero-main-can-bridge",
            format!("{ZM} KISEKI_CAN_BRIDGE=can"),
            &[],
        ),
        ("f1-usb", format!("{F1} KISEKI_STATUS_PIN=PC13"), &[]),
        (
            "zero-toolhead-lis2dw",
            format!("{ZT} KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW"),
            &[],
        ),
        (
            "zero-toolhead-spi2",
            format!("{ZT} KISEKI_SPI_BUS=SPI2"),
            &[],
        ),
        ("zero-toolhead", ZT.into(), &[]),
        ("eddy-usb", "KISEKI_I2C_BUS=LDC-I2C".into(), &[]),
        ("eddy-usb-no-probe", String::new(), &[]),
    ];
    let files = test_configs();
    assert_eq!(old.len() + 1, files.len(), "every file but trident-tool");
    let mut bad = Vec::new();
    let mut hashes = Vec::new();
    for (name, vars, features) in old {
        let (_, f) = files
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no test config {name}"));
        let p = plan_file(f, "").unwrap_or_else(|e| panic!("{name}: {e}"));
        let env: Vec<(&str, &str)> = vars
            .split_whitespace()
            .map(|kv| kv.split_once('=').unwrap())
            .collect();
        let o = BuildOptions::from_env_with(
            &|k| {
                env.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            },
            &|_| unreachable!(),
        )
        .unwrap();
        // the build script's board: the option, or the crate's default
        let rp = p.target.crate_name() == "kiseki-fw-rp";
        let board_file = match o.raw(OptionKey::Board) {
            Some(b) if !b.contains('/') => repo().join(format!("configs/boards/{b}.board.kdl")),
            Some(b) => repo().join(b),
            None if rp => repo().join("configs/boards/btt-eddy-usb.board.kdl"),
            None => repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
        };
        assert_eq!(
            std::fs::canonicalize(&board_file).unwrap(),
            p.board_file,
            "{name}: board"
        );
        let board = Board::load(&board_file).unwrap();
        let device = board
            .resolve(&DeviceChoices {
                link: o.get(OptionKey::Link).map(str::to_string),
                ..Default::default()
            })
            .unwrap();
        let feats: Vec<String> = features.iter().map(|s| s.to_string()).collect();
        let old_eff = effective(
            &o,
            &board,
            &device.link.name,
            device.mcu.window_kib(),
            device.mcu.flash_kib,
            rp,
        );
        let new_eff = effective(
            &p.options,
            &board,
            &device.link.name,
            device.mcu.window_kib(),
            device.mcu.flash_kib,
            rp,
        );
        if old_eff != new_eff {
            bad.push(format!(
                "{name} (old: {vars}):\n  old: {old_eff:?}\n  new: {new_eff:?}\n  options: {:?}",
                p.options_text
            ));
        }
        // The text differs where the tool states a default; the hash
        // follows the text, so it differs from the old variable image's.
        // The image's hash is pinned to the board-mode command instead
        // (`every_test_config_is_its_same_as_command`).
        let old_hash = o
            .with_resolved_log(device.mcu.window_kib())
            .unwrap()
            .image_build_hash(device.build_hash(), &feats);
        hashes.push(format!(
            "{name}: old {old_hash:#018x} new {:#018x}",
            p.build_hash
        ));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    println!("{}", hashes.join("\n"));
    // trident-tool was already a tool build: the same printer-config command
    let (_, f) = files.iter().find(|(n, _)| n == "trident-tool").unwrap();
    let p = plan_file(f, "").unwrap();
    let q = plan_line("configs/printers/trident-manta-ebb36.kdl --device tool").unwrap();
    assert_eq!(
        (p.options_text, p.build_hash),
        (q.options_text, q.build_hash)
    );
}

/// The options as the firmware build script acts on them: every default
/// the variables left out filled in as `build.rs` fills it (the resolved
/// link, `can-bitrate` 1 Mbit/s, `log` by the window, `neopixel` by the
/// flash size: the board's chain above 128 KiB), the bus options as the
/// pins they name, the rest canonical (`canonical_value`). `board` is
/// compared as a file elsewhere.
fn effective(
    o: &kiseki_board::build_options::BuildOptions,
    board: &kiseki_board::Board,
    link: &str,
    window_kib: u32,
    flash_kib: u32,
    rp: bool,
) -> Vec<(String, String)> {
    use kiseki_board::build_options::{OptionKey, canonical_value};
    let mut v = Vec::new();
    for k in OptionKey::ALL {
        let raw = o.get(*k);
        let val = match k {
            OptionKey::Board => continue,
            OptionKey::Link => Some(raw.unwrap_or(link).to_string()),
            OptionKey::Log => Some(o.log_on(window_kib).unwrap().to_string()),
            // The chain is driven on the STM32G0 only, and only from a
            // board `neopixel` with a `timer=`: of the boards here the SKR's.
            // Elsewhere `board` builds no driver (on the H7 the pin is
            // held low instead of left alone: accepted, no LED driver
            // either way).
            OptionKey::Neopixel if !rp => {
                let v = raw.unwrap_or(if flash_kib <= 128 { "off" } else { "board" });
                let driven = board.id == "btt-skr-mini-e3-v3.0";
                Some(if v == "board" && !driven { "off" } else { v }.to_string())
            }
            OptionKey::I2cBus | OptionKey::SpiBus => {
                let kind = if *k == OptionKey::I2cBus {
                    "i2c-bus"
                } else {
                    "spi-bus"
                };
                let pins = kiseki_fw_support::tables::bus_option_pins(board, kind, raw).unwrap();
                (!pins.is_empty()).then(|| pins.join(","))
            }
            _ => raw.and_then(|r| canonical_value(*k, r)),
        };
        if let Some(val) = val {
            v.push((k.file_name().to_string(), val));
        }
    }
    v
}

/// The fixture boards are self-contained (proposal section 8, decision
/// 7): each loads with only its own directory searched, so `build.rs`,
/// the tool and the config loader find no base elsewhere.
#[test]
fn fixture_boards_are_self_contained() {
    let dir = repo().join("fw/test-configs/boards");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let p = e.path();
        if !p.to_string_lossy().ends_with(kiseki_board::FILE_SUFFIX) {
            continue;
        }
        n += 1;
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            !text.lines().any(|l| l.trim_start().starts_with("based-on")),
            "{}: a fixture board names no base: copy the base or add the search path",
            p.display()
        );
        kiseki_board::Board::load_with_search_path(&p, std::slice::from_ref(&dir))
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    }
    assert!(n >= 2);
}

/// `fw/rust-analyzer.toml` and `fw/rust-analyzer.options.kdl` are the view
/// of the test config the toml's comment names (proposal section 9): the
/// options text, the target, the chip feature and `DEFMT_LOG`.
#[test]
fn rust_analyzer_view_is_current() {
    let toml = std::fs::read_to_string(repo().join("fw/rust-analyzer.toml")).unwrap();
    let name = toml
        .lines()
        .find_map(|l| {
            l.strip_prefix("# Firmware view for rust-analyzer: the image of ")
                .and_then(|r| r.strip_suffix('.'))
        })
        .expect("the toml names its test config");
    let regen = format!(
        "regenerate: cargo build-fw fw/{name} --options-file fw/rust-analyzer.options.kdl, and fix fw/rust-analyzer.toml"
    );
    assert!(
        toml.contains(&format!(
            "cargo build-fw fw/{name} --options-file fw/rust-analyzer.options.kdl"
        )),
        "the regenerate line names fw/{name}"
    );
    let p = plan_file(&repo().join("fw").join(name), "").unwrap();
    let golden = std::fs::read_to_string(repo().join("fw/rust-analyzer.options.kdl")).unwrap();
    assert_eq!(golden, p.options_text, "{regen}");
    let feature = p.target.build_feature();
    for want in [
        format!("target = \"{}\"", p.target.target()),
        format!("features = [\"{feature}\"]"),
        format!(
            "extraEnv = {{ KISEKI_BUILD_OPTIONS = \"rust-analyzer.options.kdl\", DEFMT_LOG = \"{}\" }}",
            p.defmt_log()
        ),
        format!(
            "\"-p\", \"{}\", \"-p\", \"kiseki-fw-support\", \"--message-format=json\", \"--target\", \"{}\", \"--features\", \"{feature}\"]",
            p.target.crate_name(),
            p.target.target()
        ),
    ] {
        assert!(
            toml.contains(&want),
            "fw/rust-analyzer.toml lacks `{want}`; {regen}"
        );
    }
    // no machine paths in the checked-in options
    assert!(!golden.contains('/'), "{golden}");
}

#[test]
fn run_and_options_file_flags() {
    let ok = |l: &str| args::parse(&shell_split(l)).unwrap_or_else(|e| panic!("{l}: {e}"));
    let err = |l: &str| args::parse(&shell_split(l)).unwrap_err();
    let a = ok("fw/test-configs/skr.kdl --run --probe 1366:0101 --force-release");
    let f = a.flash.unwrap();
    assert!(f.run && f.force_release && !a.flash_on);
    assert!(ok("x.kdl --run --elf fw.elf").elf.is_some());
    assert!(err("x.kdl --run --flash").contains("give one of --run and --flash"));
    assert!(err("x.kdl --run --clippy").contains("no image to run"));
    assert!(err("x.kdl --probe 1:2").contains("belong to --flash (or --run)"));
    for extra in ["--print", "--clippy", "--run", "--out d", "--flash"] {
        assert!(
            err(&format!("x.kdl --options-file o.kdl {extra}")).contains("builds nothing"),
            "{extra}"
        );
    }
    // --run's own refusals come from the flash plan (kiseki-flash)
    let p = plan_line("fw/test-configs/skr.kdl --run --flash-method katapult").unwrap();
    let a = args::parse(&shell_split(
        "fw/test-configs/skr.kdl --run --flash-method katapult",
    ))
    .unwrap();
    let e = kiseki_fwbuild::flash::plan(&p, a.flash.as_ref().unwrap()).unwrap_err();
    assert!(e.message.contains("probe-rs or left out"), "{e}");
    let p = plan_line("fw/test-configs/zero-main-drv-spi.kdl --run").unwrap();
    let a = args::parse(&shell_split("fw/test-configs/zero-main-drv-spi.kdl --run")).unwrap();
    let e = kiseki_fwbuild::flash::plan(&p, a.flash.as_ref().unwrap()).unwrap_err();
    assert!(e.message.contains("outside the flash map"), "{e}");
}

#[test]
fn options_file_text_and_lines() {
    let p = plan_line("fw/test-configs/eddy-usb.kdl").unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("testcfg-optfile");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("sub/o.kdl");
    kiseki_fwbuild::run::write_options_to(&p, &path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), p.options_text);
    let d = p.describe_options_file(&path);
    assert!(d.contains("(written)"), "{d}");
    assert!(d.contains("DEFMT_LOG=info"), "{d}");
    assert!(
        d.contains("cargo:    --target thumbv6m-none-eabi --features rp2040 --profile release"),
        "{d}"
    );
}
