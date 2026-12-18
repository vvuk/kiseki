// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `ks-gui` binary is GPL-3.0 (Slint): no other crate of the
//! repository may depend on `kiseki-gui` or on Slint.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;

/// Every `Cargo.toml` below `dir` (not into `target`, `node_modules`).
fn manifests(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name();
        if p.is_dir() {
            if name != "target" && name != "node_modules" && name != ".git" && name != ".jj" {
                manifests(&p, out);
            }
        } else if name == "Cargo.toml" {
            out.push(p);
        }
    }
}

#[test]
fn nothing_else_depends_on_the_gui_crate_or_slint() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    manifests(&root.join("crates"), &mut all);
    manifests(&root.join("fw"), &mut all);
    all.push(root.join("Cargo.toml"));
    assert!(all.len() > 20, "found {} manifests", all.len());
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    for m in all {
        if m.canonicalize().unwrap() == own.canonicalize().unwrap() {
            continue;
        }
        let text = std::fs::read_to_string(&m).unwrap();
        for l in text.lines() {
            let l = l.trim();
            if l.starts_with('#') {
                continue;
            }
            let key = l.split(['=', '.', ' ']).next().unwrap_or("");
            assert!(
                !(key == "kiseki-gui"
                    || key == "slint"
                    || key.starts_with("slint-")
                    || key.starts_with("i-slint-")),
                "{}: `{l}`: a crate that is not kiseki-gui depends on it; the ks-gui binary is GPL-3.0",
                m.display()
            );
        }
    }
}
