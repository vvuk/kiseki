// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Saved images of a release package (user decision 2026-12-14): a
//! packaged `ks-fw` ([`crate::plan::package_root`]) saves every image it
//! builds as `<package>/builds/<YYYYMMDD>-<release id>/<board>-<device>-<build
//! hash>.elf` (and the `.uf2` where one is made), with a key file
//! `<same stem>.key` beside it, and `flash`/`debug-run` without `--elf` use the
//! saved image instead of building when its key is exactly the key of this
//! build. A checkout saves nothing.
//!
//! `build` of a printer config without `--device` (K-761) writes every
//! device's image the same way ([`save_in`]): into `--out DIR` when given
//! (then nothing under `builds/`), else into the package's release
//! directory; a checkout needs `--out`. A key written outside a package has
//! no `release` lines.
//!
//! The directory is the package's release (`RELEASE`: the build date and
//! the `id` line, both stamped by `scripts/build-release-package.sh`), so
//! a new release unpacked over an old one never uses the old one's images,
//! and the directories sort by age.
//!
//! The key holds everything that goes into the image, not only the build
//! hash (which leaves out the device id and most bench options, K-737
//! review finding 2): the whole `RELEASE` text, board, device, build hash,
//! target, crate, profile, every cargo argument, `DEFMT_LOG`, the options
//! file's text; then one line per saved file with its length and FNV-64
//! digest. A hit needs the key equal line by line, every file listed and
//! of that digest, and the ELF's own build hash equal to the plan's. Any
//! difference (a missing, unreadable or foreign key, a half-written or
//! concurrently replaced file) is a miss: the image is rebuilt and saved
//! over the old one. The key is written last, after the files, and names
//! their digests, so two concurrent saves can never pair one build's key
//! with another build's image.

use crate::plan::Plan;
use std::path::{Path, PathBuf};

/// The directory of saved images, under the package root.
pub const DIR: &str = "builds";

/// Format line of a key file.
const KEY_HEADER: &str = "kiseki saved image key 1";

/// The package's release: from its `RELEASE` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `<YYYYMMDD>-<id>`: the directory under [`DIR`].
    pub dir: String,
    /// The whole `RELEASE` text (part of every key).
    pub text: String,
}

/// Characters other than ASCII letters, digits, `.`, `_` and `-` become `_`.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The release of the package at `pkg`: the `built` date (UTC, as
/// `YYYYMMDD`) and the `id` of its `RELEASE` file.
pub fn release(pkg: &Path) -> Result<Release, String> {
    let path = pkg.join("RELEASE");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    release_of(&text).ok_or_else(|| {
        format!(
            "{}: no `id` and `built` lines (made by scripts/build-release-package.sh)",
            path.display()
        )
    })
}

/// [`release`] of a `RELEASE` text.
pub fn release_of(text: &str) -> Option<Release> {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(char::is_whitespace)?;
            (k == name).then(|| v.trim()).filter(|v| !v.is_empty())
        })
    };
    let id = field("id")?;
    let built = field("built")?;
    let date: String = built.get(..10)?.chars().filter(|c| *c != '-').collect();
    if date.len() != 8 || !date.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Release {
        dir: format!("{date}-{}", clean(id)),
        text: text.to_string(),
    })
}

/// The file name of the plan's saved image without extension:
/// `<board>-<device>-<build hash as 16 hex digits>`; board mode's device is
/// `main` (its in-memory config's).
pub fn file_stem(p: &Plan) -> String {
    format!(
        "{}-{}-{:016x}",
        clean(&p.board_id),
        clean(p.flash.device.as_deref().unwrap_or("main")),
        p.build_hash
    )
}

/// The release's directory of saved images in the package at `pkg`.
pub fn dir(pkg: &Path, r: &Release) -> PathBuf {
    pkg.join(DIR).join(&r.dir)
}

/// Where the plan's image is saved in the package at `pkg`.
pub fn elf_path(pkg: &Path, r: &Release, p: &Plan) -> PathBuf {
    dir(pkg, r).join(format!("{}.elf", file_stem(p)))
}

/// `builds/<release>/<file>`: a saved file as the messages name it.
pub fn shown(path: &Path) -> String {
    let name = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    format!("{DIR}/{}/{}", name(path.parent()), name(Some(path)))
}

/// The key of the plan's image (without the file lines): everything that
/// goes into the build. The options file's path (`env_set`) is left out: it
/// depends on the target directory, its text is in the key. `r` is the
/// package's release; `None` (a checkout's `build --out DIR` of every
/// device) leaves the release lines out.
pub fn key(r: Option<&Release>, p: &Plan) -> String {
    let mut k = format!("{KEY_HEADER}\n");
    let mut line = |tag: &str, v: &str| {
        k.push_str(tag);
        k.push(' ');
        k.push_str(v);
        k.push('\n');
    };
    for l in r.map(|r| r.text.lines()).into_iter().flatten() {
        line("release", l);
    }
    line("board", &p.board_id);
    line("device", p.flash.device.as_deref().unwrap_or("main"));
    line("build-hash", &format!("{:#018x}", p.build_hash));
    line("target", p.target.target());
    line("crate", p.target.crate_name());
    line("profile", p.profile);
    for a in &p.cargo_args {
        line("cargo-arg", a);
    }
    for (name, v) in &p.env_set {
        if name != kiseki_board::build_options::BUILD_OPTIONS_VAR {
            line("env", &format!("{name}={v}"));
        }
    }
    line("frame-check", if p.frame_check { "yes" } else { "no" });
    for l in p.options_text.lines() {
        line("option", l);
    }
    k
}

/// FNV-1a, 64 bits, of a file's bytes: tells a saved file from another
/// build's (not a defence against a deliberate forgery: whoever can write
/// `builds/` can write `fw/`).
fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn file_line(ext: &str, bytes: &[u8]) -> String {
    format!("file {ext} {} {:016x}\n", bytes.len(), digest(bytes))
}

/// What [`lookup`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// The saved image of exactly this build.
    Hit(PathBuf),
    /// Nothing saved under this name.
    Nothing,
    /// A saved image under this name that is not this build's, or not
    /// whole: the reason. It is rebuilt and replaced.
    Stale(PathBuf, String),
}

/// The saved image `flash`/`debug-run` use instead of building (module docs).
pub fn lookup(pkg: &Path, r: &Release, p: &Plan) -> Found {
    let elf = elf_path(pkg, r, p);
    let key_path = elf.with_extension("key");
    if !elf.exists() && !key_path.exists() {
        return Found::Nothing;
    }
    match check(&elf, &key_path, &key(Some(r), p), p.build_hash) {
        Ok(()) => Found::Hit(elf),
        Err(why) => Found::Stale(elf, why),
    }
}

fn check(elf: &Path, key_path: &Path, want: &str, build_hash: u64) -> Result<(), String> {
    let text = std::fs::read_to_string(key_path).map_err(|e| format!("key file: {e}"))?;
    let files = text
        .strip_prefix(want)
        .ok_or("built from another release, config or options")?;
    let mut has_elf = false;
    for l in files.lines() {
        let ext = l
            .strip_prefix("file ")
            .and_then(|r| r.split(' ').next())
            .filter(|e| matches!(*e, "elf" | "uf2"))
            .ok_or("key file has an unknown line")?;
        let path = elf.with_extension(ext);
        let bytes = std::fs::read(&path).map_err(|e| format!("{ext} file: {e}"))?;
        if format!("{l}\n") != file_line(ext, &bytes) {
            return Err(format!("the {ext} file is not the one its key names"));
        }
        if ext == "elf" {
            has_elf = true;
            let h = kiseki_flash::image::build_hash(&bytes)
                .map_err(|e| format!("no build identity: {e}"))?;
            if h != build_hash {
                return Err(format!("it carries build hash {h:#018x}"));
            }
        }
    }
    if has_elf {
        Ok(())
    } else {
        Err("key file names no image".into())
    }
}

/// Save the image the plan built (and its UF2) in the release's directory
/// of the package at `pkg`, replacing an existing one: the old key goes
/// first, each file is copied to a temporary name of this process and
/// renamed into place, the key last (module docs). The ELF must carry the
/// plan's build hash (another build of this package may have replaced the
/// shared target file since this one's cargo ended); when it does not,
/// nothing is changed. Returns the saved files.
pub fn save(pkg: &Path, r: &Release, p: &Plan) -> Result<Vec<PathBuf>, String> {
    save_in(&dir(pkg, r), Some(r), p)
}

/// [`save`] into the directory `dir`: the release's directory of saved
/// images, or `build --out DIR` without `--device` (K-761; `r` is `None`
/// outside a package). The same names, key and order.
pub fn save_in(dir: &Path, r: Option<&Release>, p: &Plan) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for (from, ext) in [(Some(&p.elf), "elf"), (p.uf2.as_ref(), "uf2")] {
        let Some(from) = from else { continue };
        let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
        if ext == "elf" {
            let h = kiseki_flash::image::build_hash(&bytes)
                .map_err(|e| format!("{}: {e}", from.display()))?;
            if h != p.build_hash {
                return Err(format!(
                    "{} carries build hash {h:#018x}, not this build's {:#018x} \
                     (another build replaced it)",
                    from.display(),
                    p.build_hash
                ));
            }
        }
        files.push((ext, bytes));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem = file_stem(p);
    let key_path = dir.join(format!("{stem}.key"));
    match std::fs::remove_file(&key_path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{}: {e}", key_path.display()));
        }
        _ => {}
    }
    let mut key = key(r, p);
    let mut saved = Vec::new();
    for (ext, bytes) in files {
        let to = dir.join(format!("{stem}.{ext}"));
        write_atomic(&to, &bytes)?;
        key.push_str(&file_line(ext, &bytes));
        saved.push(to);
    }
    write_atomic(&key_path, key.as_bytes())?;
    Ok(saved)
}

fn write_atomic(to: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = to.with_file_name(format!(
        ".{}.tmp-{}",
        to.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let r = std::fs::write(&tmp, bytes)
        .map_err(|e| format!("{}: {e}", tmp.display()))
        .and_then(|()| std::fs::rename(&tmp, to).map_err(|e| format!("{}: {e}", to.display())));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// `--out DIR` on a hit: the saved ELF (and UF2) copied to `dir` as
/// `<name>.elf`, as a build copies its own (`run::run`). Returns the copies.
pub fn copy_out(elf: &Path, dir: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut copies = Vec::new();
    for ext in ["elf", "uf2"] {
        let from = elf.with_extension(ext);
        if ext == "uf2" && !from.is_file() {
            continue;
        }
        let to = dir.join(format!("{name}.{ext}"));
        std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        copies.push(to);
    }
    Ok(copies)
}
