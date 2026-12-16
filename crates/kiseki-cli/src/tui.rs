// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks tui`: starts `ks-tui` (crate `kiseki-tui`), the full-screen front
//! end, in place of `ks` (docs/proposals/tui-proposal.md section 3.5). It
//! is looked for next to `ks`, then on `PATH`; `--socket` is passed on
//! when `ks` was given one, and `--http`, `--token`, `--token-file` when
//! `ks tui` was.

use crate::cli::TuiArgs;
use crate::client::{Fail, Res};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The program's file name.
pub const KS_TUI: &str = "ks-tui";

/// What is said when `ks-tui` is not found.
pub const NOT_FOUND: &str = "`ks-tui` is not installed next to ks or on PATH";

fn runnable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Where `ks-tui` is: in the directory of `exe` (this `ks`), else in the
/// first directory of `path` (a `PATH` value) that has it.
pub fn find(exe: Option<&Path>, path: Option<&OsStr>) -> Option<PathBuf> {
    let beside = exe
        .and_then(Path::parent)
        .map(|d| d.join(KS_TUI))
        .filter(|p| runnable(p));
    beside.or_else(|| {
        std::env::split_paths(path?)
            .filter(|d| !d.as_os_str().is_empty())
            .map(|d| d.join(KS_TUI))
            .find(|p| runnable(p))
    })
}

/// The arguments `ks-tui` gets: `--socket` when `ks` was given one, and
/// `--http`, `--token`, `--token-file` when `ks tui` was.
pub fn args(sock: Option<&Path>, a: &TuiArgs) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    if let Some(s) = sock {
        v.extend(["--socket".into(), s.as_os_str().to_owned()]);
    }
    if let Some(h) = &a.http {
        v.extend(["--http".into(), h.into()]);
    }
    if let Some(t) = &a.token {
        v.extend(["--token".into(), t.into()]);
    }
    if let Some(f) = &a.token_file {
        v.extend(["--token-file".into(), f.as_os_str().to_owned()]);
    }
    v
}

/// The `ks-tui` at `p` is this build's version: its `--version` says
/// `ks-tui X` with X this crate's version. Refused otherwise (a stale or
/// foreign `ks-tui`, or one too old to say its version).
pub fn check_version(p: &Path) -> Res {
    let want = env!("CARGO_PKG_VERSION");
    let o = std::process::Command::new(p)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| Fail::failed(format!("{}: {e}", p.display())))?;
    let said = String::from_utf8_lossy(&o.stdout);
    let got = said
        .trim()
        .strip_prefix("ks-tui ")
        .filter(|_| o.status.success());
    match got {
        Some(v) if v == want => Ok(()),
        Some(v) => Err(Fail::failed(format!(
            "{} is version {v}, this ks {want}: install ks and ks-tui from one package",
            p.display()
        ))),
        None => Err(Fail::failed(format!(
            "{} does not say its version (too old, or not ks-tui); this ks is {want}: \
             install ks and ks-tui from one package",
            p.display()
        ))),
    }
}

/// `ks tui`: refused (exit 64) without a terminal; else `ks-tui` replaces
/// this process (exit 1 when it is not found, is of another version, or
/// cannot start).
pub fn main(sock: Option<&Path>, a: &TuiArgs) -> Res<u8> {
    use std::os::unix::process::CommandExt as _;
    if !crate::console::editor_terminal() {
        return Err(Fail::usage(
            "tui: needs a terminal on stdin and stdout (and TERM other than dumb); \
             use `ks console` instead",
        ));
    }
    let exe = std::env::current_exe().ok();
    let path = std::env::var_os("PATH");
    let Some(p) = find(exe.as_deref(), path.as_deref()) else {
        return Err(Fail::failed(NOT_FOUND));
    };
    check_version(&p)?;
    // Only returns on failure.
    let e = std::process::Command::new(&p).args(args(sock, a)).exec();
    Err(Fail::failed(format!("{}: {e}", p.display())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-cli-tui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(d: &Path, mode: u32) -> PathBuf {
        let p = d.join(KS_TUI);
        std::fs::write(&p, "").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[test]
    fn ks_tui_is_found_beside_ks_then_on_path() {
        let a = dir("a");
        let b = dir("b");
        let c = dir("c");
        let path = std::env::join_paths([&c, &b]).unwrap();
        let ks = a.join("ks");
        // Nowhere.
        assert_eq!(find(Some(&ks), Some(&path)), None);
        assert_eq!(find(None, None), None);
        // On PATH (the first directory that has it).
        let pb = put(&b, 0o755);
        assert_eq!(find(Some(&ks), Some(&path)), Some(pb.clone()));
        // A file that cannot run does not count.
        put(&c, 0o644);
        assert_eq!(find(Some(&ks), Some(&path)), Some(pb));
        // Beside ks wins.
        let pa = put(&a, 0o755);
        assert_eq!(find(Some(&ks), Some(&path)), Some(pa));
        for d in [a, b, c] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// A `ks-tui` of another version, or one that does not say its
    /// version, is refused with a message that says so.
    #[test]
    fn a_ks_tui_of_another_version_is_refused() {
        let d = dir("v");
        let p = d.join(KS_TUI);
        let script = |body: &str| {
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let want = env!("CARGO_PKG_VERSION");
        script(&format!("echo 'ks-tui {want}'"));
        check_version(&p).unwrap();
        script("echo 'ks-tui 0.0.0-other'");
        let e = check_version(&p).unwrap_err();
        assert!(
            e.msg.contains("is version 0.0.0-other, this ks")
                && e.msg.contains("install ks and ks-tui from one package"),
            "{e:?}"
        );
        script("echo 'error: unexpected argument' >&2; exit 64");
        let e = check_version(&p).unwrap_err();
        assert!(e.msg.contains("does not say its version"), "{e:?}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_socket_is_passed_on_when_given() {
        let none = TuiArgs::default();
        assert!(args(None, &none).is_empty());
        assert_eq!(
            args(Some(Path::new("/run/k.sock")), &none),
            vec![OsString::from("--socket"), OsString::from("/run/k.sock")]
        );
    }

    /// Review finding 8 of TUI stage 2: `ks tui` passes the upload's
    /// address and credential on, as `ks tui` parses them.
    #[test]
    fn the_upload_flags_are_passed_on() {
        use clap::Parser as _;
        let cli = crate::cli::Cli::try_parse_from([
            "ks",
            "tui",
            "--http",
            "10.0.0.2:8780",
            "--token-file",
            "/etc/k/token",
        ])
        .unwrap();
        let a = match &cli.cmd {
            crate::cli::Cmd::Tui(a) => a.clone(),
            c => unreachable!("{c:?}"),
        };
        assert_eq!(
            args(None, &a),
            ["--http", "10.0.0.2:8780", "--token-file", "/etc/k/token"]
                .map(OsString::from)
                .to_vec()
        );
        let a = TuiArgs {
            token: Some("t0k".into()),
            ..TuiArgs::default()
        };
        assert_eq!(
            args(Some(Path::new("/s")), &a),
            ["--socket", "/s", "--token", "t0k"]
                .map(OsString::from)
                .to_vec()
        );
        // One credential only.
        assert!(
            crate::cli::Cli::try_parse_from(["ks", "tui", "--token", "a", "--token-file", "b"])
                .is_err()
        );
    }
}
