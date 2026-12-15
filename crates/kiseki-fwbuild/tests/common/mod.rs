// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test lines are written `SUBCOMMAND INPUT flags`, the form before
//! K-775; [`modern`] spells them as the tool takes them now (`--config
//! INPUT`, `--board INPUT`, `--test-config INPUT`). Tests of the command
//! line itself give the new spelling directly.
#![allow(dead_code)]

use std::path::Path;

pub mod pkg;

const SUBCOMMANDS: [&str; 6] = [
    "build",
    "flash",
    "debug-run",
    "plan",
    "clippy",
    "options-file",
];

/// `v` (a subcommand first; anything else is left as it is) with its first positional
/// INPUT turned into the flag that names it: `--board` when the old bool
/// flag stands in the line, `--test-config` when the file is a test config,
/// else `--config`.
pub fn modern(v: &[String]) -> Vec<String> {
    let mut v = v.to_vec();
    if !v.first().is_some_and(|w| SUBCOMMANDS.contains(&w.as_str())) {
        return v;
    }
    let Some(input) = v.get(1).filter(|w| !w.starts_with('-')).cloned() else {
        return v;
    };
    v.remove(1);
    let board = v.iter().position(|w| w == "--board");
    let flag = if let Some(i) = board {
        v.remove(i);
        "--board"
    } else if is_test_config(&input) {
        "--test-config"
    } else {
        "--config"
    };
    v.insert(1, input);
    v.insert(1, flag.into());
    v
}

fn is_test_config(input: &str) -> bool {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    [Path::new(input).to_path_buf(), root.join(input)]
        .iter()
        .any(|p| {
            p.extension().is_some_and(|e| e == "kdl")
                && std::fs::read_to_string(p)
                    .is_ok_and(|s| s.lines().any(|l| l.starts_with("test-build")))
        })
}

/// [`kiseki_fwbuild::args::parse`] of a line in the form before K-775.
pub fn parse(v: &[String]) -> Result<kiseki_fwbuild::args::Args, String> {
    let mut v = v.to_vec();
    if !v.first().is_some_and(|w| SUBCOMMANDS.contains(&w.as_str())) {
        v.insert(0, "build".into());
    }
    kiseki_fwbuild::args::parse(&modern(&v))
}

/// [`modern`] of words given as `&str`.
pub fn modern_strs(v: &[&str]) -> Vec<String> {
    modern(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}
