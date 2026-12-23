// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! API tokens on the TCP port: refusal to start, `401` on every `/api/` path without a
//! token (WebSocket before the upgrade, upload before the body), the web
//! app's files open, the login exchange and its cookie, Bearer, the Origin
//! rule kept, the Unix socket untouched, a removed token's connection
//! closed, the log, and the `token` verbs of the binary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets against a real clock (the server is real time by design),
// plus one daemon in virtual time; the only sleeps are steps of capped
// waits.
#![allow(clippy::disallowed_methods)]

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_httpd::tungstenite::{self, client::IntoClientRequest};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::auth::{self, Tokens};
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A fresh directory for one test.
fn base(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-token-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("files")).unwrap();
    d
}

/// A daemon whose config did not load (the server needs no machine) on
/// the real clock, print files in `<base>/files`.
fn daemon(base: &Path) -> Daemon {
    let (source, _) = kiseki_printer::sim_source(SimOptions::default());
    let opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:1:1: error: example".into()]),
        source,
        base.join("files"),
    );
    Daemon::spawn(&kiseki_time::Clock::real(), opts).unwrap()
}

fn start(
    d: &Daemon,
    base: &Path,
    tcp: &str,
    tokens: Option<Arc<Tokens>>,
    require: bool,
) -> std::io::Result<Server> {
    start_allowing(d, base, tcp, tokens, require, &[])
}

/// [`start`] with `--allow-origin` values.
fn start_allowing(
    d: &Daemon,
    base: &Path,
    tcp: &str,
    tokens: Option<Arc<Tokens>>,
    require: bool,
    allow: &[&str],
) -> std::io::Result<Server> {
    server::start(
        &d.handle(),
        ServerOptions {
            unix: Some(base.join("api.sock")),
            tcp: Some(tcp.into()),
            allow_origins: allow.iter().map(|o| o.to_string()).collect(),
            static_dir: None,
            tokens,
            require_token: require,
            disable_token: false,
            feed: None,
            firmware: None,
        },
    )
}

/// A raw HTTP request; status, head and body of the answer.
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

fn ws(
    addr: SocketAddr,
    headers: &[(&str, String)],
) -> Result<tungstenite::WebSocket<TcpStream>, tungstenite::Error> {
    let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    for (k, v) in headers {
        let name = tungstenite::http::HeaderName::from_bytes(k.as_bytes()).unwrap();
        req.headers_mut().insert(name, v.parse().unwrap());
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

fn ws_status(r: Result<tungstenite::WebSocket<TcpStream>, tungstenite::Error>) -> u16 {
    match r {
        Err(tungstenite::Error::Http(r)) => r.status().as_u16(),
        Ok(_) => 101,
        Err(e) => panic!("{e}"),
    }
}

fn bearer(t: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {t}"))
}

/// Every line of the daemon's kept event log, over the Unix socket (which
/// needs no token).
fn events(sock: &Path) -> Vec<String> {
    let s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut w = s.try_clone().unwrap();
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).unwrap(); // hello
    w.write_all(b"{\"id\":1,\"method\":\"subscribe\",\"params\":{\"topics\":[\"event\"]}}\n")
        .unwrap();
    let mut out = Vec::new();
    loop {
        line.clear();
        assert!(r.read_line(&mut line).unwrap() > 0);
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["id"] == 1 {
            break;
        }
        if v["topic"] == "event" {
            out.push(v["data"]["message"].as_str().unwrap_or("").to_string());
        }
    }
    // The kept log follows the answer; a short read drains it.
    r.get_ref()
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(n) if n > 0 => {
                let v: Value = serde_json::from_str(&line).unwrap();
                if v["topic"] == "event" {
                    out.push(v["data"]["message"].as_str().unwrap_or("").to_string());
                }
            }
            _ => break,
        }
    }
    out
}

#[test]
fn a_port_that_needs_a_token_refuses_to_start_without_one() {
    let b = base("refuse");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    // Off loopback: no token store, an empty or missing file.
    for tokens in [None, Some(Tokens::open(&file))] {
        let e = start(&d, &b, "0.0.0.0:0", tokens, false).unwrap_err();
        assert!(
            e.to_string().contains("token add --config CONFIG NAME"),
            "{e}"
        );
    }
    // On loopback only with --require-token.
    let e = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), true).unwrap_err();
    assert!(
        e.to_string().contains("token add --config CONFIG NAME"),
        "{e}"
    );
    let srv = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), false).unwrap();
    assert!(!srv.token_required());
    drop(srv);
    // A file group or others can read: refused, as at every later read.
    let t = auth::add(&file, "phone").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let e = start(&d, &b, "0.0.0.0:0", Some(Tokens::open(&file)), false).unwrap_err();
    assert!(e.to_string().contains("mode 0644"), "{e}");
    assert!(!e.to_string().contains(&t), "never the token: {e}");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let srv = start(&d, &b, "0.0.0.0:0", Some(Tokens::open(&file)), false).unwrap();
    assert!(srv.token_required());
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// Without a token every `/api/` path is a fixed `401`: the WebSocket
/// before its upgrade, an upload before its body (none written); the web
/// app's files and the Unix socket are open.
#[test]
fn without_a_token_only_the_web_app_and_the_auth_paths_answer() {
    let b = base("closed");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let token = auth::add(&file, "phone").unwrap();
    let srv = start(&d, &b, "0.0.0.0:0", Some(Tokens::open(&file)), false).unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{}", srv.tcp_addr().unwrap().port())
        .parse()
        .unwrap();
    let want_401 = |(code, head, body): (u16, String, String), what: &str| {
        assert_eq!(code, 401, "{what}: {head}");
        let e: kiseki_api::ApiError = serde_json::from_str(&body).unwrap();
        assert_eq!(e.code, kiseki_api::ErrorCode::Unauthorized, "{what}");
        assert!(head.contains("WWW-Authenticate: Bearer"), "{what}: {head}");
    };
    // The WebSocket: no token, a wrong one, a wrong cookie, a Basic header.
    for h in [
        vec![],
        vec![bearer("0000")],
        vec![bearer(&token[..32])],
        vec![("Cookie", format!("kiseki_token_{}=nope", addr.port()))],
        vec![("Authorization", format!("Basic {token}"))],
    ] {
        assert_eq!(ws_status(ws(addr, &h)), 401, "{h:?}");
    }
    assert_eq!(d.handle().clients(), 0, "no connection reached the core");
    // An upload of 100 MB announced: answered at once, the body never read.
    let t0 = Instant::now();
    want_401(
        http(
            addr,
            "PUT /api/files/a.gcode HTTP/1.1\r\nHost: x\r\nContent-Length: 100000000\r\n\r\nG28\n",
        ),
        "upload",
    );
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    assert_eq!(std::fs::read_dir(b.join("files")).unwrap().count(), 0);
    want_401(
        http(addr, "GET /api/anything HTTP/1.1\r\nHost: x\r\n\r\n"),
        "other api",
    );
    // The web app (here the placeholder) and the auth status are open.
    let (code, _, body) = http(addr, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(code, 200);
    assert!(body.contains("The Kiseki daemon is running"));
    let (code, _, body) = http(addr, "GET /api/auth HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(code, 200);
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert_eq!(
        st,
        kiseki_api::AuthStatus {
            required: true,
            ok: false,
            name: None
        }
    );
    // With the token: Bearer on the WebSocket and the upload.
    let mut c = ws(addr, &[bearer(&token)]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    c.send(tungstenite::Message::text(r#"{"id":1,"method":"estop"}"#))
        .unwrap();
    let r: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(r["id"], 1, "{r}");
    let _ = c.close(None);
    let (code, _, body) = http(
        addr,
        &format!(
            "PUT /api/files/a.gcode HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: 4\r\n\r\nG28\n"
        ),
    );
    assert_eq!(code, 201, "{body}");
    // A port with a token allows every origin (K-938): the token is what
    // protects it; without one a foreign page still gets nothing.
    assert_eq!(
        ws_status(ws(
            addr,
            &[
                bearer(&token),
                ("Origin", "http://printer.local:8780".into())
            ]
        )),
        101
    );
    assert_eq!(
        ws_status(ws(addr, &[("Origin", "http://evil.example".into())])),
        401
    );
    // The Unix socket needs nothing.
    let ev = events(&b.join("api.sock"));
    // Refusals were logged once (at most one note a minute), never with
    // the value; the token appears in no event.
    let refused: Vec<_> = ev.iter().filter(|m| m.contains("api: refused")).collect();
    assert_eq!(refused.len(), 1, "{ev:#?}");
    assert!(ev.iter().all(|m| !m.contains(&token[..16])), "{ev:#?}");
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A browser logs in once: the cookie (`HttpOnly`, `SameSite=Strict`, no
/// `Secure`; a cross-site page cannot ride it now that a port with a token
/// allows every origin, K-938) opens the WebSocket; logout clears it. The
/// login itself is open to every origin, as the port is.
#[test]
fn login_sets_a_cookie_that_opens_the_socket() {
    let b = base("login");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let token = auth::add(&file, "laptop").unwrap();
    let srv = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), true).unwrap();
    let addr = srv.tcp_addr().unwrap();
    let own = format!("http://127.0.0.1:{}", addr.port());
    let login = |body: &str, origin: &str| {
        http(
            addr,
            &format!(
                "POST /api/login HTTP/1.1\r\nHost: x\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let (code, head, _) = login(r#"{"token":"wrong"}"#, &own);
    assert_eq!(code, 401, "{head}");
    assert!(!head.contains("Set-Cookie"));
    let (code, _, _) = login("not json", &own);
    assert_eq!(code, 400);
    let good = format!(r#"{{"token":"{token}"}}"#);
    // A page the daemon is reached by under a host name logs in.
    let (code, _, _) = login(&good, "http://printer.local:8780");
    assert_eq!(code, 204, "every origin may log in on a port with a token");
    // A body announced larger than a login: refused before it is read.
    let (code, _, _) = http(
        addr,
        "POST /api/login HTTP/1.1\r\nHost: x\r\nContent-Length: 1000000\r\n\r\n",
    );
    assert_eq!(code, 413);
    let (code, head, _) = login(&good, &own);
    assert_eq!(code, 204, "{head}");
    let cookie = head
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .unwrap();
    // The cookie's name carries the port, so two daemons on one host do
    // not overwrite each other's cookie.
    let name = format!("kiseki_token_{}", addr.port());
    assert_eq!(
        cookie,
        format!("{name}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000")
    );
    assert!(!cookie.contains("Secure"));
    let jar = ("Cookie", format!("theme=dark; {name}={token}"));
    let (_, _, body) = http(
        addr,
        &format!(
            "GET /api/auth HTTP/1.1\r\nHost: x\r\nCookie: {}\r\n\r\n",
            jar.1
        ),
    );
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert_eq!((st.required, st.ok), (true, true));
    assert_eq!(st.name.as_deref(), Some("laptop"));
    let mut c = ws(addr, &[jar.clone(), ("Origin", own.clone())]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let _ = c.close(None);
    let (code, head, _) = http(
        addr,
        &format!(
            "POST /api/logout HTTP/1.1\r\nHost: x\r\nOrigin: {own}\r\nContent-Length: 0\r\n\r\n"
        ),
    );
    assert_eq!(code, 204);
    assert!(
        head.contains(&format!(
            "Set-Cookie: {name}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"
        )),
        "{head}"
    );
    let ev = events(&b.join("api.sock"));
    assert!(
        ev.iter()
            .any(|m| m == "token laptop logged in from 127.0.0.1"),
        "{ev:#?}"
    );
    assert!(ev.iter().all(|m| !m.contains(&token[..16])), "{ev:#?}");
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// K-938: `--allow-origin` on a port with a token restricts the origins
/// to those and the daemon's own addresses, the login included; a valid
/// token does not lift that rule.
#[test]
fn allow_origin_restricts_a_port_with_a_token() {
    let b = base("restrict");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let token = auth::add(&file, "desk").unwrap();
    let srv = start_allowing(
        &d,
        &b,
        "0.0.0.0:0",
        Some(Tokens::open(&file)),
        false,
        &["http://printer.local:8780"],
    )
    .unwrap();
    assert!(srv.token_required());
    let addr: SocketAddr = format!("127.0.0.1:{}", srv.tcp_addr().unwrap().port())
        .parse()
        .unwrap();
    let own = format!("http://127.0.0.1:{}", addr.port());
    for (o, want) in [
        ("http://printer.local:8780", 101),
        (own.as_str(), 101),
        ("http://evil.example", 403),
    ] {
        let st = ws_status(ws(addr, &[bearer(&token), ("Origin", o.into())]));
        assert_eq!(st, want, "{o}");
    }
    let good = format!(r#"{{"token":"{token}"}}"#);
    let (code, _, _) = http(
        addr,
        &format!(
            "POST /api/login HTTP/1.1\r\nHost: x\r\nOrigin: http://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{good}",
            good.len()
        ),
    );
    assert_eq!(code, 403, "the Origin rule applies to the login");
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// `--disable-web-auth`: a wildcard port starts with no token store
/// and needs nothing, even with `require_token` set; any origin is let in
/// (a host name, a forwarded port).
#[test]
fn disabled_token_check_opens_an_exposed_port() {
    let b = base("disabled");
    let d = daemon(&b);
    let srv = server::start(
        &d.handle(),
        ServerOptions {
            unix: Some(b.join("api.sock")),
            tcp: Some("0.0.0.0:0".into()),
            tokens: None,
            require_token: true,
            disable_token: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!srv.token_required());
    let addr: SocketAddr = format!("127.0.0.1:{}", srv.tcp_addr().unwrap().port())
        .parse()
        .unwrap();
    let mut c = ws(addr, &[]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let _ = c.close(None);
    let (_, _, body) = http(addr, "GET /api/auth HTTP/1.1\r\nHost: x\r\n\r\n");
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert_eq!((st.required, st.ok, st.name), (false, true, None));
    for o in ["http://printer.local:8780", "http://192.168.1.5:18780"] {
        assert_eq!(ws_status(ws(addr, &[("Origin", o.into())])), 101, "{o}");
    }
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A loopback port without `--require-token` needs nothing.
#[test]
fn loopback_needs_no_token_unless_asked() {
    let b = base("loop");
    let d = daemon(&b);
    let srv = start(
        &d,
        &b,
        "127.0.0.1:0",
        Some(Tokens::open(&auth::token_file(&b))),
        false,
    )
    .unwrap();
    let addr = srv.tcp_addr().unwrap();
    let mut c = ws(addr, &[]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let _ = c.close(None);
    let (_, _, body) = http(addr, "GET /api/auth HTTP/1.1\r\nHost: x\r\n\r\n");
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert_eq!((st.required, st.ok, st.name), (false, true, None));
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// Removing a token closes the connections opened with it; other tokens'
/// connections stay; a token added is usable at once after a reload
/// request (SIGHUP). The watcher is woken by the reload, so the test does
/// not depend on the real-clock poll: its only real-time wait is capped.
#[test]
fn removing_a_token_closes_its_live_connections() {
    let b = base("revoke");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let a = auth::add(&file, "a").unwrap();
    let k = auth::add(&file, "keep").unwrap();
    let tokens = Tokens::open(&file);
    let srv = start(&d, &b, "127.0.0.1:0", Some(tokens.clone()), true).unwrap();
    let addr = srv.tcp_addr().unwrap();
    let open = |t: &str| {
        let mut c = ws(addr, &[bearer(t)]).unwrap();
        let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello");
        c
    };
    let mut ca = open(&a);
    let mut ck = open(&k);
    auth::remove(&file, "a").unwrap();
    // What SIGHUP does: no waiting for the next one-second look.
    tokens.request_reload();
    let t0 = Instant::now();
    // Read until the server closes it (subscribe to nothing: only the
    // close arrives).
    loop {
        match ca.read() {
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "not closed");
    }
    // The other token's connection is still served.
    ck.send(tungstenite::Message::text(
        r#"{"id":5,"method":"files.list"}"#,
    ))
    .unwrap();
    let r: Value = serde_json::from_str(ck.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(r["id"], 5, "{r}");
    // The removed token opens nothing now.
    assert_eq!(ws_status(ws(addr, &[bearer(&a)])), 401);
    // A new token after a reload request: at once.
    let n = auth::add(&file, "new").unwrap();
    tokens.request_reload();
    let t0 = Instant::now();
    while tokens.check(&n).is_none() {
        assert!(t0.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = open(&n).close(None);
    let ev = events(&b.join("api.sock"));
    // One socket, one connection in the log (finding 11).
    assert!(
        ev.iter()
            .any(|m| m.contains("no longer valid: a (1 connections closed)")),
        "{ev:#?}"
    );
    let _ = ck.close(None);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// The printer config's password (K-920): its credential opens the port as
/// one more token named `(password)` (Bearer and login), the plain text
/// does not, a port needing a token starts with only the password, and
/// turning the password off (a config reload) closes its connections and
/// refuses it. A file token named `password` is another credential: the
/// password's change leaves its connection open (review finding 3).
#[test]
fn the_password_is_one_more_token() {
    let b = base("password");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let cred = kiseki_api::password_credential("secret");
    // Passwords off, no token file: refused, as before.
    let e = start(&d, &b, "0.0.0.0:0", Some(Tokens::open(&file)), false).unwrap_err();
    assert!(e.to_string().contains("password is off"), "{e}");
    let named = auth::add(&file, "password").unwrap();
    let tokens = Tokens::open(&file);
    tokens.set_password(Some(&cred));
    let srv = start(&d, &b, "0.0.0.0:0", Some(tokens.clone()), false).unwrap();
    assert!(srv.token_required());
    let addr: SocketAddr = format!("127.0.0.1:{}", srv.tcp_addr().unwrap().port())
        .parse()
        .unwrap();
    // The plain text is not a credential; the client's hash is.
    assert_eq!(ws_status(ws(addr, &[bearer("secret")])), 401);
    let mut c = ws(addr, &[bearer(&cred)]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let body = format!(r#"{{"token":"{cred}"}}"#);
    let (code, head, _) = http(
        addr,
        &format!(
            "POST /api/login HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );
    assert_eq!(code, 204, "{head}");
    let (_, _, body) = http(
        addr,
        &format!("GET /api/auth HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {cred}\r\n\r\n"),
    );
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert_eq!((st.required, st.ok), (true, true));
    assert_eq!(st.name.as_deref(), Some("(password)"));
    let mut cn = ws(addr, &[bearer(&named)]).unwrap();
    let hello: Value = serde_json::from_str(cn.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    // Passwords off (what a reload of a config with `password #false`
    // does): its connection is closed, and it opens nothing.
    tokens.set_password(None);
    let t0 = Instant::now();
    loop {
        match c.read() {
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "not closed");
    }
    assert_eq!(ws_status(ws(addr, &[bearer(&cred)])), 401);
    // The file's token named `password` is still served.
    cn.send(tungstenite::Message::text(
        r#"{"id":5,"method":"files.list"}"#,
    ))
    .unwrap();
    let r: Value = serde_json::from_str(cn.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(r["id"], 5, "{r}");
    let _ = cn.close(None);
    let ev = events(&b.join("api.sock"));
    assert!(
        ev.iter()
            .any(|m| m == "token (password) logged in from 127.0.0.1"),
        "{ev:#?}"
    );
    assert!(
        ev.iter()
            .any(|m| m.contains("no longer valid: (password) (1 connections closed)")),
        "{ev:#?}"
    );
    assert!(ev.iter().all(|m| !m.contains(&cred[..16])), "{ev:#?}");
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// A refused request frees its connection place although the client stays
/// connected: at once when its complete head declares no body, else within
/// the head wait (2 s, not the socket's 5 s read timeout) and the drain
/// after the answer. A silent connection is judged the same way.
#[test]
fn a_refused_request_frees_its_place_within_the_head_wait() {
    const HEAD_WAIT: Duration = Duration::from_secs(2);
    let b = base("headwait");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    auth::add(&file, "phone").unwrap();
    let srv = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), true).unwrap();
    let addr = srv.tcp_addr().unwrap();
    let ask = |what: &str, req: &str, want: &str| {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        (s, what.to_string(), want.to_string())
    };
    // The answers end before the connections do: every client stays open.
    let freed = |clients: Vec<(TcpStream, String, String)>, t0: Instant, within: Duration| {
        let mut open = Vec::new();
        for (mut s, what, want) in clients {
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out);
            let text = String::from_utf8_lossy(&out);
            assert!(text.starts_with(&want), "{what}: {text}");
            open.push((s, what));
        }
        while srv.connections() > 0 && t0.elapsed() < within {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (n, took) = (srv.connections(), t0.elapsed());
        assert_eq!(n, 0, "places held after {took:?}, of {open:?}");
    };
    let t0 = Instant::now();
    let c = ask(
        "a complete head without a body",
        "GET /api/ws HTTP/1.1\r\nHost: x\r\n\r\n",
        "HTTP/1.1 401 ",
    );
    freed(vec![c], t0, kiseki_httpd::DRAIN_WITHIN);
    let t0 = Instant::now();
    let clients = vec![
        ask(
            "a cut-short head",
            "GET /api/ws HTTP/1.1\r\nHost: x\r\n",
            "HTTP/1.1 401 ",
        ),
        ask(
            "a login with a cut-short head",
            "POST /api/login HTTP/1.1\r\n",
            "HTTP/1.1 ",
        ),
        ask(
            "a login whose body never comes",
            "POST /api/login HTTP/1.1\r\nContent-Length: 20\r\n\r\n",
            "HTTP/1.1 ",
        ),
        ask("a silent connection", "", "HTTP/1.1 "),
    ];
    let within = HEAD_WAIT + kiseki_httpd::DRAIN_WITHIN + Duration::from_millis(1500);
    freed(clients, t0, within);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// The emergency stop of an authenticated client is not held up by the
/// token check (it is made once, at the handshake): a daemon in virtual
/// time halts on an `estop` sent over a Bearer WebSocket.
#[test]
fn an_authenticated_socket_stops_a_daemon_in_virtual_time() {
    let b = base("virtual");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap(),
    );
    let clock = kiseki_time::World::new(7);
    let (source, _sim) = kiseki_printer::sim_source(SimOptions {
        clock: Some(clock.clone()),
        ..SimOptions::default()
    });
    let d = Daemon::spawn(
        &clock,
        DaemonOptions::new("fixture", Ok(cfg), source, b.join("files")),
    )
    .unwrap();
    let local = d.handle().client();
    local
        .wait_state(Duration::from_secs(30), |s| {
            s.summary == kiseki_api::Summary::Idle
        })
        .expect("idle");
    let file = auth::token_file(&b);
    let t = auth::add(&file, "t").unwrap();
    let srv = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), true).unwrap();
    let addr = srv.tcp_addr().unwrap();
    assert_eq!(ws_status(ws(addr, &[])), 401);
    let mut c = ws(addr, &[bearer(&t)]).unwrap();
    c.get_mut().set_nonblocking(true).unwrap();
    // One text frame, with virtual time running meanwhile.
    let next = |c: &mut tungstenite::WebSocket<TcpStream>| -> Value {
        for _ in 0..5_000_000u32 {
            match c.read() {
                Ok(tungstenite::Message::Text(t)) => return serde_json::from_str(&t).unwrap(),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    clock.sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        }
        panic!("no frame");
    };
    assert_eq!(next(&mut c)["type"], "hello");
    let _ = c.send(tungstenite::Message::text(r#"{"id":1,"method":"estop"}"#));
    loop {
        let m = next(&mut c);
        if m["id"] == 1 {
            assert_eq!(m["result"]["halted"], true, "{m}");
            break;
        }
    }
    assert_eq!(local.state().unwrap().summary, kiseki_api::Summary::Faulted);
    drop(c);
    drop(srv);
    drop(local);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// `ks-printer token add|list|remove` on the data directory's file,
/// and a daemon on a wildcard address without a token refusing to start
/// before any bring-up.
#[test]
fn the_token_verbs_of_the_binary() {
    let b = base("bin");
    let bin = env!("CARGO_BIN_EXE_ks-printer");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = root.join("configs/printers/ender3-skr-mini-test-fixture.kdl");
    let data = b.join("data");
    let run = |args: &[&str]| {
        // `token VERB [NAME] --config CONFIG`, or the daemon's `serve`.
        let mut c = std::process::Command::new(bin);
        match args {
            ["token", ..] => c.args(args),
            _ => c.arg("serve").args(args),
        };
        c.arg("--config").arg(&cfg);
        let o = c.arg("--data").arg(&data).output().unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (code, out, err) = run(&["token", "add", "phone"]);
    assert_eq!(code, 0, "{err}");
    let t = out.trim();
    assert_eq!(t.len(), 64, "{out}");
    assert!(t.bytes().all(|c| c.is_ascii_hexdigit()));
    assert!(err.contains("shown only now"), "{err}");
    assert!(!err.contains(t), "the token is on stdout only");
    // `--data` is the data directory: the printer's state is in
    // `state/<config's name>` (K-861), the print files in `files/`.
    let file = auth::token_file(&data.join("state/ender3-skr-mini-test-fixture"));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "{mode:o}");
    let (code, out, _) = run(&["token", "list"]);
    assert_eq!((code, out.as_str()), (0, "phone\n"));
    assert!(!out.contains(t));
    let (code, _, err) = run(&["token", "add", "phone"]);
    assert_eq!(code, 1, "{err}");
    let (code, _, err) = run(&["token", "add"]);
    assert_eq!(code, 64, "{err}");
    let (code, _, _) = run(&["token", "remove", "phone"]);
    assert_eq!(code, 0);
    let (code, out, _) = run(&["token", "list"]);
    assert_eq!((code, out.as_str()), (0, ""));
    let (code, _, err) = run(&["token", "remove", "phone"]);
    assert_eq!(code, 1, "{err}");
    // A token file of the layout before K-861 (`<data>/<printer>/`) is
    // not used, but named (here and by the daemon below) while the new
    // place has none.
    let old = auth::token_file(&data.join("ender3-skr-mini-test-fixture"));
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::rename(&file, &old).unwrap();
    let (code, out, err) = run(&["token", "list"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert!(
        err.contains("old layout") && err.contains(old.to_str().unwrap()),
        "{err}"
    );
    // `password` is a token name like another: the password's own name,
    // `(password)`, is outside the names' alphabet (review finding 3).
    let (code, _, err) = run(&["token", "add", "password"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(&["token", "remove", "password"]);
    assert_eq!(code, 0, "{err}");
    // Back to no file at the new place (the old layout's is named below).
    std::fs::remove_file(&file).unwrap();
    let (code, _, err) = run(&["token", "add", "(password)"]);
    assert_eq!(code, 1, "{err}");
    // No token and the password off: an exposed daemon does not start
    // (nothing is brought up). The config of the same name, elsewhere,
    // includes the fixture and turns the password off.
    let off = b.join("off/ender3-skr-mini-test-fixture.kdl");
    std::fs::create_dir_all(off.parent().unwrap()).unwrap();
    std::fs::write(
        &off,
        "format-version 1\ninclude \"printers/ender3-skr-mini-test-fixture.kdl\"\nmachine { password #false; }\n",
    )
    .unwrap();
    let sock = b.join("d.sock");
    let mut o = std::process::Command::new(bin)
        .arg("serve")
        .arg("--config")
        .arg(&off)
        .arg("--include-dir")
        .arg(root.join("configs"))
        .arg("--board-dir")
        .arg(root.join("configs/boards"))
        .arg("--data")
        .arg(&data)
        .args(["--sim", "--socket", sock.to_str().unwrap()])
        .args(["--listen", "0.0.0.0:0"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // A daemon that starts after all would never end: a capped wait.
    let t0 = Instant::now();
    while o.try_wait().unwrap().is_none() {
        if t0.elapsed() > Duration::from_secs(60) {
            let _ = o.kill();
            panic!("the daemon started without a credential");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = o.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_ne!(o.status.code(), Some(0));
    assert!(
        err.contains("an API token or password is required here")
            && err.contains("password is off")
            && err.contains("token add --config CONFIG NAME")
            // K-938: the third way out, on an address others can reach.
            && err.contains("--listen 127.0.0.1"),
        "{err}"
    );
    assert!(err.contains(old.to_str().unwrap()), "{err}");
    assert!(!sock.exists());
    std::fs::remove_dir_all(&b).unwrap();
}

/// With the default password and no token, a daemon on a wildcard address
/// starts (the password is a credential) and warns that the default
/// password opens it, on stderr and in the event log (K-920).
#[test]
fn the_default_password_starts_an_exposed_daemon_with_a_warning() {
    let b = base("default-password");
    let data = b.join("data");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sock = b.join("d.sock");
    let log = b.join("daemon.err");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(&root)
        .args([
            "serve",
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
            "--sim-pace",
            "4",
        ])
        .arg("--socket")
        .arg(&sock)
        .arg("--data")
        .arg(&data)
        .args(["--listen", "0.0.0.0:0"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(
            std::fs::File::create(&log).unwrap(),
        ))
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("the default password \"kiseki\" opens") {
            assert!(text.contains("password on"), "{text}");
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "no warning: {text}");
        assert!(child.try_wait().unwrap().is_none(), "exited: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let ev = events(&sock);
    assert!(
        ev.iter()
            .any(|m| m.contains("the default password \"kiseki\" opens")),
        "{ev:#?}"
    );
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let t0 = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(20), "did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&b).unwrap();
}

/// Review finding 5: a token file that stops being accepted while the
/// daemon runs says so on stderr (the journal), not only in the event log
/// that only people still logged in to the web page can see.
#[test]
fn a_token_file_error_reaches_stderr() {
    let b = base("stderr");
    let data = b.join("data");
    // `--data` is the data directory: the printer's state is in
    // `state/<config's name>` (K-861), the print files in `files/`.
    let file = auth::token_file(&data.join("state/ender3-skr-mini-test-fixture"));
    auth::add(&file, "phone").unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sock = b.join("d.sock");
    let log = b.join("daemon.err");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .current_dir(&root)
        .args([
            "serve",
            "--config",
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            "--sim",
            "--sim-pace",
            "4",
        ])
        .arg("--socket")
        .arg(&sock)
        .arg("--data")
        .arg(&data)
        .args(["--listen", "127.0.0.1:0", "--require-token"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(
            std::fs::File::create(&log).unwrap(),
        ))
        .spawn()
        .unwrap();
    let t0 = Instant::now();
    while UnixStream::connect(&sock).is_err() {
        assert!(t0.elapsed() < Duration::from_secs(60), "no socket");
        assert!(child.try_wait().unwrap().is_none(), "the daemon exited");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let t0 = Instant::now();
    loop {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.contains("api tokens") && text.contains("mode 0644") {
            break;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "no stderr line: {text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let t0 = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(20), "did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&b).unwrap();
}

/// `POST /api/login` with `token`: the status and how long the answer took.
fn login_timed(addr: SocketAddr, token: &str) -> (u16, Duration) {
    let body = format!(r#"{{"token":"{token}"}}"#);
    let t0 = Instant::now();
    let (code, _, _) = http(
        addr,
        &format!(
            "POST /api/login HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );
    (code, t0.elapsed())
}

/// Review finding 1: wrong credentials are slowed down daemon-wide (after
/// [`server::REFUSAL_FREE`] at once, about one a second) on the login, the
/// Bearer of an `/api/` path and `/api/auth`; a valid credential between
/// them answers at once. (The bound on waiting connections and the `429`
/// are in the unit test `the_throttle_slows_refusals_to_one_a_second`:
/// here they would cost several seconds.)
#[test]
fn wrong_credentials_are_slowed_down_but_a_valid_one_is_not() {
    let b = base("throttle");
    let d = daemon(&b);
    let file = auth::token_file(&b);
    let token = auth::add(&file, "phone").unwrap();
    let srv = start(&d, &b, "127.0.0.1:0", Some(Tokens::open(&file)), true).unwrap();
    let addr = srv.tcp_addr().unwrap();
    let wrong = kiseki_api::password_credential("guess");
    let slow = Duration::from_millis(700);
    for i in 0..server::REFUSAL_FREE {
        let (code, took) = login_timed(addr, &wrong);
        assert_eq!(code, 401);
        assert!(took < slow, "refusal {i} of the free burst took {took:?}");
    }
    let (code, took) = login_timed(addr, &wrong);
    assert_eq!(code, 401);
    assert!(took >= slow, "the next refusal took {took:?}");
    let (code, took) = login_timed(addr, &token);
    assert_eq!(code, 204);
    assert!(took < slow, "a valid login took {took:?}");
    let t0 = Instant::now();
    assert_eq!(ws_status(ws(addr, &[bearer(&wrong)])), 401);
    assert!(
        t0.elapsed() >= slow,
        "a wrong Bearer took {:?}",
        t0.elapsed()
    );
    let t0 = Instant::now();
    let (code, _, body) = http(
        addr,
        &format!("GET /api/auth HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {wrong}\r\n\r\n"),
    );
    assert_eq!(code, 200);
    let st: kiseki_api::AuthStatus = serde_json::from_str(&body).unwrap();
    assert!(!st.ok);
    assert!(
        t0.elapsed() >= slow,
        "a wrong /api/auth took {:?}",
        t0.elapsed()
    );
    // No credential is no guess: at once.
    let t0 = Instant::now();
    assert_eq!(ws_status(ws(addr, &[])), 401);
    assert!(t0.elapsed() < slow, "{:?}", t0.elapsed());
    let mut c = ws(addr, &[bearer(&token)]).unwrap();
    let hello: Value = serde_json::from_str(c.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    let _ = c.close(None);
    drop(srv);
    d.shutdown();
    std::fs::remove_dir_all(&b).unwrap();
}

/// Review findings 2 and 11, through the binary: a config that does not
/// load at start gives the default password even though it turns the
/// password off (user decision 2026-12-16), and the startup line says
/// why; a SIGHUP reload sets the config's password (A, then B, each
/// closing the old one's connections); a failed reload keeps B; a reload
/// that brings the default back warns again.
#[test]
fn the_config_s_password_through_start_and_reloads() {
    let b = base("reloads");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = b.join("pw.kdl");
    let write = |machine: &str, broken: bool| {
        std::fs::write(
            &cfg,
            format!(
                "format-version 1\ninclude \"printers/ender3-skr-mini-test-fixture.kdl\"\n{machine}\n{}",
                if broken { "no-such-node 1\n" } else { "" }
            ),
        )
        .unwrap();
    };
    write("machine { password #false; }", true);
    let sock = b.join("d.sock");
    let log = b.join("daemon.err");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .arg("serve")
        .arg("--config")
        .arg(&cfg)
        .arg("--include-dir")
        .arg(root.join("configs"))
        .arg("--board-dir")
        .arg(root.join("configs/boards"))
        .arg("--data")
        .arg(b.join("data"))
        .args([
            "--sim",
            "--sim-pace",
            "4",
            "--socket",
            sock.to_str().unwrap(),
        ])
        .args(["--listen", "127.0.0.1:0", "--require-token"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(
            std::fs::File::create(&log).unwrap(),
        ))
        .spawn()
        .unwrap();
    let pid = child.id().to_string();
    let text = || std::fs::read_to_string(&log).unwrap_or_default();
    // Wait (capped) for `what` in stderr; the daemon must still run.
    let mut wait_for = |what: &str, n: usize| {
        let t0 = Instant::now();
        loop {
            let t = text();
            if t.matches(what).count() >= n {
                return t;
            }
            assert!(t0.elapsed() < Duration::from_secs(60), "no {what:?}: {t}");
            assert!(child.try_wait().unwrap().is_none(), "exited: {t}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let t = wait_for("API token or password required on ", 1);
    let addr: SocketAddr = t
        .split("API token or password required on ")
        .nth(1)
        .and_then(|r| r.split(": ").next())
        .unwrap()
        .parse()
        .unwrap();
    let t = wait_for(
        "the printer config did not load, so the default password \"kiseki\" opens",
        1,
    );
    assert!(t.contains("password on"), "{t}");
    assert!(!t.contains("set your own"), "{t}");
    let cred = kiseki_api::credential;
    assert_eq!(login_timed(addr, &cred("kiseki")).0, 204);
    let hup = || {
        let _ = std::process::Command::new("kill")
            .args(["-HUP", &pid])
            .status();
    };
    // Until `pw` logs in (capped; each miss is a refusal, a few at most).
    let until_valid = |pw: &str| {
        let t0 = Instant::now();
        while login_timed(addr, &cred(pw)).0 != 204 {
            assert!(t0.elapsed() < Duration::from_secs(60), "{pw} never valid");
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    write("machine { password \"alpha\"; }", false);
    hup();
    until_valid("alpha");
    assert_eq!(login_timed(addr, &cred("kiseki")).0, 401);
    let mut ca = ws(addr, &[bearer(&cred("alpha"))]).unwrap();
    let hello: Value = serde_json::from_str(ca.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    write("machine { password \"beta\"; }", false);
    hup();
    let t0 = Instant::now();
    loop {
        match ca.read() {
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "alpha's socket not closed"
        );
    }
    until_valid("beta");
    assert_eq!(login_timed(addr, &cred("alpha")).0, 401);
    // A reload that fails keeps beta.
    let errors = text().matches("no-such-node").count();
    write("machine { password #false; }", true);
    hup();
    wait_for("no-such-node", errors + 1);
    assert_eq!(login_timed(addr, &cred("beta")).0, 204);
    assert_eq!(login_timed(addr, &cred("kiseki")).0, 401);
    // The default back by a reload: warned again.
    write("", false);
    hup();
    let t = wait_for("set your own with `machine { password", 1);
    assert!(
        t.contains("the default password \"kiseki\" opens 127.0.0.1:"),
        "{t}"
    );
    assert_eq!(login_timed(addr, &cred("kiseki")).0, 204);
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status();
    let t0 = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(t0.elapsed() < Duration::from_secs(20), "did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&b).unwrap();
}
