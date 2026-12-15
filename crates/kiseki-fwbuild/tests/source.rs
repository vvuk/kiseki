// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware source id (K-785, `docs/remote-fw-build-proposal.md` 4.1):
//! the same for a checkout and a release package of the same source,
//! vendored or not; changed by any edit of the source; blind to build
//! output, `fw/vendor` and what is not firmware source.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_fwbuild::source;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "kiseki-fwbuild-source-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

const LOCK: &str = "version = 4\n\n\
[[package]]\nname = \"heapless\"\nversion = \"0.8.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"ab\"\n\n\
[[package]]\nname = \"kiseki-fw-stm32\"\nversion = \"0.1.0\"\ndependencies = [\n \"heapless\",\n \"kiseki-proto\",\n]\n\n\
[[package]]\nname = \"kiseki-proto\"\nversion = \"0.1.0\"\n";

/// The firmware source of a small checkout: what is hashed.
const SOURCE: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    ("fw/Cargo.toml", "[workspace]\n"),
    ("fw/Cargo.lock", LOCK),
    (
        "fw/.cargo/config.toml",
        "[build]\ntarget = \"thumbv6m-none-eabi\"\n",
    ),
    ("fw/README.md", "firmware\n"),
    (
        "fw/kiseki-fw-stm32/Cargo.toml",
        "[package]\nname = \"kiseki-fw-stm32\"\n",
    ),
    ("fw/kiseki-fw-stm32/src/main.rs", "fn main() {}\n"),
    (
        "crates/kiseki-proto/Cargo.toml",
        "[package]\nname = \"kiseki-proto\"\n",
    ),
    ("crates/kiseki-proto/src/lib.rs", "pub fn x() {}\n"),
];

/// A checkout: the source, plus what is not firmware source (another host
/// crate, configs, docs) and build output.
fn checkout(name: &str) -> PathBuf {
    let d = scratch(name);
    for (p, t) in SOURCE {
        write(&d, p, t);
    }
    for (p, t) in [
        (
            "crates/kiseki-host/Cargo.toml",
            "[package]\nname = \"kiseki-host\"\n",
        ),
        ("crates/kiseki-host/src/lib.rs", "host\n"),
        ("configs/boards/b.board.kdl", "board\n"),
        ("docs/x.md", "doc\n"),
        ("target/debug/x", "out\n"),
        (
            "fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32",
            "elf\n",
        ),
        ("fw/target-ra/x", "ra\n"),
        ("fw/image.bin", "bin\n"),
        ("fw/kiseki-fw-stm32/src/main.rs.bk", "backup\n"),
        ("crates/kiseki-proto/target/x", "out\n"),
        (".cargo/config.toml", "[alias]\nfw = \"run\"\n"),
    ] {
        write(&d, p, t);
    }
    d
}

/// A release package of the same source as the release script stages it:
/// the firmware source, configs, bin/, RELEASE; vendored: fw/vendor and
/// the source replacement in the package root's .cargo/config.toml (fw/
/// itself untouched); and a builds/ directory of saved images.
fn package(name: &str, vendored: bool) -> PathBuf {
    let d = scratch(name);
    for (p, t) in SOURCE {
        write(&d, p, t);
    }
    write(&d, "configs/boards/b.board.kdl", "board\n");
    write(&d, "bin/ks-fw", "binary\n");
    write(&d, "RELEASE", "id x\nbuilt 2026-12-14T00:00:00Z\n");
    write(&d, "builds/20261214-x/b-main-0000000000000001.elf", "elf\n");
    if vendored {
        write(&d, "fw/vendor/heapless/src/lib.rs", "vendored\n");
        write(
            &d,
            ".cargo/config.toml",
            "[source.crates-io]\nreplace-with = \"vendored-sources\"\n\n\
             [source.vendored-sources]\ndirectory = \"fw/vendor\"\n",
        );
    }
    d
}

fn id(root: &Path) -> String {
    source::compute(root).unwrap().id
}

#[test]
fn a_checkout_and_its_package_have_one_id() {
    let c = checkout("checkout");
    let plain = package("plain", false);
    let vendored = package("vendored", true);
    let s = source::compute(&c).unwrap();
    assert_eq!(s.id.len(), 64);
    assert!(
        s.id.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    let paths: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
    let mut want: Vec<&str> = SOURCE.iter().map(|(p, _)| *p).collect();
    want.sort();
    assert_eq!(paths, want);
    assert_eq!(id(&plain), s.id);
    assert_eq!(id(&vendored), s.id);
    for d in [c, plain, vendored] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn any_edit_of_the_source_changes_the_id() {
    let c = checkout("edits");
    let base = id(&c);
    let mut seen = vec![base.clone()];
    let mut differs = |rel: &str, text: Option<&str>| {
        let p = c.join(rel);
        let old = std::fs::read(&p).ok();
        match text {
            Some(t) => write(&c, rel, t),
            None => std::fs::remove_file(&p).unwrap(),
        }
        let now = id(&c);
        assert!(!seen.contains(&now), "{rel}: the id did not change");
        seen.push(now);
        match old {
            Some(b) => std::fs::write(&p, b).unwrap(),
            None => std::fs::remove_file(&p).unwrap(),
        }
        assert_eq!(id(&c), base, "{rel}: restored");
    };
    differs("fw/kiseki-fw-stm32/src/main.rs", Some("fn main() { }\n"));
    differs("fw/kiseki-fw-stm32/src/new.rs", Some(""));
    differs("fw/README.md", None);
    differs("fw/Cargo.lock", Some(&format!("{LOCK}\n")));
    differs("fw/.cargo/config.toml", Some("[build]\n"));
    differs("crates/kiseki-proto/src/lib.rs", Some("pub fn y() {}\n"));
    differs("Cargo.toml", Some("[workspace]\n"));
    // A file moved to another name, same bytes.
    std::fs::rename(c.join("fw/README.md"), c.join("fw/README")).unwrap();
    assert_ne!(id(&c), base);
    std::fs::rename(c.join("fw/README"), c.join("fw/README.md")).unwrap();
    let _ = std::fs::remove_dir_all(c);
}

#[test]
fn build_output_and_other_crates_do_not_count() {
    let c = checkout("ignored");
    let base = id(&c);
    for (rel, text) in [
        ("fw/target/x", "more output"),
        ("fw/target-other/x", "y"),
        ("fw/vendor/x/src/lib.rs", "vendored"),
        ("fw/other.bin", "bin"),
        ("fw/kiseki-fw-stm32/src/lib.rs.bk", "backup"),
        ("crates/kiseki-proto/target/y", "out"),
        ("crates/kiseki-host/src/lib.rs", "host changed"),
        ("configs/boards/b.board.kdl", "board changed"),
        ("target/z", "z"),
        ("builds/x/y.elf", "saved"),
        ("RELEASE", "id y\n"),
    ] {
        write(&c, rel, text);
        assert_eq!(id(&c), base, "{rel}");
    }
    // A path package of the lock that is not under fw/ (fw's own) and
    // one that is (now counted).
    let lock = format!("{LOCK}\n[[package]]\nname = \"kiseki-host\"\nversion = \"0.1.0\"\n");
    write(&c, "fw/Cargo.lock", &lock);
    let with_host = source::compute(&c).unwrap();
    assert!(
        with_host
            .files
            .iter()
            .any(|f| f.path == "crates/kiseki-host/src/lib.rs")
    );
    let _ = std::fs::remove_dir_all(c);
}

#[test]
fn a_tree_without_its_lock_has_no_id() {
    let c = checkout("nolock");
    std::fs::remove_file(c.join("fw/Cargo.lock")).unwrap();
    let e = source::compute(&c).unwrap_err();
    assert!(e.contains("fw/Cargo.lock"), "{e}");
    std::fs::remove_file(c.join("Cargo.toml")).unwrap();
    let e = source::compute(&c).unwrap_err();
    assert!(e.contains("Cargo.toml"), "{e}");
    let _ = std::fs::remove_dir_all(c);
}

/// This checkout: the crates the release script packages (the path
/// packages of fw/Cargo.lock under crates/), fw/'s files, never fw/target.
#[test]
fn this_checkout() {
    let root =
        std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let s = source::compute(&root).unwrap();
    let has = |p: &str| s.files.iter().any(|f| f.path == p);
    for p in [
        "Cargo.toml",
        "fw/Cargo.lock",
        "fw/.cargo/config.toml",
        "fw/rustc-remap.sh",
        "crates/kiseki-proto/Cargo.toml",
        "crates/kiseki-board/src/lib.rs",
        "crates/kiseki-fw-core/Cargo.toml",
    ] {
        assert!(has(p), "{p}");
    }
    assert!(!s.files.iter().any(|f| f.path.starts_with("fw/target")));
    assert!(
        !s.files
            .iter()
            .any(|f| f.path.starts_with("crates/kiseki-host/"))
    );
    assert!(
        !s.files
            .iter()
            .any(|f| f.path.starts_with("crates/kiseki-fwbuild/"))
    );
    // The hashed set is what the release script selects: the VCS's files
    // for the same paths, and the crates are those of `cargo metadata`
    // (by manifest directory). Skipped without jj or git.
    if let Some(listed) = vcs_files(&root, &s) {
        let mut hashed: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
        hashed.sort();
        let mut listed: Vec<&str> = listed.iter().map(String::as_str).collect();
        listed.sort();
        assert_eq!(hashed, listed, "hashed files vs the VCS's file list");
    }
    let mut sorted: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
    sorted.sort();
    assert!(sorted.iter().zip(&s.files).all(|(a, f)| *a == f.path));
}

/// `ks-fw source-id`: the checkout's id; `--files` one line per file.
#[test]
fn the_command_prints_the_id() {
    let root =
        std::fs::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ks-fw"))
            .args(args)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let s = source::compute(&root).unwrap();
    let text = run(&["source-id"]);
    assert_eq!(text, format!("{}\n", s.id));
    let text = run(&["source-id", "--files"]);
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(s.id.as_str()));
    let rest: Vec<&str> = lines.collect();
    assert_eq!(rest.len(), s.files.len());
    let lock = s.files.iter().find(|f| f.path == "fw/Cargo.lock").unwrap();
    assert!(rest.contains(&format!("{} fw/Cargo.lock", lock.sha256).as_str()));
}

/// The VCS's files for the paths the id covers (the release script's
/// selection: `jj file list`, else `git ls-files`), under the crate
/// directories of the hashed files; `None` without either tool.
fn vcs_files(root: &Path, s: &source::SourceId) -> Option<Vec<String>> {
    let mut paths = vec!["Cargo.toml".to_string(), "fw".to_string()];
    for f in &s.files {
        if let Some(rest) = f.path.strip_prefix("crates/") {
            let d = format!("crates/{}", rest.split('/').next()?);
            if !paths.contains(&d) {
                paths.push(d);
            }
        }
    }
    let try_run = |prog: &str, args: &[&str]| {
        let out = Command::new(prog)
            .args(args)
            .args(&paths)
            .current_dir(root)
            .output()
            .ok()?;
        out.status.success().then(|| {
            String::from_utf8(out.stdout)
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
    };
    try_run("jj", &["file", "list", "-r", "@", "--ignore-working-copy"])
        .or_else(|| try_run("git", &["-c", "core.quotePath=false", "ls-files", "--"]))
}

/// A path package of the lock whose directory is not named like it is
/// found by its manifest; one found nowhere is an error, not a skip.
#[test]
fn crates_are_found_by_manifest_directory() {
    let c = checkout("manifest-dir");
    // Renamed directory, same package.
    std::fs::rename(c.join("crates/kiseki-proto"), c.join("crates/proto-dir")).unwrap();
    let s = source::compute(&c).unwrap();
    assert!(
        s.files
            .iter()
            .any(|f| f.path == "crates/proto-dir/src/lib.rs")
    );
    let base = s.id;
    write(&c, "crates/proto-dir/src/lib.rs", "pub fn z() {}\n");
    assert_ne!(id(&c), base);
    // A package in no crates/ directory.
    std::fs::remove_dir_all(c.join("crates/proto-dir")).unwrap();
    let e = source::compute(&c).unwrap_err();
    assert!(e.contains("kiseki-proto"), "{e}");
    let _ = std::fs::remove_dir_all(c);
}

/// A link that does not resolve never fails the id: an editor's lock
/// file in a hashed path, a `target` link in an excluded one.
#[cfg(unix)]
#[test]
fn dangling_links_are_left_out() {
    let c = checkout("dangling");
    let base = id(&c);
    let l = |to: &str, rel: &str| std::os::unix::fs::symlink(to, c.join(rel)).unwrap();
    l(
        "user@host.1234:1700000000",
        "fw/kiseki-fw-stm32/src/.#main.rs",
    );
    l("/nonexistent", "crates/kiseki-proto/target.lnk");
    std::fs::remove_dir_all(c.join("fw/target")).unwrap();
    l("/nonexistent", "fw/target");
    std::fs::remove_dir_all(c.join("crates/kiseki-proto/target")).unwrap();
    l("/nonexistent", "crates/kiseki-proto/target");
    assert_eq!(id(&c), base);
    // A link to a file counts as the file; to a directory is refused.
    l("main.rs", "fw/kiseki-fw-stm32/src/alias.rs");
    assert_ne!(id(&c), base);
    l("src", "fw/kiseki-fw-stm32/dirlink");
    assert!(source::compute(&c).unwrap_err().contains("dirlink"));
    let _ = std::fs::remove_dir_all(c);
}

/// Every package, vendored or not, ships the root `.cargo/config.toml`,
/// so unpacking over a vendored one replaces its source replacement.
#[test]
fn the_release_script_always_writes_the_root_cargo_config() {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/build-release-package.sh"),
    )
    .unwrap();
    let always = text.find("} >\"$pkg/.cargo/config.toml\"").unwrap();
    let vendor = text
        .find("if [ -n \"$vendor\" ]; then\n    echo \"== vendoring")
        .unwrap();
    assert!(
        always < vendor,
        "the config is written before, outside the vendor block"
    );
    // Vendored: appended over it, still the one file.
    assert_eq!(text.matches("} >\"$pkg/.cargo/config.toml\"").count(), 2);
}
