// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon's sockets, in real time: a Unix socket (one JSON message
//! per line, file mode 0600) and a TCP port that upgrades `/api/ws` to a
//! WebSocket (one message per text frame) and serves the web app's files
//!.
//!
//! Threads here are plain OS threads: an acceptor per listener, a reader
//! and a writer per Unix connection, one thread per WebSocket. They never
//! take part in a virtual world and never touch the machine: requests go
//! to [`DaemonHandle::submit_text`], and what the core sends lands in the
//! connection's [`Outbox`], a bounded queue that never blocks the core
//! (a newer `state` replaces a queued one, a newer `objects` delta is
//! merged into a queued one; a client more than
//! [`MAX_BACKLOG`] behind is disconnected).
//!
//! Access: the Unix socket by its file mode (local, never a token); the
//! TCP port, which the daemon binds on every address by default (K-938),
//! by a token or password ([`crate::auth`]). The `Origin` rule
//! ([`any_origin`]): a port that requires a token allows every origin
//! unless `--allow-origin` restricts it; a port that requires none (a
//! loopback port without `--require-token`) refuses an `Origin` that is
//! not the address this very connection reached the daemon on, or one
//! allowed on purpose: without that any web page open in a browser on the
//! same machine could drive the printer through the loopback port.
//!
//! API tokens (module
//! [`crate::auth`]): on a TCP port bound to an address that is not
//! loopback, or with [`ServerOptions::require_token`], and not with
//! [`ServerOptions::disable_token`], every request under
//! `/api/` (but the slicers' two, below) needs a valid token, as `Authorization: Bearer TOKEN` or the
//! [`kiseki_api::TOKEN_COOKIE`] cookie a browser gets from `POST
//! /api/login`. Open without one: the web app's files and
//! [`kiseki_api::AUTH_PATH`], [`kiseki_api::LOGIN_PATH`],
//! [`kiseki_api::LOGOUT_PATH`]. Anything else answers a fixed `401` after
//! reading at most the request head: no WebSocket upgrade, no upload body.
//! The check runs once per connection, at its head; the messages of an
//! open WebSocket (an `estop` among them) are not checked again. A watcher
//! thread reads the token file again when it changes (looked at once a
//! second) or on [`crate::auth::Tokens::request_reload`] (SIGHUP), and
//! closes every connection opened with a token that is gone. Refusals are
//! logged at most once a minute, never with the value presented. A wrong
//! credential (login, Bearer, cookie, `/api/auth`) is slowed down by a
//! daemon-wide throttle (see [`REFUSAL_FREE`]); a valid one never is. The
//! Unix socket never needs a token.
//!
//! The monitor's feed (module
//! [`crate::monitor`]): with [`ServerOptions::feed`],
//! [`crate::monitor::WS_PATH`] and [`crate::monitor::HISTORY_PATH`] are
//! served by the feed on the connection's thread, under the same token
//! check as `/api/` and the Origin rule; `503` beyond the feed's bounds or
//! once it has failed. Without a feed (`--no-telemetry`) both answer `404`.
//! A revoked token and the shutdown close feed connections as any other.
//!
//! Uploads (slice 3a): `PUT /api/files/NAME` on the TCP port, under the
//! same `Origin` rule as the WebSocket, with a `Content-Length` of at most
//! [`kiseki_api::MAX_UPLOAD`]; written by [`crate::files::store`] on the
//! connection's thread (never on a core thread). Refused while `NAME` is
//! the running job's file.
//!
//! Slicers ([`octoprint`]): `GET /api/version` and `POST /api/files/local`
//! are the part of OctoPrint's protocol a slicer uploads and starts a print
//! with. Both are open without a token (user, 2026-12-24).
//!
//! Firmware (K-788, [`crate::firmware`]): `GET /api/firmware/request` and
//! `PUT /api/firmware/images` on the TCP port, behind the token like every
//! `/api/` path and under the uploads' `Origin` rule; the package's
//! `ks-fw` does the work as a child process ([`ServerOptions::firmware`]).
//!
//! [`Server::shutdown`] (and a drop) stops the acceptors, closes every
//! connection and joins every thread this module started.
//!
//! Bounds: [`MAX_CONNECTIONS`] connections at once over both listeners
//! (one more is refused: a `busy` error line on the Unix socket, `503` on
//! the TCP port), [`MAX_REQUEST`] bytes per request (checked before the
//! request is buffered), [`MAX_BACKLOG`] bytes queued per connection.
// Real sockets and real threads: the one module of this crate outside the
// clock (the core never blocks on anything here).
#![allow(clippy::disallowed_methods)]

use crate::auth::Tokens;
use crate::core::{ClientId, DaemonHandle, Sink};
use crate::monitor::{HISTORY_PATH as MONITOR_HISTORY_PATH, WS_PATH as MONITOR_WS_PATH};
use kiseki_api::{
    AUTH_PATH, ApiError, ErrorCode, FILES_PATH, FIRMWARE_IMAGES_PATH, FIRMWARE_REQUEST_PATH,
    LOGIN_PATH, LOGOUT_PATH, Level, Notification, OCTOPRINT_UPLOAD_PATH, OCTOPRINT_VERSION_PATH,
    ServerMessage, TOKEN_COOKIE, WS_PATH,
};
use kiseki_httpd::tungstenite::{self, Message};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Bytes a connection may have queued before it is disconnected.
pub const MAX_BACKLOG: usize = 1 << 20;
/// Longest request accepted, bytes.
pub const MAX_REQUEST: usize = 1 << 20;
/// Connections served at once, Unix socket and TCP port together (a
/// WebSocket costs one thread, a Unix connection two).
pub const MAX_CONNECTIONS: usize = 64;
/// How long a WebSocket connection waits for a frame before it looks at
/// its outbox again.
const WS_READ_POLL: Duration = Duration::from_millis(20);

/// The page served without a built web app.
pub const PLACEHOLDER: &str = "<!doctype html><meta charset=\"utf-8\"><title>Kiseki</title>\
<p>The Kiseki daemon is running. The web app is not built: run <code>npm ci &amp;&amp; npm run build</code> \
in <code>web/</code> (see <code>web/README.md</code>), or pass <code>--static DIR</code>.</p>";

/// What a queued line is, as far as replacing and merging go.
enum Tag {
    Other,
    Response,
    /// An `objects` delta: a newer one is merged into it, unless a
    /// response is queued after it (an answer never precedes the state it
    /// was given in, and the snapshot of an `objects.subscribe` answer
    /// must not be overtaken by a later delta).
    Objects(Box<kiseki_api::objects::ObjectsDelta>),
}

#[derive(Default)]
struct OutState {
    items: VecDeque<(Tag, String)>,
    bytes: usize,
    dead: bool,
    /// Nothing more will be queued: the writer ends once it is empty.
    finishing: bool,
    /// Responses queued so far (one per request).
    responses: u64,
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
        if g.dead || (g.finishing && g.items.is_empty()) {
            return None;
        }
        g.bytes = 0;
        Some(g.items.drain(..).map(|(_, l)| l).collect())
    }

    /// Mark the connection closed (its writer ends; what is queued is
    /// dropped).
    pub fn close(&self) {
        self.lock().dead = true;
        self.cv.notify_all();
    }

    /// Whether [`Outbox::close`] was called or the backlog bound passed.
    pub fn closed(&self) -> bool {
        self.lock().dead
    }

    /// Nothing more is coming: the writer sends what is queued and ends.
    pub fn finish(&self) {
        self.lock().finishing = true;
        self.cv.notify_all();
    }

    /// Wait until `n` responses have been queued or the connection is
    /// closed (a write failed, the backlog bound was passed).
    pub fn wait_responses(&self, n: u64) {
        let mut g = self.lock();
        while !g.dead && g.responses < n {
            g = self
                .cv
                .wait_timeout(g, Duration::from_millis(500))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// [`Outbox::wait_responses`], at most `limit`.
    pub fn wait_responses_for(&self, n: u64, limit: Duration) {
        let mut g = self.lock();
        let mut left = limit;
        while !g.dead && g.responses < n && !left.is_zero() {
            let step = left.min(Duration::from_millis(100));
            g = self
                .cv
                .wait_timeout(g, step)
                .unwrap_or_else(|e| e.into_inner())
                .0;
            left = left.saturating_sub(step);
        }
    }

    /// Bytes queued.
    pub fn backlog(&self) -> usize {
        self.lock().bytes
    }
}

impl Sink for Outbox {
    fn send(&self, m: &Arc<ServerMessage>) {
        // A closed connection costs nothing, even for a large message:
        // check `dead` before paying the serialisation below.
        if self.lock().dead {
            return;
        }
        let line = m.to_line();
        let tag = match &**m {
            ServerMessage::Notification(Notification::Objects(d)) => {
                Tag::Objects(Box::new(d.clone()))
            }
            ServerMessage::Response(_) => Tag::Response,
            _ => Tag::Other,
        };
        {
            let mut g = self.lock();
            if g.dead || g.finishing {
                return;
            }
            if matches!(tag, Tag::Response) {
                g.responses += 1;
            }
            let queued = match &tag {
                Tag::Objects(_) => {
                    // The last queued delta, if nothing but other
                    // notifications follow it.
                    let last = g
                        .items
                        .iter()
                        .rposition(|(t, _)| matches!(t, Tag::Objects(_)));
                    last.filter(|&i| {
                        !g.items
                            .iter()
                            .skip(i + 1)
                            .any(|(t, _)| matches!(t, Tag::Response))
                    })
                }
                _ => None,
            };
            match (queued, tag) {
                // Deltas merge: later values win, no change is lost.
                (Some(i), Tag::Objects(later)) => {
                    let merged = match &mut g.items[i].0 {
                        Tag::Objects(d) => {
                            d.absorb(*later);
                            ServerMessage::Notification(Notification::Objects((**d).clone()))
                                .to_line()
                        }
                        _ => line,
                    };
                    g.bytes = g.bytes - g.items[i].1.len() + merged.len();
                    g.items[i].1 = merged;
                }
                (_, tag) => {
                    g.bytes += line.len();
                    g.items.push_back((tag, line));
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

mod octoprint;

/// Where to listen.
#[derive(Debug, Clone, Default)]
pub struct ServerOptions {
    /// The Unix socket (a stale one is replaced, anything else refused).
    pub unix: Option<PathBuf>,
    /// The TCP address (`ADDR:PORT`).
    pub tcp: Option<String>,
    /// Further origins a WebSocket may come from (`http://host:port`); on
    /// a port that requires a token, the only ones beside the daemon's own
    /// addresses (empty there: every origin, [`any_origin`]).
    pub allow_origins: Vec<String>,
    /// The built web app; `None`: a placeholder page.
    pub static_dir: Option<PathBuf>,
    /// The API tokens (`None`: no token file; a port that needs a token
    /// then refuses to start).
    pub tokens: Option<Arc<Tokens>>,
    /// Require a token on a loopback port too (`--require-token`); a port
    /// bound to any other address always requires one.
    pub require_token: bool,
    /// Never require a token, on any address, and allow every origin
    /// (`--disable-web-auth`): the TCP port is open to anyone who
    /// can reach it, and to any page. Wins over `require_token`.
    pub disable_token: bool,
    /// The monitor's feed the TCP port serves; `None` (`--no-telemetry`,
    /// a one-shot): the monitor paths answer `404`.
    pub feed: Option<crate::monitor::Feed>,
    /// The firmware paths ([`crate::firmware`]); `None` (not a release
    /// package, a one-shot): they answer `404 unavailable`.
    pub firmware: Option<Arc<crate::firmware::Firmware>>,
}

/// The running server. [`Server::shutdown`] or a drop stops it: no new
/// connection is taken, every open one is closed, every thread joined, and
/// the Unix socket removed if it is still the one this server bound.
#[derive(Debug)]
pub struct Server {
    unix: Option<PathBuf>,
    /// Device and inode of the socket as bound.
    unix_id: Option<(u64, u64)>,
    tcp: Option<SocketAddr>,
    /// The TCP port needs a token.
    token_required: bool,
    tokens: Option<Arc<Tokens>>,
    limit: Arc<kiseki_httpd::Limit>,
    ctl: Arc<Ctl>,
    acceptors: Vec<JoinHandle<()>>,
    /// The firmware paths: told to kill a running child at shutdown.
    firmware: Option<Arc<crate::firmware::Firmware>>,
}

type Closer = Box<dyn Fn() + Send>;

#[derive(Default)]
struct CtlState {
    threads: Vec<JoinHandle<()>>,
    /// Each open connection's closer, with the name of the token it was
    /// opened with.
    closers: std::collections::BTreeMap<u64, (Option<String>, Closer)>,
    next: u64,
}

/// The threads and open connections of a server, for its shutdown.
#[derive(Default)]
struct Ctl {
    stop: AtomicBool,
    st: Mutex<CtlState>,
}

impl std::fmt::Debug for Ctl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctl")
            .field("stop", &self.stop.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Ctl {
    fn lock(&self) -> std::sync::MutexGuard<'_, CtlState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Spawn a connection thread; kept to be joined at shutdown (finished
    /// ones are let go here).
    fn spawn(&self, name: &str, f: impl FnOnce() + Send + 'static) {
        if let Ok(j) = std::thread::Builder::new().name(name.into()).spawn(f) {
            let mut g = self.lock();
            g.threads.retain(|t| !t.is_finished());
            g.threads.push(j);
        }
    }

    /// Register how to close a connection (its socket shut down, its
    /// outbox closed) until the returned guard drops. Registered after
    /// the shutdown began: closed at once.
    fn register(self: &Arc<Self>, close: Closer) -> Reg {
        self.register_named(close, None)
    }

    /// [`Ctl::register`] for a connection opened with token `name`
    /// ([`Ctl::close_named`] closes it).
    fn register_named(self: &Arc<Self>, close: Closer, name: Option<String>) -> Reg {
        let mut g = self.lock();
        if self.stopping() {
            drop(g);
            close();
            return Reg(self.clone(), None);
        }
        let id = g.next;
        g.next += 1;
        g.closers.insert(id, (name, close));
        Reg(self.clone(), Some(id))
    }

    /// Close every connection opened with one of the tokens `names`;
    /// returns how many.
    fn close_named(&self, names: &[String]) -> usize {
        let g = self.lock();
        let mut n = 0;
        for (name, close) in g.closers.values() {
            if name.as_ref().is_some_and(|x| names.contains(x)) {
                close();
                n += 1;
            }
        }
        n
    }
}

struct Reg(Arc<Ctl>, Option<u64>);

impl Drop for Reg {
    fn drop(&mut self) {
        if let Some(id) = self.1 {
            self.0.lock().closers.remove(&id);
        }
    }
}

/// A closer for a socket that can be cloned, and an optional outbox.
fn closer_tcp(s: &TcpStream, out: Option<Arc<Outbox>>) -> Closer {
    let c = s.try_clone().ok();
    Box::new(move || {
        if let Some(c) = &c {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
        if let Some(o) = &out {
            o.close();
        }
    })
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

    /// Whether the TCP port needs a token.
    pub fn token_required(&self) -> bool {
        self.token_required
    }

    /// Connections being served now.
    pub fn connections(&self) -> usize {
        self.limit.live()
    }

    /// Stop serving: the acceptors end, every open connection is closed
    /// (its socket shut down, its outbox closed) and every thread of this
    /// server is joined. Bounded by the connections' own timeouts (a
    /// static file write: [`kiseki_httpd::WRITE_TIMEOUT`]).
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if self.ctl.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(t) = &self.tokens {
            t.wake();
        }
        // A running `ks-fw` child is killed, not waited for.
        if let Some(fw) = &self.firmware {
            fw.stop();
        }
        // Wake the acceptors (each looks at `stop` after every accept).
        if let Some(p) = &self.unix {
            let _ = UnixStream::connect(p);
        }
        if let Some(a) = self.tcp {
            let ip = match a.ip() {
                std::net::IpAddr::V4(v) if v.is_unspecified() => {
                    std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                }
                std::net::IpAddr::V6(v) if v.is_unspecified() => {
                    std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
                }
                ip => ip,
            };
            let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, a.port()), WAKE_TIMEOUT);
        }
        for j in self.acceptors.drain(..) {
            let _ = j.join();
        }
        let (closers, threads) = {
            let mut g = self.ctl.lock();
            (
                std::mem::take(&mut g.closers),
                std::mem::take(&mut g.threads),
            )
        };
        for (_, c) in closers.values() {
            c();
        }
        drop(closers);
        for j in threads {
            let _ = j.join();
        }
    }
}

/// How long the shutdown's wake-up connection to the TCP acceptor may
/// take.
const WAKE_TIMEOUT: Duration = Duration::from_millis(500);

fn file_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p)
        .ok()
        .map(|m| (m.dev(), m.ino()))
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
        if let Some(p) = self.unix.take()
            && self.unix_id.is_some()
            && file_id(&p) == self.unix_id
        {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Whether a TCP address is reachable from other machines.
pub fn is_exposed(addr: &SocketAddr) -> bool {
    !addr.ip().is_loopback()
}

/// The origins a browser page has when it was served by the daemon
/// through the local address `addr` of a connection: the address itself
/// and, on loopback, the other spellings of it. An IPv4 connection to an
/// IPv6 wildcard socket counts as its IPv4 address.
pub fn own_origins(addr: &SocketAddr) -> Vec<String> {
    let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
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
/// text. `allowed` is [`own_origins`] of the address **this connection**
/// arrived on (so a daemon bound to a wildcard address serves its own page
/// through whichever of the machine's addresses the browser used) plus
/// the origins allowed on purpose.
///
/// Why this is safe against other sites: a page's origin is where the
/// browser loaded it from. An origin `http://<ip>:<port>` equal to the
/// address and port this connection reached is a page this daemon served.
/// A hostile page has its own origin; with DNS rebinding it reaches the
/// daemon under its own host name, which is never an address literal. The
/// `Host` header is not looked at (such a page makes it equal its
/// origin). A host name for the daemon (`printer.local`) or a forwarded
/// port is not known here and needs `--allow-origin` (where the rule
/// applies at all: [`any_origin`]).
pub fn origin_allowed(origin: Option<&str>, allowed: &[String]) -> bool {
    origin.is_none_or(|o| {
        let o = o.trim_end_matches('/');
        allowed
            .iter()
            .any(|a| a.trim_end_matches('/').eq_ignore_ascii_case(o))
    })
}

/// Whether a TCP port allows every `Origin` (user decision 2026-12-16,
/// K-938): with `--disable-web-auth`, and on a port that requires a token
/// or password unless `--allow-origin` restricts it (`allow_origins` not
/// empty: only those and [`own_origins`]). A port that requires none (a
/// loopback port without `--require-token`) keeps the Origin rule: there
/// the rule is all that stops a page in a local browser from driving the
/// printer. On a port with a token, a cross-site page cannot use a login
/// the browser already has: the cookie is `SameSite=Strict`, and a page
/// cannot set `Authorization` on a WebSocket.
///
/// What this does **not** stop (risk accepted by the user, 2026-12-16,
/// `docs/decisions.md`): a page that reaches the daemon by DNS rebinding
/// is same-origin with itself; it can log in on its own with a password
/// it knows or guesses (the default "kiseki" in particular; refusals are
/// throttled to about one a second daemon-wide) and then drive the
/// printer. A page served by another service on the same host (other
/// port) is same-site and can ride the browser's cookie. Remedies: set
/// your own password; `--allow-origin` restricts the origins.
pub fn any_origin(token_required: bool, disable_token: bool, allow_origins: &[String]) -> bool {
    disable_token || (token_required && allow_origins.is_empty())
}

/// Bind and serve. Errors before anything is served (a taken address, a
/// path that is not a stale socket).
pub fn start(handle: &DaemonHandle, opts: ServerOptions) -> std::io::Result<Server> {
    let limit = kiseki_httpd::Limit::new(MAX_CONNECTIONS);
    let ctl = Arc::new(Ctl::default());
    let mut server = Server {
        unix: None,
        unix_id: None,
        tcp: None,
        token_required: false,
        tokens: opts.tokens.clone(),
        limit: limit.clone(),
        ctl: ctl.clone(),
        acceptors: Vec::new(),
        firmware: opts.firmware.clone(),
    };
    if let Some(p) = &opts.unix {
        let l = bind_unix(p)?;
        server.unix = Some(p.clone());
        server.unix_id = file_id(p);
        let h = handle.clone();
        let limit = limit.clone();
        let ctl = ctl.clone();
        let j = std::thread::Builder::new()
            .name("api-unix".into())
            .spawn(move || {
                let _guard = h.fatal_guard("api-unix");
                // A transient accept error (EMFILE/ENFILE, ECONNABORTED, a
                // pending network error) must not end the listener: back
                // off briefly, log once per kind, and keep accepting.
                // Kinds already logged (never reset: a kind that keeps coming
                // back between successful accepts is logged once).
                let mut said: Vec<ErrorKind> = Vec::new();
                for s in l.incoming() {
                    if ctl.stopping() {
                        break;
                    }
                    let s = match s {
                        Ok(s) => s,
                        Err(e) => {
                            if !said.contains(&e.kind()) {
                                said.push(e.kind());
                                h.note(
                                    Level::Error,
                                    format!("api-unix: accept failed ({e}); continuing"),
                                );
                            }
                            std::thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                    };
                    let Some(permit) = limit.admit() else {
                        // Served by the accept thread, short and bounded:
                        // an emergency stop is honoured, anything else
                        // refused, then closed.
                        overflow_conn(&h, s, limit.max());
                        continue;
                    };
                    let h = h.clone();
                    let c = ctl.clone();
                    ctl.spawn("api-unix-conn", move || {
                        let _guard = h.fatal_guard("api-unix-conn");
                        let _permit = permit;
                        unix_conn(&h, &c, s);
                    });
                }
            })?;
        server.acceptors.push(j);
    }
    if let Some(addr) = &opts.tcp {
        // On an error `server` is dropped: the socket bound above is
        // removed and its acceptor joined.
        let l = TcpListener::bind(addr)?;
        let bound = l.local_addr()?;
        server.tcp = Some(bound);
        // A port others can reach needs a token, and one to exist (unless
        // the token check is turned off).
        let required = !opts.disable_token && (opts.require_token || is_exposed(&bound));
        server.token_required = required;
        if required {
            let usable = match &opts.tokens {
                Some(t) => t.usable(),
                None => Err(crate::auth::no_tokens(None)),
            };
            if let Err(e) = usable {
                return Err(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    format!("{bound}: an API token or password is required here: {e}"),
                ));
            }
        }
        let auth = Arc::new(HttpAuth {
            tokens: opts.tokens.clone(),
            required,
            cookie: format!("{TOKEN_COOKIE}_{}", bound.port()),
            refusals: Refusals::default(),
            throttle: Throttle::default(),
            feed: opts.feed.clone(),
            any_origin: any_origin(required, opts.disable_token, &opts.allow_origins),
            firmware: opts.firmware.clone(),
            slicers: kiseki_httpd::Limit::new(octoprint::MAX_UPLOADS),
        });
        if let (true, Some(tokens)) = (required, &opts.tokens) {
            server
                .acceptors
                .push(spawn_token_watch(handle, &ctl, tokens.clone(), bound)?);
        }
        let (h, dir) = (handle.clone(), opts.static_dir.clone());
        let extra = Arc::new(opts.allow_origins.clone());
        let ctl = ctl.clone();
        let j = std::thread::Builder::new()
            .name("api-http".into())
            .spawn(move || {
                let _guard = h.fatal_guard("api-http");
                // Kinds already logged (never reset: a kind that keeps coming
                // back between successful accepts is logged once).
                let mut said: Vec<ErrorKind> = Vec::new();
                for s in l.incoming() {
                    if ctl.stopping() {
                        break;
                    }
                    let s = match s {
                        Ok(s) => s,
                        Err(e) => {
                            if !said.contains(&e.kind()) {
                                said.push(e.kind());
                                h.note(
                                    Level::Error,
                                    format!("api-http: accept failed ({e}); continuing"),
                                );
                            }
                            std::thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                    };
                    let Some(permit) = limit.admit() else {
                        // Short and bounded: this is the accept thread.
                        let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
                        let _ = s.set_write_timeout(Some(Duration::from_millis(100)));
                        // A total budget, not only the per-read timeout: a
                        // client trickling its head cannot hold this thread.
                        let mut m = s;
                        kiseki_httpd::consume_request(&mut m, Duration::from_millis(100));
                        let body = format!("too many connections ({})\n", limit.max());
                        let _ = kiseki_httpd::reply(
                            &mut m,
                            "GET",
                            "503 Service Unavailable",
                            "text/plain",
                            body.as_bytes(),
                        );
                        continue;
                    };
                    let (h, dir, extra, c) = (h.clone(), dir.clone(), extra.clone(), ctl.clone());
                    let auth = auth.clone();
                    ctl.spawn("api-http-conn", move || {
                        let _guard = h.fatal_guard("api-http-conn");
                        let _permit = permit;
                        let _ = s
                            .set_read_timeout(Some(kiseki_httpd::REQUEST_TIMEOUT))
                            .and_then(|()| s.set_write_timeout(Some(kiseki_httpd::WRITE_TIMEOUT)))
                            .and_then(|()| http_conn(&h, &c, s, &extra, dir.as_deref(), &auth));
                    });
                }
            })?;
        server.acceptors.push(j);
    }
    Ok(server)
}

/// How long a Unix connection beyond [`MAX_CONNECTIONS`] has, from its
/// accept, to send its whole first request: a total deadline, not a
/// per-read timeout, so a client that trickles bytes cannot hold the
/// accept thread (DECIDED 2026-11-30).
pub const OVERFLOW_READ: Duration = Duration::from_millis(250);
/// Longest first request read from such a connection, bytes (an `estop`
/// request is a few dozen); a longer one is answered `busy`.
pub const OVERFLOW_MAX_REQUEST: usize = 4096;
/// Longest wait for the answer to an `estop` sent over such a connection
/// (the stop itself is bounded well below this).
const OVERFLOW_ESTOP_WAIT: Duration = Duration::from_secs(5);

/// A Unix connection beyond [`MAX_CONNECTIONS`], on the accept thread: it
/// gets the hello and may send ONE request of at most
/// [`OVERFLOW_MAX_REQUEST`] bytes, complete within [`OVERFLOW_READ`] of
/// the accept. An `estop` (or `M112`) is honoured and answered as usual (so idle
/// connections can never keep a new client from stopping the printer,
/// DECIDED 2026-11-30); anything else, or nothing, is answered `busy`
/// ("too many connections"). Then the connection is closed. Bounded: the
/// read deadline, one stop (its halt), and 100 ms per write.
fn overflow_conn(h: &DaemonHandle, mut s: UnixStream, max: usize) {
    let deadline = std::time::Instant::now() + OVERFLOW_READ;
    let _ = s.set_write_timeout(Some(Duration::from_millis(100)));
    let out = Arc::new(Outbox::default());
    let id = h.connect(out.clone());
    let flush = |s: &mut UnixStream| {
        let mut buf = String::new();
        for l in out.take(Duration::ZERO).unwrap_or_default() {
            buf.push_str(&l);
            buf.push('\n');
        }
        s.write_all(buf.as_bytes())
    };
    let mut line = Vec::new();
    let got = flush(&mut s).is_ok() && read_line_by(&mut s, deadline, &mut line);
    let text = String::from_utf8_lossy(&line);
    match kiseki_api::parse_request(text.trim()) {
        Ok((_, call)) if got && call.is_estop() => {
            h.submit_text(id, text.trim().to_string());
            out.wait_responses_for(1, OVERFLOW_ESTOP_WAIT);
            let _ = flush(&mut s);
        }
        r => {
            let rid = match r {
                Ok((rid, _)) => Some(rid),
                Err((rid, _)) => rid,
            };
            let _ = s.write_all(too_many(rid, max).as_bytes());
        }
    }
    h.disconnect(id);
    out.close();
    let _ = s.shutdown(std::net::Shutdown::Both);
}

/// Read one line (without its newline) into `line`, all of it before
/// `deadline` and at most [`OVERFLOW_MAX_REQUEST`] bytes. `true` when a
/// complete line arrived, or the client ended its sending side after a
/// non-empty one.
fn read_line_by(s: &mut UnixStream, deadline: std::time::Instant, line: &mut Vec<u8>) -> bool {
    let mut buf = [0u8; 512];
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        // A zero read timeout means "block forever": never pass it.
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            return false;
        }
        match s.read(&mut buf) {
            Ok(0) => return !line.is_empty(),
            Ok(n) => {
                if let Some(i) = buf[..n].iter().position(|&b| b == b'\n') {
                    line.extend_from_slice(&buf[..i]);
                    return line.len() <= OVERFLOW_MAX_REQUEST;
                }
                line.extend_from_slice(&buf[..n]);
                if line.len() > OVERFLOW_MAX_REQUEST {
                    return false;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

/// The line a Unix connection beyond [`MAX_CONNECTIONS`] is answered with
/// (to its request `id`, if it sent one).
fn too_many(id: Option<u64>, max: usize) -> String {
    let mut l = ServerMessage::Response(kiseki_api::Response {
        id,
        result: None,
        error: Some(kiseki_api::ApiError::new(
            kiseki_api::ErrorCode::Busy,
            format!("too many connections ({max})"),
        )),
        seq: None,
    })
    .to_line();
    l.push('\n');
    l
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
/// 0600: bound inside a new 0700 directory beside its place (a short name,
/// so the temporary path is not longer than the final one unless that is
/// shorter than about ten characters), set to 0600, then linked into its
/// place. The link fails if something took the place since [`claim`]
/// looked (another daemon starting at the same moment): nothing is
/// replaced silently.
fn bind_unix(p: &Path) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    claim(p)?;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = p.with_file_name(format!(".k{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let tmp = dir.join("s");
    let r = UnixListener::bind(&tmp).and_then(|l| {
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::hard_link(&tmp, p).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("{}: taken while this daemon started ({e})", p.display()),
            )
        })?;
        Ok(l)
    });
    let _ = std::fs::remove_dir_all(&dir);
    r
}

fn unix_conn(h: &DaemonHandle, ctl: &Arc<Ctl>, s: UnixStream) {
    let out = Arc::new(Outbox::default());
    let _reg = {
        let (c, o) = (s.try_clone().ok(), out.clone());
        ctl.register(Box::new(move || {
            if let Some(c) = &c {
                let _ = c.shutdown(std::net::Shutdown::Both);
            }
            o.close();
        }))
    };
    let id = h.connect(out.clone());
    let writer = s.try_clone().and_then(|mut w| {
        let _ = w.set_write_timeout(Some(kiseki_httpd::WRITE_TIMEOUT));
        let out = out.clone();
        let guard = h.fatal_guard("api-unix-write");
        std::thread::Builder::new()
            .name("api-unix-write".into())
            .spawn(move || {
                let _guard = guard;
                while let Some(lines) = out.take(Duration::from_millis(500)) {
                    let mut buf = String::new();
                    for l in lines {
                        buf.push_str(&l);
                        buf.push('\n');
                    }
                    if !buf.is_empty() && w.write_all(buf.as_bytes()).is_err() {
                        // The client is gone, or does not read.
                        out.close();
                        break;
                    }
                }
                if out.closed() {
                    // Closed, not finished (a failed write, the backlog
                    // bound): ends the reader too.
                    let _ = w.shutdown(std::net::Shutdown::Both);
                }
            })
    });
    if let Ok(writer) = writer {
        if let Some(requests) = read_lines(h, id, &s) {
            // The client closed its sending side. It may still be reading
            // (`echo request | nc -U socket`): every request is answered
            // exactly once, so wait for those answers; a client that is
            // gone altogether ends the wait at the first failed write.
            out.wait_responses(requests);
        }
        h.disconnect(id);
        out.finish();
        let _ = writer.join();
    } else {
        h.disconnect(id);
    }
    out.close();
    let _ = s.shutdown(std::net::Shutdown::Both);
}

/// Requests, one per line, until the connection ends. `Some(n)`: the
/// client ended its sending side after `n` requests; `None`: a read error
/// or a line longer than [`MAX_REQUEST`], which ends the connection at
/// once.
fn read_lines(h: &DaemonHandle, id: ClientId, s: &UnixStream) -> Option<u64> {
    let mut r = BufReader::new(s);
    let mut requests = 0;
    loop {
        let mut line = Vec::new();
        match (&mut r)
            .take(MAX_REQUEST as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => return Some(requests),
            Err(_) => return None,
            Ok(_) if line.len() > MAX_REQUEST => return None,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if !text.is_empty() {
            requests += 1;
            h.submit_text(id, text.to_string());
        }
    }
}

/// The token rule of a TCP port.
struct HttpAuth {
    tokens: Option<Arc<Tokens>>,
    /// Every `/api/` request needs a valid token.
    required: bool,
    /// The cookie's name: [`TOKEN_COOKIE`] and the bound port, so two
    /// daemons on one host do not overwrite each other's cookie (a browser
    /// scopes a cookie by host, not port).
    cookie: String,
    refusals: Refusals,
    /// Slows refused credentials down.
    throttle: Throttle,
    /// The monitor's feed (`None`: its paths answer `404`).
    feed: Option<crate::monitor::Feed>,
    /// Every origin is allowed ([`any_origin`]).
    any_origin: bool,
    /// The firmware paths (`None`: `404 unavailable`).
    firmware: Option<Arc<crate::firmware::Firmware>>,
    /// The slicers' uploads served at once.
    slicers: Arc<kiseki_httpd::Limit>,
}

impl HttpAuth {
    /// The credential `head` carries (`Authorization: Bearer` first, then
    /// the cookie).
    fn presented<'a>(&self, head: &'a kiseki_httpd::PeekedHead) -> Option<&'a str> {
        head.bearer().or_else(|| head.cookie(&self.cookie))
    }

    /// The name of the valid token `head` carries, unthrottled: only for a
    /// credential already found valid by [`HttpAuth::verify`].
    fn name(&self, head: &kiseki_httpd::PeekedHead) -> Option<String> {
        self.tokens.as_ref()?.check(self.presented(head)?)
    }

    /// Check `presented` under the [`Throttle`]: a valid credential
    /// answers at once, a refused one after its wait.
    fn verify(&self, ctl: &Ctl, presented: Option<&str>) -> Verdict {
        let (Some(t), Some(p)) = (self.tokens.as_ref(), presented) else {
            return Verdict::Absent;
        };
        let reserved = match self.throttle.admit(Instant::now()) {
            Admit::Busy => return Verdict::Busy,
            Admit::Reserved => true,
            Admit::Free => false,
        };
        if let Some(n) = t.check(p) {
            if reserved {
                self.throttle.release();
            }
            return Verdict::Valid(n);
        }
        let (wait, holds) = self.throttle.refuse(Instant::now(), reserved);
        pause(ctl, wait);
        if holds {
            self.throttle.release();
        }
        Verdict::Refused
    }
}

/// How often a refused token is logged at most.
pub const REFUSAL_NOTE_EVERY: Duration = Duration::from_secs(60);

/// Refused requests, for a log line at most every [`REFUSAL_NOTE_EVERY`].
#[derive(Default)]
struct Refusals {
    st: Mutex<(Option<std::time::Instant>, u64)>,
}

impl Refusals {
    /// Count one refusal from `peer`; log when the last note is old enough
    /// (never the value presented).
    fn note(&self, h: &DaemonHandle, peer: Option<SocketAddr>, what: &str) {
        let mut g = self.st.lock().unwrap_or_else(|e| e.into_inner());
        g.1 += 1;
        let now = std::time::Instant::now();
        if g.0
            .is_some_and(|t| now.duration_since(t) < REFUSAL_NOTE_EVERY)
        {
            return;
        }
        let n = std::mem::take(&mut g.1);
        g.0 = Some(now);
        drop(g);
        let from = peer.map_or_else(|| "?".to_string(), |p| p.to_string());
        h.note(
            Level::Warn,
            format!(
                "api: refused {what} from {from} ({n} refused since the last note; at most one note a minute)"
            ),
        );
    }
}

/// Refused credentials answered at once from a rested state, before the
/// throttle slows them down.
pub const REFUSAL_FREE: u32 = 10;
/// After [`REFUSAL_FREE`] refusals in a row, one refused credential is
/// answered per this time (daemon-wide, every peer together).
pub const REFUSAL_EVERY: Duration = Duration::from_secs(1);
/// Connections at most waiting for their slowed-down `401`; one more
/// credential while they wait is answered `429` without being checked, so
/// the waits hold few connection places and the guessing rate stays at
/// about one per [`REFUSAL_EVERY`]. A `429` to a request whose body is
/// unread keeps its own place a little longer ([`end_refusal`]).
pub const MAX_REFUSED_WAITING: usize = 8;

/// The throttle of refused credentials (review K-920 finding 1: a
/// password, unlike a 256-bit token, can be guessed online). A valid
/// credential is checked first and never waits; a refused one waits for
/// its turn (a token bucket of [`REFUSAL_FREE`] refusals refilled one per
/// [`REFUSAL_EVERY`]) before its `401`. While [`MAX_REFUSED_WAITING`]
/// connections wait, every further credential is answered `429` unchecked
/// (a valid one too: the price of a guessing attack in progress). A request
/// without any credential is not a guess and is never slowed.
#[derive(Default)]
struct Throttle {
    st: Mutex<ThrottleState>,
}

#[derive(Default)]
struct ThrottleState {
    /// When the refusals so far will have been paid off at one per
    /// [`REFUSAL_EVERY`] (`None`: rested).
    due: Option<Instant>,
    /// Connections holding a place: waiting for their `401`, or reserved
    /// by [`Throttle::admit`] while their credential is checked.
    waiting: usize,
}

/// [`Throttle::admit`]'s answer.
#[derive(Debug, PartialEq, Eq)]
enum Admit {
    /// Check the credential; a refusal now would not wait.
    Free,
    /// Check it; a place is held (give it back with [`Throttle::release`]).
    Reserved,
    /// Too many wait already: answer `429` without a check.
    Busy,
}

impl Throttle {
    fn lock(&self) -> std::sync::MutexGuard<'_, ThrottleState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The burst: what the refusals so far may run ahead of `now` before
    /// one waits.
    fn burst() -> Duration {
        REFUSAL_EVERY * REFUSAL_FREE
    }

    /// Before a credential is checked at `now`.
    fn admit(&self, now: Instant) -> Admit {
        let mut g = self.lock();
        let ahead = g
            .due
            .map_or(Duration::ZERO, |d| d.saturating_duration_since(now));
        if ahead + REFUSAL_EVERY <= Self::burst() {
            return Admit::Free;
        }
        if g.waiting >= MAX_REFUSED_WAITING {
            return Admit::Busy;
        }
        g.waiting += 1;
        Admit::Reserved
    }

    /// Give back a place.
    fn release(&self) {
        let mut g = self.lock();
        g.waiting = g.waiting.saturating_sub(1);
    }

    /// A credential refused at `now` (`reserved`: [`Throttle::admit`] held
    /// a place for it): how long it waits before its `401`, and whether it
    /// holds a place to [`Throttle::release`] after.
    fn refuse(&self, now: Instant, reserved: bool) -> (Duration, bool) {
        let mut g = self.lock();
        let due = g.due.map_or(now, |d| d.max(now)) + REFUSAL_EVERY;
        g.due = Some(due);
        let wait = due
            .saturating_duration_since(now)
            .saturating_sub(Self::burst());
        if !reserved && !wait.is_zero() {
            g.waiting += 1;
            return (wait, true);
        }
        (wait, reserved)
    }
}

/// [`HttpAuth::verify`]'s answer.
enum Verdict {
    /// A valid credential: the token's name.
    Valid(String),
    /// No credential presented (or no token store).
    Absent,
    /// A credential that is not valid (its wait is over).
    Refused,
    /// Not checked: too many refused credentials wait ([`Throttle`]).
    Busy,
}

/// The body of a `429` of the [`Throttle`].
const BUSY_BODY: &[u8] = br#"{"code":"busy","message":"too many wrong tokens or passwords were tried: wait a few seconds and try again","summary":null}"#;

/// Whether a request with these headers has a body.
fn has_body(content_length: Option<&str>, transfer_encoding: Option<&str>) -> bool {
    transfer_encoding.is_some() || content_length.is_some_and(|v| v != "0")
}

/// Whether a refused request may still send something: it declares a body,
/// or its head is not complete.
fn may_send_more(head: &kiseki_httpd::PeekedHead) -> bool {
    !head.complete || has_body(head.get("content-length"), head.get("transfer-encoding"))
}

/// End a connection after a refusal. With `unread` input to come it is
/// read and dropped first, which holds the connection's place for up to
/// [`kiseki_httpd::DRAIN_WITHIN`] when the client does not close; without,
/// the place is free at once.
fn end_refusal(s: &mut TcpStream, unread: bool) {
    if unread {
        kiseki_httpd::end_refused(s);
    } else {
        let _ = s.shutdown(std::net::Shutdown::Write);
    }
}

/// `429` for a credential the [`Throttle`] did not check, after reading
/// at most the request head.
fn throttled(
    mut s: TcpStream,
    head: &kiseki_httpd::PeekedHead,
    left: Duration,
) -> std::io::Result<()> {
    let within = set_head_timeout(&s, left);
    kiseki_httpd::consume_request(&mut s, within);
    reply_busy(&mut s, &head.request.method, may_send_more(head))
}

/// The `429` of the [`Throttle`], then the connection's end.
fn reply_busy(s: &mut TcpStream, method: &str, unread: bool) -> std::io::Result<()> {
    let r = kiseki_httpd::reply_with(
        s,
        method,
        "429 Too Many Requests",
        "application/json",
        kiseki_httpd::NO_STORE,
        &[("Retry-After", "2")],
        BUSY_BODY,
    );
    end_refusal(s, unread);
    r
}

/// Sleep `d`, in short steps, returning early when the server stops.
fn pause(ctl: &Ctl, d: Duration) {
    let end = Instant::now() + d;
    while !ctl.stopping() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// The body of every `401`.
const UNAUTHORIZED_BODY: &[u8] = br#"{"code":"unauthorized","message":"an API token or password is needed: log in (POST /api/login) or send Authorization: Bearer TOKEN","summary":null}"#;
/// How long the request head may take to arrive in full before the
/// connection is judged on what came.
const HEAD_WAIT: Duration = Duration::from_secs(2);
/// Longest login body, bytes.
pub const MAX_LOGIN_BODY: u64 = 1024;
/// The cookie's lifetime, seconds (a year).
const COOKIE_MAX_AGE: u32 = 31_536_000;

/// The least time a head read may still take after the peek: a zero read
/// timeout would mean "no timeout" to the kernel.
const MIN_HEAD_READ: Duration = Duration::from_millis(10);

/// Bound the rest of a head read to what is left of [`HEAD_WAIT`]: a
/// silent or trickling client cannot hold the connection past the budget
/// (the socket's own 5 s timeout would otherwise apply to the read).
fn set_head_timeout(s: &TcpStream, left: Duration) -> Duration {
    let left = left.max(MIN_HEAD_READ);
    let _ = s.set_read_timeout(Some(left));
    left
}

/// `401`, after reading at most the request head (no body).
fn unauthorized(
    mut s: TcpStream,
    head: &kiseki_httpd::PeekedHead,
    left: Duration,
) -> std::io::Result<()> {
    let within = set_head_timeout(&s, left);
    kiseki_httpd::consume_request(&mut s, within);
    let r = kiseki_httpd::reply_with(
        &mut s,
        &head.request.method,
        "401 Unauthorized",
        "application/json",
        kiseki_httpd::NO_STORE,
        &[("WWW-Authenticate", "Bearer realm=\"kiseki\"")],
        UNAUTHORIZED_BODY,
    );
    end_refusal(&mut s, may_send_more(head));
    r
}

/// One line to the daemon's stderr (the journal under systemd). Never
/// panics on a closed pipe.
fn errln(args: std::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "{args}");
}

/// The watcher of the token file: reads it again when it changes (looked
/// at every [`crate::auth::POLL`]) or when a reload is asked for, logs the
/// change, and closes the connections of every token that is gone.
fn spawn_token_watch(
    h: &DaemonHandle,
    ctl: &Arc<Ctl>,
    tokens: Arc<Tokens>,
    bound: SocketAddr,
) -> std::io::Result<JoinHandle<()>> {
    let (h, ctl) = (h.clone(), ctl.clone());
    std::thread::Builder::new()
        .name("api-tokens".into())
        .spawn(move || {
            let _guard = h.fatal_guard("api-tokens");
            while !ctl.stopping() {
                let forced = tokens.wait(crate::auth::POLL);
                if ctl.stopping() {
                    break;
                }
                let Some(c) = tokens.refresh(forced) else {
                    continue;
                };
                let closed = ctl.close_named(&c.removed);
                let gone = if c.removed.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; no longer valid: {} ({closed} connections closed)",
                        c.removed.join(", ")
                    )
                };
                match &c.error {
                    Some(e) => {
                        // The people who need to see this are logged out of
                        // the web page (the only place events show), so it
                        // also goes to stderr once per change.
                        errln(format_args!("ks-printer: api tokens: {e}{gone}"));
                        h.note(Level::Error, format!("api tokens: {e}{gone}"));
                    }
                    None => h.note(Level::Info, format!("api tokens: {} usable{gone}", c.count)),
                }
                if c.default_password {
                    // A reload brought the default password back.
                    let w = crate::auth::default_password_warning(&bound.to_string(), false);
                    errln(format_args!("ks-printer: {w}"));
                    h.note(Level::Warn, w);
                }
            }
        })
}

fn http_conn(
    h: &DaemonHandle,
    ctl: &Arc<Ctl>,
    s: TcpStream,
    extra_origins: &[String],
    dir: Option<&Path>,
    auth: &HttpAuth,
) -> std::io::Result<()> {
    let _reg = ctl.register(closer_tcp(&s, None));
    let t0 = Instant::now();
    let head = kiseki_httpd::PeekedHead::peek(&s, HEAD_WAIT)?;
    // One deadline for the whole head read: what the peek used is taken
    // off what the rest of the head may wait for, so a refused or
    // incomplete request is answered within the head wait. It frees its
    // connection place then, or up to `DRAIN_WITHIN` later when more of
    // the request may come.
    let left = HEAD_WAIT.saturating_sub(t0.elapsed());
    let req = &head.request;
    // The page this daemon serves has the origin of the address the
    // browser reached it on: this connection's local address.
    let mut allowed = own_origins(&s.local_addr()?);
    allowed.extend(extra_origins.iter().cloned());
    // A slicer's two paths need no token. For that reason they come before
    // `any_origin`: a page of another site must not start a print.
    match req.path.as_str() {
        OCTOPRINT_VERSION_PATH => return octoprint::version(s, &req.method, left),
        OCTOPRINT_UPLOAD_PATH => {
            return octoprint::upload(h, ctl, s, &allowed, &auth.slicers, left);
        }
        _ => {}
    }
    // Every origin allowed (`--disable-web-auth`, or a port with a token
    // and no `--allow-origin`): the page may come from any name or
    // forwarded port the daemon is reached by.
    if auth.any_origin
        && let Some(o) = head.get("origin")
    {
        allowed.push(o.to_string());
    }
    match req.path.as_str() {
        AUTH_PATH => return auth_status(h, ctl, s, &head, auth, left),
        LOGIN_PATH => return login(h, ctl, s, &allowed, auth, left),
        LOGOUT_PATH => return logout(s, &allowed, &auth.cookie),
        _ => {}
    }
    // Every other `/api/` path, and the monitor's, needs a token where one
    // is required; the web app's files never do.
    let api = req.path.starts_with("/api/") || req.path.starts_with("/monitor/");
    let mut name = None;
    if api && auth.required {
        match auth.verify(ctl, auth.presented(&head)) {
            Verdict::Valid(n) => name = Some(n),
            Verdict::Busy => {
                auth.refusals.note(
                    h,
                    s.peer_addr().ok(),
                    "a request while wrong credentials are slowed down",
                );
                return throttled(s, &head, left);
            }
            Verdict::Absent | Verdict::Refused => {
                auth.refusals
                    .note(h, s.peer_addr().ok(), "a request without a valid API token");
                return unauthorized(s, &head, left);
            }
        }
    }
    // Tagged with the token's name, then checked once more: a reload
    // between the check above and the tag either sees this connection or
    // is seen here.
    let _reg_named = name
        .clone()
        .map(|n| ctl.register_named(closer_tcp(&s, None), Some(n)));
    if name.is_some() && auth.name(&head) != name {
        return unauthorized(s, &head, left);
    }
    if req.path == FIRMWARE_REQUEST_PATH || req.path == FIRMWARE_IMAGES_PATH {
        // A valid token on a port that needs none still names the sender.
        let who = name.clone().or_else(|| auth.name(&head));
        return firmware(h, s, &allowed, auth.firmware.as_deref(), who.as_deref());
    }
    if let Some(raw) = req.path.strip_prefix(FILES_PATH) {
        if req.method == "GET" || req.method == "HEAD" {
            let origin_ok = origin_allowed(head.get("origin"), &allowed);
            return download(h, s, origin_ok, raw, &req.method, left);
        }
        return upload(h, s, &allowed);
    }
    if req.path == MONITOR_WS_PATH || req.path == MONITOR_HISTORY_PATH {
        return monitor(s, &head, &allowed, auth.feed.as_ref(), left);
    }
    if req.path != WS_PATH {
        // The rest of the head read keeps the same deadline (a client that
        // sent nothing is not served for 5 s either).
        let _ = set_head_timeout(&s, left);
        return kiseki_httpd::static_file(s, &req.method, &req.path, dir, PLACEHOLDER);
    }
    let mut ws = kiseki_httpd::accept_websocket(s.try_clone()?, MAX_REQUEST, |o| {
        origin_allowed(o, &allowed)
    })?;
    s.set_read_timeout(Some(WS_READ_POLL))?;
    let out = Arc::new(Outbox::default());
    // The socket's closer is the named one above; this one adds the
    // outbox. Registered unnamed, so one socket is one connection in the
    // revocation log (the tag is what a revocation matches).
    let _reg_out = ctl.register(closer_tcp(&s, Some(out.clone())));
    let id = h.connect(out.clone());
    let r = ws_loop(h, id, &mut ws, &out);
    h.disconnect(id);
    out.close();
    r
}

/// A monitor path ([`crate::monitor`]): no feed `404`; the Origin rule
/// (a page of another site must not read the feed either), a complete
/// head, `GET` for the WebSocket; a place among the feed's bounds (`503`
/// when they are taken or the feed failed); then the feed serves the
/// connection, contained. The token was checked by the caller. Every
/// refusal reads at most the head, within what is left of the head wait.
fn monitor(
    s: TcpStream,
    head: &kiseki_httpd::PeekedHead,
    allowed: &[String],
    feed: Option<&crate::monitor::Feed>,
    left: Duration,
) -> std::io::Result<()> {
    let method = head.request.method.as_str();
    let refuse = |mut s: TcpStream, status: &str, code: ErrorCode, msg: String| {
        let within = set_head_timeout(&s, left);
        kiseki_httpd::consume_request(&mut s, within);
        let body = serde_json::to_vec(&ApiError::new(code, msg)).unwrap_or_default();
        let r = kiseki_httpd::reply(&mut s, method, status, "application/json", &body);
        let _ = s.shutdown(std::net::Shutdown::Write);
        r
    };
    let Some(feed) = feed else {
        return refuse(
            s,
            "404 Not Found",
            ErrorCode::NotFound,
            "telemetry is off (--no-telemetry)".into(),
        );
    };
    if !origin_allowed(head.get("origin"), allowed) {
        return refuse(
            s,
            "403 Forbidden",
            ErrorCode::Refused,
            "origin not allowed".into(),
        );
    }
    if !head.complete {
        return refuse(
            s,
            "400 Bad Request",
            ErrorCode::BadRequest,
            "incomplete or oversized request head".into(),
        );
    }
    let ws = head.request.path == MONITOR_WS_PATH;
    // A WebSocket handshake is a GET (RFC 6455 section 4.1); the range
    // answers GET and HEAD.
    if method != "GET" && (ws || method != "HEAD") {
        return refuse(
            s,
            "405 Method Not Allowed",
            ErrorCode::BadRequest,
            "GET only".into(),
        );
    }
    let _place = match feed.admit(&head.request.path) {
        Ok(p) => p,
        Err(r) => return refuse(s, r.status, r.code, r.message),
    };
    let q = head.request.query();
    if ws {
        feed.serve_websocket(s, &q)
    } else {
        // The rest of the head read keeps the same deadline.
        let _ = set_head_timeout(&s, left);
        feed.serve_range(s, method, &q)
    }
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
            // Longer than MAX_REQUEST never gets here: the read fails on
            // the frame header (`accept_websocket`'s limit).
            Ok(Message::Text(t)) => h.submit_text(id, t.as_str().to_string()),
            Ok(Message::Close(_)) => {
                kiseki_httpd::answer_close(ws);
                return Ok(());
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

/// Longest request head of an upload, bytes.
pub const MAX_UPLOAD_HEAD: usize = 16 * 1024;

/// A request head: the request line and the headers (names lower case).
struct Head {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Read the head (up to the blank line) of a request, at most
/// [`MAX_UPLOAD_HEAD`] bytes; the body stays in `r`. The method and path
/// come from the first line itself, never from a peek that may have seen
/// a line cut short (audit finding 17: a `PUT /api/files/a` whose
/// `.gcode` arrived late must not overwrite `a`).
fn read_head(r: &mut impl BufRead) -> Result<Head, ApiError> {
    let bad = |m: &str| ApiError::new(ErrorCode::BadRequest, m.to_string());
    let mut total = 0;
    let (mut method, mut path) = (String::new(), String::new());
    let mut headers = Vec::new();
    let mut first = true;
    loop {
        let mut line = Vec::new();
        let n = r
            .by_ref()
            .take((MAX_UPLOAD_HEAD - total) as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| ApiError::new(ErrorCode::Io, format!("request: {e}")))?;
        total += n;
        if n == 0 || total > MAX_UPLOAD_HEAD || !line.ends_with(b"\n") {
            return Err(bad("incomplete or oversized request head"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        if first {
            first = false;
            let mut parts = line.split_whitespace();
            method = parts.next().unwrap_or("").to_string();
            let p = parts.next().unwrap_or("/");
            path = p.split_once('?').map_or(p, |(q, _)| q).to_string();
            continue;
        }
        if line.is_empty() {
            return Ok(Head {
                method,
                path,
                headers,
            });
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err(bad("malformed header"));
        };
        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
}

/// The HTTP status of an API error code.
fn http_status(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::BadRequest | ErrorCode::UnknownMethod => "400 Bad Request",
        ErrorCode::State | ErrorCode::Busy | ErrorCode::Conflict => "409 Conflict",
        ErrorCode::NotFound | ErrorCode::Unavailable => "404 Not Found",
        ErrorCode::Timeout => "504 Gateway Timeout",
        ErrorCode::TooLarge => "413 Content Too Large",
        ErrorCode::Refused | ErrorCode::Forbidden => "403 Forbidden",
        ErrorCode::Unauthorized => "401 Unauthorized",
        ErrorCode::Fault | ErrorCode::Cancelled | ErrorCode::Io => "500 Internal Server Error",
    }
}

fn reply_error(s: &mut TcpStream, method: &str, e: &ApiError) -> std::io::Result<()> {
    let body = serde_json::to_vec(e).unwrap_or_default();
    kiseki_httpd::reply(s, method, http_status(e.code), "application/json", &body)
}

/// `GET /api/auth`: an [`kiseki_api::AuthStatus`] for this request.
fn auth_status(
    h: &DaemonHandle,
    ctl: &Ctl,
    mut s: TcpStream,
    head: &kiseki_httpd::PeekedHead,
    auth: &HttpAuth,
    left: Duration,
) -> std::io::Result<()> {
    let within = set_head_timeout(&s, left);
    kiseki_httpd::consume_request(&mut s, within);
    let method = head.request.method.as_str();
    if kiseki_httpd::refuse_non_get(&mut s, method)? {
        return Ok(());
    }
    // It tells whether a credential is valid: throttled as a login.
    let name = match auth.verify(ctl, auth.presented(head)) {
        Verdict::Valid(n) => Some(n),
        Verdict::Absent => None,
        Verdict::Refused => {
            auth.refusals.note(
                h,
                s.peer_addr().ok(),
                "an auth status with an unknown token",
            );
            None
        }
        Verdict::Busy => {
            auth.refusals.note(
                h,
                s.peer_addr().ok(),
                "a request while wrong credentials are slowed down",
            );
            return reply_busy(&mut s, method, may_send_more(head));
        }
    };
    let st = kiseki_api::AuthStatus {
        required: auth.required,
        ok: !auth.required || name.is_some(),
        name,
    };
    let body = serde_json::to_vec(&st).unwrap_or_default();
    kiseki_httpd::reply(&mut s, method, "200 OK", "application/json", &body)
}

/// `POST /api/login` with a [`kiseki_api::LoginRequest`] of at most
/// [`MAX_LOGIN_BODY`] bytes, under the Origin rule: a valid token answers
/// `204` with the cookie (`HttpOnly`, `SameSite=Strict`, `Path=/`, a year;
/// no `Secure`: there is no TLS), a wrong one `401`.
fn login(
    h: &DaemonHandle,
    ctl: &Ctl,
    mut s: TcpStream,
    allowed: &[String],
    auth: &HttpAuth,
    left: Duration,
) -> std::io::Result<()> {
    let left = set_head_timeout(&s, left);
    let mut r = BufReader::new(s.try_clone()?);
    let head = match read_head(&mut r) {
        Ok(hd) => hd,
        Err(e) => return reply_error(&mut s, "POST", &e),
    };
    let result = (|| {
        if head.method != "POST" {
            return Err(ApiError::new(ErrorCode::BadRequest, "log in with POST"));
        }
        if !origin_allowed(head.get("origin"), allowed) {
            return Err(ApiError::new(ErrorCode::Refused, "origin not allowed"));
        }
        let len: u64 = head
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, "a Content-Length is needed"))?;
        if len > MAX_LOGIN_BODY || head.get("transfer-encoding").is_some() {
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                format!("a login body is at most {MAX_LOGIN_BODY} bytes, with a Content-Length"),
            ));
        }
        let mut body = Vec::new();
        Deadline::new(&mut r, left)
            .take(len)
            .read_to_end(&mut body)
            .map_err(|e| ApiError::new(ErrorCode::Io, format!("request: {e}")))?;
        let req: kiseki_api::LoginRequest = serde_json::from_slice(&body).map_err(|_| {
            ApiError::new(ErrorCode::BadRequest, "the body is {\"token\": \"...\"}")
        })?;
        Ok(req.token)
    })();
    let token = match result {
        Ok(t) => t,
        Err(e) => {
            let r = reply_error(&mut s, &head.method, &e);
            let body = has_body(head.get("content-length"), head.get("transfer-encoding"));
            end_refusal(&mut s, body);
            return r;
        }
    };
    let peer = s.peer_addr().ok();
    let verdict = auth.verify(ctl, Some(&token));
    if let Verdict::Busy = verdict {
        auth.refusals
            .note(h, peer, "a login while wrong credentials are slowed down");
        // The body was read in full.
        return reply_busy(&mut s, "POST", false);
    }
    let Verdict::Valid(name) = verdict else {
        auth.refusals.note(h, peer, "a login with an unknown token");
        let r = kiseki_httpd::reply(
            &mut s,
            "POST",
            "401 Unauthorized",
            "application/json",
            UNAUTHORIZED_BODY,
        );
        end_refusal(&mut s, false);
        return r;
    };
    let from = peer.map_or_else(|| "?".to_string(), |p| p.ip().to_string());
    h.note(Level::Info, format!("token {name} logged in from {from}"));
    let cookie = format!(
        "{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={COOKIE_MAX_AGE}",
        auth.cookie
    );
    kiseki_httpd::reply_with(
        &mut s,
        "POST",
        "204 No Content",
        "text/plain",
        kiseki_httpd::NO_STORE,
        &[("Set-Cookie", &cookie)],
        b"",
    )
}

/// `POST /api/logout`, under the Origin rule: `204`, the cookie cleared.
fn logout(mut s: TcpStream, allowed: &[String], cookie: &str) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let head = match read_head(&mut r) {
        Ok(hd) => hd,
        Err(e) => return reply_error(&mut s, "POST", &e),
    };
    let refused = if head.method != "POST" {
        Some(ApiError::new(ErrorCode::BadRequest, "log out with POST"))
    } else if !origin_allowed(head.get("origin"), allowed) {
        Some(ApiError::new(ErrorCode::Refused, "origin not allowed"))
    } else {
        None
    };
    let r = match refused {
        Some(e) => reply_error(&mut s, &head.method, &e),
        None => kiseki_httpd::reply_with(
            &mut s,
            "POST",
            "204 No Content",
            "text/plain",
            kiseki_httpd::NO_STORE,
            &[(
                "Set-Cookie",
                &format!("{cookie}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
            )],
            b"",
        ),
    };
    let _ = s.shutdown(std::net::Shutdown::Write);
    r
}

/// The time an upload body may take: [`UPLOAD_TIME_BASE`] plus its length
/// at [`UPLOAD_MIN_RATE`]. Each read is also bounded by the HTTP request
/// timeout.
pub fn upload_deadline(len: u64) -> Duration {
    UPLOAD_TIME_BASE + Duration::from_secs(len / UPLOAD_MIN_RATE)
}

/// The fixed part of [`upload_deadline`] (impl).
pub const UPLOAD_TIME_BASE: Duration = Duration::from_secs(60);
/// The slowest upload rate taken, bytes per second (impl): 256 MiB get
/// about 45 minutes.
pub const UPLOAD_MIN_RATE: u64 = 100_000;

/// A reader that fails with `TimedOut` once its time is up.
struct Deadline<'a, R: Read> {
    inner: &'a mut R,
    end: std::time::Instant,
}

impl<'a, R: Read> Deadline<'a, R> {
    fn new(inner: &'a mut R, within: Duration) -> Self {
        Deadline {
            inner,
            end: std::time::Instant::now() + within,
        }
    }
}

impl<R: Read> Read for Deadline<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if std::time::Instant::now() >= self.end {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "the upload took longer than its time limit",
            ));
        }
        self.inner.read(buf)
    }
}

/// `GET /api/files/NAME` (and `HEAD`): the file of the G-code directory
/// as an attachment, streamed; the same `Origin` rule as the upload.
fn download(
    h: &DaemonHandle,
    mut s: TcpStream,
    origin_ok: bool,
    raw: &str,
    method: &str,
    left: Duration,
) -> std::io::Result<()> {
    let within = set_head_timeout(&s, left);
    kiseki_httpd::consume_request(&mut s, within);
    let opened = if origin_ok {
        crate::files::open_download(h.gcode_dir(), raw)
    } else {
        Err(ApiError::new(ErrorCode::Refused, "origin not allowed"))
    };
    let (mut f, len, name) = match opened {
        Ok(x) => x,
        Err(e) => return reply_error(&mut s, method, &e),
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {len}\r\nContent-Disposition: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        crate::files::content_disposition(&name)
    );
    s.write_all(head.as_bytes())?;
    if method != "HEAD" {
        std::io::copy(&mut (&mut f).take(len), &mut s)?;
    }
    s.flush()
}

/// The `Content-Length` of an upload: needed, and at most
/// [`kiseki_api::MAX_UPLOAD`].
fn upload_length(head: &Head) -> Result<u64, ApiError> {
    if head.get("transfer-encoding").is_some() {
        return Err(ApiError::new(
            ErrorCode::BadRequest,
            "chunked uploads are not taken: send a Content-Length",
        ));
    }
    let len: u64 = head
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, "a Content-Length is needed"))?;
    if len > kiseki_api::MAX_UPLOAD {
        return Err(crate::files::too_large(len));
    }
    Ok(len)
}

/// `100 Continue`, when the client waits for it before it sends the body.
fn send_continue(s: &mut TcpStream, head: &Head) -> Result<(), ApiError> {
    if head
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .map_err(|e| ApiError::new(ErrorCode::Io, e.to_string()))?;
    }
    Ok(())
}

/// `PUT /api/files/NAME`: the body (exactly `Content-Length` bytes, no
/// chunked encoding) becomes `NAME` in the G-code directory. The same
/// `Origin` rule as the WebSocket; refused while `NAME` is the running
/// job's file. Answers `201 Created` (`200 OK` for a replaced file) with
/// an [`kiseki_api::UploadResult`], or an error status with an
/// [`ApiError`] body.
fn upload(h: &DaemonHandle, mut s: TcpStream, allowed: &[String]) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let head = match read_head(&mut r) {
        Ok(hd) => hd,
        Err(e) => {
            let r = reply_error(&mut s, "PUT", &e);
            kiseki_httpd::end_refused(&mut s);
            return r;
        }
    };
    let method = head.method.clone();
    let result = (|| {
        if !origin_allowed(head.get("origin"), allowed) {
            return Err(ApiError::new(ErrorCode::Refused, "origin not allowed"));
        }
        if method != "PUT" {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                format!("{method}: uploads are PUT {FILES_PATH}NAME"),
            ));
        }
        let raw = head
            .path
            .strip_prefix(FILES_PATH)
            .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, "not a file path".to_string()))?;
        let name = crate::files::percent_decode(raw).ok_or_else(|| {
            ApiError::new(
                ErrorCode::BadRequest,
                "malformed percent-encoding in the name",
            )
        })?;
        crate::files::check_writable_name(&name)?;
        let len = upload_length(&head)?;
        if let Some(e) = h.file_in_use(&name) {
            return Err(e);
        }
        send_continue(&mut s, &head)?;
        // Bounded overall, not only per read: a client that drips its body
        // cannot hold a connection slot for ever.
        let mut body = Deadline::new(&mut r, upload_deadline(len));
        crate::files::store(h.gcode_dir(), &name, &mut body, len, &|n| {
            h.reserve_upload(n)
        })
    })();
    match result {
        Ok(u) => {
            h.files_changed();
            h.note(
                Level::Info,
                format!(
                    "file {} uploaded ({} bytes{})",
                    u.name,
                    u.size,
                    if u.replaced { ", replaced" } else { "" }
                ),
            );
            let body = serde_json::to_vec(&u).unwrap_or_default();
            let code = if u.replaced { "200 OK" } else { "201 Created" };
            kiseki_httpd::reply(&mut s, "PUT", code, "application/json", &body)
        }
        Err(e) => {
            let r = reply_error(&mut s, &method, &e);
            // An unread body: a reset could cost the client the answer.
            let body = has_body(head.get("content-length"), head.get("transfer-encoding"));
            end_refusal(&mut s, body);
            r
        }
    }
}

/// The firmware paths ([`crate::firmware`]): `GET
/// /api/firmware/request` answers the request zip, `PUT
/// /api/firmware/images` takes an images zip (a `Content-Length` of at
/// most the limit, or chunked, counted as received; one at a time) and
/// answers a [`kiseki_api::FirmwareImport`]. The token was checked by the
/// caller; the `Origin` rule as for the uploads. Every answer closes the
/// connection.
fn firmware(
    h: &DaemonHandle,
    mut s: TcpStream,
    allowed: &[String],
    fw: Option<&crate::firmware::Firmware>,
    token: Option<&str>,
) -> std::io::Result<()> {
    use crate::firmware::{Failure, Framing};
    let mut r = BufReader::new(s.try_clone()?);
    let head = match read_head(&mut r) {
        Ok(hd) => hd,
        Err(e) => {
            let r = reply_error(&mut s, "GET", &e);
            kiseki_httpd::end_refused(&mut s);
            return r;
        }
    };
    let method = head.method.clone();
    let peer = s.peer_addr().ok();
    let unread = has_body(head.get("content-length"), head.get("transfer-encoding"));
    let fail = |s: &mut TcpStream, f: &Failure| {
        let r = kiseki_httpd::reply(s, &method, f.status, "application/json", &f.body);
        // An unread body: a reset could cost the client the answer.
        end_refusal(s, unread);
        r
    };
    let Some(fw) = fw else {
        return fail(&mut s, &Failure::unavailable());
    };
    if !origin_allowed(head.get("origin"), allowed) {
        let r = reply_error(
            &mut s,
            &method,
            &ApiError::new(ErrorCode::Refused, "origin not allowed"),
        );
        end_refusal(&mut s, unread);
        return r;
    }
    if head.path == FIRMWARE_REQUEST_PATH {
        if method != "GET" && method != "HEAD" {
            return fail(
                &mut s,
                &Failure::bad_request(format!(
                    "{method}: the request zip is GET {FIRMWARE_REQUEST_PATH}"
                )),
            );
        }
        return match fw.request() {
            Ok(zip) => kiseki_httpd::reply_with(
                &mut s,
                &method,
                "200 OK",
                "application/zip",
                kiseki_httpd::NO_STORE,
                &[(
                    "Content-Disposition",
                    "attachment; filename=\"request.zip\"",
                )],
                &zip,
            ),
            Err(f) => fail(&mut s, &f),
        };
    }
    if method != "PUT" {
        return fail(
            &mut s,
            &Failure::bad_request(format!("{method}: images are PUT {FIRMWARE_IMAGES_PATH}")),
        );
    }
    let framing = match (head.get("transfer-encoding"), head.get("content-length")) {
        (Some(te), None) if te.eq_ignore_ascii_case("chunked") => Framing::Chunked,
        (Some(_), _) => {
            return fail(
                &mut s,
                &Failure::bad_request(
                    "only `Transfer-Encoding: chunked` alone, without a Content-Length, is taken",
                ),
            );
        }
        (None, Some(v)) => match crate::firmware::parse_decimal(v) {
            Some(n) => Framing::Length(n),
            None => return fail(&mut s, &Failure::bad_request("a malformed Content-Length")),
        },
        (None, None) => {
            return fail(
                &mut s,
                &Failure::bad_request("a Content-Length (or chunked encoding) is needed"),
            );
        }
    };
    if let Framing::Length(n) = framing
        && n > fw.max_upload()
    {
        return fail(&mut s, &Failure::too_large(fw.max_upload()));
    }
    let Some(mut up) = fw.begin_upload() else {
        return fail(&mut s, &Failure::busy("upload"));
    };
    if head
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    // Bounded overall, not only per read.
    let mut body = BufReader::new(Deadline::new(&mut r, fw.upload_deadline(framing)));
    let staged = up.stage(&mut body, framing);
    drop(body);
    let size = match staged {
        Ok(n) => n,
        Err(f) => {
            // Free the slot (and the staged file) before the answer: a
            // client that sends its next upload on reading the refusal
            // must not find it still taken.
            drop(up);
            return fail(&mut s, &f);
        }
    };
    let origin = crate::firmware::origin(token, peer);
    let from = peer.map_or_else(|| "?".to_string(), |p| p.ip().to_string());
    let who = token.map_or_else(|| "no token".to_string(), |t| format!("token {t}"));
    // Not while a flash job holds the devices: the image it flashes is the
    // one its plan named (held until the import has ended).
    let gate = match h.images_gate() {
        Ok(g) => g,
        Err(e) => {
            drop(up);
            return fail(&mut s, &Failure::flashing(&e));
        }
    };
    let result = up.import(&origin);
    // The gate and the staged file go now, before the answer: a client slow
    // to close must not hold them. The gate first: `up` is the upload slot,
    // and once it is free the next upload can set the gate, which dropping
    // this one afterwards would clear under that upload's import.
    drop(gate);
    drop(up);
    match result {
        Ok(imp) => {
            let level = if imp.refused.is_empty() {
                Level::Info
            } else {
                Level::Warn
            };
            let refused = if imp.refused.is_empty() {
                String::new()
            } else {
                format!(", {} refused", imp.refused.len())
            };
            h.note(
                level,
                format!(
                    "firmware: {} images stored{refused} ({who}, {from}, {size} bytes)",
                    imp.stored.len()
                ),
            );
            let code = if imp.refused.is_empty() && imp.tool.exit == Some(0) {
                "200 OK"
            } else {
                "422 Unprocessable Content"
            };
            let body = serde_json::to_vec(&imp).unwrap_or_default();
            kiseki_httpd::reply(&mut s, "PUT", code, "application/json", &body)
        }
        Err(f) => {
            h.note(
                Level::Warn,
                format!("firmware: an upload was refused ({who}, {from}, {size} bytes)"),
            );
            fail(&mut s, &f)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review K-920 finding 1: the first [`REFUSAL_FREE`] refusals answer
    /// at once, then one per [`REFUSAL_EVERY`]; a serial guesser waits
    /// about a second per guess; at most [`MAX_REFUSED_WAITING`] wait, a
    /// further credential is not checked; a rest refills the bucket.
    /// Instants are given, not slept on.
    #[test]
    fn the_throttle_slows_refusals_to_one_a_second() {
        let t = Throttle::default();
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        for _ in 0..REFUSAL_FREE {
            assert_eq!(t.admit(t0), Admit::Free);
            assert_eq!(t.refuse(t0, false), (Duration::ZERO, false));
        }
        // The next one waits a second, with a place held.
        assert_eq!(t.admit(t0), Admit::Reserved);
        assert_eq!(t.refuse(t0, true), (REFUSAL_EVERY, true));
        t.release();
        // A serial guesser that waited its second: one more second each.
        for n in 1..5 {
            assert_eq!(t.admit(s(n)), Admit::Reserved);
            assert_eq!(t.refuse(s(n), true), (REFUSAL_EVERY, true));
            t.release();
        }
        // A valid credential checked meanwhile gives its place back.
        assert_eq!(t.admit(s(5)), Admit::Reserved);
        t.release();
        // Parallel guessers: each waits a second longer, up to the bound.
        let mut waits = Vec::new();
        for _ in 0..MAX_REFUSED_WAITING {
            assert_eq!(t.admit(s(5)), Admit::Reserved);
            waits.push(t.refuse(s(5), true).0);
        }
        assert_eq!(waits.first(), Some(&REFUSAL_EVERY));
        assert_eq!(
            waits.last(),
            Some(&(REFUSAL_EVERY * u32::try_from(MAX_REFUSED_WAITING).unwrap()))
        );
        assert_eq!(
            t.admit(s(5)),
            Admit::Busy,
            "no check while the queue is full"
        );
        for _ in 0..MAX_REFUSED_WAITING {
            t.release();
        }
        assert_eq!(t.admit(s(5)), Admit::Reserved);
        t.release();
        // A refusal that found the bucket free but now has to wait holds a
        // place too (two checks raced).
        assert!(t.refuse(s(5), false).1);
        t.release();
        // A rest of the burst's length and more: free again.
        assert_eq!(t.admit(s(40)), Admit::Free);
        assert_eq!(t.refuse(s(40), false), (Duration::ZERO, false));
    }

    /// Audit finding 17: the upload name comes from the request's own
    /// first line (read fully by `read_head`), so a `PUT /api/files/a`
    /// whose `.gcode` arrives late cannot overwrite `a`.
    #[test]
    fn read_head_takes_method_and_path_from_the_first_line() {
        let head = b"PUT /api/files/a.gcode HTTP/1.1\r\nContent-Length: 3\r\n\r\n";
        let mut r = BufReader::new(&head[..]);
        let hd = read_head(&mut r).unwrap();
        assert_eq!(hd.method, "PUT");
        assert_eq!(hd.path, "/api/files/a.gcode");
        assert_eq!(hd.get("content-length"), Some("3"));
    }

    /// Review 3a finding 4: an upload body that drips in (each read in
    /// time) still ends at its deadline, and the upload leaves nothing.
    #[test]
    fn a_dripping_upload_ends_at_its_deadline() {
        struct Drip;
        impl Read for Drip {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(20));
                buf[0] = b'G';
                Ok(1)
            }
        }
        let dir = std::env::temp_dir().join(format!("kiseki-drip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut drip = Drip;
        let mut body = Deadline::new(&mut drip, Duration::from_millis(200));
        let t0 = std::time::Instant::now();
        let free = |_: &str| -> Result<Box<dyn std::any::Any>, ApiError> { Ok(Box::new(())) };
        let e = crate::files::store(&dir, "d.gcode", &mut body, 1_000_000, &free).unwrap_err();
        let took = t0.elapsed();
        assert!(e.message.contains("time limit"), "{e:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(upload_deadline(0), UPLOAD_TIME_BASE);
        assert_eq!(
            upload_deadline(kiseki_api::MAX_UPLOAD),
            UPLOAD_TIME_BASE + Duration::from_secs(kiseki_api::MAX_UPLOAD / UPLOAD_MIN_RATE)
        );
    }
    use kiseki_api::{Event, Response};

    fn response(id: u64) -> Arc<ServerMessage> {
        Arc::new(ServerMessage::Response(Response {
            id: Some(id),
            result: Some(serde_json::json!({})),
            error: None,
            seq: None,
        }))
    }

    fn delta(seq: u64, changed: serde_json::Value) -> Arc<ServerMessage> {
        Arc::new(ServerMessage::Notification(Notification::Objects(
            kiseki_api::objects::ObjectsDelta {
                seq,
                generation: 1,
                changed: changed.as_object().cloned().unwrap(),
                added: vec![],
                removed: vec![],
            },
        )))
    }

    /// A slow reader's `objects` deltas merge into the queued one (later
    /// values win, nothing is lost), but never across a response queued
    /// after it; the outbox stays bounded.
    #[test]
    fn outbox_merges_object_deltas() {
        let out = Outbox::default();
        for i in 0..1000u64 {
            let mut c = serde_json::json!({"heaters.bed": {"temp": i as f64}});
            if i == 3 {
                c["fans.part"] = serde_json::json!({"duty": 0.5});
            }
            out.send(&delta(i + 1, c));
        }
        assert!(out.backlog() < 400, "{}", out.backlog());
        out.send(&response(7));
        out.send(&delta(
            1001,
            serde_json::json!({"heaters.bed": {"duty": 0.2}}),
        ));
        out.send(&delta(
            1002,
            serde_json::json!({"heaters.bed": {"duty": 0.3}}),
        ));
        let lines = out.take(Duration::ZERO).unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        let first: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["data"]["seq"], 1000);
        assert_eq!(first["data"]["changed"]["heaters.bed"]["temp"], 999.0);
        assert_eq!(first["data"]["changed"]["fans.part"]["duty"], 0.5);
        assert!(lines[1].contains("\"id\":7"));
        let last: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
        assert_eq!(last["data"]["seq"], 1002);
        assert_eq!(last["data"]["changed"]["heaters.bed"]["duty"], 0.3);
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
        // A connection that arrived on a LAN address: that address only
        // (an IPv4 client of an IPv6 wildcard socket by its IPv4 address).
        let lan = own_origins(&"192.168.1.20:8780".parse().unwrap());
        assert_eq!(lan, ["http://192.168.1.20:8780"]);
        let mapped = own_origins(&"[::ffff:192.168.1.20]:8780".parse().unwrap());
        assert_eq!(mapped, lan);
        assert!(!origin_allowed(Some("http://0.0.0.0:8780"), &lan));
        assert!(!origin_allowed(Some("http://printer.local:8780"), &lan));
        assert_eq!(
            own_origins(&"[fd00::5]:8780".parse().unwrap()),
            ["http://[fd00::5]:8780"]
        );
        assert!(is_exposed(&"192.168.1.20:8780".parse().unwrap()));
        assert!(!is_exposed(&"127.0.0.1:8780".parse().unwrap()));
        assert!(is_exposed(&"0.0.0.0:8780".parse().unwrap()));
    }

    /// K-938: every origin on a port with a token unless `--allow-origin`
    /// restricts it; a port without one keeps the rule.
    #[test]
    fn which_ports_allow_every_origin() {
        let some = vec!["http://printer.local:8780".to_string()];
        // (token required, --disable-web-auth, --allow-origin) -> any.
        assert!(any_origin(true, false, &[]));
        assert!(!any_origin(true, false, &some));
        assert!(!any_origin(false, false, &[]));
        assert!(!any_origin(false, false, &some));
        assert!(any_origin(false, true, &[]));
        assert!(any_origin(false, true, &some));
    }

    /// A client that reads nothing costs the core nothing: sends never
    /// block, responses are kept in order, and past the bound the client
    /// is dropped.
    #[test]
    fn outbox_never_blocks_and_is_bounded() {
        let out = Outbox::default();
        out.send(&response(1));
        out.send(&response(2));
        let lines = out.take(Duration::ZERO).unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("\"id\":1"));
        assert!(lines[1].contains("\"id\":2"));
        assert_eq!(out.backlog(), 0);
        // Events are kept, so a dead reader runs into the bound.
        let ev = Arc::new(ServerMessage::Notification(Notification::Event(Event {
            seq: 1,
            t_s: 0.0,
            level: Level::Info,
            message: "x".repeat(1000),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        })));
        for _ in 0..2000 {
            out.send(&ev);
        }
        assert_eq!(out.take(Duration::ZERO), None);
    }
}
