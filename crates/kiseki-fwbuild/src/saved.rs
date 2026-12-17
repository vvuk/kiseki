// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Saved images of a release package (user decision 2026-12-14): a
//! packaged `ks-fw` ([`crate::plan::package_root`]) saves every image it
//! builds as `$KISEKI_DATA/firmware-builds/<YYYYMMDD>-<release
//! id>/<board>-<device>-<build hash>.elf` (the data directory:
//! [`kiseki_config::data_dir`], user decision 2026-12-15; and the `.uf2`
//! where one is made), with a key file
//! `<same stem>.key` beside it, and `flash`/`debug-run` without `--elf` use the
//! saved image instead of building when its key is exactly the key of this
//! build. A checkout saves nothing.
//!
//! `build` of a printer config without `--device` (K-761) writes every
//! device's image the same way ([`save_in`]): into `--out DIR` when given
//! (then nothing under `firmware-builds/`), else into the release's
//! directory there; a checkout needs `--out`.
//!
//! The directory is named for the package's release (`RELEASE`: the build
//! date and the `id` line, both stamped by
//! `scripts/build-release-package.sh`), so the directories sort by age
//! and a new release starts an empty one; old releases' directories stay
//! until removed by hand.
//!
//! The key (format 2) holds
//! everything that goes into the image, not only the build hash (which
//! leaves out the device id and most bench options, K-737 review finding
//! 2): the firmware [`crate::source`] id, board, every file of the board's
//! `based-on` chain (name, length, FNV-64), device, build hash, target,
//! crate, profile, every cargo argument, `DEFMT_LOG`, the options file's
//! text. Then `info` lines that are not compared (the compiler, the host it
//! ran on, the release, cargo configuration outside the tree; an imported
//! image also when and from where: the toolchain is not part of the key,
//! user decision 2026-12-14), then one line per saved file with its length and FNV-64
//! digest. A hit needs the key equal line by line up to the first `info`
//! or `file` line, every file listed and of that digest, and the ELF's own
//! build hash equal to the plan's. Any difference (a missing, unreadable,
//! foreign or format-1 key, a half-written or concurrently replaced file)
//! is a miss, with the reason: the image is rebuilt and saved over the old
//! one. The key is written last, after the files, and names their digests,
//! so two concurrent saves can never pair one build's key with another
//! build's image.

use crate::plan::Plan;
use std::path::{Path, PathBuf};

/// The directory of saved images, under the data directory.
pub const DIR: &str = "firmware-builds";

/// The key format this `ks-fw` writes.
pub const KEY_FORMAT: u32 = 2;

/// The first line of a key file, before its format number.
const KEY_PREFIX: &str = "kiseki saved image key ";

/// The package's release: from its `RELEASE` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `<YYYYMMDD>-<id>`: the directory under [`DIR`].
    pub dir: String,
    /// The `id` line (`info release` of a key; not compared).
    pub id: String,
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
        id: id.to_string(),
    })
}

/// The file name of the plan's saved image without extension:
/// `<board>-<device>-<build hash as 16 hex digits>`; board mode's device is
/// `main` (its in-memory config's).
pub fn file_stem(p: &Plan) -> String {
    stem_of(
        &p.board_id,
        p.flash.device.as_deref().unwrap_or("main"),
        p.build_hash,
    )
}

/// [`file_stem`] of a board id, device name and build hash (a key's
/// `board`, `device` and `build-hash` lines).
pub fn stem_of(board: &str, device: &str, build_hash: u64) -> String {
    format!("{}-{}-{build_hash:016x}", clean(board), clean(device))
}

/// The release's directory of saved images in the data directory `data`.
pub fn dir(data: &Path, r: &Release) -> PathBuf {
    data.join(DIR).join(&r.dir)
}

/// Where the plan's image is saved in the data directory `data`.
pub fn elf_path(data: &Path, r: &Release, p: &Plan) -> PathBuf {
    dir(data, r).join(format!("{}.elf", file_stem(p)))
}

/// `firmware-builds/<release>/<file>`: a saved file as the messages name
/// it (in the data directory).
pub fn shown(path: &Path) -> String {
    let name = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    format!("{DIR}/{}/{}", name(path.parent()), name(Some(path)))
}

/// The key of the plan's image (without the `info` and file lines):
/// everything that goes into the build. `source` is the firmware source id
/// ([`crate::source::compute`] of the tree that builds). The options file's
/// path (`env_set`) is left out: it depends on the target directory, its
/// text is in the key. Fails when a file of the board's `based-on` chain
/// cannot be read.
pub fn key(source: &str, p: &Plan) -> Result<String, String> {
    let mut k = format!("{KEY_PREFIX}{KEY_FORMAT}\n");
    let mut line = |tag: &str, v: &str| {
        k.push_str(tag);
        k.push(' ');
        k.push_str(v);
        k.push('\n');
    };
    line("source", source);
    line("board", &p.board_id);
    for f in plan_board_file_lines(p)? {
        line("board-file", &f);
    }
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
    Ok(k)
}

/// [`board_file_lines`] of what the plan's build reads: its merged board
/// file (one file, from its text) or the board file and its chain.
pub fn plan_board_file_lines(p: &Plan) -> Result<Vec<String>, String> {
    Ok(plan_board_files(p)?
        .iter()
        .map(|(name, bytes)| format!("{name} {} {:016x}", bytes.len(), digest(bytes)))
        .collect())
}

/// [`board_files`] of what the plan's build reads: the merged board file
/// alone (its name and text; a build writes it) when there is one, else
/// the board file and its chain from disk. A base resolved elsewhere
/// changes the merged text, so the key with it.
pub fn plan_board_files(p: &Plan) -> Result<Vec<(String, Vec<u8>)>, String> {
    match &p.board_text {
        Some(text) => Ok(vec![(
            p.board_file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            text.as_bytes().to_vec(),
        )]),
        None => board_files(&p.board_file),
    }
}

/// `<name> <length> <FNV-64>` of each file the firmware build reads for
/// the board file at `path`: the file, then its `based-on` chain
/// (`kiseki_board::Board::files`).
pub fn board_file_lines(path: &Path) -> Result<Vec<String>, String> {
    Ok(board_files(path)?
        .iter()
        .map(|(name, bytes)| format!("{name} {} {:016x}", bytes.len(), digest(bytes)))
        .collect())
}

/// The file name and bytes of each file the firmware build reads for the
/// board file at `path` ([`board_file_lines`], in its order).
pub fn board_files(path: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let files = kiseki_board::Board::files(path)
        .map_err(|e| format!("board file {} does not load:\n{e}", path.display()))?;
    files
        .iter()
        .map(|f| {
            let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
            let name = f.file_name().unwrap_or_default().to_string_lossy();
            Ok((name.into_owned(), bytes))
        })
        .collect()
}

/// The `info` lines of a key saved now: the compiler (`rustc -vV` run in
/// `fw/` of `repo`, as cargo finds it there), the host it runs on, the
/// release when there is one, and each cargo configuration file outside
/// the tree (`run::cargo_configs_outside`: it can change the image
/// without changing the key). Not compared by a lookup; a compiler that
/// does not answer leaves its lines out.
pub fn info_lines(repo: &Path, release: Option<&Release>) -> Vec<String> {
    let mut out = Vec::new();
    let vv = std::process::Command::new("rustc")
        .arg("-vV")
        .current_dir(repo.join("fw"))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if let Some(v) = vv.lines().next().and_then(|l| l.strip_prefix("rustc ")) {
        out.push(format!("rustc {}", one_line(v)));
    }
    if let Some(h) = vv.lines().find_map(|l| l.strip_prefix("host: ")) {
        out.push(format!("built-on {}", one_line(h)));
    }
    if let Some(r) = release {
        out.push(format!("release {}", one_line(&r.id)));
    }
    for c in crate::run::cargo_configs_outside(repo) {
        out.push(format!(
            "cargo-config {}",
            one_line(&c.display().to_string())
        ));
    }
    out
}

/// `s` with control characters (a line break) as spaces, trimmed.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// What the `info` lines of the saved image `elf`'s key say of its build,
/// for the line that uses it: `built with rustc 1.95.0 (...) on
/// x86_64-unknown-linux-gnu`; `None` when they say nothing.
pub fn built_with(elf: &Path) -> Option<String> {
    let text = std::fs::read_to_string(elf.with_extension("key")).ok()?;
    let info = |tag: &str| {
        text.lines().find_map(|l| {
            l.strip_prefix("info ")?
                .strip_prefix(tag)?
                .strip_prefix(' ')
        })
    };
    let built = match (info("rustc"), info("built-on")) {
        (Some(r), Some(h)) => Some(format!("built with rustc {r} on {h}")),
        (Some(r), None) => Some(format!("built with rustc {r}")),
        (None, Some(h)) => Some(format!("built on {h}")),
        (None, None) => None,
    };
    let imported = info("imported").map(|t| match info("origin") {
        Some(o) => format!("imported {t}, {o}"),
        None => format!("imported {t}"),
    });
    match (built, imported) {
        (Some(b), Some(i)) => Some(format!("{b}, {i}")),
        (b, i) => b.or(i),
    }
}

/// FNV-1a, 64 bits, of a file's bytes: tells a saved file from another
/// build's (not a defence against a deliberate forgery: whoever can write
/// the data directory can usually write `fw/`).
pub fn digest(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The files of a saved image: `("elf", bytes)`, then `("uf2", bytes)`
/// when there is one.
pub type Files = Vec<(&'static str, Vec<u8>)>;

/// The `file <ext> <length> <FNV-64>` line of a saved file.
pub fn file_line(ext: &str, bytes: &[u8]) -> String {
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
/// `source` is the firmware source id of the tree that runs.
pub fn lookup(data: &Path, r: &Release, source: &str, p: &Plan) -> Found {
    let elf = elf_path(data, r, p);
    let key_path = elf.with_extension("key");
    if !elf.exists() && !key_path.exists() {
        return Found::Nothing;
    }
    match key(source, p).and_then(|want| check(&elf, &key_path, &want, p.build_hash)) {
        Ok(()) => Found::Hit(elf),
        Err(why) => Found::Stale(elf, why),
    }
}

/// Why the key text `have` does not start with this build's key `want`:
/// its format, or its first line that differs.
pub fn differs(want: &str, have: &str) -> String {
    let first = have.lines().next().unwrap_or_default();
    let want_first = want.lines().next().unwrap_or_default();
    if first != want_first {
        return match first.strip_prefix(KEY_PREFIX) {
            Some(n) => {
                format!("saved by a ks-fw with key format {n}, this one reads format {KEY_FORMAT}")
            }
            None => "not a saved-image key".into(),
        };
    }
    let mut have_lines = have.lines();
    for w in want.lines() {
        let Some(h) = have_lines
            .next()
            .filter(|h| !h.starts_with("info ") && !h.starts_with("file "))
        else {
            return format!("its key lacks this build's `{w}`");
        };
        if w == h {
            continue;
        }
        let (tag, value) = w.split_once(' ').unwrap_or((w, ""));
        return match tag {
            "source" => format!(
                "built from firmware source {}, this tree is {}",
                short(h.strip_prefix("source ").unwrap_or(h)),
                short(value)
            ),
            "board-file" => format!(
                "the board file {} differs",
                value.split(' ').next().unwrap_or(value)
            ),
            "option" => format!(
                "option {} differs",
                value.split(char::is_whitespace).next().unwrap_or(value)
            ),
            _ => format!("its `{tag}` line differs (`{h}`, this build `{w}`)"),
        };
    }
    "its key differs".into()
}

/// The first 12 digits of a source id, as messages show it.
fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn check(elf: &Path, key_path: &Path, want: &str, build_hash: u64) -> Result<(), String> {
    let text = std::fs::read_to_string(key_path).map_err(|e| format!("key file: {e}"))?;
    let rest = text
        .strip_prefix(want)
        .ok_or_else(|| differs(want, &text))?;
    let mut has_elf = false;
    for l in rest.lines() {
        if l.starts_with("info ") {
            continue;
        }
        let ext = l
            .strip_prefix("file ")
            .and_then(|r| r.split(' ').next())
            .filter(|e| matches!(*e, "elf" | "uf2"))
            .ok_or_else(|| format!("its key has a line this build has not: `{l}`"))?;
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
/// of the data directory `data`, replacing an existing one: the old key goes
/// first, each file is copied to a temporary name of this process and
/// renamed into place, the key last (module docs). The ELF must carry the
/// plan's build hash (another build of this package may have replaced the
/// shared target file since this one's cargo ended); when it does not,
/// nothing is changed. Returns the saved files.
/// `source` is the firmware source id, `info` the key's `info` lines
/// ([`info_lines`]).
pub fn save(
    data: &Path,
    r: &Release,
    source: &str,
    info: &[String],
    p: &Plan,
) -> Result<Vec<PathBuf>, String> {
    save_in(&dir(data, r), source, info, p)
}

/// [`save`] into the directory `dir`: the release's directory of saved
/// images, or `build --out DIR` without `--device` (K-761). The same names,
/// key and order.
pub fn save_in(
    dir: &Path,
    source: &str,
    info: &[String],
    p: &Plan,
) -> Result<Vec<PathBuf>, String> {
    let files = built_files(p)?;
    store(dir, &file_stem(p), &with_info(key(source, p)?, info), files)
}

/// `key` with an `info` line for each of `info`.
pub fn with_info(mut key: String, info: &[String]) -> String {
    for l in info {
        key.push_str("info ");
        key.push_str(&one_line(l));
        key.push('\n');
    }
    key
}

/// The files the plan built, `("elf", bytes)` then `("uf2", bytes)` when it
/// makes one; the ELF must carry the plan's build hash (another build of
/// this tree may have replaced the shared target file since this one's
/// cargo ended).
pub fn built_files(p: &Plan) -> Result<Files, String> {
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
    Ok(files)
}

/// The text of a key file: `head` (the compared lines and the `info`
/// lines), then a `file` line for each file.
pub fn key_text(head: &str, files: &[(&str, Vec<u8>)]) -> String {
    let mut k = head.to_string();
    for (ext, bytes) in files {
        k.push_str(&file_line(ext, bytes));
    }
    k
}

/// Store an image as `<dir>/<stem>.<ext>` with its key (`head` and the
/// `file` lines): the old key removed first, each file written to a
/// temporary name of this process and renamed into place, the key last
/// (module docs). `stem` is a checked file stem, never a name from
/// outside. Returns the stored files.
pub fn store(
    dir: &Path,
    stem: &str,
    head: &str,
    files: Vec<(&str, Vec<u8>)>,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let key = key_text(head, &files);
    let key_path = dir.join(format!("{stem}.key"));
    match std::fs::remove_file(&key_path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{}: {e}", key_path.display()));
        }
        _ => {}
    }
    let mut saved = Vec::new();
    for (ext, bytes) in files {
        let to = dir.join(format!("{stem}.{ext}"));
        write_atomic(&to, &bytes)?;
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

/// `--out DIR` on a hit: the saved ELF copied to `dir` as `<name>.elf`, as
/// a build copies its own (`run::run`), and where the image has a UF2 one
/// made again from the saved ELF by this `ks-fw` (`kiseki-uf2` is outside
/// the firmware source id, so a saved UF2 may come from another `ks-fw`;
/// the flash step remakes it from the ELF too). Returns the copies.
pub fn copy_out(elf: &Path, dir: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let to = dir.join(format!("{name}.elf"));
    std::fs::copy(elf, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    let mut copies = vec![to];
    if elf.with_extension("uf2").is_file() {
        let bytes = std::fs::read(elf).map_err(|e| format!("{}: {e}", elf.display()))?;
        let (uf2, _) = kiseki_uf2::rp2040_uf2(&bytes)?;
        let to = dir.join(format!("{name}.uf2"));
        std::fs::write(&to, uf2).map_err(|e| format!("{}: {e}", to.display()))?;
        copies.push(to);
    }
    Ok(copies)
}
