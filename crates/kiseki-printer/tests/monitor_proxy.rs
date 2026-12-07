// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The monitor's stream through the daemon's port
//! (`docs/daemon-front-door-proposal.md` section 4): the request sent
//! upstream (path rewritten, no `Cookie` or `Authorization`), the byte
//! pipe both ways, `502` without a monitor, `503` for the ninth proxied
//! connection, the token check and Origin rule before the monitor is
//! connected to, a revoked token and the shutdown closing a proxied
//! connection, a silent monitor or client timing out, a half-closing
//! client answered, and the real monitor's feed (kept alive by its pings
//! past the idle timeout) and history through the daemon.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets against a real clock (the server is real time by design);
// the only sleeps are steps of capped waits.
#![allow(clippy::disallowed_methods)]

use kiseki_httpd::tungstenite::{self, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use kiseki_monitor::history::History;
use kiseki_monitor::web::Hub;
use kiseki_printer::auth::{self, Tokens};
use kiseki_printer::proxy::Upstream;
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use kiseki_telemetry::{Hello, Record, Snapshot};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A WebSocket key of the right shape (RFC 6455 section 4.1's example).
const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

fn base(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-mproxy-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("gcode")).unwrap();
    d
}

/// A daemon whose config did not load (the server needs no machine).
fn daemon(base: &Path) -> Daemon {
    let (source, _) = kiseki_printer::sim_source(SimOptions::default());
    let opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:1:1: error: example".into()]),
        source,
        base.join("gcode"),
    );
    Daemon::spawn(&kiseki_time::Clock::real(), opts).unwrap()
}

fn upstream(addr: SocketAddr) -> Upstream {
    Upstream::new(&addr.to_string()).unwrap()
}

fn start(
    d: &Daemon,
    tokens: Option<Arc<Tokens>>,
    require: bool,
    monitor: Option<Upstream>,
) -> Server {
    server::start(
        &d.handle(),
        ServerOptions {
            unix: None,
            tcp: Some("127.0.0.1:0".into()),
            allow_origins: Vec::new(),
            static_dir: None,
            tokens,
            require_token: require,
            monitor,
        },
    )
    .unwrap()
}

/// What a stub monitor saw: request heads in arrival order.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>);

impl Seen {
    fn heads(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn accepted(&self) -> usize {
        self.1.load(Ordering::SeqCst)
    }
}

/// Read a request head (to the blank line) from `s`.
fn read_head(s: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match s.read(&mut b) {
            Ok(1) => head.push(b[0]),
            _ => break,
        }
        assert!(head.len() < 65536);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// A stub monitor: records each head; `/history` gets a fixed body; `/ws`
/// gets a `101` and then an echo of every byte (`silent`: nothing after
/// the `101`, and nothing read).
fn stub(silent: bool) -> (SocketAddr, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Seen::default();
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            s2.1.fetch_add(1, Ordering::SeqCst);
            let seen = s2.clone();
            std::thread::spawn(move || {
                let head = read_head(&mut c);
                seen.0.lock().unwrap().push(head.clone());
                if head.starts_with("GET /history") {
                    let _ = c.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nstub!\n",
                    );
                    return;
                }
                let _ = c.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n");
                if silent {
                    // Held open until the proxy gives up.
                    let mut b = [0u8; 64];
                    let _ = c.set_read_timeout(Some(Duration::from_secs(20)));
                    while matches!(c.read(&mut b), Ok(n) if n > 0) {}
                    return;
                }
                let mut b = [0u8; 4096];
                loop {
                    match c.read(&mut b) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            if c.write_all(&b[..n]).is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });
    (addr, seen)
}

/// A raw request; status, head and body.
fn http(addr: SocketAddr, req: &str) -> (u16, String, String) {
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
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (code, head.to_string(), body.to_string())
}

/// A WebSocket handshake head for `/monitor/ws` with `extra` headers, sent
/// raw (the stub answers no real WebSocket).
fn ws_head(extra: &str) -> String {
    format!(
        "GET /monitor/ws?full_s=5&evil=1 HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Version: 13\r\n{extra}\r\n"
    )
}

/// Open a raw proxied connection: the head sent and the `101` read.
fn open_raw(addr: SocketAddr, extra: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(ws_head(extra).as_bytes()).unwrap();
    let head = read_head(&mut s);
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    s
}

/// Wait (capped) until `f` holds.
fn until(what: &str, f: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The request upstream is rebuilt: path rewritten, query reduced, no
/// credentials; bytes then pass both ways.
#[test]
fn the_head_is_rewritten_and_bytes_pass_both_ways() {
    let b = base("pipe");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let t = auth::add(&file, "phone").unwrap();
    let (up, seen) = stub(false);
    let srv = start(&d, Some(Tokens::open(&file)), true, Some(upstream(up)));
    let addr = srv.tcp_addr().unwrap();
    let creds = format!("Authorization: Bearer {t}\r\nCookie: kiseki_token_1={t}\r\n");
    // History: the stub's body comes back, the head it saw has no secret.
    let (code, _, body) = http(
        addr,
        &format!("GET /monitor/history?from=1&to=2&x=y HTTP/1.1\r\nHost: x\r\n{creds}\r\n"),
    );
    assert_eq!((code, body.as_str()), (200, "stub!\n"));
    // The WebSocket path: an echo through the pipe.
    let mut s = open_raw(addr, &creds);
    assert_eq!(srv.proxied(), 1);
    s.write_all(b"both ways").unwrap();
    let mut got = [0u8; 9];
    s.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"both ways");
    let heads = seen.heads();
    assert_eq!(heads.len(), 2, "{heads:?}");
    assert!(
        heads[0].starts_with("GET /history?from=1&to=2 HTTP/1.1\r\n"),
        "{}",
        heads[0]
    );
    assert!(
        heads[1].starts_with("GET /ws?full_s=5 HTTP/1.1\r\n"),
        "{}",
        heads[1]
    );
    assert!(heads[1].contains(&format!("Sec-WebSocket-Key: {KEY}\r\n")));
    for h in &heads {
        assert!(!h.contains(&t), "a credential went upstream: {h}");
        assert!(!h.to_ascii_lowercase().contains("cookie"), "{h}");
        assert!(!h.to_ascii_lowercase().contains("authorization"), "{h}");
    }
    // The client ends: the proxied place is freed.
    drop(s);
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// No monitor at the address: `502` with the `io` code and how to start
/// it; `--no-monitor`: the paths are not served (`404`).
#[test]
fn an_absent_monitor_is_a_502_and_no_monitor_a_404() {
    let b = base("absent");
    let d = daemon(&b);
    // A port nothing listens on.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let srv = start(&d, None, false, Some(upstream(free)));
    let addr = srv.tcp_addr().unwrap();
    for req in [
        "GET /monitor/history HTTP/1.1\r\nHost: x\r\n\r\n".to_string(),
        ws_head(""),
    ] {
        let (code, _, body) = http(addr, &req);
        assert_eq!(code, 502, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["code"], "io", "{v}");
        let m = v["message"].as_str().unwrap();
        assert!(
            m.contains(&format!("kiseki-monitor is not running at {free}"))
                && m.contains("kiseki-monitor --web"),
            "{m}"
        );
    }
    // The reply is sent before the place is released: wait for it.
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    let srv = start(&d, None, false, None);
    let (code, _, _) = http(
        srv.tcp_addr().unwrap(),
        "GET /monitor/history HTTP/1.1\r\nHost: x\r\n\r\n",
    );
    assert_eq!(code, 404);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// Eight proxied connections at once; the ninth is `503` without reaching
/// the monitor; one closed makes room again.
#[test]
fn the_ninth_proxied_connection_is_refused() {
    let b = base("bound");
    let d = daemon(&b);
    let (up, seen) = stub(false);
    let srv = start(&d, None, false, Some(upstream(up)));
    let addr = srv.tcp_addr().unwrap();
    let mut open: Vec<TcpStream> = (0..kiseki_printer::proxy::MAX_PROXIED)
        .map(|_| open_raw(addr, ""))
        .collect();
    assert_eq!(srv.proxied(), 8);
    let (code, _, body) = http(addr, &ws_head(""));
    assert_eq!(code, 503, "{body}");
    assert!(body.contains("too many monitor connections (8)"), "{body}");
    assert_eq!(seen.accepted(), 8, "the ninth never reached the monitor");
    // The rest of the server is unaffected.
    let (code, _, _) = http(addr, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(code, 200);
    drop(open.pop());
    until("place freed", || srv.proxied() == 7);
    open.push(open_raw(addr, ""));
    assert_eq!(srv.proxied(), 8);
    // The shutdown closes every proxied connection (and returns).
    srv.shutdown();
    for mut s in open {
        let mut buf = [0u8; 16];
        assert!(matches!(s.read(&mut buf), Ok(0) | Err(_)));
    }
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// The token check and the Origin rule come before the monitor is
/// connected to; a removed token closes its proxied connection.
#[test]
fn token_and_origin_guard_the_monitor_paths() {
    let b = base("token");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let t = auth::add(&file, "phone").unwrap();
    let tokens = Tokens::open(&file);
    let (up, seen) = stub(false);
    let srv = start(&d, Some(tokens.clone()), true, Some(upstream(up)));
    let addr = srv.tcp_addr().unwrap();
    for req in [
        "GET /monitor/history HTTP/1.1\r\nHost: x\r\n\r\n".to_string(),
        ws_head(""),
        ws_head("Authorization: Bearer wrong\r\n"),
        // Any other path under /monitor/ is behind the token too.
        "GET /monitor/other HTTP/1.1\r\nHost: x\r\n\r\n".to_string(),
    ] {
        let (code, _, body) = http(addr, &req);
        assert_eq!(code, 401, "{req}: {body}");
    }
    let bearer = format!("Authorization: Bearer {t}\r\n");
    let (code, _, _) = http(
        addr,
        &ws_head(&format!("{bearer}Origin: http://elsewhere:8080\r\n")),
    );
    assert_eq!(code, 403);
    // Not a WebSocket handshake, or not GET: refused here.
    let (code, _, _) = http(
        addr,
        &format!("GET /monitor/ws HTTP/1.1\r\nHost: x\r\n{bearer}\r\n"),
    );
    assert_eq!(code, 400);
    let (code, _, _) = http(
        addr,
        &format!("POST /monitor/history HTTP/1.1\r\nHost: x\r\n{bearer}Content-Length: 0\r\n\r\n"),
    );
    assert_eq!(code, 405);
    assert_eq!(
        seen.accepted(),
        0,
        "refused requests never reach the monitor"
    );
    // A valid token and the page's own origin: through.
    let mut s = open_raw(addr, &format!("{bearer}Origin: http://{addr}\r\n"));
    assert_eq!(seen.accepted(), 1);
    auth::remove(&file, "phone").unwrap();
    tokens.request_reload();
    let t0 = Instant::now();
    let mut buf = [0u8; 16];
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "not closed");
    }
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A monitor that goes silent (hung, stopped) is given up after its idle
/// timeout; the client's place is freed.
#[test]
fn a_silent_monitor_is_given_up() {
    let b = base("idle");
    let d = daemon(&b);
    let (up, _) = stub(true);
    let mut u = upstream(up);
    u.idle = Duration::from_millis(200);
    let srv = start(&d, None, false, Some(u));
    let addr = srv.tcp_addr().unwrap();
    let mut s = open_raw(addr, "");
    let t0 = Instant::now();
    let mut buf = [0u8; 16];
    assert!(matches!(s.read(&mut buf), Ok(0) | Err(_)));
    assert!(t0.elapsed() < Duration::from_secs(5));
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A client that goes silent while the monitor keeps sending (a phone
/// that left the network without a FIN; a browser answers every ping) is
/// given up after the idle timeout; the place is freed.
#[test]
fn a_silent_client_is_given_up() {
    let b = base("silentc");
    let d = daemon(&b);
    // A monitor that sends a byte every 50 ms and never reads.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let up = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            std::thread::spawn(move || {
                let _ = read_head(&mut c);
                let _ = c.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n");
                for _ in 0..400 {
                    if c.write_all(b".").is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
        }
    });
    let mut u = upstream(up);
    u.idle = Duration::from_millis(400);
    let srv = start(&d, None, false, Some(u));
    let addr = srv.tcp_addr().unwrap();
    let mut s = open_raw(addr, "");
    assert_eq!(srv.proxied(), 1);
    let t0 = Instant::now();
    // The client reads (the monitor's bytes arrive) but sends nothing.
    let mut buf = [0u8; 64];
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "not closed");
    }
    assert!(
        t0.elapsed() >= Duration::from_millis(300),
        "{:?}",
        t0.elapsed()
    );
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A monitor web server with 100 snapshots (5 s at 20 Hz) of history.
fn real_monitor(ping_every: Duration) -> (SocketAddr, Hub) {
    let mut h = History::default();
    h.push_record(Record::Hello(Hello {
        printer: "t".into(),
        interval_s: 0.05,
        ..Hello::default()
    }));
    for i in 0..100u64 {
        h.push_record(Record::Snap(Snapshot {
            seq: i + 1,
            t_s: i as f64 * 0.05,
            ..Snapshot::default()
        }));
    }
    let hub = Hub::default();
    let maddr = kiseki_monitor::web::serve_with(
        "127.0.0.1:0",
        None,
        Arc::new(Mutex::new(h)),
        hub.clone(),
        ping_every,
    )
    .unwrap();
    (maddr, hub)
}

/// A client that half-closes after its request (`nc -N`, some HTTP/1.0
/// tools) still gets the history range: the half-close is passed on.
#[test]
fn a_half_closed_history_client_gets_its_answer() {
    let b = base("half");
    let d = daemon(&b);
    let (maddr, _hub) = real_monitor(kiseki_monitor::web::PING_EVERY);
    let srv = start(&d, None, false, Some(upstream(maddr)));
    let addr = srv.tcp_addr().unwrap();
    for _ in 0..5 {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(b"GET /monitor/history?from=1&to=2 HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("HTTP/1.1 200"), "{text}");
        let body = text.split_once("\r\n\r\n").unwrap().1;
        assert!((19..=21).contains(&body.lines().count()), "{body}");
    }
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A quiet feed outlives the proxy's idle timeout: the monitor's pings
/// (and the client's pongs) keep both directions alive, and a record
/// sent afterwards still arrives.
#[test]
fn a_quiet_feed_survives_the_idle_timeout() {
    let b = base("quiet");
    let d = daemon(&b);
    let (maddr, hub) = real_monitor(Duration::from_millis(150));
    let mut u = upstream(maddr);
    u.idle = Duration::from_millis(500);
    let srv = start(&d, None, false, Some(u));
    let addr = srv.tcp_addr().unwrap();
    let req = format!("ws://{addr}/monitor/ws?full_s=1")
        .into_client_request()
        .unwrap();
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut ws, _) = tungstenite::client(req, s).unwrap();
    while !matches!(ws.read().unwrap(), tungstenite::Message::Text(t) if t.contains("backlog_end"))
    {
    }
    // Three idle timeouts of nothing but pings (each answered by the
    // client library on its next read).
    let t0 = Instant::now();
    let mut pings = 0;
    while t0.elapsed() < Duration::from_millis(1500) {
        match ws.read().unwrap() {
            tungstenite::Message::Ping(_) => pings += 1,
            m => panic!("only pings on a quiet feed, got {m:?}"),
        }
    }
    assert!(pings >= 5, "{pings}");
    assert_eq!(srv.proxied(), 1);
    let live = Record::Snap(Snapshot {
        seq: 101,
        t_s: 5.0,
        ..Snapshot::default()
    });
    hub.broadcast(&live.to_line().into());
    let t = loop {
        if let tungstenite::Message::Text(t) = ws.read().unwrap() {
            break t;
        }
    };
    assert!(matches!(Record::from_line(&t).unwrap(), Record::Snap(s) if s.seq == 101));
    let _ = ws.close(None);
    until("place freed", || srv.proxied() == 0);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// The real monitor's web server behind the daemon: the feed (hello,
/// backlog, `backlog_end`, then a live record) and the history range.
#[test]
fn the_real_monitor_through_the_daemon() {
    let b = base("real");
    let d = daemon(&b);
    let mut h = History::default();
    h.push_record(Record::Hello(Hello {
        printer: "t".into(),
        interval_s: 0.05,
        ..Hello::default()
    }));
    for i in 0..100u64 {
        h.push_record(Record::Snap(Snapshot {
            seq: i + 1,
            t_s: i as f64 * 0.05,
            ..Snapshot::default()
        }));
    }
    let hist = Arc::new(Mutex::new(h));
    let hub = Hub::default();
    let maddr = kiseki_monitor::web::serve("127.0.0.1:0", None, hist.clone(), hub.clone()).unwrap();
    let srv = start(&d, None, false, Some(upstream(maddr)));
    let addr = srv.tcp_addr().unwrap();
    let req = format!("ws://{addr}/monitor/ws?full_s=10")
        .into_client_request()
        .unwrap();
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut ws, _) = tungstenite::client(req, s).unwrap();
    let mut kinds = Vec::new();
    loop {
        let tungstenite::Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        if t.contains("\"type\":\"monitor\"") {
            continue;
        }
        match Record::from_line(&t).unwrap() {
            Record::Hello(_) => kinds.push("hello"),
            Record::Snap(_) => kinds.push("snap"),
            Record::Event(_) => kinds.push("event"),
            Record::BacklogEnd => break,
        }
    }
    assert_eq!(kinds[0], "hello");
    assert_eq!(kinds.iter().filter(|k| **k == "snap").count(), 100);
    // A live record after the backlog.
    until("client registered", || hub.clients() == 1);
    let live = Record::Snap(Snapshot {
        seq: 101,
        t_s: 5.0,
        ..Snapshot::default()
    });
    hub.broadcast(&live.to_line().into());
    let tungstenite::Message::Text(t) = ws.read().unwrap() else {
        panic!("not text");
    };
    assert!(matches!(Record::from_line(&t).unwrap(), Record::Snap(s) if s.seq == 101));
    let _ = ws.close(None);
    let (code, head, body) = http(
        addr,
        "GET /monitor/history?from=1&to=2 HTTP/1.1\r\nHost: x\r\n\r\n",
    );
    assert_eq!(code, 200, "{head}");
    assert!(head.contains("application/x-ndjson"), "{head}");
    // 1.0 to 2.0 s at 20 Hz: about 21 snapshots, unthinned.
    let n = body.lines().count();
    assert!((19..=21).contains(&n), "{n}: {body}");
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}
