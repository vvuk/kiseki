// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware source id (`docs/remote-fw-build-proposal.md` 4.1, user
//! decision 2026-12-14): SHA-256 over the source the firmware is built
//! from, computed by `ks-fw` when it runs, in a release package and in a
//! checkout alike. Two trees with the same id build the same code from the
//! same options (with the same compiler; a vendored and a `--no-vendor`
//! package differ in panic locations, so not byte for byte); an edited
//! tree has another id.
//!
//! The file set, sorted by relative path (`/`-separated, UTF-8), each fed
//! to the hash as `path \0 length \0 bytes` (the length in decimal):
//!
//! - the root `Cargo.toml` (the crates inherit their package fields);
//! - every file under `fw/` but `fw/target/`, `fw/target-*/`, `fw/vendor/`,
//!   `fw/*.bin` and any `*.rs.bk` (build output, the release package's
//!   vendored crates, editor backups: [`excluded`], kept in step with the
//!   repository's `.gitignore` by a test);
//! - every file under `crates/<dir>/` but its `target/`, for each path
//!   package of `fw/Cargo.lock` (an entry without `source`) that is not a
//!   member under `fw/`: `<dir>` is the directory whose `Cargo.toml` names
//!   the package (never the package name taken as the directory), the set
//!   the release script packages by manifest directory. A path package
//!   found in neither place is an error, not a skip.
//!
//! In a checkout the walk hashes the files on disk, so an untracked or
//! ignored file under `fw/` or those crates (an editor's `*.swp`) counts:
//! a false miss, never a false hit. The release package holds only what
//! the VCS lists. A symbolic link that does not resolve is left out (the
//! build never reads it; an editor's lock file is one), excluded path or
//! not; one to a directory is an error.
//!
//! The vendored crates are left out: `fw/Cargo.lock` pins them by checksum.

use sha2::{Digest as _, Sha256};
use std::path::Path;

/// One file of the source: its path relative to the tree's root and the
/// SHA-256 of its bytes (`ks-fw source-id --files`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// `/`-separated path under the root.
    pub path: String,
    /// SHA-256 of the bytes, lower-case hex.
    pub sha256: String,
}

/// The source id of a tree and the files it was computed over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceId {
    /// SHA-256, lower-case hex (64 digits).
    pub id: String,
    /// The files, sorted by path.
    pub files: Vec<File>,
}

impl SourceId {
    /// The first 12 digits of the id, as messages show it.
    pub fn short(&self) -> &str {
        self.id.get(..12).unwrap_or(&self.id)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Whether a path under `fw/` (`rel`, relative to the tree's root,
/// starting `fw/`) is left out of the source id: build output, vendored
/// crates and editor backups (module docs).
pub fn excluded(rel: &str, is_dir: bool) -> bool {
    if rel.ends_with(".rs.bk") && !is_dir {
        return true;
    }
    let Some(under) = rel.strip_prefix("fw/") else {
        return false;
    };
    if under.contains('/') {
        return false;
    }
    if is_dir {
        under == "target" || under == "vendor" || under.starts_with("target-")
    } else {
        under.ends_with(".bin")
    }
}

/// The path packages of a `Cargo.lock` text: the `[[package]]` entries
/// without a `source` line.
fn path_packages(lock: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in lock.split("[[package]]").skip(1) {
        // A block ends at the next table header (`[metadata]` and the like).
        let mut name = None;
        let mut sourced = false;
        for l in block.lines() {
            let l = l.trim();
            if l.starts_with('[') {
                break;
            }
            if let Some(v) = l.strip_prefix("name = ") {
                name = Some(v.trim_matches('"').to_string());
            } else if l.starts_with("source = ") {
                sourced = true;
            }
        }
        if let (Some(n), false) = (name, sourced) {
            out.push(n);
        }
    }
    out
}

/// The `name` of the `[package]` table of a `Cargo.toml` text.
fn package_name(manifest: &str) -> Option<String> {
    let mut in_package = false;
    for l in manifest.lines().map(str::trim) {
        if l.starts_with('[') {
            in_package = l == "[package]";
        } else if in_package && let Some(v) = l.strip_prefix("name") {
            let v = v.trim_start().strip_prefix('=')?.trim();
            return Some(v.trim_matches('"').to_string());
        }
    }
    None
}

/// The package names of the `Cargo.toml` files one level below `dir`,
/// each with its directory name.
fn manifests_below(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let Some(d) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Ok(text) = std::fs::read_to_string(e.path().join("Cargo.toml"))
            && let Some(n) = package_name(&text)
        {
            out.push((n, d));
        }
    }
    out
}

/// Every file under `dir` (relative to `root` with `/`), skipping what
/// `skip` names. A symbolic link to a file counts as that file; one that
/// does not resolve is left out; one to a directory is refused (a tree of
/// the repository has none). Links are looked at only after `skip`.
fn walk(
    root: &Path,
    dir: &Path,
    skip: &dyn Fn(&str, bool) -> bool,
    out: &mut Vec<(String, std::path::PathBuf)>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in entries {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = e.path();
        let rel = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| format!("{}: not a UTF-8 path under the tree", path.display()))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let link = e.file_type().is_ok_and(|t| t.is_symlink());
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            // A link that does not resolve: nothing to hash, nothing the
            // build can read.
            Err(_) if link => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if skip(&rel, meta.is_dir()) {
            continue;
        }
        if meta.is_dir() {
            if link {
                return Err(format!(
                    "{}: a symbolic link to a directory in the firmware source",
                    path.display()
                ));
            }
            walk(root, &path, skip, out)?;
        } else if meta.is_file() {
            out.push((rel, path));
        }
    }
    Ok(())
}

/// The source id of the tree at `root` (a checkout or a release package:
/// the directory holding `Cargo.toml`, `fw/` and `crates/`).
pub fn compute(root: &Path) -> Result<SourceId, String> {
    let mut paths: Vec<(String, std::path::PathBuf)> = Vec::new();
    let cargo = root.join("Cargo.toml");
    if !cargo.is_file() {
        return Err(format!(
            "{}: missing (the firmware source id needs it)",
            cargo.display()
        ));
    }
    paths.push(("Cargo.toml".into(), cargo));
    walk(root, &root.join("fw"), &excluded, &mut paths)?;
    let lock_path = root.join("fw/Cargo.lock");
    let lock =
        std::fs::read_to_string(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let mut crates = path_packages(&lock);
    crates.sort();
    crates.dedup();
    let members = manifests_below(&root.join("fw"));
    let hosts = manifests_below(&root.join("crates"));
    for name in crates {
        if members.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let Some((_, d)) = hosts.iter().find(|(n, _)| *n == name) else {
            return Err(format!(
                "{}: the path package `{name}` is neither a member under fw/ nor \
                 the package of a crates/<dir>/Cargo.toml",
                lock_path.display()
            ));
        };
        let dir = root.join("crates").join(d);
        let target = format!("crates/{d}/target");
        walk(
            root,
            &dir,
            &|rel: &str, is_dir: bool| (is_dir && rel == target) || excluded(rel, is_dir),
            &mut paths,
        )?;
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    let mut files = Vec::with_capacity(paths.len());
    for (rel, path) in paths {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        h.update(rel.as_bytes());
        h.update(b"\0");
        h.update(bytes.len().to_string().as_bytes());
        h.update(b"\0");
        h.update(&bytes);
        files.push(File {
            path: rel,
            sha256: hex(&Sha256::digest(&bytes)),
        });
    }
    Ok(SourceId {
        id: hex(&h.finalize()),
        files,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    #[test]
    fn path_packages_are_the_entries_without_source() {
        let lock = "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"1\"\nsource = \"registry+x\"\n\n\
                    [[package]]\nname = \"kiseki-proto\"\nversion = \"0.1.0\"\ndependencies = [\n \"a\",\n]\n\n\
                    [[package]]\nname = \"kiseki-board\"\nversion = \"0.1.0\"\n\n[metadata]\nsource = \"x\"\n";
        assert_eq!(path_packages(lock), ["kiseki-proto", "kiseki-board"]);
    }

    #[test]
    fn exclusions() {
        for (p, d) in [
            ("fw/target", true),
            ("fw/target-ra", true),
            ("fw/vendor", true),
            ("fw/x.bin", false),
            ("fw/a/b.rs.bk", false),
            ("crates/k/src/x.rs.bk", false),
        ] {
            assert!(excluded(p, d), "{p}");
        }
        for (p, d) in [
            ("fw/target", false),
            ("fw/a/target", true),
            ("fw/a/x.bin", false),
            ("fw/Cargo.lock", false),
            ("fw/vendorx", true),
            ("Cargo.toml", false),
        ] {
            assert!(!excluded(p, d), "{p}");
        }
    }

    /// The patterns of the repository's `.gitignore` that apply under
    /// `fw/` are each excluded here, and none is unknown: a pattern added
    /// there must be added to [`excluded`] (or this list) too.
    #[test]
    fn exclusions_follow_the_gitignore() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        let known = [
            ("/fw/target", "fw/target", true),
            ("/fw/target-*/", "fw/target-x", true),
            ("/fw/*.bin", "fw/image.bin", false),
            ("**/*.rs.bk", "fw/kiseki-fw-stm32/src/a.rs.bk", false),
        ];
        let mut seen = 0;
        for l in text.lines().map(str::trim) {
            // Under fw/: an unanchored pattern (no leading `/`, as `*.swp`
            // or `target/`) and one anchored at fw. Comments, blanks and
            // patterns anchored elsewhere do not.
            let applies = !l.is_empty()
                && !l.starts_with('#')
                && (!l.starts_with('/') || l.starts_with("/fw/") || l == "/fw");
            if !applies {
                continue;
            }
            let Some((_, example, dir)) = known.iter().find(|(p, ..)| *p == l) else {
                panic!("`.gitignore` line `{l}` applies under fw/: add it to source::excluded");
            };
            assert!(excluded(example, *dir), "{l}");
            seen += 1;
        }
        assert_eq!(seen, known.len(), "a known pattern left the .gitignore");
    }
}
