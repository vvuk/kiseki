// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon's sockets, in real time: a Unix socket (one JSON message
//! per line, file mode 0600) and a TCP port that upgrades `/api/ws` to a
//! WebSocket (one message per text frame) and serves the web app's files
//! (`docs/daemon-proposal.md`, section 4).
//!
//! Threads here are plain OS threads: an acceptor per listener, a reader
//! and a writer per Unix connection, one thread per WebSocket. They never
//! take part in a virtual world and never touch the machine: requests go
//! to [`DaemonHandle::submit_text`], and what the core sends lands in the
//! connection's [`Outbox`], a bounded queue that never blocks the core
//! (a newer `state` replaces a queued one; a client more than
//! [`MAX_BACKLOG`] behind is disconnected).
//!
//! Access is local only: the Unix socket by its file mode, the TCP port
//! by binding loopback unless told otherwise. The WebSocket handshake
//! refuses an `Origin` that is not the daemon's own address or one
//! allowed on purpose: without that any web page open in a browser on the
//! same machine could drive the printer through the loopback port.
// Real sockets and real threads: the one module of this crate outside the
// clock (the core never blocks on anything here).
#![allow(clippy::disallowed_methods)]

use crate::core::{ClientId, DaemonHandle, Sink};
use kiseki_api::{Notification, ServerMessage, WS_PATH};
use kiseki_httpd::tungstenite::{self, Message};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Bytes a connection may have queued before it is disconnected.
pub const MAX_BACKLOG: usize = 1 << 20;
/// Longest request accepted, bytes.
pub const MAX_REQUEST: usize = 1 << 20;
/// How long a WebSocket connection waits for a frame before it looks at
/// its outbox again.
const WS_READ_POLL: Duration = Duration::from_millis(20);

/// The page served without a built web app.
pub const PLACEHOLDER: &str = "<!doctype html><meta charset=\"utf-8\"><title>Kiseki</title>\
<p>The Kiseki daemon is running. The web app is not built: run <code>npm ci &amp;&amp; npm run build</code> \
in <code>web/</code> (see <code>web/README.md</code>), or pass <code>--static DIR</code>.</p>";

#[derive(Default)]
struct OutState {
    /// (is a `state` notification, line).
    items: VecDeque<(bool, String)>,
    bytes: usize,
    dead: bool,
}

/// A connection's outbound queue.
#[derive(Default)]
pub struct Outbox {
    st: Mutex<OutState>,
    cv: Condvar,
}

impl Outbox {
    fn lock(&self) -> std::sync::MutexGuard<'_, OutState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Everything queued, waiting up to `wait` for the first message.
    /// `None`: the connection is to be closed.
    pub fn take(&self, wait: Duration) -> Option<Vec<String>> {
        let mut g = self.lock();
        if g.items.is_empty() && !g.dead && !wait.is_zero() {
            g = self
                .cv
                .wait_timeout(g, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if g.dead {
            return None;
        }
        g.bytes = 0;
        Some(g.items.drain(..).map(|(_, l)| l).collect())
    }

    /// Mark the connection closed (its writer ends).
    pub fn close(&self) {
        self.lock().dead = true;
        self.cv.notify_all();
    }

    /// Bytes queued.
    pub fn backlog(&self) -> usize {
        self.lock().bytes
    }
}

impl Sink for Outbox {
    fn send(&self, m: &Arc<ServerMessage>) {
        let line = m.to_line();
        let state = matches!(&**m, ServerMessage::Notification(Notification::State(_)));
        {
            let mut g = self.lock();
            if g.dead {
                return;
            }
            let queued = state
                .then(|| g.items.iter().position(|(s, _)| *s))
                .flatten();
            match queued {
                // Only the newest state document is worth sending.
                Some(i) => {
                    g.bytes = g.bytes - g.items[i].1.len() + line.len();
                    g.items[i].1 = line;
                }
                None => {
                    g.bytes += line.len();
                    g.items.push_back((state, line));
                }
            }
            if g.bytes > MAX_BACKLOG {
                g.dead = true;
                g.items.clear();
            }
        }
        self.cv.notify_all();
    }
}

/// Where to listen.
#[derive(Debug, Clone, Default)]
pub struct ServerOptions {
    /// The Unix socket (a stale one is replaced, anything else refused).
    pub unix: Option<PathBuf>,
    /// The TCP address (`ADDR:PORT`).
    pub tcp: Option<String>,
    /// Further origins a WebSocket may come from (`http://host:port`).
    pub allow_origins: Vec<String>,
    /// The built web app; `None`: a placeholder page.
    pub static_dir: Option<PathBuf>,
}

/// The running server. Dropping it removes the Unix socket (the threads
/// end with the process).
#[derive(Debug)]
pub struct Server {
    unix: Option<PathBuf>,
    tcp: Option<SocketAddr>,
}

impl Server {
    /// The bound TCP address.
    pub fn tcp_addr(&self) -> Option<SocketAddr> {
        self.tcp
    }

    /// The Unix socket.
    pub fn unix_path(&self) -> Option<&Path> {
        self.unix.as_deref()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(p) = self.unix.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Whether a TCP address is reachable from other machines.
pub fn is_exposed(addr: &SocketAddr) -> bool {
    !addr.ip().is_loopback()
}

/// The origins a browser page served by the daemon at `addr` has: the
/// address itself and, on loopback, the other spellings of it.
pub fn own_origins(addr: &SocketAddr) -> Vec<String> {
    let port = addr.port();
    let mut v = vec![format!("http://{addr}")];
    if addr.ip().is_loopback() {
        for h in ["localhost", "127.0.0.1", "[::1]"] {
            v.push(format!("http://{h}:{port}"));
        }
    }
    v.dedup();
    v
}

/// The Origin rule: no `Origin` header (not a browser; a browser always
/// sends one on a WebSocket handshake) or one of `allowed`, compared as
/// text. The `Host` header is not looked at: a hostile page can make it
/// equal its own origin (DNS rebinding).
pub fn origin_allowed(origin: Option<&str>, allowed: &[String]) -> bool {
    origin.is_none_or(|o| {
        let o = o.trim_end_matches('/');
        allowed
            .iter()
            .any(|a| a.trim_end_matches('/').eq_ignore_ascii_case(o))
    })
}

/// Bind and serve. Errors before anything is served (a taken address, a
/// path that is not a stale socket).
pub fn start(handle: &DaemonHandle, opts: ServerOptions) -> std::io::Result<Server> {
    let mut server = Server {
        unix: None,
        tcp: None,
    };
    if let Some(p) = &opts.unix {
        let l = bind_unix(p)?;
        server.unix = Some(p.clone());
        let h = handle.clone();
        std::thread::Builder::new()
            .name("api-unix".into())
            .spawn(move || {
                for s in l.incoming().map_while(Result::ok) {
                    let h = h.clone();
                    let _ = std::thread::Builder::new()
                        .name("api-unix-conn".into())
                        .spawn(move || unix_conn(&h, s));
                }
            })?;
    }
    if let Some(addr) = &opts.tcp {
        // The allowed origins need the bound port, which is only known
        // after the bind (port 0 in tests).
        let allowed: Arc<Mutex<Vec<String>>> = Arc::default();
        let (h, a, dir) = (handle.clone(), allowed.clone(), opts.static_dir.clone());
        let bound = kiseki_httpd::serve(addr, "api-http", move |s| {
            let allowed = a.lock().map(|g| g.clone()).unwrap_or_default();
            http_conn(&h, s, &allowed, dir.as_deref())
        })?;
        let mut origins = own_origins(&bound);
        origins.extend(opts.allow_origins.iter().cloned());
        if let Ok(mut g) = allowed.lock() {
            *g = origins;
        }
        server.tcp = Some(bound);
    }
    Ok(server)
}

/// Make `p` free for a Unix socket: only a socket nothing listens on is
/// removed; a regular file, a directory or a live daemon is left alone.
fn claim(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let md = match std::fs::symlink_metadata(p) {
        Ok(md) => md,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !md.file_type().is_socket() {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            format!(
                "{}: exists and is not a socket (left untouched)",
                p.display()
            ),
        ));
    }
    match UnixStream::connect(p) {
        Ok(_) => Err(std::io::Error::new(
            ErrorKind::AddrInUse,
            format!("{}: another daemon is listening", p.display()),
        )),
        Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) => {
            std::fs::remove_file(p)
        }
        Err(e) => Err(std::io::Error::new(
            e.kind(),
            format!(
                "{}: cannot tell if a daemon listens ({e}); left untouched",
                p.display()
            ),
        )),
    }
}

/// Bind the socket so that it is never reachable with a wider mode than
/// 0600: bound inside a new 0700 directory, set to 0600, then moved to its
/// place.
fn bind_unix(p: &Path) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    claim(p)?;
    let dir = p.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let tmp = dir.join("s");
    let r = UnixListener::bind(&tmp).and_then(|l| {
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, p)?;
        Ok(l)
    });
    let _ = std::fs::remove_dir_all(&dir);
    r
}

fn unix_conn(h: &DaemonHandle, s: UnixStream) {
    let out = Arc::new(Outbox::default());
    let id = h.connect(out.clone());
    let writer = s.try_clone().and_then(|mut w| {
        let _ = w.set_write_timeout(Some(kiseki_httpd::WRITE_TIMEOUT));
        let out = out.clone();
        std::thread::Builder::new()
            .name("api-unix-write".into())
            .spawn(move || {
                while let Some(lines) = out.take(Duration::from_millis(500)) {
                    let mut buf = String::new();
                    for l in lines {
                        buf.push_str(&l);
                        buf.push('\n');
                    }
                    if !buf.is_empty() && w.write_all(buf.as_bytes()).is_err() {
                        break;
                    }
                }
                out.close();
                // Ends the reader too.
                let _ = w.shutdown(std::net::Shutdown::Both);
            })
    });
    if writer.is_ok() {
        read_lines(h, id, &s);
    }
    h.disconnect(id);
    out.close();
    let _ = s.shutdown(std::net::Shutdown::Both);
}

/// Requests, one per line, until the connection ends. A line longer than
/// [`MAX_REQUEST`] ends it.
fn read_lines(h: &DaemonHandle, id: ClientId, s: &UnixStream) {
    let mut r = BufReader::new(s);
    loop {
        let mut line = Vec::new();
        match (&mut r)
            .take(MAX_REQUEST as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > MAX_REQUEST => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if !text.is_empty() {
            h.submit_text(id, text.to_string());
        }
    }
}

fn http_conn(
    h: &DaemonHandle,
    s: TcpStream,
    allowed: &[String],
    dir: Option<&Path>,
) -> std::io::Result<()> {
    let req = kiseki_httpd::Request::peek(&s)?;
    if req.path != WS_PATH {
        return kiseki_httpd::static_file(s, &req.method, &req.path, dir, PLACEHOLDER);
    }
    let mut ws = kiseki_httpd::accept_websocket(s.try_clone()?, |o| origin_allowed(o, allowed))?;
    s.set_read_timeout(Some(WS_READ_POLL))?;
    let out = Arc::new(Outbox::default());
    let id = h.connect(out.clone());
    let r = ws_loop(h, id, &mut ws, &out);
    h.disconnect(id);
    out.close();
    r
}

fn ws_loop(
    h: &DaemonHandle,
    id: ClientId,
    ws: &mut kiseki_httpd::WebSocket,
    out: &Outbox,
) -> std::io::Result<()> {
    loop {
        let Some(lines) = out.take(Duration::ZERO) else {
            let _ = ws.close(None);
            return Ok(());
        };
        if !lines.is_empty() {
            for l in lines {
                ws.write(Message::text(l)).map_err(std::io::Error::other)?;
            }
            ws.flush().map_err(std::io::Error::other)?;
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                if t.len() > MAX_REQUEST {
                    return Ok(());
                }
                h.submit_text(id, t.as_str().to_string());
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_api::{Event, Level, Response, StateDoc};

    fn state(t: f64) -> Arc<ServerMessage> {
        let doc: StateDoc = serde_json::from_value(serde_json::json!({
            "summary": "idle", "t_s": t,
            "config": {"ok": true, "file": "", "errors": []},
            "session": "up", "last_error": null, "machine": null,
            "heaters": [], "fans": [], "job": null, "last_job": null,
            "queue": {"running": null, "pending": 0}, "ext": {}
        }))
        .unwrap();
        Arc::new(ServerMessage::Notification(Notification::State(Box::new(
            doc,
        ))))
    }

    fn response(id: u64) -> Arc<ServerMessage> {
        Arc::new(ServerMessage::Response(Response {
            id: Some(id),
            result: Some(serde_json::json!({})),
            error: None,
        }))
    }

    #[test]
    fn origin_rule() {
        let own = own_origins(&"127.0.0.1:8780".parse().unwrap());
        assert!(origin_allowed(None, &own));
        for ok in [
            "http://127.0.0.1:8780",
            "http://localhost:8780",
            "http://LOCALHOST:8780/",
            "http://[::1]:8780",
        ] {
            assert!(origin_allowed(Some(ok), &own), "{ok}");
        }
        for bad in [
            "http://evil.example",
            "http://evil.example:8780",
            "http://127.0.0.1:8781",
            "https://127.0.0.1:8780",
            "http://localhost:5173",
            "null",
            "",
        ] {
            assert!(!origin_allowed(Some(bad), &own), "{bad}");
        }
        let mut more = own.clone();
        more.push("http://localhost:5173".into());
        assert!(origin_allowed(Some("http://localhost:5173"), &more));
        // A LAN bind allows only the address it was given.
        let lan = own_origins(&"192.168.1.20:8780".parse().unwrap());
        assert_eq!(lan, ["http://192.168.1.20:8780"]);
        assert!(is_exposed(&"192.168.1.20:8780".parse().unwrap()));
        assert!(!is_exposed(&"127.0.0.1:8780".parse().unwrap()));
    }

    /// A client that reads nothing costs the core nothing: sends never
    /// block, a newer state replaces the queued one, responses and events
    /// are kept in order, and past the bound the client is dropped.
    #[test]
    fn outbox_never_blocks_and_is_bounded() {
        let out = Outbox::default();
        out.send(&response(1));
        for i in 0..1000 {
            out.send(&state(f64::from(i)));
        }
        out.send(&response(2));
        let lines = out.take(Duration::ZERO).unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("\"id\":1"));
        assert!(lines[1].contains("\"t_s\":999.0"), "{}", lines[1]);
        assert!(lines[2].contains("\"id\":2"));
        assert_eq!(out.backlog(), 0);
        // Events are kept, so a dead reader runs into the bound.
        let ev = Arc::new(ServerMessage::Notification(Notification::Event(Event {
            seq: 1,
            t_s: 0.0,
            level: Level::Info,
            message: "x".repeat(1000),
        })));
        for _ in 0..2000 {
            out.send(&ev);
        }
        assert_eq!(out.take(Duration::ZERO), None);
    }
}
