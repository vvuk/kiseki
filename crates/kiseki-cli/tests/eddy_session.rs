// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The X/Y refusal during an eddy-probe calibration session (user decision
//! 2026-12-02) through the CLI's `machine` commands on the simulator: the
//! machine layer refuses, so the CLI path is covered as well as the
//! daemon's.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    missing_docs
)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn xy_move_is_refused_during_a_calibration_session() {
    let locks = kiseki_link::owner::private_lock_dir_for_tests();
    let out = Command::new(env!("CARGO_BIN_EXE_kiseki-cli"))
        .env(kiseki_link::owner::LOCK_DIR_ENV, &locks)
        .arg("--config")
        .arg(root().join("configs/printers/ender3-skr-mini.kdl"))
        .args([
            "--sim",
            "machine",
            "enable; home x y; eddy-probe-calibrate start; move X10",
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "{text}");
    assert!(
        text.contains("X/Y must stay at the calibration point"),
        "{text}"
    );
}
