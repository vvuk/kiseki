// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A real `ks-printer serve --sim` process: SIGUSR1 is an emergency stop and
//! the daemon keeps serving; SIGHUP reloads the config; SIGTERM then ends it and removes its socket.
//! Real time and real processes: every wait is bounded and generous (a
//! loaded machine), and the daemon is killed whatever happens.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // a real process in real time

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Kills the daemon (and removes the directory) if the test fails early.
struct Proc {
    child: Child,
    dir: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn kill(pid: u32, sig: &str) {
    let st = Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap();
    assert!(st.success(), "kill {sig} {pid}");
}

struct Conn {
    r: BufReader<UnixStream>,
    w: UnixStream,
    next: u64,
}

impl Conn {
    fn open(path: &Path) -> Conn {
        let s = UnixStream::connect(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut c = Conn {
            w: s.try_clone().unwrap(),
            r: BufReader::new(s),
            next: 1,
        };
        assert_eq!(c.read()["type"], "hello");
        c
    }
    fn read(&mut self) -> Value {
        let mut l = String::new();
        assert!(self.r.read_line(&mut l).unwrap() > 0, "connection closed");
        serde_json::from_str(&l).unwrap()
    }
    fn call(&mut self, method: &str, params: Option<Value>) -> Value {
        let id = self.next;
        self.next += 1;
        let mut req = serde_json::json!({"id": id, "method": method});
        if let Some(p) = params {
            req["params"] = p;
        }
        self.w.write_all(format!("{req}\n").as_bytes()).unwrap();
        loop {
            let v = self.read();
            if v["id"] == id {
                return v;
            }
        }
    }
    fn summary(&mut self) -> String {
        let v = self.call("state.get", None);
        v["result"]["summary"].as_str().unwrap_or("").to_string()
    }
}

fn wait_until(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "not within {limit:?}: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sigusr1_stops_the_machine_and_the_daemon_keeps_serving() {
    let dir = std::env::temp_dir().join(format!("kiseki-sig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("d.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .args([
            "serve",
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
        ])
        .args(["--sim-pace", "4", "--no-listen", "--socket"])
        .arg(&sock)
        .arg("--data")
        .arg(dir.join("data"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut p = Proc { child, dir };
    let pid = p.child.id();
    wait_until("the socket", Duration::from_secs(60), || {
        assert!(p.child.try_wait().unwrap().is_none(), "the daemon exited");
        UnixStream::connect(&sock).is_ok()
    });
    let mut c = Conn::open(&sock);
    wait_until("idle", Duration::from_secs(60), || c.summary() == "idle");

    // Repeated signals are one stop (or further harmless ones).
    kill(pid, "-USR1");
    kill(pid, "-USR1");
    wait_until("faulted", Duration::from_secs(20), || {
        c.summary() == "faulted"
    });
    let v = c.call("state.get", None);
    assert_eq!(
        v["result"]["machine"]["reason"],
        kiseki_printer::core::ESTOP_SIGNAL_REASON,
        "{v}"
    );
    // Latched: a queued command is refused until a recover.
    let e = c.call("gcode.run", Some(serde_json::json!({"line": "M114"})));
    assert!(
        e["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("latched"),
        "{e}"
    );
    // Still serving: a new client, and a recover clears the latch.
    let mut c2 = Conn::open(&sock);
    assert_eq!(c2.summary(), "faulted");
    let r = c2.call("machine.recover", None);
    assert!(r.get("error").is_none_or(Value::is_null), "{r}");
    wait_until("idle again", Duration::from_secs(20), || {
        c2.summary() == "idle"
    });
    assert!(p.child.try_wait().unwrap().is_none(), "the daemon exited");

    // SIGHUP: a config reload (the file is unchanged), logged.
    kill(pid, "-HUP");
    wait_until("the reload's event", Duration::from_secs(20), || {
        let v = c2.call("log.get", Some(serde_json::json!({"limit": 500})));
        v["result"]["events"]
            .as_array()
            .is_some_and(|a| a.iter().any(|e| e["message"] == "config reload: unchanged"))
    });
    assert_eq!(c2.summary(), "idle");
    drop((c, c2));

    // SIGTERM ends it cleanly: socket removed.
    kill(pid, "-TERM");
    wait_until("exit", Duration::from_secs(30), || {
        p.child.try_wait().unwrap().is_some()
    });
    assert!(!sock.exists(), "socket file left behind");
}

/// Fix round 4, finding 1: in daemon mode a panic inside the final
/// shutdown (feature `test-hooks`) halts the machine (the latch file is
/// written) and exits 70, as in the one-shot path.
#[test]
fn a_panic_in_the_daemon_shutdown_halts_and_exits_70() {
    let dir = std::env::temp_dir().join(format!("kiseki-sigsd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("d.sock");
    let data = dir.join("data");
    let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .args([
            "serve",
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
        ])
        .args(["--sim-pace", "4", "--no-listen", "--socket"])
        .arg(&sock)
        .arg("--data")
        .arg(&data)
        .env("KISEKI_TEST_PANIC_MAIN_IN_SHUTDOWN", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(dir.join("stderr")).unwrap())
        .spawn()
        .unwrap();
    let errf = dir.join("stderr");
    let mut p = Proc { child, dir };
    let pid = p.child.id();
    wait_until("the socket", Duration::from_secs(60), || {
        assert!(p.child.try_wait().unwrap().is_none(), "the daemon exited");
        UnixStream::connect(&sock).is_ok()
    });
    let mut c = Conn::open(&sock);
    wait_until("idle", Duration::from_secs(60), || c.summary() == "idle");
    drop(c);
    kill(pid, "-TERM");
    let mut code = None;
    wait_until("exit", Duration::from_secs(30), || {
        code = p.child.try_wait().unwrap();
        code.is_some()
    });
    let err = std::fs::read_to_string(&errf).unwrap();
    assert_eq!(code.unwrap().code(), Some(70), "{err}");
    assert!(err.contains("thread `main` failed; halting"), "{err}");
    assert!(
        data.join("state/ender3-skr-mini-test-fixture/estop-latched-sim")
            .exists(),
        "no latch\n{err}"
    );
}

/// `serve` with no config anywhere (no `--config`, no `$KISEKI_CONFIG`, no
/// XDG file) comes up in the setup state (`missing`) and serves the API;
/// a config written through `setup.write` to the XDG path and applied
/// with `config.reload` brings the simulated printer up.
#[test]
fn serve_without_a_config_takes_one_from_the_setup_api() {
    let dir = std::env::temp_dir().join(format!("kiseki-sigsetup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("d.sock");
    let xdg = dir.join("xdg");
    let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .env_remove("KISEKI_CONFIG")
        .env("XDG_CONFIG_HOME", &xdg)
        .args([
            "serve",
            "--sim",
            "--sim-pace",
            "4",
            "--no-listen",
            "--socket",
        ])
        .arg(&sock)
        .arg("--data")
        .arg(dir.join("data"))
        .args(["--board-dir", "configs/boards", "--include-dir", "configs"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut p = Proc { child, dir };
    wait_until("the socket", Duration::from_secs(60), || {
        assert!(p.child.try_wait().unwrap().is_none(), "the daemon exited");
        UnixStream::connect(&sock).is_ok()
    });
    let mut c = Conn::open(&sock);
    let v = c.call("state.get", None);
    assert_eq!(v["result"]["summary"], "config-error", "{v}");
    assert_eq!(v["result"]["config"]["kind"], "missing", "{v}");
    let st = c.call("setup.state", None);
    let target = xdg.join("kiseki/printer.kdl");
    assert_eq!(
        st["result"]["config"]["path"],
        target.display().to_string(),
        "{st}"
    );
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let w = c.call(
        "setup.write",
        Some(serde_json::json!({"id": "printer", "text": text, "base_hash": null})),
    );
    assert!(w.get("error").is_none_or(Value::is_null), "{w}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    let r = c.call("config.reload", None);
    assert_eq!(r["result"]["outcome"], "reloaded", "{r}");
    wait_until("idle", Duration::from_secs(60), || c.summary() == "idle");
    let v = c.call("state.get", None);
    assert_eq!(v["result"]["config"]["kind"], "ok", "{v}");
    drop(c);
    kill(p.child.id(), "-TERM");
    wait_until("exit", Duration::from_secs(30), || {
        p.child.try_wait().unwrap().is_some()
    });
}
