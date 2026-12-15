// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Uploads (`PUT /api/files/NAME`) and the server's shutdown on real
//! sockets against a daemon on the real clock whose config did not load
//! (the server never needs a machine) (`docs/daemon-proposal.md`,
//! section 15).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets on the real clock.
#![allow(clippy::disallowed_methods)]

use kiseki_api::{ApiError, ErrorCode, MAX_UPLOAD, UploadResult};
use kiseki_machine::sim::SimOptions;
use kiseki_printer::server::{self, Server, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn rig(tag: &str) -> (Daemon, Server, PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("kiseki-upload-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let dir = base.join("gcode");
    let (source, _) = kiseki_printer::sim_source(SimOptions::default());
    let opts = DaemonOptions::new(
        "broken",
        Err(vec!["broken.kdl:1:1: error: example".into()]),
        source,
        &dir,
    );
    let daemon = Daemon::spawn(&kiseki_time::Clock::real(), opts).unwrap();
    let sock = base.join("api.sock");
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: Some(sock.clone()),
            tcp: Some("127.0.0.1:0".into()),
            allow_origins: vec![],
            static_dir: None,
            tokens: None,
            require_token: false,
            disable_token: false,
            feed: None,
            firmware: None,
        },
    )
    .unwrap();
    (daemon, srv, dir, sock)
}

/// One raw HTTP request; the status line's code and the body.
fn http(srv: &Server, head: &str, body: &[u8]) -> (u16, String) {
    let mut s = TcpStream::connect(srv.tcp_addr().unwrap()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    // A refused request may close before the body is all sent.
    let _ = s.write_all(body);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    // Skip a `100 Continue`.
    let text = text
        .strip_prefix("HTTP/1.1 100 Continue\r\n\r\n")
        .map_or(text.clone(), String::from);
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map_or("", |x| x.1).to_string();
    (code, body)
}

fn put(srv: &Server, name: &str, extra: &str, body: &[u8]) -> (u16, String) {
    let head = format!(
        "PUT /api/files/{name} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n{extra}\r\n",
        body.len()
    );
    http(srv, &head, body)
}

#[test]
fn upload_writes_replaces_and_refuses() {
    let (daemon, srv, dir, _) = rig("put");
    let port = srv.tcp_addr().unwrap().port();
    // New: 201; the directory is created.
    let (code, body) = put(&srv, "my%20part.gcode", "", b"G28\nG1 X10\n");
    assert_eq!(code, 201, "{body}");
    let u: UploadResult = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (u.name.as_str(), u.size, u.replaced),
        ("my part.gcode", 11, false)
    );
    assert_eq!(
        std::fs::read(dir.join("my part.gcode")).unwrap(),
        b"G28\nG1 X10\n"
    );
    // Replaced: 200, from the page's own origin, with Expect.
    let (code, body) = put(
        &srv,
        "my%20part.gcode",
        &format!("Origin: http://localhost:{port}\r\nExpect: 100-continue\r\n"),
        b"M84\n",
    );
    assert_eq!(code, 200, "{body}");
    assert!(
        serde_json::from_str::<UploadResult>(&body)
            .unwrap()
            .replaced
    );
    assert_eq!(std::fs::read(dir.join("my part.gcode")).unwrap(), b"M84\n");

    let err = |(code, body): (u16, String)| -> (u16, ErrorCode) {
        let e: ApiError = serde_json::from_str(&body).unwrap_or_else(|_| panic!("{code} {body}"));
        (code, e.code)
    };
    // Another site's page.
    assert_eq!(
        err(put(
            &srv,
            "x.gcode",
            "Origin: http://evil.example\r\n",
            b"G28\n"
        )),
        (403, ErrorCode::Refused)
    );
    // Names: a path, a hidden name, another extension, a bad escape.
    for n in [
        "..%2fx.gcode",
        ".x.gcode",
        "x.txt",
        "x%zz.gcode",
        // Review 3a finding 3: control characters, decoded then refused.
        "a%0d%0aFAKE%20EVENT.gcode",
        "a%1b%5b2J.gcode",
    ] {
        assert_eq!(
            err(put(&srv, n, "", b"G28\n")),
            (400, ErrorCode::BadRequest),
            "{n}"
        );
    }
    // Too large: refused from the header, nothing read.
    let head = format!(
        "PUT /api/files/big.gcode HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_UPLOAD + 1
    );
    assert_eq!(err(http(&srv, &head, b"")), (413, ErrorCode::TooLarge));
    // No length, chunked, another method.
    let head = "PUT /api/files/a.gcode HTTP/1.1\r\n\r\n";
    assert_eq!(err(http(&srv, head, b"")), (400, ErrorCode::BadRequest));
    let head = "PUT /api/files/a.gcode HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(
        err(http(&srv, head, b"0\r\n\r\n")),
        (400, ErrorCode::BadRequest)
    );
    let head = "POST /api/files/a.gcode HTTP/1.1\r\nContent-Length: 1\r\n\r\n";
    assert_eq!(err(http(&srv, head, b"x")), (400, ErrorCode::BadRequest));
    // A body shorter than announced: nothing is left behind.
    let mut s = TcpStream::connect(srv.tcp_addr().unwrap()).unwrap();
    s.write_all(b"PUT /api/files/cut.gcode HTTP/1.1\r\nContent-Length: 100\r\n\r\nG28\n")
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    assert!(out.starts_with("HTTP/1.1 400"), "{out}");
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["my part.gcode"]);
    srv.shutdown();
    daemon.shutdown();
}

/// Audit finding 17: the upload's name comes from the request line as
/// read in full, not from the routing peek, which gives up on a line that
/// has not ended after about half a second. `PUT /api/files/a.gcode`
/// followed late by `x.gcode HTTP/1.1` writes `a.gcodex.gcode` and leaves
/// `a.gcode` alone.
/// The raw response of one request: status line, headers and body.
fn raw(srv: &Server, head: &str) -> String {
    let mut s = TcpStream::connect(srv.tcp_addr().unwrap()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn download_answers_the_file_as_an_attachment() {
    let (daemon, srv, dir, _) = rig("get");
    let port = srv.tcp_addr().unwrap().port();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("my part.gcode"), b"G28\nG1 X10\n").unwrap();
    std::fs::write(dir.join("notes.txt"), b"x").unwrap();
    let get = |path: &str, extra: &str| {
        raw(
            &srv,
            &format!("GET {path} HTTP/1.1\r\nHost: x\r\n{extra}\r\n"),
        )
    };
    let r = get(
        "/api/files/my%20part.gcode",
        &format!("Origin: http://127.0.0.1:{port}\r\n"),
    );
    assert!(r.starts_with("HTTP/1.1 200 OK\r\n"), "{r}");
    assert!(r.contains("Content-Length: 11\r\n"), "{r}");
    assert!(
        r.contains("Content-Disposition: attachment; filename=\"my_part.gcode\"; filename*=UTF-8''my%20part.gcode\r\n"),
        "{r}"
    );
    assert!(r.ends_with("\r\n\r\nG28\nG1 X10\n"), "{r}");
    // HEAD: the same head, no body.
    let r = raw(
        &srv,
        "HEAD /api/files/my%20part.gcode HTTP/1.1\r\nHost: x\r\n\r\n",
    );
    assert!(
        r.starts_with("HTTP/1.1 200 OK") && r.ends_with("\r\n\r\n"),
        "{r}"
    );
    let code = |r: String| r.split_whitespace().nth(1).unwrap_or("").to_string();
    assert_eq!(code(get("/api/files/none.gcode", "")), "404");
    // Not a listed G-code file, a path: refused.
    assert_eq!(code(get("/api/files/notes.txt", "")), "400");
    assert_eq!(code(get("/api/files/..%2Fsecret.gcode", "")), "400");
    // Another site's page.
    assert_eq!(
        code(get(
            "/api/files/my%20part.gcode",
            "Origin: http://evil.example\r\n"
        )),
        "403"
    );
    srv.shutdown();
    daemon.shutdown();
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn a_late_request_line_tail_names_the_upload() {
    let (daemon, srv, dir, _) = rig("late-line");
    let (code, body) = put(&srv, "a.gcode", "", b"old\n");
    assert_eq!(code, 201, "{body}");
    let mut s = TcpStream::connect(srv.tcp_addr().unwrap()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(b"PUT /api/files/a.gcode").unwrap();
    // Past the peek's patience (50 x 10 ms).
    std::thread::sleep(Duration::from_millis(800));
    s.write_all(b"x.gcode HTTP/1.1\r\nContent-Length: 4\r\n\r\nnew\n")
        .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    assert!(out.starts_with("HTTP/1.1 201"), "{out}");
    assert_eq!(std::fs::read(dir.join("a.gcode")).unwrap(), b"old\n");
    assert_eq!(std::fs::read(dir.join("a.gcodex.gcode")).unwrap(), b"new\n");
    srv.shutdown();
    daemon.shutdown();
}

/// `Server::shutdown` closes open connections (an idle Unix client, an
/// idle WebSocket, an upload that stalls mid-body) and joins every
/// thread, promptly, and removes the socket.
#[test]
fn shutdown_closes_connections_and_joins() {
    let (daemon, srv, _dir, sock) = rig("shutdown");
    let addr = srv.tcp_addr().unwrap();
    let mut unix = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    let (ws, _) = kiseki_httpd::tungstenite::connect(format!("ws://{addr}/api/ws")).unwrap();
    let mut stalled = TcpStream::connect(addr).unwrap();
    stalled
        .write_all(b"PUT /api/files/s.gcode HTTP/1.1\r\nContent-Length: 1000\r\n\r\nG28\n")
        .unwrap();
    // Every connection is being served.
    let t = Instant::now();
    while srv.connections() < 3 {
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "connections not served"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let t = Instant::now();
    srv.shutdown();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(!sock.exists());
    // The Unix client sees its connection end (after the hello).
    unix.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut rest = Vec::new();
    let _ = unix.read_to_end(&mut rest);
    drop(ws);
    // Nothing listens any more.
    assert!(TcpStream::connect(addr).is_err());
    daemon.shutdown();
}
