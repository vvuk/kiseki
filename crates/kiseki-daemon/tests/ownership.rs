// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclusive device ownership between host processes (ksk-67fo), with the
//! real `kiseki-daemon` and `kiseki-cli` binaries over ptys:
//!
//! * a device another process owns: a second daemon stays in `no-device`
//!   with the owner in `last_error`, `kiseki-cli --config ... machine` and
//!   the plain `kiseki-cli --serial` are refused, and not one byte reaches
//!   the device (asserted on the pty's master side);
//! * a daemon owning a simulated printer keeps it through a
//!   `session.reconnect` (the port is closed and reopened) against a
//!   second daemon retrying every 2 s; after `kill -9` of the owner the
//!   second daemon takes the printer over, and after a SIGTERM of that one
//!   the plain CLI can talk to the device.
//!
//! Real time and real processes: every wait is bounded (a polled condition
//! with a time cap, never a sleep standing in for an event); every child
//! is killed whatever happens. Each process gets the test's own lock
//! directory (`KISEKI_LOCK_DIR`). The pty path shares the load sensitivity
//! of bean ksk-74xx.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // real processes in real time

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use serde_json::{Value, json};
use serialport::SerialPort;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The `kiseki-cli` binary next to this package's `kiseki-daemon`, built
/// on demand (a test of one package cannot name another package's
/// binary).
fn cli_bin() -> PathBuf {
    let daemon = PathBuf::from(env!("CARGO_BIN_EXE_kiseki-daemon"));
    let profile_dir = daemon.parent().unwrap().to_path_buf();
    let cli = profile_dir.join("kiseki-cli");
    let mut b = Command::new(env!("CARGO"));
    b.current_dir(root())
        .args(["build", "-q", "-p", "kiseki-cli", "--target-dir"])
        .arg(profile_dir.parent().unwrap());
    if profile_dir.file_name().is_some_and(|n| n == "release") {
        b.arg("--release");
    }
    // Always run: cargo makes it a no-op when the binary is current, and a
    // stale binary would test old code.
    let st = b.status().unwrap();
    assert!(st.success() && cli.exists(), "building kiseki-cli failed");
    cli
}

/// Kills its children, stops the simulator and removes the directory.
struct Env {
    dir: PathBuf,
    locks: PathBuf,
    children: Vec<Child>,
    sim: Option<SimPrinter>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(s) = self.sim.take() {
            s.stop();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("kiseki-own-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Env {
            locks: dir.join("locks"),
            dir,
            children: Vec::new(),
            sim: None,
        }
    }

    /// A config for the example Ender 3 with its device at `link`.
    fn config(&self, link: &Path) -> (PathBuf, PrinterConfig) {
        let text =
            std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
        let usb = r#"link "usb" id="replace-with-your-id""#;
        assert!(text.contains(usb));
        let p = self.dir.join("printer.kdl");
        std::fs::write(
            &p,
            text.replace(usb, &format!(r#"link "usb" path="{}""#, link.display())),
        )
        .unwrap();
        let cfg = PrinterConfig::load(
            &p,
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap();
        (p, cfg)
    }

    /// Start a daemon (`name`: its socket and data directory); returns
    /// its index in `children` and its socket.
    fn daemon(&mut self, cfg: &Path, name: &str) -> (usize, PathBuf) {
        let sock = self.dir.join(format!("{name}.sock"));
        let child = Command::new(env!("CARGO_BIN_EXE_kiseki-daemon"))
            .current_dir(root())
            .env("KISEKI_LOCK_DIR", &self.locks)
            .arg("--config")
            .arg(cfg)
            .arg("--board-dir")
            .arg(root().join("configs/boards"))
            .args(["--no-rt", "--no-listen", "--socket"])
            .arg(&sock)
            .arg("--data")
            .arg(self.dir.join(format!("{name}-data")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.children.push(child);
        let i = self.children.len() - 1;
        let t = Instant::now();
        while UnixStream::connect(&sock).is_err() {
            assert!(
                self.children[i].try_wait().unwrap().is_none(),
                "daemon {name} exited"
            );
            assert!(
                t.elapsed() < Duration::from_secs(60),
                "daemon {name}: no socket"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        (i, sock)
    }

    /// Run `kiseki-cli` to completion (bounded by its own link timeouts).
    fn cli(&self, args: &[&str]) -> Output {
        Command::new(cli_bin())
            .current_dir(root())
            .env("KISEKI_LOCK_DIR", &self.locks)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

struct Conn {
    r: BufReader<UnixStream>,
    w: UnixStream,
    next: u64,
}

impl Conn {
    fn open(path: &Path) -> Conn {
        let s = UnixStream::connect(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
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
        let mut req = json!({"id": id, "method": method});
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
    fn state(&mut self) -> Value {
        self.call("state.get", None)["result"].clone()
    }
}

fn wait_until(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "not within {limit:?}: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn in_use_by(text: &str, pid: u32, program: &str) -> bool {
    text.contains("is in use by another Kiseki process")
        && text.contains(&format!("pid {pid}, {program}"))
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_device_another_process_owns_gets_not_one_byte() {
    let mut env = Env::new("bytes");
    let (mut master, slave) = serialport::TTYPort::pair().unwrap();
    let slave_path = slave.name().unwrap();
    // The configured name is an alias (symbolic link) of the pty; the
    // plain CLI below uses the pty's own name: both contend on one lock.
    let link = env.dir.join("ttyKISEKI0");
    std::os::unix::fs::symlink(&slave_path, &link).unwrap();
    let (cfg_path, _) = env.config(&link);

    // This test process is the owner.
    let lock = env
        .locks
        .join(kiseki_link::owner::serial_lock_name(&slave_path).unwrap());
    let _own = kiseki_link::owner::claim(&slave_path, &lock).unwrap();
    let me = std::process::id();
    let my_name = std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // A daemon: `no-device`, the owner named, retried every 2 s.
    let (_, sock) = env.daemon(&cfg_path, "b");
    let mut c = Conn::open(&sock);
    wait_until(
        "no-device naming the owner",
        Duration::from_secs(30),
        || {
            let s = c.state();
            s["summary"] == "no-device"
                && s["last_error"]
                    .as_str()
                    .is_some_and(|e| in_use_by(e, me, &my_name))
        },
    );

    // `kiseki-cli --config ... machine` and the plain CLI are refused.
    let cfg_s = cfg_path.to_str().unwrap();
    let board_dir = root().join("configs/boards");
    let o = env.cli(&[
        "--config",
        cfg_s,
        "--board-dir",
        board_dir.to_str().unwrap(),
        "--no-rt",
        "machine",
    ]);
    assert!(!o.status.success());
    assert!(in_use_by(&stderr(&o), me, &my_name), "{}", stderr(&o));
    assert!(stderr(&o).contains("device `main`"), "{}", stderr(&o));
    let o = env.cli(&["--serial", &slave_path, "identify"]);
    assert!(!o.status.success());
    assert!(in_use_by(&stderr(&o), me, &my_name), "{}", stderr(&o));

    // Nothing reached the device (a write to the slave is readable on the
    // master at once), and the daemon is still refused.
    assert_eq!(
        master.bytes_to_read().unwrap(),
        0,
        "bytes reached the device"
    );
    let s = c.state();
    assert_eq!(s["summary"], "no-device", "{s}");
    drop(c);
    let _ = master.flush();
    drop(slave);
}

#[test]
fn the_owner_keeps_its_printer_through_reconnect_and_loses_it_only_by_exiting() {
    let mut env = Env::new("takeover");
    let link = env.dir.join("ttyKISEKI0");
    let (cfg_path, cfg) = env.config(&link);
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            pty: true,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    drop(links);
    let pty = sim.pty_path(0).unwrap().to_string();
    std::os::unix::fs::symlink(&pty, &link).unwrap();
    env.sim = Some(sim);

    // Daemon A comes up on the printer.
    let (ia, sock_a) = env.daemon(&cfg_path, "a");
    let pid_a = env.children[ia].id();
    let mut a = Conn::open(&sock_a);
    wait_until("A idle", Duration::from_secs(30), || {
        a.state()["summary"] == "idle"
    });

    // Daemon B on the same config: `no-device`, A named as the owner.
    let (_, sock_b) = env.daemon(&cfg_path, "b");
    let mut b = Conn::open(&sock_b);
    wait_until("B refused", Duration::from_secs(30), || {
        let s = b.state();
        s["summary"] == "no-device"
            && s["last_error"]
                .as_str()
                .is_some_and(|e| in_use_by(e, pid_a, "kiseki-daemon"))
    });

    // The CLI, with the config and plain, through the alias.
    let board_dir = root().join("configs/boards");
    let o = env.cli(&[
        "--config",
        cfg_path.to_str().unwrap(),
        "--board-dir",
        board_dir.to_str().unwrap(),
        "--no-rt",
        "machine",
    ]);
    assert!(!o.status.success());
    assert!(
        in_use_by(&stderr(&o), pid_a, "kiseki-daemon"),
        "{}",
        stderr(&o)
    );
    let o = env.cli(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    assert!(
        in_use_by(&stderr(&o), pid_a, "kiseki-daemon"),
        "{}",
        stderr(&o)
    );

    // A reconnects (closes the port, opens it again) while B keeps
    // retrying: A keeps the printer.
    let r = a.call("session.reconnect", None);
    assert!(r.get("error").is_none_or(Value::is_null), "{r}");
    assert_eq!(a.state()["summary"], "idle");
    let s = b.state();
    assert_eq!(s["summary"], "no-device", "{s}");

    // kill -9 A: the kernel drops its lock; B's retry takes over.
    drop(a);
    env.children[ia].kill().unwrap();
    env.children[ia].wait().unwrap();
    // The simulator keeps the pty's slave open, so the tty's exclusive
    // flag (TIOCEXCL, set by every open of serialport) that A set never
    // clears; a real USB tty clears it on its last close. Stand in for
    // the board as the host finds it after its owner died: a fresh pty
    // behind the same name.
    if let Some(old) = env.sim.take() {
        old.stop();
    }
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            pty: true,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    drop(links);
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(sim.pty_path(0).unwrap(), &link).unwrap();
    env.sim = Some(sim);
    let mut last = Value::Null;
    let t = Instant::now();
    while last["summary"] != "idle" {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "B did not take over: {last}"
        );
        std::thread::sleep(Duration::from_millis(50));
        last = b.state();
    }
    let o = env.cli(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    let pid_b = env.children[1].id();
    assert!(
        in_use_by(&stderr(&o), pid_b, "kiseki-daemon"),
        "{}",
        stderr(&o)
    );

    // SIGTERM B: after a clean exit the plain CLI talks to the device.
    drop(b);
    let st = Command::new("kill")
        .args(["-TERM", &pid_b.to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    wait_until("B exits", Duration::from_secs(30), || {
        env.children[1].try_wait().unwrap().is_some()
    });
    let o = env.cli(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(
        o.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        stderr(&o)
    );
}
