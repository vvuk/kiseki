// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A real `ks-printer` process WITHOUT `--sim`: the real link source
//! (`open_links_with`, `SerialLink`) against the simulated printer served
//! on a pty, reached through a symbolic link that the test re-points to
//! "replug" the device. Bring-up, a move, an emergency stop, the device
//! disappearing (pty closed) and returning (`session.reconnect`), SIGTERM.
//!
//! Real time and real processes (docs/development.md, "Time in tests"):
//! every wait is bounded and generous, and the daemon is killed whatever
//! happens. The pty path shares the load sensitivity of bean ksk-74xx.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // a real process in real time

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Kills the daemon, stops the simulated device and removes the
/// directory if the test fails early.
struct Proc {
    child: Child,
    sim: Option<SimPrinter>,
    dir: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(s) = self.sim.take() {
            s.stop();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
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
    /// A call that must succeed; a clock-policy refusal ("try again") is
    /// retried twice, as a real caller does.
    fn ok(&mut self, method: &str, params: Option<Value>) -> Value {
        for attempt in 1..=3 {
            let v = self.call(method, params.clone());
            if v.get("error").is_none_or(Value::is_null) {
                return v["result"].clone();
            }
            let msg = v["error"]["message"].as_str().unwrap_or("").to_string();
            assert!(attempt < 3 && msg.contains("try again"), "{method}: {v}");
        }
        unreachable!()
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

fn spawn_sim(cfg: &PrinterConfig, at: [f64; 3]) -> SimPrinter {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            pty: true,
            start: Some(at),
            ..SimOptions::default()
        },
    )
    .unwrap();
    // The simulator opens its own host end; this test's host is the
    // daemon, which opens the pty by path.
    drop(links);
    sim
}

/// Point `link` at the simulated device's pty.
fn plug(link: &Path, sim: &SimPrinter) {
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(sim.pty_path(0).unwrap(), link).unwrap();
}

#[test]
fn the_daemon_drives_a_device_over_a_serial_link_through_loss_and_return() {
    // Never the system lock directory (review finding 4 of ksk-67fo).
    let locks = kiseki_link::owner::private_lock_dir_for_tests();
    let dir = std::env::temp_dir().join(format!("kiseki-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("ttyKISEKI0");
    let text =
        std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let usb = r#"link "usb" id="replace-with-your-id""#;
    assert!(text.contains(usb));
    let cfg_path = dir.join("ender3-pty.kdl");
    std::fs::write(
        &cfg_path,
        text.replace(usb, &format!(r#"link "usb" path="{}""#, link.display())),
    )
    .unwrap();
    let cfg = PrinterConfig::load(
        &cfg_path,
        &LoadOptions {
            board_dirs: vec![root().join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();

    // Absent at start: the daemon comes up in `no-device`.
    let sock = dir.join("d.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(root())
        .env(kiseki_link::owner::LOCK_DIR_ENV, &locks)
        .args(["serve", "--config"])
        .arg(&cfg_path)
        .arg("--board-dir")
        .arg(root().join("configs/boards"))
        .args(["--no-rt", "--no-listen", "--socket"])
        .arg(&sock)
        .arg("--data")
        .arg(dir.join("data"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut p = Proc {
        child,
        sim: None,
        dir: dir.clone(),
    };
    let pid = p.child.id();
    wait_until("the socket", Duration::from_secs(60), || {
        assert!(p.child.try_wait().unwrap().is_none(), "the daemon exited");
        UnixStream::connect(&sock).is_ok()
    });
    let mut c = Conn::open(&sock);
    wait_until("no-device", Duration::from_secs(20), || {
        c.state()["summary"] == "no-device"
    });
    let d = c.state();
    assert!(
        d["last_error"].as_str().unwrap().contains("ttyKISEKI0"),
        "{d}"
    );

    // Plugged in: the retry (every 2 s) brings it up over the pty.
    let sim = spawn_sim(&cfg, [100.0, 100.0, 10.0]);
    plug(&link, &sim);
    p.sim = Some(sim);
    wait_until("idle", Duration::from_secs(30), || {
        c.state()["summary"] == "idle"
    });

    // A move through the daemon.
    c.ok("machine.enable", None);
    c.ok("machine.home", Some(json!({"axes": ["x", "y"]})));
    c.ok("gcode.run", Some(json!({"line": "G1 X50 Y40 F3000"})));
    let at = p.sim.as_ref().unwrap().toolhead();
    assert!(
        (at[0] - 50.0).abs() < 0.05 && (at[1] - 40.0).abs() < 0.05,
        "{at:?}"
    );

    // Emergency stop on a real link: heater on, a long move running.
    c.ok("gcode.run", Some(json!({"line": "M104 S60"})));
    let mut mover = Conn::open(&sock);
    let id = mover.next;
    mover.next += 1;
    mover
        .w
        .write_all(
            format!(
                "{}\n",
                json!({"id": id, "method": "gcode.run", "params": {"line": "G1 X200 Y200 F1200"}})
            )
            .as_bytes(),
        )
        .unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    let t0 = Instant::now();
    let e = c.ok("estop", None);
    let took = t0.elapsed();
    println!(
        "estop over a pty, request to answer (every device acknowledged its halt): {:.1} ms real time",
        took.as_secs_f64() * 1e3
    );
    assert_eq!(e["halted"], true, "{e}");
    // Generous for a loaded test machine; the proposal's 100 ms target is
    // for hardware (hardware test queue).
    assert!(took < Duration::from_secs(1), "{took:?}");
    let d = c.state();
    assert_eq!(d["summary"], "faulted");
    assert!(
        d["heaters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| h["target"] == 0.0),
        "{d}"
    );
    let a = p.sim.as_ref().unwrap().toolhead();
    std::thread::sleep(Duration::from_millis(300));
    let b = p.sim.as_ref().unwrap().toolhead();
    assert_eq!(a, b, "moved after the stop");
    drop(mover);
    c.ok("machine.recover", None);
    assert_eq!(c.state()["summary"], "idle");

    // Unplugged: the pty closes under the daemon; the machine faults with
    // the device's link failed, and nothing reconnects by itself.
    p.sim.take().unwrap().stop();
    let _ = std::fs::remove_file(&link);
    wait_until("faulted on the lost link", Duration::from_secs(20), || {
        c.state()["summary"] == "faulted"
    });
    let d = c.state();
    assert!(!d["machine"]["devices"][0]["link_failed"].is_null(), "{d}");
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(c.state()["summary"], "faulted");

    // Plugged back in: an explicit reconnect brings it up again.
    let sim = spawn_sim(&cfg, [60.0, 60.0, 10.0]);
    plug(&link, &sim);
    p.sim = Some(sim);
    let r = c.ok("session.reconnect", None);
    assert!(
        r["machine"].as_str().unwrap().starts_with("configured"),
        "{r}"
    );
    assert_eq!(c.state()["summary"], "idle");
    c.ok("machine.enable", None);
    c.ok("machine.home", Some(json!({"axes": ["x", "y"]})));
    c.ok("gcode.run", Some(json!({"line": "M104 S40"})));
    drop(c);

    // SIGTERM: the session is shut down (heaters off) and the socket
    // removed.
    let st = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    wait_until("exit", Duration::from_secs(30), || {
        p.child.try_wait().unwrap().is_some()
    });
    assert!(p.child.try_wait().unwrap().unwrap().success());
    assert!(!sock.exists(), "socket file left behind");
    let th = p.sim.as_ref().unwrap().device(0).thermal();
    assert!(th.lock().unwrap().heater_on.iter().all(|on| !on));
}
