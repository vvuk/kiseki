// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Ctrl-C during a Katapult transfer on the system environment (its own
//! test binary: the signal handling is process-wide). SIGINT is raised in
//! this process by the simulated Katapult after some blocks; the transfer
//! stops between blocks, the bootloader is left waiting without COMPLETE,
//! the run reports a partial image and how to recover, and the process
//! lives on (the handler counted the signal instead of ending it).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

#[path = "katapult_common/mod.rs"]
mod common;

use common::*;
use kiseki_flash::{ExitKind, Request};
use std::sync::atomic::Ordering;

#[test]
fn ctrl_c_stops_between_blocks_and_leaves_katapult_waiting() {
    let _g = lock();
    let b = Bench::new("intr");
    let (node, w) = b.katapult_only("1-1.3");
    // CONNECT (8), the two read-back checks before writing (12 each), ten
    // 76-byte SEND_BLOCK frames: the signal is raised on the tenth block,
    // whose reply waits until the signal is counted.
    RAISE_SIGINT_AFTER.store(8 + 2 * 12 + 76 * 10, Ordering::SeqCst);
    let e = b
        .run(Request {
            port: Some(node.display().to_string()),
            yes: true,
            ..Default::default()
        })
        .unwrap_err();
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::InBootloader, "{e}");
    assert!(
        e.message
            .to_string()
            .starts_with("flash interrupted at block"),
        "{e}"
    );
    assert!(e.message.to_string().contains("PARTIAL image"), "{e}");
    assert!(
        e.message
            .to_string()
            .contains(&format!("--port {}", node.display())),
        "{e}"
    );
    assert!(!out.completed, "COMPLETE was sent");
    // stopped right after the block during which the signal was counted:
    // no block was sent after it (40 in the image)
    let frames = (out.received - 8 - 2 * 12) / 76;
    assert_eq!(frames, 10, "{frames} blocks sent");
    assert!(
        e.message
            .to_string()
            .starts_with("flash interrupted at block 11 of 40"),
        "{e}"
    );
}
