// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `katapult` method end to end on the system environment: real serial
//! paths, ownership locks, the sysfs and by-id lookups, a raw serial port.
//! A simulated board (fw-core on a pty) enters its bootloader on request;
//! a watcher then "re-enumerates" it as a simulated Katapult on a new pty
//! registered in a private sysfs tree under a USB port path, and after
//! COMPLETE as a new simulated board with the written image's build hash.
//! Real time (ptys); every wait is bounded. No real board is touched: the
//! by-id directory, sysfs root, `/dev` root and lock directory are private.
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

#[test]
fn flashes_through_katapult_and_comes_back() {
    let _g = lock();
    let b = Bench::new("ok");
    let w = b.board_then_katapult("1-1.3", "1-1.3");
    let r = b.run(Request::default());
    let out = w.finish();
    let ok = r.unwrap();
    assert!(ok.contains("ready as 'skr'"), "{ok}");
    assert_eq!(out.flash.as_deref(), Some(image().as_slice()));
    assert!(out.completed);
}

/// A CAN bridge image (tty at `-if01`, USB id 1d50:606f): the reboot finds
/// the application by its by-id name and so does the wait for the new
/// image; the VID:PID is never consulted (docs/can-bridge-proposal.md).
#[test]
fn a_bridge_image_is_found_at_if01_before_and_after() {
    let _g = lock();
    let b = Bench::new("bridge").bridge_image();
    let w = b.board_then_katapult("1-1.3", "1-1.3");
    let r = b.run(Request::default());
    let out = w.finish();
    let ok = r.unwrap();
    assert!(ok.contains("ready as 'skr'"), "{ok}");
    assert_eq!(out.flash.as_deref(), Some(image().as_slice()));
}

#[test]
fn a_bootloader_on_another_usb_path_is_refused() {
    let _g = lock();
    let b = Bench::new("other");
    let w = b.board_then_katapult("1-1.3", "1-4");
    let e = b.run(Request::default()).unwrap_err();
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.to_string().contains("no Katapult device"), "{e}");
    assert!(e.message.to_string().contains("USB 1-4"), "{e}");
    assert_eq!(out.received, 0, "bytes reached the other bootloader");
}

#[test]
fn an_energised_board_is_never_reset() {
    let _g = lock();
    let b = Bench::new("energised");
    let w = b.board_then_katapult_with("1-1.3", "1-1.3", true);
    let e = b.run(Request::default()).unwrap_err();
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::Refused);
    assert!(e.message.to_string().contains("enabled and holding"), "{e}");
    assert!(!out.entered, "the board was reset");
}

#[test]
fn a_board_already_in_katapult_by_port() {
    let _g = lock();
    let b = Bench::new("already");
    let (node, w) = b.katapult_only("1-1.3");
    let r = b.run(Request {
        port: Some(node.display().to_string()),
        yes: true,
        ..Default::default()
    });
    let out = w.finish();
    r.unwrap();
    assert_eq!(out.flash.as_deref(), Some(image().as_slice()));
}

#[test]
fn a_held_katapult_node_is_not_opened_twice() {
    let _g = lock();
    let b = Bench::new("held");
    let (node, w) = b.katapult_only("1-1.3");
    // Another holder of the node's serial lock: a descriptor of our own
    // (flock locks of two open files conflict even in one process). No
    // child process: an earlier `flock ... sleep 30` left its `sleep`
    // running past the test (review note 16).
    let lockfile = kiseki_link::owner::lock_dir()
        .join(kiseki_link::owner::serial_lock_name(&node.display().to_string()).unwrap());
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lockfile)
        .unwrap();
    held.try_lock().unwrap();
    let e = b
        .run(Request {
            port: Some(node.display().to_string()),
            yes: true,
            ..Default::default()
        })
        .unwrap_err();
    drop(held);
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(out.received, 0);
}
