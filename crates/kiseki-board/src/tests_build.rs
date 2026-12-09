// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of the chip -> build table and of `BuildOptions`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::build_options::*;
use crate::build_target::*;
use std::collections::HashMap;
use std::path::Path;

fn parse(src: &str) -> Result<BuildOptions, String> {
    BuildOptions::parse(Path::new("/o/options.kdl"), src).map_err(|e| e.to_string())
}

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| m.get(k).cloned()
}

fn no_file(_: &Path) -> std::io::Result<String> {
    Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no file"))
}

// ------------------------------------------------------------------ table

#[test]
fn table_rows_are_what_the_aliases_build() {
    let row = |c: &str| *build_target(c).unwrap();
    let g0 = row("STM32G0B1RE");
    assert_eq!(g0.crate_name(), "kiseki-fw-stm32");
    assert_eq!(g0.target(), "thumbv6m-none-eabi");
    assert_eq!(g0.feature, "stm32g0b1re");
    assert_eq!(g0.profile.profile(512), "release");
    assert_eq!(g0.profile.profile(128), "release-small");
    assert_eq!(row("STM32G0B1RC").profile.profile(256), "release");
    assert_eq!(row("STM32G0B1CB").profile.profile(128), "release-small");
    assert_eq!(row("STM32G0B1CB").profile.profile(512), "release-small");
    let h7 = row("STM32H723ZE");
    assert_eq!(h7.target(), "thumbv7em-none-eabihf");
    assert_eq!(h7.feature, "stm32h723ze");
    assert_eq!(h7.profile.profile(1024), "release");
    let h750 = row("STM32H750VB");
    assert_eq!(h750.family, ChipFamily::H7);
    assert_eq!(h750.target(), "thumbv7em-none-eabihf");
    assert_eq!(h750.feature, "stm32h750vb");
    // built as the 1 MiB part of the board file (user decision 2026-12-08)
    assert_eq!(h750.profile.profile(1024), "release");
    assert_eq!(h750.build_feature(), "stm32h750vb");
    let rp = row("RP2040");
    assert_eq!(rp.crate_name(), "kiseki-fw-rp");
    assert_eq!(rp.target(), "thumbv6m-none-eabi");
    assert_eq!(rp.feature, "rp2040");
    assert!(build_target("stm32g0b1re").is_some(), "case is ignored");
    assert!(build_target("STM32F407").is_none());
}

#[test]
fn the_can_bridge_is_built_for_the_stm32h723_and_h750_only() {
    assert_eq!(can_bridge_refusal("STM32H723ZE"), None);
    assert_eq!(can_bridge_refusal("stm32h723zg"), None);
    // The Sovol Zero's H750 (ksk-px0s).
    assert_eq!(can_bridge_refusal("STM32H750VB"), None);
    assert_eq!(can_bridge_refusal("stm32h750vb"), None);
    // An H7 the firmware does not build has no bridge either.
    assert!(can_bridge_refusal("STM32H743ZI").is_some());
    // Another H7 part that `of_chip` may one day accept for a plain image is
    // not accepted for a bridge until it is named in `h7_bridge_part`.
    assert!(h7_bridge_part("STM32H723ZE") && h7_bridge_part("STM32H750VB"));
    for chip in ["STM32H743ZI", "STM32H753XI", "STM32H7A3ZI", "STM32H725IG"] {
        assert!(!h7_bridge_part(chip), "{chip}");
    }
    for chip in ["STM32G0B1RE", "STM32G0B1CB"] {
        let e = can_bridge_refusal(chip).unwrap();
        assert!(
            e.contains("STM32H723 and STM32H750 only") && e.contains("STM32G0"),
            "{e}"
        );
    }
    assert!(
        can_bridge_refusal("RP2040")
            .unwrap()
            .contains("no CAN controller")
    );
    assert!(can_bridge_refusal("STM32F446ZE").is_some());
    // F1: a bridge is USB and CAN at once, refused for the shared packet SRAM.
    let f1 = can_bridge_refusal("STM32F103RE").unwrap();
    assert!(f1.contains("packet SRAM") && f1.contains("RM0008"), "{f1}");
}

/// ksk-pirk: USB and CAN together are refused on the F103 only, naming the
/// shared packet SRAM; one link alone is fine everywhere.
#[test]
fn usb_and_can_together_are_refused_on_the_f103() {
    for chip in ["STM32F103RE", "stm32f103c8"] {
        let e = usb_can_refusal(chip, true, true).unwrap();
        assert!(
            e.contains("share") && e.contains("512-byte packet SRAM"),
            "{e}"
        );
        assert_eq!(usb_can_refusal(chip, true, false), None);
        assert_eq!(usb_can_refusal(chip, false, true), None);
    }
    for chip in ["STM32G0B1RE", "STM32H723ZE", "RP2040"] {
        assert_eq!(usb_can_refusal(chip, true, true), None, "{chip}");
    }
}

#[test]
fn family_is_by_prefix_and_agrees_with_the_rows() {
    assert_eq!(ChipFamily::of_chip("stm32g0b1ke"), Some(ChipFamily::G0));
    assert_eq!(ChipFamily::of_chip("STM32H723VG"), Some(ChipFamily::H7));
    assert_eq!(ChipFamily::of_chip("stm32h750vb"), Some(ChipFamily::H7));
    assert_eq!(ChipFamily::of_chip("STM32H743ZI"), None);
    assert_eq!(ChipFamily::of_chip("RP2040"), Some(ChipFamily::Rp2040));
    assert_eq!(ChipFamily::of_chip("RP2350"), None);
    assert_eq!(ChipFamily::of_chip("STM32F4"), None);
    assert_eq!(ChipFamily::of_chip("stm32f103c8"), Some(ChipFamily::F1));
    assert_eq!(ChipFamily::of_chip("STM32F103RE"), Some(ChipFamily::F1));
    assert_eq!(ChipFamily::of_chip("STM32F105RC"), None);
    for t in BUILD_TARGETS {
        assert_eq!(ChipFamily::of_chip(t.chip), Some(t.family), "{}", t.chip);
        assert_eq!(t.feature, t.chip.to_ascii_lowercase());
    }
    assert_eq!(ChipFamily::G0.build_command(), "cargo build --release");
    assert_eq!(ChipFamily::H7.build_command(), "cargo build-h7");
    assert_eq!(ChipFamily::Rp2040.build_command(), "cargo build-rp");
    assert_eq!(ChipFamily::F1.build_command(), "cargo build-f1");
    assert_eq!(ChipFamily::F1.target(), "thumbv7m-none-eabi");
    assert_eq!(ChipFamily::F1.uid_address(), Some(0x1FFF_F7E8));
    // The Sovol Zero toolhead, assumed an F103xE (512 KiB): the standing
    // `release` profile; 128 KiB or less would take the size profile.
    assert!(build_target("STM32F103C8").is_none());
    let f1 = build_target("STM32F103RE").unwrap();
    assert_eq!(f1.profile.profile(512), "release");
    assert_eq!(f1.profile.profile(64), "release-small");
    assert_eq!(f1.crate_name(), "kiseki-fw-stm32");
}

#[test]
fn chip_features_per_crate_and_fits() {
    let stm: Vec<_> = chip_features("kiseki-fw-stm32").collect();
    assert_eq!(
        stm,
        [
            "stm32g0b1re",
            "stm32g0b1rc",
            "stm32g0b1cb",
            "stm32h723ze",
            "stm32h750vb",
            "stm32f103re"
        ]
    );
    assert_eq!(
        chip_features("kiseki-fw-rp").collect::<Vec<_>>(),
        ["rp2040"]
    );
    // The default G0 feature builds any G0B1; no other feature substitutes.
    assert!(feature_fits("stm32g0b1re", "stm32g0b1ke"));
    assert!(feature_fits("stm32g0b1cb", "stm32g0b1cb"));
    assert!(!feature_fits("stm32g0b1rc", "stm32g0b1ke"));
    assert!(!feature_fits("stm32g0b1re", "stm32h723ze"));
}

// ------------------------------------------------------------------ keys

#[test]
fn keys_are_the_30_variables() {
    assert_eq!(OptionKey::ALL.len(), 30);
    let bench = OptionKey::ALL.iter().filter(|k| k.is_bench()).count();
    assert_eq!(
        bench, 8,
        "test-pwm-outputs, test-neopixel, boot-marker, step-mirror, burst-limit, allow-placeholder, opt-level, size-budget-pct"
    );
    for k in OptionKey::ALL {
        assert!(k.env_name().starts_with("KISEKI_"));
        assert_eq!(
            k.env_name()["KISEKI_".len()..]
                .to_lowercase()
                .replace('_', "-"),
            k.file_name(),
            "file name is the variable in kebab case"
        );
    }
}

// ------------------------------------------------------------------ file

#[test]
fn file_parses_strings_and_integers() {
    let o = parse("board \"btt-ebb36-v1.2\"\nflash-kib 128\ncan-bitrate \"500000\"\n").unwrap();
    assert_eq!(o.get(OptionKey::Board), Some("btt-ebb36-v1.2"));
    assert_eq!(o.get(OptionKey::FlashKib), Some("128"));
    assert_eq!(o.get(OptionKey::CanBitrate), Some("500000"));
    assert_eq!(o.get(OptionKey::Link), None);
    assert_eq!(o.source(), &OptionsSource::File("/o/options.kdl".into()));
}

#[test]
fn file_is_strict_with_diagnostics() {
    let e = parse("linkk \"usb\"\n").unwrap_err();
    assert!(e.contains("/o/options.kdl:1:1"), "{e}");
    assert!(e.contains("unknown build option `linkk`"), "{e}");
    assert!(e.contains("did you mean `link`?"), "{e}");
    assert!(
        parse("link \"a\"\nlink \"b\"\n")
            .unwrap_err()
            .contains("2:1: error: duplicate `link`")
    );
    assert!(
        parse("link\n")
            .unwrap_err()
            .contains("`link` needs a value")
    );
    assert!(
        parse("link \"a\" \"b\"\n")
            .unwrap_err()
            .contains("takes 1 argument")
    );
    assert!(
        parse("link \"a\" x=1\n")
            .unwrap_err()
            .contains("unknown property `x`")
    );
    assert!(
        parse("link \"a\" {\n  b\n}\n")
            .unwrap_err()
            .contains("takes no children")
    );
    assert!(
        parse("watchdog #true\n")
            .unwrap_err()
            .contains("expected a string or an integer")
    );
    assert!(parse("link \"a\n").unwrap_err().contains("KDL v2 syntax"));
}

#[test]
fn render_round_trips_in_canonical_order() {
    let mut o = BuildOptions::empty();
    o.set(OptionKey::SparePins, "IO.1,EXP1.3");
    o.set(OptionKey::Board, "btt-ebb36-v1.2");
    o.set(OptionKey::StatusPin, "a\"b\\c");
    let text = o.render();
    assert_eq!(
        text,
        "board \"btt-ebb36-v1.2\"\nstatus-pin \"a\\\"b\\\\c\"\nspare-pins \"IO.1,EXP1.3\"\n"
    );
    let back = parse(&text).unwrap();
    for k in OptionKey::ALL {
        assert_eq!(back.get(*k), o.get(*k), "{k:?}");
    }
    // The text does not depend on where the file is.
    let other = BuildOptions::parse(Path::new("/elsewhere/o.kdl"), &text).unwrap();
    assert_eq!(other.render(), text);
}

// ------------------------------------------------------------------ env

#[test]
fn env_fallback_maps_every_variable() {
    for k in OptionKey::ALL {
        let o = BuildOptions::from_env_with(&env_of(&[(k.env_name(), "v")]), &no_file).unwrap();
        assert_eq!(o.get(*k), Some("v"), "{k:?}");
        assert_eq!(o.source(), &OptionsSource::Env);
        let others = OptionKey::ALL
            .iter()
            .filter(|j| o.get(**j).is_some())
            .count();
        assert_eq!(others, 1, "{k:?} sets only itself");
    }
    let none = BuildOptions::from_env_with(&env_of(&[]), &no_file).unwrap();
    assert!(!none.has_firmware_options());
}

#[test]
fn env_empty_value_is_unset_but_board_keeps_its_raw_value() {
    let o = BuildOptions::from_env_with(
        &env_of(&[("KISEKI_LINK", ""), ("KISEKI_BOARD", "")]),
        &no_file,
    )
    .unwrap();
    assert_eq!(o.get(OptionKey::Link), None);
    assert_eq!(o.get(OptionKey::Board), None);
    assert_eq!(o.raw(OptionKey::Board), Some(""));
}

#[test]
fn bench_options_do_not_count_as_firmware_options() {
    let o = BuildOptions::from_env_with(&env_of(&[("KISEKI_TEST_PWM_OUTPUTS", "PA1")]), &no_file)
        .unwrap();
    assert!(!o.has_firmware_options());
    let o = BuildOptions::from_env_with(&env_of(&[("KISEKI_LINK", "usb")]), &no_file).unwrap();
    assert!(o.has_firmware_options());
}

#[test]
fn options_file_is_read_through_the_variable() {
    let read = |p: &Path| {
        assert_eq!(p, Path::new("/o/x.kdl"));
        Ok("link \"usb\"\n".to_string())
    };
    let o =
        BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "/o/x.kdl")]), &read).unwrap();
    assert_eq!(o.get(OptionKey::Link), Some("usb"));
    // An empty variable is unset.
    let o = BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "")]), &no_file).unwrap();
    assert_eq!(o.source(), &OptionsSource::Env);
}

#[test]
fn both_sources_set_is_an_error_naming_the_variables() {
    let read = |_: &Path| Ok(String::new());
    let e = BuildOptions::from_env_with(
        &env_of(&[
            (BUILD_OPTIONS_VAR, "/o/x.kdl"),
            ("KISEKI_LINK", "usb"),
            ("KISEKI_WATCHDOG", "off"),
        ]),
        &read,
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("KISEKI_LINK, KISEKI_WATCHDOG are set as well"),
        "{e}"
    );
    assert!(e.contains("two sources"), "{e}");
    let e = BuildOptions::from_env_with(
        &env_of(&[(BUILD_OPTIONS_VAR, "/o/x.kdl"), ("KISEKI_BOARD", "b")]),
        &read,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("KISEKI_BOARD is set as well"), "{e}");
    // An empty variable beside the file is not a second source.
    assert!(
        BuildOptions::from_env_with(
            &env_of(&[(BUILD_OPTIONS_VAR, "/o/x.kdl"), ("KISEKI_LINK", "")]),
            &read
        )
        .is_ok()
    );
}

#[test]
fn options_file_path_relative_to_fw_and_readable() {
    // relative: against fw/, the parent of the firmware crate's manifest dir
    let read = |p: &Path| {
        assert_eq!(p, Path::new("/repo/fw/test-configs/ra.kdl"));
        Ok("link \"usb\"\n".to_string())
    };
    let o = BuildOptions::from_env_with(
        &env_of(&[
            (BUILD_OPTIONS_VAR, "test-configs/ra.kdl"),
            ("CARGO_MANIFEST_DIR", "/repo/fw/kiseki-fw-stm32"),
        ]),
        &read,
    )
    .unwrap();
    assert_eq!(o.get(OptionKey::Link), Some("usb"));
    let e = BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "rel.kdl")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(e.contains("CARGO_MANIFEST_DIR is not set"), "{e}");
    let e = BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "/o/x.kdl")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(e.contains("cannot read the build options file"), "{e}");
}

// ------------------------------------------------------------------ rerun

#[test]
fn rerun_lines_watch_every_variable_and_the_file() {
    let env = BuildOptions::empty().rerun_lines();
    assert_eq!(
        env.len(),
        36,
        "30 options + 5 removed + KISEKI_BUILD_OPTIONS"
    );
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_BUILD_OPTIONS".to_string()));
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_I2C_BUS".to_string()));
    // Removed (2026-12-08), still watched so setting one fails the build.
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_ACCELEROMETER".to_string()));
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_EDDY_PROBE".to_string()));
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_CAN_BRIDGE".to_string()));
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_SPI_BUS".to_string()));
    // A removed variable is still watched, so setting it fails the build.
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_EDDY_PROBE_KHZ".to_string()));
    assert!(!env.iter().any(|l| l.contains("rerun-if-changed")));
    let file = parse("link \"usb\"\n").unwrap().rerun_lines();
    assert!(file.contains(&"cargo:rerun-if-changed=/o/options.kdl".to_string()));
}

// ------------------------------------------------------------------ review round (ksk-tzuv)

#[test]
fn integers_only_for_numeric_options() {
    // numeric options take a bare integer
    let o = parse("flash-kib 128\ncan-bitrate 500_000\nheat-without-watchdog 1\n").unwrap();
    assert_eq!(o.get(OptionKey::FlashKib), Some("128"));
    assert_eq!(o.get(OptionKey::CanBitrate), Some("500000"));
    // a string option given a bare number is an error that says what to write,
    // not a silent `1_0` -> "10"
    let e = parse("device-id 1_0\n").unwrap_err();
    assert!(
        e.contains("`device-id` takes a string, found the number 10"),
        "{e}"
    );
    assert!(e.contains("device-id \"10\""), "{e}");
    let e = parse("link 5\n").unwrap_err();
    assert!(e.contains("takes a string"), "{e}");
    // quoted digits are fine for a string option
    let o = parse("device-id \"0123456789ab\"\n").unwrap();
    assert_eq!(o.get(OptionKey::DeviceId), Some("0123456789ab"));
    // and render writes strings for all, so the round trip holds
    let o = parse("flash-kib 64\n").unwrap();
    assert_eq!(o.render(), "flash-kib \"64\"\n");
    assert_eq!(
        parse(&o.render()).unwrap().get(OptionKey::FlashKib),
        Some("64")
    );
}

/// Every `KISEKI_*` name a build script or firmware source mentions is an
/// option of the table (or the options-file variable), so a new variable
/// cannot be read without going through `OptionKey` (which gives it the
/// both-sources rule and the rerun lines).
#[test]
fn every_kiseki_variable_in_the_firmware_build_is_in_the_table() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fw");
    let known: Vec<&str> = OptionKey::ALL
        .iter()
        .map(|k| k.env_name())
        .chain([BUILD_OPTIONS_VAR])
        .collect();
    let mut files = Vec::new();
    for krate in ["kiseki-fw-stm32", "kiseki-fw-rp", "kiseki-fw-support"] {
        files.push(root.join(krate).join("build.rs"));
        collect_rs(&root.join(krate).join("src"), &mut files);
    }
    let mut checked = 0;
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        checked += 1;
        let b = text.as_bytes();
        let mut i = 0;
        while let Some(p) = text[i..].find("KISEKI_") {
            let start = i + p;
            let mut end = start;
            while end < b.len()
                && (b[end].is_ascii_uppercase() || b[end].is_ascii_digit() || b[end] == b'_')
            {
                end += 1;
            }
            let name = text[start..end].trim_end_matches('_');
            // a name that continues a longer identifier (`MY_KISEKI_X`) is not ours
            let own = start == 0 || !(b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_');
            assert!(
                !own || name == "KISEKI" || known.contains(&name),
                "{} mentions {name}, which is not in OptionKey::ALL (add it there so the build \
                 tool and the both-sources rule see it)",
                f.display()
            );
            i = end.max(start + 1);
        }
    }
    assert!(checked >= 2, "the firmware sources were not found");
}

fn collect_rs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The chip table, the aliases of `fw/.cargo/config.toml` and the crates'
/// `[features]` say the same: nothing else ties them together.
#[test]
fn table_agrees_with_the_fw_aliases_and_features() {
    let fw = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fw");
    let cfg = std::fs::read_to_string(fw.join(".cargo/config.toml")).unwrap();
    // the default target of the fw workspace is the G0's
    assert!(
        cfg.contains(&format!("target = \"{}\"", ChipFamily::G0.target())),
        "fw/.cargo/config.toml build.target"
    );
    let alias = |name: &str| -> String {
        cfg.lines()
            .find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == name).then(|| v.trim().trim_matches('"').to_string())
            })
            .unwrap_or_else(|| panic!("alias `{name}` missing in fw/.cargo/config.toml"))
    };
    // a family's build command is `cargo <alias>` (or plain `cargo build`)
    for fam in [
        ChipFamily::G0,
        ChipFamily::H7,
        ChipFamily::F1,
        ChipFamily::Rp2040,
    ] {
        let cmd = fam.build_command();
        match cmd.strip_prefix("cargo build-") {
            None => assert_eq!(fam, ChipFamily::G0, "only the G0 is the plain build: {cmd}"),
            Some(a) => {
                let body = alias(&format!("build-{a}"));
                assert!(body.contains("--release"), "{cmd}: {body}");
                if fam != ChipFamily::G0 && fam != ChipFamily::Rp2040 {
                    assert!(body.contains(fam.target()), "{cmd}: {body}");
                }
                if fam == ChipFamily::Rp2040 {
                    assert!(body.contains(&format!("-p {}", fam.crate_name())), "{body}");
                }
                for t in BUILD_TARGETS.iter().filter(|t| t.family == fam) {
                    if fam == ChipFamily::F1 {
                        assert!(
                            body.contains(&format!("--features {}", t.feature)),
                            "{body}"
                        );
                    }
                }
            }
        }
    }
    // every H7 part has its own build alias naming its chip feature, and
    // a clippy alias next to it
    for t in BUILD_TARGETS.iter().filter(|t| t.family == ChipFamily::H7) {
        let cmd = t.build_command();
        let a = cmd
            .strip_prefix("cargo build-")
            .unwrap_or_else(|| panic!("{}: {cmd}", t.chip));
        for kind in ["build", "clippy"] {
            let body = alias(&format!("{kind}-{a}"));
            assert!(body.contains("--release"), "{cmd}: {body}");
            assert!(body.contains(ChipFamily::H7.target()), "{cmd}: {body}");
            assert!(
                body.contains(&format!("--features {}", t.feature)),
                "{}: {body}",
                t.chip
            );
        }
    }
    assert_eq!(
        build_target("STM32H750VB").map(BuildTarget::build_command),
        Some("cargo build-h750")
    );
    assert_eq!(
        build_target("STM32H723ZE").map(BuildTarget::build_command),
        Some("cargo build-h7")
    );
    assert!(alias("build-small").contains("--profile release-small"));
    // every chip feature of the table is a `[features]` key of its crate
    for t in BUILD_TARGETS {
        let manifest = std::fs::read_to_string(fw.join(t.crate_name()).join("Cargo.toml")).unwrap();
        let features = manifest.split("[features]").nth(1).unwrap();
        assert!(
            features
                .lines()
                .any(|l| l.split('=').next().map(str::trim) == Some(t.feature)),
            "{}: feature `{}` missing in {}/Cargo.toml",
            t.chip,
            t.feature,
            t.crate_name()
        );
        // and the profile the rule names exists
        let p = t.profile.profile(1);
        if p != "release" {
            assert!(
                manifest.contains(&format!("[profile.{p}]")) || {
                    let ws = std::fs::read_to_string(fw.join("Cargo.toml")).unwrap();
                    ws.contains(&format!("[profile.{p}]"))
                },
                "profile {p}"
            );
        }
    }
    // the default feature of each crate is the table's first row of the crate
    for (krate, feat) in [
        ("kiseki-fw-stm32", "stm32g0b1re"),
        ("kiseki-fw-rp", "rp2040"),
    ] {
        let m = std::fs::read_to_string(fw.join(krate).join("Cargo.toml")).unwrap();
        assert!(m.contains(&format!("default = [\"{feat}\"]")), "{krate}");
        let row = BUILD_TARGETS
            .iter()
            .find(|t| t.crate_name() == krate)
            .unwrap();
        assert_eq!(row.feature, feat);
        assert_eq!(row.crate_default_feature(), feat);
    }
    // what the documented commands build for each part
    let bf = |c: &str| build_target(c).unwrap().build_feature();
    assert_eq!(bf("STM32G0B1RE"), "stm32g0b1re");
    assert_eq!(bf("STM32G0B1RC"), "stm32g0b1re");
    assert_eq!(
        bf("STM32G0B1CB"),
        "stm32g0b1re",
        "same die: the default build"
    );
    assert_eq!(bf("STM32H723ZE"), "stm32h723ze");
    assert_eq!(bf("STM32F103RE"), "stm32f103re");
    assert_eq!(bf("RP2040"), "rp2040");
}

// ------------------------------------------------------------------ build hash

/// The development path (variables) and the tool path (an options file)
/// give the same hash for the same options; the order and the file's
/// location do not matter.
#[test]
fn build_hash_is_the_same_for_variables_and_a_file() {
    let from_env = BuildOptions::from_env_with(
        &env_of(&[
            ("KISEKI_BOARD", "btt-skr-mini-e3-v3.0"),
            ("KISEKI_LINK", "usb"),
            ("KISEKI_DEVICE_ID", "abc"),
            ("KISEKI_I2C_BUS", "EXP1.4,EXP1.5"),
            ("KISEKI_STEP_OUTPUT", "timed"),
            ("KISEKI_NEOPIXEL", "off"),
        ]),
        &no_file,
    )
    .unwrap();
    let src = "neopixel \"off\"\nstep-output \"timed\"\ni2c-bus \"EXP1.4,EXP1.5\"\ndevice-id \"other\"\nlink \"usb\"\nboard \"x\"\n";
    let from_file = parse(src).unwrap();
    assert_eq!(from_env.shaping_text(), from_file.shaping_text());
    assert_eq!(from_env.build_hash(7), from_file.build_hash(7));
    // The base and the options both count.
    assert_ne!(from_env.build_hash(7), from_env.build_hash(8));
    let mut other = from_env.clone();
    other.set(OptionKey::StepOutput, "burst");
    assert_ne!(from_env.build_hash(7), other.build_hash(7));
    // No option is not the same as an option.
    assert_ne!(BuildOptions::empty().build_hash(7), from_env.build_hash(7));
    assert_ne!(BuildOptions::empty().build_hash(7), 7);
}

/// Empty values are unset; bench keys, `board`, `link` and `device-id` are
/// outside the hash.
#[test]
fn build_hash_leaves_out_bench_board_link_and_id() {
    let mut a = BuildOptions::empty();
    a.set(OptionKey::Watchdog, "off");
    let mut b = a.clone();
    for (k, v) in [
        (OptionKey::Board, "x"),
        (OptionKey::Link, "usb"),
        (OptionKey::DeviceId, "id1"),
        (OptionKey::DeviceIdSuffix, "chip"),
        (OptionKey::TestPwmOutputs, "PB1"),
        (OptionKey::BurstLimit, "12"),
        (OptionKey::StepMirror, "PB5"),
        (OptionKey::OptLevel, "3"),
        (OptionKey::SparePins, ""),
    ] {
        b.set(k, v);
    }
    assert_eq!(a.build_hash(1), b.build_hash(1));
    assert_eq!(a.shaping_text(), "watchdog \"off\"\n");
}

/// `device-id` with `device-id-suffix "chip"`: the prefix, checked so the
/// suffix fits; the suffix alone, another value or a long prefix fail.
#[test]
fn device_id_spec_checks_the_prefix_and_the_suffix() {
    let spec = |pairs: &[(OptionKey, &str)]| {
        let mut o = BuildOptions::empty();
        for (k, v) in pairs {
            o.set(*k, *v);
        }
        device_id_spec(&o)
    };
    use OptionKey::{DeviceId, DeviceIdSuffix};
    assert_eq!(spec(&[]), Ok(None));
    assert_eq!(
        spec(&[(DeviceId, "tool")]),
        Ok(Some(("tool".into(), false)))
    );
    assert_eq!(
        spec(&[(DeviceId, "trident-ebb36"), (DeviceIdSuffix, "chip")]),
        Ok(Some(("trident-ebb36".into(), true)))
    );
    assert_eq!(
        spec(&[(DeviceId, "abcdefghijklmno"), (DeviceIdSuffix, "chip")]),
        Ok(Some(("abcdefghijklmno".into(), true)))
    );
    // A 20-character id is fine without the suffix, too long with it.
    let long = "a".repeat(20);
    assert!(spec(&[(DeviceId, &long)]).is_ok());
    let e = spec(&[(DeviceId, "abcdefghijklmnop"), (DeviceIdSuffix, "chip")]).unwrap_err();
    assert!(e.contains("at most 15"), "{e}");
    let e = spec(&[(DeviceIdSuffix, "chip")]).unwrap_err();
    assert!(e.contains("needs KISEKI_DEVICE_ID"), "{e}");
    let e = spec(&[(DeviceId, "t"), (DeviceIdSuffix, "uid")]).unwrap_err();
    assert!(e.contains("only suffix is `chip`"), "{e}");
    let e = spec(&[(DeviceId, "T")]).unwrap_err();
    assert!(e.contains("KISEKI_DEVICE_ID=\"T\""), "{e}");
    // The options file takes it like any string option.
    let o = parse("device-id \"trident-ebb36\"\ndevice-id-suffix \"chip\"\n").unwrap();
    assert_eq!(o.get(DeviceIdSuffix), Some("chip"));
    assert_eq!(
        o.render(),
        "device-id \"trident-ebb36\"\ndevice-id-suffix \"chip\"\n"
    );
}

fn text_of(pairs: &[(OptionKey, &str)]) -> String {
    let mut o = BuildOptions::empty();
    for (k, v) in pairs {
        o.set(*k, *v);
    }
    o.shaping_text()
}

/// Spelling does not change the hash (finding 4): whitespace, list
/// separators, numbers, the bootloader offset.
#[test]
fn shaping_text_canonicalises_spelling() {
    use OptionKey::*;
    assert_eq!(
        text_of(&[(I2cBus, "EXP1.4, EXP1.5")]),
        text_of(&[(I2cBus, "EXP1.4,EXP1.5")])
    );
    assert_eq!(
        text_of(&[(I2cBus, " EXP1.4 ,EXP1.5 ,")]),
        "i2c-bus \"EXP1.4,EXP1.5\"\n"
    );
    assert_eq!(
        text_of(&[(Bootloader, "katapult@8192")]),
        "bootloader \"katapult@0x2000\"\n"
    );
    assert_eq!(
        text_of(&[(Bootloader, "katapult@0x2000")]),
        text_of(&[(Bootloader, "katapult@8192")])
    );
    assert_eq!(text_of(&[(Bootloader, "none")]), "bootloader \"none\"\n");
    assert_eq!(text_of(&[(FlashKib, "0256")]), "flash-kib \"256\"\n");
    assert_eq!(
        text_of(&[(SparePins, "PA1 , PA2"), (UnusedMotors, "MOTOR7,  MOTOR6")]),
        "spare-pins \"PA1,PA2\"\nunused-motors \"MOTOR7,MOTOR6\"\n"
    );
    // Order of a pin list is meaningful and kept.
    assert_ne!(
        text_of(&[(SparePins, "PA1,PA2")]),
        text_of(&[(SparePins, "PA2,PA1")])
    );
}

/// An option stated at its context-free default is the same as one left
/// out; the board-dependent ones are not folded (finding 4, ruling D).
#[test]
fn shaping_text_equates_context_free_defaults_with_unset() {
    use OptionKey::*;
    for (k, v) in [
        (StepOutput, "burst"),
        (HardwarePwm, "on"),
        (CanBitrate, "1000000"),
        (CanBitrate, "01000000"),
        (HeatWithoutWatchdog, "0"),
        (I2cBus, "off"),
        (SpiBus, "off"),
    ] {
        assert_eq!(text_of(&[(k, v)]), "", "{k:?} {v}");
        assert_eq!(
            BuildOptions::empty().build_hash(5),
            {
                let mut o = BuildOptions::empty();
                o.set(k, v);
                o
            }
            .build_hash(5)
        );
    }
    // Non-defaults stay.
    for (k, v) in [
        (StepOutput, "timed"),
        (HardwarePwm, "off"),
        (CanBitrate, "500000"),
        (HeatWithoutWatchdog, "1"),
    ] {
        assert_ne!(text_of(&[(k, v)]), "", "{k:?} {v}");
    }
    // Board-dependent: `off` is not unset. The watchdog is on by default in
    // every image (user decision 2026-12-03): `on` is unset, `off` is kept.
    assert_eq!(text_of(&[(Neopixel, "off")]), "neopixel \"off\"\n");
    assert_eq!(text_of(&[(Neopixel, "board")]), "neopixel \"board\"\n");
    assert_eq!(text_of(&[(Watchdog, "on")]), "");
    assert_eq!(text_of(&[(Watchdog, " on ")]), "");
    assert_eq!(text_of(&[(Watchdog, "off")]), "watchdog \"off\"\n");
}

/// The variables and an options file with differently spelled equal values
/// agree on the hash (the one canonicaliser behind both paths).
#[test]
fn spelling_agrees_between_variables_and_file() {
    let env = BuildOptions::from_env_with(
        &env_of(&[
            ("KISEKI_I2C_BUS", "EXP1.8, EXP1.6"),
            ("KISEKI_BOOTLOADER", "katapult@8192"),
            ("KISEKI_STEP_OUTPUT", "burst"),
        ]),
        &no_file,
    )
    .unwrap();
    let file = parse("i2c-bus \"EXP1.8,EXP1.6\"\nbootloader \"katapult@0x2000\"\n").unwrap();
    assert_eq!(env.build_hash(3), file.build_hash(3));
}

/// Cargo features beyond the chip's enter the hash (finding 2); a plain
/// build's hash is unchanged.
#[test]
fn extra_cargo_features_enter_the_hash() {
    let vars = |names: &[&str]| {
        names
            .iter()
            .map(|n| (format!("CARGO_FEATURE_{n}"), "1".to_string()))
            .collect::<Vec<_>>()
            .into_iter()
    };
    let chips = ["stm32g0b1re", "stm32h723ze"];
    assert!(extra_features(vars(&["DEFAULT", "STM32G0B1RE"]), &chips).is_empty());
    assert_eq!(
        extra_features(vars(&["WATCHDOG_TEST", "BENCH_STREAM", "DEFAULT"]), &chips),
        ["bench-stream", "watchdog-test"]
    );
    let o = BuildOptions::empty();
    let plain = o.build_hash(9);
    assert_eq!(plain, o.build_hash_with_features(9, &[]));
    let wd = o.build_hash_with_features(9, &["watchdog-test".to_string()]);
    assert_ne!(plain, wd);
    let two = ["bench-stream".to_string(), "panic-test".to_string()];
    let rev = ["panic-test".to_string(), "bench-stream".to_string()];
    assert_eq!(
        o.build_hash_with_features(9, &two),
        o.build_hash_with_features(9, &rev)
    );
    assert_ne!(o.build_hash_with_features(9, &two), wd);
}

/// The eddy probe bus's clock and pull-ups left the build options (user
/// decision 2026-12-02, ksk-i5di): named in a file or set as a variable,
/// they are refused with what replaced them, never ignored.
#[test]
fn removed_eddy_probe_bus_options_are_refused() {
    for name in ["eddy-probe-khz \"100\"", "eddy-probe-pullups \"internal\""] {
        let e = parse(&format!("board \"x\"\n{name}\n"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("was removed") && e.contains("i2c-bus"), "{e}");
    }
    for var in ["KISEKI_EDDY_PROBE_KHZ", "KISEKI_EDDY_PROBE_PULLUPS"] {
        let e = BuildOptions::from_env_with(&env_of(&[(var, "100")]), &no_file)
            .unwrap_err()
            .to_string();
        assert!(e.contains(var) && e.contains("run time"), "{e}");
    }
    // Set but empty is unset.
    assert!(
        BuildOptions::from_env_with(&env_of(&[("KISEKI_EDDY_PROBE_KHZ", "")]), &no_file).is_ok()
    );
}

/// `eddy-probe` was replaced by the declared I2C bus (user decision
/// 2026-12-08): refused with the replacement, in a file and as a variable.
#[test]
fn removed_probe_option_is_refused_with_the_bus_option() {
    let e = parse("board \"x\"\neddy-probe \"EXP1.4,EXP1.5\"\n")
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("was removed") && e.contains("KISEKI_I2C_BUS"),
        "{e}"
    );
    let e = BuildOptions::from_env_with(&env_of(&[("KISEKI_EDDY_PROBE", "x")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("KISEKI_EDDY_PROBE") && e.contains("KISEKI_I2C_BUS"),
        "{e}"
    );
}

/// `fan-pwm` and `test-fans` were renamed `hardware-pwm` and
/// `test-pwm-outputs` (user decision 2026-12-04, no alias): the old names
/// are refused with the new one, in a file and as a variable.
#[test]
fn renamed_pwm_options_are_refused_with_the_new_name() {
    for (name, new) in [
        ("fan-pwm \"software\"", "`hardware-pwm`"),
        ("test-fans \"PB9\"", "`test-pwm-outputs`"),
    ] {
        let e = parse(&format!("board \"x\"\n{name}\n"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("was removed") && e.contains(new), "{e}");
    }
    for (var, new) in [
        ("KISEKI_FAN_PWM", "KISEKI_HARDWARE_PWM"),
        ("KISEKI_TEST_FANS", "KISEKI_TEST_PWM_OUTPUTS"),
    ] {
        let e = BuildOptions::from_env_with(&env_of(&[(var, "x")]), &no_file)
            .unwrap_err()
            .to_string();
        assert!(e.contains(var) && e.contains(new), "{e}");
    }
    assert_eq!(OptionKey::HardwarePwm.env_name(), "KISEKI_HARDWARE_PWM");
    assert_eq!(OptionKey::HardwarePwm.file_name(), "hardware-pwm");
    assert_eq!(
        OptionKey::TestPwmOutputs.env_name(),
        "KISEKI_TEST_PWM_OUTPUTS"
    );
    assert_eq!(OptionKey::TestPwmOutputs.file_name(), "test-pwm-outputs");
}

// ------------------------------------------------------------------ log

/// Logging off by default at 128 KiB flash or less, on above (user
/// decision 2026-12-05); `log` overrides; a bad value is an error.
#[test]
fn log_default_follows_the_flash_size_and_the_option_overrides_it() {
    use crate::build_options::{SMALL_FLASH_KIB, defmt_log, log_default};
    assert!(!log_default(SMALL_FLASH_KIB));
    assert!(!log_default(64));
    assert!(log_default(SMALL_FLASH_KIB + 1));
    assert!(log_default(512));
    let mut o = BuildOptions::empty();
    assert_eq!(o.log_on(128), Ok(false));
    assert_eq!(o.log_on(512), Ok(true));
    o.set(OptionKey::Log, "on");
    assert_eq!(o.log_on(128), Ok(true));
    o.set(OptionKey::Log, "off");
    assert_eq!(o.log_on(512), Ok(false));
    o.set(OptionKey::Log, "info");
    assert!(o.log_on(512).unwrap_err().contains("expected on or off"));
    assert_eq!((defmt_log(true), defmt_log(false)), ("info", "off"));
    // in the build hash, not folded (the default depends on the board)
    assert!(OptionKey::Log.in_build_hash());
    let mut on = BuildOptions::empty();
    on.set(OptionKey::Log, "on");
    let mut off = BuildOptions::empty();
    off.set(OptionKey::Log, "off");
    assert_ne!(on.build_hash(7), off.build_hash(7));
    assert_ne!(BuildOptions::empty().build_hash(7), off.build_hash(7));
}

/// Review finding 1 (ksk-b7tb fix round): a hand build leaves `log` unset;
/// the build scripts hash the options with the resolved value, so two
/// images that differ only in logging (by the default, here through the
/// window size) never report the same hash, and a hand build hashes like
/// a build that states the same value.
#[test]
fn the_resolved_log_enters_the_build_hash() {
    let hand = BuildOptions::empty();
    let small = hand.with_resolved_log(120).unwrap();
    let large = hand.with_resolved_log(384).unwrap();
    assert_eq!(small.get(OptionKey::Log), Some("off"));
    assert_eq!(large.get(OptionKey::Log), Some("on"));
    assert_ne!(small.build_hash(7), large.build_hash(7));
    let mut stated = BuildOptions::empty();
    stated.set(OptionKey::Log, "on");
    assert_eq!(large.build_hash(7), stated.build_hash(7));
    // A stated value is kept, whatever the window.
    assert_eq!(
        stated.with_resolved_log(120).unwrap().get(OptionKey::Log),
        Some("on")
    );
    let mut bad = BuildOptions::empty();
    bad.set(OptionKey::Log, "info");
    assert!(bad.with_resolved_log(384).is_err());
}

/// The build scripts' DEFMT_LOG check: off needs `off`, on any level but
/// `off`; the error names the command that fits.
#[test]
fn check_log_wants_defmt_log_to_fit_and_names_the_command() {
    let o = BuildOptions::empty();
    let cmd = "cargo build-small";
    assert_eq!(o.check_log("b", 128, cmd, Some("off")), Ok(false));
    assert_eq!(o.check_log("b", 512, cmd, Some("info")), Ok(true));
    assert_eq!(o.check_log("b", 512, cmd, Some("debug")), Ok(true));
    let e = o.check_log("b", 128, cmd, Some("info")).unwrap_err();
    assert!(
        e.contains("logging is off")
            && e.contains("default for a 128 KiB writable window")
            && e.contains("DEFMT_LOG=off KISEKI_BOARD=b cargo build-small"),
        "{e}"
    );
    assert!(o.check_log("b", 512, cmd, Some("off")).is_err());
    assert!(o.check_log("b", 512, cmd, None).is_err());
    let mut on = BuildOptions::empty();
    on.set(OptionKey::Log, "on");
    let e = on.check_log("b", 128, cmd, Some("off")).unwrap_err();
    assert!(
        e.contains("KISEKI_LOG=on") && e.contains("DEFMT_LOG=info KISEKI_BOARD=b KISEKI_LOG=on"),
        "{e}"
    );
}

/// The bench terms of `image_build_hash` (moved from `kiseki-fw-support`
/// with their values kept: an existing bench image keeps its hash). Each
/// differs from the base, from the other options and with the value; the
/// spec is trimmed; no bench option is exactly the shaping hash.
#[test]
fn bench_options_that_change_the_image_add_their_terms() {
    let base = 0x1234_5678_9abc_def0;
    assert_eq!(
        test_pwm_outputs_hash(base, " PB9:TIM17_CH1,PB8 "),
        0x86bc_063f_b301_f355
    );
    assert_eq!(
        test_neopixel_hash(base, "PB9:TIM17_CH1"),
        0x3ea4_069c_84c2_b60f
    );
    assert_eq!(burst_limit_hash(base, 25), 0x9156_1324_f19a_3741);
    let h: Vec<u64> = (1..=25).map(|n| burst_limit_hash(base, n)).collect();
    for (i, a) in h.iter().enumerate() {
        assert_ne!(*a, base);
        assert!(h.iter().skip(i + 1).all(|b| b != a));
    }
    assert_ne!(
        test_pwm_outputs_hash(base, "PB9:TIM17_CH1"),
        test_neopixel_hash(base, "PB9:TIM17_CH1")
    );
    let plain = BuildOptions::empty();
    assert_eq!(plain.image_build_hash(9, &[]), plain.build_hash(9));
    let mut seen = vec![plain.build_hash(9)];
    for k in IMAGE_BENCH_OPTIONS {
        for v in ["PB5", "PB6"] {
            let v = if *k == OptionKey::BurstLimit {
                if v == "PB5" { "5" } else { "6" }
            } else {
                v
            };
            let mut o = BuildOptions::empty();
            o.set(*k, v);
            let h = o.image_build_hash(9, &[]);
            assert!(!seen.contains(&h), "{k:?}={v}");
            seen.push(h);
            o.set(*k, format!(" {v} "));
            if *k != OptionKey::BurstLimit {
                assert_eq!(o.image_build_hash(9, &[]), h, "{k:?} trimmed");
            }
        }
    }
    for k in [
        OptionKey::AllowPlaceholder,
        OptionKey::OptLevel,
        OptionKey::SizeBudgetPct,
    ] {
        let mut o = BuildOptions::empty();
        o.set(k, "1");
        assert_eq!(o.image_build_hash(9, &[]), plain.build_hash(9), "{k:?}");
    }
}

// ------------------------------------------------------------------ socket-modules

/// `socket-modules` entries: parse, canonical print (no `@0`), round trip.
#[test]
fn socket_modules_parse_and_render() {
    let m = parse_socket_modules(" M1=tmc2209 , M3 = tmc5160,M5=tmc2209@1,M6=tmc2209@0 ").unwrap();
    assert_eq!(
        m,
        vec![
            SocketModule {
                motor: "M1".into(),
                kind: SocketModuleKind::Tmc2209,
                address: 0
            },
            SocketModule {
                motor: "M3".into(),
                kind: SocketModuleKind::Tmc5160,
                address: 0
            },
            SocketModule {
                motor: "M5".into(),
                kind: SocketModuleKind::Tmc2209,
                address: 1
            },
            SocketModule {
                motor: "M6".into(),
                kind: SocketModuleKind::Tmc2209,
                address: 0
            },
        ]
    );
    let text = render_socket_modules(&m);
    assert_eq!(text, "M1=tmc2209,M3=tmc5160,M5=tmc2209@1,M6=tmc2209");
    assert_eq!(parse_socket_modules(&text).unwrap(), m);
    assert_eq!(parse_socket_modules("").unwrap(), vec![]);
    assert_eq!(parse_socket_modules(" , ").unwrap(), vec![]);
}

#[test]
fn socket_modules_bad_values() {
    for (v, want) in [
        ("M1", "expected `<motor>=<kind>"),
        ("=tmc2209", "no motor"),
        ("M1=tmc2208", "unknown module `tmc2208`"),
        ("M1=plain", "`plain` module"),
        ("M1=tmc2209@4", "expected 0 to 3"),
        ("M1=tmc2209@x", "expected 0 to 3"),
        ("M1=tmc5160@1", "no address"),
        ("M1=tmc2209,M1=tmc5160", "listed twice"),
    ] {
        let e = parse_socket_modules(v).unwrap_err();
        assert!(e.contains(want), "{v}: {e}");
    }
}

/// The option enters the build hash; its spelling (spaces) does not.
#[test]
fn socket_modules_in_build_hash() {
    use OptionKey::*;
    assert!(SocketModules.in_build_hash());
    assert_eq!(SocketModules.env_name(), "KISEKI_SOCKET_MODULES");
    assert_eq!(SocketModules.file_name(), "socket-modules");
    assert_eq!(
        text_of(&[(SocketModules, " M1=tmc2209 , M3=tmc5160 ")]),
        "socket-modules \"M1=tmc2209,M3=tmc5160\"\n"
    );
    let hash = |v: &str| {
        let mut o = BuildOptions::empty();
        o.set(SocketModules, v);
        o.build_hash(7)
    };
    assert_ne!(hash("M1=tmc2209"), BuildOptions::empty().build_hash(7));
    assert_ne!(hash("M1=tmc2209"), hash("M1=tmc2209@1"));
    assert_eq!(hash("M1=tmc2209 ,"), hash("M1=tmc2209"));
    assert_eq!(hash(""), BuildOptions::empty().build_hash(7));
    // Spellings that parse to the same modules: one hash (review of
    // ksk-2056, finding 2); a value that does not parse keeps its list form.
    for (a, b) in [
        ("M1=tmc2209", "M1=tmc2209@0"),
        ("M1=tmc2209", "M1 = tmc2209"),
        ("M1=tmc2209,M5=tmc2209@1", "M1=tmc2209, M5=tmc2209 @ 1"),
        ("M1=tmc2209,M5=tmc2209@1", "M1=tmc2209@0,M5 = tmc2209@1"),
    ] {
        assert_eq!(hash(a), hash(b), "{a} / {b}");
    }
    assert_eq!(
        canonical_value(SocketModules, "M1=tmc2209 @ 0, M5=tmc5160").as_deref(),
        Some("M1=tmc2209,M5=tmc5160")
    );
    assert_eq!(
        canonical_value(SocketModules, " M1=nope , M2 ").as_deref(),
        Some("M1=nope,M2")
    );
    assert_eq!(canonical_value(SocketModules, " , "), None);
    // Read from the options file and from the variable alike.
    let f = parse("socket-modules \"M1=tmc2209\"\n").unwrap();
    assert_eq!(f.get(SocketModules), Some("M1=tmc2209"));
    let e = BuildOptions::from_env_with(
        &env_of(&[("KISEKI_SOCKET_MODULES", "M1=tmc2209")]),
        &no_file,
    )
    .unwrap();
    assert_eq!(e.build_hash(7), f.build_hash(7));
}
