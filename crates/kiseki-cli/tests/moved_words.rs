// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hint of `ks` for device-level words, and what it leaves alone.

#![allow(clippy::unwrap_used)]

use std::process::Command;

fn run(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_ks"))
        .args(args)
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_moved_command_points_at_ks_device() {
    let (ok, e) = run(&["identify"]);
    assert!(!ok);
    assert!(e.contains("moved to `ks-device`"), "{e}");
}

#[test]
fn sim_is_not_sent_to_ks_device() {
    let (ok, e) = run(&["--sim", "status"]);
    assert!(!ok);
    assert!(
        !e.contains("moved to `ks-device`") && !e.contains("ks-device --sim"),
        "{e}"
    );
}
