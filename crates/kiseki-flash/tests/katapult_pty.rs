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
    assert!(ok.contains("came back as skr"), "{ok}");
    assert_eq!(out.flash.as_deref(), Some(image().as_slice()));
    assert!(out.completed);
}

#[test]
fn a_bootloader_on_another_usb_path_is_refused() {
    let _g = lock();
    let b = Bench::new("other");
    let w = b.board_then_katapult("1-1.3", "1-4");
    let e = b.run(Request::default()).unwrap_err();
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::Failed);
    assert!(e.message.contains("no Katapult device"), "{e}");
    assert!(e.message.contains("USB 1-4"), "{e}");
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
    assert!(e.message.contains("enabled and holding"), "{e}");
    assert!(!out.entered, "the board was reset");
}

#[test]
fn a_board_already_in_katapult_by_port() {
    let _g = lock();
    let b = Bench::new("already");
    let (node, w) = b.katapult_only("1-1.3");
    let r = b.run(Request {
        port: Some(node.display().to_string()),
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
    // another process holds the node's serial lock
    let lockfile = kiseki_link::owner::lock_dir()
        .join(kiseki_link::owner::serial_lock_name(&node.display().to_string()).unwrap());
    let mut held = std::process::Command::new("flock")
        .args(["-x", "-n"])
        .arg(&lockfile)
        .args(["sleep", "30"])
        .spawn()
        .unwrap();
    let t0 = std::time::Instant::now();
    while !lockfile.exists() && t0.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let e = b
        .run(Request {
            port: Some(node.display().to_string()),
            ..Default::default()
        })
        .unwrap_err();
    let _ = held.kill();
    let _ = held.wait();
    let out = w.finish();
    assert_eq!(e.kind, ExitKind::Refused);
    assert_eq!(out.received, 0);
}
