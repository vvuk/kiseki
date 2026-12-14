// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the shim's door does, over real sockets and without a daemon:
//! the requests a browser page can forge, the CORS rules, a static file,
//! a download's headers and the connection bounds
//! (`docs/moonraker-shim-proposal.md` section 4).
//!
//! Every `printer.*` method answers `503` here (no daemon is connected),
//! which is exactly what makes these tests sharp: a refusal at the door
//! is a `400`/`403` *before* anything reaches the printer, and anything
//! that gets as far as `503` would have reached it with a daemon behind.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// Real sockets and real threads: the shim is a real-time process.
#![allow(clippy::disallowed_methods)]

use kiseki_moonraker::{Options, Shim, server};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A shim with no daemon behind it.
fn shim_with(opts: Options) -> (Arc<Shim>, SocketAddr) {
    let shim = Shim::new(Options {
        listen: "127.0.0.1:0".into(),
        socket: Some(PathBuf::from("/nonexistent/kiseki.sock")),
        ..opts
    });
    let addr = server::start(&shim).unwrap();
    (shim, addr)
}

/// One request, written as it stands; the status and the whole response.
fn request(addr: SocketAddr, text: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(text.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (code, text)
}

/// One request whose answer is read once: a WebSocket upgrade leaves the
/// connection open, so reading it to the end would wait for a timeout.
fn handshake(addr: SocketAddr, text: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(text.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut buf = [0u8; 2048];
    let n = s.read(&mut buf).unwrap_or(0);
    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (code, text)
}

fn get_with(addr: SocketAddr, path: &str, headers: &str) -> (u16, String) {
    request(
        addr,
        &format!("GET {path} HTTP/1.1\r\nHost: shim\r\n{headers}Connection: close\r\n\r\n"),
    )
}

/// A browser's request caused by a page on another site is refused, even
/// though it carries no `Origin` header at all: `<img src=...>`,
/// `<script src=...>`, an `<iframe>`, a top-level navigation or a `GET`
/// form (review finding 1).
#[test]
fn a_cross_site_browser_request_is_refused() {
    let (shim, addr) = shim_with(Options {
        cors: vec!["http://pi.local".into()],
        ..Options::default()
    });
    let (code, body) = get_with(addr, "/server/info", "Sec-Fetch-Site: cross-site\r\n");
    assert_eq!(code, 403, "{body}");
    assert!(body.contains("cross-site"), "{body}");
    // The page's own origin, and a program, are served as before.
    let (code, _) = get_with(addr, "/server/info", "Sec-Fetch-Site: same-origin\r\n");
    assert_eq!(code, 200, "the front end itself is served");
    let (code, _) = get_with(addr, "/server/info", "");
    assert_eq!(code, 200, "a program sends no Sec-Fetch-Site");
    // A front end on an allowed origin is cross-site and still served.
    let (code, _) = get_with(
        addr,
        "/server/info",
        "Sec-Fetch-Site: cross-site\r\nOrigin: http://pi.local\r\n",
    );
    assert_eq!(code, 200, "an allowed origin is still served");
    let (code, body) = get_with(
        addr,
        "/server/info",
        "Sec-Fetch-Site: cross-site\r\nOrigin: http://evil.test\r\n",
    );
    assert_eq!(code, 403, "{body}");
    shim.shutdown();
}

/// A front end the shim serves itself (`--static`) talks to it with no
/// `--cors` at all: a browser sends `Origin` on every `POST` and on
/// every WebSocket handshake, same-origin included, so both used to be
/// refused `403` (delta review finding 1).
#[test]
fn the_shims_own_front_end_is_served_without_cors() {
    let dir = std::env::temp_dir().join(format!("ks-moonraker-same-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<p>front end</p>").unwrap();
    let (shim, addr) = shim_with(Options {
        static_dir: Some(dir.clone()),
        ..Options::default()
    });
    // Exactly what a browser sends for a page it loaded from this
    // address: the origin, and the fetch metadata of a same-origin call.
    let origin = format!("http://{addr}");
    let body = r#"{"script":"M105"}"#;
    let (code, text) = request(
        addr,
        &format!(
            "POST /printer/gcode/script HTTP/1.1\r\nHost: {addr}\r\n\
             Origin: {origin}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Mode: cors\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert_eq!(
        code, 503,
        "the shim's own page reached the handler (503: no daemon here): {text}"
    );
    assert!(text.contains("daemon is not connected"), "{text}");
    assert!(
        text.contains(&format!("Access-Control-Allow-Origin: {origin}")),
        "and the answer carries the headers: {text}"
    );
    // A read, and the WebSocket the front end actually drives it over.
    let (code, _) = get_with(
        addr,
        "/server/info",
        &format!("Origin: {origin}\r\nSec-Fetch-Site: same-origin\r\n"),
    );
    assert_eq!(code, 200);
    let (code, text) = handshake(
        addr,
        &format!(
            "GET /websocket HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\n\
             Upgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ),
    );
    assert_eq!(code, 101, "the handshake was accepted: {text}");
    // Another site's page is still refused, on both.
    let (code, text) = handshake(
        addr,
        &format!(
            "GET /websocket HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://evil.test\r\n\
             Upgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ),
    );
    assert_eq!(code, 403, "{text}");
    let (code, text) = request(
        addr,
        &format!(
            "POST /printer/gcode/script HTTP/1.1\r\nHost: {addr}\r\n\
             Origin: http://evil.test\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert_eq!(code, 403, "{text}");
    shim.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// No endpoint that changes anything answers a `GET`, whatever headers
/// come with it (review finding 1: the one a page can forge).
#[test]
fn no_acting_endpoint_answers_a_get() {
    let (shim, addr) = shim_with(Options::default());
    for path in [
        "/printer/emergency_stop",
        "/printer/restart",
        "/printer/firmware_restart",
        "/printer/gcode/script?script=M104%20S250",
        "/printer/print/start?filename=a.gcode",
        "/printer/print/pause",
        "/printer/print/resume",
        "/printer/print/cancel",
    ] {
        let (code, body) = get_with(addr, path, "");
        assert_eq!(code, 400, "{path} answered a GET: {body}");
        assert!(body.contains("POST"), "{path}: {body}");
    }
    // The reads still answer a GET (503: there is no daemon here, which
    // is as far as a read gets).
    for path in ["/printer/info", "/printer/objects/list"] {
        let (code, body) = get_with(addr, path, "");
        assert_eq!(code, 503, "{path}: {body}");
    }
    assert_eq!(get_with(addr, "/server/info", "").0, 200);
    shim.shutdown();
}

/// `HEAD` is served wherever `GET` is, with no body (review finding 15).
#[test]
fn head_is_served_where_get_is() {
    let (shim, addr) = shim_with(Options::default());
    let (code, text) = request(
        addr,
        "HEAD /server/info HTTP/1.1\r\nHost: shim\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(code, 200, "{text}");
    assert!(
        text.contains("Content-Length: ") && text.ends_with("\r\n\r\n"),
        "a HEAD answers the head only: {text:?}"
    );
    shim.shutdown();
}

/// A front-end build served with `--static` is answered at once, not
/// after the connection's read timeout (review finding 3: every asset
/// took 5 s, so a real Fluidd would have taken minutes).
#[test]
fn a_static_file_is_answered_at_once() {
    let dir = std::env::temp_dir().join(format!("ks-moonraker-static-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<p>front end</p>").unwrap();
    let (shim, addr) = shim_with(Options {
        static_dir: Some(dir.clone()),
        ..Options::default()
    });
    for path in ["/index.html", "/", "/nope.js"] {
        let at = Instant::now();
        let (code, body) = get_with(addr, path, "");
        let took = at.elapsed();
        assert!(
            took < Duration::from_secs(1),
            "{path} took {took:?} (the read timeout is 5 s)"
        );
        if path == "/nope.js" {
            assert_eq!(code, 404, "{body}");
        } else {
            assert_eq!(code, 200, "{body}");
            assert!(body.contains("front end"), "{body}");
        }
    }
    shim.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A download carries the CORS headers, so a page on an allowed origin
/// can read a file with `fetch` and not only with `<a download>`
/// (review finding 14).
#[test]
fn a_download_carries_the_cors_headers() {
    let dir = std::env::temp_dir().join(format!("ks-moonraker-dl-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.gcode"), "G28\n").unwrap();
    let (shim, addr) = shim_with(Options {
        cors: vec!["http://pi.local".into()],
        ..Options::default()
    });
    // What the daemon's hello would say.
    shim.files
        .refresh_dir(&Some(dir.to_string_lossy().into_owned()));
    let (code, text) = get_with(
        addr,
        "/server/files/gcodes/a.gcode",
        "Origin: http://pi.local\r\nSec-Fetch-Site: cross-site\r\n",
    );
    assert_eq!(code, 200, "{text}");
    assert!(
        text.contains("Access-Control-Allow-Origin: http://pi.local"),
        "{text}"
    );
    assert!(text.ends_with("G28\n"), "{text:?}");
    // A missing file is still a clean refusal (nothing has been written).
    let (code, text) = get_with(addr, "/server/files/gcodes/nope.gcode", "");
    assert_eq!(code, 404, "{text}");
    shim.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Connections that say nothing hold their places for two seconds, not
/// ten, and no single address may take more than its share of them
/// (review finding 6: 64 silent connections shut the API out entirely,
/// the front end's emergency stop with it).
#[test]
fn silent_connections_do_not_keep_the_api_shut() {
    let (shim, addr) = shim_with(Options::default());
    // A few more than one address may hold, and well inside the
    // listener's own bound: the refusal must be the per-address one, so
    // the places beyond this address's share stay free for anyone else.
    let held: Vec<TcpStream> = (0..server::MAX_PER_PEER + 4)
        .map(|_| TcpStream::connect(addr).unwrap())
        .collect();
    let mut refused = None;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(20));
        let (code, body) = get_with(addr, "/server/info", "");
        if code == 503 {
            refused = Some(body);
            break;
        }
    }
    let body = refused.unwrap_or_else(|| {
        panic!(
            "the per-address bound should hold while {} sockets are open",
            server::MAX_PER_PEER + 4
        )
    });
    assert!(
        body.contains("from this address"),
        "one address, not the listener's own bound: {body}"
    );
    // And the places come back quickly: a connection that has sent
    // nothing is let go after `SILENT_TIMEOUT`, not after ten seconds.
    let at = Instant::now();
    let mut served = false;
    while at.elapsed() < Duration::from_secs(8) {
        if get_with(addr, "/server/info", "").0 == 200 {
            served = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        served,
        "silent connections still held every place after {:?}",
        at.elapsed()
    );
    assert!(
        at.elapsed() < Duration::from_secs(6),
        "it took {:?} for a place to come back",
        at.elapsed()
    );
    drop(held);
    shim.shutdown();
}

/// The per-address bound itself: one address cannot take more than its
/// share, and another address is unaffected (what a socket test on
/// loopback cannot show, since every peer there is `127.0.0.1`).
#[test]
fn one_address_cannot_take_every_place() {
    let peers = server::PeerLimit::new();
    let mine: std::net::IpAddr = "192.168.1.7".parse().unwrap();
    let other: std::net::IpAddr = "192.168.1.8".parse().unwrap();
    let held: Vec<_> = (0..server::MAX_PER_PEER)
        .map(|i| {
            peers
                .admit(mine, server::MAX_PER_PEER)
                .unwrap_or_else(|| panic!("connection {i} of its share"))
        })
        .collect();
    assert_eq!(peers.live(mine), server::MAX_PER_PEER);
    assert!(
        peers.admit(mine, server::MAX_PER_PEER).is_none(),
        "one more from the same address is refused"
    );
    assert!(
        peers.admit(other, server::MAX_PER_PEER).is_some(),
        "another address still gets in"
    );
    drop(held);
    assert_eq!(peers.live(mine), 0, "its places come back");
    assert!(peers.admit(mine, server::MAX_PER_PEER).is_some());
}

/// `--disable-web-auth` turns the Origin check off: a foreign page is
/// served with its origin echoed (and credentials allowed); without the
/// flag the same request is refused `403` (K-759).
#[test]
fn a_foreign_origin_is_served_only_without_web_auth() {
    let headers = "Origin: http://evil.test\r\n";
    let (shim, addr) = shim_with(Options::default());
    let (code, body) = get_with(addr, "/server/info", headers);
    assert_eq!(code, 403, "{body}");
    assert!(!body.contains("Access-Control-Allow-Origin"), "{body}");
    shim.shutdown();

    let (shim, addr) = shim_with(Options {
        disable_web_auth: true,
        ..Options::default()
    });
    let (code, body) = get_with(addr, "/server/info", headers);
    assert_eq!(code, 200, "{body}");
    let lower = body.to_ascii_lowercase();
    assert!(
        lower.contains("access-control-allow-origin: http://evil.test"),
        "{body}"
    );
    assert!(
        lower.contains("access-control-allow-credentials: true"),
        "{body}"
    );
    shim.shutdown();
}
