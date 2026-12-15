// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-device board check --effective` checks what `board check` checks
//! (K-807).

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn check(file: &Path, effective: bool) -> (Output, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ks-device"));
    c.args(["board", "check"]).arg(file);
    if effective {
        c.arg("--effective");
    }
    let o = c
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    (o, err)
}

/// The same exit code and the same diagnostics, with and without
/// `--effective`: a layering warning, a bad eddy-probe value, a file that
/// does not load.
#[test]
fn effective_checks_what_board_check_checks() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("board-check-effective");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let boards = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards");
    for b in ["btt-eddy-usb", "btt-octopus-v1.1"] {
        let name = format!("{b}.board.kdl");
        std::fs::copy(boards.join(&name), dir.join(name)).unwrap();
    }
    let my = |body: &str| {
        format!("format-version 1\nbased-on \"btt-eddy-usb\"\nboard {{ name \"mine\"; }}\n{body}")
    };
    let cases = [
        (
            "warned",
            my("output \"SPARE\" pin=\"gpio20\"\nremove output \"SPARE\"\n"),
            0,
            "takes out output",
        ),
        (
            "probe",
            my("eddy-probe \"LDC\" {\n    reference-clock \"external\" hz=\"x\"\n}\n"),
            1,
            "expected a number",
        ),
    ];
    let mut files: Vec<_> = cases
        .iter()
        .map(|(id, text, code, want)| {
            let f = dir.join(format!("{id}.board.kdl"));
            std::fs::write(&f, text).unwrap();
            (f, *code, *want)
        })
        .collect();
    // An abstract base: no `mcu`.
    files.push((dir.join("btt-octopus-v1.1.board.kdl"), 1, "missing `mcu`"));
    for (f, code, want) in files {
        let (plain, e1) = check(&f, false);
        let (eff, e2) = check(&f, true);
        assert_eq!(plain.status.code(), Some(code), "{e1}");
        assert_eq!(eff.status.code(), Some(code), "{e2}");
        assert!(e1.contains(want), "{e1}");
        assert_eq!(e1, e2);
        assert!(!e2.contains("error: error"), "{e2}");
        let out = String::from_utf8_lossy(&eff.stdout);
        assert!(out.contains("format-version 1"), "{out}");
    }
}
