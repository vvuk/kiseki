// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Firmware built on another machine (K-786): `build-request` on a printer package, `build` of the
//! request zip on a desktop package, `import` of the images zip, and
//! `flash` of the imported images without cargo; the refusals of each
//! step. The builds use a cargo stand-in, except
//! [`a_custom_board_file_travels_and_builds_with_its_build_hash`], which
//! runs the real firmware build (slow list).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::pkg::*;
use kiseki_fwbuild::bundle::{self, Image, Images, Request};
use kiseki_fwbuild::plan::{self, Plan, Where};
use kiseki_fwbuild::remote::{self, Outcome};
use kiseki_fwbuild::saved;
use std::path::{Path, PathBuf};
use std::process::Command;

const ENDER: &str = "configs/printers/ender3-skr-mini-eddy.kdl";
const NO_CARGO: &str = "/nonexistent/cargo-must-not-run";
const DESK_RELEASE: &str = "id       desk0001-00000000\ntarget   x86_64-unknown-linux-gnu\nbuilt    2026-12-15T08:00:00Z\nvendored no\n";

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `ks-fw` as `common::pkg::ks_fw_hermetic` runs it, the arguments as given (the
/// positional request zip of `build` is not an old-spelling INPUT).
fn ks(
    exe: &Path,
    cwd: &Path,
    cargo: &Path,
    fake: &Path,
    v: &[&str],
) -> (Option<i32>, String, String) {
    ks_env(exe, cwd, cargo, fake, None, v)
}

/// [`ks`] with `KISEKI_TOKEN` set to `token` (`None`: removed).
fn ks_env(
    exe: &Path,
    cwd: &Path,
    cargo: &Path,
    fake: &Path,
    token: Option<&str>,
    v: &[&str],
) -> (Option<i32>, String, String) {
    for d in ["by-id", "sys", "locks"] {
        std::fs::create_dir_all(fake.join(d)).unwrap();
    }
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(fake.join("locks"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut c = Command::new(exe);
    match token {
        Some(t) => c.env("KISEKI_TOKEN", t),
        None => c.env_remove("KISEKI_TOKEN"),
    };
    let out = c
        .current_dir(cwd)
        .env("CARGO", cargo)
        .env("KISEKI_DATA", common::pkg::data_dir_for(exe))
        .env("NO_COLOR", "1")
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", cwd.join("no-xdg-config"))
        .env("KISEKI_LOCK_DIR", fake.join("locks"))
        .env("KISEKI_TEST_BY_ID_DIR", fake.join("by-id"))
        .env("KISEKI_TEST_SYS_DIR", fake.join("sys"))
        .stdin(std::process::Stdio::null())
        .args(v)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The desktop's stand-in builds of a request: each device's plan as the
/// desktop makes it, its image staged for the fake cargo in `fake`.
fn stage_request(desk: &Path, fake: &Path, zip: &Path) -> Vec<(String, Plan)> {
    let req = Request::parse(&bundle::read(zip).unwrap()).unwrap();
    let at = Where {
        repo: desk.to_path_buf(),
        cwd: desk.to_path_buf(),
        target_dir: Some(fake.join("target")),
    };
    let source = kiseki_fwbuild::source::compute(desk).unwrap().id;
    remote::plan_request(&req, &source, "desk", &at)
        .unwrap()
        .into_iter()
        .map(|dp| {
            let p = dp.plan;
            let image = firmware_elf(p.flash.app_start, 256, Some(p.build_hash));
            let b = p
                .options_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            std::fs::write(fake.join(format!("{b}.elf")), image).unwrap();
            std::fs::write(fake.join(format!("{b}.dest")), p.elf.display().to_string()).unwrap();
            (dp.device, p)
        })
        .collect()
}

/// The whole way on one machine, two release packages of one firmware
/// source: the printer's request (no cargo), the desktop's build of it
/// (found by content under a name that is not `.zip`), the printer's
/// import, then `flash --dry-run` on the printer uses both images with no
/// cargo; with them gone it refuses, saying how to build elsewhere.
#[test]
fn round_trip_on_one_machine_flashes_without_cargo() {
    let printer = release_package("rt-printer", Some(RELEASE));
    let desk = release_package("rt-desk", Some(DESK_RELEASE));
    let pfake = printer.join("fake");
    let dfake = desk.join("fake");
    std::fs::create_dir_all(&pfake).unwrap();
    let cargo = fake_cargo(&dfake);
    let p = |v: &[&str]| {
        ks(
            &printer.join("bin/ks-fw"),
            &printer,
            Path::new(NO_CARGO),
            &pfake,
            v,
        )
    };
    // The printer: plans only.
    let (code, text, err) = p(&["build-request", "--config", ENDER, "--out", "req.zip"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    for want in [
        "device main (1 of 2): board btt-skr-mini-e3-v3.0",
        "device eddy (2 of 2)",
        "wrote ",
        "ks-fw build req.zip --out images.zip",
        "ks-fw import images.zip",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    // The desktop: a name that says nothing.
    std::fs::copy(printer.join("req.zip"), desk.join("from-printer.data")).unwrap();
    let staged = stage_request(&desk, &dfake, &desk.join("from-printer.data"));
    assert_eq!(staged.len(), 2);
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", "from-printer.data", "--out", "images.zip"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(
        text.contains("wrote ") && text.contains("2 images"),
        "{text}"
    );
    assert!(
        !desk.join("firmware-builds").exists(),
        "the desktop saves nothing of a request"
    );
    // The desktop's board option points at its own copy of the boards;
    // the images carry the printer's keys.
    let images = Images::parse(&bundle::read(&desk.join("images.zip")).unwrap()).unwrap();
    assert_eq!(images.release, "desk0001-00000000");
    for i in &images.images {
        assert!(i.key.contains("\noption board \"btt-"), "{}", i.key);
        assert!(
            i.key.contains("\ninfo release desk0001-00000000\n"),
            "{}",
            i.key
        );
    }
    // The printer: import, then flash with no cargo.
    std::fs::copy(desk.join("images.zip"), printer.join("images.zip")).unwrap();
    let (code, text, err) = p(&["import", "images.zip"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    for (_, pl) in &staged {
        assert!(
            text.contains(&format!("stored: {}", saved::file_stem(pl))),
            "{text}"
        );
    }
    let (code, text, err) = p(&["flash", "--config", ENDER, "--dry-run"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert_eq!(
        text.matches("using saved image firmware-builds/").count(),
        2,
        "{text}"
    );
    assert!(text.contains(", imported 20"), "{text}");
    // Another import of the same zip replaces them: still hits.
    let (code, _, err) = p(&["import", "images.zip"]);
    assert_eq!(code, Some(0), "{err}");
    // K-786 review finding 5: with no cargo, --force-rebuild and (every
    // device) --out say that the flag builds, not that nothing is saved.
    for (flag, want) in [
        (
            &["--force-rebuild"][..],
            "with --force-rebuild always builds",
        ),
        (&["--out", "outdir"][..], "with --out DIR always builds"),
    ] {
        let mut v = vec!["flash", "--config", ENDER, "--dry-run"];
        v.extend(flag);
        let (code, text, err) = p(&v);
        assert_eq!(code, Some(1), "{text}\n{err}");
        assert!(err.contains(want), "{want}:\n{err}");
        assert!(err.contains("there is no Rust toolchain here"), "{err}");
        assert!(!err.contains("no saved image of this build"), "{err}");
    }
    let (code, text, err) = p(&[
        "flash",
        "--config",
        ENDER,
        "--device",
        "main",
        "--dry-run",
        "--force-rebuild",
    ]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("with --force-rebuild always builds"), "{err}");
    assert!(!err.contains("cannot run cargo"), "{err}");
    // Gone: refused before anything, both devices named.
    std::fs::remove_dir_all(printer.join("firmware-builds")).unwrap();
    let (code, text, err) = p(&["flash", "--config", ENDER, "--dry-run"]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("no saved image of this build (device main"),
        "{err}"
    );
    assert!(
        err.contains("no saved image of this build (device eddy"),
        "{err}"
    );
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    // K-786 review finding 8: a bare `$CARGO` is looked up in PATH, as
    // the command that runs it does: found, cargo is asked (no refusal);
    // not found, the refusal.
    let bin = printer.join("cargo-bin");
    let fake = fake_cargo(&bin);
    std::fs::rename(&fake, bin.join("kiseki-test-cargo")).unwrap();
    let bare = |cargo: &str| {
        let out = Command::new(printer.join("bin/ks-fw"))
            .current_dir(&printer)
            .env("CARGO", cargo)
            .env("KISEKI_DATA", &printer)
            .env("PATH", &bin)
            .env("NO_COLOR", "1")
            .env_remove("KISEKI_CONFIG")
            .env("XDG_CONFIG_HOME", printer.join("no-xdg-config"))
            .env("KISEKI_LOCK_DIR", pfake.join("locks"))
            .env("KISEKI_TEST_BY_ID_DIR", pfake.join("by-id"))
            .env("KISEKI_TEST_SYS_DIR", pfake.join("sys"))
            .args(["flash", "--config", ENDER, "--dry-run"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let err = bare("kiseki-test-cargo");
    assert!(!err.contains("there is no Rust toolchain here"), "{err}");
    let log = std::fs::read_to_string(bin.join("log")).unwrap();
    assert!(log.starts_with("metadata"), "{log}");
    let err = bare("kiseki-no-such-cargo");
    assert!(err.contains("there is no Rust toolchain here"), "{err}");
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}

/// A request from another firmware source is refused before cargo is
/// asked anything, naming both ids and releases.
#[test]
fn a_request_from_another_source_is_refused() {
    let printer = release_package("os-printer", Some(RELEASE));
    let desk = release_package("os-desk", Some(DESK_RELEASE));
    std::fs::write(desk.join("fw/src.rs"), "// another firmware\n").unwrap();
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    let (code, text, err) = ks(
        &printer.join("bin/ks-fw"),
        &printer,
        Path::new(NO_CARGO),
        &printer.join("fake"),
        &[
            "build-request",
            "--config",
            ENDER,
            "--device",
            "main",
            "--out",
            "req.zip",
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert!(
        text.contains("1 device of ender3-skr-mini-eddy.kdl"),
        "{text}"
    );
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", s(&printer.join("req.zip")), "--out", "images.zip"],
    );
    assert_eq!(code, Some(1), "{text}\n{err}");
    let theirs = kiseki_fwbuild::source::compute(&printer).unwrap().id;
    let ours = kiseki_fwbuild::source::compute(&desk).unwrap().id;
    assert_ne!(theirs, ours);
    for want in [
        format!(
            "the request is for firmware source {theirs} (release abcd1234-ef567890 on the printer)"
        ),
        format!("this ks-fw has {ours} (release desk0001-00000000)"),
    ] {
        assert!(err.contains(&want), "{want}:\n{err}");
    }
    assert!(!dfake.join("log").exists(), "cargo was run");
    assert!(!desk.join("images.zip").exists());
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}

/// The wrong zip for a command, `import` in a checkout, and the flags a
/// request build does not take.
#[test]
fn the_commands_refuse_the_wrong_zip_and_place() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-remote-wrong-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = "0".repeat(64);
    let images = Images {
        source: source.clone(),
        release: "r".into(),
        images: vec![Image {
            stem: "b-main-0000000000000001".into(),
            key: "kiseki saved image key 2\n".into(),
            elf: vec![1],
            uf2: None,
        }],
    };
    bundle::write_file(&dir.join("images.zip"), &images.to_zip().unwrap()).unwrap();
    let key = format!(
        "kiseki saved image key 2\nsource {source}\nboard-file b.board.kdl 1 {}\n",
        bundle::hex_digest(b"x")
    );
    let req = Request {
        source,
        release: "r".into(),
        config: "p.kdl".into(),
        devices: vec![bundle::RequestDevice {
            stem: "b-main-0000000000000001".into(),
            device: "main".into(),
            key,
        }],
        skipped: vec![],
        boards: [(
            format!("{}/b.board.kdl", bundle::hex_digest(b"x")),
            b"x".to_vec(),
        )]
        .into_iter()
        .collect(),
    };
    bundle::write_file(&dir.join("req.zip"), &req.to_zip().unwrap()).unwrap();
    let run = |v: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ks-fw"))
            .current_dir(&dir)
            .env("CARGO", NO_CARGO)
            .env("NO_COLOR", "1")
            .env_remove("KISEKI_CONFIG")
            .env("XDG_CONFIG_HOME", dir.join("no-xdg"))
            .args(v)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, err) = run(&["import", "req.zip"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("req.zip is a build request"), "{err}");
    let (code, err) = run(&["build", "images.zip", "--out", "x.zip"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("images.zip is an images zip"), "{err}");
    let (code, err) = run(&["import", "images.zip"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("runs from a checkout"), "{err}");
    let (code, err) = run(&["build", "req.zip"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("give --out FILE"), "{err}");
    let (code, err) = run(&["build", "req.zip", "--out", "x.zip", "--device", "main"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("--device cannot be given with it"), "{err}");
    let (code, err) = run(&[
        "build-request",
        "--board",
        "btt-skr-mini-e3-v3.0",
        "--out",
        "r.zip",
    ]);
    assert_eq!(code, Some(1));
    assert!(
        err.contains("build-request takes a printer config"),
        "{err}"
    );
    // A file that is not a zip stays a stray positional.
    std::fs::write(dir.join("notes.zip"), "text").unwrap();
    let (code, err) = run(&["build", "notes.zip", "--out", "x.zip"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("no positional INPUT"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The image of `p` with the plan's key in a package of source `source`:
/// what a desktop's images zip holds for it.
fn image_for(source: &str, p: &Plan, elf: Vec<u8>) -> Image {
    let files: Vec<(&str, Vec<u8>)> = vec![("elf", elf.clone())];
    // The desktop's key claims an import of its own (K-786 review finding
    // 4): `import` drops those lines and writes its own.
    let head = saved::with_info(
        saved::key(source, p).unwrap(),
        &[
            "imported 2020-01-01T00:00:00Z".into(),
            "rustc 1.95.0 (test)".into(),
            "origin trusted-desktop".into(),
        ],
    );
    Image {
        stem: saved::file_stem(p),
        key: saved::key_text(&head, &files),
        elf,
        uf2: None,
    }
}

/// Each check of `import` on one image: the refused ones are named with
/// why, the good one stored with the extra `info` lines; nothing of a
/// refused image is written.
#[test]
fn import_checks_every_image() {
    let pkg = release_package("import", Some(RELEASE));
    let source = kiseki_fwbuild::source::compute(&pkg).unwrap().id;
    let a = common::parse(&[
        "build".into(),
        ENDER.into(),
        "--device".into(),
        "main".into(),
    ])
    .unwrap();
    let p = plan::plan(
        &a,
        &Where {
            repo: pkg.clone(),
            cwd: pkg.clone(),
            target_dir: None,
        },
    )
    .unwrap();
    let elf = firmware_elf(p.flash.app_start, 256, Some(p.build_hash));
    let good = image_for(&source, &p, elf.clone());
    let dir = pkg.join("store");
    let one = |img: Image| {
        let images = Images {
            source: source.clone(),
            release: "desk".into(),
            images: vec![img],
        };
        let out = remote::import(
            &dir,
            &source,
            "abcd1234-ef567890",
            &images,
            &["imported now".into(), "origin test".into()],
        );
        out.into_iter().next().unwrap()
    };
    let refused = |img: Image, want: &str| match one(img) {
        Outcome::Refused(_, why) => assert!(why.contains(want), "{want}: {why}"),
        o => panic!("{want}: {o}"),
    };
    let other = "f".repeat(64);
    refused(
        Image {
            key: good.key.replace(&source, &other),
            ..good.clone()
        },
        &format!(
            "built from firmware source {other} (release desk); this ks-fw has {source} (release abcd1234-ef567890)"
        ),
    );
    let mut tampered = elf.clone();
    tampered[100] ^= 1;
    refused(
        Image {
            elf: tampered,
            ..good.clone()
        },
        "the elf file is not the one its key names",
    );
    let wrong = firmware_elf(p.flash.app_start, 256, Some(p.build_hash ^ 1));
    let mut w = image_for(&source, &p, wrong);
    w.stem = good.stem.clone();
    refused(w, "the ELF carries build hash");
    refused(
        Image {
            stem: "x-main-0000000000000001".into(),
            ..good.clone()
        },
        "its key is for",
    );
    refused(
        Image {
            key: good.key.replace("image key 2", "image key 1"),
            ..good.clone()
        },
        "key format 1; this ks-fw reads format 2",
    );
    refused(
        Image {
            uf2: Some(vec![1, 2]),
            ..good.clone()
        },
        "a UF2 its key does not name",
    );
    refused(
        Image {
            key: good.key.replace(
                "info rustc 1.95.0 (test)\n",
                "info rustc 1.95.0 (test)\nprofile x\n",
            ),
            ..good.clone()
        },
        "out of order",
    );
    assert!(!dir.exists(), "a refused image wrote something");
    assert_eq!(one(good.clone()), Outcome::Stored(good.stem.clone()));
    let key = std::fs::read_to_string(dir.join(format!("{}.key", good.stem))).unwrap();
    assert!(!key.contains("2020-01-01"), "{key}");
    assert!(!key.contains("trusted-desktop"), "{key}");
    assert_eq!(
        saved::built_with(&dir.join(format!("{}.elf", good.stem))).as_deref(),
        Some("built with rustc 1.95.0 (test), imported now, test")
    );
    assert!(
        key.ends_with(&format!(
            "info rustc 1.95.0 (test)\ninfo imported now\ninfo origin test\n{}",
            saved::file_line("elf", &elf)
        )),
        "{key}"
    );
    // As `flash` sees it: a hit.
    let r = saved::release(&pkg).unwrap();
    std::fs::create_dir_all(saved::dir(&pkg, &r).parent().unwrap()).unwrap();
    std::fs::rename(&dir, saved::dir(&pkg, &r)).unwrap();
    assert!(matches!(
        saved::lookup(&pkg, &r, &source, &p),
        saved::Found::Hit(_)
    ));
    let _ = std::fs::remove_dir_all(&pkg);
}

/// A tree with a printer config whose main board is a board file of its
/// own, `my-skr`, based on a copy of the SKR Mini E3 V3.0 beside it (both
/// outside `configs/`).
fn custom_board_tree(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kiseki-remote-{name}-{}", std::process::id()));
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
    std::fs::write(
        d.join("boards/my-skr.board.kdl"),
        "format-version 1\nbased-on \"btt-skr-mini-e3-v3.0\"\nboard {\n    name \"My SKR\"\n    vendor \"Me\"\n    revision \"1\"\n}\n",
    )
    .unwrap();
    let config = std::fs::read_to_string(repo().join(ENDER))
        .unwrap()
        .replace("board=\"btt-skr-mini-e3-v3.0\"", "board=\"my-skr\"");
    std::fs::write(d.join("printer.kdl"), config).unwrap();
    std::fs::canonicalize(d).unwrap()
}

/// A board file outside `configs/` and its `based-on` base travel in the
/// request; the desktop writes both to one directory of its own, and its
/// plan has the request's build hash and key but for the `board` option
/// line. A request whose key the desktop plans differently is refused.
#[test]
fn a_custom_board_chain_travels_and_plans_to_the_same_key() {
    let d = custom_board_tree("chain");
    let root = repo();
    let a = common::parse(&[
        "build".into(),
        s(&d.join("printer.kdl")).into(),
        "--device".into(),
        "main".into(),
    ])
    .unwrap();
    let p = plan::plan(
        &a,
        &Where {
            repo: root.clone(),
            cwd: d.clone(),
            target_dir: None,
        },
    )
    .unwrap();
    assert_eq!(p.board_id, "my-skr");
    let source = "a".repeat(64);
    let req = remote::make_request(
        &[("main".into(), Ok(p.clone()))],
        &source,
        "checkout",
        "printer.kdl",
    )
    .unwrap();
    assert_eq!(req.boards.len(), 2, "{:?}", req.boards.keys());
    let req = Request::parse(&bundle::read_bytes(&req.to_zip().unwrap()).unwrap()).unwrap();
    let target = d.join("target");
    let at = Where {
        repo: root.clone(),
        cwd: d.clone(),
        target_dir: Some(target.clone()),
    };
    let dps = remote::plan_request(&req, &source, "here", &at).unwrap();
    let dp = &dps[0];
    assert_eq!(dp.plan.build_hash, p.build_hash);
    let copy = dp.plan.board_file.clone();
    assert!(
        copy.starts_with(remote::request_boards_dir(&target)),
        "{}",
        copy.display()
    );
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(d.join("boards/my-skr.board.kdl")).unwrap()
    );
    assert!(
        copy.with_file_name("btt-skr-mini-e3-v3.0.board.kdl")
            .is_file()
    );
    let ours = saved::key(&source, &dp.plan).unwrap();
    let diff: Vec<(&str, &str)> = ours
        .lines()
        .zip(req.devices[0].key.lines())
        .filter(|(x, y)| x != y)
        .collect();
    assert_eq!(diff.len(), 1, "{diff:?}");
    assert!(
        diff[0].0.starts_with("option board ") && diff[0].1.starts_with("option board "),
        "{diff:?}"
    );
    // A key this ks-fw plans differently: refused before cargo.
    let mut bad = req.clone();
    bad.devices[0].key = bad.devices[0]
        .key
        .replace("option log \"on\"", "option log \"off\"");
    let e = remote::plan_request(&bad, &source, "here", &at).unwrap_err();
    assert!(e.contains("plans the request differently"), "{e}");
    // Another source: refused.
    let e = remote::plan_request(&req, &"b".repeat(64), "here", &at).unwrap_err();
    assert!(e.contains("the request is for firmware source aaaa"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

/// The real firmware build of a request (slow list): a board file outside
/// `configs/` with a `based-on` base, requested by the checkout's ks-fw
/// and built from the zip by real cargo; the image carries the request's
/// build hash. It holds the lock of `scripts/check-fw.sh` on the images in
/// `fw/target`: the gate runs both at once, and this build could replace the
/// ELF that script is about to check.
#[test]
fn a_custom_board_file_travels_and_builds_with_its_build_hash() {
    let target = repo().join("fw/target");
    std::fs::create_dir_all(&target).unwrap();
    let images = std::fs::File::create(target.join(".images.lock")).unwrap();
    images.lock().unwrap();
    let d = custom_board_tree("real");
    let run = |v: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ks-fw"))
            .current_dir(&d)
            .env("NO_COLOR", "1")
            .env_remove("KISEKI_CONFIG")
            .env("XDG_CONFIG_HOME", d.join("no-xdg"))
            .args(v)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, text, err) = run(&[
        "build-request",
        "--config",
        "printer.kdl",
        "--device",
        "main",
        "--out",
        "req.zip",
    ]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    let (code, text, err) = run(&["build", "req.zip", "--out", "images.zip"]);
    assert_eq!(code, Some(0), "{text}\n{err}");
    let req = Request::parse(&bundle::read(&d.join("req.zip")).unwrap()).unwrap();
    let images = Images::parse(&bundle::read(&d.join("images.zip")).unwrap()).unwrap();
    let want = bundle::key_field(&req.devices[0].key, "build-hash").unwrap();
    let img = &images.images[0];
    assert!(img.key.starts_with(&req.devices[0].key), "{}", img.key);
    let h = kiseki_flash::image::build_hash(&img.elf).unwrap();
    assert_eq!(format!("{h:#018x}"), want);
    let _ = std::fs::remove_dir_all(&d);
}

/// The daemon's firmware paths with this crate's real `ks-fw` in a
/// printer package (K-788): `GET /api/firmware/request` answers a zip
/// `ks-fw` reads as the request of the daemon's config; the desktop builds
/// it (cargo stand-in); `PUT /api/firmware/images` hands the images zip to
/// the package's `ks-fw import`, which stores both images under `firmware-builds/`
/// with the daemon's origin; nothing stays staged; `flash` then uses them
/// with no cargo.
#[test]
fn the_daemon_serves_the_request_and_imports_the_images() {
    use std::io::{Read as _, Write as _};
    let printer = release_package("dm-printer", Some(RELEASE));
    let desk = release_package("dm-desk", Some(DESK_RELEASE));
    let (pfake, dfake) = (printer.join("fake"), desk.join("fake"));
    std::fs::create_dir_all(&pfake).unwrap();
    let cargo = fake_cargo(&dfake);
    let rig = DaemonRig::start(&printer, "127.0.0.1:0", None, true);
    let (srv, daemon, staging) = (rig.srv, rig.daemon, rig.staging.unwrap());
    let http = |head: &str, body: &[u8]| -> (u16, Vec<u8>) {
        let mut s = std::net::TcpStream::connect(srv.tcp_addr().unwrap()).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(60)))
            .unwrap();
        s.write_all(head.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let code = String::from_utf8_lossy(&out[..end])
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        (code, out[end..].to_vec())
    };
    // The printer's request, through the daemon.
    let (code, zip) = http("GET /api/firmware/request HTTP/1.1\r\nHost: x\r\n\r\n", b"");
    assert_eq!(code, 200, "{}", String::from_utf8_lossy(&zip));
    std::fs::write(desk.join("req.zip"), &zip).unwrap();
    let req = Request::parse(&bundle::read(&desk.join("req.zip")).unwrap()).unwrap();
    assert_eq!(req.config, "ender3-skr-mini-eddy.kdl");
    assert_eq!(req.devices.len(), 2);
    assert!(std::fs::read_dir(&staging).unwrap().next().is_none());
    // The desktop builds it.
    let staged = stage_request(&desk, &dfake, &desk.join("req.zip"));
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", "req.zip", "--out", "images.zip"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    // The upload, through the daemon.
    let images = std::fs::read(desk.join("images.zip")).unwrap();
    let (code, body) = http(
        &format!(
            "PUT /api/firmware/images HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            images.len()
        ),
        &images,
    );
    let body = String::from_utf8_lossy(&body).into_owned();
    assert_eq!(code, 200, "{body}");
    let imp: kiseki_api::FirmwareImport = serde_json::from_str(&body).unwrap();
    let mut want: Vec<String> = staged.iter().map(|(_, p)| saved::file_stem(p)).collect();
    let mut got = imp.stored.clone();
    want.sort();
    got.sort();
    assert_eq!(got, want, "{body}");
    assert!(imp.refused.is_empty() && imp.tool.exit == Some(0), "{body}");
    assert!(std::fs::read_dir(&staging).unwrap().next().is_none());
    let rel = saved::release(&printer).unwrap();
    for (_, p) in &staged {
        let key = std::fs::read_to_string(
            saved::dir(&printer, &rel).join(format!("{}.key", saved::file_stem(p))),
        )
        .unwrap();
        assert!(
            key.contains("\ninfo origin daemon without a token from 127.0.0.1\n"),
            "{key}"
        );
    }
    srv.shutdown();
    daemon.shutdown();
    // The printer flashes them with no cargo.
    let (code, text, err) = ks(
        &printer.join("bin/ks-fw"),
        &printer,
        Path::new(NO_CARGO),
        &pfake,
        &["flash", "--config", ENDER, "--dry-run"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert_eq!(
        text.matches("using saved image firmware-builds/").count(),
        2,
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}

/// A real daemon serving a printer package's firmware paths (K-788): with
/// `firmware` false it serves none (a daemon outside a release package).
struct DaemonRig {
    daemon: kiseki_printer::Daemon,
    srv: kiseki_printer::server::Server,
    staging: Option<PathBuf>,
}

impl DaemonRig {
    fn start(
        printer: &Path,
        tcp: &str,
        tokens: Option<std::sync::Arc<kiseki_printer::auth::Tokens>>,
        firmware: bool,
    ) -> DaemonRig {
        let data = printer.join("daemon-data");
        std::fs::create_dir_all(data.join("files")).unwrap();
        let (source, _) = kiseki_printer::sim_source(kiseki_machine::sim::SimOptions::default());
        let daemon = kiseki_printer::Daemon::spawn(
            &kiseki_time::Clock::real(),
            kiseki_printer::DaemonOptions::new(
                "broken",
                Err(vec!["broken.kdl:1:1: error: example".into()]),
                source,
                data.join("files"),
            ),
        )
        .unwrap();
        let fw = firmware.then(|| {
            let mut o = kiseki_printer::firmware::FirmwareOptions::new(
                printer.join("bin/ks-fw"),
                printer.join(ENDER),
                data.clone(),
            );
            // The package as the data directory, as `ks` gives its `ks-fw`
            // (`common::pkg::data_dir_for`): the import stores there.
            o.kiseki_data = Some(printer.to_path_buf());
            kiseki_printer::firmware::Firmware::new(o).unwrap().0
        });
        let staging = fw.as_ref().map(|f| f.staging().to_path_buf());
        let srv = kiseki_printer::server::start(
            &daemon.handle(),
            kiseki_printer::server::ServerOptions {
                tcp: Some(tcp.into()),
                tokens,
                firmware: fw.map(std::sync::Arc::new),
                ..Default::default()
            },
        )
        .unwrap();
        DaemonRig {
            daemon,
            srv,
            staging,
        }
    }

    /// `http://127.0.0.1:PORT` of the daemon's TCP port.
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.srv.tcp_addr().unwrap().port())
    }

    fn stop(self) {
        self.srv.shutdown();
        self.daemon.shutdown();
    }
}

/// `GET` of the request zip with `token`, as the test's own client.
fn get_request(url: &str, token: &str) -> Vec<u8> {
    use std::io::{Read as _, Write as _};
    let addr = url.strip_prefix("http://").unwrap();
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .unwrap();
    write!(
        s,
        "GET /api/firmware/request HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert!(
        out.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&out)
    );
    out[end..].to_vec()
}

/// `ks-fw build --printer URL` against a real daemon with the real `ks-fw`
/// of a printer package on a port that needs a token (K-789): without a
/// token and with a wrong one refused with the remedy before anything
/// builds; with the token the request is fetched, both devices built
/// (cargo stand-in), one upload, both `stored`, the copy of `--out` is the
/// zip uploaded, the keys carry the token's origin, and `flash` on the
/// printer uses them with no cargo.
#[test]
fn build_printer_fetches_builds_and_uploads() {
    let printer = release_package("bp-printer", Some(RELEASE));
    let desk = release_package("bp-desk", Some(DESK_RELEASE));
    let (pfake, dfake) = (printer.join("fake"), desk.join("fake"));
    std::fs::create_dir_all(&pfake).unwrap();
    let cargo = fake_cargo(&dfake);
    let tokens = kiseki_printer::auth::token_file(&printer.join("daemon-data"));
    std::fs::create_dir_all(tokens.parent().unwrap()).unwrap();
    let token = kiseki_printer::auth::add(&tokens, "desktop").unwrap();
    let rig = DaemonRig::start(
        &printer,
        "0.0.0.0:0",
        Some(kiseki_printer::auth::Tokens::open(&tokens)),
        true,
    );
    let url = rig.url();
    let d = |v: &[&str]| ks(&desk.join("bin/ks-fw"), &desk, &cargo, &dfake, v);
    let de =
        |t: &str, v: &[&str]| ks_env(&desk.join("bin/ks-fw"), &desk, &cargo, &dfake, Some(t), v);
    // No token: 401 with how to get one; nothing built.
    let (code, text, err) = d(&["build", "--printer", &url]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    for want in [
        "needs an API token or password (401)",
        "ks-printer token add --config CONFIG desktop",
        "set KISEKI_TOKEN",
    ] {
        assert!(err.contains(want), "{want}:\n{err}");
    }
    // A wrong token (a password to the client: hashed), even with the
    // right one in KISEKI_TOKEN: the flag wins over the environment.
    let (code, text, err) = de(
        &token,
        &["build", "--printer", &url, "--token", "kst_not-a-token"],
    );
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(!text.contains("kst_not-a-token") && !err.contains("kst_not-a-token"));
    assert!(
        err.contains("refused the token or password of --token (or KISEKI_TOKEN) (401)"),
        "{err}"
    );
    // An empty --token sends none, even with the right one in KISEKI_TOKEN
    // (as `ks` and `ks-moonraker` do; review K-920 note 9).
    let (code, text, err) = de(&token, &["build", "--printer", &url, "--token", ""]);
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("needs an API token or password (401)"),
        "{err}"
    );
    assert!(!dfake.join("log").exists(), "cargo was run");
    // The token: the whole way (the wrong one in KISEKI_TOKEN loses).
    std::fs::write(desk.join("req.zip"), get_request(&url, &token)).unwrap();
    let staged = stage_request(&desk, &dfake, &desk.join("req.zip"));
    assert_eq!(staged.len(), 2);
    let (code, text, err) = de(
        "kst_not-a-token",
        &[
            "build",
            "--printer",
            &url,
            "--token",
            &token,
            "--out",
            "copy.zip",
        ],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    // The token is in no output and not in the copy of the images zip.
    assert!(
        !text.contains(&token) && !err.contains(&token),
        "{text}\n{err}"
    );
    let copy_bytes = std::fs::read(desk.join("copy.zip")).unwrap();
    assert!(
        !copy_bytes
            .windows(token.len())
            .any(|w| w == token.as_bytes()),
        "the token is in the --out copy"
    );
    for want in [
        format!("fetching the build request from {url}"),
        format!("request from {url}: 2 devices of ender3-skr-mini-eddy.kdl"),
        "uploading 2 images".to_string(),
        "next, on the printer: ks-fw flash --config <the daemon's config, ender3-skr-mini-eddy.kdl>"
            .to_string(),
    ] {
        assert!(text.contains(&want), "{want}:\n{text}");
    }
    for (_, p) in &staged {
        assert!(
            text.contains(&format!("stored: {}\n", saved::file_stem(p))),
            "{text}"
        );
    }
    let copy = Images::parse(&bundle::read(&desk.join("copy.zip")).unwrap()).unwrap();
    assert_eq!(copy.images.len(), 2);
    assert!(
        std::fs::read_dir(rig.staging.as_ref().unwrap())
            .unwrap()
            .next()
            .is_none()
    );
    let rel = saved::release(&printer).unwrap();
    for (_, p) in &staged {
        let key = std::fs::read_to_string(
            saved::dir(&printer, &rel).join(format!("{}.key", saved::file_stem(p))),
        )
        .unwrap();
        assert!(
            key.contains("\ninfo origin daemon token desktop from 127.0.0.1\n"),
            "{key}"
        );
    }
    rig.stop();
    let (code, text, err) = ks(
        &printer.join("bin/ks-fw"),
        &printer,
        Path::new(NO_CARGO),
        &pfake,
        &["flash", "--config", ENDER, "--dry-run"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    assert_eq!(
        text.matches("using saved image firmware-builds/").count(),
        2,
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}

/// A real daemon outside a release package (its firmware paths off)
/// answers `404 unavailable`: explained, nothing built.
#[test]
fn build_printer_explains_a_daemon_without_a_package() {
    let desk = release_package("bp-nopkg", Some(DESK_RELEASE));
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    let rig = DaemonRig::start(&desk, "127.0.0.1:0", None, false);
    let url = rig.url();
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", "--printer", &url],
    );
    rig.stop();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("the daemon does not run from a release package (404 unavailable)"),
        "{err}"
    );
    assert!(
        err.contains("build on that machine with `cargo fw`"),
        "{err}"
    );
    assert!(!dfake.join("log").exists(), "cargo was run");
    let _ = std::fs::remove_dir_all(&desk);
}

/// What a canned responder saw of one request: the request line and the
/// body's length.
#[derive(Debug)]
struct Seen {
    line: String,
    body: usize,
}

/// An in-process stand-in for a daemon: each connection gets the next of
/// `answers` (`(status line, content type, body)`), until stopped.
struct Responder {
    addr: std::net::SocketAddr,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: kiseki_time::Joiner<Vec<Seen>>,
}

impl Responder {
    fn start(answers: Vec<(&'static str, &'static str, Vec<u8>)>) -> Responder {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::Ordering;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let st = stop.clone();
        let thread = kiseki_time::Clock::real()
            .spawn("responder", move || {
                let mut seen = Vec::new();
                let mut answers = answers.into_iter();
                for c in l.incoming() {
                    if st.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut c = c.unwrap();
                    c.set_read_timeout(Some(std::time::Duration::from_secs(30)))
                        .unwrap();
                    let mut buf = Vec::new();
                    let mut b = [0u8; 4096];
                    let end = loop {
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        let n = c.read(&mut b).unwrap();
                        assert!(n > 0, "the client closed inside its head");
                        buf.extend_from_slice(&b[..n]);
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .map_or(0, |v| v.trim().parse().unwrap());
                    let mut body = buf[end..].to_vec();
                    while body.len() < len {
                        let n = c.read(&mut b).unwrap();
                        assert!(n > 0, "the client closed inside its body");
                        body.extend_from_slice(&b[..n]);
                    }
                    seen.push(Seen {
                        line: head.lines().next().unwrap_or("").to_string(),
                        body: body.len(),
                    });
                    let (status, ctype, out) = answers.next().expect("an unexpected request");
                    let _ = write!(
                        c,
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        out.len()
                    );
                    let _ = c.write_all(&out);
                }
                seen
            })
            .unwrap();
        Responder { addr, stop, thread }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Stop it; what it saw.
    fn done(self) -> Vec<Seen> {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.addr);
        self.thread.join().unwrap()
    }
}

/// A busy daemon (`429`) on the request and on the upload is explained;
/// a request of another firmware source is refused before cargo, naming
/// both ids, and nothing is uploaded; `https://` is refused with the
/// `ssh -L` advice before any connection.
#[test]
fn build_printer_explains_busy_and_refuses_another_source() {
    let printer = release_package("bq-printer", Some(RELEASE));
    let desk = release_package("bq-desk", Some(DESK_RELEASE));
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    let d = |v: &[&str]| ks(&desk.join("bin/ks-fw"), &desk, &cargo, &dfake, v);
    let (code, text, err) = ks(
        &printer.join("bin/ks-fw"),
        &printer,
        Path::new(NO_CARGO),
        &printer.join("fake"),
        &["build-request", "--config", ENDER, "--out", "req.zip"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let req = std::fs::read(printer.join("req.zip")).unwrap();
    let busy = br#"{"code":"busy","message":"another firmware upload is running"}"#.to_vec();
    // Busy on the request.
    let r = Responder::start(vec![(
        "429 Too Many Requests",
        "application/json",
        busy.clone(),
    )]);
    let (code, text, err) = d(&["build", "--printer", &r.url()]);
    let seen = r.done();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("is busy with another firmware request (429)"),
        "{err}"
    );
    assert!(err.contains("try again when it is done"), "{err}");
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(!dfake.join("log").exists(), "cargo was run");
    // Busy on the upload: the request built, then 429 named.
    std::fs::write(desk.join("req.zip"), &req).unwrap();
    stage_request(&desk, &dfake, &desk.join("req.zip"));
    let r = Responder::start(vec![
        ("200 OK", "application/zip", req.clone()),
        ("429 Too Many Requests", "application/json", busy),
    ]);
    let (code, text, err) = d(&["build", "--printer", &r.url()]);
    let seen = r.done();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(
        err.contains("is busy with another firmware upload (429)"),
        "{err}"
    );
    assert!(err.contains("another firmware upload is running"), "{err}");
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0].line, "GET /api/firmware/request HTTP/1.1");
    assert_eq!(seen[1].line, "PUT /api/firmware/images HTTP/1.1");
    assert!(seen[1].body > 0);
    // Another firmware source: refused before cargo, nothing uploaded.
    std::fs::remove_file(dfake.join("log")).unwrap();
    std::fs::write(desk.join("fw/src.rs"), "// another firmware\n").unwrap();
    let r = Responder::start(vec![("200 OK", "application/zip", req)]);
    let (code, text, err) = d(&["build", "--printer", &r.url()]);
    let seen = r.done();
    assert_eq!(code, Some(1), "{text}\n{err}");
    let theirs = kiseki_fwbuild::source::compute(&printer).unwrap().id;
    let ours = kiseki_fwbuild::source::compute(&desk).unwrap().id;
    for want in [
        format!(
            "the request is for firmware source {theirs} (release abcd1234-ef567890 on the printer)"
        ),
        format!("this ks-fw has {ours} (release desk0001-00000000)"),
    ] {
        assert!(err.contains(&want), "{want}:\n{err}");
    }
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(!dfake.join("log").exists(), "cargo was run");
    // https and the flags a printer build does not take.
    let (code, _, err) = d(&["build", "--printer", "https://zero"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("no TLS in the daemon: use ssh -L"), "{err}");
    let (code, _, err) = d(&["build", "--printer", "http://zero", "--config", ENDER]);
    assert_eq!(code, Some(1));
    assert!(err.contains("--config cannot be given with it"), "{err}");
    let (code, _, err) = d(&["build", "--token", "tok", "--out", "x"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("--printer"), "{err}");
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}

/// One device's build failing under `--printer`: the other device was
/// built, yet nothing is uploaded (the responder saw the GET only) and
/// the message says so; the source-id refusal says so too.
#[test]
fn build_printer_uploads_nothing_when_a_device_fails() {
    let printer = release_package("bf-printer", Some(RELEASE));
    let desk = release_package("bf-desk", Some(DESK_RELEASE));
    let dfake = desk.join("fake");
    let cargo = fake_cargo(&dfake);
    let (code, text, err) = ks(
        &printer.join("bin/ks-fw"),
        &printer,
        Path::new(NO_CARGO),
        &printer.join("fake"),
        &["build-request", "--config", ENDER, "--out", "req.zip"],
    );
    assert_eq!(code, Some(0), "{text}\n{err}");
    let req = std::fs::read(printer.join("req.zip")).unwrap();
    std::fs::write(desk.join("req.zip"), &req).unwrap();
    let staged = stage_request(&desk, &dfake, &desk.join("req.zip"));
    assert_eq!(staged.len(), 2);
    // The second device's build has no image: the stand-in cargo fails.
    let b = staged[1].1.options_path.file_name().unwrap().to_owned();
    std::fs::remove_file(dfake.join(format!("{}.elf", b.to_string_lossy()))).unwrap();
    let r = Responder::start(vec![("200 OK", "application/zip", req.clone())]);
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", "--printer", &r.url(), "--out", "copy.zip"],
    );
    let seen = r.done();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("nothing was uploaded"), "{err}");
    assert!(err.contains(&staged[1].0), "{err}");
    assert_eq!(seen.len(), 1, "only the GET: {seen:?}");
    assert_eq!(seen[0].line, "GET /api/firmware/request HTTP/1.1");
    assert!(!desk.join("copy.zip").exists(), "an images zip was written");
    // The source-id refusal says it as well.
    std::fs::write(desk.join("fw/src.rs"), "// another firmware\n").unwrap();
    let r = Responder::start(vec![("200 OK", "application/zip", req)]);
    let (code, text, err) = ks(
        &desk.join("bin/ks-fw"),
        &desk,
        &cargo,
        &dfake,
        &["build", "--printer", &r.url()],
    );
    let seen = r.done();
    assert_eq!(code, Some(1), "{text}\n{err}");
    assert!(err.contains("nothing was uploaded"), "{err}");
    assert_eq!(seen.len(), 1, "{seen:?}");
    let _ = std::fs::remove_dir_all(&printer);
    let _ = std::fs::remove_dir_all(&desk);
}
