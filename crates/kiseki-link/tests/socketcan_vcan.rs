// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SocketCAN test on `vcan0`; skips (passes with a note) if unavailable.
// Real-time test (see docs/development.md, "Time in tests").
#![allow(clippy::disallowed_methods)]
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_link::canlink::CanLink;
use kiseki_link::socketcan_io::SocketCanIo;
use kiseki_link::{BlockingLink, Link};
use std::time::Duration;

/// One at a time: `vcan_partial_message_never_blocks_a_receive` reads an
/// unfiltered socket, which also sees the round trip's frames when the two
/// run in parallel (seen once in the ksk-67fo fix round).
static VCAN: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn vcan_roundtrip() {
    let _one = VCAN.lock().unwrap_or_else(|p| p.into_inner());
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    let ifname = std::env::var("KISEKI_VCAN").unwrap_or_else(|_| "vcan0".into());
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

/// With a message stopped after its first frame, every receive returns
/// within its deadline and a zero timeout or `try_recv` never blocks.
#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn vcan_partial_message_never_blocks_a_receive() {
    let _one = VCAN.lock().unwrap_or_else(|p| p.into_inner());
    // Never the system lock directory (review finding 4 of ksk-67fo).
    kiseki_link::owner::private_lock_dir_for_tests();
    use kiseki_link::can::{CanFrameIo, Fragmenter};
    use kiseki_link::mem::BlockingCanIo;
    use std::time::Instant;
    let ifname = std::env::var("KISEKI_VCAN").unwrap_or_else(|_| "vcan0".into());
    let (Ok(mut a), Ok(b)) = (SocketCanIo::open(&ifname), SocketCanIo::open(&ifname)) else {
        eprintln!("SKIP: {ifname} not available");
        return;
    };
    let t0 = Instant::now();
    assert!(a.try_recv_frame().unwrap().is_none());
    assert!(a.recv_frame_timeout(Duration::ZERO).unwrap().is_none());
    assert!(t0.elapsed() < Duration::from_millis(5));
    let first = Fragmenter::new(0x202)
        .frames(&[1u8; 20])
        .unwrap()
        .next()
        .unwrap();
    let mut lb = CanLink::new(b, 0x201, 0x202);
    a.try_send_frame(&first).unwrap();
    let mut buf = [0u8; 255];
    for _ in 0..5 {
        let t0 = Instant::now();
        assert_eq!(
            lb.recv_timeout(&mut buf, Duration::from_millis(2)).unwrap(),
            None
        );
        assert!(t0.elapsed() < Duration::from_millis(20));
    }
    let t0 = Instant::now();
    assert_eq!(lb.try_recv(&mut buf).unwrap(), None);
    assert!(t0.elapsed() < Duration::from_millis(5));
}
