// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The build-script side of the build hash pinned against the host side
//! with literals (review finding 5): the options text is written by hand
//! (what a build script reads from its options file), the board is
//! resolved the way the build script resolves it, and the result must be
//! both the literal and the hash the host expects for the real example
//! config. The simulator reports whatever the host computes, so it cannot
//! catch a derivation bug; these literals can. A change of the hash
//! derivation, a board file or an example config changes them on purpose:
//! update them together with the image notes in the docs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_board::build_options::BuildOptions;
use kiseki_board::{Board, DeviceChoices};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What `fw/*/build.rs` computes: parse the options file, resolve the
/// board with the file's link, hash.
fn build_script_hash(board: &str, link: &str, options_file: &str) -> u64 {
    let opts = BuildOptions::parse(Path::new("/options.kdl"), options_file).unwrap();
    let board = Board::load(repo().join(format!("configs/boards/{board}.board.kdl"))).unwrap();
    let device = board
        .resolve(&DeviceChoices {
            link: Some(link.to_string()),
            bootloader: None,
            flash_kib: None,
            jumpers: Default::default(),
        })
        .unwrap();
    opts.build_hash_with_features(device.build_hash(), &[])
}

fn host_hash(config: &str, device: &str) -> u64 {
    let path = repo().join("configs/printers").join(config);
    let cfg = kiseki_config::PrinterConfig::load(
        &path,
        &kiseki_config::LoadOptions {
            board_dirs: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap();
    let i = cfg.devices.iter().position(|d| d.name == device).unwrap();
    cfg.expected_build(i).hash
}

#[test]
fn ender3_skr_mini_main_hash_is_pinned() {
    let got = build_script_hash(
        "btt-skr-mini-e3-v3.0",
        "usb",
        "board \"btt-skr-mini-e3-v3.0\"\nlink \"usb\"\ndevice-id \"replace-with-your-id\"\n\
         i2c-bus \"@PB8,@PB9\"\n\
         neopixel \"board\"\nlog \"on\"\n",
    );
    assert_eq!(got, PIN_SKR, "{got:#018x}");
    assert_eq!(host_hash("ender3-skr-mini-test-fixture.kdl", "main"), got);
}

#[test]
fn trident_tool_hash_is_pinned() {
    let got = build_script_hash(
        "btt-ebb36-v1.2",
        "can",
        "board \"btt-ebb36-v1.2\"\nlink \"can\"\ndevice-id \"trident-ebb36\"\n\
         can-bitrate \"1000000\"\nneopixel \"off\"\nlog \"off\"\n",
    );
    assert_eq!(got, PIN_TOOL, "{got:#018x}");
    assert_eq!(host_hash("trident-manta-ebb36.kdl", "tool"), got);
}

/// The build hash of `ender3-hwtest` `main` (now merged into
/// `ender3-skr-mini-eddy`, same device node) on `main` before ksk-6yzp
/// (watchdog off by default in a Katapult build, option omitted; domain
/// string `kiseki-build-options-v1`). An image built then must not pass
/// the connect check of a config that now means "watchdog on".
const OLD_DEFAULT_ENDER3_HWTEST: u64 = 0xf93e_d334_fd27_9727;

#[test]
fn the_watchdog_on_default_hash_differs_from_the_old_default() {
    let now = host_hash("ender3-skr-mini-eddy.kdl", "main");
    assert_ne!(now, OLD_DEFAULT_ENDER3_HWTEST, "{now:#018x}");
    // The build script side agrees with the host, and an explicit
    // `watchdog on` is the same image as the omitted option.
    let opts = |extra: &str| {
        BuildOptions::parse(
            Path::new("/options.kdl"),
            &format!("board \"btt-skr-mini-e3-v3.0\"\nlink \"usb\"\n{extra}"),
        )
        .unwrap()
    };
    assert_eq!(
        opts("").build_hash(5),
        opts("watchdog \"on\"\n").build_hash(5)
    );
    assert_ne!(
        opts("").build_hash(5),
        opts("watchdog \"off\"\n").build_hash(5)
    );
}

const PIN_SKR: u64 = 0x015c_0944_38d2_44a6;
const PIN_TOOL: u64 = 0x0078_0885_c5b0_8bd5;

/// The pinned hashes decode (K-622): the SKR is an STM32G0B1 with 512 KiB
/// behind Katapult at 8 KiB on USB, the EBB36 an STM32G0B1 with 128 KiB
/// behind Katapult at 8 KiB on CAN.
#[test]
fn pinned_words_decode() {
    use kiseki_board::build_word::{LinkCode, Word, board_name_hash};
    let skr = Word::decode(PIN_SKR).unwrap();
    assert_eq!(
        (skr.cpu, skr.variant, skr.bootloader, skr.link),
        (2, 5, 1, LinkCode::Usb)
    );
    assert_eq!(skr.board, board_name_hash(2, "btt-skr-mini-e3-v3.0"));
    let tool = Word::decode(PIN_TOOL).unwrap();
    assert_eq!(
        (tool.cpu, tool.variant, tool.bootloader, tool.link),
        (2, 2, 1, LinkCode::Can)
    );
    assert_eq!(tool.board, board_name_hash(2, "btt-ebb36-v1.2"));
}

/// `--print` shows the hash the image will report; a cargo feature changes it.
#[test]
fn print_shows_the_pinned_hash_and_features_change_it() {
    let at = kiseki_fwbuild::plan::Where {
        repo: std::fs::canonicalize(repo()).unwrap(),
        cwd: std::fs::canonicalize(repo()).unwrap(),
        target_dir: None,
    };
    let line = |extra: &[&str]| -> kiseki_fwbuild::plan::Plan {
        let mut v: Vec<String> = vec![
            repo()
                .join("configs/printers/ender3-skr-mini-test-fixture.kdl")
                .display()
                .to_string(),
            "--device".into(),
            "main".into(),
        ];
        v.extend(extra.iter().map(|s| s.to_string()));
        kiseki_fwbuild::plan::plan(&kiseki_fwbuild::args::parse(&v).unwrap(), &at).unwrap()
    };
    let plain = line(&[]);
    assert_eq!(plain.build_hash, PIN_SKR);
    assert!(plain.describe().contains("0x015c094438d244a6"));
    assert!(
        plain.describe().contains(
            "word:     STM32G0B1 (512 KiB flash), bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0"
        ),
        "{}",
        plain.describe()
    );
    let wd = line(&["--features", "watchdog-test"]);
    assert_ne!(wd.build_hash, PIN_SKR);
    let bench = line(&["--features", "bench-stream,panic-test"]);
    assert_ne!(bench.build_hash, wd.build_hash);
}
