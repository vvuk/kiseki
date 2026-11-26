// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SocketCAN test on `vcan0`; skips (passes with a note) if unavailable.
#![cfg(feature = "socketcan")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_link::canlink::CanLink;
use bullet_link::socketcan_io::SocketCanIo;
use bullet_link::{BlockingLink, Link};
use std::time::Duration;

#[test]
fn vcan_roundtrip() {
    let ifname = std::env::var("BULLET_VCAN").unwrap_or_else(|_| "vcan0".into());
    let (Ok(a), Ok(b)) = (SocketCanIo::open(&ifname), SocketCanIo::open(&ifname)) else {
        eprintln!(
            "SKIP: {ifname} not available (create with: ip link add dev vcan0 type vcan && ip link set up vcan0)"
        );
        return;
    };
    let mut la = CanLink::new(a, 0x101, 0x102);
    let mut lb = CanLink::new(b, 0x102, 0x101);
    let msg: Vec<u8> = (0..200u8).collect();
    la.send(&msg).unwrap();
    let mut buf = [0u8; 255];
    let n = lb
        .recv_timeout(&mut buf, Duration::from_secs(1))
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], &msg[..]);
}
