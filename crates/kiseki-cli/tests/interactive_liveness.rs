// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-ah7s (review finding 4): the interactive `kiseki-cli --config F
//! --sim machine` prompt holds the user's drivers (a belted Z drops when
//! they are released) while it waits for the next line.
//!
//! What keeps the session alive meanwhile: the main thread is blocked in a
//! `read_until` on stdin and sends nothing; the `Machine`'s own service
//! thread (`service_loop`: a pass every 20 ms) takes a clock sample, which
//! is the `kiseki/host/alive` lifeline, from every device every 100 ms
//! (the machine layer's clients are sessions). This test runs the REAL
//! binary against the in-memory simulator in real time (the interactive
//! prompt is the one real-time mode) on a bare config: no heater, fan,
//! LED or neopixel, whose periodic `heater/set` and `fan/set` would count
//! as host traffic on their own, and the shortest host-loss timeout (1 s).
//! It enables the drivers, sits at the prompt for 3.5 s (3.5 timeouts of
//! real time; the machine-level tests in `kiseki-machine/tests/liveness.rs`
//! cover ten virtual minutes and measure the gaps on the device), and then
//! asks `status`: still ready with the motors enabled, nothing faulted.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    missing_docs
)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The Ender 3 example without its heaters, fans and neopixel, with the
/// 1 s host-loss timeout on its device.
fn bare_ender3() -> String {
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
    let mut out = String::new();
    let mut skipping = false;
    for l in text.lines() {
        if skipping {
            skipping = l != "}";
            continue;
        }
        if l.starts_with("heater ") || l.starts_with("fan ") || l.starts_with("neopixel ") {
            skipping = l.trim_end().ends_with('{');
            continue;
        }
        out.push_str(l);
        out.push('\n');
        if l.starts_with("    link \"usb\"") {
            out.push_str("    host-loss-timeout 1\n");
        }
    }
    for gone in ["\nheater ", "\nfan ", "\nneopixel "] {
        assert!(!out.contains(gone), "{gone:?} left");
    }
    assert!(out.contains("host-loss-timeout 1"));
    out
}

#[test]
fn the_interactive_prompt_holds_the_drivers_while_it_waits() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-interactive-liveness");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("printer.kdl");
    std::fs::write(&cfg, bare_ender3()).unwrap();
    // `--sim` takes no device lock; the private directory is passed anyway.
    let locks = kiseki_link::owner::private_lock_dir_for_tests();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiseki-cli"))
        .env(kiseki_link::owner::LOCK_DIR_ENV, &locks)
        .arg("--config")
        .arg(&cfg)
        .arg("--board-dir")
        .arg(root().join("configs/boards"))
        .args(["--sim", "machine"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    // Read stdout on a thread so every wait below can have a cap.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        use std::io::BufRead;
        for l in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut s);
        s
    });
    let mut so = String::new();
    let wait_for = |what: &str, needle: &str, so: &mut String, child: &mut std::process::Child| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !so.contains(needle) {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left.max(Duration::from_millis(1))) {
                Ok(l) => {
                    so.push_str(&l);
                    so.push('\n');
                }
                Err(_) => {
                    let _ = child.kill();
                    panic!("stuck waiting for {what} ({needle:?}); stdout so far:\n{so}");
                }
            }
        }
    };
    // `enable` prints nothing, so its effect is seen through `status`: the
    // idle window is counted from the reply that shows the motors enabled.
    stdin.write_all(b"enable\nstatus\n").unwrap();
    stdin.flush().unwrap();
    wait_for(
        "the status reply after `enable` (motors enabled)",
        "state: ready (motors enabled)",
        &mut so,
        &mut child,
    );
    so.clear();
    // The prompt waits, sending nothing, for 3.5 timeouts.
    std::thread::sleep(Duration::from_millis(3_500));
    stdin.write_all(b"status\nquit\nquit\n").unwrap();
    stdin.flush().unwrap();
    drop(stdin);
    wait_for(
        "the status reply after the idle window",
        "state: ",
        &mut so,
        &mut child,
    );
    // The binary's exit, capped.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("stuck waiting for kiseki-cli to exit after `quit`; stdout:\n{so}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    while let Ok(l) = rx.recv_timeout(Duration::from_secs(5)) {
        so.push_str(&l);
        so.push('\n');
    }
    reader.join().unwrap();
    let se = err_reader.join().unwrap();
    println!("stdout:\n{so}\nstderr:\n{se}");
    assert!(status.success(), "{status:?}");
    assert!(
        so.contains("state: ready (motors enabled)"),
        "not Ready after the wait:\n{so}\n{se}"
    );
    assert!(!so.contains("HostLost") && !se.contains("HostLost"));
    assert!(
        !so.to_lowercase().contains("faulted") && !so.contains("drivers released"),
        "{so}"
    );
}
