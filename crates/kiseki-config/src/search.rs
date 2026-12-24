// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where boards and include files are looked for (user decisions
//! 2026-12-01 and, for bases, 2026-12-17).
//!
//! **Boards.** `board="<id>"` is a bare id, never a path; the id is the file
//! stem of `<id>.board.kdl`. First match wins, in this order:
//!
//! 1. each `--board-dir DIR`, in the order given;
//! 2. the directory of the config file;
//! 3. `boards/` beside the config file;
//! 4. `../boards/` relative to the config file's directory;
//! 5. `configs/boards/` of the release package or deploy tree the program
//!    runs from ([`release_package`], [`deploy_tree`]; none in a checkout).
//!
//! The defaults are relative to the config file, never to the working
//! directory. A board's `based-on` id is looked for in the same list first,
//! then beside the board file naming it (`Board::load_with_search_path`,
//! the `kiseki-board` crate docs, "Bases"), so a board earlier in the list
//! overrides a base of the same id. The firmware build script looks
//! beside only; `ks-fw` hands it the merged board when the two would
//! differ.
//!
//! **Includes.** `include "<file>"` is a relative file name, resolved
//! against the including file's directory, then each `--include-dir DIR`,
//! then the shipped `configs/` that directory is a child of
//! ([`configs_above`]), then `configs/` of the release package or deploy
//! tree the program runs from. Absolute paths are refused.

use std::path::{Path, PathBuf};

/// The release package the running program comes from
/// ([`package_root`] of `std::env::current_exe`); `None` in a checkout.
pub fn release_package() -> Option<PathBuf> {
    package_root(std::env::current_exe().ok().as_deref())
}

/// The release package root of the program binary `exe`: the directory
/// above the binary's own directory when it holds `fw/Cargo.toml` and
/// `configs/` (`scripts/build-release-package.sh`: `kiseki/bin/ks-printer`
/// beside `kiseki/fw` and `kiseki/configs`). `None` otherwise: a checkout's
/// `target/<profile>/` has no `fw/` beside it, and a deploy's `fw/` holds
/// images, not the workspace. One rule for every program (`ks-fw` builds
/// from this tree, the others search its `configs/`).
///
/// `exe` is canonicalized first, so a symlink to the binary counts on
/// every platform (on macOS `current_exe` is the path the program was
/// started by, not resolved); a copy elsewhere does not.
pub fn package_root(exe: Option<&Path>) -> Option<PathBuf> {
    above_bin(exe).filter(|d| d.join("fw/Cargo.toml").is_file() && d.join("configs").is_dir())
}

/// The deploy tree the running program comes from ([`deploy_root`] of
/// `std::env::current_exe`); `None` anywhere else.
pub fn deploy_tree() -> Option<PathBuf> {
    deploy_root(std::env::current_exe().ok().as_deref())
}

/// The root of the deploy tree (`scripts/deploy.sh`) of the program binary
/// `exe`: the directory above the binary's own directory when it holds the
/// file `DEPLOY` and `configs/`, and is no release package. Only its
/// `configs/` is searched: it has no firmware source to build and saves no
/// images. `exe` is resolved as for [`package_root`].
pub fn deploy_root(exe: Option<&Path>) -> Option<PathBuf> {
    above_bin(exe).filter(|d| {
        d.join("DEPLOY").is_file()
            && d.join("configs").is_dir()
            && !d.join("fw/Cargo.toml").is_file()
    })
}

/// The directory above the directory of `exe`, symlinks resolved.
fn above_bin(exe: Option<&Path>) -> Option<PathBuf> {
    let exe = exe.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()))?;
    exe.parent().and_then(Path::parent).map(Path::to_path_buf)
}

/// The name the image of `device` has in the `fw/` of the deploy tree `tree`:
/// `<config>-<device>.elf`, `<config>` the file stem of the printer config
/// that `scripts/deploy.sh` built the images of and named in `DEPLOY`. The
/// caller's own config may have another name (it may include that one).
/// `None` when `DEPLOY` names no config. Nothing else is taken for the
/// device's image: two boards of one kind can have the same build hash, so
/// a wrong guess would not be noticed.
pub fn deployed_name(tree: &Path, device: &str) -> Option<String> {
    let text = std::fs::read_to_string(tree.join("DEPLOY")).ok()?;
    let config = text.lines().find_map(|l| {
        let (key, value) = l.split_once(char::is_whitespace)?;
        (key == "config").then(|| value.trim())
    })?;
    let stem = config.strip_suffix(".kdl")?.rsplit('/').next()?;
    Some(format!("{stem}-{device}.elf"))
}

/// The image of `device` in the deploy tree `tree` ([`deployed_name`]), if
/// it is there.
pub fn deployed_image(tree: &Path, device: &str) -> Option<PathBuf> {
    let p = tree.join("fw").join(deployed_name(tree, device)?);
    p.is_file().then_some(p)
}

/// The ELF files in `dir`, sorted.
pub fn elf_files(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "elf") && p.is_file())
        .collect();
    all.sort();
    all
}

/// The include directory a release package or deploy tree adds (searched
/// last).
pub fn package_include_dir(tree: &Path) -> PathBuf {
    tree.join("configs")
}

/// The board directory a release package or deploy tree adds (searched
/// last).
pub fn package_board_dir(tree: &Path) -> PathBuf {
    tree.join("configs").join("boards")
}

/// The directory of a config file (`.` for a bare file name).
pub fn dir_of(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// The directories a board id is looked for in, in order: the `--board-dir`
/// directories, then the config file's directory, `boards/` beside it and
/// `../boards/` from it, then `configs/boards/` of `tree`, the release
/// package or deploy tree.
/// Directories that do not exist are kept (they are shown in a not-found
/// message and skipped when looking).
pub fn board_dirs(config_dir: &Path, board_dirs: &[PathBuf], tree: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = board_dirs.to_vec();
    v.push(config_dir.to_path_buf());
    v.push(config_dir.join("boards"));
    v.push(config_dir.join("..").join("boards"));
    v.extend(tree.map(package_board_dir));
    v
}

/// Why a board reference is not an id, or `None` if it is one.
pub fn bad_board_id(id: &str) -> Option<&'static str> {
    if id.is_empty() {
        Some("is empty")
    } else if id.contains('/') || id.contains('\\') || id.contains("..") {
        Some("is a path")
    } else if id.ends_with(kiseki_board::FILE_SUFFIX) {
        Some("has the `.board.kdl` suffix")
    } else {
        None
    }
}

/// The board file of `id` in the first of `dirs` that has it, and the other
/// files with the same id further down the list (a shadowed copy). `Err` is
/// the directories looked at.
pub fn find_board(id: &str, dirs: &[PathBuf]) -> Result<(PathBuf, Vec<PathBuf>), Vec<PathBuf>> {
    find_board_in(id, dirs, &|p| p.is_file())
}

/// [`find_board`] with `exists` saying whether a file is there (a draft
/// of `LoadOptions::overrides` counts).
pub fn find_board_in(
    id: &str,
    dirs: &[PathBuf],
    exists: &dyn Fn(&Path) -> bool,
) -> Result<(PathBuf, Vec<PathBuf>), Vec<PathBuf>> {
    let name = format!("{id}{}", kiseki_board::FILE_SUFFIX);
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut found: Vec<PathBuf> = Vec::new();
    for d in dirs {
        let p = d.join(&name);
        if exists(&p) && !found.iter().any(|f| canon(f) == canon(&p)) {
            found.push(p);
        }
    }
    if found.is_empty() {
        return Err(dirs.to_vec());
    }
    let first = found.remove(0);
    Ok((first, found))
}

/// The directories as one list for a message, marking missing ones.
pub fn show_dirs(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .map(|d| {
            if d.is_dir() {
                d.display().to_string()
            } else {
                format!("{} (does not exist)", d.display())
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The ids of the board files found in `dirs`.
pub fn board_ids(dirs: &[PathBuf]) -> Vec<String> {
    let mut ids: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten())
        .filter_map(|f| {
            f.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(kiseki_board::FILE_SUFFIX))
                .map(str::to_string)
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Why an include was not found.
#[derive(Debug)]
pub enum NotFound {
    /// The reference is an absolute path.
    Absolute,
    /// The candidate files looked at, in order.
    Places(Vec<PathBuf>),
}

/// The child directories that tell a shipped `configs/` from a directory
/// that only has its name ([`configs_above`]).
const CONFIGS_CHILDREN: [&str; 4] = ["boards", "macros", "machines", "printers"];

/// The shipped `configs/` directory that `from_dir`, an including file's
/// directory, is a direct child of: the directory above it, when that is
/// named `configs` and holds every one of `boards/`, `macros/`,
/// `machines/` and `printers/`. So a config of a checkout's
/// `configs/machines/` includes `printers/x.kdl` as one in a release
/// package does. Any other parent is not searched.
///
/// `from_dir` is resolved first (a relative path, `..`, a symlinked
/// directory). The answer is written as `from_dir`'s own parent when that
/// is the same directory, for readable messages.
pub fn configs_above(from_dir: &Path) -> Option<PathBuf> {
    let real = from_dir.join("..").canonicalize().ok()?;
    if real.file_name()? != "configs" || !CONFIGS_CHILDREN.iter().all(|c| real.join(c).is_dir()) {
        return None;
    }
    let written = from_dir.parent().map(Path::to_path_buf);
    Some(
        written
            .filter(|p| p.canonicalize().is_ok_and(|c| c == real))
            .unwrap_or(real),
    )
}

/// Add `dir` to `dirs` unless the same directory is there already, symlinks
/// followed.
pub fn push_new_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let c = canon(&dir);
    if !dirs.iter().any(|d| canon(d) == c) {
        dirs.push(dir);
    }
}

/// The file an `include` names: the first of `places`
/// (`LoadOptions::include_places`) that has it, `exists` saying whether a
/// file is there (a draft of `LoadOptions::overrides` counts).
pub fn include_file_in(
    reference: &str,
    places: &[PathBuf],
    exists: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, NotFound> {
    if Path::new(reference).is_absolute() {
        return Err(NotFound::Absolute);
    }
    let files: Vec<PathBuf> = places.iter().map(|d| d.join(reference)).collect();
    match files.iter().find(|p| exists(p)) {
        Some(p) => Ok(p.clone()),
        None => Err(NotFound::Places(files)),
    }
}

/// Candidate files as one list for a message.
pub fn show_files(places: &[PathBuf]) -> String {
    places
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The note for a board id that exists in more than one searched directory:
/// the stray copy beside the config (or a `--board-dir` one) silently beats
/// the stock board, which matters where hardware is driven.
pub fn shadow_note(id: &str, used: &Path, others: &[PathBuf]) -> String {
    let others: Vec<String> = others.iter().map(|p| p.display().to_string()).collect();
    format!(
        "board `{id}` also exists in {}; using {}",
        others.join(", "),
        used.display()
    )
}

/// An explicitly given `--board-dir` / `--include-dir` that is not a
/// readable directory, as messages (the built-in default directories are
/// skipped when absent; one given by the user is an error).
pub fn bad_dirs(board_dirs: &[PathBuf], include_dirs: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for (flag, dirs) in [("--board-dir", board_dirs), ("--include-dir", include_dirs)] {
        for d in dirs {
            let why = match std::fs::metadata(d) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => "does not exist".to_string(),
                Err(e) => format!("cannot be read: {e}"),
                Ok(m) if !m.is_dir() => "is not a directory".to_string(),
                Ok(_) => match std::fs::read_dir(d) {
                    Ok(_) => continue,
                    Err(e) => format!("cannot be read: {e}"),
                },
            };
            out.push(format!("{flag} {} {why}", d.display()));
        }
    }
    out
}
