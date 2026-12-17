// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Running the plan: write the options file, run cargo in `fw/`, make the UF2.

use crate::plan::{Plan, env_to_remove, target_directory};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Write the options file unless it already holds exactly this text (so an
/// unchanged build does not touch the file cargo watches).
pub fn write_options(plan: &Plan) -> Result<(), String> {
    write_board(plan)?;
    if std::fs::read_to_string(&plan.options_path).is_ok_and(|t| t == plan.options_text) {
        return Ok(());
    }
    if let Some(dir) = plan.options_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&plan.options_path, &plan.options_text)
        .map_err(|e| format!("{}: {e}", plan.options_path.display()))
}

/// Write the plan's merged board file, when it has one, unless it holds
/// that text already (the build script watches its directory).
pub fn write_board(plan: &Plan) -> Result<(), String> {
    let Some(text) = &plan.board_text else {
        return Ok(());
    };
    if std::fs::read_to_string(&plan.board_file).is_ok_and(|t| t == *text) {
        return Ok(());
    }
    if let Some(dir) = plan.board_file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&plan.board_file, text)
        .map_err(|e| format!("{}: {e}", plan.board_file.display()))
}

/// `options-file`: write the plan's options text to `path` (and the merged
/// board file it names, when there is one).
pub fn write_options_to(plan: &Plan, path: &Path) -> Result<(), String> {
    write_board(plan)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, &plan.options_text).map_err(|e| format!("{}: {e}", path.display()))
}

/// A cargo command run in `fw/` with the caller's build-shaping variables, the
/// build option ones and the outer `cargo run`'s removed (one source for the
/// build: `fw/.cargo/config.toml`).
pub fn cargo_command(repo: &Path) -> Command {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.current_dir(repo.join("fw"));
    for k in env_to_remove(std::env::vars().map(|(k, _)| k)) {
        cmd.env_remove(k);
    }
    cmd
}

/// Whether this `ks-fw` can run cargo: what [`cargo_command`] runs is a
/// file. `$CARGO` (else `cargo`) with a path separator names it directly;
/// a bare name is looked up in the directories of `PATH`, as the command
/// does. A printer without a Rust toolchain flashes saved images only.
pub fn cargo_available() -> bool {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let cargo = Path::new(&cargo);
    if cargo.components().count() != 1 || cargo.is_absolute() {
        return cargo.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cargo).is_file()))
}

/// The cargo configuration files cargo reads for a build in `repo/fw`
/// that lie outside the tree: `.cargo/config.toml` (or `.cargo/config`) in
/// each directory above `repo`, and those of `$CARGO_HOME` (`~/.cargo`
/// when unset). They can set profiles or target flags that change an image
/// without changing its key or the source id (K-785 review finding 6), so
/// a key records them as `info cargo-config` lines and a build of a
/// request names them.
pub fn cargo_configs_outside(repo: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = repo.ancestors().skip(1).map(|d| d.join(".cargo")).collect();
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
    dirs.extend(home);
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        for name in ["config.toml", "config"] {
            let f = d.join(name);
            if f.is_file() {
                let f = std::fs::canonicalize(&f).unwrap_or(f);
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
    }
    out
}

/// The cargo target directory of a release package's firmware builds,
/// under the data directory ([`kiseki_config::data_dir`]).
pub const PACKAGE_TARGET_DIR: &str = "fw-target";

/// Where cargo puts the build of `fw/`: asked of cargo, so that
/// `CARGO_TARGET_DIR` and a `build.target-dir` in any config are honoured;
/// when neither moves it, a release package builds in
/// `$KISEKI_DATA/fw-target` ([`package_target`]), a checkout in `fw/target`.
pub fn target_dir(repo: &Path) -> Result<PathBuf, String> {
    let reported = cargo_target_dir(repo)?;
    let exe = std::env::current_exe().ok();
    Ok(package_target(
        repo,
        reported,
        packaged(repo, exe.as_deref()),
        &kiseki_config::data_dir(),
    ))
}

/// Whether the tree at `repo` (canonical) is the release package the binary
/// `exe` runs from.
fn packaged(repo: &Path, exe: Option<&Path>) -> bool {
    crate::plan::package_root(exe)
        .and_then(|p| std::fs::canonicalize(p).ok())
        .is_some_and(|p| p == repo)
}

/// The target directory of the tree at `repo` given the one cargo reports:
/// in a release package (`packaged`) cargo's default `fw/target` becomes
/// [`PACKAGE_TARGET_DIR`] in the data directory `data`; anything else (a
/// checkout, or a directory the caller chose) stays.
pub fn package_target(repo: &Path, reported: PathBuf, packaged: bool, data: &Path) -> PathBuf {
    if packaged && reported == repo.join("fw/target") {
        data.join(PACKAGE_TARGET_DIR)
    } else {
        reported
    }
}

/// `target_directory` of `cargo metadata` in `fw/`.
fn cargo_target_dir(repo: &Path) -> Result<PathBuf, String> {
    let out = cargo_command(repo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata failed in fw/: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    target_directory(&text)
        .map(PathBuf::from)
        .ok_or_else(|| "cargo metadata gave no target_directory".to_string())
}

/// Build (or clippy) and write the UF2; `out` copies the results.
pub fn run(plan: &Plan, repo: &Path, out: Option<&Path>) -> Result<(), String> {
    write_options(plan)?;
    let mut cmd = cargo_command(repo);
    cmd.args(&plan.cargo_args);
    // The plan's target directory, which a package moves out of the tree
    // ([`target_dir`]); in a checkout the one cargo chose anyway.
    cmd.env("CARGO_TARGET_DIR", &plan.target_dir);
    for (k, v) in &plan.env_set {
        cmd.env(k, v);
    }
    let status = cmd.status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() {
        return Err(format!("cargo failed ({status})"));
    }
    if plan.cargo_args.first().map(String::as_str) == Some("clippy") {
        return Ok(());
    }
    let _ = writeln!(kiseki_term::stdout(), "elf: {}", plan.elf.display());
    let id = stamp(&plan.elf)?;
    let _ = writeln!(kiseki_term::stdout(), "image id: {id}");
    if plan.frame_check {
        check_stack_frames(repo, &plan.elf)?;
    }
    let mut copies = vec![(plan.elf.clone(), "elf")];
    if let Some(uf2) = &plan.uf2 {
        let elf = std::fs::read(&plan.elf).map_err(|e| format!("{}: {e}", plan.elf.display()))?;
        let (bytes, summary) = kiseki_uf2::rp2040_uf2(&elf)?;
        std::fs::write(uf2, bytes).map_err(|e| format!("{}: {e}", uf2.display()))?;
        let _ = writeln!(kiseki_term::stdout(), "uf2: {} ({summary})", uf2.display());
        copies.push((uf2.clone(), "uf2"));
    }
    if let Some(dir) = out {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for (from, ext) in copies {
            let to = dir.join(format!("{}.{ext}", plan.copy_name));
            std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", to.display()))?;
            let _ = writeln!(kiseki_term::stdout(), "copy: {}", to.display());
        }
    }
    Ok(())
}

/// Write the image id into the linked ELF (K-475,
/// `kiseki_flash::image::stamp_image_id`): after the link, before the UF2
/// and every copy, so each carries it. Idempotent, so an ELF cargo did not
/// relink keeps its id; the file is replaced (atomically, by a rename) only
/// when it changes.
/// Returns the id as shown (eight hex digits).
pub fn stamp(elf: &Path) -> Result<String, String> {
    let mut bytes = std::fs::read(elf).map_err(|e| format!("{}: {e}", elf.display()))?;
    let before = bytes.clone();
    let id = kiseki_flash::image::stamp_image_id(&mut bytes)
        .map_err(|e| format!("{}: cannot write the image id: {e}", elf.display()))?;
    if bytes != before {
        // A temporary file beside it, then a rename: another `ks-fw`
        // reading the shared target ELF sees the old file or the new one,
        // never a truncated one (K-475 review finding 8).
        let tmp = elf.with_extension(format!("stamp-{}", std::process::id()));
        let err = |e: std::io::Error| format!("{}: {e}", tmp.display());
        std::fs::write(&tmp, &bytes).map_err(err)?;
        let renamed = std::fs::metadata(elf)
            .and_then(|m| std::fs::set_permissions(&tmp, m.permissions()))
            .and_then(|()| std::fs::rename(&tmp, elf));
        if let Err(e) = renamed {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: {e}", elf.display()));
        }
    }
    Ok(id.to_string())
}

/// Exit status of `fw/check-stack-frames.sh` when it cannot find an LLVM
/// tool (`fw/llvm-tools.sh`).
const FRAME_CHECK_NO_TOOL: i32 = 3;

/// The command of [`check_stack_frames`] for the binary `exe`.
fn stack_check(repo: &Path, exe: Option<&Path>, elf: &Path) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg(repo.join("fw/check-stack-frames.sh"))
        .args(packaged(repo, exe).then_some("--quiet"))
        .arg(elf)
        .current_dir(repo.join("fw"));
    cmd
}

/// The stack frame check of an image with the stack below the statics
/// (K-618): `fw/check-stack-frames.sh` on the linked ELF. Its output goes
/// to the terminal (in a release package only when it fails, K-885); any
/// failure, a missing tool included, fails the build (and so `flash`): it
/// is never skipped.
fn check_stack_frames(repo: &Path, elf: &Path) -> Result<(), String> {
    let script = repo.join("fw/check-stack-frames.sh");
    let exe = std::env::current_exe().ok();
    let status = stack_check(repo, exe.as_deref(), elf)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", script.display()))?;
    match status.code() {
        Some(0) => Ok(()),
        Some(FRAME_CHECK_NO_TOOL) => Err(format!(
            "the stack frame check ({}) needs the LLVM tools of the Rust toolchain: \
             run `rustup component add llvm-tools` (or put llvm-objdump and llvm-readobj on PATH)",
            script.display()
        )),
        _ => Err(format!(
            "the stack frame check failed ({}, {status}; its output is above): a frame of this \
             image could jump the reserved range below the SRAM, so an overflow might not fault \
             (fw/README.md, \"Sovol Zero toolhead (STM32F103)\")",
            script.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// K-885: only the tree of the package the binary runs from.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn only_the_binarys_own_package_is_packaged() {
        let dir = std::env::temp_dir().join(format!("kiseki-packaged-{}", std::process::id()));
        for d in ["bin", "fw", "configs"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("fw/Cargo.toml"), "").unwrap();
        let root = std::fs::canonicalize(&dir).unwrap();
        let exe = dir.join("bin/ks-fw");
        assert!(packaged(&root, Some(&exe)));
        // A checkout's binary: no fw/ beside it.
        assert!(!packaged(&root, Some(&dir.join("target/debug/ks-fw"))));
        // Another tree than the package's.
        assert!(!packaged(Path::new("/elsewhere"), Some(&exe)));
        // And the check is run quiet exactly there.
        let quiet = |exe: &Path| {
            stack_check(&root, Some(exe), Path::new("image.elf"))
                .get_args()
                .any(|a| a == "--quiet")
        };
        assert!(quiet(&exe));
        assert!(!quiet(&dir.join("target/debug/ks-fw")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// K-853 review finding 4: only a package's cargo default moves.
    #[test]
    fn a_package_builds_in_the_data_directory_unless_told_otherwise() {
        let (repo, data) = (Path::new("/pkg"), Path::new("/data"));
        let default = repo.join("fw/target");
        // Packaged, cargo's default: moved to the data directory.
        assert_eq!(
            package_target(repo, default.clone(), true, data),
            data.join(PACKAGE_TARGET_DIR)
        );
        // Packaged, a directory the user chose: kept.
        assert_eq!(
            package_target(repo, PathBuf::from("/t"), true, data),
            PathBuf::from("/t")
        );
        // A checkout: kept.
        assert_eq!(package_target(repo, default.clone(), false, data), default);
    }
}
