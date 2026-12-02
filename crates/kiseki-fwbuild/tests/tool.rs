// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Argument parsing and plan resolution; no cargo is run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

fn parse(line: &str) -> Result<Args, String> {
    let v: Vec<String> = line.split_whitespace().map(str::to_string).collect();
    args::parse(&v)
}

fn plan_of(line: &str) -> Result<Plan, String> {
    plan::plan(&parse(line)?, &at())
}

#[test]
fn grammar_of_the_proposal() {
    let a = parse(
        "btt-ebb36-v1.2 --board --link can --bootloader katapult@0x2000 --flash-kib 128 \
         --device-id abc-1 --can-bitrate 500000 --eddy-probe I2C.3,I2C.4 --eddy-probe-khz=100 \
         --eddy-probe-pullups internal --watchdog off --heat-without-watchdog --tick-in-ram on \
         --step-output timed --status-pin PB9 --spare-pins IO.1,EXP1.3 --unused-motors MOTOR7 \
         --fan-pwm software --neopixel off --features bench-stream,panic-test \
         --set step-mirror=PB5,PB8 --set test-fans=PB1 --out /tmp/x --clippy --print",
    )
    .unwrap();
    assert!(a.board_mode && a.clippy && a.print);
    assert_eq!(a.input, "btt-ebb36-v1.2");
    assert_eq!(a.features, ["bench-stream", "panic-test"]);
    assert_eq!(a.out.as_deref(), Some("/tmp/x"));
    let get = |k| {
        a.options
            .iter()
            .find(|(o, _)| *o == k)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get(OptionKey::EddyProbeKhz), Some("100"));
    assert_eq!(get(OptionKey::HeatWithoutWatchdog), Some("1"));
    assert_eq!(get(OptionKey::StepMirror), Some("PB5,PB8"));
    assert_eq!(
        a.options.len(),
        19,
        "17 generic flags plus two bench options"
    );
}

#[test]
fn argument_errors_say_what_is_wrong() {
    let e = |l: &str| parse(l).unwrap_err();
    assert!(e("--board").contains("nothing to build"));
    assert!(e("a b --board").contains("more than one board"));
    assert!(e("a --board --nope").contains("unknown option --nope"));
    assert!(e("a --board --wathdog off").contains("did you mean --watchdog"));
    assert!(e("a --board --watchdog maybe").contains("expected on or off"));
    assert!(e("a --board --flash-kib 0").contains("positive number"));
    assert!(e("a --board --flash-kib abc").contains("positive number"));
    assert!(e("a --board --eddy-probe-khz 200").contains("100 or 400"));
    assert!(e("a --board --link").contains("needs a value"));
    assert!(e("a --board --link usb --link can").contains("given twice"));
    assert!(e("a --board --heat-without-watchdog=1").contains("takes no value"));
    assert!(e("a --board --set link=usb").contains("use --link"));
    assert!(e("a --board --set bogus=1").contains("not an option"));
    assert!(e("a --board --set test-fans").contains("KEY=VALUE"));
    assert!(e("a --board --features a,b/c").contains("not a feature name"));
    // printer-config mode: a board id or board file needs --board
    assert!(e("btt-skr-mini-e3-v3.0").contains("add `--board`"));
    assert!(e("x.board.kdl --device main").contains("add `--board`"));
    let g = e("heat.gcode");
    assert!(
        g.contains("not a printer config") && g.contains(".kdl"),
        "{g}"
    );
    assert!(!g.contains("is a board"), "{g}");
    assert!(e("a --board --device main").contains("printer-config mode"));
    assert!(parse("p.kdl --device main").is_ok());
    assert!(parse("p.kdl").is_ok());
}

/// The images of the AGENTS.md check block, as the tool resolves them.
#[test]
fn resolution_of_the_check_block_images() {
    let skr = plan_of("btt-skr-mini-e3-v3.0 --board").unwrap();
    assert_eq!(skr.profile, "release");
    assert_eq!(skr.link, "usb");
    assert_eq!(skr.options_text, "board \"btt-skr-mini-e3-v3.0\"\n");
    assert_eq!(
        skr.cargo_args.join(" "),
        "build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi"
    );
    assert!(skr.uf2.is_none());
    assert!(
        skr.elf
            .ends_with("fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32")
    );

    let can = plan_of("btt-ebb36-v1.2 --board").unwrap();
    assert_eq!((can.profile, can.link.as_str()), ("release-small", "can"));
    // the same die as the default part: the default build, as `cargo build-small`
    assert!(
        can.cargo_args
            .join(" ")
            .ends_with("--target thumbv6m-none-eabi")
    );
    let usb = plan_of("btt-ebb36-v1.2 --board --link USB").unwrap();
    assert_eq!(usb.link, "usb", "the board's spelling");
    assert_eq!(usb.options_text, "board \"btt-ebb36-v1.2\"\nlink \"usb\"\n");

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
            .ends_with("-p kiseki-fw-rp --target thumbv6m-none-eabi")
    );
    assert!(
        rp.uf2
            .as_ref()
            .unwrap()
            .ends_with("release/kiseki-fw-rp.uf2")
    );
    assert!(
        plan_of("btt-eddy-usb --board --clippy")
            .unwrap()
            .uf2
            .is_none()
    );

    // a flash override moves the profile
    let small = plan_of("btt-skr-mini-e3-v3.0 --board --flash-kib 128").unwrap();
    assert_eq!(small.profile, "release-small");
}

#[test]
fn options_become_the_file_and_features_are_added() {
    let p = plan_of(
        "btt-skr-mini-e3-v3.0 --board --eddy-probe EXP1.8,EXP1.6 --eddy-probe-khz 100 \
         --step-output timed --set step-mirror=PB5,PB8,PB9 --features bench-stream",
    )
    .unwrap();
    // canonical order, strings, no paths
    assert_eq!(
        p.options_text,
        "board \"btt-skr-mini-e3-v3.0\"\neddy-probe \"EXP1.8,EXP1.6\"\neddy-probe-khz \"100\"\n\
         step-output \"timed\"\nstep-mirror \"PB5,PB8,PB9\"\n"
    );
    assert!(
        p.cargo_args
            .join(" ")
            .ends_with("--target thumbv6m-none-eabi --features bench-stream")
    );
    assert_eq!(
        p.env_set,
        [(
            "KISEKI_BUILD_OPTIONS".to_string(),
            p.options_path.display().to_string()
        )]
    );
    // the command line names the file; --print text names everything
    let d = p.describe();
    assert!(d.contains("cd fw && KISEKI_BUILD_OPTIONS="));
    assert!(d.contains("step-mirror \"PB5,PB8,PB9\""));
}

#[test]
fn the_options_file_is_a_function_of_its_content() {
    // order of flags and the way the board is named do not matter
    let a = plan_of("btt-skr-mini-e3-v3.0 --board --watchdog off --link usb").unwrap();
    let b =
        plan_of("configs/boards/btt-skr-mini-e3-v3.0.board.kdl --link usb --watchdog off --board")
            .unwrap();
    assert_eq!(a.options_text, b.options_text);
    assert_eq!(a.options_path, b.options_path);
    // the caller's directory does not matter either
    let mut elsewhere = at();
    elsewhere.cwd = repo().join("crates");
    let c = plan::plan(
        &parse(
            "../configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board --watchdog off --link usb",
        )
        .unwrap(),
        &elsewhere,
    )
    .unwrap();
    assert_eq!(a.options_text, c.options_text);
    assert_eq!(a.options_path, c.options_path);
    // other options, other file
    let d = plan_of("btt-skr-mini-e3-v3.0 --board --watchdog on --link usb").unwrap();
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
    let e = plan_of("btt-skr-mini-e3-v3.0 --board --link can").unwrap_err();
    assert!(
        e.contains("no link `can`") && e.contains("usb, tft-uart"),
        "{e}"
    );
    // an mcu the firmware has no crate for (the F4 Octopus boards)
    let e = plan_of("btt-octopus-v1.1-f407 --board").unwrap_err();
    assert!(
        e.contains("has no firmware crate") && e.contains("STM32G0B1RE"),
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
                e.contains("has no firmware crate") || e.contains("abstract base"),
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
    assert!(plan::check_env([v("KISEKI_LINK", "")]).is_ok());
    let e =
        plan::check_env([v("KISEKI_LINK", "usb"), v("KISEKI_STEP_OUTPUT", "timed")]).unwrap_err();
    assert!(e.contains("KISEKI_LINK, KISEKI_STEP_OUTPUT are set"), "{e}");
    let e = plan::check_env([v("KISEKI_BUILD_OPTIONS", "/x")]).unwrap_err();
    assert!(e.contains("KISEKI_BUILD_OPTIONS is set"), "{e}");
    // what is taken out of cargo's environment
    let names = [
        "PATH",
        "KISEKI_LINK",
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
            "KISEKI_LINK"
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
    let e = parse("btt-skr-mini-e3-v3.0 --board --out --print").unwrap_err();
    assert!(
        e.contains("--out needs a value") && e.contains("--print"),
        "{e}"
    );
    let e = parse("btt-skr-mini-e3-v3.0 --board --link --print").unwrap_err();
    assert!(e.contains("--link needs a value"), "{e}");
    let e = parse("btt-skr-mini-e3-v3.0 --board --link=").unwrap_err();
    assert!(e.contains("--link: the value is empty"), "{e}");
    let v: Vec<String> = ["b", "--board", "--device-id", ""]
        .map(String::from)
        .to_vec();
    let e = args::parse(&v).unwrap_err();
    assert!(e.contains("--device-id: the value is empty"), "{e}");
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

/// `--bootloader katapult@<offset>`: a parsable offset moves the application
/// start; a malformed one is an error naming it, never a silent fall-back
/// to the board file's offset (flash2 review finding 17).
#[test]
fn bootloader_offset_is_parsed_or_refused() {
    let p = plan_of("btt-skr-mini-e3-v3.0 --board --bootloader katapult@0x1000").unwrap();
    assert_eq!(p.flash.app_start, 0x0800_1000);
    let p = plan_of("btt-skr-mini-e3-v3.0 --board --bootloader katapult@8192").unwrap();
    assert_eq!(p.flash.app_start, 0x0800_2000);
    let e = plan_of("btt-skr-mini-e3-v3.0 --board --bootloader katapult@0x2g00")
        .err()
        .unwrap();
    assert!(e.contains("`0x2g00` cannot be parsed"), "{e}");
}
