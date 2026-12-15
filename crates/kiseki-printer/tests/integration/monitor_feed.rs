// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The monitor's feed in the daemon (`docs/monitor-in-daemon-proposal.md`
//! slice 2): a daemon on the simulated printer in virtual time, its
//! telemetry sampler feeding [`Feed`] through the in-process sink, the TCP
//! port serving `/monitor/ws` (the `monitor` record, hello, backlog,
//! `backlog_end`, then live records) and `/monitor/history`; the token,
//! Origin and method checks and the feed's bounds before the feed is
//! touched; `404` without a feed (`--no-telemetry`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets against the server's real threads; the only real sleeps are
// steps of capped waits for those threads (the daemon itself runs in
// virtual time).
#![allow(clippy::disallowed_methods)]

use kiseki_api::{Call, JobStartParams, StateDoc, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_httpd::tungstenite::{self, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::telemetry::{INTERVAL, Sink, TapOptions};
use kiseki_printer::auth::{self, Tokens};
use kiseki_printer::monitor::Feed;
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions, LocalClient, SimSlot};
use kiseki_time::Clock;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static DIRS: AtomicU32 = AtomicU32::new(0);

/// A WebSocket client of the feed.
pub type Ws = tungstenite::WebSocket<TcpStream>;

/// A daemon on the simulated printer in a virtual world with the feed
/// (unless `telemetry` is false) and its TCP port.
pub struct Rig {
    pub clock: Clock,
    pub daemon: Option<Daemon>,
    pub sim: SimSlot,
    pub feed: Option<Feed>,
    pub server: Option<Server>,
    pub dir: PathBuf,
}

impl Rig {
    /// Brought up to `idle`, with a job file `moves.gcode`.
    pub fn up(seed: u64, telemetry: bool, tokens: Option<Arc<Tokens>>) -> (Rig, LocalClient) {
        let dir = std::env::temp_dir().join(format!(
            "kiseki-printer-feed-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Travel only (no heating, no extrusion): about 40 s of motion.
        let mut moves = String::from("G28\nG90\n");
        for i in 0..20 {
            let (x, y) = if i % 2 == 0 { (150, 150) } else { (50, 50) };
            moves.push_str(&format!("G1 X{x} Y{y} Z5 F3000\n"));
        }
        std::fs::write(dir.join("moves.gcode"), moves).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = kiseki_machine::sim::with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        let clock = kiseki_time::World::new(seed);
        let (source, sim) = kiseki_printer::sim_source(SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        });
        let mut opts = DaemonOptions::new("ender3-skr-mini-test-fixture", Ok(cfg), source, &dir);
        opts.latch_file = Some(dir.join("estop-latched"));
        let feed = telemetry.then(|| {
            let (sink, rx) = Sink::channel();
            opts.telemetry = Some(
                kiseki_machine::telemetry::Tap::bind(TapOptions {
                    sink: Some(sink),
                    source: "test".into(),
                    interval: INTERVAL,
                })
                .unwrap(),
            );
            Feed::start(rx, 4 << 20).unwrap()
        });
        let daemon = Daemon::spawn(&clock, opts).unwrap();
        if let Some(f) = &feed {
            let h = daemon.handle();
            f.on_failure(move |t| h.note(kiseki_api::Level::Warn, t));
        }
        let server = server::start(
            &daemon.handle(),
            ServerOptions {
                unix: None,
                tcp: Some("127.0.0.1:0".into()),
                allow_origins: Vec::new(),
                static_dir: None,
                require_token: tokens.is_some(),
                disable_token: false,
                tokens,
                feed: feed.clone(),
                firmware: None,
            },
        )
        .unwrap();
        let r = Rig {
            clock,
            daemon: Some(daemon),
            sim,
            feed,
            server: Some(server),
            dir,
        };
        let c = r.client();
        let d = wait(&c, 30, |d| d.summary != Summary::Connecting);
        assert_eq!(d.summary, Summary::Idle, "{d:?}");
        (r, c)
    }

    pub fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }

    pub fn addr(&self) -> SocketAddr {
        self.server.as_ref().unwrap().tcp_addr().unwrap()
    }

    pub fn feed(&self) -> &Feed {
        self.feed.as_ref().unwrap()
    }

    pub fn sleep(&self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
    }

    /// Start `moves.gcode`.
    pub fn print(&self, c: &LocalClient) {
        c.call(Call::JobStart(JobStartParams {
            file: "moves.gcode".into(),
            run: None,
        }))
        .unwrap();
    }

    pub fn heater_on(&self) -> bool {
        let g = self.sim.lock().unwrap();
        let Some(s) = g.as_ref() else { return false };
        let th = s.device(0).thermal();
        th.lock().unwrap().heater_on.iter().any(|on| *on)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let end = |r: &mut Rig| {
            if let Some(s) = r.server.take() {
                s.shutdown();
            }
            if let Some(d) = r.daemon.take() {
                d.shutdown();
            }
            if let Some(f) = r.feed.take() {
                f.shutdown();
            }
        };
        if std::thread::panicking() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| end(self)));
        } else {
            end(self);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait up to `secs` of virtual time for a state.
pub fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

/// Wait (capped, real time) until `f` holds: for the server's and the
/// feed's real threads.
pub fn until(what: &str, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Wait until `f` holds: in steps of 100 ms of virtual time (at most a
/// minute) while the daemon runs, then (capped) in real time for the
/// feed's real threads.
pub fn until_v(r: &Rig, what: &str, f: impl Fn() -> bool) {
    for _ in 0..600 {
        if f() {
            return;
        }
        r.sleep(100);
    }
    until(what, f);
}

/// A raw request; status and body.
pub fn http(addr: SocketAddr, req: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (code, body.to_string())
}

/// `GET path` with `extra` header lines.
pub fn get(addr: SocketAddr, path: &str, extra: &str) -> (u16, String) {
    http(
        addr,
        &format!("GET {path} HTTP/1.1\r\nHost: x\r\n{extra}Connection: close\r\n\r\n"),
    )
}

/// Open the feed's WebSocket (`query` appended), with `headers`.
pub fn ws(
    addr: SocketAddr,
    query: &str,
    headers: &[(&'static str, String)],
) -> Result<Ws, tungstenite::Error> {
    let mut req = format!("ws://{addr}/monitor/ws{query}")
        .into_client_request()
        .unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(*k, v.parse().unwrap());
    }
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    tungstenite::client(req, s)
        .map(|(w, _)| w)
        .map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => e,
            tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::ConnectionClosed,
        })
}

/// The HTTP status of a refused handshake.
pub fn ws_status(r: Result<Ws, tungstenite::Error>) -> u16 {
    match r {
        Err(tungstenite::Error::Http(resp)) => resp.status().as_u16(),
        Ok(_) => 101,
        Err(e) => panic!("{e}"),
    }
}

fn kind(line: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(line).unwrap();
    v["type"].as_str().unwrap_or("").to_string()
}

/// Text messages up to and including `backlog_end`.
fn backlog(w: &mut Ws) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        if let tungstenite::Message::Text(t) = w.read().unwrap() {
            let t = t.as_str().to_string();
            let end = kind(&t) == "backlog_end";
            out.push(t);
            if end {
                return out;
            }
        }
        assert!(out.len() < 100_000);
    }
}

#[test]
fn the_feed_is_served_by_the_daemon_backlog_then_live() {
    let (r, c) = Rig::up(31, true, None);
    // Some history at full rate.
    r.sleep(2000);
    until("the feed saw the stream", || r.feed().status().session >= 1);
    assert_eq!(r.feed().status().mode, "live");
    assert_eq!(r.feed().status().status, "running");

    let mut w = ws(r.addr(), "?full_s=60", &[]).unwrap();
    let b = backlog(&mut w);
    let kinds: Vec<String> = b.iter().map(|l| kind(l)).collect();
    assert_eq!(kinds[0], "monitor", "{kinds:?}");
    assert_eq!(kinds[1], "hello", "{kinds:?}");
    let snaps = kinds.iter().filter(|k| *k == "snap").count();
    assert!(snaps >= 20, "{snaps} backlog snapshots: {kinds:?}");
    let backlog_seq: Vec<u64> = b
        .iter()
        .filter(|l| kind(l) == "snap")
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    let last_backlog = *backlog_seq.last().unwrap();

    // Live: a reader on a real thread while the print runs in virtual time.
    let live: Arc<Mutex<Vec<String>>> = Arc::default();
    let l2 = live.clone();
    let reader = std::thread::spawn(move || {
        while let Ok(m) = w.read() {
            if let tungstenite::Message::Text(t) = m {
                l2.lock().unwrap().push(t.as_str().to_string());
            }
            if l2.lock().unwrap().len() >= 40 {
                let _ = w.close(None);
                break;
            }
        }
    });
    r.print(&c);
    until_v(&r, "40 live records", || live.lock().unwrap().len() >= 40);
    reader.join().unwrap();
    let live = live.lock().unwrap().clone();
    let live_seq: Vec<u64> = live
        .iter()
        .filter(|l| kind(l) == "snap")
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["seq"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert!(!live_seq.is_empty(), "{live:?}");
    assert!(
        live_seq.iter().all(|s| *s + 1 >= last_backlog),
        "{live_seq:?}"
    );
    assert!(live_seq.windows(2).all(|w| w[0] < w[1]), "{live_seq:?}");
    // The job is in the live snapshots.
    assert!(
        live.iter().any(|l| l.contains("\"job\":{")),
        "no job in the live records"
    );

    // The history range: NDJSON of snapshots and events.
    let (code, body) = get(r.addr(), "/monitor/history?from=0&to=1e9", "");
    assert_eq!(code, 200, "{body}");
    let lines: Vec<&str> = body.lines().collect();
    assert!(
        lines.iter().filter(|l| kind(l) == "snap").count() >= 20,
        "{} lines",
        lines.len()
    );
    let (code, body) = get(r.addr(), "/monitor/history?from=x", "");
    assert_eq!(code, 400, "{body}");
    drop(c);
}

/// A fault that happens while nobody is connected is in the backlog a late
/// client gets, before `backlog_end` (the old tap socket's guarantee, now
/// the feed's).
#[test]
fn a_late_client_sees_a_fault_from_before_it_connected() {
    let (r, c) = Rig::up(33, true, None);
    r.sleep(1000);
    c.call(Call::Estop).unwrap();
    r.sleep(3000);
    until("the feed saw the stream", || r.feed().status().session >= 1);
    let mut w = ws(r.addr(), "", &[]).unwrap();
    let b = backlog(&mut w);
    let fault = b
        .iter()
        .position(|l| kind(l) == "event" && l.contains("\"level\":\"fault\""));
    let end = b.len() - 1;
    assert!(
        fault.is_some_and(|f| f < end),
        "no fault event in the late client's backlog: {b:?}"
    );
    drop(c);
}

#[test]
fn origin_method_and_bounds_guard_the_feed() {
    let (r, _c) = Rig::up(32, true, None);
    let a = r.addr();
    // Another site's page.
    let o = [("Origin", "http://evil.example".to_string())];
    assert_eq!(ws_status(ws(a, "", &o)), 403);
    let (code, _) = get(a, "/monitor/history", "Origin: http://evil.example\r\n");
    assert_eq!(code, 403);
    // The page this daemon served.
    let mine = [("Origin", format!("http://{a}"))];
    let first = ws(a, "", &mine).unwrap();
    // A WebSocket path is GET only; the range takes HEAD too.
    let (code, _) = http(
        a,
        "POST /monitor/ws HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(code, 405);
    let (code, _) = http(
        a,
        "POST /monitor/history HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n",
    );
    assert_eq!(code, 405);
    let (code, body) = http(a, "HEAD /monitor/history HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!((code, body.as_str()), (200, ""));
    // Eight feed clients at once; the ninth is busy.
    let mut held = vec![first];
    for _ in 1..kiseki_printer::monitor::MAX_CLIENTS {
        held.push(ws(a, "?cap=0", &[]).unwrap());
    }
    until("eight clients", || r.feed().clients() == 8);
    let e = ws(a, "", &[]);
    assert_eq!(ws_status(e), 503);
    drop(held);
    until("the places freed", || r.feed().clients() == 0);
    assert!(ws(a, "?cap=0", &[]).is_ok());
}

#[test]
fn a_port_that_needs_a_token_guards_the_feed() {
    let dir = std::env::temp_dir().join(format!("kiseki-feed-tokens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = auth::token_file(&dir);
    let token = auth::add(&file, "phone").unwrap();
    let (r, _c) = Rig::up(33, true, Some(Tokens::open(&file)));
    let a = r.addr();
    assert_eq!(ws_status(ws(a, "", &[])), 401);
    assert_eq!(get(a, "/monitor/history", "").0, 401);
    let bearer = [("Authorization", format!("Bearer {token}"))];
    assert!(ws(a, "?cap=0", &bearer).is_ok());
    let (code, _) = get(
        a,
        "/monitor/history?from=0&to=0",
        &format!("Authorization: Bearer {token}\r\n"),
    );
    assert_eq!(code, 200);
    drop(r);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_telemetry_the_feed_paths_answer_404() {
    let (r, _c) = Rig::up(34, false, None);
    let a = r.addr();
    for p in ["/monitor/history", "/monitor/ws"] {
        let (code, body) = get(a, p, "");
        assert_eq!(code, 404, "{p}: {body}");
        assert!(body.contains("telemetry is off (--no-telemetry)"), "{body}");
    }
    assert_eq!(ws_status(ws(a, "", &[])), 404);
}
