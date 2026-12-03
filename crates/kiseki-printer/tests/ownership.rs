// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclusive device ownership between host processes (ksk-67fo), with the
//! real `kiseki-printer` and `kiseki-cli` binaries over ptys:
//!
//! * a device another process owns: a second daemon stays in `no-device`
//!   with the owner in `last_error`, `kiseki-cli --config ... machine` and
//!   the plain `kiseki-device --serial` are refused, and not one byte reaches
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

/// The `kiseki-cli` binary next to this package's `kiseki-printer`, built
/// on demand (a test of one package cannot name another package's
/// binary).
fn cli_bin() -> PathBuf {
    sibling_bin("kiseki-cli")
}

/// The `kiseki-device` binary (the plain device commands), likewise.
fn device_bin() -> PathBuf {
    sibling_bin("kiseki-device")
}

fn sibling_bin(name: &str) -> PathBuf {
    let daemon = PathBuf::from(env!("CARGO_BIN_EXE_kiseki-printer"));
    let profile_dir = daemon.parent().unwrap().to_path_buf();
    let cli = profile_dir.join(name);
    let mut b = Command::new(env!("CARGO"));
    b.current_dir(root())
        .args(["build", "-q", "-p", name, "--target-dir"])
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
        let text =
            std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini.kdl")).unwrap();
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
        let sock = self.dir.join(format!("{name}.sock"));
        let child = Command::new(env!("CARGO_BIN_EXE_kiseki-printer"))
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
        self.run(cli_bin(), args)
    }

    /// Run `kiseki-device` (the plain device commands) the same way.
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

    // `kiseki-cli --config ... machine` and the plain device tool are refused.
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
                .is_some_and(|e| in_use_by(e, pid_a, "kiseki-printer"))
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
        in_use_by(&stderr(&o), pid_a, "kiseki-printer"),
        "{}",
        stderr(&o)
    );
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(!o.status.success());
    assert!(
        in_use_by(&stderr(&o), pid_a, "kiseki-printer"),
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
        in_use_by(&stderr(&o), pid_b, "kiseki-printer"),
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
    let mut source = kiseki_printer::real_source(kiseki_machine::OpenOptions::default());
    let links = source(&cfg).unwrap();
    assert!(foreign_locked(&id_lock) && foreign_locked(&node0_lock));

    // The board resets: the port closes, the board is absent.
    drop(links);
    std::fs::remove_file(&entry).unwrap();
    assert!(foreign_locked(&id_lock), "the identity stays owned");
    assert!(
        !foreign_locked(&node0_lock),
        "the old node went with the port (another board may get it)"
    );
    let e = source(&cfg).err().expect("absent: no-device");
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
    let links = source(&cfg).unwrap();
    assert_eq!(links.links.len(), 1);
    drop(links);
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
    let child = Command::new(env!("CARGO_BIN_EXE_kiseki-printer"))
        .current_dir(root())
        .env("KISEKI_LOCK_DIR", &env.locks)
        .args(["--config", "configs/printers/ender3-skr-mini.kdl", "--sim"])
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

/// Review finding 5: an interactive `kiseki-cli --config ... machine`
/// session (the one holding an unbraked Z) owns its printer for the whole
/// session: a second `kiseki-cli --config` and a plain `kiseki-device` are
/// refused by the lock, naming the session, right after bring-up and with
/// the motors enabled; the session is unharmed (its next command works);
/// after it ends the plain CLI talks to the device.
#[test]
fn an_interactive_cli_session_owns_its_printer_until_it_ends() {
    let mut env = Env::new("clisession");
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
    let board_dir = root().join("configs/boards");
    let cfg_s = cfg_path.to_str().unwrap();
    let mut session = Command::new(cli_bin())
        .current_dir(root())
        .env("KISEKI_LOCK_DIR", &env.locks)
        .args(["--config", cfg_s, "--board-dir"])
        .arg(&board_dir)
        .args(["--no-rt", "machine"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = session.id();
    let mut stdin = session.stdin.take().unwrap();
    let mut err = session.stderr.take().unwrap();
    env.children.push(session);
    let text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let t2 = text.clone();
    std::thread::spawn(move || {
        let mut b = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(&mut err, &mut b) {
            if n == 0 {
                break;
            }
            t2.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&b[..n]));
        }
    });
    let prompts = || text.lock().unwrap().matches("> ").count();
    wait_until("session up", Duration::from_secs(60), || {
        assert!(
            env.children[0].try_wait().unwrap().is_none(),
            "session exited: {}",
            text.lock().unwrap()
        );
        prompts() >= 1
    });

    let refused_both = |env: &Env, when: &str| {
        let o = env.cli(&[
            "--config",
            cfg_s,
            "--board-dir",
            board_dir.to_str().unwrap(),
            "--no-rt",
            "machine",
        ]);
        assert!(!o.status.success(), "{when}");
        assert!(
            in_use_by(&stderr(&o), pid, "kiseki-cli"),
            "{when}: {}",
            stderr(&o)
        );
        let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
        assert!(!o.status.success(), "{when}");
        assert!(
            in_use_by(&stderr(&o), pid, "kiseki-cli"),
            "{when}: {}",
            stderr(&o)
        );
    };
    refused_both(&env, "after bring-up");

    // Motors enabled (the unbraked-Z state the session protects).
    stdin.write_all(b"enable\n").unwrap();
    wait_until("enable done", Duration::from_secs(60), || prompts() >= 2);
    refused_both(&env, "motors enabled");
    // The session is unharmed.
    stdin.write_all(b"disable\n").unwrap();
    wait_until("disable done", Duration::from_secs(60), || prompts() >= 3);
    assert!(
        !text.lock().unwrap().contains("error:"),
        "{}",
        text.lock().unwrap()
    );

    // End of input ends the session and releases the printer.
    drop(stdin);
    wait_until("session exits", Duration::from_secs(60), || {
        env.children[0].try_wait().unwrap().is_some()
    });
    // A fresh pty behind the same name (the simulator keeps the slave
    // open, so the tty's exclusive flag the session set never clears).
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
    let o = env.dev(&["--serial", link.to_str().unwrap(), "identify"]);
    assert!(o.status.success(), "{}", stderr(&o));
}

/// Delta review 3: an interactive `kiseki-cli --config ... machine`
/// session keeps the USB identity of its board for the whole session, not
/// only while its link is open: the board (a pty given a USB identity by a
/// fake by-id directory, honoured only by debug builds) "resets" and comes
/// back on another node while the session runs; a plain `kiseki-device`
/// opening the new node is refused, naming the session.
#[test]
fn a_cli_session_keeps_its_boards_identity_across_a_reset() {
    let mut env = Env::new("clisessionid");
    let by_id = env.dir.join("by-id");
    std::fs::create_dir(&by_id).unwrap();
    let id_link = by_id.join(format!(
        "{}sess1{}",
        kiseki_link::owner::USB_NAME_PREFIX,
        kiseki_link::owner::USB_NAME_SUFFIX
    ));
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
    let pty0 = sim.pty_path(0).unwrap().to_string();
    std::os::unix::fs::symlink(&pty0, &link).unwrap();
    std::os::unix::fs::symlink(&pty0, &id_link).unwrap();
    env.sim = Some(sim);
    let board_dir = root().join("configs/boards");
    let mut session = Command::new(cli_bin())
        .current_dir(root())
        .env("KISEKI_LOCK_DIR", &env.locks)
        .env(kiseki_link::owner::TEST_BY_ID_ENV, &by_id)
        .arg("--config")
        .arg(&cfg_path)
        .arg("--board-dir")
        .arg(&board_dir)
        .args(["--no-rt", "machine"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = session.id();
    let stdin = session.stdin.take().unwrap();
    let mut err = session.stderr.take().unwrap();
    env.children.push(session);
    let text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let t2 = text.clone();
    std::thread::spawn(move || {
        let mut b = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(&mut err, &mut b) {
            if n == 0 {
                break;
            }
            t2.lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&b[..n]));
        }
    });
    wait_until("session up", Duration::from_secs(60), || {
        assert!(
            env.children[0].try_wait().unwrap().is_none(),
            "session exited: {}",
            text.lock().unwrap()
        );
        text.lock().unwrap().contains("> ")
    });
    let plain = |env: &Env, node: &str| {
        Command::new(device_bin())
            .current_dir(root())
            .env("KISEKI_LOCK_DIR", &env.locks)
            .env(kiseki_link::owner::TEST_BY_ID_ENV, &by_id)
            .args(["--serial", node, "identify"])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let o = plain(&env, &pty0);
    assert!(in_use_by(&stderr(&o), pid, "kiseki-cli"), "{}", stderr(&o));

    // The board resets: its old node goes away (the session's link to it
    // fails and is closed) and it comes back on a new node.
    if let Some(old) = env.sim.take() {
        old.stop();
    }
    let sim = spawn(&cfg);
    let pty1 = sim.pty_path(0).unwrap().to_string();
    assert_ne!(pty0, pty1);
    std::fs::remove_file(&id_link).unwrap();
    std::os::unix::fs::symlink(&pty1, &id_link).unwrap();
    env.sim = Some(sim);
    let o = plain(&env, &pty1);
    assert!(!o.status.success(), "{}", stderr(&o));
    assert!(
        in_use_by(&stderr(&o), pid, "kiseki-cli") && stderr(&o).contains("USB device `sess1`"),
        "the identity is the session's: {}",
        stderr(&o)
    );
    assert!(
        env.children[0].try_wait().unwrap().is_none(),
        "the session still runs"
    );
    drop(stdin);
    wait_until("session exits", Duration::from_secs(60), || {
        env.children[0].try_wait().unwrap().is_some()
    });
}
