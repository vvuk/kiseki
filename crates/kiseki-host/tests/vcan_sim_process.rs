// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Review finding 3 of ksk-67fo: a simulated DEVICE on SocketCAN
//! (`kiseki-sim --can`, a separate process) takes no ownership lock, so a
//! host on the same machine can claim the interface and find it. Opt-in
//! like the other vcan tests: ignored by default, run with
//! `--run-ignored only` after creating `vcan0` (or set `KISEKI_VCAN`). Never touches a real
//! CAN interface.
// Real-time test (see docs/development.md, "Time in tests").
#![cfg(target_os = "linux")]
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::can_discovery::{DiscoveryOptions, passive_scan};
use kiseki_link::socketcan_io::SocketCanIo;
use kiseki_time::Clock;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The `kiseki-sim` binary with SocketCAN, built on demand (a test of one
/// package cannot name another package's binary).
fn sim_bin() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let exe = std::env::current_exe().unwrap();
    // target/<profile>/deps/<test>
    let profile_dir = exe.parent().unwrap().parent().unwrap().to_path_buf();
    let mut b = Command::new(env!("CARGO"));
    b.current_dir(&root)
        .args([
            "build",
            "-q",
            "-p",
            "kiseki-sim",
            "--bin",
            "kiseki-sim",
            "--target-dir",
        ])
        .arg(profile_dir.parent().unwrap());
    if profile_dir.file_name().is_some_and(|n| n == "release") {
        b.arg("--release");
    }
    assert!(b.status().unwrap().success(), "building kiseki-sim failed");
    profile_dir.join("kiseki-sim")
}

#[test]
#[ignore = "needs a vcan interface: ip link add dev vcan0 type vcan && ip link set up vcan0 (or KISEKI_VCAN); run with --run-ignored only"]
fn a_host_finds_a_simulated_device_process_on_vcan() {
    let ifname = std::env::var("KISEKI_VCAN").unwrap_or_else(|_| "vcan0".into());
    if !Path::new("/sys/class/net").join(&ifname).exists() || !ifname.starts_with("vcan") {
        eprintln!(
            "SKIP: {ifname} not available (create with: ip link add dev vcan0 type vcan && ip link set up vcan0)"
        );
        return;
    }
    let locks = kiseki_link::owner::private_lock_dir_for_tests();
    let id = format!("ownsim{}", std::process::id());
    let mut sim = Command::new(sim_bin())
        .env(kiseki_link::owner::LOCK_DIR_ENV, &locks)
        .args(["--id", &id, "--can", &ifname])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Wait (blocking read, bounded by the child's own start) for its
    // start line.
    let mut err = sim.stderr.take().unwrap();
    let mut seen = Vec::new();
    let mut b = [0u8; 1];
    while !String::from_utf8_lossy(&seen).contains("Ctrl-C") {
        if err.read(&mut b).unwrap() != 1 {
            let _ = sim.kill();
            panic!("kiseki-sim exited: {}", String::from_utf8_lossy(&seen));
        }
        seen.push(b[0]);
    }

    // The device took no lock: the host's claim (same lock directory)
    // succeeds and the host finds the device.
    let result = (|| {
        let mut io = SocketCanIo::open_discovery(&ifname).map_err(|e| format!("{e}"))?;
        let t = Instant::now();
        loop {
            let s = passive_scan(&mut io, &Clock::real(), &DiscoveryOptions::default())
                .map_err(|e| format!("{e:?}"))?;
            if !s.with_id(&id).is_empty() {
                return Ok(());
            }
            if t.elapsed() > Duration::from_secs(20) {
                return Err(format!("device `{id}` not found: {}", s.id_list()));
            }
        }
    })();
    let _ = sim.kill();
    let _ = sim.wait();
    result.unwrap();
}
