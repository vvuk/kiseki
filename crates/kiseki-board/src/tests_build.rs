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
    let rp = row("RP2040");
    assert_eq!(rp.crate_name(), "kiseki-fw-rp");
    assert_eq!(rp.target(), "thumbv6m-none-eabi");
    assert_eq!(rp.feature, "rp2040");
    assert!(build_target("stm32g0b1re").is_some(), "case is ignored");
    assert!(build_target("STM32F407").is_none());
}

#[test]
fn family_is_by_prefix_and_agrees_with_the_rows() {
    assert_eq!(ChipFamily::of_chip("stm32g0b1ke"), Some(ChipFamily::G0));
    assert_eq!(ChipFamily::of_chip("STM32H723VG"), Some(ChipFamily::H7));
    assert_eq!(ChipFamily::of_chip("RP2040"), Some(ChipFamily::Rp2040));
    assert_eq!(ChipFamily::of_chip("RP2350"), None);
    assert_eq!(ChipFamily::of_chip("STM32F4"), None);
    for t in BUILD_TARGETS {
        assert_eq!(ChipFamily::of_chip(t.chip), Some(t.family), "{}", t.chip);
        assert_eq!(t.feature, t.chip.to_ascii_lowercase());
    }
    assert_eq!(ChipFamily::G0.build_command(), "cargo build --release");
    assert_eq!(ChipFamily::H7.build_command(), "cargo build-h7");
    assert_eq!(ChipFamily::Rp2040.build_command(), "cargo build-rp");
}

#[test]
fn chip_features_per_crate_and_fits() {
    let stm: Vec<_> = chip_features("kiseki-fw-stm32").collect();
    assert_eq!(
        stm,
        ["stm32g0b1re", "stm32g0b1rc", "stm32g0b1cb", "stm32h723ze"]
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
fn keys_are_the_26_variables() {
    assert_eq!(OptionKey::ALL.len(), 26);
    let bench = OptionKey::ALL.iter().filter(|k| k.is_bench()).count();
    assert_eq!(
        bench, 8,
        "test-fans, test-neopixel, boot-marker, step-mirror, burst-limit, allow-placeholder, opt-level, size-budget-pct"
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
    let o = parse("board \"btt-ebb36-v1.2\"\nflash-kib 128\neddy-probe-khz \"100\"\n").unwrap();
    assert_eq!(o.get(OptionKey::Board), Some("btt-ebb36-v1.2"));
    assert_eq!(o.get(OptionKey::FlashKib), Some("128"));
    assert_eq!(o.get(OptionKey::EddyProbeKhz), Some("100"));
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
    let o = BuildOptions::from_env_with(&env_of(&[("KISEKI_TEST_FANS", "PA1")]), &no_file).unwrap();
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
fn options_file_path_must_be_absolute_and_readable() {
    let e = BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "rel.kdl")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(e.contains("must be an absolute path"), "{e}");
    let e = BuildOptions::from_env_with(&env_of(&[(BUILD_OPTIONS_VAR, "/o/x.kdl")]), &no_file)
        .unwrap_err()
        .to_string();
    assert!(e.contains("cannot read the build options file"), "{e}");
}

// ------------------------------------------------------------------ rerun

#[test]
fn rerun_lines_watch_every_variable_and_the_file() {
    let env = BuildOptions::empty().rerun_lines();
    assert_eq!(env.len(), 27, "26 options + KISEKI_BUILD_OPTIONS");
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_BUILD_OPTIONS".to_string()));
    assert!(env.contains(&"cargo:rerun-if-env-changed=KISEKI_EDDY_PROBE_KHZ".to_string()));
    assert!(!env.iter().any(|l| l.contains("rerun-if-changed")));
    let file = parse("link \"usb\"\n").unwrap().rerun_lines();
    assert!(file.contains(&"cargo:rerun-if-changed=/o/options.kdl".to_string()));
}
