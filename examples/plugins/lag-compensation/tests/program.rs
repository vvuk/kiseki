// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Started by hand, the program says that Kiseki starts it.

#[test]
fn it_does_not_run_by_hand() {
    let r = std::process::Command::new(env!("CARGO_BIN_EXE_lag_compensation"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&r.stderr);
    assert!(
        !r.status.success() && said.contains("the daemon starts it"),
        "{said}"
    );
}
