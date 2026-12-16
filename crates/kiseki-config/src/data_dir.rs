// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki's one data directory (user decision 2026-12-15): `$KISEKI_DATA`,
//! else `$XDG_DATA_HOME/kiseki`, else `$HOME/.local/share/kiseki`, else
//! `kiseki` in the temporary directory. A variable set to the empty string
//! counts as unset; a relative path is made absolute against the current
//! directory once, here. What lives in it:
//!
//! * `firmware-builds/<YYYYMMDD>-<release>/`: the images a release
//!   package's `ks-fw` saved (`kiseki-fwbuild` `saved`);
//! * `fw-target/`: the cargo target directory of a release package's
//!   firmware builds;
//! * `files/`: the print files, shared by every printer (`ks-printer`);
//! * `state/<printer>/`: one printer's state (API tokens, the
//!   emergency-stop latch, the job journal, firmware upload staging; user
//!   decision 2026-12-15, K-861: under `state/`, so no printer name can
//!   collide with the directories above).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The variable that names the data directory.
pub const ENV: &str = "KISEKI_DATA";

/// The print files, shared by every printer.
pub const FILES: &str = "files";
/// A release package's saved firmware images.
pub const FIRMWARE_BUILDS: &str = "firmware-builds";
/// A release package's firmware cargo target directory.
pub const FW_TARGET: &str = "fw-target";

/// The printers' state directories.
pub const STATE: &str = "state";

/// The directory of the printer `printer`'s state in the data directory
/// `root`: `root/state/<printer>`; refused for a name that is not a
/// directory name at all (empty, `.`, `..`, a slash).
pub fn printer_dir(root: &Path, printer: &str) -> Result<PathBuf, String> {
    if matches!(printer, "" | "." | "..") || printer.contains(['/', '\\']) {
        return Err(format!(
            "the printer name `{printer}` (the config file's name) is not a directory name"
        ));
    }
    Ok(root.join(STATE).join(printer))
}

/// Where earlier layouts kept the printer `printer`'s state in the data
/// directory `root`, newest first: `root/<printer>` (K-853, and every
/// default data directory before it) and `root` itself (`--data` naming
/// the printer's own directory, before K-853). An emergency-stop latch in
/// either still counts as set (`ks-printer`).
pub fn old_printer_dirs(root: &Path, printer: &str) -> Result<[PathBuf; 2], String> {
    printer_dir(root, printer)?;
    Ok([root.join(printer), root.to_path_buf()])
}

/// The data directory of this process's environment.
pub fn data_dir() -> PathBuf {
    data_dir_from(|k| std::env::var_os(k))
}

/// The data directory for the environment `var` reads (module docs).
pub fn data_dir_from(var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    candidates_from(var)
        .into_iter()
        .next()
        .unwrap_or_else(|| absolute(std::env::temp_dir().join("kiseki")))
}

/// Every data directory a process could have chosen from this process's
/// environment ([`candidates_from`]).
pub fn candidates() -> Vec<PathBuf> {
    candidates_from(|k| std::env::var_os(k))
}

/// The data directories of `$KISEKI_DATA`, `$XDG_DATA_HOME/kiseki` and
/// `$HOME/.local/share/kiseki`, in that order, the unset ones left out and
/// each once. The first is the data directory; the others are where a
/// process with less of this environment (a daemon under the systemd user
/// manager, which reads no shell profile) would put it. A check that must
/// fail closed (the emergency-stop latch of a one-shot) looks at all.
pub fn candidates_from(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let set = |k: &str| var(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut v: Vec<PathBuf> = Vec::new();
    for d in [
        set(ENV),
        set("XDG_DATA_HOME").map(|d| d.join("kiseki")),
        set("HOME").map(|h| h.join(".local/share/kiseki")),
    ]
    .into_iter()
    .flatten()
    .map(absolute)
    {
        if !v.contains(&d) {
            v.push(d);
        }
    }
    v
}

/// `p` made absolute against the current directory (as given when that
/// fails): a relative data directory means the same place to every child
/// process and every `cargo` run from another directory.
pub fn absolute(p: PathBuf) -> PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> PathBuf {
        data_dir_from(|k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| OsString::from(v))
        })
    }

    #[test]
    fn kiseki_data_wins_then_xdg_then_home() {
        let all = [
            ("KISEKI_DATA", "/k"),
            ("XDG_DATA_HOME", "/x"),
            ("HOME", "/h"),
        ];
        assert_eq!(with(&all), PathBuf::from("/k"));
        assert_eq!(with(&all[1..]), PathBuf::from("/x/kiseki"));
        assert_eq!(with(&all[2..]), PathBuf::from("/h/.local/share/kiseki"));
        assert_eq!(with(&[]), absolute(std::env::temp_dir().join("kiseki")));
    }

    #[test]
    fn a_relative_data_directory_is_made_absolute() {
        let d = with(&[("KISEKI_DATA", "rel/d")]);
        assert!(d.is_absolute() && d.ends_with("rel/d"), "{}", d.display());
        assert_eq!(
            Some(d.clone()),
            std::env::current_dir().ok().map(|c| c.join("rel/d"))
        );
        let x = with(&[("XDG_DATA_HOME", "x")]);
        assert!(
            x.is_absolute() && x.ends_with("x/kiseki"),
            "{}",
            x.display()
        );
        assert!(with(&[("HOME", "h")]).is_absolute());
    }

    #[test]
    fn the_candidates_are_every_set_variable_once() {
        let c = |vars: &[(&str, &str)]| {
            candidates_from(|k| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| OsString::from(v))
            })
        };
        let all = [
            ("KISEKI_DATA", "/k"),
            ("XDG_DATA_HOME", "/x"),
            ("HOME", "/h"),
        ];
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            c(&all),
            [p("/k"), p("/x/kiseki"), p("/h/.local/share/kiseki")]
        );
        assert_eq!(c(&all[1..]), [p("/x/kiseki"), p("/h/.local/share/kiseki")]);
        // The same directory twice: once.
        assert_eq!(
            c(&[("KISEKI_DATA", "/h/.local/share/kiseki"), ("HOME", "/h")]),
            [p("/h/.local/share/kiseki")]
        );
        assert_eq!(c(&[("KISEKI_DATA", "")]), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_printer_state_is_under_state_and_any_directory_name_is_taken() {
        let root = Path::new("/d");
        assert_eq!(
            printer_dir(root, "ender3"),
            Ok(PathBuf::from("/d/state/ender3"))
        );
        // The names of the shared directories are printer names like any
        // other (K-861): they cannot collide under `state/`.
        for name in [FILES, FIRMWARE_BUILDS, FW_TARGET, STATE, "Files", ".hidden"] {
            assert_eq!(
                printer_dir(root, name),
                Ok(root.join("state").join(name)),
                "{name}"
            );
        }
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            assert!(printer_dir(root, bad).is_err(), "{bad}");
            assert!(old_printer_dirs(root, bad).is_err(), "{bad}");
        }
        assert_eq!(
            old_printer_dirs(root, "ender3"),
            Ok([PathBuf::from("/d/ender3"), PathBuf::from("/d")])
        );
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        let v = [("KISEKI_DATA", ""), ("XDG_DATA_HOME", ""), ("HOME", "/h")];
        assert_eq!(with(&v), PathBuf::from("/h/.local/share/kiseki"));
        assert_eq!(
            with(&[("KISEKI_DATA", ""), ("HOME", "")]),
            absolute(std::env::temp_dir().join("kiseki"))
        );
    }
}
