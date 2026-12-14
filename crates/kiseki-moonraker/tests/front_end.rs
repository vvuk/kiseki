// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-moonraker` against a daemon on the simulated printer, driven as a
//! Klipper web front end drives Moonraker: the startup handshake, a
//! subscription, console G-code, an upload and a print from start to
//! `complete`, the file list and the key/value store.
//!
//! The daemon runs in virtual time with real sockets (as the monitor
//! feed's tests do); the shim and the "front end" are real-time threads
//! outside that world. The test's own thread owns the world and advances
//! it in steps while the front-end thread works, so every wait is capped.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets, real threads: the front end and the shim are outside the
// daemon's virtual world.
#![allow(clippy::disallowed_methods)]

use kiseki_api::{StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_httpd::tungstenite::{self, Message, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use kiseki_moonraker::{Options, Shim, server};
use kiseki_printer::server::{Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The print the front end starts: travel only (no heating, no
/// extrusion), a few seconds of virtual time.
const PRINT: &str = "G28\nG90\nG1 X60 Y60 Z5 F6000\nG1 X80 Y80 F6000\nG1 X60 Y60 F6000\n";

struct Rig {
    clock: kiseki_time::Clock,
    daemon: Option<Daemon>,
    server: Option<Server>,
    shim: Arc<Shim>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.shim.shutdown();
        if let Some(s) = self.server.take() {
            s.shutdown();
        }
        if let Some(d) = self.daemon.take() {
            d.shutdown();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    /// A daemon brought up to `idle` on the simulated Ender 3, with the
    /// shim in front of it; the shim's address.
    fn up(name: &str) -> (Rig, SocketAddr, LocalClient) {
        let dir = std::env::temp_dir().join(format!("ks-moonraker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gcode")).expect("the G-code directory");
        std::fs::create_dir_all(dir.join("shim")).expect("the shim's data directory");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .expect("the test fixture config loaded"),
        );
        let clock = kiseki_time::World::new(7);
        let (source, _sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed: 7,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let opts = DaemonOptions::new(
            "ender3-skr-mini-test-fixture",
            Ok(cfg),
            source,
            dir.join("gcode"),
        );
        let daemon = Daemon::spawn(&clock, opts).expect("the daemon's threads started");
        let sock = dir.join("kiseki.sock");
        let server = kiseki_printer::server::start(
            &daemon.handle(),
            ServerOptions {
                unix: Some(sock.clone()),
                tcp: Some("127.0.0.1:0".into()),
                allow_origins: Vec::new(),
                static_dir: None,
                tokens: None,
                require_token: false,
                disable_token: false,
                feed: None,
            },
        )
        .expect("the daemon's own listeners bound");
        let daemon_http = server.tcp_addr().expect("the daemon's TCP address");
        let client = daemon.handle().client();
        let state = match client.wait_state(Duration::from_secs(60), |d: &StateDoc| {
            d.summary != Summary::Connecting
        }) {
            Some(d) => d,
            None => panic!("the daemon did not leave `connecting` within 60 s"),
        };
        assert_eq!(
            state.summary,
            Summary::Idle,
            "the daemon came up idle, not {:?} ({state:?})",
            state.summary
        );
        let shim = Shim::new(Options {
            listen: "127.0.0.1:0".into(),
            socket: Some(sock),
            daemon_http: daemon_http.to_string(),
            data: Some(dir.join("shim")),
            ..Options::default()
        });
        let addr = server::start(&shim).expect("the shim's listener bound");
        (
            Rig {
                clock,
                daemon: Some(daemon),
                server: Some(server),
                shim,
                dir,
            },
            addr,
            client,
        )
    }

    /// Wait (at most `secs` of real time) for something the shim's own
    /// real-time threads do, advancing virtual time so the daemon keeps
    /// running meanwhile.
    fn wait_real(&self, secs: u64, f: impl Fn(&Rig) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !f(self) {
            assert!(Instant::now() < end, "not reached within {secs} s");
            self.clock.sleep(Duration::from_millis(20));
        }
    }

    /// Serve the daemon's sockets again, on the same Unix socket path
    /// (the shim must find its way back by itself).
    fn serve_again(&mut self) {
        let daemon = self.daemon.as_ref().expect("a daemon");
        self.server = Some(
            kiseki_printer::server::start(
                &daemon.handle(),
                ServerOptions {
                    unix: Some(self.dir.join("kiseki.sock")),
                    tcp: Some("127.0.0.1:0".into()),
                    allow_origins: Vec::new(),
                    static_dir: None,
                    tokens: None,
                    require_token: false,
                    disable_token: false,
                    feed: None,
                },
            )
            .expect("served again"),
        );
    }

    /// Advance virtual time in small steps while `f` is still running.
    /// The daemon's world only moves when this thread gives up the run
    /// token, so the front-end thread (which works in real time) would
    /// otherwise wait for a printer that never moves. The bound is real
    /// time: how much virtual time a print takes depends on how the two
    /// interleave.
    fn drive_time(&self, secs: u64, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !f() {
            assert!(
                Instant::now() < end,
                "the front end did not finish within {secs} s"
            );
            self.clock.sleep(Duration::from_millis(20));
        }
    }
}

/// One HTTP request to the shim; status and body.
fn http(addr: SocketAddr, request: &str, body: &[u8]) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    s.flush().unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_string();
    (code, body)
}

fn get(addr: SocketAddr, path: &str) -> (u16, Value) {
    let (code, body) = http(
        addr,
        &format!("GET {path} HTTP/1.1\r\nHost: shim\r\nConnection: close\r\n\r\n"),
        b"",
    );
    (code, serde_json::from_str(&body).unwrap_or(Value::Null))
}

fn post(addr: SocketAddr, path: &str, params: &Value) -> (u16, Value) {
    let body = params.to_string();
    let (code, text) = http(
        addr,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: shim\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ),
        body.as_bytes(),
    );
    (code, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// A front end's WebSocket to the shim.
struct Ws {
    ws: tungstenite::WebSocket<TcpStream>,
    next: u64,
    notifications: Vec<Value>,
}

impl Ws {
    fn open(addr: SocketAddr) -> Ws {
        let req = format!("ws://{addr}/websocket")
            .into_client_request()
            .unwrap();
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let (ws, _) = tungstenite::client(req, s).expect("the shim accepted the WebSocket");
        Ws {
            ws,
            next: 1,
            notifications: Vec::new(),
        }
    }

    /// Send a request and wait for its answer, keeping the notifications
    /// that arrive meanwhile (at most `secs` of real time).
    fn call(&mut self, method: &str, params: Value, secs: u64) -> Value {
        let id = self.next;
        self.next += 1;
        let request = json!({"jsonrpc": "2.0", "method": method, "params": params, "id": id});
        self.ws
            .write(Message::text(request.to_string()))
            .and_then(|()| self.ws.flush())
            .expect("sent");
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(m) = self.read_one()
                && m.get("id").and_then(Value::as_u64) == Some(id)
            {
                return m;
            }
        }
        panic!("{method} was not answered within {secs} s");
    }

    /// The result of a call, or a panic naming the error.
    fn result(&mut self, method: &str, params: Value, secs: u64) -> Value {
        let answer = self.call(method, params, secs);
        match answer.get("result") {
            Some(v) => v.clone(),
            None => panic!("{method} failed: {answer}"),
        }
    }

    /// One message, if any arrived; notifications are kept.
    fn read_one(&mut self) -> Option<Value> {
        match self.ws.read() {
            Ok(Message::Text(t)) => {
                let v: Value = serde_json::from_str(t.as_str()).expect("JSON");
                if v.get("method").is_some() {
                    self.notifications.push(v);
                    return None;
                }
                Some(v)
            }
            Ok(_) => None,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                None
            }
            Err(e) => panic!("the WebSocket failed: {e}"),
        }
    }

    /// Read for a while, keeping notifications.
    fn pump(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let _ = self.read_one();
        }
    }

    /// Every `print_stats.state` seen in a status update so far.
    fn print_states(&self) -> Vec<String> {
        self.notifications
            .iter()
            .filter(|n| n["method"] == json!("notify_status_update"))
            .filter_map(|n| {
                n["params"][0]["print_stats"]["state"]
                    .as_str()
                    .map(str::to_string)
            })
            .collect()
    }
}

/// The multipart body of an upload.
fn upload_request(addr: SocketAddr, name: &str, content: &str, print: bool) -> (u16, Value) {
    let boundary = "----kstest";
    let mut body = String::new();
    body.push_str(&format!("--{boundary}\r\n"));
    body.push_str("Content-Disposition: form-data; name=\"root\"\r\n\r\ngcodes\r\n");
    body.push_str(&format!("--{boundary}\r\n"));
    body.push_str(&format!(
        "Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n{content}\r\n"
    ));
    body.push_str(&format!("--{boundary}\r\n"));
    body.push_str(&format!(
        "Content-Disposition: form-data; name=\"print\"\r\n\r\n{print}\r\n"
    ));
    body.push_str(&format!("--{boundary}--\r\n"));
    let (code, text) = http(
        addr,
        &format!(
            "POST /server/files/upload HTTP/1.1\r\nHost: shim\r\n\
             Content-Type: multipart/form-data; boundary={boundary}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ),
        body.as_bytes(),
    );
    (code, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[test]
fn a_front_end_connects_runs_gcode_and_prints() {
    let (rig, addr, _client) = Rig::up("front-end");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = done.clone();
    let driver = std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| front_end(addr)));
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        outcome
    });
    rig.drive_time(120, || done.load(std::sync::atomic::Ordering::SeqCst));
    match driver.join() {
        Ok(Ok(())) => {}
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// What a front end does, in the order Moonraker's own documentation
/// gives for a startup.
fn front_end(addr: SocketAddr) {
    // 1. `server.info` until the printer is ready.
    let mut state = String::new();
    for _ in 0..200 {
        let (code, body) = get(addr, "/server/info");
        assert_eq!(code, 200, "{body}");
        state = body["result"]["klippy_state"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if state == "ready" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(state, "ready", "the shim reached the daemon");
    let (code, body) = get(addr, "/printer/info");
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["result"]["state"], json!("ready"));
    assert!(
        body["result"]["software_version"]
            .as_str()
            .is_some_and(|v| v.starts_with("kiseki-")),
        "{body}"
    );

    // 2. The WebSocket: identify, then subscribe.
    let mut ws = Ws::open(addr);
    let id = ws.result(
        "server.connection.identify",
        json!({
            "client_name": "test-front-end",
            "version": "0.1",
            "type": "web",
            "url": "http://localhost",
        }),
        10,
    );
    assert!(id["connection_id"].as_u64().is_some(), "{id}");
    let objects = ws.result("printer.objects.list", json!({}), 10);
    let names: Vec<&str> = objects["objects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for want in [
        "webhooks",
        "print_stats",
        "virtual_sdcard",
        "toolhead",
        "gcode_move",
        "extruder",
        "heater_bed",
        "fan",
        "heaters",
        "display_status",
        "idle_timeout",
        "pause_resume",
    ] {
        assert!(names.contains(&want), "{want} is missing from {names:?}");
    }
    let snapshot = ws.result(
        "printer.objects.subscribe",
        json!({"objects": {
            "print_stats": null,
            "virtual_sdcard": null,
            "toolhead": ["homed_axes", "position"],
            "extruder": ["temperature", "target"],
            "webhooks": null,
        }}),
        10,
    );
    assert_eq!(snapshot["status"]["print_stats"]["state"], json!("standby"));
    assert_eq!(snapshot["status"]["webhooks"]["state"], json!("ready"));
    // The hotend reads a number as soon as the first sample has reached
    // the shim. The daemon answers `ready` before that, so a front end
    // (and this test) can see `null` for a few milliseconds after
    // subscribing: wait for the reading instead of assuming the snapshot
    // already carries it. (This is what made this test fail about once in
    // ten runs; the value is `null`, not wrong.)
    let mut temperature = snapshot["status"]["extruder"]["temperature"].clone();
    for _ in 0..200 {
        if temperature.as_f64().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        let fresh = ws.result(
            "printer.objects.query",
            json!({"objects": {"extruder": ["temperature"]}}),
            10,
        );
        temperature = fresh["status"]["extruder"]["temperature"].clone();
    }
    assert!(
        temperature.as_f64().is_some(),
        "the hotend has a reading: {temperature}"
    );
    assert_eq!(
        snapshot["status"]["toolhead"]["homed_axes"],
        json!(""),
        "nothing is homed yet"
    );

    // 3. Console G-code: homing, answered only when it has finished.
    let answer = ws.result("printer.gcode.script", json!({"script": "G28"}), 60);
    assert_eq!(answer, json!("ok"));
    let homed = ws.result(
        "printer.objects.query",
        json!({"objects": {"toolhead": ["homed_axes"]}}),
        10,
    );
    assert_eq!(homed["status"]["toolhead"]["homed_axes"], json!("xyz"));
    let endstops = ws.result("printer.query_endstops.status", json!({}), 30);
    assert_eq!(
        endstops.get("x").and_then(Value::as_str),
        Some("open"),
        "every configured endstop is reported: {endstops}"
    );

    // 4. Upload a file and see it in the list.
    let (code, body) = upload_request(addr, "shim-print.gcode", PRINT, false);
    assert_eq!(code, 201, "{body}");
    assert_eq!(body["result"]["item"]["path"], json!("shim-print.gcode"));
    assert_eq!(body["result"]["print_started"], json!(false));
    let (code, body) = get(addr, "/server/files/list");
    assert_eq!(code, 200, "{body}");
    let listed: Vec<String> = body["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str().map(str::to_string))
        .collect();
    assert!(
        listed.contains(&"shim-print.gcode".to_string()),
        "{listed:?}"
    );
    let (code, body) = get(addr, "/server/files/metadata?filename=shim-print.gcode");
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["result"]["size"], json!(PRINT.len()));
    assert!(
        body["result"]["modified"].as_f64().is_some_and(|m| m > 0.0),
        "a modification time the front end can show: {body}"
    );
    let (code, text) = http(
        addr,
        "GET /server/files/gcodes/shim-print.gcode HTTP/1.1\r\nHost: shim\r\nConnection: close\r\n\r\n",
        b"",
    );
    assert_eq!(code, 200);
    assert!(text.ends_with(PRINT), "the download is the file: {text:?}");

    // 5. Print it, and watch `print_stats` to the end.
    let answer = ws.result(
        "printer.print.start",
        json!({"filename": "shim-print.gcode"}),
        60,
    );
    assert_eq!(answer, json!("ok"));
    let mut finished = false;
    for _ in 0..600 {
        ws.pump(50);
        if ws
            .print_states()
            .last()
            .is_some_and(|s| s == "complete" || s == "error" || s == "cancelled")
        {
            finished = true;
            break;
        }
    }
    let states = ws.print_states();
    assert!(finished, "the print did not finish: {states:?}");
    assert!(
        states.contains(&"printing".to_string()),
        "the front end saw it printing: {states:?}"
    );
    assert_eq!(
        states.last().map(String::as_str),
        Some("complete"),
        "{states:?}"
    );
    let stats = ws.result(
        "printer.objects.query",
        json!({"objects": {"print_stats": null, "virtual_sdcard": null}}),
        10,
    );
    assert_eq!(
        stats["status"]["print_stats"]["filename"],
        json!("shim-print.gcode")
    );
    assert_eq!(stats["status"]["print_stats"]["state"], json!("complete"));
    assert_eq!(stats["status"]["virtual_sdcard"]["is_active"], json!(false));
    assert!(
        stats["status"]["print_stats"]["total_duration"]
            .as_f64()
            .is_some_and(|d| d > 0.0),
        "{stats}"
    );
    // The G-code it ran was echoed to every client.
    assert!(
        ws.notifications
            .iter()
            .any(|n| n["method"] == json!("notify_gcode_response")),
        "the console was relayed"
    );

    // 6. A notification (no id): it runs, nothing comes back, and the
    // connection goes on serving (it is handed to the daemon's thread,
    // never waited for on this one).
    ws.ws
        .write(Message::text(
            json!({"jsonrpc": "2.0", "method": "printer.gcode.script", "params": {"script": "M117 hello"}})
                .to_string(),
        ))
        .and_then(|()| ws.ws.flush())
        .expect("sent");
    let still_served = ws.result("server.info", json!({}), 10);
    assert_eq!(still_served["klippy_state"], json!("ready"));

    // 7. The front end's own settings.
    ws.result(
        "server.database.post_item",
        json!({"namespace": "test-front-end", "key": "ui.theme", "value": "dark"}),
        10,
    );
    let got = ws.result(
        "server.database.get_item",
        json!({"namespace": "test-front-end", "key": "ui.theme"}),
        10,
    );
    assert_eq!(got["value"], json!("dark"));
    let (code, body) = get(addr, "/server/database/list");
    assert_eq!(code, 200, "{body}");
    assert!(
        body["result"]["namespaces"]
            .as_array()
            .unwrap()
            .contains(&json!("test-front-end"))
    );
    // They are on disk, not only in memory: a restart of the shim keeps
    // them (review finding 4).
    let stored = get(addr, "/server/config").1["result"]["config"]["server"]["klippy_uds_address"]
        .as_str()
        .map(|s| {
            std::path::Path::new(s)
                .with_file_name("shim")
                .join("database.json")
        });
    let stored = stored.expect("the data directory");
    let text =
        std::fs::read_to_string(&stored).unwrap_or_else(|e| panic!("{}: {e}", stored.display()));
    assert!(
        text.contains("test-front-end") && text.contains("dark"),
        "the store was written: {text}"
    );

    // 8. Deleting the file goes through the daemon.
    let (code, body) = post(
        addr,
        "/printer/gcode/script",
        &json!({"script": "M117 done\nSDCARD_RESET_FILE"}),
    );
    assert_eq!(code, 200, "{body}");
    let (code, text) = http(
        addr,
        "DELETE /server/files/gcodes/shim-print.gcode HTTP/1.1\r\nHost: shim\r\n\
         Connection: close\r\n\r\n",
        b"",
    );
    assert_eq!(code, 200, "{text}");
    let (_, body) = get(addr, "/server/files/list");
    let listed: Vec<String> = body["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str().map(str::to_string))
        .collect();
    assert!(
        !listed.contains(&"shim-print.gcode".to_string()),
        "{listed:?}"
    );
}

/// Two uploads of a megabyte each, at the same time: the streaming
/// parser over a real socket at a size worth streaming, and two spool
/// files that must not collide (the review found both untested).
#[test]
fn two_large_uploads_at_once_both_arrive() {
    let (rig, addr, _client) = Rig::up("uploads");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = done.clone();
    let driver = std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for _ in 0..200 {
                if get(addr, "/server/info").1["result"]["klippy_state"] == json!("ready") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // A megabyte of real G-code lines, as a slicer writes them.
            let mut content = String::new();
            let mut x = 0.0f64;
            while content.len() < (1 << 20) {
                x += 0.01;
                content.push_str(&format!("G1 X{x:.2} Y{x:.2} E{x:.4} F1200\n"));
            }
            let both: Vec<_> = ["big-a.gcode", "big-b.gcode"]
                .into_iter()
                .map(|name| {
                    let body = content.clone();
                    std::thread::spawn(move || (name, upload_request(addr, name, &body, false)))
                })
                .collect();
            for h in both {
                let (name, (code, body)) = h.join().expect("the upload thread");
                assert_eq!(code, 201, "{name}: {body}");
                assert_eq!(body["result"]["item"]["path"], json!(name));
                assert_eq!(
                    body["result"]["item"]["size"].as_u64(),
                    Some(content.len() as u64),
                    "{name} arrived whole: {body}"
                );
            }
            let (_, body) = get(addr, "/server/files/list");
            let listed: Vec<(String, u64)> = body["result"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|f| {
                    Some((
                        f["path"].as_str()?.to_string(),
                        f["size"].as_u64().unwrap_or(0),
                    ))
                })
                .collect();
            for name in ["big-a.gcode", "big-b.gcode"] {
                assert!(
                    listed.contains(&(name.to_string(), content.len() as u64)),
                    "{name} is in the list at its full size: {listed:?}"
                );
            }
        }));
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        outcome
    });
    rig.drive_time(120, || done.load(std::sync::atomic::Ordering::SeqCst));
    match driver.join() {
        Ok(Ok(())) => {}
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// What a web page can make a browser do on its own: a `GET` with no
/// `Origin`, no preflight and no interaction (`<img src=...>`). None of
/// it may reach the printer (review finding 1).
#[test]
fn a_drive_by_get_cannot_move_the_printer() {
    let (rig, addr, _client) = Rig::up("drive-by");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = done.clone();
    let driver = std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for _ in 0..200 {
                if get(addr, "/server/info").1["result"]["klippy_state"] == json!("ready") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // The hotend: `<img src=".../printer/gcode/script?script=M104 S250">`.
            let (code, body) = get(addr, "/printer/gcode/script?script=M104%20S250");
            assert_eq!(code, 400, "a drive-by GET was served: {body}");
            let (_, q) = post(
                addr,
                "/printer/objects/query",
                &json!({"objects": {"extruder": ["target"]}}),
            );
            assert_eq!(
                q["result"]["status"]["extruder"]["target"],
                json!(0.0),
                "nothing was heated: {q}"
            );
            // The emergency stop, and starting a print.
            let (code, body) = get(addr, "/printer/emergency_stop");
            assert_eq!(code, 400, "{body}");
            let (code, body) = get(addr, "/printer/print/start?filename=a.gcode");
            assert_eq!(code, 400, "{body}");
            let (_, info) = get(addr, "/server/info");
            assert_eq!(
                info["result"]["klippy_state"],
                json!("ready"),
                "the printer was not stopped: {info}"
            );
            // A browser's cross-site request is refused even as a POST.
            let body = json!({"script": "M104 S250"}).to_string();
            let (code, text) = http(
                addr,
                &format!(
                    "POST /printer/gcode/script HTTP/1.1\r\nHost: shim\r\n\
                     Content-Type: application/json\r\nSec-Fetch-Site: cross-site\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                body.as_bytes(),
            );
            assert_eq!(code, 403, "{text}");
            // The front end's own POST still works.
            let (code, body) = post(
                addr,
                "/printer/gcode/script",
                &json!({"script": "M104 S60"}),
            );
            assert_eq!(code, 200, "{body}");
            let (_, q) = post(
                addr,
                "/printer/objects/query",
                &json!({"objects": {"extruder": ["target"]}}),
            );
            assert_eq!(q["result"]["status"]["extruder"]["target"], json!(60.0));
            let (code, _) = post(addr, "/printer/gcode/script", &json!({"script": "M104 S0"}));
            assert_eq!(code, 200);
        }));
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        outcome
    });
    rig.drive_time(120, || done.load(std::sync::atomic::Ordering::SeqCst));
    match driver.join() {
        Ok(Ok(())) => {}
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => std::panic::resume_unwind(e),
    }
}

#[test]
fn the_shim_reports_the_daemon_going_away_and_coming_back() {
    let (mut rig, addr, _client) = Rig::up("reconnect");
    // A client that is connected throughout sees both notifications.
    let client = rig.shim.add_client();
    let ready = |rig: &Rig| rig.shim.link.ready();
    rig.wait_real(20, |r| ready(r));
    // It follows the printer, as a front end does.
    client.subscribe(
        kiseki_moonraker::subs::selection_of(
            &serde_json::from_str(r#"{"print_stats":null,"webhooks":null}"#).unwrap(),
        ),
        &rig.shim.view(),
    );
    let _ = client.take();
    assert_eq!(
        get(addr, "/server/info").1["result"]["klippy_state"],
        json!("ready")
    );

    // The daemon's listener goes away: every call is refused and the
    // clients are told.
    if let Some(s) = rig.server.take() {
        s.shutdown();
    }
    rig.wait_real(20, |r| !ready(r));
    let (code, body) = get(addr, "/server/info");
    assert_eq!(code, 200, "the shim itself stays up");
    assert_eq!(body["result"]["klippy_state"], json!("disconnected"));
    assert_eq!(body["result"]["klippy_connected"], json!(false));
    let (code, body) = get(addr, "/printer/info");
    assert_eq!(code, 503, "{body}");
    let lines = client.take();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("notify_klippy_disconnected")),
        "the clients were told: {lines:?}"
    );

    // It comes back on the same socket.
    rig.serve_again();
    rig.wait_real(30, |r| ready(r));
    let (_, body) = get(addr, "/server/info");
    assert_eq!(body["result"]["klippy_state"], json!("ready"));
    let lines = client.take();
    assert!(
        lines.iter().any(|l| l.contains("notify_klippy_ready")),
        "and told again: {lines:?}"
    );
    // Its whole selection comes again, not a delta against the values it
    // was shown before the outage (review finding 11): the view was
    // emptied while the daemon was away.
    let resent: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("notify_status_update"))
        .collect();
    assert!(
        resent
            .iter()
            .any(|l| l.contains("\"print_stats\"") && l.contains("\"webhooks\"")),
        "the subscription was sent again in full: {lines:?}"
    );
    let objects = post(
        addr,
        "/printer/objects/query",
        &json!({"objects": {"toolhead": null}}),
    );
    assert_eq!(
        objects.0, 200,
        "the printer is served again: {:?}",
        objects.1
    );
}

#[test]
fn what_the_shim_refuses() {
    let (rig, addr, _client) = Rig::up("refusals");
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = done.clone();
    let driver = std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Wait for the daemon before asking anything of the printer.
            for _ in 0..200 {
                let (_, body) = get(addr, "/server/info");
                if body["result"]["klippy_state"] == json!("ready") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // No such method, over both transports.
            let (code, body) = get(addr, "/server/nonsense");
            assert_eq!(code, 404, "{body}");
            let mut ws = Ws::open(addr);
            let answer = ws.call("server.nonsense", json!({}), 10);
            assert_eq!(answer["error"]["code"], json!(-32601), "{answer}");
            // Directories: refused with a reason.
            let (code, body) = post(
                addr,
                "/server/files/directory",
                &json!({"path": "gcodes/x"}),
            );
            assert_eq!(code, 400, "{body}");
            assert!(
                body["error"]["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("directories")),
                "{body}"
            );
            // A file name the daemon would not take.
            let (code, body) = upload_request(addr, "notes.txt", "hello", false);
            assert_eq!(code, 400, "{body}");
            // Starting a file that is not there.
            let (code, body) = post(
                addr,
                "/printer/print/start",
                &json!({"filename": "missing.gcode"}),
            );
            assert_eq!(code, 404, "{body}");
            // `printer.objects.subscribe` is a WebSocket method.
            let (code, body) = post(
                addr,
                "/printer/objects/subscribe",
                &json!({"objects": {"toolhead": null}}),
            );
            assert_eq!(code, 400, "{body}");
            assert!(
                body["error"]["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("WebSocket")),
                "{body}"
            );
            // An emergency stop, and what it leaves behind.
            let answer = ws.result("printer.emergency_stop", json!({}), 30);
            assert_eq!(answer, json!("ok"));
            let mut state = String::new();
            for _ in 0..100 {
                ws.pump(50);
                let v = ws.result(
                    "printer.objects.query",
                    json!({"objects": {"webhooks": null}}),
                    10,
                );
                state = v["status"]["webhooks"]["state"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if state == "shutdown" {
                    break;
                }
            }
            assert_eq!(state, "shutdown", "an estop is Klipper's shutdown state");
            let (_, body) = get(addr, "/server/info");
            assert_eq!(body["result"]["klippy_state"], json!("shutdown"));
        }));
        finished.store(true, std::sync::atomic::Ordering::SeqCst);
        outcome
    });
    rig.drive_time(120, || done.load(std::sync::atomic::Ordering::SeqCst));
    match driver.join() {
        Ok(Ok(())) => {}
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => std::panic::resume_unwind(e),
    }
}
