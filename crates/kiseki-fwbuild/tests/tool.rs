// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Argument parsing and plan resolution; no cargo is run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use kiseki_board::build_options::OptionKey;
use kiseki_fwbuild::args::{self, Args};
use kiseki_fwbuild::plan::{self, Plan, Where};
use std::path::PathBuf;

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

/// The subcommands; a test line without one is a `build`.
const SUBCOMMANDS: [&str; 6] = [
    "build",
    "flash",
    "debug-run",
    "plan",
    "clippy",
    "options-file",
];

fn parse(line: &str) -> Result<Args, String> {
    let mut v: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    if !v.first().is_some_and(|w| SUBCOMMANDS.contains(&w.as_str())) {
        v.insert(0, "build".into());
    }
    common::parse(&v)
}

fn plan_of(line: &str) -> Result<Plan, String> {
    plan::plan(&parse(line)?, &at())
}

/// A board-mode plan with `--config-node` values (which hold spaces).
fn plan_nodes(board: &str, nodes: &[&str], extra: &[&str]) -> Result<Plan, String> {
    let mut v = vec![
        "build".to_string(),
        board.to_string(),
        "--board".to_string(),
    ];
    for n in nodes {
        v.push("--config-node".into());
        v.push(n.to_string());
    }
    v.extend(extra.iter().map(|s| s.to_string()));
    plan::plan(&common::parse(&v)?, &at())
}

#[test]
fn grammar_of_the_proposal() {
    let v: Vec<String> = [
        "build",
        "btt-ebb36-v1.2",
        "--board",
        "--config-node",
        "link \"can\" bitrate=500000",
        "--config-node=@bench.kdl",
        "--features",
        "bench-stream,panic-test",
        "--set",
        "step-mirror=PB5,PB8",
        "--set",
        "test-pwm-outputs=PB1",
        "--out",
        "/tmp/x",
    ]
    .map(String::from)
    .to_vec();
    let a = common::parse(&v).unwrap();
    assert!(a.board_mode && !a.clippy && !a.print && a.flash.is_none());
    assert_eq!(a.input, "btt-ebb36-v1.2");
    assert_eq!(a.features, ["bench-stream", "panic-test"]);
    assert_eq!(a.out.as_deref(), Some("/tmp/x"));
    assert_eq!(
        a.config_nodes,
        ["link \"can\" bitrate=500000", "@bench.kdl"]
    );
    assert_eq!(
        a.options,
        [
            (OptionKey::StepMirror, "PB5,PB8".to_string()),
            (OptionKey::TestPwmOutputs, "PB1".to_string())
        ],
        "only bench options are flags"
    );
    let a = parse("clippy btt-ebb36-v1.2 --board").unwrap();
    assert!(a.clippy && !a.print && a.out.is_none());
    let a = parse("plan btt-ebb36-v1.2 --board").unwrap();
    assert!(a.print && !a.clippy);
    let a = parse("options-file btt-ebb36-v1.2 --board o.kdl").unwrap();
    assert_eq!(a.options_file.as_deref(), Some("o.kdl"));
    assert!(!a.print && !a.clippy && a.flash.is_none());
    let a = parse("flash btt-ebb36-v1.2 --board --dry-run --port /dev/x").unwrap();
    let f = a.flash.unwrap();
    assert!(a.print && !f.run && f.port.as_deref() == Some("/dev/x"));
    let a = parse("debug-run btt-ebb36-v1.2 --board --force-rebuild").unwrap();
    assert!(a.flash.unwrap().run && a.force_rebuild && !a.print);
}

/// Each subcommand takes its own flags only; the former flag forms are
/// clap's unknown arguments, no message of their own (user decision
/// 2026-12-14).
#[test]
fn each_subcommand_takes_only_its_own_flags() {
    let e = |l: &str| parse(l).unwrap_err();
    let unknown = |l: &str, flag: &str| {
        let m = e(l);
        assert!(
            m.contains(&format!("unexpected argument '{flag}'")),
            "{l}: {m}"
        );
    };
    for old in ["--flash", "--print", "--clippy", "--run", "--flash-only"] {
        unknown(&format!("build b --board {old}"), old);
    }
    unknown("build b --board --options-file o.kdl", "--options-file");
    unknown("build b --board --dry-run", "--dry-run");
    unknown("build b --board --elf x.elf", "--elf");
    unknown("build b --board --port /dev/x", "--port");
    let m = e("build b --board --listen-port 9000");
    assert!(m.contains("--use-remote-builder"), "{m}");
    unknown("plan b --board --out d", "--out");
    unknown("clippy b --board --out d", "--out");
    unknown("options-file b --board o.kdl --out d", "--out");
    for f in [
        "--flash-method probe-rs",
        "--usb-path 1-1",
        "--uf2-dir d",
        "--katapult-uuid 0123456789ab",
        "--can-interface can0",
    ] {
        unknown(
            &format!("debug-run b --board {f}"),
            f.split(' ').next().unwrap(),
        );
        assert!(parse(&format!("flash b --board {f}")).is_ok(), "{f}");
    }
    let m = e("flash b --board --elf x.elf --force-rebuild");
    assert!(m.contains("cannot be used with"), "{m}");
    let m = e("debug-run b --board --elf x.elf --out d");
    assert!(m.contains("cannot be used with"), "{m}");
    let m = e("options-file b --board");
    assert!(m.contains("<PATH>"), "{m}");
    let m = args::parse(&["--board".to_string()]).unwrap_err();
    assert!(m.contains("unexpected argument '--board'"), "{m}");
}

#[test]
fn argument_errors_say_what_is_wrong() {
    let e = |l: &str| parse(l).unwrap_err();
    let m = e("--board");
    assert!(m.contains("`--board` needs a board file or id"), "{m}");
    assert!(e("a b --board").contains("takes no positional argument"));
    assert!(e("a --board --nope").contains("unexpected argument '--nope'"));
    assert!(e("a --board --confg-node x").contains("a similar argument exists: '--config-node'"));
    assert!(e("a --board --config-node").contains("a value is required for '--config-node <KDL>'"));
    assert!(e("a --board --set link=usb").contains("--config-node"));
    assert!(e("a --board --set bogus=1").contains("not an option"));
    // a renamed option says what it is called now
    let r = e("a --board --set burst-limit=25");
    assert!(
        r.contains("was removed") && r.contains("`steps-per-tick-limit`"),
        "{r}"
    );
    assert!(e("a --board --set test-pwm-outputs").contains("KEY=VALUE"));
    assert!(e("a --board --features a,b/c").contains("not a feature name"));
    // printer-config mode: a board id or board file needs --board
    assert!(e("btt-skr-mini-e3-v3.0").contains("use `--board btt-skr-mini-e3-v3.0`"));
    assert!(e("x.board.kdl --device main").contains("use `--board x.board.kdl`"));
    let g = e("heat.gcode");
    assert!(
        g.contains("not a printer config") && g.contains(".kdl"),
        "{g}"
    );
    assert!(!g.contains("is a board"), "{g}");
    assert!(e("a --board --device main").contains("printer-config mode"));
    let c = e("p.kdl --device main --config-node x");
    assert!(
        c.contains("--config-node belongs to board mode") && c.contains("include layer"),
        "{c}"
    );
    assert!(parse("p.kdl --device main").is_ok());
    assert!(parse("p.kdl").is_ok());
}

/// Every generic firmware-option flag of the first board mode is refused
/// by name with the `--config-node` that replaces it (proposal 2.4, 2.5),
/// with or without a value, in both modes.
#[test]
fn removed_flags_name_their_config_node() {
    for (flag, node) in args::REMOVED_FLAGS {
        for line in [
            format!("b --board --{flag} x"),
            format!("b --board --{flag}"),
            format!("p.kdl --{flag}=x"),
        ] {
            let e = parse(&line).unwrap_err();
            assert!(
                e.starts_with(&format!("--{flag} is gone: say it in the config: "))
                    && e.contains(node),
                "{line}: {e}"
            );
        }
    }
    let e = parse("b --board --eddy-probe EXP1.4,EXP1.5").unwrap_err();
    assert!(
        e.contains(r#"'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"' --config-node 'eddy-probe "p" bus="b" {}'"#),
        "{e}"
    );
    // each replacement given in the table is itself a valid node on a board
    // that has what it names (EBB36: CAN, the SKR: the rest)
    let ok = |board: &str, node: &str| {
        plan_nodes(board, &[node], &[]).unwrap_or_else(|e| panic!("{node}: {e}"));
    };
    ok("btt-skr-mini-e3-v3.0", r#"link "usb""#);
    ok("btt-skr-mini-e3-v3.0", r#"link "usb" id="eddy""#);
    ok("btt-skr-mini-e3-v3.0", r#"bootloader "none""#);
    ok("btt-skr-mini-e3-v3.0", "flash-kib 128");
    ok(
        "btt-ebb36-v1.2",
        r#"link "can" interface="can0" bitrate=500000"#,
    );
    let ok2 = |board: &str, nodes: &[&str]| {
        plan_nodes(board, nodes, &[]).unwrap_or_else(|e| panic!("{nodes:?}: {e}"));
    };
    ok2(
        "btt-skr-mini-e3-v3.0",
        &[
            r#"i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5""#,
            r#"eddy-probe "p" bus="b" {}"#,
        ],
    );
    ok2(
        "btt-skr-mini-e3-v3.0",
        &[
            r#"i2c-bus "b" from="main:I2C1-BUS" { speed-khz 100; internal-pull-ups #true }"#,
            r#"eddy-probe "p" bus="b" {}"#,
        ],
    );
    ok("btt-skr-mini-e3-v3.0", "heat-without-watchdog #true");
    ok(
        "btt-skr-mini-e3-v3.0",
        r#"firmware { watchdog #false; tick-in-ram #true; step-output "precise-ring"; hardware-pwm #false }"#,
    );
}

/// The `DEFMT_LOG` the plan sets for cargo.
fn defmt_log(p: &kiseki_fwbuild::plan::Plan) -> &str {
    p.env_set
        .iter()
        .find(|(k, _)| k == "DEFMT_LOG")
        .map(|(_, v)| v.as_str())
        .unwrap()
}

/// The images of the AGENTS.md check block, as the tool resolves them.
#[test]
fn resolution_of_the_check_block_images() {
    let skr = plan_of("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert_eq!(skr.profile, "release");
    assert_eq!(skr.link, "usb");
    // board mode is a config with nothing else (user decision 2026-12-02):
    // the link, no probe bus, no LED chain driver
    assert_eq!(
        skr.options_text,
        "board \"btt-skr-mini-e3-v3.0\"\nlink \"usb\"\nneopixel \"off\"\nlog \"on\"\n"
    );
    // logging on above 128 KiB: the tool sets DEFMT_LOG to match
    assert_eq!(defmt_log(&skr), "info");
    assert_eq!(
        skr.cargo_args.join(" "),
        "build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi --features stm32g0b1re"
    );
    assert!(skr.uf2.is_none());
    assert!(
        skr.elf
            .ends_with("fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32")
    );

    let can = plan_of("btt-ebb36-v1.2 --board").unwrap();
    assert_eq!((can.profile, can.link.as_str()), ("release-small", "can"));
    // the same die as the base part: the base feature (no exact-part one)
    assert!(
        can.cargo_args
            .join(" ")
            .ends_with("--target thumbv6m-none-eabi --features stm32g0b1re")
    );
    assert!(can.options_text.contains("can-bitrate \"1000000\""));
    // 128 KiB: logging off by default (user decision 2026-12-05)
    assert!(can.options_text.contains("log \"off\""));
    assert_eq!(defmt_log(&can), "off");
    assert!(can.command_line().contains(" DEFMT_LOG=off cargo build"));
    let can_log = plan_nodes("btt-ebb36-v1.2", &["firmware { log #true; }"], &[]).unwrap();
    assert!(can_log.options_text.contains("log \"on\""));
    assert_eq!(defmt_log(&can_log), "info");
    assert_ne!(can_log.build_hash, can.build_hash);
    let usb = plan_nodes("btt-ebb36-v1.2", &[r#"link "usb""#], &[]).unwrap();
    assert_eq!(usb.link, "usb");
    assert_eq!(
        usb.options_text,
        "board \"btt-ebb36-v1.2\"\nlink \"usb\"\nneopixel \"off\"\nlog \"off\"\n"
    );

    let h7 = plan_of("btt-octopus-v1.1-h723 --board").unwrap();
    assert_eq!(h7.profile, "release");
    assert!(
        h7.cargo_args
            .join(" ")
            .contains("--target thumbv7em-none-eabihf")
    );
    assert!(
        h7.elf
            .ends_with("thumbv7em-none-eabihf/release/kiseki-fw-stm32")
    );

    let rp = plan_of("btt-eddy-usb --board").unwrap();
    assert!(
        rp.cargo_args
            .join(" ")
            .ends_with("-p kiseki-fw-rp --target thumbv6m-none-eabi --features rp2040")
    );
    assert!(
        rp.uf2
            .as_ref()
            .unwrap()
            .ends_with("release/kiseki-fw-rp.uf2")
    );
    assert!(
        plan_of("clippy btt-eddy-usb --board")
            .unwrap()
            .uf2
            .is_none()
    );

    // a flash override moves the profile
    let small = plan_nodes("btt-skr-mini-e3-v3.0", &["flash-kib 128"], &[]).unwrap();
    assert_eq!(small.profile, "release-small");
    // and the logging default (the resolved flash size decides)
    assert!(small.options_text.contains("log \"off\""));
    assert_eq!(defmt_log(&small), "off");
}

#[test]
fn options_become_the_file_and_features_are_added() {
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[
            r#"i2c-bus "b" scl="main:EXP1.8" sda="main:EXP1.6" { speed-khz 100 }"#,
            r#"eddy-probe "p" bus="b" {}"#,
            r#"firmware { step-output "precise-ring" }"#,
        ],
        &[
            "--set",
            "step-mirror=PB5,PB8,PB9",
            "--features",
            "bench-stream",
        ],
    )
    .unwrap();
    // canonical order, strings, no paths
    assert_eq!(
        p.options_text,
        "board \"btt-skr-mini-e3-v3.0\"\nlink \"usb\"\ni2c-bus \"@PA9,@PA10\"\n\
         step-output \"precise-ring\"\n\
         neopixel \"off\"\nlog \"on\"\nstep-mirror \"PB5,PB8,PB9\"\n"
    );
    assert!(
        p.cargo_args
            .join(" ")
            .ends_with("--target thumbv6m-none-eabi --features stm32g0b1re,bench-stream")
    );
    assert_eq!(
        p.env_set,
        [
            (
                "KISEKI_FW_BUILD_OPTIONS".to_string(),
                p.options_path.display().to_string()
            ),
            ("DEFMT_LOG".to_string(), "info".to_string())
        ]
    );
    // the command line names the file; `plan` text names everything,
    // the config made included
    let d = p.describe();
    assert!(d.contains("cd fw && KISEKI_FW_BUILD_OPTIONS="));
    assert!(d.contains("step-mirror \"PB5,PB8,PB9\""));
    assert!(d.contains("config:   made by board mode"), "{d}");
    assert!(
        d.contains("// --config-node #3\n    firmware { step-output \"precise-ring\" }"),
        "{d}"
    );
    assert!(d.contains("// --config-node #1\n    i2c-bus \"b\""), "{d}");
}

#[test]
fn the_options_file_is_a_function_of_its_content() {
    // order of flags and the way the board is named do not matter
    let wd = "firmware { watchdog #false }";
    let a = plan_nodes("btt-skr-mini-e3-v3.0", &[wd, r#"link "usb""#], &[]).unwrap();
    let b = plan_nodes(
        "configs/boards/btt-skr-mini-e3-v3.0.board.kdl",
        &[r#"link "usb""#, wd],
        &[],
    )
    .unwrap();
    assert_eq!(a.options_text, b.options_text);
    assert_eq!(a.options_path, b.options_path);
    // the caller's directory does not matter either
    let mut elsewhere = at();
    elsewhere.cwd = repo().join("crates");
    let c = plan::plan(
        &common::parse(
            &[
                "build",
                "../configs/boards/btt-skr-mini-e3-v3.0.board.kdl",
                "--board",
                "--config-node",
                wd,
            ]
            .map(String::from),
        )
        .unwrap(),
        &elsewhere,
    )
    .unwrap();
    assert_eq!(a.options_text, c.options_text);
    assert_eq!(a.options_path, c.options_path);
    // other options, other file
    let d = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &["firmware { watchdog #true }"],
        &[],
    )
    .unwrap();
    assert_ne!(a.options_path, d.options_path);
    // no path of the checkout in the text (it cannot reach the image)
    assert!(!a.options_text.contains('/'));
    // a board outside configs/boards is named by its absolute path
    let tmp = std::env::temp_dir().join("kiseki-fwbuild-test-boards");
    std::fs::create_dir_all(&tmp).unwrap();
    let copy = tmp.join("copy-of-skr.board.kdl");
    std::fs::copy(
        repo().join("configs/boards/btt-skr-mini-e3-v3.0.board.kdl"),
        &copy,
    )
    .unwrap();
    let e = plan::plan(
        &parse(&format!("{} --board", copy.display())).unwrap(),
        &at(),
    )
    .unwrap();
    assert!(
        e.options_text
            .contains(&copy.canonicalize().unwrap().display().to_string())
    );
    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn target_directory_moves_outputs() {
    let mut w = at();
    w.target_dir = Some("/somewhere/target".into());
    let p = plan::plan(&parse("btt-skr-mini-e3-v3.0 --board").unwrap(), &w).unwrap();
    assert!(
        p.elf
            .starts_with("/somewhere/target/thumbv6m-none-eabi/release")
    );
    assert!(p.options_path.starts_with("/somewhere/target/kiseki-build"));
    assert!(p.env_set.iter().all(|(k, _)| k != "CARGO_TARGET_DIR"));
    assert_eq!(
        plan::target_directory(r#"{"packages":[],"target_directory":"/a \"b\"/t","x":1}"#),
        Some("/a \"b\"/t".to_string())
    );
    assert_eq!(plan::target_directory("{}"), None);
}

#[test]
fn diagnostics_for_board_mcu_and_link() {
    let e = plan_of("no-such-board --board").unwrap_err();
    assert!(
        e.contains("no board `no-such-board`") && e.contains("btt-skr-mini-e3-v3.0"),
        "{e}"
    );
    let e = plan_of("configs/boards/missing.board.kdl --board").unwrap_err();
    assert!(e.contains("no board file"), "{e}");
    let e = plan_nodes("btt-skr-mini-e3-v3.0", &[r#"link "can""#], &[]).unwrap_err();
    assert!(e.contains("can") && e.contains("usb, tft-uart"), "{e}");
    // an mcu the firmware has no crate for (an STM32F103RB: the F1 family,
    // but no build row for its die), on a copy of the SV06 ACE toolhead
    let tmp = std::env::temp_dir().join(format!("kiseki-fwbuild-no-crate-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let rb = tmp.join("f103rb.board.kdl");
    let text =
        std::fs::read_to_string(repo().join("configs/boards/sovol-sv06-ace-toolhead.board.kdl"))
            .unwrap()
            .replace("mcu \"STM32F103CB\"", "mcu \"STM32F103RB\"");
    std::fs::write(&rb, text).unwrap();
    let e = plan_of(&format!("{} --board", rb.display())).unwrap_err();
    std::fs::remove_dir_all(&tmp).ok();
    assert!(
        e.contains("has no firmware crate") && e.contains("STM32F103RE"),
        "{e}"
    );
}

#[test]
fn simulated_boards_are_refused() {
    let sims = std::fs::read_dir(repo().join("configs/sim")).unwrap();
    let mut n = 0;
    for f in sims.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.ends_with(".board.kdl") {
            n += 1;
            let e = plan_of(&format!("{} --board", f.path().display())).unwrap_err();
            assert!(
                e.contains("simulated #true") && e.contains("cannot be built as firmware"),
                "{name}: {e}"
            );
        }
    }
    assert!(n >= 3, "the simulator boards were found");
}

#[test]
fn every_real_board_resolves_or_says_why() {
    for id in plan::board_ids(&repo()) {
        match plan_of(&format!("{id} --board")) {
            Ok(p) => assert!(p.cargo_args.join(" ").contains("-p kiseki-fw-"), "{id}"),
            Err(e) => assert!(
                e.contains("has no firmware crate")
                    || e.contains("abstract base")
                    || (id == "sovol-sv06-ace-host" && e.contains("no firmware to build"))
                    || (id == "sovol-sv06-ace-main" && e.contains("a driver on its own line")),
                "{id}: {e}"
            ),
        }
    }
}

#[test]
fn environment_rules() {
    let v = |k: &str, x: &str| (k.to_string(), x.to_string());
    assert!(plan::check_env([v("PATH", "/bin"), v("CARGO_HOME", "/c")]).is_ok());
    // empty counts as unset, like the build scripts
    assert!(plan::check_env([v("KISEKI_FW_BUILD_OPTIONS", "")]).is_ok());
    // any KISEKI_FW_* is the tool's own and refused, all named at once
    let e = plan::check_env([
        v("KISEKI_FW_BUILD_OPTIONS", "/x"),
        v("KISEKI_FW_ANYTHING", "1"),
    ])
    .unwrap_err();
    assert!(
        e.contains("KISEKI_FW_ANYTHING, KISEKI_FW_BUILD_OPTIONS are set"),
        "{e}"
    );
    let e = plan::check_env([v("KISEKI_FW_BUILD_OPTIONS", "/x")]).unwrap_err();
    assert!(e.contains("KISEKI_FW_BUILD_OPTIONS is set"), "{e}");
    // other KISEKI_ variables are never refused, the former option
    // variables included (simulator, remote runner, config, former options)
    assert!(
        plan::check_env([
            v("KISEKI_VCAN", "vcan0"),
            v("KISEKI_REMOTE_HOST", "h"),
            v("KISEKI_CONFIG", "p.kdl"),
            v("KISEKI_LINK", "usb"),
            v("KISEKI_BUILD_OPTIONS", "/x"),
        ])
        .is_ok()
    );
    // what is taken out of cargo's environment
    let names = [
        "PATH",
        "KISEKI_FW_BUILD_OPTIONS",
        "KISEKI_FW_X",
        "KISEKI_VCAN",
        "KISEKI_CONFIG",
        "CARGO_MANIFEST_DIR",
        "CARGO_PKG_NAME",
        "CARGO_PKG_VERSION",
        "CARGO_PRIMARY_PACKAGE",
        "CARGO_BIN_NAME",
        "CARGO_CRATE_NAME",
        "CARGO_HOME",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO",
    ];
    let gone = plan::env_to_remove(names.iter().map(|s| s.to_string()));
    assert_eq!(
        gone,
        [
            "CARGO_BIN_NAME",
            "CARGO_CRATE_NAME",
            "CARGO_MANIFEST_DIR",
            "CARGO_PKG_NAME",
            "CARGO_PKG_VERSION",
            "CARGO_PRIMARY_PACKAGE",
            "KISEKI_FW_BUILD_OPTIONS",
            "KISEKI_FW_X"
        ]
    );
}

#[test]
fn build_shaping_variables_are_removed_from_the_child() {
    let shaping = [
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTC",
        "RUSTDOCFLAGS",
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_JOBS",
        "CARGO_TARGET_THUMBV6M_NONE_EABI_RUSTFLAGS",
        "CARGO_TARGET_THUMBV6M_NONE_EABI_RUNNER",
        "CARGO_TARGET_THUMBV6M_NONE_EABI_LINKER",
        "CARGO_PROFILE_RELEASE_DEBUG",
        "CARGO_PROFILE_RELEASE_OPT_LEVEL",
        "CARGO_INCREMENTAL",
    ];
    let gone = plan::env_to_remove(shaping.iter().map(|s| s.to_string()));
    for k in shaping {
        assert!(gone.iter().any(|g| g == k), "{k} not removed");
    }
    // kept: where cargo lives and where it puts things
    let kept = [
        "PATH",
        "HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "CARGO",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
    ];
    assert!(plan::env_to_remove(kept.iter().map(|s| s.to_string())).is_empty());
    let v = |k: &str| (k.to_string(), "x".to_string());
    assert_eq!(
        plan::shaping_removed([
            v("PATH"),
            v("RUSTFLAGS"),
            v("CARGO_PROFILE_DEV_LTO"),
            v("KISEKI_X")
        ]),
        ["CARGO_PROFILE_DEV_LTO", "RUSTFLAGS"]
    );
}

#[test]
fn flag_values_are_checked() {
    let e = parse("btt-skr-mini-e3-v3.0 --out --board").unwrap_err();
    assert!(e.contains("a value is required for '--out <DIR>'"), "{e}");
    let e = parse("btt-skr-mini-e3-v3.0 --config-node --board").unwrap_err();
    assert!(
        e.contains("a value is required for '--config-node <KDL>'"),
        "{e}"
    );
    let e = parse("btt-skr-mini-e3-v3.0 --board --config-node=").unwrap_err();
    assert!(
        e.contains("a value is required for '--config-node <KDL>'"),
        "{e}"
    );
    let e = parse("b --board --set boot-marker=").unwrap_err();
    assert!(e.contains("--set boot-marker=: the value is empty"), "{e}");
    // an inline value may start with dashes
    assert!(parse("b --board --out=--odd").is_ok());
}

#[test]
fn chip_features_are_refused() {
    for f in [
        "stm32h723ze",
        "stm32g0b1re",
        "rp2040",
        "bench-stream,stm32g0b1cb",
    ] {
        let e = parse(&format!("btt-skr-mini-e3-v3.0 --board --features {f}")).unwrap_err();
        assert!(
            e.contains("chip features are chosen from the board"),
            "{f}: {e}"
        );
    }
    assert!(parse("btt-skr-mini-e3-v3.0 --board --features bench-stream").is_ok());
}

/// The bootloader node's offset moves the application start (the old
/// `--bootloader katapult@<offset>`); a malformed one is the loader's error.
#[test]
fn bootloader_offset_is_parsed_or_refused() {
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"bootloader "katapult" offset=0x1000"#],
        &[],
    )
    .unwrap();
    assert_eq!(p.flash.app_start, 0x0800_1000);
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"bootloader "katapult" offset=8192"#],
        &[],
    )
    .unwrap();
    assert_eq!(p.flash.app_start, 0x0800_2000);
    let e = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"bootloader "katapult" offset="0x2g00""#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("--config-node #1:1"), "{e}");
}

/// Placement (proposal 2.3): device children go into `device "main"` and
/// replace the generated one of the same name (a jumper by its name);
/// other nodes are top level, merged by type and name as an include layer
/// is (`docs/config.md` "Includes"), taken out by `remove`; `device`,
/// `format-version` and `include` are refused.
#[test]
fn config_nodes_are_placed_replaced_and_removed() {
    // a later link replaces the generated one and an earlier --config-node
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"link "usb" id="first""#, r#"link "usb" id="second""#],
        &[],
    )
    .unwrap();
    assert!(
        p.options_text.contains("device-id \"second\""),
        "{}",
        p.options_text
    );
    assert!(!p.options_text.contains("first"));
    assert_eq!(p.flash.id.as_deref(), Some("second"));
    // top-level: same type and name merges, so a bus on other wiring is a
    // remove and a new node; remove takes out
    let bus = r#"i2c-bus "b" from="main:I2C1-BUS""#;
    let probe = r#"eddy-probe "p" bus="b" {}"#;
    let e = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[
            bus,
            probe,
            r#"i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5""#,
        ],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("drop `scl=` and `sda=`"), "{e}");
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[
            bus,
            probe,
            r#"remove i2c-bus "b"; i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5""#,
        ],
        &[],
    )
    .unwrap();
    assert!(
        p.options_text.contains("i2c-bus \"@PB8,@PB9\""),
        "{}",
        p.options_text
    );
    // the probe removed: its declared bus stays built in (unused)
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[bus, probe, r#"remove "eddy-probe" "p""#],
        &[],
    )
    .unwrap();
    assert!(
        p.options_text.contains("i2c-bus \"I2C1-BUS\""),
        "{}",
        p.options_text
    );
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[
            bus,
            probe,
            r#"remove "eddy-probe" "p"; remove "i2c-bus" "b""#,
        ],
        &[],
    )
    .unwrap();
    assert!(!p.options_text.contains("i2c-bus"), "{}", p.options_text);
    let e = plan_nodes("btt-skr-mini-e3-v3.0", &[r#"remove "eddy-probe" "q""#], &[]).unwrap_err();
    assert!(
        e.contains("--config-node #1:1:1") && e.contains("cannot remove eddy-probe \"q\""),
        "{e}"
    );
    // a device child and a top-level node in one value, `;`-separated
    let p = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"link "usb" id="x1"; i2c-bus "b" from="main:I2C1-BUS"; eddy-probe "p" bus="b" {}"#],
        &[],
    )
    .unwrap();
    assert!(p.options_text.contains("device-id \"x1\""));
    assert!(p.options_text.contains("i2c-bus \"I2C1-BUS\""));
    // refused nodes
    for n in [
        r#"device "x" board="btt-skr-mini-e3-v3.0" {}"#,
        "format-version 1",
        r#"include "a.kdl""#,
    ] {
        let e = plan_nodes("btt-skr-mini-e3-v3.0", &[n], &[]).unwrap_err();
        assert!(
            e.contains("is not taken by --config-node") && e.contains("--device <name>"),
            "{n}: {e}"
        );
    }
}

/// K-811: a `--config-node`'s device children merge into the device by
/// the printer config's rule, as an included file's would: `firmware`
/// blocks merge key by key, jumpers by name, a `remove` takes one out, and
/// the same child twice in one value merges too.
#[test]
fn config_node_device_children_merge() {
    let b = "btt-skr-mini-e3-v3.0";
    let p = plan_nodes(
        b,
        &["firmware { watchdog #true }", "firmware { log #true }"],
        &[],
    )
    .unwrap();
    assert!(
        p.options_text.contains("watchdog") && p.options_text.contains("log"),
        "{}",
        p.options_text
    );
    // the same as both in one block
    let q = plan_nodes(b, &["firmware { watchdog #true; log #true }"], &[]).unwrap();
    assert_eq!(p.build_hash, q.build_hash);
    // a later value changes one key and keeps the other
    let r = plan_nodes(
        b,
        &[
            "firmware { watchdog #true; log #true }",
            "firmware { log #false }",
        ],
        &[],
    )
    .unwrap();
    let w = plan_nodes(b, &["firmware { watchdog #true; log #false }"], &[]).unwrap();
    assert_eq!(r.build_hash, w.build_hash, "{}", r.options_text);
    // remove
    let r = plan_nodes(b, &["firmware { watchdog #true }", "remove firmware"], &[]).unwrap();
    let plain = plan_nodes(b, &[], &[]).unwrap();
    assert_eq!(r.build_hash, plain.build_hash);
    let r = plan_nodes(
        b,
        &[
            r#"jumper "X-DIAG" off; jumper "Y-DIAG" off"#,
            r#"remove jumper "X-DIAG""#,
        ],
        &[],
    );
    assert!(r.is_ok(), "{r:?}");
    let e = plan_nodes(b, &[r#"remove jumper "Q""#], &[]).unwrap_err();
    assert!(
        e.contains("--config-node #1:1:1") && e.contains("cannot remove jumper \"Q\""),
        "{e}"
    );
    // twice in one value: merged like two values
    let t = plan_nodes(
        b,
        &["firmware { log #true }; firmware { watchdog #true }"],
        &[],
    )
    .unwrap();
    assert_eq!(t.build_hash, q.build_hash, "{}", t.options_text);
}

/// Diagnostics carry the value's origin (proposal 2.5); `@file` reads a
/// layer relative to the caller's directory.
#[test]
fn config_node_diagnostics_and_files() {
    // KDL syntax: the value and the column
    let e = plan_nodes("btt-skr-mini-e3-v3.0", &["firmware {"], &[]).unwrap_err();
    assert!(
        e.contains("--config-node #1:1:") && e.contains("KDL"),
        "{e}"
    );
    // a bad value in a top-level node: the loader's own diagnostic
    let e = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"i2c-bus "b" from="main:I2C1-BUS" { speed-khz 300 }"#],
        &[],
    )
    .unwrap_err();
    assert!(
        e.contains("--config-node #1:1:") && e.contains("speed-khz"),
        "{e}"
    );
    // a bad device child: the value's own line and column
    let e = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &["firmware { watchdgo #true }"],
        &[],
    )
    .unwrap_err();
    assert!(
        e.contains("--config-node #1:1:12")
            && e.contains("watchdog")
            && e.contains("the config made"),
        "{e}"
    );
    // @file
    let dir = std::env::temp_dir().join(format!("kiseki-fwbuild-nodes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("bench.kdl"),
        "// bench image\nfirmware {\n    step-output \"precise-ring\"\n}\nlink \"usb\" id=\"bench\"\n",
    )
    .unwrap();
    let w = Where {
        repo: repo(),
        cwd: dir.clone(),
        target_dir: None,
    };
    let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let p = plan::plan(
        &common::parse(&argv(&[
            "build",
            "btt-skr-mini-e3-v3.0",
            "--board",
            "--config-node",
            "@bench.kdl",
        ]))
        .unwrap(),
        &w,
    )
    .unwrap();
    assert!(p.options_text.contains("step-output \"precise-ring\""));
    assert!(p.options_text.contains("device-id \"bench\""));
    assert!(p.describe().contains("// bench.kdl"), "{}", p.describe());
    let e = plan::plan(
        &common::parse(&argv(&[
            "build",
            "btt-skr-mini-e3-v3.0",
            "--board",
            "--config-node",
            "@nope.kdl",
        ]))
        .unwrap(),
        &w,
    )
    .unwrap_err();
    assert!(
        e.contains("--config-node @nope.kdl: no such file (relative to"),
        "{e}"
    );
    std::fs::write(
        dir.join("bad.kdl"),
        "\n\neddy-probe \"p\" sensor=\"main:NOPE\" {}\n",
    )
    .unwrap();
    let e = plan::plan(
        &common::parse(&argv(&[
            "build",
            "btt-skr-mini-e3-v3.0",
            "--board",
            "--config-node",
            "@bad.kdl",
        ]))
        .unwrap(),
        &w,
    )
    .unwrap_err();
    assert!(e.contains("bad.kdl:3:"), "{e}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A board-mode image is a config build (proposal 2.6): its options and its
/// build hash are those the host expects of the equivalent printer config's
/// device (`PrinterConfig::expected_build`, full load), for the committed
/// configs' devices restated as `--config-node`s.
#[test]
fn board_mode_hash_is_the_equivalent_configs_expected_hash() {
    let cases: [(&str, usize, &str, &[&str]); 3] = [
        (
            "configs/printers/ender3-skr-mini-eddy.kdl",
            0,
            "btt-skr-mini-e3-v3.0",
            &[
                r#"link "usb" id="jv4d97r6md1r""#,
                r#"jumper "X-DIAG" off; jumper "Y-DIAG" off; jumper "Z-DIAG" off"#,
            ],
        ),
        (
            "configs/printers/trident-manta-ebb36.kdl",
            1,
            "btt-ebb36-v1.2",
            &[r#"link "can" interface="can0" id="trident-ebb36-1c5d" id-suffix="chip""#],
        ),
        (
            "configs/printers/trident-manta-ebb36.kdl",
            0,
            "btt-manta-m8p-v2.0",
            &[
                r#"link "usb" id="trident-manta""#,
                // the config's socket modules, the motors no stepper uses
                // and the Z group
                r#"firmware { unused-motors "M8" "M6" "M7"; socket-modules "M5=tmc2209" "M1=tmc2209" "M2=tmc2209" "M3=tmc2209" "M4=tmc2209@0"; motor-groups "M3+M4+M5"; }"#,
            ],
        ),
    ];
    for (file, index, board, nodes) in cases {
        let cfg = kiseki_config::PrinterConfig::load(
            repo().join(file),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        let expected = cfg.expected_build(index);
        let b = plan_nodes(board, nodes, &[]).unwrap();
        let name = &cfg.devices[index].name;
        let p = plan_of(&format!("{file} --device {name}")).unwrap();
        assert_eq!(b.options_text, p.options_text, "{file} {name}");
        assert_eq!(b.build_hash, p.build_hash, "{file} {name}");
        assert_eq!(b.build_hash, expected.hash, "{file} {name}");
        assert_eq!(
            b.options_path, p.options_path,
            "same options file, same image"
        );
    }
    // and without a config: the plain board is a config with only the link
    let skr = plan_of("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert_ne!(skr.build_hash, 0);
}

/// Review of zb42, finding 1: a multi-byte character in a comment of an early
/// device child must not shift the blanking of later spans (it panicked or
/// ate the wrong bytes).
#[test]
fn config_node_with_non_ascii_text_blanks_byte_for_byte() {
    let b = "btt-skr-mini-e3-v3.0";
    let e = plan_nodes(
        b,
        &[r#"flash-kib 512 /* 日本 */; link "usb" id="abc""#],
        &[],
    );
    assert!(e.is_ok(), "{e:?}");
    let v = "firmware { /* é */ watchdog #false }\nlink \"usb\" id=\"ok\"\n\
             jumper \"X-DIAG\" off // ü\nneopixel \"n\" output=\"main:Neopixel1\" { count 3 }";
    let p = plan_nodes(b, &[v], &[]).unwrap();
    assert_eq!(p.flash.id.as_deref(), Some("ok"));
    // the same without the multi-byte characters gives the same image
    let q = plan_nodes(b, &[&v.replace('é', "e").replace('ü', "u")], &[]).unwrap();
    assert_eq!(p.build_hash, q.build_hash);
}

/// Findings 3, 5, 7: the node's `interface=` is kept for the flash step, a
/// stray top-level node and an empty `@` are refused.
#[test]
fn config_node_interface_stray_nodes_and_empty_file() {
    let p = plan_nodes(
        "btt-ebb36-v1.2",
        &[r#"link "can" interface="can1" id="tool""#],
        &[],
    )
    .unwrap();
    assert_eq!(p.flash.can_interface.as_deref(), Some("can1"));
    let p = plan_nodes("btt-ebb36-v1.2", &[r#"link "can" id="tool""#], &[]).unwrap();
    assert_eq!(p.flash.can_interface, None);
    let e = plan_nodes("btt-skr-mini-e3-v3.0", &[r#"heater "x" { bogus 1 }"#], &[]).unwrap_err();
    assert!(
        e.contains("`heater` is not a node of a firmware build"),
        "{e}"
    );
    let e = plan_nodes("btt-skr-mini-e3-v3.0", &["@"], &[]).unwrap_err();
    assert!(e.contains("a file name is needed"), "{e}");
}

/// Slice 2 (ksk-m73k): a board's eddy-probe is compiled into a board-mode
/// image, and the hash equals that of a printer config naming the probe
/// with `from=`. ksk-i5di: the bus's clock and pull-ups are not options.
#[test]
fn board_mode_compiles_the_boards_probe_in() {
    let p = plan_of("btt-eddy-usb --board").unwrap();
    let c = p.config.as_deref().unwrap();
    assert!(
        c.contains(r#"eddy-probe "LDC" from="main:LDC" bus="LDC-I2C-BUS" { }"#),
        "{c}"
    );
    // its bus declared (a device opens a bus only when declared)
    assert!(
        c.contains(r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS""#),
        "{c}"
    );
    assert!(
        p.options_text.contains("i2c-bus \"LDC-I2C-BUS\"\n"),
        "{}",
        p.options_text
    );
    assert!(
        !p.options_text.contains("khz") && !p.options_text.contains("pullups"),
        "{}",
        p.options_text
    );
    // the same probe written out by hand: the same image
    let hand = plan_nodes(
        "btt-eddy-usb",
        &[
            r#"i2c-bus "b" from="main:LDC-I2C-BUS""#,
            r#"eddy-probe "x" bus="b" { chip "ldc1612"; reference-clock "external" hz=12_000_000; }"#,
        ],
        &[],
    )
    .unwrap();
    assert_eq!(hand.options_text, p.options_text);
    assert_eq!(hand.build_hash, p.build_hash);
    // a --config-node bus overriding the board bus's settings: the same
    // image (the device applies them at run time)
    let o = plan_nodes(
        "btt-eddy-usb",
        &[r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS" { speed-khz 100; internal-pull-ups #true }"#],
        &[],
    )
    .unwrap();
    assert_eq!(o.options_text, p.options_text);
    assert_eq!(o.build_hash, p.build_hash);
    // a --config-node probe of the same name overrides children
    plan_nodes(
        "btt-eddy-usb",
        &[
            r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS""#,
            r#"eddy-probe "LDC" from="main:LDC" bus="LDC-I2C-BUS" { drive-current 12 }"#,
        ],
        &[],
    )
    .unwrap();
    // and `remove` leaves the image without one
    let r = plan_nodes("btt-eddy-usb", &[r#"remove "eddy-probe" "LDC""#], &[]).unwrap();
    assert!(r.config.unwrap().contains(r#"remove "eddy-probe" "LDC""#));
    // (its bus stays declared and built in, unused, until removed too)
    assert!(r.options_text.contains("i2c-bus"), "{}", r.options_text);
    let r = plan_nodes(
        "btt-eddy-usb",
        &[r#"remove "eddy-probe" "LDC"; remove "i2c-bus" "LDC-I2C-BUS""#],
        &[],
    )
    .unwrap();
    assert!(!r.options_text.contains("i2c-bus"), "{}", r.options_text);
    // a board without a probe gets none
    let skr = plan_of("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert!(!skr.config.unwrap().contains("from="));
}

#[test]
fn board_mode_probe_hash_is_the_printer_configs() {
    // the bench config takes the board's probe and bus unchanged
    let file = "configs/printers/ender3-skr-mini-eddy.kdl";
    let cfg = kiseki_config::PrinterConfig::load(
        repo().join(file),
        &kiseki_config::LoadOptions::default(),
    )
    .unwrap();
    let index = cfg.devices.iter().position(|d| d.name == "eddy").unwrap();
    let expected = cfg.expected_build(index);
    let b = plan_nodes("btt-eddy-usb", &[r#"link "usb" id="eddy""#], &[]).unwrap();
    let p = plan_of(&format!("{file} --device eddy")).unwrap();
    assert_eq!(b.options_text, p.options_text);
    assert_eq!(b.build_hash, p.build_hash);
    assert_eq!(b.build_hash, expected.hash);
    // the same config with the bus overridden to 100 kHz / internal: the
    // same image and hash
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("i5di-from");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let printers = repo().join("configs/printers");
    let orig = std::fs::read_to_string(repo().join(file)).unwrap();
    let text = orig.replace(
        "i2c-bus \"ldc-i2c\" from=\"eddy:LDC-I2C-BUS\"\n",
        "i2c-bus \"ldc-i2c\" from=\"eddy:LDC-I2C-BUS\" { speed-khz 100; internal-pull-ups #true; }\n",
    );
    assert_ne!(text, orig, "the config's i2c-bus line is not found");
    let f = dir.join("p.kdl");
    std::fs::write(&f, text).unwrap();
    let opts = kiseki_config::LoadOptions {
        board_dirs: vec![repo().join("configs/boards")],
        include_dirs: vec![printers],
        ..Default::default()
    };
    let cfg = kiseki_config::PrinterConfig::load(&f, &opts).unwrap();
    let p = cfg.eddy_probe.as_ref().unwrap();
    assert_eq!((p.i2c_khz, p.i2c_internal_pull_ups), (100, true));
    assert_eq!(cfg.expected_build(index).hash, b.build_hash);
}

/// ksk-ekpa (fixed by ksk-i5di): the four builds of the hardware session
/// of 2026-12-02 (no bus options; external pull-ups; 400 kHz external;
/// internal pull-ups) are one image now (the mode is applied at run time),
/// and they have one hash.
#[test]
fn bus_settings_give_one_image_and_one_hash() {
    let base = r#"link "usb" id="eddy""#;
    let hashes: Vec<u64> = [
        "",
        r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS" { internal-pull-ups #false }"#,
        r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS" { speed-khz 400; internal-pull-ups #false }"#,
        r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS" { internal-pull-ups #true }"#,
        r#"i2c-bus "LDC-I2C-BUS" from="main:LDC-I2C-BUS" { speed-khz 100 }"#,
    ]
    .iter()
    .map(|n| {
        let nodes: Vec<&str> = if n.is_empty() {
            vec![base]
        } else {
            vec![base, n]
        };
        plan_nodes("btt-eddy-usb", &nodes, &[]).unwrap().build_hash
    })
    .collect();
    assert!(hashes.windows(2).all(|w| w[0] == w[1]), "{hashes:x?}");
}

/// Review of ksk-m73k, finding 2: a same-named `--config-node` probe without
/// `from=` is refused, and the refusal names the board's probe and the
/// `from=` form.
#[test]
fn board_mode_same_named_probe_without_from_says_how() {
    let e = plan_nodes(
        "btt-eddy-usb",
        &[r#"eddy-probe "LDC" { drive-current 12 }"#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("needs its I2C bus"), "{e}");
    assert!(
        e.contains(r#"from=\"main:LDC\""#) || e.contains(r#"from="main:LDC""#),
        "{e}"
    );
    assert!(e.contains("board mode drops the generated probe"), "{e}");
}

/// The watchdog is on in every image whatever the bootloader and chip (user
/// decision 2026-12-03): no option is written for it, `watchdog #true` is the
/// same build (hash) as leaving it out, and only the opt-out enters the hash.
#[test]
fn watchdog_is_on_by_default_for_every_bootloader_and_chip() {
    for board in [
        "btt-skr-mini-e3-v3.0",
        "btt-ebb36-v1.2",
        "btt-octopus-v1.1-h723",
    ] {
        for boot in [
            None,
            Some(r#"bootloader "none""#),
            Some(r#"bootloader "sd-card" offset=0x2000"#),
            Some(r#"bootloader "katapult" offset=0x2000"#),
        ] {
            if board == "btt-octopus-v1.1-h723" && boot.is_some_and(|b| b.contains("0x2000")) {
                continue; // H7 offsets are whole 128 KiB sectors
            }
            let nodes: Vec<&str> = boot.into_iter().collect();
            let dflt = plan_nodes(board, &nodes, &[]).unwrap();
            assert!(
                !dflt.options.shaping_text().contains("watchdog"),
                "{board} {boot:?}: {}",
                dflt.options.shaping_text()
            );
            let mut on = nodes.clone();
            on.push("firmware { watchdog #true }");
            let on = plan_nodes(board, &on, &[]).unwrap();
            assert_eq!(
                dflt.options.build_hash(1),
                on.options.build_hash(1),
                "{board} {boot:?}"
            );
            let mut off = nodes.clone();
            off.push("firmware { watchdog #false }");
            let off = plan_nodes(board, &off, &[]).unwrap();
            assert!(
                off.options.shaping_text().contains("watchdog \"off\""),
                "{board} {boot:?}: {}",
                off.options.shaping_text()
            );
        }
    }
}

/// The driver table's `socket-modules`:
/// the Trident's Manta carries its five modules and leaves the three
/// motors no stepper uses unused; board mode takes `firmware {
/// socket-modules }` and keeps every motor; what the build script's
/// resolver refuses is refused before cargo runs, naming the source.
#[test]
fn socket_modules_reach_the_options() {
    let p = plan_of("configs/printers/trident-manta-ebb36.kdl --device main").unwrap();
    assert_eq!(
        p.options.get(OptionKey::SocketModules),
        Some("M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209")
    );
    assert_eq!(p.options.get(OptionKey::UnusedMotors), Some("M6,M7,M8"));
    let b = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[
            r#"spi-bus "drivers" from="main:MOT-SPI-BUS""#,
            r#"firmware { socket-modules "M4=tmc5160" "M1=tmc2209@2"; }"#,
        ],
        &[],
    )
    .unwrap();
    assert_eq!(
        b.options.get(OptionKey::SocketModules),
        Some("M1=tmc2209@2,M4=tmc5160")
    );
    assert_eq!(b.options.get(OptionKey::UnusedMotors), None);
    // a TMC5160 module without the socket's SPI bus declared: the
    // resolver's refusal, with the node it came from
    let e = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { socket-modules "M4=tmc5160"; }"#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("socket-modules of the firmware node"), "{e}");
    assert!(e.contains("which this image does not open"), "{e}");
    // a module on a soldered driver: the loader's check
    let e = plan_nodes(
        "btt-skr-mini-e3-v3.0",
        &[r#"firmware { socket-modules "X=tmc2209"; }"#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("board stepper `X` has a soldered driver"), "{e}");
}

/// `comm-pin-idle` through `cargo fw build` (driver table slice 2b): board
/// order and no default entries in the option; the board facts the
/// resolver checks are refused before cargo runs, naming the source.
#[test]
fn comm_pin_idle_reaches_the_options() {
    let node = r#"firmware { socket-modules "M1=tmc2209"; comm-pin-idle "M6=float" "M2=high" "M3=pull-up"; }"#;
    let p = plan_nodes("btt-manta-m8p-v2.0", &[node], &[]).unwrap();
    assert_eq!(
        p.options.get(OptionKey::CommPinIdle),
        Some("M2=high,M6=float")
    );
    // the default spelled out: no option, the hash of no entry
    let a = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { comm-pin-idle "M3=pull-up"; }"#],
        &[],
    )
    .unwrap();
    let b = plan_nodes("btt-manta-m8p-v2.0", &[], &[]).unwrap();
    assert_eq!(a.options.get(OptionKey::CommPinIdle), None);
    assert_eq!(a.options.build_hash(1), b.options.build_hash(1));
    // `low` on the bus the image opens: the resolver's refusal, with the node
    // (the Octopus has no pull-up on its comm lines; the bus by its board
    // name and by the same wires declared by pins)
    for spi in [
        r#"spi-bus "s" from="main:SPI1-BUS""#,
        r#"spi-bus "s" sck="main:@PA5" miso="main:@PA6" mosi="main:@PA7""#,
    ] {
        let e = plan_nodes(
            "btt-octopus-v1.1-h723",
            &[spi, r#"firmware { comm-pin-idle "MOTOR3=low"; }"#],
            &[],
        )
        .unwrap_err();
        assert!(
            e.contains("comm-pin-idle of the firmware node"),
            "{spi}: {e}"
        );
        assert!(e.contains("chip select asserted"), "{spi}: {e}");
    }
    // `float` there is a build warning, not a refusal
    plan_nodes(
        "btt-octopus-v1.1-h723",
        &[
            r#"spi-bus "s" from="main:SPI1-BUS""#,
            r#"firmware { comm-pin-idle "MOTOR3=float" "MOTOR4=high"; }"#,
        ],
        &[],
    )
    .unwrap();
    // the Manta's 470 ohm pull-ups: `low` refused with the board file named
    let e = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { comm-pin-idle "M3=low"; }"#],
        &[],
    )
    .unwrap_err();
    assert!(
        e.contains("470 ohm pull-up") && e.contains("btt-manta-m8p-v2.0.board.kdl"),
        "{e}"
    );
    // a module on the socket
    let e = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { socket-modules "M1=tmc2209"; comm-pin-idle "M1=low"; }"#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("has a register-bus module"), "{e}");
}

/// K-631: a `stepper-mirror` gives the `step-mirror` option in a normal
/// image; its plan's build hash is the one a `--set step-mirror` of the
/// same value gives (one image, one hash), and `--set` on top of the
/// config's is refused.
#[test]
fn stepper_mirror_gives_the_step_mirror_option_and_refuses_a_second_set() {
    let node = r#"stepper-mirror { motion-tick "main:EXP1.2"; stepper "Y" step="main:EXP1.7" dir="main:PRESSURE.6"; stepper "Z" step="main:EXP1.1"; }"#;
    let p = plan_nodes("sovol-zero-main", &[node], &[]).unwrap();
    assert!(
        p.options_text.contains("step-mirror \"PC9,-,PD8/PD9,PA8\""),
        "{}",
        p.options_text
    );
    let s = plan_nodes(
        "sovol-zero-main",
        &[],
        &["--set", "step-mirror=PC9,-,PD8/PD9,PA8"],
    )
    .unwrap();
    assert_eq!(p.build_hash, s.build_hash);
    let plain = plan_nodes("sovol-zero-main", &[], &[]).unwrap();
    assert_ne!(p.build_hash, plain.build_hash);
    let e = plan_nodes("sovol-zero-main", &[node], &["--set", "step-mirror=PC9"]).unwrap_err();
    assert!(e.contains("the config gives `step-mirror` already"), "{e}");
}

#[test]
fn tree_root_is_beside_the_binary_when_it_holds_fw_and_configs() {
    struct Rm(std::path::PathBuf);
    impl Drop for Rm {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp = std::env::temp_dir().join(format!("kiseki-fwbuild-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let _rm = Rm(tmp.clone());
    let pkg = tmp.join("kiseki");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    let exe = pkg.join("bin/ks-fw");
    let checkout = tmp.join("checkout");
    // Neither fw/ nor configs/ beside bin/: the checkout.
    assert_eq!(plan::tree_root(Some(&exe), &checkout), checkout);
    // fw/ and configs/ as in a deploy (images, no workspace): the checkout.
    std::fs::create_dir_all(pkg.join("fw")).unwrap();
    std::fs::create_dir_all(pkg.join("configs")).unwrap();
    assert_eq!(plan::tree_root(Some(&exe), &checkout), checkout);
    // The firmware workspace without configs/: the checkout.
    std::fs::write(pkg.join("fw/Cargo.toml"), "").unwrap();
    std::fs::remove_dir(pkg.join("configs")).unwrap();
    assert_eq!(plan::tree_root(Some(&exe), &checkout), checkout);
    // Both: the package.
    std::fs::create_dir_all(pkg.join("configs")).unwrap();
    assert_eq!(plan::tree_root(Some(&exe), &checkout), pkg);
    // No known binary path, or one without a parent: the checkout.
    assert_eq!(plan::tree_root(None, &checkout), checkout);
    assert_eq!(
        plan::tree_root(Some(std::path::Path::new("ks-fw")), &checkout),
        checkout
    );
    // A checkout's own build (target/debug/ks-fw) has no fw/ beside target/debug.
    let built = repo().join("target/debug/ks-fw");
    assert_eq!(plan::tree_root(Some(&built), &checkout), checkout);
}

/// The package root is what `tree_root` takes from beside the binary; a
/// checkout has none (and so saves nothing).
#[test]
fn package_root_is_only_a_package() {
    let tmp = std::env::temp_dir().join(format!("kiseki-fwbuild-pkg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let pkg = tmp.join("kiseki");
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::create_dir_all(pkg.join("fw")).unwrap();
    std::fs::create_dir_all(pkg.join("configs")).unwrap();
    let exe = pkg.join("bin/ks-fw");
    assert_eq!(plan::package_root(Some(&exe)), None);
    std::fs::write(pkg.join("fw/Cargo.toml"), "").unwrap();
    assert_eq!(plan::package_root(Some(&exe)), Some(pkg.clone()));
    assert_eq!(plan::package_root(None), None);
    assert_eq!(
        plan::package_root(Some(&repo().join("target/debug/ks-fw"))),
        None
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// K-762: `print` is `plan` and `run` is `debug-run`; the old names are
/// refused with the new one (also after `help`). The help lists build and
/// flash only; the developer commands still work, `help <command>` shows
/// theirs, and the long help ends naming them.
#[test]
fn renamed_and_hidden_commands() {
    let ks_fw = |v: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ks-fw"))
            .current_dir(repo())
            .env("NO_COLOR", "1")
            .env_remove("KISEKI_CONFIG")
            .env("XDG_CONFIG_HOME", "/nonexistent")
            .args(v)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    for (old, new) in [("print", "plan"), ("run", "debug-run")] {
        for v in [vec![old, "--board", "btt-ebb36-v1.2"], vec!["help", old]] {
            let (code, _, err) = ks_fw(&v);
            assert_eq!(code, Some(1), "{v:?}: {err}");
            assert!(
                err.contains(&format!("`{old}` is now `{new}`")),
                "{v:?}: {err}"
            );
        }
        let e = args::parse(&[old.to_string(), "--board".into(), "b".into()]).unwrap_err();
        assert!(e.contains(&format!("is now `{new}`")), "{e}");
    }
    assert!(parse("plan btt-ebb36-v1.2 --board").unwrap().print);
    assert!(
        parse("debug-run btt-ebb36-v1.2 --board")
            .unwrap()
            .flash
            .unwrap()
            .run
    );
    let commands = |text: &str| -> Vec<String> {
        text.split("Commands:")
            .nth(1)
            .unwrap_or_default()
            .lines()
            .skip(1)
            .take_while(|l| !l.trim().is_empty())
            .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
            .map(|l| l.split_whitespace().next().unwrap_or_default().to_string())
            .collect()
    };
    for v in [&["--help"][..], &["-h"], &["help"]] {
        let (code, text, err) = ks_fw(v);
        assert_eq!(code, Some(0), "{v:?}: {err}");
        assert_eq!(
            commands(&text),
            [
                "build",
                "flash",
                "backup",
                "restore",
                "build-request",
                "import",
                "remote-builder",
                "source-id",
                "help"
            ],
            "{v:?}:\n{text}"
        );
    }
    let (_, long, _) = ks_fw(&["--help"]);
    let last = long
        .trim_end()
        .lines()
        .last()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        last,
        "Developer commands (not listed; `cargo fw help <command>`): plan, clippy, options-file, debug-run."
    );
    for (cmd, want) in [
        ("plan", "Print the resolved options"),
        ("clippy", "Run clippy"),
        ("options-file", "Write the resolved options file"),
        ("debug-run", "probe-rs run"),
    ] {
        let (code, text, err) = ks_fw(&["help", cmd]);
        assert_eq!(code, Some(0), "{cmd}: {err}");
        assert!(text.contains(want), "{cmd}:\n{text}");
    }
    let (code, text, err) = ks_fw(&["plan", "--board", "btt-ebb36-v1.2"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(text.contains("board:    btt-ebb36-v1.2"), "{text}");
}

/// What to build is named by exactly one of `--config`, `--board` and
/// `--test-config`; a positional INPUT is refused with the new spelling
/// (K-775).
#[test]
fn what_to_build_is_named_by_a_flag() {
    let p = |l: &str| args::parse(&l.split_whitespace().map(str::to_string).collect::<Vec<_>>());
    let a = p("build --config configs/printers/x.kdl --device main").unwrap();
    assert_eq!(a.input, "configs/printers/x.kdl");
    assert!(!a.board_mode && !a.test_mode);
    let a = p("plan --board btt-ebb36-v1.2").unwrap();
    assert_eq!(a.input, "btt-ebb36-v1.2");
    assert!(a.board_mode && !a.test_mode);
    let a = p("plan --test-config fw/test-configs/skr.kdl").unwrap();
    assert_eq!(a.input, "fw/test-configs/skr.kdl");
    assert!(a.test_mode && !a.board_mode);
    // no flag: printer-config mode, the input left to the default lookup
    let a = p("build --device main").unwrap();
    assert!(a.input.is_empty() && !a.board_mode && !a.test_mode);
    // options-file keeps its positional PATH
    let a = p("options-file o.kdl --board btt-ebb36-v1.2").unwrap();
    assert_eq!(a.options_file.as_deref(), Some("o.kdl"));
    assert_eq!(a.input, "btt-ebb36-v1.2");
    // at most one of the three
    for l in [
        "build --config a.kdl --board b",
        "build --board b --test-config t.kdl",
        "build --config a.kdl --test-config t.kdl",
    ] {
        let e = p(l).unwrap_err();
        assert!(e.contains("cannot be used with"), "{l}: {e}");
    }
    // a leftover positional names the new spelling, in every subcommand
    for cmd in ["build", "plan", "clippy", "flash", "debug-run"] {
        let e = p(&format!("{cmd} configs/printers/x.kdl")).unwrap_err();
        assert!(
            e.contains(&format!("`ks-fw {cmd} --config configs/printers/x.kdl`"))
                && e.contains("--board configs/printers/x.kdl")
                && e.contains("--test-config configs/printers/x.kdl"),
            "{cmd}: {e}"
        );
        let e = p(&format!("{cmd} --board b x.kdl")).unwrap_err();
        assert!(e.contains("takes no positional argument"), "{cmd}: {e}");
    }
    let e = p("options-file x.kdl o.kdl").unwrap_err();
    assert!(
        e.contains("options-file takes PATH only") && e.contains("--test-config"),
        "{e}"
    );
    // the old `<board> --board` names the new spelling, not clap's
    let e = p("plan btt-ebb36-v1.2 --board").unwrap_err();
    assert!(e.contains("`ks-fw plan --board btt-ebb36-v1.2`"), "{e}");
    let e = p("plan btt-ebb36-v1.2 --board --config-node link").unwrap_err();
    assert!(e.contains("`ks-fw plan --board btt-ebb36-v1.2`"), "{e}");
    let e = p("build --board").unwrap_err();
    assert!(
        e.contains("--board ID") && e.contains("board file or id"),
        "{e}"
    );
    // the hint's flag fits the word
    let dir = std::env::temp_dir().join(format!("ksfw-stray-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tc = dir.join("t.kdl");
    std::fs::write(&tc, "test-build board=\"btt-ebb36-v1.2\"\n").unwrap();
    let pc = dir.join("p.kdl");
    std::fs::write(&pc, "format-version 1\n").unwrap();
    for (word, flag) in [
        ("btt-skr-mini-e3-v3.0".to_string(), "--board"),
        ("configs/boards/x.board.kdl".to_string(), "--board"),
        (tc.display().to_string(), "--test-config"),
        (pc.display().to_string(), "--config"),
    ] {
        let e = p(&format!("plan {word}")).unwrap_err();
        assert!(
            e.contains(&format!("`ks-fw plan {flag} {word}` is the likely one")),
            "{word}: {e}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    // a flag already names the input: just an unexpected word
    let e = p("plan --config configs/printers/x.kdl extra").unwrap_err();
    assert!(
        e.contains("unexpected argument `extra`") && !e.contains("likely"),
        "{e}"
    );
    // an explicit empty --config is an error, not the default lookup
    let e = args::parse(&["build".to_string(), "--config".to_string(), String::new()]).unwrap_err();
    assert!(e.contains("--config"), "{e}");
    // a printer config is `--config`, a test config is not one
    let e = p("build --test-config heat.gcode").unwrap_err();
    assert!(e.contains("--test-config") && e.contains(".kdl"), "{e}");
}

/// Without `--config` the printer config comes from `$KISEKI_CONFIG`, then
/// the XDG file; `--board` and `--test-config` take no default (K-775).
#[test]
fn the_default_config_lookup() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    };
    let none = |_: &std::path::Path| false;
    let mut a = args::parse(&["build".into(), "--device".into(), "main".into()]).unwrap();
    let note = a
        .resolve_config(&env(&[("KISEKI_CONFIG", "/e/p.kdl")]), &none)
        .unwrap();
    assert_eq!(a.input, "/e/p.kdl");
    assert!(note.unwrap().contains("$KISEKI_CONFIG"));
    let mut a = args::parse(&["build".into()]).unwrap();
    let xdg = |p: &std::path::Path| p == std::path::Path::new("/h/.config/kiseki/printer.kdl");
    a.resolve_config(&env(&[("HOME", "/h")]), &xdg).unwrap();
    assert_eq!(a.input, "/h/.config/kiseki/printer.kdl");
    let mut a = args::parse(&["build".into()]).unwrap();
    let e = a
        .resolve_config(&env(&[("HOME", "/h")]), &none)
        .unwrap_err();
    assert!(e.contains("--config") && e.contains("$KISEKI_CONFIG") && e.contains("/h/.config"));
    // the flag wins; a board or test config never takes the default
    let mut a = args::parse(&["build".into(), "--config".into(), "f.kdl".into()]).unwrap();
    assert_eq!(
        a.resolve_config(&env(&[("KISEKI_CONFIG", "/e/p.kdl")]), &none),
        Ok(None)
    );
    assert_eq!(a.input, "f.kdl");
    let mut a = args::parse(&["build".into(), "--board".into(), "b".into()]).unwrap();
    assert_eq!(
        a.resolve_config(&env(&[("KISEKI_CONFIG", "/e/p.kdl")]), &none),
        Ok(None)
    );
    assert_eq!(a.input, "b");
}

/// `motor-groups`: derived for the Trident's Manta on precise-ring and on
/// burst; board mode takes `firmware {
/// motor-groups }` with precise-ring or burst; the build script's
/// resolver refuses a group with an unused member before cargo runs.
#[test]
fn motor_groups_reach_the_options() {
    let p = plan_of("configs/printers/trident-manta-ebb36-precise-ring.kdl --device main").unwrap();
    assert_eq!(p.options.get(OptionKey::MotorGroups), Some("M3+M4+M5"));
    let p = plan_of("configs/printers/trident-manta-ebb36.kdl --device main").unwrap();
    assert_eq!(p.options.get(OptionKey::MotorGroups), Some("M3+M4+M5"));
    let b = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { motor-groups "M3+M4+M5"; }"#],
        &[],
    )
    .unwrap();
    assert_eq!(b.options.get(OptionKey::MotorGroups), Some("M3+M4+M5"));
    let b = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { step-output "precise-ring"; motor-groups "M3+M4+M5" "M1+M2"; }"#],
        &[],
    )
    .unwrap();
    assert_eq!(
        b.options.get(OptionKey::MotorGroups),
        Some("M1+M2,M3+M4+M5")
    );
    let e = plan_nodes(
        "btt-manta-m8p-v2.0",
        &[r#"firmware { step-output "precise-ring"; unused-motors "M4"; motor-groups "M3+M4"; }"#],
        &[],
    )
    .unwrap_err();
    assert!(e.contains("motor `M4` is left unused"), "{e}");
}

/// The UART link's rate goes into the image as `uart-baud`: left out at
/// its default (250 000, so the hash is that of an image without it),
/// written when set.
#[test]
fn uart_link_baud_is_a_build_option() {
    let inert = "firmware { unused-motors \"X\" \"Y\" \"Z\" \"Z1\"; }";
    let dflt = plan_nodes("sovol-sv06-ace-main", &["link \"uart\"", inert], &[]).unwrap();
    assert_eq!(dflt.link, "uart");
    assert!(
        dflt.options_text.contains("uart-baud \"250000\""),
        "{}",
        dflt.options_text
    );
    let fast = plan_nodes(
        "sovol-sv06-ace-main",
        &["link \"uart\" baud=1000000", inert],
        &[],
    )
    .unwrap();
    assert!(fast.options_text.contains("uart-baud \"1000000\""));
    assert_ne!(dflt.options_text, fast.options_text);
    // The board file's Katapult rate goes to the flash step only, whatever
    // the link runs; it is no build option.
    assert_eq!(dflt.flash.uart_baud, Some(250_000));
    assert_eq!(dflt.flash.katapult_baud, Some(250_000));
    assert_eq!(fast.flash.uart_baud, Some(1_000_000));
    assert_eq!(fast.flash.katapult_baud, Some(250_000));
    assert!(!fast.options_text.contains("katapult-baud"));
    // A bootloader the config names other than Katapult has no Katapult rate.
    let none = plan_nodes(
        "sovol-sv06-ace-main",
        &["link \"uart\"", "bootloader \"none\"", inert],
        &[],
    )
    .unwrap();
    assert_eq!(none.flash.katapult_baud, None);
    // Only a UART link carries it. Nothing in a config or on the command
    // line sets it on another link (`baud=` is refused there, `--set` and
    // `firmware { }` do not take it); a hand-written options file that does
    // is refused by the build scripts (`scripts/check-fw.sh full`).
    let usb = plan_of("btt-octopus-v1.1-f446 --board").unwrap();
    assert!(!usb.options_text.contains("uart-baud"));
    assert!(plan_of("btt-octopus-v1.1-f446 --board --set uart-baud=250000").is_err());
}
