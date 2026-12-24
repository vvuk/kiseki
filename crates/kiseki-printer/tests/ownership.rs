// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclusive device ownership between host processes (ksk-67fo), with the
//! real `ks-printer` and `ks-device` binaries over ptys:
//!
//! * a device another process owns: a second daemon stays in `no-device`
//!   with the owner in `last_error`, a `ks-printer ... exec` one-shot
//!   and the plain `ks-device --serial` are refused, and not one byte reaches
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

/// The `ks-device` binary (the plain device commands) next to this
/// package's `ks-printer`, built on demand (a test of one package
/// cannot name another package's binary).
fn device_bin() -> PathBuf {
    sibling_bin("kiseki-device", "ks-device")
}

/// `package` is what `cargo build -p` names, `name` the binary it makes.
fn sibling_bin(package: &str, name: &str) -> PathBuf {
    let daemon = PathBuf::from(env!("CARGO_BIN_EXE_ks-printer"));
    let profile_dir = daemon.parent().unwrap().to_path_buf();
    let cli = profile_dir.join(name);
    let mut b = Command::new(env!("CARGO"));
    b.current_dir(root())
        .args(["build", "-q", "-p", package, "--target-dir"])
        .arg(profile_dir.parent().unwrap());
    if profile_dir.file_name().is_some_and(|n| n == "release") {
        b.arg("--release");
    }
    // Always run: cargo makes it a no-op when the binary is current, and a
    // stale binary would test old code.
    let st = b.status().unwrap();
    assert!(st.success() && cli.exists(), "building {name} failed");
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
        // This process's own opens (the simulator's pty host end) never
        // use the system lock directory.
        kiseki_link::owner::private_lock_dir_for_tests();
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
        self.config_with(&format!(r#"link "usb" path="{}""#, link.display()))
    }

    /// The example Ender 3 with link line `link_line`.
    fn config_with(&self, link_line: &str) -> (PathBuf, PrinterConfig) {
        let text = std::fs::read_to_string(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
        )
        .unwrap();
        let usb = r#"link "usb" id="replace-with-your-id""#;
        assert!(text.contains(usb));
        let p = self.dir.join("printer.kdl");
        std::fs::write(&p, text.replace(usb, link_line)).unwrap();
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
        self.daemon_with(cfg, name, &[])
    }

    fn daemon_with(&mut self, cfg: &Path, name: &str, args: &[&str]) -> (usize, PathBuf) {
        let sock = self.dir.join(format!("{name}.sock"));
        let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
            .current_dir(root())
            .env("KISEKI_LOCK_DIR", &self.locks)
            .args(["serve", "--config"])
            .arg(cfg)
            .arg("--board-dir")
            .arg(root().join("configs/boards"))
            .args(["--no-rt", "--no-listen", "--socket"])
            .arg(&sock)
            .arg("--data")
            .arg(self.dir.join(format!("{name}-data")))
            .args(args)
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

    /// Run a `ks-printer` one-shot (`exec M114`) on `cfg` to
    /// completion (bounded by its own link timeouts).
    fn oneshot(&self, cfg: &Path) -> Output {
        let board_dir = root().join("configs/boards");
        self.run(
            PathBuf::from(env!("CARGO_BIN_EXE_ks-printer")),
            &[
                "exec",
                "--config",
                cfg.to_str().unwrap(),
                "--board-dir",
                board_dir.to_str().unwrap(),
                "--no-rt",
                "M114",
            ],
        )
    }

    /// Run `ks-device` (the plain device commands) the same way.
    fn dev(&self, args: &[&str]) -> Output {
        self.run(device_bin(), args)
    }

    fn run(&self, bin: PathBuf, args: &[&str]) -> Output {
        Command::new(bin)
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

    // A `ks-printer` one-shot and the plain device tool are refused.
    let o = env.oneshot(&cfg_path);
    assert!(!o.status.success());
    assert!(in_use_by(&stderr(&o), me, &my_name), "{}", stderr(&o));
    assert!(stderr(&o).contains("device `main`"), "{}", stderr(&o));
    let o = env.dev(&["--serial", &slave_path, "identify"]);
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
                .is_some_and(|e| in_use_by(e, pid_a, "ks-printer"))
    });

    // A one-shot with the config and the plain device tool, through the alias.
    let o = env.oneshot(&cfg_path);
    assert!(!o.status.success());
    assert!(
        in_use_by(&stderr(&o), pid_a, "ks-printer"),
        "{}",
        stderr(&o)
    );
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    assert!(
        in_use_by(&stderr(&o), pid_a, "ks-printer"),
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
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    let pid_b = env.children[1].id();
    assert!(
        in_use_by(&stderr(&o), pid_b, "ks-printer"),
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
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(
        o.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        stderr(&o)
    );
}

/// A flash from the daemon: the tool, another process, can lock the board
/// while it runs, and the daemon owns it again afterwards, whether the
/// flash succeeded or was refused.
#[test]
fn a_flash_hands_the_board_to_the_tool_and_takes_it_back() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut env = Env::new("flash");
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
    std::os::unix::fs::symlink(sim.pty_path(0).unwrap(), &link).unwrap();
    env.sim = Some(sim);

    // The stand-in tool, but a flash first takes every device lock as
    // ks-fw does, and is refused as ks-fw is when one is held.
    let tool = env.dir.join("ks-fw");
    let standin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fw-standin.sh");
    std::fs::write(
        &tool,
        format!(
            r#"#!/bin/sh
case "$*" in *--yes*)
    n=0
    for l in "$KISEKI_LOCK_DIR"/*.lock; do
        n=$((n + 1))
        if ! flock -n "$l" true; then
            echo "error: main is owned by $(cat "$l")" >&2
            echo "Nothing was touched." >&2
            exit 2
        fi
    done
    echo "locks free: $n"
esac
exec sh '{}' "$@"
"#,
            standin.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (i, sock) = env.daemon_with(&cfg_path, "a", &["--fw-tool", tool.to_str().unwrap()]);
    let pid = env.children[i].id();
    let mut a = Conn::open(&sock);
    let ready = |a: &mut Conn| {
        wait_until(
            "idle with every heater read",
            Duration::from_secs(30),
            || {
                let s = a.state();
                s["summary"] == "idle"
                    && s["heaters"]
                        .as_array()
                        .is_some_and(|h| h.iter().all(|h| h["temp"].is_number()))
            },
        );
    };
    let mode = env.dir.join("a-data/fw-standin.mode");
    for (m, want) in [("ok", "ok"), ("refuse", "refused")] {
        ready(&mut a);
        std::fs::write(&mode, m).unwrap();
        let p = a.call("setup.flash.plan", Some(json!({"device": "main"})));
        let hash = p["result"]["plan_hash"].clone();
        assert!(hash.is_string(), "{p}");
        let r = a.call(
            "setup.flash.start",
            Some(json!({"device": "main", "plan_hash": hash})),
        );
        assert!(r.get("error").is_none_or(Value::is_null), "{r}");
        let mut j = Value::Null;
        wait_until("the flash ends", Duration::from_secs(60), || {
            j = a.call("setup.flash.job", Some(json!({"since": 0})))["result"].clone();
            j["job"]["state"] != "running"
        });
        assert_eq!(j["job"]["state"], want, "{j}");
        let lines = j["lines"].to_string();
        assert!(
            lines.contains("locks free: ") && !lines.contains("locks free: 0"),
            "{j}"
        );
        // The board is the daemon's again.
        ready(&mut a);
        let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
        assert!(!o.status.success());
        assert!(in_use_by(&stderr(&o), pid, "ks-printer"), "{}", stderr(&o));
    }
}

/// Helper run as a separate process by
/// `the_daemon_keeps_a_usb_board_while_absent_and_across_re_enumeration`:
/// another program opening a serial node by path.
#[test]
fn child_path_opener() {
    let Some(path) = std::env::var_os("KISEKI_OWN_TEST_OPEN") else {
        return;
    };
    let by_id = std::env::var_os("KISEKI_OWN_TEST_BY_ID").unwrap();
    let sys = std::env::var_os("KISEKI_OWN_TEST_SYS").unwrap();
    kiseki_link::owner::set_identity_roots(Some(kiseki_link::owner::IdentityRoots {
        sys: sys.into(),
        by_id: by_id.into(),
    }));
    match kiseki_link::serial::SerialLink::open(path.to_str().unwrap()) {
        Ok(_) => println!("RESULT opened"),
        Err(e) => println!("RESULT refused: {e}"),
    }
}

/// Another process (this test binary re-run as `child_path_opener`) opens
/// `node` by path with the given identity roots and lock directory.
fn open_by_path_elsewhere(node: &str, by_id: &Path, sys: &Path, locks: &Path) -> String {
    let o = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_path_opener",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("KISEKI_OWN_TEST_OPEN", node)
        .env("KISEKI_OWN_TEST_BY_ID", by_id)
        .env("KISEKI_OWN_TEST_SYS", sys)
        .env(kiseki_link::owner::LOCK_DIR_ENV, locks)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    out.lines()
        .find_map(|l| l.split_once("RESULT ").map(|(_, r)| r))
        .unwrap_or_else(|| panic!("no result: {out}{}", stderr(&o)))
        .to_string()
}

/// Review findings 2 and 6: the daemon's link source keeps a USB board's
/// identity lock while the board is absent and after it comes back under
/// another node; in that window another process opening the board by its
/// node's path is refused (and not one byte reaches it); the old node's
/// lock is released with the port, so another board that gets that node
/// is not blocked. The board's USB identity comes from a fake by-id
/// directory (the identity roots are injectable); ptys stand in for the
/// `ttyACM*` nodes.
#[test]
fn the_daemon_keeps_a_usb_board_while_absent_and_across_re_enumeration() {
    let env = Env::new("reenum");
    let locks = kiseki_link::owner::private_lock_dir_for_tests();
    let by_id = env.dir.join("by-id");
    let sys = env.dir.join("sys");
    std::fs::create_dir_all(&by_id).unwrap();
    std::fs::create_dir_all(&sys).unwrap();
    let id = format!("own67reenum{}", std::process::id());
    let entry = by_id.join(format!(
        "{}{id}{}",
        kiseki_machine::devices::USB_NAME_PREFIX,
        kiseki_machine::devices::USB_NAME_SUFFIX
    ));
    // The roots are this process's for its whole life: only this test
    // uses USB ids; the other tests' ptys have no identity either way.
    kiseki_link::owner::set_identity_roots(Some(kiseki_link::owner::IdentityRoots {
        sys: sys.clone(),
        by_id: by_id.clone(),
    }));
    let (_, cfg) = env.config_with(&format!(r#"link "usb" id="{id}""#));
    let foreign_locked = |lock: &Path| {
        std::fs::File::open(lock)
            .map(|f| f.try_lock().is_err())
            .unwrap_or(false)
    };
    let id_lock = locks.join(kiseki_link::owner::usb_id_lock_name(&id));

    // The board as ttyACM0 (a pty), brought up by the daemon's source.
    let (_m0, s0) = serialport::TTYPort::pair().unwrap();
    let node0 = s0.name().unwrap();
    let node0_lock = locks.join(kiseki_link::owner::serial_lock_name(&node0).unwrap());
    std::os::unix::fs::symlink(&node0, &entry).unwrap();
    let (mut source, held) = kiseki_printer::real_source(kiseki_machine::OpenOptions::default());
    let links = source(&cfg, &kiseki_host::can_discovery::Progress::new(|_| {})).unwrap();
    assert!(foreign_locked(&id_lock) && foreign_locked(&node0_lock));

    // The board resets: the port closes, the board is absent.
    drop(links);
    std::fs::remove_file(&entry).unwrap();
    assert!(foreign_locked(&id_lock), "the identity stays owned");
    assert!(
        !foreign_locked(&node0_lock),
        "the old node went with the port (another board may get it)"
    );
    let e = source(&cfg, &kiseki_host::can_discovery::Progress::new(|_| {}))
        .err()
        .expect("absent: no-device");
    assert!(e.contains(&id), "{e}");
    assert!(foreign_locked(&id_lock), "kept through a failed retry");

    // It comes back as another node; before the daemon's next retry a
    // second program opens it by path: refused, no byte reaches it.
    let (m1, s1) = serialport::TTYPort::pair().unwrap();
    let node1 = s1.name().unwrap();
    std::os::unix::fs::symlink(&node1, &entry).unwrap();
    let r = open_by_path_elsewhere(&node1, &by_id, &sys, &locks);
    assert!(
        r.starts_with("refused") && r.contains(&format!("USB device `{id}`")),
        "{r}"
    );
    assert!(
        r.contains(&format!("pid {},", std::process::id())),
        "the owner named: {r}"
    );
    assert_eq!(m1.bytes_to_read().unwrap(), 0, "bytes reached the board");
    // The old node, now another board's, opens freely elsewhere.
    assert_eq!(
        open_by_path_elsewhere(&node0, &by_id, &sys, &locks),
        "opened"
    );
    // The daemon's retry takes the board under its new node.
    let links = source(&cfg, &kiseki_host::can_discovery::Progress::new(|_| {})).unwrap();
    assert_eq!(links.links.len(), 1);
    // A release waits for an open link, and says what is still held.
    let clock = kiseki_time::Clock::real();
    let e = held.release(&clock, Duration::from_millis(50)).unwrap_err();
    assert!(e.iter().any(|l| Path::new(l) == id_lock), "{e:?}");
    drop(links);
    assert!(!foreign_locked(&id_lock), "nothing keeps it now");
    // With no session either: a failed attempt keeps the lock, the release
    // frees it, the next attempt takes it again.
    std::fs::remove_file(&entry).unwrap();
    let progress = kiseki_host::can_discovery::Progress::new(|_| {});
    assert!(source(&cfg, &progress).is_err());
    assert!(foreign_locked(&id_lock));
    held.release(&clock, Duration::from_secs(5)).unwrap();
    assert!(!foreign_locked(&id_lock), "released for a flash");
    assert!(source(&cfg, &progress).is_err());
    assert!(foreign_locked(&id_lock), "taken again");
    drop(held);
    drop(source);
    assert!(!foreign_locked(&id_lock), "released when the owner goes");
    drop(s0);
    drop(s1);
}

/// Review finding 4: the simulator takes no lock: a `--sim` daemon comes
/// up with a lock directory that cannot even be created.
#[test]
fn a_simulator_daemon_takes_no_lock() {
    let mut env = Env::new("simnolock");
    env.locks = PathBuf::from("/proc/kiseki-no-such-lock-dir");
    let sock = env.dir.join("s.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .env("KISEKI_LOCK_DIR", &env.locks)
        .args([
            "serve",
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
        ])
        .args(["--no-rt", "--no-listen", "--socket"])
        .arg(&sock)
        .arg("--data")
        .arg(env.dir.join("data"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    env.children.push(child);
    wait_until("socket", Duration::from_secs(60), || {
        assert!(env.children[0].try_wait().unwrap().is_none(), "exited");
        UnixStream::connect(&sock).is_ok()
    });
    let mut c = Conn::open(&sock);
    wait_until("idle", Duration::from_secs(60), || {
        c.state()["summary"] == "idle"
    });
}

/// Review finding 5 (first written for the standalone `ks
/// --config ... machine` session, since removed):
/// a running `ks-printer` one-shot with the motors enabled owns its printer for its whole run: a second
/// one-shot and a plain `ks-device` are refused by the lock, naming
/// it; after it ends the plain device tool talks to the device. (That an
/// owner keeps the board's USB identity across a reset is
/// `the_daemon_keeps_a_usb_board_while_absent_and_across_re_enumeration`.)
#[test]
fn a_running_oneshot_owns_its_printer_until_it_ends() {
    let mut env = Env::new("oneshotowner");
    let link = env.dir.join("ttyKISEKI0");
    let (cfg_path, cfg) = env.config(&link);
    let spawn = |cfg: &PrinterConfig| {
        let (sim, links) = SimPrinter::spawn(
            cfg,
            &SimOptions {
                pty: true,
                start: Some([100.0, 100.0, 10.0]),
                ..SimOptions::default()
            },
        )
        .unwrap();
        drop(links);
        sim
    };
    let sim = spawn(&cfg);
    let sim_pty = sim.pty_path(0).unwrap().to_string();
    std::os::unix::fs::symlink(&sim_pty, &link).unwrap();
    env.sim = Some(sim);
    let board_dir = root().join("configs/boards");
    let owner_log = env.dir.join("owner.stderr");
    // Motors enabled, then a dwell long enough for the checks below.
    let owner = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .env("KISEKI_LOCK_DIR", &env.locks)
        .args(["exec", "--config"])
        .arg(&cfg_path)
        .arg("--board-dir")
        .arg(&board_dir)
        .args(["--no-rt", "M17", "G4 S120"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&owner_log).unwrap())
        .spawn()
        .unwrap();
    let pid = owner.id();
    env.children.push(owner);
    // No contender runs before the owner holds its lock: one started
    // earlier can take the lock first and refuse the owner (ksk-zu1d: the
    // probing one-shot won the race under load). The owner writes
    // `pid N, program` into the lock file only once it holds the flock; a
    // pty has no USB id, so this is its only lock.
    let lock = env
        .locks
        .join(kiseki_link::owner::serial_lock_name(&sim_pty).unwrap());
    let mark = format!("pid {pid},");
    wait_until("the owner holds the lock", Duration::from_secs(60), || {
        if let Some(st) = env.children[0].try_wait().unwrap() {
            panic!(
                "the owner exited ({st}): {}",
                std::fs::read_to_string(&owner_log).unwrap_or_default()
            );
        }
        std::fs::read_to_string(&lock).is_ok_and(|t| t.starts_with(&mark))
    });
    let o = env.oneshot(&cfg_path);
    assert!(!o.status.success());
    assert!(in_use_by(&stderr(&o), pid, "ks-printer"), "{}", stderr(&o));
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    assert!(in_use_by(&stderr(&o), pid, "ks-printer"), "{}", stderr(&o));
    assert!(
        env.children[0].try_wait().unwrap().is_none(),
        "the owner still runs"
    );

    // SIGINT: the one-shot aborts its dwell and ends through the daemon's
    // shutdown, releasing the printer.
    let st = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    wait_until("the owner exits", Duration::from_secs(60), || {
        env.children[0].try_wait().unwrap().is_some()
    });
    // A fresh pty behind the same name (the simulator keeps the slave
    // open, so the tty's exclusive flag the owner set never clears).
    if let Some(old) = env.sim.take() {
        old.stop();
    }
    let sim = spawn(&cfg);
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(sim.pty_path(0).unwrap(), &link).unwrap();
    env.sim = Some(sim);
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(o.status.success(), "{}", stderr(&o));
}
