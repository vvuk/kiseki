// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The real binaries: `ks-printer serve --sim --socket SOCK` and
//! `ks --socket SOCK ...` (real time, the simulation held to 20x;
//! the daemon is stopped at
//! the end of each test).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real-time test of real processes.
#![allow(clippy::disallowed_methods)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cli() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ks"))
}

/// `ks-printer`, built beside this crate's binary. With the feature
/// `test-hooks`, as the printer's own tests build it: this build replaces
/// the binary they run (`CARGO_BIN_EXE_ks-printer` is the same path),
/// and one without the hooks would break them mid-run.
fn printer() -> PathBuf {
    let me = cli();
    let profile_dir = me.parent().unwrap().to_path_buf();
    let mut b = Command::new(env!("CARGO"));
    b.current_dir(root())
        .args([
            "build",
            "-q",
            "-p",
            "kiseki-printer",
            "--features",
            "test-hooks",
        ])
        .arg("--target-dir")
        .arg(profile_dir.parent().unwrap());
    if profile_dir.file_name().is_some_and(|n| n == "release") {
        b.arg("--release");
    }
    assert!(b.status().unwrap().success(), "building ks-printer");
    profile_dir.join("ks-printer")
}

struct Daemon {
    child: Child,
    dir: PathBuf,
    sock: PathBuf,
}

impl Daemon {
    fn start(name: &str) -> Daemon {
        Daemon::start_with(
            name,
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            &[],
            "20",
            "printer ender3-skr-mini-test-fixture: idle",
        )
    }

    fn start_with(name: &str, config: &str, extra: &[&str], pace: &str, ready: &str) -> Daemon {
        let dir =
            std::env::temp_dir().join(format!("kiseki-cli-bin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("k.sock");
        let child = Command::new(printer())
            .current_dir(root())
            .args(["serve", "--config", config, "--sim", "--sim-pace", pace])
            .args(extra)
            .arg("--socket")
            .arg(&sock)
            .arg("--no-listen")
            .arg("--data")
            .arg(dir.join("data"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let d = Daemon { child, dir, sock };
        // Wait (capped) for the socket and an idle printer.
        for _ in 0..200 {
            if d.sock.exists() && d.cli(&["status"]).stdout_text().contains(ready) {
                return d;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("ks-printer did not come up");
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(cli());
        c.arg("--socket").arg(&self.sock).args(args);
        c
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

trait Text {
    fn stdout_text(&self) -> String;
    fn stderr_text(&self) -> String;
}

impl Text for Output {
    fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into()
    }
    fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into()
    }
}

#[test]
fn commands_batch_skip_dwell_console_and_exit_codes() {
    let d = Daemon::start("a");
    let o = d.cli(&["status"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        o.stdout_text()
            .starts_with("printer ender3-skr-mini-test-fixture: idle")
    );
    assert_eq!(d.cli(&["enable"]).status.code(), Some(0));
    let f = d.dir.join("b.gcode");
    std::fs::write(&f, "G28\nG1 X50 F6000\nG4 P100\n").unwrap();
    let o = d.cli(&["batch", f.to_str().unwrap(), "--stats"]);
    assert_eq!(o.status.code(), Some(0), "{}", o.stderr_text());
    assert!(
        o.stdout_text().contains("motion: 1 moves"),
        "{}",
        o.stdout_text()
    );
    let o = d.cli(&["skip-dwell"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout_text().contains("no dwell"));
    // Refused by the machine: 1.
    let o = d.cli(&["gcode", "FOO"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        o.stderr_text().starts_with("error: refused: "),
        "{}",
        o.stderr_text()
    );
    // Usage: 64; --daemon is refused.
    assert_eq!(d.cli(&["dance"]).status.code(), Some(64));
    let o = Command::new(cli())
        .args(["--daemon", "status"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(64));
    assert!(o.stderr_text().contains("drop --daemon"));
    // A scripted console: stdin is a pipe, lines in order, stops at the
    // first failure.
    let mut ch = d
        .cmd(&["console"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin
        .take()
        .unwrap()
        .write_all(b"G1 X10 F6000\nM114\nsleep 0.1\nendstops\nFOO\nstatus\n")
        .unwrap();
    let o = ch.wait_with_output().unwrap();
    let out = o.stdout_text();
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("X:10.0000 "), "{out}");
    assert!(out.contains("endstop X "), "{out}");
    assert!(out.contains("error: refused: "), "{out}");
    assert!(!out.contains("printer ender3"), "{out}");
    // No daemon: 3.
    let sock = d.sock.clone();
    drop(d);
    let o = Command::new(cli())
        .arg("--socket")
        .arg(&sock)
        .arg("status")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3), "{}", o.stderr_text());
}

/// Slice 6: the standalone `--config` path is gone; it is refused as a
/// usage error with a hint naming `ks-printer`, before any socket or
/// device is touched.
#[test]
fn the_removed_standalone_path_is_refused_with_a_hint() {
    for args in [
        &[
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
            "machine",
        ][..],
        &["--config", "x.kdl", "gcode", "f.gcode"][..],
    ] {
        let o = Command::new(cli())
            .current_dir(root())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(64), "{args:?}: {err}");
        assert!(err.contains("`ks-printer serve --config CONFIG`"), "{err}");
        assert!(err.contains("ks console"), "{err}");
        assert!(o.stdout.is_empty());
    }
}

/// `ks tui` without a terminal is a usage error with a hint to
/// the console (before any connection).
#[test]
fn tui_without_a_terminal_is_refused() {
    let o = Command::new(cli())
        .current_dir(root())
        .args(["--socket", "/nonexistent/kiseki.sock", "tui"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(64), "{err}");
    assert!(err.contains("ks console"), "{err}");
}

/// ksk-bc92: `ks resonance ...` through the real binary against a
/// `--sim` daemon (paced virtual time) on the simulated CoreXY with the
/// EBB36's ADXL345: the refusal and its exit code, the pre-flight, a
/// narrowed measurement with its live progress, the kept result and the
/// run-time apply; in the console the lower-case word is a client command,
/// the upper-case one goes to the daemon as G-code and is refused (a
/// measurement is never started by G-code, decision 8).
#[test]
fn resonance_through_the_binary_and_the_console() {
    let d = Daemon::start_with(
        "res",
        "configs/sim/corexy-accel-ebb36.kdl",
        &["--board-dir", "configs/sim"],
        "100",
        ": idle",
    );
    // Motors released: refused by the machine, 1 (before ksk-bc92 the
    // binary answered "unknown command", 64).
    let o = d.cli(&["resonance", "check", "x"]);
    assert_eq!(o.status.code(), Some(1), "{}", o.stderr_text());
    assert!(
        o.stderr_text()
            .contains("cannot measure resonances while the machine is configured"),
        "{}",
        o.stderr_text()
    );
    // A usage error: 64.
    let o = d.cli(&["resonance", "check", "z"]);
    assert_eq!(o.status.code(), Some(64), "{}", o.stderr_text());
    for args in [&["enable"][..], &["home"], &["gcode", "G1 X150 Y150 F6000"]] {
        let o = d.cli(args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", o.stderr_text());
    }
    let o = d.cli(&["resonance", "check", "x"]);
    assert_eq!(o.status.code(), Some(0), "{}", o.stderr_text());
    assert!(
        o.stdout_text().contains("X: sweep 5 to 130 Hz"),
        "{}",
        o.stdout_text()
    );
    let o = d.cli(&["resonance", "measure", "x", "--from", "30", "--to", "60"]);
    let out = o.stdout_text();
    assert_eq!(o.status.code(), Some(0), "{out}{}", o.stderr_text());
    for want in [
        "measuring X",
        "X: 40 Hz",
        "X: resonance 4",
        "<- suggested",
        "axis \"x\" { input-shaper \"zv\"",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    let o = d.cli(&["resonance", "last", "x"]);
    assert_eq!(o.status.code(), Some(0), "{}", o.stderr_text());
    assert!(
        o.stdout_text().contains("X: measured at"),
        "{}",
        o.stdout_text()
    );
    let o = d.cli(&["resonance", "apply", "x"]);
    assert_eq!(o.status.code(), Some(0), "{}", o.stderr_text());
    assert!(
        o.stdout_text().contains("in force now") && o.stdout_text().contains("not in the config"),
        "{}",
        o.stdout_text()
    );
    // The console: the word is routed to the client command; in upper case
    // it is G-code, which never starts a measurement.
    let mut ch = d
        .cmd(&["console"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin
        .take()
        .unwrap()
        .write_all(b"resonance last y\nresonance check y\nRESONANCE MEASURE X\nstatus\n")
        .unwrap();
    let o = ch.wait_with_output().unwrap();
    let out = o.stdout_text();
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(
        out.contains("Y: no measurement since the daemon started"),
        "{out}"
    );
    assert!(out.contains("Y: sweep 5 to 130 Hz"), "{out}");
    assert!(out.contains("unsupported command `RESONANCE`"), "{out}");
    assert!(!out.contains("printer corexy"), "{out}");
}

/// Review K-920 note 11: the binary takes `KISEKI_TOKEN` when there is no
/// `--token` (a password hashed), and `--token` wins over it, an empty
/// one sending nothing; with neither, the default password (K-938). A
/// fake daemon records the `Authorization` header.
#[test]
fn upload_takes_the_token_from_the_environment() {
    use std::io::{BufRead, BufReader, Read};
    let dir = std::env::temp_dir().join(format!("kiseki-cli-bin-env-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.gcode");
    std::fs::write(&f, "G28\n").unwrap();
    let hash = |p: &str| kiseki_api::password_credential(p);
    // K-938: with neither, the default password.
    for (flag, env, want) in [
        (None, Some("from-env"), Some(hash("from-env"))),
        (Some("from-flag"), Some("from-env"), Some(hash("from-flag"))),
        (Some(""), Some("from-env"), None),
        (None, None, Some(hash("kiseki"))),
    ] {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let j = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut auth, mut len) = (None, 0usize);
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(v) = line.strip_prefix("Authorization: Bearer ") {
                    auth = Some(v.to_string());
                }
                if let Some(v) = line.strip_prefix("Content-Length: ") {
                    len = v.parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let b = r#"{"name":"a.gcode","size":4,"replaced":false}"#;
            let mut s = s;
            write!(
                s,
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{b}",
                b.len()
            )
            .unwrap();
            auth
        });
        let mut c = Command::new(cli());
        c.args(["upload", f.to_str().unwrap(), "--http", &addr]);
        match env {
            Some(e) => c.env("KISEKI_TOKEN", e),
            None => c.env_remove("KISEKI_TOKEN"),
        };
        if let Some(t) = flag {
            c.args(["--token", t]);
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(j.join().unwrap(), want, "{flag:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// K-938: the default password sent for want of one, refused: the error
/// says so and how to give one.
#[test]
fn upload_says_the_default_password_was_refused() {
    use std::io::{BufRead, BufReader, Read};
    let dir = std::env::temp_dir().join(format!("kiseki-cli-bin-401-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.gcode");
    std::fs::write(&f, "G28\n").unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let j = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length: ") {
                len = v.parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        let b = r#"{"code":"unauthorized","message":"an API token is required"}"#;
        let mut s = s;
        write!(
            s,
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        )
        .unwrap();
    });
    let o = Command::new(cli())
        .args(["upload", f.to_str().unwrap(), "--http", &addr])
        .env_remove("KISEKI_TOKEN")
        .output()
        .unwrap();
    j.join().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success());
    assert!(
        err.contains("refused the default password") && err.contains("--token"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
