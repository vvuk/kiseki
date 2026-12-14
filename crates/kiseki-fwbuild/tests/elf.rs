// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `--flash --elf FILE`: flashing a prebuilt image. The arguments, the root a
//! deployed tree (no `fw/`) resolves boards against, the identity check of
//! the ELF, and the binary's `--print` from such a tree. Nothing is flashed
//! here; the flash flow with a prebuilt image runs against the simulated
//! bootloaders in `kiseki-flash` (`prebuilt_*` tests).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_board::build_options::OptionKey;
use kiseki_flash::ExitKind;
use kiseki_fwbuild::args;
use kiseki_fwbuild::plan::{self, Plan, Where};
use std::path::{Path, PathBuf};
use std::process::Command;

const TRIDENT: &str = "configs/printers/trident-manta-ebb36.kdl";

fn repo() -> PathBuf {
    std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A deployed tree: `configs/boards` and the printer configs copied, no
/// `fw/`, no `Cargo.toml`.
fn deployed(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-fwbuild-elf-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for sub in ["configs/boards", "configs/printers"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
        for e in std::fs::read_dir(repo().join(sub)).unwrap() {
            let e = e.unwrap();
            if e.file_name().to_string_lossy().ends_with(".kdl") {
                std::fs::copy(e.path(), d.join(sub).join(e.file_name())).unwrap();
            }
        }
    }
    std::fs::canonicalize(d).unwrap()
}

/// The plan of `line` as the `--elf` path makes it from `cwd`: root found
/// above the input, then `cwd`.
fn plan_from(cwd: &Path, v: &[&str]) -> Plan {
    let a = args::parse(&argv(v)).unwrap();
    let input = cwd.join(&a.input);
    let dir = input.parent().unwrap().to_path_buf();
    let root = plan::find_root(&[&dir, cwd]).unwrap();
    plan::plan(
        &a,
        &Where {
            repo: root,
            cwd: cwd.to_path_buf(),
            target_dir: None,
        },
    )
    .unwrap()
}

/// A 32-bit ARM ELF: `bytes` at `start` (one `PT_LOAD`), `hash` written at
/// offset 16 and named by the build-identity symbol, as rustc's v0 mangling
/// names the firmware's `IMAGE_BUILD_HASH` static (`None`: no symbol table,
/// an image from before the identity).
fn firmware_elf(start: u32, len: usize, hash: Option<u64>) -> Vec<u8> {
    let mut bytes = vec![0x5Au8; len];
    if let Some(h) = hash {
        bytes[16..24].copy_from_slice(&h.to_le_bytes());
    }
    let mut e = vec![0u8; 84];
    e[0..4].copy_from_slice(b"\x7fELF");
    e[4] = 1;
    e[5] = 1;
    e[6] = 1;
    e[16..18].copy_from_slice(&2u16.to_le_bytes());
    e[18..20].copy_from_slice(&40u16.to_le_bytes());
    e[20..24].copy_from_slice(&1u32.to_le_bytes());
    e[28..32].copy_from_slice(&52u32.to_le_bytes());
    e[40..42].copy_from_slice(&52u16.to_le_bytes());
    e[42..44].copy_from_slice(&32u16.to_le_bytes());
    e[44..46].copy_from_slice(&1u16.to_le_bytes());
    let w = |e: &mut Vec<u8>, o: usize, v: u32| e[o..o + 4].copy_from_slice(&v.to_le_bytes());
    w(&mut e, 52, 1);
    w(&mut e, 56, 84);
    w(&mut e, 60, start);
    w(&mut e, 64, start);
    w(&mut e, 68, len as u32);
    w(&mut e, 72, len as u32);
    e.extend_from_slice(&bytes);
    if hash.is_none() {
        return e;
    }
    let name = b"_RNvCs646AefCybHB_15kiseki_fw_stm3216IMAGE_BUILD_HASH";
    let str_off = e.len();
    e.push(0);
    e.extend_from_slice(name);
    e.push(0);
    let str_len = e.len() - str_off;
    while !e.len().is_multiple_of(4) {
        e.push(0);
    }
    let sym_off = e.len();
    e.extend_from_slice(&[0u8; 16]);
    let mut sym = [0u8; 16];
    sym[0..4].copy_from_slice(&1u32.to_le_bytes());
    sym[4..8].copy_from_slice(&(start + 16).to_le_bytes());
    sym[8..12].copy_from_slice(&8u32.to_le_bytes());
    sym[12] = 1; // STT_OBJECT
    sym[14..16].copy_from_slice(&1u16.to_le_bytes()); // defined
    e.extend_from_slice(&sym);
    let sh_off = e.len();
    for (kind, off, size, link) in [
        (0u32, 0usize, 0usize, 0u32),
        (2, sym_off, 32, 2),
        (3, str_off, str_len, 0),
    ] {
        let mut h = [0u8; 40];
        h[4..8].copy_from_slice(&kind.to_le_bytes());
        h[16..20].copy_from_slice(&(off as u32).to_le_bytes());
        h[20..24].copy_from_slice(&(size as u32).to_le_bytes());
        h[24..28].copy_from_slice(&link.to_le_bytes());
        e.extend_from_slice(&h);
    }
    w(&mut e, 0x20, sh_off as u32);
    e[0x2E..0x30].copy_from_slice(&40u16.to_le_bytes());
    e[0x30..0x32].copy_from_slice(&3u16.to_le_bytes());
    e
}

#[test]
fn elf_arguments() {
    let a = args::parse(&argv(&[
        TRIDENT, "--device", "tool", "--flash", "--elf", "x.elf",
    ]))
    .unwrap();
    assert_eq!(a.elf.as_deref(), Some("x.elf"));
    let e = args::parse(&argv(&[TRIDENT, "--device", "tool", "--elf", "x.elf"])).unwrap_err();
    assert!(e.contains("give --flash with it"), "{e}");
    let e = args::parse(&argv(&[
        TRIDENT, "--device", "tool", "--flash", "--elf", "x.elf", "--out", "d",
    ]))
    .unwrap_err();
    assert!(e.contains("--out"), "{e}");
    let e = args::parse(&argv(&[TRIDENT, "--flash", "--elf"])).unwrap_err();
    assert!(e.contains("a value is required for '--elf <FILE>'"), "{e}");
    let e = args::parse(&argv(&[TRIDENT, "--flash-only"])).unwrap_err();
    assert!(e.contains("--flash --elf FILE"), "{e}");
    let help = {
        use clap::CommandFactory as _;
        args::Cli::command().render_long_help().to_string()
    };
    assert!(help.contains("--elf <FILE>"), "{help}");
}

/// The approved rule (2026-12-05): a deployed tree (configs copied, no fw/)
/// resolves to the same build hash as the checkout, the board named by id.
#[test]
fn a_deployed_tree_hashes_as_the_checkout() {
    let d = deployed("hash");
    assert!(!d.join("fw").exists());
    for dev in ["main", "tool"] {
        let v = [TRIDENT, "--device", dev, "--flash"];
        let checkout = plan_from(&repo(), &v);
        let there = plan_from(&d, &v);
        assert_eq!(there.build_hash, checkout.build_hash, "{dev}");
        let board = if dev == "tool" {
            "btt-ebb36-v1.2"
        } else {
            "btt-manta-m8p-v2.0"
        };
        assert_eq!(there.options.get(OptionKey::Board), Some(board), "{dev}");
        // From another directory (the config given by path), and with the
        // root found from the caller's directory alone.
        let sub = d.join("configs/printers");
        let cfg = sub.join("trident-manta-ebb36.kdl");
        let cfg = cfg.to_str().unwrap();
        let p = plan_from(Path::new("/"), &[cfg, "--device", dev, "--flash"]);
        assert_eq!(p.build_hash, checkout.build_hash, "{dev} from /");
        assert_eq!(
            plan_from(&sub, &["trident-manta-ebb36.kdl", "--device", dev]).build_hash,
            checkout.build_hash
        );
    }
    // Board mode by id from the deployed tree.
    let v = [
        "btt-eddy-usb",
        "--board",
        "--config-node",
        "link \"usb\" id=\"eddy\"",
    ];
    assert_eq!(
        plan_from(&d, &v).build_hash,
        plan_from(&repo(), &v).build_hash
    );
    // No configs/boards above either start: none.
    assert_eq!(plan::find_root(&[Path::new("/")]), None);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_elf_identity_is_checked_against_the_plan() {
    let d = deployed("check");
    let v = [TRIDENT, "--device", "tool", "--flash"];
    let tool = plan_from(&d, &v);
    let main = plan_from(&d, &[TRIDENT, "--device", "main", "--flash"]);
    let elf = d.join("tool.elf");
    let with = |bytes: Vec<u8>| {
        std::fs::write(&elf, bytes).unwrap();
        plan::into_prebuilt(tool.clone(), elf.clone())
    };
    let start = tool.flash.app_start;
    let none = kiseki_fwbuild::args::FlashArgs::default();
    // The tool's own image.
    let p = with(firmware_elf(start, 256, Some(tool.build_hash)));
    assert!(p.prebuilt && p.uf2.is_none());
    let ok =
        kiseki_fwbuild::flash::check_elf(&p, &none, kiseki_style::Styles::plain(), false).unwrap();
    assert!(ok.contains(&format!("{:#018x}", tool.build_hash)), "{ok}");
    // The main device's image given for the tool.
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(main.build_hash))),
        &none,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.contains(&format!("{:#018x}", main.build_hash)),
        "{e:?}"
    );
    assert!(
        e.message.contains(&format!("{:#018x}", tool.build_hash)),
        "{e:?}"
    );
    assert!(e.message.contains("device `tool`"), "{e:?}");
    assert!(!e.message.contains("by its path"), "{e:?}");
    // Another board and CPU (K-622): decoded, allowed only by
    // --force-firmware-change.
    assert!(e.message.contains("--force-firmware-change"), "{e:?}");
    assert!(e.message.contains("the CPU"), "{e:?}");
    let force = kiseki_fwbuild::args::FlashArgs {
        force_firmware_change: true,
        ..Default::default()
    };
    let ok = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(main.build_hash))),
        &force,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap();
    assert!(ok.contains("going on (--force-firmware-change)"), "{ok}");
    // Only the config hash differs: a note, it may be flashed.
    let other_config = tool.build_hash ^ 1;
    let ok = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(other_config))),
        &none,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap();
    assert!(
        ok.contains("note: ") && ok.contains("config hash differs"),
        "{ok}"
    );
    // Another link kind only: --allow-link-change.
    let can_word = tool.build_hash ^ (1 << 32);
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(can_word))),
        &none,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap_err();
    assert!(e.message.contains("--allow-link-change"), "{e:?}");
    // No identity (built before the static, or not Kiseki).
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, None)),
        &none,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.contains("carries no build identity"), "{e:?}");
    // The right hash for another bootloader offset (the start differs).
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start - 0x2000, 256, Some(tool.build_hash))),
        &none,
        kiseki_style::Styles::plain(),
        false,
    )
    .unwrap_err();
    assert!(e.message.contains("overwrite the bootloader"), "{e:?}");
    // A file that is not there.
    let missing = plan::into_prebuilt(tool.clone(), d.join("missing.elf"));
    let e = kiseki_fwbuild::flash::check_elf(&missing, &none, kiseki_style::Styles::plain(), false)
        .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.contains("missing.elf"), "{e:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The binary in a deployed tree with only configs/ and the ELF: `--print`
/// shows the plan and the ELF's identity, runs no cargo and touches nothing;
/// a mismatching ELF exits 2 (refused) naming both hashes.
#[test]
fn print_with_elf_in_a_deployed_tree() {
    let d = deployed("print");
    let tool = plan_from(&d, &[TRIDENT, "--device", "tool", "--flash"]);
    let main = plan_from(&d, &[TRIDENT, "--device", "main", "--flash"]);
    std::fs::write(
        d.join("tool.elf"),
        firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash)),
    )
    .unwrap();
    std::fs::write(
        d.join("main.elf"),
        firmware_elf(main.flash.app_start, 256, Some(main.build_hash)),
    )
    .unwrap();
    let run = |elf: &str| {
        Command::new(env!("CARGO_BIN_EXE_ks-fw"))
            .current_dir(&d)
            .env("CARGO", "/nonexistent/cargo-must-not-run")
            .args([
                TRIDENT, "--device", "tool", "--flash", "--elf", elf, "--print",
            ])
            .output()
            .unwrap()
    };
    let out = run("tool.elf");
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}\n{err}");
    for want in [
        "(prebuilt, --elf)",
        // The old wording, so scripts parsing --print keep working.
        &format!(
            "elf hash: {:#018x}, the build hash this config resolves to: it may be flashed",
            tool.build_hash
        ),
        "flash plan for tool:",
        "katapult over CAN",
        "nothing is touched by --print",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    assert!(!text.contains("command:"), "{text}");
    let out = run("main.elf");
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&format!("{:#018x}", main.build_hash)), "{err}");
    assert!(err.contains(&format!("{:#018x}", tool.build_hash)), "{err}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("flash plan"));
    let _ = std::fs::remove_dir_all(&d);
}

/// The board's name or path is not in the build hash (review of ksk-uxyw,
/// finding 3): a config outside any `configs/` tree, with its board in its
/// own `boards/` directory (named there by path), resolves to the checkout's
/// hash, from any working directory.
#[test]
fn a_board_found_outside_configs_boards_hashes_as_the_checkout() {
    let d = std::env::temp_dir().join(format!("kiseki-fwbuild-elf-{}-loose", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("boards")).unwrap();
    for b in ["btt-skr-mini-e3-v3.0", "btt-eddy-usb"] {
        let f = format!("{b}.board.kdl");
        std::fs::copy(
            repo().join("configs/boards").join(&f),
            d.join("boards").join(&f),
        )
        .unwrap();
    }
    let cfg = d.join("ender3-skr-mini-eddy.kdl");
    std::fs::copy(
        repo().join("configs/printers/ender3-skr-mini-eddy.kdl"),
        &cfg,
    )
    .unwrap();
    let d = std::fs::canonicalize(&d).unwrap();
    let cfg = d.join("ender3-skr-mini-eddy.kdl");
    let cfg = cfg.to_str().unwrap();
    for dev in ["main", "eddy"] {
        let a = args::parse(&argv(&[cfg, "--device", dev, "--flash"])).unwrap();
        assert_eq!(plan::find_root(&[&d, Path::new("/")]), None);
        let p = plan::plan(
            &a,
            &Where {
                repo: d.clone(),
                cwd: d.clone(),
                target_dir: None,
            },
        )
        .unwrap();
        let checkout = plan_from(
            &repo(),
            &[
                "configs/printers/ender3-skr-mini-eddy.kdl",
                "--device",
                dev,
                "--flash",
            ],
        );
        assert!(
            p.options.get(OptionKey::Board).unwrap().contains('/'),
            "{dev}"
        );
        assert_eq!(p.build_hash, checkout.build_hash, "{dev}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A refusal before anything is touched: exit 2, the first line on stderr,
/// `Nothing was touched.` once, then `Failed.`; nothing styled in a pipe.
#[test]
fn a_refusal_reports_what_was_left_alone_once() {
    let out = Command::new(env!("CARGO_BIN_EXE_ks-fw"))
        .current_dir(repo())
        .args([
            TRIDENT,
            "--device",
            "tool",
            "--flash",
            "--elf",
            "/nonexistent/x.elf",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with("/nonexistent/x.elf: "), "{err}");
    assert_eq!(err.matches("Nothing was touched.").count(), 1, "{err}");
    assert!(err.ends_with("Failed.\n"), "{err}");
    assert!(!err.contains('\x1b'), "{err:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("Kiseki Firmware Tool"),
        "{:?}",
        out.stdout
    );
}

/// On a terminal the first line and `Failed.` are red, `Nothing was
/// touched.` plain; `NO_COLOR` gives plain output (K-733: the stream and
/// `NO_COLOR` choice, end to end through the binary).
#[test]
fn a_terminal_is_styled_and_no_color_is_not() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("script(1) not found: skipping the terminal style check");
        return;
    }
    let run = |no_color: bool| {
        let mut c = Command::new("script");
        c.current_dir(repo()).args([
            "-qec",
            &format!(
                "'{}' {TRIDENT} --device tool --flash --elf /nonexistent/x.elf",
                env!("CARGO_BIN_EXE_ks-fw")
            ),
            "/dev/null",
        ]);
        if no_color {
            c.env("NO_COLOR", "1");
        } else {
            c.env_remove("NO_COLOR");
        }
        let out = c.output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let coloured = run(false);
    assert!(coloured.contains("\x1b[31m"), "{coloured:?}");
    assert_eq!(
        coloured.matches("Nothing was touched.").count(),
        1,
        "{coloured}"
    );
    assert!(coloured.contains("Failed."), "{coloured}");
    assert!(!run(true).contains('\x1b'));
}
