// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `flash --elf FILE`: flashing a prebuilt image. The arguments, the root a
//! deployed tree (no `fw/`) resolves boards against, the identity check of
//! the ELF, and the binary's `--dry-run` from such a tree, and a release
//! package's saved images. Nothing is flashed
//! here; the flash flow with a prebuilt image runs against the simulated
//! bootloaders in `kiseki-flash` (`prebuilt_*` tests).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::pkg::*;

use kiseki_board::build_options::OptionKey;
use kiseki_flash::ExitKind;
use kiseki_fwbuild::args;
use kiseki_fwbuild::plan::{self, Plan, Where};
use std::path::{Path, PathBuf};
use std::process::Command;

const TRIDENT: &str = "configs/printers/trident-manta-ebb36.kdl";

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The plan of `line` as the `--elf` path makes it from `cwd`: root found
/// above the input, then `cwd`.
fn plan_from(cwd: &Path, v: &[&str]) -> Plan {
    let a = common::parse(&argv(v)).unwrap();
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

#[test]
fn elf_arguments() {
    let a = common::parse(&argv(&[
        "flash", TRIDENT, "--device", "tool", "--elf", "x.elf",
    ]))
    .unwrap();
    assert_eq!(a.elf.as_deref(), Some("x.elf"));
    let a = common::parse(&argv(&[
        "debug-run",
        TRIDENT,
        "--device",
        "tool",
        "--elf",
        "x.elf",
    ]))
    .unwrap();
    assert!(a.elf.is_some() && a.flash.unwrap().run);
    let e = common::parse(&argv(&[
        "build", TRIDENT, "--device", "tool", "--elf", "x.elf",
    ]))
    .unwrap_err();
    assert!(e.contains("unexpected argument '--elf'"), "{e}");
    let e = common::parse(&argv(&[
        "flash", TRIDENT, "--device", "tool", "--elf", "x.elf", "--out", "d",
    ]))
    .unwrap_err();
    assert!(e.contains("--out"), "{e}");
    let e = common::parse(&argv(&["flash", TRIDENT, "--elf"])).unwrap_err();
    assert!(e.contains("a value is required for '--elf <FILE>'"), "{e}");
    let help = {
        use clap::CommandFactory as _;
        let mut c = args::Cli::command();
        c.find_subcommand_mut("flash")
            .unwrap()
            .render_long_help()
            .to_string()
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
        let v = ["flash", TRIDENT, "--device", dev];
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
        let p = plan_from(Path::new("/"), &["flash", cfg, "--device", dev]);
        assert_eq!(p.build_hash, checkout.build_hash, "{dev} from /");
        assert_eq!(
            plan_from(&sub, &["build", "trident-manta-ebb36.kdl", "--device", dev]).build_hash,
            checkout.build_hash
        );
    }
    // Board mode by id from the deployed tree.
    let v = [
        "build",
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
    let v = ["flash", TRIDENT, "--device", "tool"];
    let tool = plan_from(&d, &v);
    let main = plan_from(&d, &["flash", TRIDENT, "--device", "main"]);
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
    let ok = kiseki_fwbuild::flash::check_elf(&p, &none, false).unwrap();
    assert!(ok.contains(&format!("{:#018x}", tool.build_hash)), "{ok}");
    // The main device's image given for the tool.
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(main.build_hash))),
        &none,
        false,
    )
    .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message
            .to_string()
            .contains(&format!("{:#018x}", main.build_hash)),
        "{e:?}"
    );
    assert!(
        e.message
            .to_string()
            .contains(&format!("{:#018x}", tool.build_hash)),
        "{e:?}"
    );
    assert!(e.message.to_string().contains("device `tool`"), "{e:?}");
    assert!(!e.message.to_string().contains("by its path"), "{e:?}");
    // Another board and CPU (K-622): decoded, allowed only by
    // --force-firmware-change.
    assert!(
        e.message.to_string().contains("--force-firmware-change"),
        "{e:?}"
    );
    assert!(e.message.to_string().contains("the CPU"), "{e:?}");
    let force = kiseki_fwbuild::args::FlashArgs {
        force_firmware_change: true,
        ..Default::default()
    };
    let ok = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(main.build_hash))),
        &force,
        false,
    )
    .unwrap();
    assert!(ok.contains("going on (--force-firmware-change)"), "{ok}");
    // Only the config hash differs: a note, it may be flashed.
    let other_config = tool.build_hash ^ 1;
    let ok = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start, 256, Some(other_config))),
        &none,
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
        false,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("--allow-link-change"),
        "{e:?}"
    );
    // No identity (built before the static, or not Kiseki).
    let e = kiseki_fwbuild::flash::check_elf(&with(firmware_elf(start, 256, None)), &none, false)
        .unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(
        e.message.to_string().contains("carries no build identity"),
        "{e:?}"
    );
    // The right hash for another bootloader offset (the start differs).
    let e = kiseki_fwbuild::flash::check_elf(
        &with(firmware_elf(start - 0x2000, 256, Some(tool.build_hash))),
        &none,
        false,
    )
    .unwrap_err();
    assert!(
        e.message.to_string().contains("overwrite the bootloader"),
        "{e:?}"
    );
    // A file that is not there.
    let missing = plan::into_prebuilt(tool.clone(), d.join("missing.elf"));
    let e = kiseki_fwbuild::flash::check_elf(&missing, &none, false).unwrap_err();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("missing.elf"), "{e:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The binary in a deployed tree with only configs/ and the ELF: `--dry-run`
/// shows the plan and the ELF's identity, runs no cargo and touches nothing;
/// a mismatching ELF exits 2 (refused) naming both hashes.
#[test]
fn print_with_elf_in_a_deployed_tree() {
    let d = deployed("print");
    let tool = plan_from(&d, &["flash", TRIDENT, "--device", "tool"]);
    let main = plan_from(&d, &["flash", TRIDENT, "--device", "main"]);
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
            .args(common::modern_strs(&[
                "flash",
                TRIDENT,
                "--device",
                "tool",
                "--elf",
                elf,
                "--dry-run",
            ]))
            .output()
            .unwrap()
    };
    let out = run("tool.elf");
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}\n{err}");
    for want in [
        "(prebuilt, --elf)",
        // The full wording, so scripts parsing --dry-run keep working.
        &format!(
            "elf hash: {:#018x}, the build hash this config resolves to: it may be flashed",
            tool.build_hash
        ),
        "flash plan for tool:",
        "katapult over CAN",
        "nothing is touched by --dry-run",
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

/// `bin/ks-fw` of a deploy tree, started from elsewhere by the `current`
/// symlink: a config outside the tree gets its include and its board from
/// the tree's `configs/` with no option, and `--board ID` finds the board.
#[cfg(unix)]
#[test]
fn a_deploys_ks_fw_flashes_a_config_kept_elsewhere() {
    let d = deployed("deploy-bin");
    let tool = plan_from(&d, &["flash", TRIDENT, "--device", "tool"]);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    std::fs::create_dir_all(d.join("fw")).unwrap();
    let exe = d.join("bin/ks-fw");
    std::fs::hard_link(env!("CARGO_BIN_EXE_ks-fw"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_ks-fw"), &exe).map(|_| ()))
        .unwrap();
    std::fs::write(
        d.join("fw/tool.elf"),
        firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash)),
    )
    .unwrap();
    let home = std::env::temp_dir().join(format!(
        "kiseki-fwbuild-elf-{}-deploy-home",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&d, home.join("current")).unwrap();
    std::fs::write(
        home.join("printer.kdl"),
        "format-version 1\ninclude \"printers/trident-manta-ebb36.kdl\"\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(home.join("current/bin/ks-fw"))
            .current_dir(&home)
            .env("CARGO", "/nonexistent/cargo-must-not-run")
            .env("KISEKI_DATA", home.join("data"))
            .args(args)
            .args(["--elf", "current/fw/tool.elf", "--dry-run"])
            .output()
            .unwrap();
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let config = ["flash", "--config", "printer.kdl", "--device", "tool"];
    // Without the deploy's mark the tree is not searched.
    let (ok, text) = run(&config);
    assert!(!ok && text.contains("trident-manta-ebb36.kdl"), "{text}");
    std::fs::write(d.join("DEPLOY"), "id x\n").unwrap();
    let (ok, text) = run(&config);
    assert!(ok && text.contains("it may be flashed"), "{text}");
    // The same dry run again gives the same text; another file with the
    // same build hash does not.
    assert_eq!(run(&config), (true, text.clone()));
    let elf = d.join("fw/tool.elf");
    let mut bytes = std::fs::read(&elf).unwrap();
    bytes.push(0);
    std::fs::write(&elf, bytes).unwrap();
    let (ok, changed) = run(&config);
    assert!(ok && changed != text, "{changed}");
    // Board mode finds the deploy's board (the image is another build's).
    let (_, text) = run(&["flash", "--board", "btt-ebb36-v1.2"]);
    let board = d.join("configs/boards/btt-ebb36-v1.2.board.kdl");
    assert!(text.contains(&board.display().to_string()), "{text}");
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&d);
}

/// `flash` without `--elf` in a deploy tree takes the image named after the
/// device: a dry run says so, a terminal is asked, and without one nothing
/// is chosen. Commands that build say what `fw/` holds; `backup` works.
#[cfg(unix)]
#[test]
fn a_deploys_ks_fw_offers_the_image_of_the_device() {
    let d = deployed("deploy-offer");
    let tool = plan_from(&d, &["flash", TRIDENT, "--device", "tool"]);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    std::fs::create_dir_all(d.join("fw")).unwrap();
    std::fs::write(
        d.join("DEPLOY"),
        "id x\nconfig   configs/machines/crankyfrank.kdl\n",
    )
    .unwrap();
    let exe = d.join("bin/ks-fw");
    std::fs::hard_link(env!("CARGO_BIN_EXE_ks-fw"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_ks-fw"), &exe).map(|_| ()))
        .unwrap();
    // The deploy is of `crankyfrank`, the user's config is `printer.kdl`.
    let image = d.join("fw/crankyfrank-tool.elf");
    let good = firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash));
    std::fs::write(&image, &good).unwrap();
    std::fs::write(
        d.join("printer.kdl"),
        "format-version 1\ninclude \"printers/trident-manta-ebb36.kdl\"\n",
    )
    .unwrap();
    let run = |args: &str| {
        let out = Command::new(&exe)
            .current_dir(&d)
            .env("CARGO", "/nonexistent/cargo-must-not-run")
            .env("KISEKI_DATA", d.join("data"))
            .args(args.split(' '))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let flash = "flash --config printer.kdl --device tool";
    let offer = "There is a file with a name matching device tool: crankyfrank-tool.elf.";
    let (code, text) = run(&format!("{flash} --dry-run"));
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains(offer) && text.contains("it may be flashed"),
        "{text}"
    );
    // No terminal: nothing is chosen, --yes or not.
    let (code, text) = run(&format!("{flash} --yes"));
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("only contains prebuilt ELF files")
            && text.contains(&format!("give --elf {}", image.display()))
            && text.contains("Nothing was touched."),
        "{text}"
    );
    // Every device: one without an image stops the run.
    let every = "flash --config printer.kdl";
    let (code, text) = run(&format!("{every} --dry-run"));
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("named for device main") && !text.contains("named for device tool"),
        "{text}"
    );
    let (code, text) = run("flash --config printer.kdl --device main --dry-run");
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains(
            "None of them is named for device main (crankyfrank-main.elf): use --elf FILE"
        ),
        "{text}"
    );
    for args in [
        "build --config printer.kdl --device tool",
        "flash --config printer.kdl --device tool --force-rebuild",
    ] {
        let (code, text) = run(args);
        assert_eq!(code, Some(1), "{args}: {text}");
        assert!(
            text.contains("only contains prebuilt ELF files")
                && text.contains("crankyfrank-tool.elf"),
            "{args}: {text}"
        );
    }
    let (code, text) = run("backup --config printer.kdl --device tool --out x.bin --dry-run");
    assert_eq!(code, Some(0), "{text}");

    // Every device's image there: listed, and checked in a dry run.
    let main = plan_from(&d, &["flash", TRIDENT, "--device", "main"]);
    let main_image = d.join("fw/crankyfrank-main.elf");
    std::fs::write(
        &main_image,
        firmware_elf(main.flash.app_start, 256, Some(main.build_hash)),
    )
    .unwrap();
    let (code, text) = run(&format!("{every} --dry-run"));
    assert_eq!(code, Some(0), "{text}");
    for want in [
        "  tool: crankyfrank-tool.elf",
        "  main: crankyfrank-main.elf",
        "device tool (1 of 2)",
        "flash order: tool, main",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    assert_eq!(text.matches("it may be flashed").count(), 2, "{text}");
    let (code, text) = run(&format!("{every} --yes"));
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("There is no terminal to ask"), "{text}");
    // One of them another board's: refused, naming the device.
    std::fs::write(&main_image, &good).unwrap();
    let (code, text) = run(&format!("{every} --dry-run"));
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("device `main`"), "{text}");
    let (code, text) = run(&format!("{every} --port /dev/null --dry-run"));
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("give --device NAME"), "{text}");

    // A terminal is asked, unless the identity check refuses the image.
    if Command::new("script").arg("--version").output().is_ok() {
        std::fs::write(
            &main_image,
            firmware_elf(main.flash.app_start, 256, Some(main.build_hash)),
        )
        .unwrap();
        let one = format!("{offer} Use it? [y/N]");
        let bad = firmware_elf(tool.flash.app_start, 256, None);
        for (args, image_bytes, question, answer, want) in [
            (flash, &good, one.as_str(), "n\n", "No image chosen"),
            (flash, &good, &one, "\n", "No image chosen"),
            (every, &good, "Use these? [y/N]", "\n", "No images chosen"),
            (flash, &bad, "", "y\n", "carries no build identity"),
            (every, &bad, "", "y\n", "carries no build identity"),
        ] {
            std::fs::write(&image, image_bytes).unwrap();
            use std::io::Write as _;
            let mut c = Command::new("script")
                .current_dir(&d)
                .env("NO_COLOR", "1")
                .env("KISEKI_DATA", d.join("data"))
                .args(["-qec", &format!("'{}' {args}", exe.display()), "/dev/null"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            c.stdin
                .as_mut()
                .unwrap()
                .write_all(answer.as_bytes())
                .unwrap();
            let out = c.wait_with_output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert_eq!(out.status.code(), Some(2), "{answer:?}: {text}");
            assert!(
                text.contains(question)
                    && text.contains(want)
                    && (!question.is_empty() || !text.contains("[y/N]")),
                "{answer:?}: {text}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Only `<deployed config>-<device>.elf` is a device's image: neither the
/// caller's config name nor another device's longer name finds one (two
/// boards of one kind may have the same build hash).
#[test]
fn a_deployed_image_is_found_by_its_exact_name() {
    use kiseki_config::search::deployed_image;
    let d = std::env::temp_dir().join(format!("kiseki-fwbuild-images-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("fw")).unwrap();
    for f in ["x-left-spare.elf", "x-main.elf", "y-tool.elf"] {
        std::fs::write(d.join("fw").join(f), "").unwrap();
    }
    assert_eq!(deployed_image(&d, "main"), None, "no DEPLOY");
    std::fs::write(d.join("DEPLOY"), "id  a\nconfig   none\n").unwrap();
    assert_eq!(deployed_image(&d, "main"), None, "no config");
    std::fs::write(d.join("DEPLOY"), "id  a\nconfig   configs/machines/x.kdl\n").unwrap();
    let fw = |f: &str| Some(d.join("fw").join(f));
    assert_eq!(deployed_image(&d, "main"), fw("x-main.elf"));
    assert_eq!(deployed_image(&d, "left-spare"), fw("x-left-spare.elf"));
    assert_eq!(deployed_image(&d, "spare"), None);
    assert_eq!(deployed_image(&d, "tool"), None);
    let _ = std::fs::remove_dir_all(&d);
}

/// Every device from a deploy, one image of another config (only the config
/// hash differs): a note before the question, and after a yes the run goes
/// on to look for the boards (USB, in an empty private directory).
#[cfg(unix)]
#[test]
fn a_deploys_images_of_an_earlier_config_go_on_with_a_note() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("script(1) not found: skipping");
        return;
    }
    let config = "configs/printers/ender3-skr-mini-eddy.kdl";
    let d = deployed("deploy-note");
    std::fs::create_dir_all(d.join("bin")).unwrap();
    std::fs::create_dir_all(d.join("fw")).unwrap();
    std::fs::write(d.join("DEPLOY"), format!("id x\nconfig   {config}\n")).unwrap();
    let exe = d.join("bin/ks-fw");
    std::fs::hard_link(env!("CARGO_BIN_EXE_ks-fw"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_ks-fw"), &exe).map(|_| ()))
        .unwrap();
    for (dev, other) in [("main", 1), ("eddy", 0)] {
        let p = plan_from(&d, &["flash", config, "--device", dev]);
        std::fs::write(
            d.join(format!("fw/ender3-skr-mini-eddy-{dev}.elf")),
            firmware_elf(p.flash.app_start, 512, Some(p.build_hash ^ other)),
        )
        .unwrap();
    }
    let fake = d.join("fake");
    for sub in ["by-id", "sys", "locks"] {
        std::fs::create_dir_all(fake.join(sub)).unwrap();
    }
    use std::io::Write as _;
    let mut c = Command::new("script")
        .current_dir(&d)
        .env("NO_COLOR", "1")
        .env("KISEKI_DATA", d.join("data"))
        .env("KISEKI_LOCK_DIR", fake.join("locks"))
        .env("KISEKI_TEST_BY_ID_DIR", fake.join("by-id"))
        .env("KISEKI_TEST_SYS_DIR", fake.join("sys"))
        .args([
            "-qec",
            &format!("'{}' flash --config {config}", exe.display()),
            "/dev/null",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.as_mut().unwrap().write_all(b"y\n").unwrap();
    let out = c.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{text}");
    let note = text.find("config hash differs").expect(&text);
    let asked = text.find("Use these? [y/N]").expect(&text);
    assert!(note < asked, "{text}");
    assert!(text[asked..].contains("Checking 2 devices"), "{text}");
    assert!(!text.contains("was replaced"), "{text}");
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
        let a = common::parse(&argv(&["flash", cfg, "--device", dev])).unwrap();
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
                "flash",
                "configs/printers/ender3-skr-mini-eddy.kdl",
                "--device",
                dev,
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
        .args(common::modern_strs(&[
            "flash",
            TRIDENT,
            "--device",
            "tool",
            "--elf",
            "/nonexistent/x.elf",
        ]))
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
        c.current_dir(repo())
            .env("TERM", "xterm")
            .env_remove("CLICOLOR")
            .env_remove("CLICOLOR_FORCE")
            .args([
                "-qec",
                &format!(
                    "'{}' flash --config {TRIDENT} --device tool --elf /nonexistent/x.elf",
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

/// Each stream is judged by itself: standard output to a file and standard
/// error on a terminal gives red on the terminal and not an escape in the
/// file.
#[test]
fn only_the_stream_that_is_a_terminal_is_styled() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("script(1) not found: skipping the terminal style check");
        return;
    }
    let out_file = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-stdout-{}", std::process::id()));
    let out = Command::new("script")
        .current_dir(repo())
        .env("TERM", "xterm")
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR")
        .env_remove("CLICOLOR_FORCE")
        .args([
            "-qec",
            &format!(
                "'{}' flash --config {TRIDENT} --device tool --elf /nonexistent/x.elf > '{}'",
                env!("CARGO_BIN_EXE_ks-fw"),
                out_file.display()
            ),
            "/dev/null",
        ])
        .output()
        .unwrap();
    let on_terminal = String::from_utf8_lossy(&out.stdout).into_owned();
    let in_file = std::fs::read_to_string(&out_file).unwrap_or_default();
    let _ = std::fs::remove_file(&out_file);
    assert!(on_terminal.contains("\x1b[31m"), "{on_terminal:?}");
    assert!(in_file.contains("Kiseki Firmware Tool"), "{in_file:?}");
    assert!(!in_file.contains('\x1b'), "{in_file:?}");
}

/// A release package (bin/ks-fw beside fw/Cargo.toml and configs/): `flash`
/// and `debug-run` take the saved image of the resolved build hash from firmware-builds/,
/// through the `--elf` identity check and with no cargo; `--force-rebuild`
/// and a miss go to cargo (here a cargo that cannot run, so they fail
/// there, having used no saved image).
#[test]
fn a_package_flashes_its_saved_image() {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-pkg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let src = deployed("pkg");
    std::fs::rename(&src, &d)
        .or_else(|_| {
            // Another filesystem: copy the configs over.
            for sub in ["configs/boards", "configs/printers"] {
                std::fs::create_dir_all(d.join(sub))?;
                for e in std::fs::read_dir(src.join(sub))? {
                    let e = e?;
                    std::fs::copy(e.path(), d.join(sub).join(e.file_name()))?;
                }
            }
            std::fs::remove_dir_all(&src)
        })
        .unwrap();
    fake_source(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    let exe = d.join("bin/ks-fw");
    std::fs::hard_link(env!("CARGO_BIN_EXE_ks-fw"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_ks-fw"), &exe).map(|_| ()))
        .unwrap();
    let d = std::fs::canonicalize(&d).unwrap();
    let tool = plan_from(&d, &["flash", TRIDENT, "--device", "tool"]);
    let name = format!(
        "firmware-builds/20261214-abcd1234-ef567890/btt-ebb36-v1.2-tool-{:016x}.elf",
        tool.build_hash
    );
    let run = |extra: &[&str]| {
        let out = Command::new(d.join("bin/ks-fw"))
            .current_dir(&d)
            .env("CARGO", "/nonexistent/cargo-must-not-run")
            .env("KISEKI_DATA", &d)
            .args(common::modern_strs(&[
                "flash",
                TRIDENT,
                "--device",
                "tool",
                "--dry-run",
            ]))
            .args(extra)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // No RELEASE: nothing is looked up or saved (a warning), it builds.
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("RELEASE"), "{err}");
    assert!(err.contains("built images are not saved"), "{err}");
    assert!(err.contains("cannot run cargo"), "{err}");
    std::fs::write(d.join("RELEASE"), RELEASE).unwrap();
    // Miss: it would go to cargo to build; with no cargo (K-786) refused
    // before anything, saying how to build elsewhere.
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("no saved image of this build (device tool"),
        "{err}"
    );
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    assert!(err.contains("ks-fw build-request --config"), "{err}");
    assert!(!text.contains("saved image"), "{text}");
    // Hit: the saved image, checked as --elf checks a file, no cargo.
    let image = firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash));
    save_as(&d, &tool, &image).unwrap();
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    for want in [
        format!("using saved image {name}"),
        "(prebuilt, saved)".to_string(),
        format!(
            "elf hash: {:#018x}, the build hash this config resolves to: it may be flashed",
            tool.build_hash
        ),
        "flash plan for tool:".to_string(),
    ] {
        assert!(text.contains(&want), "{want}:\n{text}");
    }
    // A saved file that does not carry its hash (finding 5): a miss with a
    // warning naming the file, rebuilt; not --elf's refusal.
    std::fs::write(d.join(&name), firmware_elf(tool.flash.app_start, 256, None)).unwrap();
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains(&format!("{name} was made for another config or options")),
        "{err}"
    );
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    assert!(!err.contains("carries no build identity"), "{err}");
    // --force-rebuild: never the saved image.
    save_as(&d, &tool, &image).unwrap();
    // With no cargo, the no-toolchain refusal saying the flag builds
    // (K-786 review finding 5), not cargo's spawn error.
    let (code, text, err) = run(&["--force-rebuild"]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("with --force-rebuild always builds (saved images are not used)"),
        "{err}"
    );
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    assert!(!err.contains("cannot run cargo"), "{err}");
    assert!(!text.contains("saved image"), "{text}");
    // Finding 1: another release unpacked over this one: a miss.
    std::fs::write(d.join("RELEASE"), RELEASE.replace("abcd1234", "99998888")).unwrap();
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    assert!(!text.contains("saved image"), "{text}");
    std::fs::write(d.join("RELEASE"), RELEASE).unwrap();
    // K-785: an edit of the package's own firmware source: a miss that
    // says so, rebuilt.
    save_as(&d, &tool, &image).unwrap();
    std::fs::write(d.join("fw/src.rs"), "// edited\n").unwrap();
    let (code, text, err) = run(&[]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("built from firmware source"), "{err}");
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    std::fs::write(d.join("fw/src.rs"), FW_SRC).unwrap();
    // Finding 2: the same build hash with another opt-level: rebuilt.
    let (code, text, err) = run(&["--set", "opt-level=z"]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("was made for another config or options"),
        "{err}"
    );
    assert!(!text.contains("using saved image"), "{text}");
    // `debug-run` looks the same up.
    let out = Command::new(d.join("bin/ks-fw"))
        .current_dir(&d)
        .env("CARGO", "/nonexistent/cargo-must-not-run")
        .env("KISEKI_DATA", &d)
        .args(common::modern_strs(&[
            "debug-run",
            TRIDENT,
            "--device",
            "main",
            "--dry-run",
        ]))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("saved image"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A package root for the saved-image tests: the configs (as `deployed`),
/// a firmware source ([`fake_source`]) and a `RELEASE`.
fn package(name: &str, release: &str) -> PathBuf {
    let d = deployed(name);
    fake_source(&d);
    std::fs::write(d.join("RELEASE"), release).unwrap();
    d
}

/// The firmware source id of the tree at `pkg`.
fn source_of(pkg: &Path) -> String {
    kiseki_fwbuild::source::compute(pkg).unwrap().id
}

/// `p` saved as if cargo had built `elf` (its bytes written to a file of
/// the test's).
fn save_as(pkg: &Path, p: &Plan, elf: &[u8]) -> Result<Vec<PathBuf>, String> {
    use kiseki_fwbuild::saved;
    let mut p = p.clone();
    p.elf = pkg.join("built.elf");
    std::fs::write(&p.elf, elf).unwrap();
    if p.uf2.is_some() {
        let to = pkg.join("built.uf2");
        std::fs::write(&to, b"uf2 of the build").unwrap();
        p.uf2 = Some(to);
    }
    let info = [
        "rustc 1.95.0 (test)".to_string(),
        "built-on test-host".to_string(),
    ];
    saved::save(
        pkg,
        &saved::release(pkg).unwrap(),
        &source_of(pkg),
        &info,
        &p,
    )
}

fn found(pkg: &Path, p: &Plan) -> kiseki_fwbuild::saved::Found {
    use kiseki_fwbuild::saved;
    saved::lookup(pkg, &saved::release(pkg).unwrap(), &source_of(pkg), p)
}

fn is_stale(f: &kiseki_fwbuild::saved::Found) -> bool {
    matches!(f, kiseki_fwbuild::saved::Found::Stale(..))
}

/// The release directory: the build date (YYYYMMDD) and the id of RELEASE.
#[test]
fn saved_images_are_per_release() {
    use kiseki_fwbuild::saved;
    let r = saved::release_of(RELEASE).unwrap();
    assert_eq!(r.dir, "20261214-abcd1234-ef567890");
    assert_eq!(r.id, "abcd1234-ef567890");
    let dirty = RELEASE.replace("ef567890", "ef567890-dirty");
    assert_eq!(
        saved::release_of(&dirty).unwrap().dir,
        "20261214-abcd1234-ef567890-dirty"
    );
    assert_eq!(saved::release_of("id x\n"), None);
    assert_eq!(saved::release_of("built 2026-12-14T00:00:00Z\n"), None);
    assert_eq!(saved::release_of("id x\nbuilt yesterday\n"), None);

    // Finding 1 (K-737 review): a new release unpacked over an old one
    // never takes the old one's images.
    let pkg = package("rel", RELEASE);
    let tool = plan_from(&pkg, &["flash", TRIDENT, "--device", "tool"]);
    let image = firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash));
    let files = save_as(&pkg, &tool, &image).unwrap();
    let want = pkg
        .join("firmware-builds/20261214-abcd1234-ef567890")
        .join(format!("btt-ebb36-v1.2-tool-{:016x}.elf", tool.build_hash));
    assert_eq!(files, std::slice::from_ref(&want));
    assert_eq!(
        saved::shown(&want),
        format!(
            "firmware-builds/20261214-abcd1234-ef567890/btt-ebb36-v1.2-tool-{:016x}.elf",
            tool.build_hash
        )
    );
    assert_eq!(found(&pkg, &tool), saved::Found::Hit(want.clone()));
    std::fs::write(
        pkg.join("RELEASE"),
        RELEASE
            .replace("abcd1234-ef567890", "11112222-33334444")
            .replace("2026-12-14", "2027-01-02"),
    )
    .unwrap();
    assert_eq!(found(&pkg, &tool), saved::Found::Nothing);
    // The same id packaged again the same day (K-785): the RELEASE text is
    // not in the key, the firmware source is. Same source: a hit.
    std::fs::write(pkg.join("RELEASE"), RELEASE.replace("10:00:00", "11:00:00")).unwrap();
    assert_eq!(found(&pkg, &tool), saved::Found::Hit(want.clone()));
    // An edited firmware source: a miss that says so.
    std::fs::write(pkg.join("fw/src.rs"), "// edited\n").unwrap();
    let f = found(&pkg, &tool);
    assert!(
        matches!(&f, saved::Found::Stale(_, why) if why.contains("built from firmware source")),
        "{f:?}"
    );
    let _ = std::fs::remove_dir_all(&pkg);
}

/// Saved images (user decision 2026-12-14; K-737 review findings 2, 4, 5):
/// a hit needs the whole key (release, options, cargo arguments), the files
/// it names and the ELF's own build hash; anything else is a miss that the
/// rebuild replaces.
#[test]
fn saved_images_need_the_whole_key() {
    use kiseki_fwbuild::saved::{self, Found};
    let pkg = package("key", RELEASE);
    let tool = plan_from(&pkg, &["flash", TRIDENT, "--device", "tool"]);
    let main = plan_from(&pkg, &["flash", TRIDENT, "--device", "main"]);
    let image = firmware_elf(tool.flash.app_start, 256, Some(tool.build_hash));
    // Miss: nothing saved yet, and firmware-builds/ not made by a lookup.
    assert_eq!(found(&pkg, &tool), Found::Nothing);
    assert!(!pkg.join("firmware-builds").exists());
    let files = save_as(&pkg, &tool, &image).unwrap();
    let elf = files[0].clone();
    let dir = elf.parent().unwrap().to_path_buf();
    // The image and its key, no temporary file left.
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let stem = kiseki_fwbuild::saved::file_stem(&tool);
    assert_eq!(names, [format!("{stem}.elf"), format!("{stem}.key")]);
    let key = std::fs::read_to_string(elf.with_extension("key")).unwrap();
    let source = format!(
        "kiseki saved image key 2\nsource {}\nboard btt-ebb36-v1.2\n",
        source_of(&pkg)
    );
    assert!(key.starts_with(&source), "{key}");
    assert!(
        key.contains("\nboard-file btt-ebb36-v1.2.board.kdl "),
        "{key}"
    );
    assert!(
        key.contains("\ninfo rustc 1.95.0 (test)\ninfo built-on test-host\nfile elf "),
        "{key}"
    );
    assert!(!key.contains("\nrelease"), "{key}");
    assert!(key.contains("\noption "), "{key}");
    assert!(key.contains("\ncargo-arg --features\n"), "{key}");
    assert!(!key.contains("KISEKI_FW_BUILD_OPTIONS"), "{key}");
    assert_eq!(found(&pkg, &tool), Found::Hit(elf.clone()));
    assert_eq!(found(&pkg, &main), Found::Nothing);

    // Finding 4: save refuses an ELF of another build (the shared target
    // file replaced by a concurrent build), and keeps the old pair.
    let other = firmware_elf(tool.flash.app_start, 256, Some(main.build_hash));
    let e = save_as(&pkg, &tool, &other).unwrap_err();
    assert!(e.contains("another build replaced it"), "{e}");
    // A key paired with another build's image (two saves interleaved): the
    // image is not the one the key names.
    let mut longer = image.clone();
    longer.extend_from_slice(&[0; 4]);
    std::fs::write(&elf, &longer).unwrap();
    let f = found(&pkg, &tool);
    assert!(
        matches!(&f, Found::Stale(_, why) if why.contains("not the one its key names")),
        "{f:?}"
    );
    // Finding 5: a corrupt saved image is a miss (rebuilt), not a refusal.
    std::fs::write(&elf, b"not an elf").unwrap();
    assert!(is_stale(&found(&pkg, &tool)));
    // No key (a save cut short before its key): a miss.
    save_as(&pkg, &tool, &image).unwrap();
    assert!(matches!(found(&pkg, &tool), Found::Hit(_)));
    std::fs::remove_file(elf.with_extension("key")).unwrap();
    assert!(is_stale(&found(&pkg, &tool)));
    // A key of a former format or foreign text: a miss, saying which.
    std::fs::write(elf.with_extension("key"), "something else\n").unwrap();
    let f = found(&pkg, &tool);
    assert!(
        matches!(&f, Found::Stale(_, why) if why == "not a saved-image key"),
        "{f:?}"
    );
    std::fs::write(
        elf.with_extension("key"),
        format!(
            "kiseki saved image key 1\nrelease id x\n{}",
            key.split_once("\nboard ").unwrap().1
        ),
    )
    .unwrap();
    let f = found(&pkg, &tool);
    assert!(
        matches!(&f, Found::Stale(_, why) if why.contains("key format 1, this one reads format 2")),
        "{f:?}"
    );
    // `info` lines are not compared: other ones (another compiler or
    // host) are still a hit.
    std::fs::write(
        elf.with_extension("key"),
        key.replace("info rustc 1.95.0 (test)", "info rustc 1.200.0 (other)")
            .replace(
                "info built-on test-host\n",
                "info built-on other\ninfo imported now\n",
            ),
    )
    .unwrap();
    assert_eq!(found(&pkg, &tool), Found::Hit(elf.clone()));
    assert_eq!(
        saved::built_with(&elf).as_deref(),
        Some("built with rustc 1.200.0 (other) on other, imported now")
    );
    // A compared line after the key's own: a miss naming it.
    std::fs::write(
        elf.with_extension("key"),
        key.replacen("\ninfo ", "\noption extra 1\ninfo ", 1),
    )
    .unwrap();
    let f = found(&pkg, &tool);
    assert!(
        matches!(&f, Found::Stale(_, why) if why.contains("a line this build has not: `option extra 1`")),
        "{f:?}"
    );
    // A board file of the chain edited (a comment: the board hash and the
    // build hash stay): a miss naming the file.
    let board = pkg.join("configs/boards/btt-ebb36-v1.2.board.kdl");
    let text = std::fs::read_to_string(&board).unwrap();
    std::fs::write(&board, format!("{text}// a comment\n")).unwrap();
    let edited = plan_from(&pkg, &["flash", TRIDENT, "--device", "tool"]);
    assert_eq!(edited.build_hash, tool.build_hash);
    let f = found(&pkg, &edited);
    assert!(
        matches!(&f, Found::Stale(_, why) if why == "the board file btt-ebb36-v1.2.board.kdl differs"),
        "{f:?}"
    );
    std::fs::write(&board, &text).unwrap();
    // The rebuild replaces the pair.
    save_as(&pkg, &tool, &image).unwrap();
    assert_eq!(found(&pkg, &tool), Found::Hit(elf.clone()));

    // Finding 2: options outside the build hash change the key.
    for set in ["opt-level=z", "size-budget-pct=100", "allow-placeholder=1"] {
        let p = plan_from(&pkg, &["flash", TRIDENT, "--device", "tool", "--set", set]);
        assert_eq!(saved::file_stem(&p), stem, "{set}");
        assert!(is_stale(&found(&pkg, &p)), "{set}");
    }
    let _ = std::fs::remove_dir_all(&pkg);
}

/// Finding 2: two configs that differ only in the device id (`link id=`,
/// compiled into the image) have one build hash and one file name, but not
/// one key: the second is rebuilt, and saving it replaces the first.
#[test]
fn a_saved_image_is_not_reused_for_another_device_id() {
    use kiseki_fwbuild::saved::{self, Found};
    let pkg = package("devid", RELEASE);
    let src =
        std::fs::read_to_string(pkg.join("configs/printers/ender3-skr-mini-eddy.kdl")).unwrap();
    assert!(src.contains("id=\"eddy\""));
    std::fs::write(pkg.join("configs/printers/a.kdl"), &src).unwrap();
    std::fs::write(
        pkg.join("configs/printers/b.kdl"),
        src.replace("id=\"eddy\"", "id=\"eddy2\""),
    )
    .unwrap();
    let a = plan_from(
        &pkg,
        &["flash", "configs/printers/a.kdl", "--device", "eddy"],
    );
    let b = plan_from(
        &pkg,
        &["flash", "configs/printers/b.kdl", "--device", "eddy"],
    );
    assert_ne!(a.options_text, b.options_text);
    assert_eq!(saved::file_stem(&a), saved::file_stem(&b));
    let image = firmware_elf(a.flash.app_start, 256, Some(a.build_hash));
    let files = save_as(&pkg, &a, &image).unwrap();
    // The RP2040's UF2 is saved beside the ELF and named in the key.
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(files[1].to_string_lossy().ends_with(".uf2"), "{files:?}");
    assert!(matches!(found(&pkg, &a), Found::Hit(_)));
    assert!(is_stale(&found(&pkg, &b)));
    save_as(&pkg, &b, &image).unwrap();
    assert!(matches!(found(&pkg, &b), Found::Hit(_)));
    assert!(is_stale(&found(&pkg, &a)));
    // A UF2 the key names is checked too.
    std::fs::write(&files[1], b"another uf2").unwrap();
    assert!(is_stale(&found(&pkg, &b)));
    let _ = std::fs::remove_dir_all(&pkg);
}

/// Finding 3: `--out DIR` on a saved-image hit copies the saved ELF as a
/// build copies its own, and makes its UF2 from it.
#[test]
fn out_copies_a_saved_image() {
    use kiseki_fwbuild::saved;
    let pkg = package("out", RELEASE);
    let a = plan_from(
        &pkg,
        &[
            "flash",
            "configs/printers/ender3-skr-mini-eddy.kdl",
            "--device",
            "eddy",
        ],
    );
    let image = firmware_elf(a.flash.app_start, 256, Some(a.build_hash));
    let files = save_as(&pkg, &a, &image).unwrap();
    let out = pkg.join("out");
    let copied = saved::copy_out(&files[0], &out, &a.copy_name).unwrap();
    assert_eq!(copied.len(), 2);
    assert_eq!(
        std::fs::read(out.join(format!("{}.elf", a.copy_name))).unwrap(),
        image
    );
    // The UF2 is made again from the saved ELF by this ks-fw, not copied
    // (K-785 review finding 5: kiseki-uf2 is outside the source id).
    assert_eq!(
        std::fs::read(out.join(format!("{}.uf2", a.copy_name))).unwrap(),
        kiseki_uf2::rp2040_uf2(&image).unwrap().0
    );
    let _ = std::fs::remove_dir_all(&pkg);
}

/// The plans of `config`'s devices as the tool makes them from `root`
/// with the fake cargo's target directory, each with its image staged for
/// the fake cargo. Returns (device, plan, image bytes).
/// Each device's image as the fake cargo links it (unstamped), and as the
/// build leaves it (stamped with its image id) for the checks.
fn stage(root: &Path, fake: &Path, config: &str, devices: &[&str]) -> Vec<(String, Plan, Vec<u8>)> {
    devices
        .iter()
        .map(|d| {
            let a = common::parse(&argv(&["build", config, "--device", d])).unwrap();
            let p = plan::plan(
                &a,
                &Where {
                    repo: root.to_path_buf(),
                    cwd: root.to_path_buf(),
                    target_dir: Some(fake.join("target")),
                },
            )
            .unwrap();
            let image = firmware_elf(p.flash.app_start, 256, Some(p.build_hash));
            let b = p
                .options_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            std::fs::write(fake.join(format!("{b}.elf")), &image).unwrap();
            std::fs::write(fake.join(format!("{b}.dest")), p.elf.display().to_string()).unwrap();
            // What the build leaves: the image with its id written (K-475).
            let mut image = image;
            kiseki_flash::image::stamp_image_id(&mut image).unwrap();
            (d.to_string(), p, image)
        })
        .collect()
}

fn ks_fw(exe: &Path, cwd: &Path, cargo: &Path, v: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(exe)
        .current_dir(cwd)
        .env("CARGO", cargo)
        .env("KISEKI_DATA", common::pkg::data_dir_for(exe))
        .env("NO_COLOR", "1")
        // the developer's own default printer config must not reach a line
        // that names no input (K-775)
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", cwd.join("no-xdg-config"))
        .args(common::modern_strs(v))
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// K-761, checkout: `build` of a printer config without --device is
/// refused before anything runs unless --out names a directory; with it,
/// every device is built in turn and saved there as a package saves its
/// images (name, `.key`), the key without release lines. `plan` and
/// `clippy` cover every device without --out; `flash` still needs --device.
#[test]
fn build_without_device_builds_every_device_in_a_checkout() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-every-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    // No --out: refused, cargo never asked (not even for metadata).
    let (code, text, err) = ks_fw(&exe, &root, &cargo, &["build", TRIDENT]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("give --out DIR"), "{err}");
    assert!(!fake.join("log").exists());
    // The config is read before the refusal: a missing file and a config
    // with nothing to build are reported as that, still without cargo.
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", "configs/printers/nonexist.kdl"],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no printer config"), "{err}");
    assert!(!err.contains("give --out"), "{err}");
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", "configs/sim/sovol-zero-sim.kdl"],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("has firmware to build"), "{err}");
    assert!(!fake.join("log").exists());
    let staged = stage(&root, &fake, TRIDENT, &["main", "tool"]);
    let out = fake.join("out");
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", TRIDENT, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let mut want = Vec::new();
    for (i, (d, p, image)) in staged.iter().enumerate() {
        let stem = kiseki_fwbuild::saved::file_stem(p);
        assert!(stem.contains(&format!("-{d}-")), "{stem}");
        assert!(
            text.contains(&format!(
                "device {d} ({} of 2): board {}",
                i + 1,
                p.board_id
            )),
            "{text}"
        );
        let elf = out.join(format!("{stem}.elf"));
        assert!(
            text.contains(&format!("saved: {}", elf.display())),
            "{text}"
        );
        assert_eq!(&std::fs::read(&elf).unwrap(), image, "{d}");
        let id = kiseki_flash::image::image_id(image).unwrap().unwrap();
        assert!(id.known().is_some(), "{d}");
        assert!(text.contains(&format!("image id: {id}")), "{text}");
        // The target ELF itself is stamped, replaced by a rename: no
        // temporary file is left beside it.
        assert_eq!(&std::fs::read(&p.elf).unwrap(), image, "{d}");
        let dir = names_in(p.elf.parent().unwrap());
        assert!(dir.iter().all(|n| !n.contains(".stamp-")), "{dir:?}");
        let key = std::fs::read_to_string(out.join(format!("{stem}.key"))).unwrap();
        assert!(
            key.starts_with("kiseki saved image key 2\nsource "),
            "{key}"
        );
        // The checkout's own firmware source.
        assert!(
            key.contains(&format!("\nsource {}\nboard ", source_of(&root))),
            "{key}"
        );
        assert!(key.contains(&format!("\ndevice {d}\n")), "{key}");
        want.push(format!("{stem}.elf"));
        want.push(format!("{stem}.key"));
    }
    want.sort();
    assert_eq!(names_in(&out), want);
    assert!(
        text.contains(&format!(
            "built 2 of 2 devices (main, tool) into {}",
            out.display()
        )),
        "{text}"
    );
    // A failed device stops the rest and says what was done before it.
    std::fs::remove_file(fake.join(format!(
        "{}.elf",
        staged[1].1.options_path.file_name().unwrap().to_string_lossy()
    )))
    .unwrap();
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", TRIDENT, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("device `tool`: cargo failed"), "{err}");
    assert!(err.contains("done before it: main"), "{err}");
    assert!(!err.contains("not built"), "{err}");
    // The first device failing says the rest were not built.
    let main_elf = fake.join(format!(
        "{}.elf",
        staged[0]
            .1
            .options_path
            .file_name()
            .unwrap()
            .to_string_lossy()
    ));
    let main_image = std::fs::read(&main_elf).unwrap();
    std::fs::remove_file(&main_elf).unwrap();
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", TRIDENT, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("device `main`: cargo failed"), "{err}");
    assert!(!err.contains("done before it"), "{err}");
    assert!(err.contains("not built: tool"), "{err}");
    std::fs::write(&main_elf, main_image).unwrap();
    // clippy: every device, nothing saved, no --out needed.
    std::fs::remove_file(fake.join("log")).unwrap();
    let (code, text, err) = ks_fw(&exe, &root, &cargo, &["clippy", TRIDENT]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    let log = std::fs::read_to_string(fake.join("log")).unwrap();
    assert_eq!(log.matches("clippy ").count(), 2, "{log}");
    assert!(
        text.contains("checked 2 of 2 devices (main, tool)"),
        "{text}"
    );
    // print: every device described.
    let (code, text, err) = ks_fw(&exe, &root, &cargo, &["plan", TRIDENT]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    for (d, p, _) in &staged {
        assert!(text.contains(&format!("device {d} (")), "{text}");
        assert!(text.contains(&format!("{:#018x}", p.build_hash)), "{text}");
    }
    // flash: every device too (K-735), so --out in a checkout.
    let (code, _, err) = ks_fw(&exe, &root, &cargo, &["flash", TRIDENT, "--dry-run"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("give --out DIR"), "{err}");
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-761: a build that leaves another build's image at the target path
/// (cargo exits 0 without writing) is refused by `save_in`, nothing of
/// that device saved; a `--device` build with --out saves one image.
#[test]
fn every_device_refuses_a_stale_image() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let staged = stage(&root, &fake, TRIDENT, &["main", "tool"]);
    let b = |i: usize| {
        staged[i]
            .1
            .options_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    // `tool`'s build writes nothing; the target path holds main's image.
    std::fs::write(fake.join(format!("{}.nocopy", b(1))), "").unwrap();
    std::fs::create_dir_all(staged[1].1.elf.parent().unwrap()).unwrap();
    std::fs::write(&staged[1].1.elf, &staged[0].2).unwrap();
    let out = fake.join("out");
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["build", TRIDENT, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("device `tool`:") && err.contains("carries build hash"),
        "{err}"
    );
    assert!(err.contains("done before it: main"), "{err}");
    let saved = names_in(&out);
    assert_eq!(saved.len(), 2, "{saved:?}");
    assert!(saved.iter().all(|n| n.contains("-main-")), "{saved:?}");
    // One device with --out: one image, named for the config and device.
    let _ = std::fs::remove_dir_all(&out);
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "build",
            TRIDENT,
            "--device",
            "main",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let names = names_in(&out);
    assert!(
        names.len() == 1 && names[0].ends_with("-main.elf"),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-761: a device with nothing to build (a simulated board) is skipped
/// with its reason; a config with none to build is refused.
#[test]
fn every_device_skips_simulated_ones() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-skip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["plan", "configs/sim/corexy-4z-ebb36.kdl"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(
        text.contains(
            "device main (1 of 2): skipped: device `main` is on board kiseki-sim-mainboard"
        ),
        "{text}"
    );
    assert!(
        text.contains("device tool (2 of 2): board btt-ebb36-v1.2"),
        "{text}"
    );
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["plan", "configs/sim/sovol-zero-sim.kdl"],
    );
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("has firmware to build"), "{err}");
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-761, release package: without --out every device's image is saved
/// under firmware-builds/<release>/ (and a later `flash --device` finds it); with
/// --out the images go to DIR only, keyed with the release, and nothing is
/// saved under firmware-builds/.
#[test]
fn build_without_device_in_a_package() {
    let pkg = release_package("every", Some(RELEASE));
    let exe = pkg.join("bin/ks-fw");
    let fake = pkg.join("fake");
    let cargo = fake_cargo(&fake);
    let staged = stage(&pkg, &fake, TRIDENT, &["main", "tool"]);
    // --out: only there.
    let out = pkg.join("out");
    let (code, text, err) = ks_fw(
        &exe,
        &pkg,
        &cargo,
        &["build", TRIDENT, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(!pkg.join("firmware-builds").exists(), "{text}");
    for (_, p, _) in &staged {
        let stem = kiseki_fwbuild::saved::file_stem(p);
        let key = std::fs::read_to_string(out.join(format!("{stem}.key"))).unwrap();
        assert!(
            key.contains(&format!("\nsource {}\n", source_of(&pkg))),
            "{key}"
        );
        assert!(key.contains("\ninfo release abcd1234-ef567890\n"), "{key}");
    }
    assert_eq!(names_in(&out).len(), 4);
    // No --out: the release's directory, found again by `flash`.
    let (code, text, err) = ks_fw(&exe, &pkg, &cargo, &["build", TRIDENT]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    let rel = kiseki_fwbuild::saved::release(&pkg).unwrap();
    for (d, p, _) in &staged {
        let elf = kiseki_fwbuild::saved::elf_path(&pkg, &rel, p);
        assert!(
            text.contains(&format!("saved: {}", kiseki_fwbuild::saved::shown(&elf))),
            "{text}"
        );
        assert!(
            matches!(found(&pkg, p), kiseki_fwbuild::saved::Found::Hit(_)),
            "{d}"
        );
    }
    assert!(
        text.contains("built 2 of 2 devices (main, tool) into"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&pkg);
}

/// K-853 review finding 4: a package whose cargo reports its default
/// `fw/target` builds in `$KISEKI_DATA/fw-target`: cargo is given that
/// directory, the options file is written under it, and the image is
/// found there.
#[test]
fn a_package_builds_in_the_data_directory() {
    let pkg = release_package("fwtarget", Some(RELEASE));
    let exe = pkg.join("bin/ks-fw");
    // The stand-in in `fw/`: its `metadata` names `<package>/fw/target`,
    // cargo's own default.
    let fake = pkg.join("fw");
    let cargo = fake_cargo(&fake);
    let data = common::pkg::data_dir_for(&exe);
    let moved = data.join(kiseki_fwbuild::run::PACKAGE_TARGET_DIR);
    let staged = stage(&pkg, &fake, ENDER, &["main"]);
    // `stage` planned with `fw/target`; the build goes to `moved`.
    let (_, p, _) = &staged[0];
    let rel = p.elf.strip_prefix(fake.join("target")).unwrap();
    let b = p.options_path.file_name().unwrap().to_string_lossy();
    std::fs::write(
        fake.join(format!("{b}.dest")),
        moved.join(rel).display().to_string(),
    )
    .unwrap();
    let out = pkg.join("out");
    let (code, text, err) = ks_fw(
        &exe,
        &pkg,
        &cargo,
        &[
            "build",
            ENDER,
            "--device",
            "main",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let log = std::fs::read_to_string(fake.join("target-log")).unwrap();
    assert!(log.contains(&format!("build {}", moved.display())), "{log}");
    let opts = std::fs::read_to_string(fake.join("log")).unwrap();
    assert!(
        opts.contains(&format!("build {}", moved.display())),
        "{opts}"
    );
    assert!(moved.join(rel).is_file());
    assert!(!fake.join("target").exists());
    let _ = std::fs::remove_dir_all(&pkg);
}

const ENDER: &str = "configs/printers/ender3-skr-mini-eddy.kdl";

/// K-735, checkout: `flash` of a printer config without --device needs
/// --out (refused before cargo runs); the flags that name one board and
/// --elf need --device; --dry-run prints every device's build and flash
/// plan, CAN devices first; a config with one device to write flashes it
/// as with --device, without --out.
#[test]
fn flash_without_device_refusals_and_dry_run() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-flash-every-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let out = fake.join("out");
    let o = out.to_str().unwrap();
    let (code, text, err) = ks_fw(&exe, &root, &cargo, &["flash", TRIDENT]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("`flash` without --device builds and flashes every device of")
            && err.contains("give --out DIR"),
        "{err}"
    );
    for (flags, named) in [
        (&["--port", "/dev/ttyACM0"][..], "--port is for one board"),
        (&["--probe", "1366:0101"][..], "--probe is for one board"),
        (&["--usb-path", "1-1"][..], "--usb-path is for one board"),
        (&["--uf2-dir", "/mnt"][..], "--uf2-dir is for one board"),
        (
            &["--katapult-uuid", "0123456789ab"][..],
            "--katapult-uuid is for one board",
        ),
        (
            &["--port", "/dev/x", "--probe", "1:2"][..],
            "--port, --probe are for one board",
        ),
        (&["--dead-board"][..], "--dead-board is for one board"),
        (
            &["--force-firmware-change"][..],
            "--force-firmware-change is for one board",
        ),
        (
            &["--allow-link-change"][..],
            "--allow-link-change is for one board",
        ),
        (
            &["--flash-method", "probe-rs"][..],
            "--flash-method is for one board",
        ),
    ] {
        let mut v = vec!["flash", TRIDENT, "--out", o];
        v.extend_from_slice(flags);
        let (code, _, err) = ks_fw(&exe, &root, &cargo, &v);
        assert_eq!(code, Some(1), "{v:?}: {err}");
        assert!(
            err.contains(named)
                && err.contains("give --device NAME")
                && err.contains("(main, tool)"),
            "{v:?}: {err}"
        );
    }
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["flash", TRIDENT, "--elf", "/nonexistent/x.elf"],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("--elf is for one board: give --device NAME"),
        "{err}"
    );
    assert!(!fake.join("log").exists(), "cargo ran");
    assert!(!out.exists());
    // --dry-run: every device's plans, the CAN toolhead first.
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["flash", TRIDENT, "--dry-run", "--out", o],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} in\n{text}"));
    assert!(at("device tool (1 of 2): board btt-ebb36-v1.2") < at("flash plan for tool"));
    assert!(at("flash plan for tool") < at("device main (2 of 2): board btt-manta-m8p-v2.0"));
    assert!(at("device main (2 of 2)") < at("flash plan for main"));
    assert!(
        text.contains(&format!(
            "built and saved as {}/btt-ebb36-v1.2-tool-",
            out.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("flash order: tool, main (CAN devices first"),
        "{text}"
    );
    // --can-interface goes to the CAN toolhead only; the USB main board
    // does not refuse it (K-735 delta review finding 1). Another
    // interface than the config's is still refused, for the toolhead.
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "flash",
            TRIDENT,
            "--dry-run",
            "--out",
            o,
            "--can-interface",
            "can0",
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(
        text.contains("flash order: tool, main (CAN devices first"),
        "{text}"
    );
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "flash",
            TRIDENT,
            "--dry-run",
            "--out",
            o,
            "--can-interface",
            "can9",
        ],
    );
    assert_eq!(code, Some(2), "{text}\n{err}");
    assert!(err.contains("device `tool`"), "{err}");
    let log = std::fs::read_to_string(fake.join("log")).unwrap_or_default();
    assert!(!log.contains("build "), "{log}");
    assert!(!out.exists());
    // One device to write (the other simulated): as with --device, no --out.
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["flash", "configs/sim/corexy-4z-ebb36.kdl", "--dry-run"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(text.contains("flash plan for tool"), "{text}");
    assert!(!text.contains("flash order"), "{text}");
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-735, checkout: every image is built and saved in --out before any
/// board is looked at; then every device is pre-checked before the first
/// write. With no board on this machine (hermetic paths) the first
/// pre-check refuses: exit 2, no device written, both named. A failed
/// build stops before any board is looked at.
#[test]
fn flash_without_device_builds_all_then_checks_all() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-flash-all-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let staged = stage(&root, &fake, ENDER, &["main", "eddy"]);
    let out = fake.join("out");
    let o = out.to_str().unwrap();
    let (code, text, err) =
        ks_fw_hermetic(&exe, &root, &cargo, &fake, &["flash", ENDER, "--out", o]);
    assert_eq!(code, Some(2), "{text}\n{err}");
    for (_, p, image) in &staged {
        let elf = out.join(format!("{}.elf", kiseki_fwbuild::saved::file_stem(p)));
        assert_eq!(&std::fs::read(&elf).unwrap(), image);
        assert!(
            text.contains(&format!("saved: {}", elf.display())),
            "{text}"
        );
    }
    let log = std::fs::read_to_string(fake.join("log")).unwrap();
    assert_eq!(log.matches("build ").count(), 2, "{log}");
    assert!(
        text.contains("Checking 2 devices before any is written: main, eddy"),
        "{text}"
    );
    assert!(
        err.contains("main: no Kiseki USB device `jv4d97r6md1r`"),
        "{err}"
    );
    assert!(err.contains("not written: main, eddy"), "{err}");
    assert_eq!(err.matches("No device was written.").count(), 1, "{err}");
    assert!(!text.contains("Flashing"), "{text}");
    // A failed build: the rest not built, no board looked at.
    std::fs::remove_file(fake.join(format!(
        "{}.elf",
        staged[1].1.options_path.file_name().unwrap().to_string_lossy()
    )))
    .unwrap();
    let (code, text, err) =
        ks_fw_hermetic(&exe, &root, &cargo, &fake, &["flash", ENDER, "--out", o]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("device `eddy`: cargo failed")
            && err.contains("built before it: main")
            && err.contains("no device was flashed"),
        "{err}"
    );
    assert!(!text.contains("Checking"), "{text}");
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-735 review finding 7: two devices of one chip share cargo's target
/// file, so each image is saved right after its own build; each saved
/// ELF is that device's build, not the last one's.
#[test]
fn flash_without_device_saves_each_build_of_one_chip_before_the_next() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-flash-chip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    // The Ender config with a second SKR Mini (same G0B1 chip as main).
    let text = std::fs::read_to_string(root.join(ENDER)).unwrap();
    // `../boards` of the config is where its boards are looked for.
    std::fs::create_dir_all(fake.join("printers")).unwrap();
    std::os::unix::fs::symlink(root.join("configs/boards"), fake.join("boards")).unwrap();
    let config = fake.join("printers/two-skr.kdl");
    std::fs::write(
        &config,
        text.replace(
            "device \"eddy\"",
            "device \"aux\" board=\"btt-skr-mini-e3-v3.0\" {\n    link \"usb\" id=\"aux1\"\n}\n\ndevice \"eddy\"",
        ),
    )
    .unwrap();
    let c = config.to_str().unwrap();
    let staged = stage(&root, &fake, c, &["main", "aux"]);
    assert_eq!(staged[0].1.elf, staged[1].1.elf, "one target file");
    assert_ne!(staged[0].2, staged[1].2);
    stage(&root, &fake, c, &["eddy"]);
    let out = fake.join("out");
    let o = out.to_str().unwrap();
    let (code, text, err) = ks_fw_hermetic(&exe, &root, &cargo, &fake, &["flash", c, "--out", o]);
    assert_eq!(code, Some(2), "{text}\n{err}");
    for (d, p, image) in &staged {
        let elf = out.join(format!("{}.elf", kiseki_fwbuild::saved::file_stem(p)));
        assert_eq!(&std::fs::read(&elf).unwrap(), image, "{d}");
    }
    assert!(
        text.contains("Checking 3 devices before any is written: main, aux, eddy"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&fake);
}

/// K-735, release package: without --out the images are staged under
/// firmware-builds/<release>/ and a saved image of exactly the build is used
/// (no cargo); then the pre-check refuses (no board here).
#[test]
fn flash_without_device_in_a_package_uses_saved_images() {
    let pkg = release_package("flash-every", Some(RELEASE));
    let exe = pkg.join("bin/ks-fw");
    let fake = pkg.join("fake");
    let cargo = fake_cargo(&fake);
    let staged = stage(&pkg, &fake, ENDER, &["main", "eddy"]);
    let (code, text, err) = ks_fw_hermetic(&exe, &pkg, &cargo, &fake, &["flash", ENDER]);
    assert_eq!(code, Some(2), "{text}\n{err}");
    for (d, p, _) in &staged {
        assert!(
            matches!(found(&pkg, p), kiseki_fwbuild::saved::Found::Hit(_)),
            "{d}"
        );
    }
    let builds = |log: &str| log.matches("build ").count();
    assert_eq!(
        builds(&std::fs::read_to_string(fake.join("log")).unwrap()),
        2
    );
    // Again: the saved images, no build.
    let (code, text, err) = ks_fw_hermetic(&exe, &pkg, &cargo, &fake, &["flash", ENDER]);
    assert_eq!(code, Some(2), "{text}\n{err}");
    assert_eq!(
        text.matches("using saved image firmware-builds/").count(),
        2,
        "{text}"
    );
    assert_eq!(
        builds(&std::fs::read_to_string(fake.join("log")).unwrap()),
        2
    );
    assert!(err.contains("No device was written."), "{err}");
    let _ = std::fs::remove_dir_all(&pkg);
}

/// `backup --out DIR/` and `restore` without --device cover every device:
/// `--dry-run` prints each plan in the run's order (the CAN toolhead
/// first); a restore with no pair for any device is refused; the flags
/// for one board need --device. Nothing is built.
#[test]
fn backup_and_restore_of_every_device_dry_run() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "kiseki-fwbuild-backup-every-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let dir = format!("{}/", fake.join("bk").display());
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["backup", "--config", TRIDENT, "--out", &dir, "--dry-run"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} in\n{text}"));
    assert!(at("backup plan for tool") < at("backup plan for main"));
    assert!(text.contains("bk/tool.bin"), "{text}");
    assert!(
        text.contains("Backup order: tool, main (CAN devices first"),
        "{text}"
    );
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["backup", "--config", TRIDENT, "--out", "x.bin"],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("--out DIR/"), "{err}");
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "backup",
            "--config",
            TRIDENT,
            "--out",
            &dir,
            "--port",
            "/dev/ttyACM0",
        ],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("--port is for one board"), "{err}");
    std::fs::create_dir_all(fake.join("empty")).unwrap();
    let empty = fake.join("empty");
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "restore",
            "--config",
            TRIDENT,
            empty.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no backup to restore"), "{err}");
    // a half pair in DIR is refused (its partner missing), not skipped
    std::fs::write(empty.join("main.backup.kdl"), "").unwrap();
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "restore",
            "--config",
            TRIDENT,
            empty.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert_ne!(code, Some(0), "{err}");
    assert!(err.contains("partner"), "{err}");
    // neither form of `backup --out DIR/ --dry-run` creates DIR
    assert!(!fake.join("bk").exists());
    let one = format!("{}/", fake.join("bk1").display());
    let (code, text, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &[
            "backup",
            "--config",
            TRIDENT,
            "--device",
            "main",
            "--out",
            &one,
            "--dry-run",
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(text.contains("bk1/main.bin"), "{text}");
    assert!(!fake.join("bk1").exists());
    assert!(!fake.join("log").exists(), "cargo ran");
}

/// `flash` of a config with an RP2040 on CAN: that device is skipped by
/// name, with how to flash it by hand at the start and as the last thing
/// said, and the others are planned; named with `--device`, or alone in
/// the config, it is refused. `build` and `plan` cover it.
#[test]
fn flash_of_every_device_leaves_out_an_rp2040_on_can() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_ks-fw"));
    let root = repo();
    let fake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-fwbuild-by-hand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fake);
    let cargo = fake_cargo(&fake);
    let device = |name: &str, board: &str, link: &str| {
        format!("device \"{name}\" board=\"{board}\" {{ link {link} id=\"{name}\"; }}\n")
    };
    let rp = device("rp", "mellow-fly-sht36-v3", "\"can\" interface=\"can0\"");
    let ebb = device("tool", "btt-ebb36-v1.2", "\"can\" interface=\"can0\"");
    let manta = device("main", "btt-manta-m8p-v2.0", "\"usb\"");
    let config = |name: &str, devices: &[&String]| {
        let p = fake.join(name);
        let text: String = devices.iter().map(|d| d.as_str()).collect();
        std::fs::write(&p, format!("format-version 1\n{text}")).unwrap();
        p.to_str().unwrap().to_string()
    };
    let boards = root.join("configs/boards").display().to_string();
    let out = fake.join("out");
    let o = out.to_str().unwrap();
    for (name, devices, order) in [
        ("three.kdl", &[&manta, &rp, &ebb][..], "tool, main"),
        ("two.kdl", &[&rp, &ebb][..], "tool"),
    ] {
        let c = config(name, devices);
        let (code, text, err) = ks_fw(
            &exe,
            &root,
            &cargo,
            &[
                "flash",
                "--config",
                &c,
                "--board-dir",
                &boards,
                "--out",
                o,
                "--dry-run",
            ],
        );
        assert_eq!(code, Some(0), "{text}\n{err}");
        assert!(text.contains("device rp: skipped: "), "{text}");
        assert!(text.contains(&format!("flash order: {order} (")), "{text}");
        assert!(!text.contains("flash plan for rp"), "{text}");
        let last = err.trim_end().lines().last().unwrap_or_default();
        assert!(
            last.contains("rp was not flashed") && last.contains("hold BOOT"),
            "{err}"
        );
        // Named, it is refused; `plan` has it.
        let one = [
            "flash",
            "--config",
            &c,
            "--board-dir",
            &boards,
            "--device",
            "rp",
            "--dry-run",
        ];
        let (code, _, err) = ks_fw(&exe, &root, &cargo, &one);
        assert_eq!(code, Some(2), "{err}");
        assert!(err.contains("an RP2040 is not flashed over CAN"), "{err}");
        let (code, text, err) = ks_fw(
            &exe,
            &root,
            &cargo,
            &["plan", "--config", &c, "--board-dir", &boards],
        );
        assert_eq!(code, Some(0), "{text}\n{err}");
        assert!(text.contains(": board mellow-fly-sht36-v3"), "{text}");
        assert!(!text.contains("skipped"), "{text}");
    }
    let c = config("alone.kdl", &[&rp]);
    let (code, _, err) = ks_fw(
        &exe,
        &root,
        &cargo,
        &["flash", "--config", &c, "--board-dir", &boards, "--dry-run"],
    );
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("BOOT"), "{err}");
    let _ = std::fs::remove_dir_all(&fake);
}
