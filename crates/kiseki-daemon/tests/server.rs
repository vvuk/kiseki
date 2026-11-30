// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The server layer on real sockets: the Unix socket (framing, file mode,
//! typed errors, a client that goes away), the WebSocket with its Origin
//! check, the static placeholder, and the bridge from a server thread
//! (outside the world) into a daemon running in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets against a real clock (and plain socket I/O from the test
// thread): nothing here sleeps.
#![allow(clippy::disallowed_methods)]

use kiseki_api::{ServerMessage, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_daemon::server::{self, Server, ServerOptions};
use kiseki_daemon::{Daemon, DaemonOptions};
use kiseki_httpd::tungstenite::{self, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn sock(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kiseki-daemon-{name}-{}.sock", std::process::id()))
}

/// A daemon on the real clock whose config did not load: the API is up,
/// there is no machine (the server never needs one).
fn config_error_daemon(name: &str) -> (Daemon, Server, PathBuf) {
    let clock = kiseki_time::Clock::real();
    let (source, _) = kiseki_daemon::sim_source(SimOptions::default());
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
            tcp: Some("127.0.0.1:0".into()),
            allow_origins: vec!["http://localhost:5173".into()],
            static_dir: None,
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
        json!({"halted": false, "pending": false})
    );
    assert_eq!(a.read()["id"], 5);

    // A second client; the first goes away mid-conversation (a request
    // written, the answer never read): the daemon and the other go on.
    let mut b = Conn::open(&path);
    assert_eq!(b.read()["type"], "hello");
    let r = b.call(r#"{"id":1,"method":"subscribe","params":{"topics":["state"]}}"#);
    assert_eq!(r["result"]["topics"], json!(["state"]));
    let n = b.read();
    assert_eq!(
        (n["topic"].clone(), n["data"]["summary"].clone()),
        (json!("state"), json!("config-error"))
    );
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
    let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert("Origin", o.parse().unwrap());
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
        let _ = ws.close(None);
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

/// A server thread is outside the virtual world: its request is picked up
/// by the intake's poll, the answer comes back through the outbox. The
/// test thread (a participant) keeps virtual time moving and never blocks
/// on the socket.
#[test]
fn a_socket_client_drives_a_daemon_in_virtual_time() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("printers/ender3-skr-mini.kdl"),
            &LoadOptions {
                board_dirs: vec![root.join("boards")],
            },
        )
        .unwrap(),
    );
    let clock = kiseki_time::World::new(31);
    let (source, sim) = kiseki_daemon::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let daemon = Daemon::spawn(
        &clock,
        DaemonOptions::new("ender3-skr-mini", Ok(cfg), source, std::env::temp_dir()),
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
