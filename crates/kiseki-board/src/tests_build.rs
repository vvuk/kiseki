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
    let f1 = can_bridge_refusal("STM32F103CB").unwrap();
    assert!(f1.contains("packet SRAM") && f1.contains("RM0008"), "{f1}");
}

/// ksk-pirk: USB and CAN together are refused on the F103 only, naming the
/// shared packet SRAM; one link alone is fine everywhere.
#[test]
fn usb_and_can_together_are_refused_on_the_f103() {
    for chip in ["STM32F103CB", "stm32f103c8"] {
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
    assert_eq!(ChipFamily::of_chip("STM32F103CB"), Some(ChipFamily::F1));
    assert_eq!(ChipFamily::of_chip("STM32F105RC"), None);
    for t in BUILD_TARGETS {
        assert_eq!(ChipFamily::of_chip(t.chip), Some(t.family), "{}", t.chip);
        assert_eq!(t.feature, t.chip.to_ascii_lowercase());
    }
    assert_eq!(ChipFamily::F1.target(), "thumbv7m-none-eabi");
    assert_eq!(ChipFamily::F1.uid_address(), Some(0x1FFF_F7E8));
    // The Sovol Zero toolhead, an F103xB (128 KiB): the size profile; a
    // board file that says more flash would take the standing `release`.
    assert!(build_target("STM32F103C8").is_none());
    assert!(build_target("STM32F103RE").is_none());
    let f1 = build_target("STM32F103CB").unwrap();
    assert_eq!(f1.profile.profile(128), "release-small");
    assert_eq!(f1.profile.profile(512), "release");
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
            "stm32f103cb"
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
fn keys_are_the_31_variables() {
    assert_eq!(OptionKey::ALL.len(), 31);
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
fn every_option_variable_is_refused_with_its_config_spelling() {
    let read = |_: &Path| Ok("link \"usb\"\n".to_string());
    for k in OptionKey::ALL {
        // refused whether or not an options file is named, checked first
        for file in [None, Some("/o/x.kdl")] {
            let mut vars = vec![(k.env_name(), "v")];
            if let Some(f) = file {
                vars.push((BUILD_OPTIONS_VAR, f));
            }
            let e = BuildOptions::from_env_with(&env_of(&vars), &read)
                .unwrap_err()
                .to_string();
            assert!(
                e.contains(&format!("{} is no longer read", k.env_name())),
                "{k:?}: {e}"
            );
            assert!(e.contains("cargo build-fw"), "{k:?}: {e}");
            assert!(e.contains(&k.config_spelling()), "{k:?}: {e}");
        }
        // empty counts as unset
        assert!(
            BuildOptions::from_env_with(
                &env_of(&[(k.env_name(), ""), (BUILD_OPTIONS_VAR, "/o/x.kdl")]),
                &read
            )
            .is_ok(),
            "{k:?}"
        );
    }
    // every refusal at once
    let e = BuildOptions::from_env_with(
        &env_of(&[("KISEKI_LINK", "usb"), ("KISEKI_WATCHDOG", "off")]),
        &no_file,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("KISEKI_LINK is no longer read"), "{e}");
    assert!(e.contains("KISEKI_WATCHDOG is no longer read"), "{e}");
    assert!(e.contains("firmware { watchdog #false }"), "{e}");
    // other KISEKI_ variables are not build options
    assert!(
        BuildOptions::from_env_with(
            &env_of(&[("KISEKI_VCAN", "vcan0"), (BUILD_OPTIONS_VAR, "/o/x.kdl")]),
            &read
        )
        .is_ok()
    );
}

#[test]
fn config_spellings_name_the_node_or_the_bench_setting() {
    for k in OptionKey::ALL {
        let t = k.config_spelling();
        if k.is_bench() {
            assert!(
                t.contains(&format!("--set {}=", k.file_name())),
                "{k:?}: {t}"
            );
            assert!(t.contains("test-build"), "{k:?}: {t}");
        } else {
            assert!(!t.contains("KISEKI_"), "{k:?}: {t}");
            assert!(
                !t.contains("the printer config derives"),
                "{k:?} has no own text: {t}"
            );
        }
    }
    assert_eq!(
        OptionKey::StepOutput.config_spelling(),
        r#"--config-node 'firmware { step-output "precise-interrupt" }'"#
    );
    assert_eq!(
        OptionKey::HardwarePwm.config_spelling(),
        r#"--config-node 'firmware { hardware-pwm #false }'"#
    );
    // the removed options keep their own text
    assert!(
        refuse_var("KISEKI_EDDY_PROBE")
            .unwrap()
            .to_string()
            .contains("was removed")
    );
    assert!(refuse_var("KISEKI_VCAN").is_none());
    assert_eq!(refused_vars().count(), OptionKey::ALL.len() + REMOVED.len());
    // Review finding 6: no refusal sends the user to a variable that is
    // itself refused (KISEKI_EDDY_PROBE named KISEKI_I2C_BUS).
    for v in refused_vars() {
        let text = refuse_var(v).unwrap().to_string();
        for other in refused_vars().filter(|o| *o != v) {
            assert!(
                !text.contains(&format!("{other} "))
                    && !text.contains(&format!("{other})"))
                    && !text.contains(&format!("{other},")),
                "{v}'s refusal names the refused {other}: {text}"
            );
        }
    }
    let e = refuse_var("KISEKI_EDDY_PROBE").unwrap().to_string();
    assert!(e.contains("--config-node 'i2c-bus"), "{e}");
}

#[test]
fn no_options_file_is_an_error_naming_the_tool() {
    for vars in [&[][..], &[(BUILD_OPTIONS_VAR, "")][..]] {
        let e = BuildOptions::from_env_with(&env_of(vars), &no_file)
            .unwrap_err()
            .to_string();
        assert!(e.contains("no build options"), "{e}");
        assert!(e.contains("`cargo build-fw`"), "{e}");
        assert!(
            e.contains("a bare `cargo build` in fw/ builds nothing"),
            "{e}"
        );
    }
}

#[test]
fn empty_value_is_unset_but_board_keeps_its_raw_value() {
    let o = parse("link \"\"\nboard \"\"\n").unwrap();
    assert_eq!(o.get(OptionKey::Link), None);
    assert_eq!(o.get(OptionKey::Board), None);
    assert_eq!(o.raw(OptionKey::Board), Some(""));
}

#[test]
fn bench_options_do_not_count_as_firmware_options() {
    let mut o = BuildOptions::empty();
    o.set(OptionKey::TestPwmOutputs, "PA1");
    assert!(!o.has_firmware_options());
    o.set(OptionKey::Link, "usb");
    assert!(o.has_firmware_options());
    assert_eq!(o.source(), &OptionsSource::Memory);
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
    assert_eq!(o.source(), &OptionsSource::File("/o/x.kdl".into()));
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
        37,
        "31 options + 5 removed + KISEKI_BUILD_OPTIONS"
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
fn table_agrees_with_the_fw_config_and_features() {
    let fw = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fw");
    let cfg = std::fs::read_to_string(fw.join(".cargo/config.toml")).unwrap();
    // the default target of the fw workspace is the G0's (rust-analyzer,
    // the step-time bench); images get `--target` from `cargo build-fw`
    assert!(
        cfg.contains(&format!("target = \"{}\"", ChipFamily::G0.target())),
        "fw/.cargo/config.toml build.target"
    );
    // no per-chip aliases and no runners: every image goes through
    // `cargo build-fw` (user decision 2026-12-08)
    assert!(
        !cfg.contains("[alias]"),
        "fw/.cargo/config.toml has aliases"
    );
    assert!(
        !cfg.lines().any(|l| l.trim_start().starts_with("runner")),
        "fw/.cargo/config.toml has a runner"
    );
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
    // no crate has default features (a bare build names no chip); the
    // base feature of each crate is the table's first row of the crate
    for (krate, feat) in [
        ("kiseki-fw-stm32", "stm32g0b1re"),
        ("kiseki-fw-rp", "rp2040"),
    ] {
        let m = std::fs::read_to_string(fw.join(krate).join("Cargo.toml")).unwrap();
        assert!(
            !m.lines().any(|l| l.trim_start().starts_with("default =")),
            "{krate}: default features"
        );
        let row = BUILD_TARGETS
            .iter()
            .find(|t| t.crate_name() == krate)
            .unwrap();
        assert_eq!(row.feature, feat);
        assert_eq!(row.crate_base_feature(), feat);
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
    assert_eq!(bf("STM32F103CB"), "stm32f103cb");
    assert_eq!(bf("RP2040"), "rp2040");
}

// ------------------------------------------------------------------ build hash

/// Options set in memory (a tool resolving them) and an options file give
/// the same hash for the same options; the order and the file's location
/// do not matter.
#[test]
fn build_hash_is_the_same_in_memory_and_from_a_file() {
    let mut from_env = BuildOptions::empty();
    for (k, v) in [
        (OptionKey::Board, "btt-skr-mini-e3-v3.0"),
        (OptionKey::Link, "usb"),
        (OptionKey::DeviceId, "abc"),
        (OptionKey::I2cBus, "EXP1.4,EXP1.5"),
        (OptionKey::StepOutput, "precise-interrupt"),
        (OptionKey::Neopixel, "off"),
    ] {
        from_env.set(k, v);
    }
    let src = "neopixel \"off\"\nstep-output \"precise-interrupt\"\ni2c-bus \"EXP1.4,EXP1.5\"\ndevice-id \"other\"\nlink \"usb\"\nboard \"x\"\n";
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
    assert!(e.contains("needs device-id"), "{e}");
    let e = spec(&[(DeviceId, "t"), (DeviceIdSuffix, "uid")]).unwrap_err();
    assert!(e.contains("only suffix is `chip`"), "{e}");
    let e = spec(&[(DeviceId, "T")]).unwrap_err();
    assert!(e.contains("device-id \"T\""), "{e}");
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
        (StepOutput, "precise-interrupt"),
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

/// Differently spelled equal values agree on the hash (the one
/// canonicaliser behind every path).
#[test]
fn spelling_agrees_between_memory_and_file() {
    let mut env = BuildOptions::empty();
    env.set(OptionKey::I2cBus, "EXP1.8, EXP1.6");
    env.set(OptionKey::Bootloader, "katapult@8192");
    env.set(OptionKey::StepOutput, "burst");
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
    // Set but empty is unset (then only the missing file is an error).
    let e = BuildOptions::from_env_with(&env_of(&[("KISEKI_EDDY_PROBE_KHZ", "")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no build options"), "{e}");
}

/// `eddy-probe` was replaced by the declared I2C bus (user decision
/// 2026-12-08): refused with the replacement, in a file and as a variable.
#[test]
fn removed_probe_option_is_refused_with_the_bus_option() {
    let e = parse("board \"x\"\neddy-probe \"EXP1.4,EXP1.5\"\n")
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("was removed") && e.contains("`i2c-bus` node") && !e.contains("KISEKI_I2C_BUS"),
        "{e}"
    );
    let e = BuildOptions::from_env_with(&env_of(&[("KISEKI_EDDY_PROBE", "x")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("KISEKI_EDDY_PROBE")
            && e.contains("--config-node 'i2c-bus")
            && !e.contains("KISEKI_I2C_BUS"),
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
        ("KISEKI_FAN_PWM", "firmware { hardware-pwm #false }"),
        ("KISEKI_TEST_FANS", "--set test-pwm-outputs="),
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
/// `off`; the error names the value that fits and `cargo build-fw`.
#[test]
fn check_log_wants_defmt_log_to_fit_and_names_the_tool() {
    let o = BuildOptions::empty();
    assert_eq!(o.check_log("b", 128, Some("off")), Ok(false));
    assert_eq!(o.check_log("b", 512, Some("info")), Ok(true));
    assert_eq!(o.check_log("b", 512, Some("debug")), Ok(true));
    let e = o.check_log("b", 128, Some("info")).unwrap_err();
    assert!(
        e.contains("logging is off")
            && e.contains("default for a 128 KiB writable window")
            && e.contains("must be `off`")
            && e.contains("cargo build-fw"),
        "{e}"
    );
    assert!(o.check_log("b", 512, Some("off")).is_err());
    assert!(o.check_log("b", 512, None).is_err());
    let mut on = BuildOptions::empty();
    on.set(OptionKey::Log, "on");
    let e = on.check_log("b", 128, Some("off")).unwrap_err();
    assert!(
        e.contains("log \"on\"") && e.contains("must be `info`"),
        "{e}"
    );
    assert!(!e.contains("KISEKI_"), "{e}");
}

/// The bench terms of `image_build_hash` (pinned; K-622 moved them into
/// the lower half, the config hash: the must-match word stays). Each
/// differs from the base, from the other options and with the value; the
/// spec is trimmed; no bench option is exactly the shaping hash.
#[test]
fn bench_options_that_change_the_image_add_their_terms() {
    let base = 0x1234_5678_9abc_def0;
    assert_eq!(
        test_pwm_outputs_hash(base, " PB9:TIM17_CH1,PB8 "),
        0x1234_5678_35bd_f56a
    );
    assert_eq!(
        test_neopixel_hash(base, "PB9:TIM17_CH1"),
        0x1234_5678_ba66_b093
    );
    assert_eq!(burst_limit_hash(base, 25), 0x1234_5678_60cc_2465);
    let h: Vec<u64> = (1..=25).map(|n| burst_limit_hash(base, n)).collect();
    for (i, a) in h.iter().enumerate() {
        assert_ne!(*a, base);
        assert_eq!(a >> 32, base >> 32, "the word is kept");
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
    // Read from the options file and set in memory alike.
    let f = parse("socket-modules \"M1=tmc2209\"\n").unwrap();
    assert_eq!(f.get(SocketModules), Some("M1=tmc2209"));
    let mut e = BuildOptions::empty();
    e.set(SocketModules, "M1=tmc2209");
    assert_eq!(e.build_hash(7), f.build_hash(7));
}

// ------------------------------------------------------------------ comm-pin-idle

/// `comm-pin-idle` entries: parse, canonical print (`pull-up` dropped),
/// bad values.
#[test]
fn comm_pin_idle_parse_and_render() {
    let m =
        parse_comm_pin_idle(" M2=low , M3 = float,M4=pull-up,M5=untouched,M6=high,M7=pull-down ")
            .unwrap();
    assert_eq!(m.len(), 6);
    assert_eq!(m[1], ("M3".to_string(), CommPinIdle::Float));
    assert_eq!(
        render_comm_pin_idle(&m),
        "M2=low,M3=float,M5=untouched,M6=high,M7=pull-down"
    );
    assert_eq!(parse_comm_pin_idle("").unwrap(), vec![]);
    assert_eq!(
        render_comm_pin_idle(&parse_comm_pin_idle("M1=pull-up").unwrap()),
        ""
    );
    for s in CommPinIdle::ALL {
        assert_eq!(CommPinIdle::parse(s.name()), Ok(s));
    }
    for (v, want) in [
        ("M1", "expected `<motor>=<state>`"),
        ("=low", "no motor"),
        ("M1=up", "unknown idle state `up`"),
        ("M1=low,M1=high", "listed twice"),
    ] {
        let e = parse_comm_pin_idle(v).unwrap_err();
        assert!(e.contains(want), "{v}: {e}");
    }
}

/// The option enters the build hash; its spelling and the default state
/// do not.
#[test]
fn comm_pin_idle_in_build_hash() {
    use OptionKey::*;
    assert!(CommPinIdle.in_build_hash());
    assert_eq!(CommPinIdle.env_name(), "KISEKI_COMM_PIN_IDLE");
    assert_eq!(CommPinIdle.file_name(), "comm-pin-idle");
    let hash = |v: &str| {
        let mut o = BuildOptions::empty();
        o.set(CommPinIdle, v);
        o.build_hash(7)
    };
    let none = BuildOptions::empty().build_hash(7);
    assert_ne!(hash("M2=low"), none);
    assert_ne!(hash("M2=low"), hash("M2=high"));
    // the default is the same as no entry
    assert_eq!(hash("M2=pull-up"), none);
    assert_eq!(hash(""), none);
    assert_eq!(hash("M2=low, M3=pull-up"), hash("M2 = low"));
    assert_eq!(
        canonical_value(CommPinIdle, "M2=pull-up, M3=float").as_deref(),
        Some("M3=float")
    );
    // a value that does not parse keeps its list form (the build refuses it)
    assert_eq!(
        canonical_value(CommPinIdle, " M1=up , M2 ").as_deref(),
        Some("M1=up,M2")
    );
}
