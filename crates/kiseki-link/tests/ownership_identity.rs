// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Review finding 2 of ksk-67fo at the link level: opening a serial node
//! by path also takes the USB identity of the board behind it, so a board
//! another process owns by id (`usb-<id>.lock`, held while its port is
//! closed) is refused under its node's name and not one byte reaches it.
//! The board is a pty named by a fake `/dev/serial/by-id` link (the
//! identity roots are injectable); a real USB tty's sysfs record is
//! covered by the owner unit tests and hardware test 225.
#![cfg(feature = "serial")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_link::owner::{
    IdentityRoots, OwnershipError, USB_NAME_PREFIX, USB_NAME_SUFFIX, private_lock_dir_for_tests,
    set_identity_roots, usb_id_lock_name,
};
use kiseki_link::serial::{SerialLink, SerialLinkError};
use serialport::SerialPort;

#[test]
fn an_identity_lock_refuses_opens_by_path() {
    let locks = private_lock_dir_for_tests();
    let dir = std::env::temp_dir().join(format!("kiseki-ident-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let by_id = dir.join("by-id");
    let sys = dir.join("sys");
    std::fs::create_dir_all(&by_id).unwrap();
    std::fs::create_dir_all(&sys).unwrap();
    let (master, slave) = serialport::TTYPort::pair().unwrap();
    let path = slave.name().unwrap();
    std::os::unix::fs::symlink(
        &path,
        by_id.join(format!("{USB_NAME_PREFIX}own67test{USB_NAME_SUFFIX}")),
    )
    .unwrap();
    set_identity_roots(Some(IdentityRoots { sys, by_id }));

    // Another process owns the board by id only (its port closed): a
    // descriptor of our own outside the registry stands in for it.
    let lock = locks.join(usb_id_lock_name("own67test"));
    let other = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)
        .unwrap();
    other.try_lock().unwrap();

    match SerialLink::open(&path) {
        Err(SerialLinkError::Owned(OwnershipError::InUse { device, .. })) => {
            assert!(device.contains("USB device `own67test`"), "{device}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(
        master.bytes_to_read().unwrap(),
        0,
        "bytes reached the board"
    );

    drop(other);
    let link = SerialLink::open(&path).unwrap();
    // Now we hold the identity: a foreign descriptor is refused.
    let probe = std::fs::File::open(&lock).unwrap();
    assert!(probe.try_lock().is_err());
    drop(link);
    assert!(probe.try_lock().is_ok(), "released with the link");
    set_identity_roots(None);
    drop(slave);
    let _ = std::fs::remove_dir_all(&dir);
}
