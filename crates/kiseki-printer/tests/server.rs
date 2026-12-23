// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The server layer on real sockets: the Unix socket (framing, file mode,
//! typed errors, a client that goes away), the WebSocket with its Origin
//! check, the static placeholder, and the bridge from a server thread
//! (outside the world) into a daemon running in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets against a real clock (and plain socket I/O from the test
// thread). The only sleeps are 5 ms steps of capped waits for a server
// thread to notice a closed connection.
#![allow(clippy::disallowed_methods)]

#[path = "integration/standin.rs"]
mod standin;

use kiseki_api::{ServerMessage, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_httpd::tungstenite::{self, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn sock(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kiseki-printer-{name}-{}.sock", std::process::id()))
}

/// A daemon on the real clock whose config did not load: the API is up,
/// there is no machine (the server never needs one).
fn config_error_daemon(name: &str) -> (Daemon, Server, PathBuf) {
    config_error_daemon_on(name, "127.0.0.1:0")
}

fn config_error_daemon_on(name: &str, tcp: &str) -> (Daemon, Server, PathBuf) {
    config_error_daemon_with(name, tcp, None)
}

/// With the API tokens of `tokens` (a port bound off loopback needs one).
fn config_error_daemon_with(
    name: &str,
    tcp: &str,
    tokens: Option<std::sync::Arc<kiseki_printer::auth::Tokens>>,
) -> (Daemon, Server, PathBuf) {
    let clock = kiseki_time::Clock::real();
    let (source, _) = kiseki_printer::sim_source(SimOptions::default());
    let opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:1:1: error: example".into()]),
        source,
        std::env::temp_dir(),
    );
    let daemon = Daemon::spawn(&clock, opts).unwrap();
    let path = sock(name);
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: Some(path.clone()),
            tcp: Some(tcp.into()),
            allow_origins: vec!["http://localhost:5173".into()],
            static_dir: None,
            tokens,
            require_token: false,
            disable_token: false,
            feed: None,
            firmware: None,
        },
    )
    .unwrap();
    (daemon, srv, path)
}

struct Conn {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Conn {
    fn open(path: &Path) -> Conn {
        let s = UnixStream::connect(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        Conn {
            w: s.try_clone().unwrap(),
            r: BufReader::new(s),
        }
    }
    fn read(&mut self) -> Value {
        let mut l = String::new();
        assert!(self.r.read_line(&mut l).unwrap() > 0, "connection closed");
        serde_json::from_str(&l).unwrap()
    }
    fn send(&mut self, line: &str) {
        self.w.write_all(format!("{line}\n").as_bytes()).unwrap();
    }
    fn call(&mut self, line: &str) -> Value {
        self.send(line);
        self.read()
    }
}

#[test]
fn unix_socket_serves_lines_with_typed_errors() {
    let (daemon, srv, path) = config_error_daemon("unix");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    assert_eq!(srv.unix_path(), Some(path.as_path()));
    // A second daemon does not take a live socket.
    let again = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: Some(path.clone()),
            ..ServerOptions::default()
        },
    );
    assert!(again.unwrap_err().to_string().contains("another daemon"));

    let mut a = Conn::open(&path);
    let hello = a.read();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["api"], 0);
    assert_eq!(hello["printer"], "broken");
    assert!(matches!(
        serde_json::from_value::<ServerMessage>(hello.clone()).unwrap(),
        ServerMessage::Hello(_)
    ));
    let r = a.call(r#"{"id":1,"method":"state.get"}"#);
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["summary"], "config-error");
    assert_eq!(
        r["result"]["config"]["errors"][0],
        "broken.kdl:1:1: error: example"
    );
    // Malformed and unknown: typed errors, the connection stays usable.
    let r = a.call("this is not json");
    assert_eq!(
        (r["id"].clone(), r["error"]["code"].clone()),
        (Value::Null, json!("bad-request"))
    );
    let r = a.call(r#"{"id":2,"method":"nope"}"#);
    assert_eq!(
        (r["id"].clone(), r["error"]["code"].clone()),
        (json!(2), json!("unknown-method"))
    );
    let r = a.call(r#"{"id":3,"method":"gcode.run","params":{"line":"G28"}}"#);
    assert_eq!(r["error"]["code"], "state");
    assert_eq!(r["error"]["summary"], "config-error");
    // Blank lines are skipped; two requests in one write are two answers.
    a.send("\n{\"id\":4,\"method\":\"estop\"}\n{\"id\":5,\"method\":\"files.list\"}");
    assert_eq!(
        a.read()["result"],
        json!({"halted": false, "pending": false, "dropped": 0})
    );
    assert_eq!(a.read()["id"], 5);

    // A second client; the first goes away mid-conversation (a request
    // written, the answer never read): the daemon and the other go on.
    let mut b = Conn::open(&path);
    assert_eq!(b.read()["type"], "hello");
    // The retired `state` topic is refused like an unknown one.
    let r = b.call(r#"{"id":1,"method":"subscribe","params":{"topics":["state"]}}"#);
    assert_eq!(r["error"]["code"], "bad-request");
    let r = b.call(
        r#"{"id":2,"method":"objects.subscribe","params":{"select":{"daemon":["summary"]}}}"#,
    );
    assert_eq!(r["result"]["objects"]["daemon"]["summary"], "config-error");
    a.send(r#"{"id":6,"method":"state.get"}"#);
    drop(a);
    for i in 0..50 {
        let r = b.call(&format!(r#"{{"id":{},"method":"state.get"}}"#, 10 + i));
        assert_eq!(r["result"]["summary"], "config-error");
    }
    // The dropped connection is forgotten (bounded wait on its reader).
    let h = daemon.handle();
    let mut gone = false;
    for i in 0..200_000u32 {
        if h.clients() == 1 {
            gone = true;
            break;
        }
        b.call(&format!(r#"{{"id":{},"method":"state.get"}}"#, 1000 + i));
    }
    assert!(gone, "the dropped connection was not forgotten");
    drop(b);
    drop(srv);
    assert!(!path.exists(), "the socket is removed");
    daemon.shutdown();
}

fn ws_connect(
    addr: std::net::SocketAddr,
    origin: Option<&str>,
) -> Result<tungstenite::WebSocket<TcpStream>, tungstenite::Error> {
    ws_connect_as(addr, origin, None)
}

/// [`ws_connect`] with `Authorization: Bearer TOKEN`.
fn ws_connect_as(
    addr: std::net::SocketAddr,
    origin: Option<&str>,
    bearer: Option<&str>,
) -> Result<tungstenite::WebSocket<TcpStream>, tungstenite::Error> {
    let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("Origin", o.parse().unwrap());
    }
    if let Some(t) = bearer {
        req.headers_mut()
            .insert("Authorization", format!("Bearer {t}").parse().unwrap());
    }
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    tungstenite::client(req, s)
        .map(|(ws, _)| ws)
        .map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => e,
            tungstenite::HandshakeError::Interrupted(_) => panic!("handshake interrupted"),
        })
}

#[test]
fn websocket_checks_the_origin() {
    let (daemon, srv, _path) = config_error_daemon("ws");
    let addr = srv.tcp_addr().unwrap();
    let port = addr.port();
    // A page from anywhere else is refused at the handshake.
    for bad in [
        "http://evil.example".to_string(),
        format!("http://evil.example:{port}"),
        format!("http://127.0.0.1:{}", port.wrapping_add(1)),
        format!("https://127.0.0.1:{port}"),
        "null".to_string(),
    ] {
        match ws_connect(addr, Some(&bad)) {
            Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 403, "{bad}"),
            Ok(_) => panic!("origin {bad} was accepted"),
            Err(e) => panic!("origin {bad}: {e}"),
        }
    }
    assert_eq!(daemon.handle().clients(), 0);
    // The daemon's own page (either spelling), an origin allowed on
    // purpose, and a client that is not a browser (no Origin).
    for ok in [
        Some(format!("http://127.0.0.1:{port}")),
        Some(format!("http://localhost:{port}")),
        Some("http://localhost:5173".to_string()),
        None,
    ] {
        let mut ws = ws_connect(addr, ok.as_deref()).unwrap_or_else(|e| panic!("{ok:?}: {e}"));
        let hello: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello", "{ok:?}");
        ws.send(tungstenite::Message::text(
            r#"{"id":1,"method":"state.get"}"#,
        ))
        .unwrap();
        let r: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(r["result"]["summary"], "config-error");
        ws.send(tungstenite::Message::text("{")).unwrap();
        let r: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(r["error"]["code"], "bad-request");
        ws.close(None).unwrap();
        // The close is answered, not the connection dropped.
        let r = ws.read();
        assert!(matches!(r, Ok(tungstenite::Message::Close(_))), "{r:?}");
    }
    // Anything else on the port is the web app (here: the placeholder).
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut page = String::new();
    s.read_to_string(&mut page).unwrap();
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains("The Kiseki daemon is running"));
    drop(srv);
    daemon.shutdown();
}

/// A daemon bound to every address serves its own page through whichever
/// address the browser used, and with `--allow-origin` given (this rig
/// allows the Vite dev server) still refuses every other origin, even with
/// a valid token (a wildcard bind needs one; without `--allow-origin` it
/// would allow every origin, K-938).
#[test]
fn a_wildcard_bind_accepts_the_origin_of_the_address_reached() {
    let data = std::env::temp_dir().join(format!("kiseki-wild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let file = kiseki_printer::auth::token_file(&data);
    let token = kiseki_printer::auth::add(&file, "t").unwrap();
    let tokens = kiseki_printer::auth::Tokens::open(&file);
    let (daemon, srv, _path) = config_error_daemon_with("wild", "0.0.0.0:0", Some(tokens));
    let tok = Some(token.as_str());
    let port = srv.tcp_addr().unwrap().port();
    assert!(server::is_exposed(&srv.tcp_addr().unwrap()));
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    for bad in [
        format!("http://evil.example:{port}"),
        // The bind address is not where any page was loaded from.
        format!("http://0.0.0.0:{port}"),
        // Another address of some machine: not the one this connection
        // arrived on.
        format!("http://192.0.2.7:{port}"),
        format!("http://printer.local:{port}"),
    ] {
        match ws_connect_as(addr, Some(&bad), tok) {
            Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 403, "{bad}"),
            Ok(_) => panic!("origin {bad} was accepted"),
            Err(e) => panic!("origin {bad}: {e}"),
        }
    }
    for ok in [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        "http://localhost:5173".to_string(),
    ] {
        let mut ws = ws_connect_as(addr, Some(&ok), tok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        let hello: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello", "{ok}");
        let _ = ws.close(None);
    }
    drop(srv);
    daemon.shutdown();
    std::fs::remove_dir_all(&data).unwrap();
}

/// A frame declared longer than the request cap ends the connection when
/// its header arrives: the payload is never waited for, let alone kept.
#[test]
fn an_oversized_websocket_frame_is_refused_at_its_header() {
    let (daemon, srv, _path) = config_error_daemon("big");
    let addr = srv.tcp_addr().unwrap();
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(
        format!(
            "GET /api/ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
        .as_bytes(),
    )
    .unwrap();
    // The handshake answer and the hello frame.
    let mut seen = Vec::new();
    let mut chunk = [0u8; 4096];
    while !String::from_utf8_lossy(&seen).contains("\"type\":\"hello\"") {
        let n = s.read(&mut chunk).unwrap();
        assert!(n > 0, "closed before the hello");
        seen.extend_from_slice(&chunk[..n]);
    }
    assert!(seen.starts_with(b"HTTP/1.1 101"));
    assert_eq!(daemon.handle().clients(), 1);
    // A masked text frame of 8 MiB: the header and 16 bytes of it, no more.
    let mut frame = vec![0x81, 0x80 | 127];
    frame.extend_from_slice(&(8u64 << 20).to_be_bytes());
    frame.extend_from_slice(&[1, 2, 3, 4]);
    frame.extend_from_slice(&[b'x'; 16]);
    s.write_all(&frame).unwrap();
    // The daemon ends the connection without the other 8 MiB.
    let mut rest = Vec::new();
    let end = s.read_to_end(&mut rest);
    assert!(end.is_ok(), "the connection was not closed: {end:?}");
    for _ in 0..2000 {
        if daemon.handle().clients() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(daemon.handle().clients(), 0);
    // A frame at the cap is still a request (answered: not JSON).
    let mut ws = ws_connect(addr, None).unwrap();
    let _hello = ws.read().unwrap();
    ws.send(tungstenite::Message::text("x".repeat(server::MAX_REQUEST)))
        .unwrap();
    let r: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(r["error"]["code"], "bad-request");
    drop(srv);
    daemon.shutdown();
}

/// Connections are bounded over both listeners; one more gets a typed
/// refusal and no thread; a place freed is a place again.
#[test]
fn connections_beyond_the_bound_are_refused() {
    let (daemon, srv, path) = config_error_daemon("cap");
    let addr = srv.tcp_addr().unwrap();
    let mut held: Vec<Conn> = (0..server::MAX_CONNECTIONS)
        .map(|_| {
            let mut c = Conn::open(&path);
            assert_eq!(c.read()["type"], "hello");
            c
        })
        .collect();
    assert_eq!(srv.connections(), server::MAX_CONNECTIONS);
    // Unix: the hello, then (nothing sent within OVERFLOW_READ) an error
    // line, then the end.
    let mut over = Conn::open(&path);
    assert_eq!(over.read()["type"], "hello");
    let r = over.read();
    assert_eq!(
        (r["id"].clone(), r["error"]["code"].clone()),
        (Value::Null, json!("busy"))
    );
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("too many connections")
    );
    let mut l = String::new();
    assert_eq!(over.r.read_line(&mut l).unwrap(), 0, "{l}");
    // Any other request beyond the bound: `busy` to its id, then the end.
    let mut over = Conn::open(&path);
    assert_eq!(over.read()["type"], "hello");
    let r = over.call(r#"{"id":7,"method":"state.get"}"#);
    assert_eq!(
        (r["id"].clone(), r["error"]["code"].clone()),
        (json!(7), json!("busy"))
    );
    let mut l = String::new();
    assert_eq!(over.r.read_line(&mut l).unwrap(), 0, "{l}");
    // An estop beyond the bound is honoured (PROPOSED): a fresh client can
    // always stop the printer, whatever holds the places.
    let mut over = Conn::open(&path);
    assert_eq!(over.read()["type"], "hello");
    let r = over.call(r#"{"id":9,"method":"estop"}"#);
    assert_eq!(r["id"], json!(9));
    assert!(r["error"].is_null(), "{r}");
    // (No machine in this daemon: a config error. Answered as any stop.)
    assert_eq!(r["result"]["halted"], json!(false), "{r}");
    let mut l = String::new();
    assert_eq!(over.r.read_line(&mut l).unwrap(), 0, "{l}");
    // `M112` is one too.
    let mut over = Conn::open(&path);
    assert_eq!(over.read()["type"], "hello");
    let r = over.call(r#"{"id":10,"method":"gcode.run","params":{"line":"M112"}}"#);
    assert_eq!(r["id"], json!(10));
    assert!(r["error"].is_null(), "{r}");
    // TCP: 503, for a page and for the WebSocket alike.
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut page = String::new();
    let _ = s.read_to_string(&mut page);
    assert!(page.starts_with("HTTP/1.1 503"), "{page}");
    match ws_connect(addr, None) {
        Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 503),
        Ok(_) => panic!("accepted beyond the bound"),
        Err(e) => panic!("{e}"),
    }
    // The ones inside the bound still work, an estop included.
    let r = held[0].call(r#"{"id":1,"method":"estop"}"#);
    assert_eq!(r["result"]["halted"], false);
    assert_eq!(daemon.handle().clients(), server::MAX_CONNECTIONS);
    // One leaves: its place is free (bounded wait on its threads).
    held.pop();
    for _ in 0..2000 {
        if srv.connections() < server::MAX_CONNECTIONS {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(srv.connections(), server::MAX_CONNECTIONS - 1);
    let mut again = Conn::open(&path);
    assert_eq!(again.read()["type"], "hello");
    drop(again);
    drop(held);
    drop(srv);
    daemon.shutdown();
}

/// `echo request | nc -U socket`: the client ends its sending side and
/// still reads its answers.
#[test]
fn a_half_closed_unix_client_gets_its_answers() {
    let (daemon, srv, path) = config_error_daemon("half");
    let mut c = Conn::open(&path);
    c.send(r#"{"id":1,"method":"state.get"}"#);
    c.send(r#"{"id":2,"method":"files.list"}"#);
    c.send("not json");
    c.w.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(c.read()["type"], "hello");
    let r = c.read();
    assert_eq!(
        (r["id"].clone(), r["result"]["summary"].clone()),
        (json!(1), json!("config-error"))
    );
    // `files.list` is answered by the files thread: in either order with
    // the refusal.
    let (x, y) = (c.read(), c.read());
    let (list, bad) = if x["id"] == 2 { (x, y) } else { (y, x) };
    assert_eq!(list["id"], 2);
    assert!(list.get("result").is_some(), "{list}");
    assert_eq!(bad["error"]["code"], "bad-request");
    // Then the daemon closes its side.
    let mut l = String::new();
    assert_eq!(c.r.read_line(&mut l).unwrap(), 0, "{l}");
    for _ in 0..2000 {
        if daemon.handle().clients() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(daemon.handle().clients(), 0);
    // A client that says nothing and half-closes just ends.
    let mut c = Conn::open(&path);
    c.w.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(c.read()["type"], "hello");
    let mut l = String::new();
    assert_eq!(c.r.read_line(&mut l).unwrap(), 0, "{l}");
    drop(srv);
    daemon.shutdown();
}

/// A server thread is outside the virtual world: its request is picked up
/// by the intake's poll, the answer comes back through the outbox. The
/// test thread (a participant) keeps virtual time moving and never blocks
/// on the socket.
#[test]
fn a_socket_client_drives_a_daemon_in_virtual_time() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    let clock = kiseki_time::World::new(31);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let daemon = Daemon::spawn(
        &clock,
        DaemonOptions::new(
            "ender3-skr-mini-test-fixture",
            Ok(cfg),
            source,
            std::env::temp_dir(),
        ),
    )
    .unwrap();
    let local = daemon.handle().client();
    local
        .wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .expect("idle");
    let path = sock("virtual");
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: Some(path.clone()),
            ..ServerOptions::default()
        },
    )
    .unwrap();
    let mut s = UnixStream::connect(&path).unwrap();
    s.set_nonblocking(true).unwrap();
    let mut buf = Vec::new();
    // One line from the socket, with virtual time running meanwhile.
    let mut line = |s: &mut UnixStream, what: &str| -> Value {
        for _ in 0..5_000_000u32 {
            if let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = buf.drain(..=i).collect();
                return serde_json::from_slice(&l).unwrap();
            }
            let mut chunk = [0u8; 4096];
            match s.read(&mut chunk) {
                Ok(0) => panic!("{what}: connection closed"),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    clock.sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{what}: {e}"),
            }
        }
        panic!("{what}: no line from the daemon");
    };
    assert_eq!(line(&mut s, "hello")["type"], "hello");
    s.write_all(b"{\"id\":1,\"method\":\"gcode.run\",\"params\":{\"line\":\"M17\"}}\n")
        .unwrap();
    let r = line(&mut s, "M17");
    assert_eq!(r["id"], 1, "{r}");
    assert!(
        r["result"]["machine"]
            .as_str()
            .unwrap()
            .starts_with("ready"),
        "{r}"
    );
    s.write_all(b"{\"id\":2,\"method\":\"estop\"}\n").unwrap();
    assert_eq!(line(&mut s, "estop")["result"]["halted"], true);
    // The in-process client sees what the socket client did.
    assert_eq!(local.state().unwrap().summary, Summary::Faulted);
    drop(s);
    drop(srv);
    drop(local);
    daemon.shutdown();
    assert!(sim.lock().unwrap().is_none());
}

/// Review delta 2, finding 1: a client beyond the bound that trickles
/// bytes (each within the old per-read timeout) must not hold the accept
/// thread: the over-bound request has a total deadline from its accept.
#[test]
fn a_trickling_client_beyond_the_bound_does_not_stall_accepts() {
    let (daemon, srv, path) = config_error_daemon("trickle");
    let mut held: Vec<Conn> = (0..server::MAX_CONNECTIONS)
        .map(|_| {
            let mut c = Conn::open(&path);
            assert_eq!(c.read()["type"], "hello");
            c
        })
        .collect();
    let p2 = path.clone();
    let tr = std::thread::spawn(move || {
        let mut s = UnixStream::connect(&p2).unwrap();
        for _ in 0..20 {
            if s.write_all(b" ").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    });
    std::thread::sleep(Duration::from_millis(200));
    // Free a place: a new in-bound client is served without waiting for
    // the trickler (at most the rest of its 250 ms deadline).
    drop(held.pop());
    std::thread::sleep(Duration::from_millis(100));
    let t = std::time::Instant::now();
    let mut c = Conn::open(&path);
    assert_eq!(c.read()["type"], "hello");
    let e = t.elapsed();
    tr.join().unwrap();
    // 250 ms deadline plus slack for a loaded machine; the old code took
    // the whole trickle (2.7 s here).
    assert!(
        e < Duration::from_millis(1000),
        "accept thread stalled {e:?}"
    );
    drop(held);
    drop(srv);
    drop(daemon);
}

/// An over-bound request longer than the small cap is refused `busy` at
/// once, without reading on to the 1 MiB request limit.
#[test]
fn an_oversized_request_beyond_the_bound_is_refused() {
    let (daemon, srv, path) = config_error_daemon("ovbig");
    let held: Vec<Conn> = (0..server::MAX_CONNECTIONS)
        .map(|_| {
            let mut c = Conn::open(&path);
            assert_eq!(c.read()["type"], "hello");
            c
        })
        .collect();
    let mut s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = s.write_all(&vec![b' '; server::OVERFLOW_MAX_REQUEST + 100]);
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    assert!(text.contains("too many connections"), "{text}");
    drop(held);
    drop(srv);
    drop(daemon);
}

/// `machine.force_move` on a real socket during an eddy calibration
/// session: two requests in one write are both queued and both run, in
/// order (force-move has no stale rule: user decision 2026-12-02; every
/// click is one move). The WebSocket transport is the same intake.
#[test]
fn force_moves_on_the_socket_all_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let clock = kiseki_time::World::new(32);
    let (source, sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        start: Some([30.0, 25.0, 12.0]),
        ..SimOptions::default()
    });
    let daemon = Daemon::spawn(
        &clock,
        DaemonOptions::new(
            "ender3-skr-mini-test-fixture",
            Ok(cfg),
            source,
            std::env::temp_dir(),
        ),
    )
    .unwrap();
    let local = daemon.handle().client();
    local
        .wait_state(Duration::from_secs(30), |d| d.summary == Summary::Idle)
        .expect("idle");
    local.call(kiseki_api::Call::MachineEnable).unwrap();
    local
        .call_within(
            kiseki_api::Call::MachineHome(kiseki_api::HomeParams {
                axes: vec!["x".into(), "y".into()],
            }),
            Duration::from_secs(120),
        )
        .unwrap();
    local.call(kiseki_api::Call::EddyStart).unwrap();
    let z0 = sim.lock().unwrap().as_ref().unwrap().toolhead()[2];
    let path = sock("eddy-dup");
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: Some(path.clone()),
            ..ServerOptions::default()
        },
    )
    .unwrap();
    let mut s = UnixStream::connect(&path).unwrap();
    s.set_nonblocking(true).unwrap();
    let mut buf = Vec::new();
    let mut line = |s: &mut UnixStream, what: &str| -> Value {
        for _ in 0..5_000_000u32 {
            if let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let l: Vec<u8> = buf.drain(..=i).collect();
                return serde_json::from_slice(&l).unwrap();
            }
            let mut chunk = [0u8; 4096];
            match s.read(&mut chunk) {
                Ok(0) => panic!("{what}: connection closed"),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    clock.sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{what}: {e}"),
            }
        }
        panic!("{what}: no line from the daemon");
    };
    assert_eq!(line(&mut s, "hello")["type"], "hello");
    let fm = |id: u32| {
        json!({"id": id, "method": "machine.force_move", "params": {"z": 0.5}}).to_string()
    };
    s.write_all(format!("{}\n{}\n", fm(1), fm(2)).as_bytes())
        .unwrap();
    let (a, b) = (line(&mut s, "move 1"), line(&mut s, "move 2"));
    assert!(
        a.get("result").is_some() && b.get("result").is_some(),
        "{a}\n{b}"
    );
    let z = sim.lock().unwrap().as_ref().unwrap().toolhead()[2];
    assert!((z - z0 - 1.0).abs() < 0.01, "moved twice: {z0} -> {z}");
    drop(s);
    drop(srv);
    local.call(kiseki_api::Call::EddyAbort).unwrap();
    drop(local);
    daemon.shutdown();
}

/// A daemon on a real clock with the plugin `reader`, idle; its directory.
fn with_a_plugin(tag: &str) -> (Daemon, kiseki_printer::LocalClient, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiseki-printer-ext-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("reader")).unwrap();
    std::fs::write(
        dir.join("reader/plugin.kdl"),
        "plugin \"reader\" version=\"1\" api=0 license=\"MPL-2.0\"\nextension exec=\"x\"\nneeds \"motion\"\ncommand \"PEEK\"\ncommand \"HANG\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\nplugin \"reader\" path=\"reader\"\n",
    )
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = PrinterConfig::load(
        dir.join("top.kdl"),
        &LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: vec![root.join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    let cfg = kiseki_machine::sim::with_model_calibration(cfg);
    let clock = kiseki_time::Clock::real();
    let (source, _) = kiseki_printer::sim_source(SimOptions::default());
    let daemon = Daemon::spawn(&clock, DaemonOptions::new("ext", Ok(cfg), source, &dir)).unwrap();
    let c = daemon.handle().client();
    c.wait_state(Duration::from_secs(20), |d| d.summary == Summary::Idle)
        .expect("idle");
    (daemon, c, dir)
}

/// An extension host on a real clock: requests both ways, a sleep, and a
/// host that stops yielding is hung.
#[test]
fn an_extension_host_on_a_real_clock() {
    let (daemon, c, dir) = with_a_plugin("real");
    let limits = kiseki_printer::HostLimits {
        in_session: Duration::from_millis(500),
        idle: Duration::from_secs(60),
    };
    let host = standin::start(
        &daemon.handle(),
        "reader",
        limits,
        Box::new(|h, p| {
            if p.command == "HANG" {
                return h.hang();
            }
            assert!(!h.hello.as_ref().unwrap().lockstep);
            let t = h.now_exact();
            // Longer than the limit: a host that sleeps has yielded.
            h.sleep(0.8);
            assert!(h.now >= t + 0.8);
            h.gcode("M104 S40").unwrap();
            Ok(vec!["woke".into()])
        }),
    );
    let run = |l: &str| {
        c.call_within(
            kiseki_api::Call::GcodeRun(kiseki_api::GcodeRunParams { line: l.into() }),
            Duration::from_secs(20),
        )
    };
    // The hello is not waited for: ask until the host has said it.
    let mut r = run("PEEK");
    for _ in 0..400 {
        if !matches!(&r, Err(e) if e.message.contains("not running")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        r = run("PEEK");
    }
    assert_eq!(r.unwrap()["output"][0], "woke");
    let e = run("HANG").unwrap_err();
    assert!(e.message.contains("did not yield within 0.5 s"), "{e:?}");
    assert_eq!(c.state().unwrap().summary, Summary::Idle);
    assert!(run("PEEK").unwrap_err().message.contains("not running"));
    daemon.shutdown();
    host.check();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A host connection as a process with a small pipe: after `room` messages
/// a send blocks until the connection is closed.
struct Pipe {
    from_host: Mutex<std::collections::VecDeque<String>>,
    /// Messages sent, and whether it is closed.
    state: Mutex<(usize, bool)>,
    changed: std::sync::Condvar,
    room: usize,
    /// Answers every message with a yield that is one behind.
    yields: bool,
}

impl Pipe {
    fn new(room: usize, yields: bool) -> Arc<Pipe> {
        let hello = r#"{"id":0,"method":"ext.hello","params":{"plugin":"reader"}}"#;
        Arc::new(Pipe {
            from_host: Mutex::new([hello.to_string()].into()),
            state: Mutex::new((0, false)),
            changed: std::sync::Condvar::new(),
            room,
            yields,
        })
    }
    fn sent(&self) -> usize {
        self.state.lock().unwrap().0
    }
    fn closed(&self) -> bool {
        self.state.lock().unwrap().1
    }
}

impl kiseki_printer::HostIo for Pipe {
    fn send(&self, _: &kiseki_printer::HostMessage) -> std::io::Result<()> {
        let mut g = self.state.lock().unwrap();
        while g.0 >= self.room && !g.1 {
            g = self.changed.wait(g).unwrap();
        }
        if g.1 {
            return Err(std::io::Error::other("closed"));
        }
        g.0 += 1;
        if self.yields {
            let seen = g.0 - 1;
            let y = json!({"method": "ext.yield", "params": {"seen": seen}});
            self.from_host.lock().unwrap().push_back(y.to_string());
        }
        Ok(())
    }
    fn recv(&self, wait: Duration) -> std::io::Result<Option<kiseki_printer::HostMessage>> {
        if self.closed() {
            return Err(std::io::Error::other("closed"));
        }
        if let Some(t) = self.from_host.lock().unwrap().pop_front() {
            return Ok(Some(kiseki_printer::HostMessage::Text(t)));
        }
        std::thread::sleep(wait.min(Duration::from_millis(5)));
        Ok(None)
    }
    fn close(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

/// A hung host that does not read either: the send to it blocks, and it is
/// found out all the same; another host may take its place.
#[test]
fn a_hung_host_with_a_full_pipe_is_found_out() {
    let (daemon, c, dir) = with_a_plugin("pipe");
    // Room for the answer to its hello, not for the command.
    let io = Pipe::new(1, false);
    let limits = kiseki_printer::HostLimits {
        in_session: Duration::from_millis(1000),
        idle: Duration::from_millis(1000),
    };
    daemon.handle().attach_host(io.clone(), limits).unwrap();
    for _ in 0..400 {
        if io.sent() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let peek = kiseki_api::Call::GcodeRun(kiseki_api::GcodeRunParams {
        line: "PEEK".into(),
    });
    let e = c.call_within(peek, Duration::from_secs(10)).unwrap_err();
    assert!(e.message.contains("did not yield within 1 s"), "{e:?}");
    assert!(io.closed());
    let next = Pipe::new(usize::MAX, true);
    daemon.handle().attach_host(next.clone(), limits).unwrap();
    for _ in 0..400 {
        if next.sent() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(next.sent() == 1 && !next.closed(), "its hello was refused");
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A live host whose every yield crosses the next message is not hung.
#[test]
fn a_host_whose_yields_cross_messages_is_not_hung() {
    let (daemon, c, dir) = with_a_plugin("cross");
    let io = Pipe::new(usize::MAX, true);
    io.from_host.lock().unwrap().push_back(
        json!({"id": 1, "method": "subscribe", "params": {"topics": ["event"]}}).to_string(),
    );
    let limits = kiseki_printer::HostLimits {
        in_session: Duration::from_millis(800),
        idle: Duration::from_millis(800),
    };
    daemon.handle().attach_host(io.clone(), limits).unwrap();
    // An event every 100 ms, over three times the limit.
    for i in 0..24 {
        let set = kiseki_api::Call::HeaterSetTarget(kiseki_api::HeaterSetTargetParams {
            heater: "bed".into(),
            target: 30.0 + f64::from(i),
        });
        c.call_within(set, Duration::from_secs(5)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!io.closed(), "after {i} events, {} messages", io.sent());
    }
    assert!(io.sent() >= 24, "{}", io.sent());
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
