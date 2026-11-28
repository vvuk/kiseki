// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `--web`: a WebSocket feed and a static-file server on one port, for the
//! web UI (part 2). `GET /ws` upgrades to a WebSocket that gets the hello,
//! the history (snapshots oldest first, then the events) and then every
//! live record, one JSON text message per record (the tap's lines,
//! unchanged). Anything else is a file from the static directory
//! (`index.html` for `/`), or the built-in placeholder page.
//!
//! A client that does not keep up loses live records (a bounded queue per
//! client, dropped when full); a client whose writes block for
//! [`WRITE_TIMEOUT`] is disconnected.

use crate::history::History;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

/// Default listen address.
pub const DEFAULT_ADDR: &str = "127.0.0.1:8765";
/// Live records queued per client before they are dropped.
pub const CLIENT_QUEUE: usize = 256;
/// A blocked client write longer than this disconnects the client.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// The placeholder page served without a static directory.
pub const PLACEHOLDER: &str = include_str!("../web/index.html");

/// The live side: fans records out to the WebSocket clients.
#[derive(Clone, Default)]
pub struct Hub {
    clients: Arc<Mutex<Vec<SyncSender<Arc<str>>>>>,
}

impl Hub {
    /// Send one line to every client (dropped for a full one).
    pub fn broadcast(&self, line: &str) {
        let l: Arc<str> = line.into();
        if let Ok(mut c) = self.clients.lock() {
            c.retain(|tx| !matches!(tx.try_send(l.clone()), Err(TrySendError::Disconnected(_))));
        }
    }

    /// Connected WebSocket clients.
    pub fn clients(&self) -> usize {
        self.clients.lock().map_or(0, |c| c.len())
    }
}

/// Serve on `addr` until the process ends; returns the bound address.
pub fn serve(
    addr: &str,
    static_dir: Option<PathBuf>,
    history: Arc<Mutex<History>>,
    hub: Hub,
) -> std::io::Result<SocketAddr> {
    let l = TcpListener::bind(addr)?;
    let bound = l.local_addr()?;
    std::thread::Builder::new()
        .name("web".into())
        .spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let (dir, h, hub) = (static_dir.clone(), history.clone(), hub.clone());
                let _ = std::thread::Builder::new()
                    .name("web-conn".into())
                    .spawn(move || {
                        let _ = handle(s, dir.as_deref(), &h, &hub);
                    });
            }
        })?;
    Ok(bound)
}

fn handle(
    s: TcpStream,
    dir: Option<&Path>,
    history: &Mutex<History>,
    hub: &Hub,
) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(WRITE_TIMEOUT))?;
    // Look at the request line without consuming it (the WebSocket
    // handshake reads the request itself).
    let mut buf = [0u8; 2048];
    let mut n = 0;
    for _ in 0..50 {
        n = s.peek(&mut buf)?;
        if n == 0 || buf[..n].windows(2).any(|w| w == b"\r\n") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let head = String::from_utf8_lossy(&buf[..n]);
    let mut parts = head.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let path = path.split('?').next().unwrap_or("/");
    if path == "/ws" {
        return websocket(s, history, hub);
    }
    static_file(s, method, path, dir)
}

fn websocket(s: TcpStream, history: &Mutex<History>, hub: &Hub) -> std::io::Result<()> {
    let mut ws = tungstenite::accept(s.try_clone()?).map_err(std::io::Error::other)?;
    // Register before copying the history: a record arriving in between
    // is then sent twice at worst (clients key snapshots by `seq`), never
    // lost.
    let (tx, rx): (SyncSender<Arc<str>>, Receiver<Arc<str>>) = sync_channel(CLIENT_QUEUE);
    if let Ok(mut c) = hub.clients.lock() {
        c.push(tx);
    }
    let backlog: Vec<String> = history
        .lock()
        .map(|h| h.records().iter().map(|r| r.to_line()).collect())
        .unwrap_or_default();
    for l in backlog {
        ws.send(Message::text(l)).map_err(std::io::Error::other)?;
    }
    s.set_read_timeout(Some(Duration::from_millis(20)))?;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(l) => {
                ws.write(Message::text(l.as_ref()))
                    .map_err(std::io::Error::other)?;
                // Everything else queued, then one flush.
                while let Ok(l) = rx.try_recv() {
                    ws.write(Message::text(l.as_ref()))
                        .map_err(std::io::Error::other)?;
                }
                ws.flush().map_err(std::io::Error::other)?;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return Ok(()),
        }
        // Answer pings, notice a close.
        match ws.read() {
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// `path` under `dir`, refusing anything that climbs out.
fn resolve(dir: &Path, path: &str) -> Option<PathBuf> {
    let rel = Path::new(path.trim_start_matches('/'));
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let p = dir.join(rel);
    Some(if p.is_dir() { p.join("index.html") } else { p })
}

fn static_file(
    mut s: TcpStream,
    method: &str,
    path: &str,
    dir: Option<&Path>,
) -> std::io::Result<()> {
    // Consume the request (headers only: GET has no body here).
    let mut sink = [0u8; 4096];
    let _ = s.read(&mut sink);
    let reply = |s: &mut TcpStream, code: &str, ctype: &str, body: &[u8]| {
        let head = format!(
            "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes())?;
        if method != "HEAD" {
            s.write_all(body)?;
        }
        s.flush()
    };
    if method != "GET" && method != "HEAD" {
        return reply(
            &mut s,
            "405 Method Not Allowed",
            "text/plain",
            b"GET only\n",
        );
    }
    let Some(dir) = dir else {
        return if path == "/" || path == "/index.html" {
            reply(
                &mut s,
                "200 OK",
                "text/html; charset=utf-8",
                PLACEHOLDER.as_bytes(),
            )
        } else {
            reply(&mut s, "404 Not Found", "text/plain", b"not found\n")
        };
    };
    match resolve(dir, path).and_then(|p| std::fs::read(&p).ok().map(|b| (p, b))) {
        Some((p, b)) => reply(&mut s, "200 OK", content_type(&p), &b),
        None => reply(&mut s, "404 Not Found", "text/plain", b"not found\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_refuses_escapes() {
        let d = Path::new("/srv/web");
        assert_eq!(resolve(d, "/../etc/passwd"), None);
        assert_eq!(resolve(d, "/a/../../b"), None);
        assert_eq!(
            resolve(d, "/app.js"),
            Some(PathBuf::from("/srv/web/app.js"))
        );
    }
}
