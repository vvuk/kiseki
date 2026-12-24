// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shim's own listener: Moonraker's HTTP routes, the JSON-RPC
//! WebSocket at `/websocket`, uploads and downloads, and (with
//! `--static`) a front-end build on the same port, so no reverse proxy is
//! needed.
//!
//! One thread per connection ([`kiseki_httpd::serve`]), one reader thread
//! for the daemon and one watching the G-code directory. A WebSocket
//! client's thread writes what its outbox holds between reads, so a
//! method answered late (anything that waits for the daemon) never holds
//! the connection up.
//!
//! Who may talk to it: a
//! client on loopback or in a `--trusted` range; anything else is
//! answered `401`. A browser page's `Origin` must be in the `--cors`
//! list; a request without an `Origin` (a program) is served, unless the
//! browser's own `Sec-Fetch-Site` says it is `cross-site`. Together with
//! the acting endpoints taking `POST` only ([`crate::routes`]), that is
//! what stands in for the API key this stage has not got: a tag on
//! someone else's page cannot reach the printer. There are no API keys
//! and no users in this stage, and `access.info` says so.
//!
//! `--disable-web-auth` switches all three checks off (`allows`,
//! `allows_page` and `allows_fetch_site` are always true): every origin
//! is echoed with `Access-Control-Allow-Credentials: true`.

use crate::jsonrpc::{self, Incoming, RpcError};
use crate::methods;
use crate::options::own_origins;
use crate::routes::{self, Method, Where};
use crate::shim::{Client, Ctx, Outcome, Shim};
use crate::{files, link};
use kiseki_httpd::multipart;
use kiseki_httpd::tungstenite::{self, Message};
use kiseki_httpd::{PeekedHead, reply_with};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

/// The WebSocket path (Moonraker's own).
pub const WS_PATH: &str = "/websocket";
/// The JSON-RPC over HTTP path.
pub const JSONRPC_PATH: &str = "/server/jsonrpc";
/// The upload path.
pub const UPLOAD_PATH: &str = "/server/files/upload";
/// Prefix of a file download or delete.
pub const FILES_PREFIX: &str = "/server/files/";
/// Longest head of a request.
const MAX_HEAD: usize = 16 * 1024;
/// Longest body of a request that is not an upload.
const MAX_BODY: usize = 1 << 20;
/// Largest upload, bytes (the daemon's own limit).
pub const MAX_UPLOAD: u64 = kiseki_api::MAX_UPLOAD;
/// Longest WebSocket message.
const MAX_MESSAGE: usize = 1 << 20;
/// How long a WebSocket waits for a frame before writing its outbox.
const WS_READ_POLL: Duration = Duration::from_millis(20);
/// How long a connection may take to send its head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection that has sent **nothing at all** holds its
/// place. A client that has started its head gets [`HEAD_TIMEOUT`]; one
/// that says nothing is let go quickly, so silent connections cannot sit
/// on the places for ten seconds each.
pub const SILENT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long an upload may pause between reads.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// Connections served at once (one thread each), as the daemon bounds
/// its own. One more is answered `503` and closed.
pub const MAX_CONNECTIONS: usize = 64;
/// Connections one client address may hold at once. No single client may
/// take more than half the places, so a machine opening connections in a
/// loop cannot shut every other client (and its emergency stop) out.
pub const MAX_PER_PEER: usize = MAX_CONNECTIONS / 2;

/// How many connections each client address holds.
#[derive(Debug, Default)]
pub struct PeerLimit {
    live: std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>,
}

/// One admitted connection of one address; dropping it frees its place.
#[derive(Debug)]
pub struct PeerPermit {
    limit: Arc<PeerLimit>,
    ip: std::net::IpAddr,
}

impl PeerLimit {
    /// Shared by the listener's threads.
    pub fn new() -> Arc<PeerLimit> {
        Arc::new(PeerLimit::default())
    }

    /// A place for one more connection from `ip`, or `None` when it
    /// already holds `max`.
    pub fn admit(self: &Arc<Self>, ip: std::net::IpAddr, max: usize) -> Option<PeerPermit> {
        let mut g = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let n = g.entry(ip).or_insert(0);
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(PeerPermit {
            limit: self.clone(),
            ip,
        })
    }

    /// Connections `ip` holds now.
    pub fn live(&self, ip: std::net::IpAddr) -> usize {
        self.live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&ip)
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for PeerPermit {
    fn drop(&mut self) {
        let mut g = self.limit.live.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = g.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.remove(&self.ip);
            }
        }
    }
}

/// Counts uploads, to name their spool files apart.
static UPLOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The page served without `--static`.
pub const PLACEHOLDER: &str = "<!doctype html><meta charset=\"utf-8\"><title>ks-moonraker</title>\
<p>ks-moonraker is running: a Moonraker-compatible API in front of the Kiseki daemon. \
Point Fluidd or Mainsail at this address, or serve one of them from here with \
<code>--static DIR</code>.</p>";

/// Start everything the shim runs: the daemon's reader thread, the
/// G-code directory watcher and the listener. Answers the address the
/// listener bound to.
pub fn start(shim: &Arc<Shim>) -> std::io::Result<SocketAddr> {
    let link_shim = shim.clone();
    std::thread::Builder::new()
        .name("daemon-link".into())
        .spawn(move || link::run(link_shim))?;
    let files_shim = shim.clone();
    std::thread::Builder::new()
        .name("files-poll".into())
        .spawn(move || files::poll(files_shim))?;
    let temps_shim = shim.clone();
    std::thread::Builder::new()
        .name("temp-store".into())
        .spawn(move || crate::tempstore::poll(temps_shim))?;
    let proc_shim = shim.clone();
    std::thread::Builder::new()
        .name("proc-stats".into())
        .spawn(move || crate::procstats::poll(proc_shim))?;
    let serve_shim = shim.clone();
    let limit = kiseki_httpd::Limit::new(MAX_CONNECTIONS);
    let peers = PeerLimit::new();
    kiseki_httpd::serve(&shim.opts.listen.clone(), "moonraker", move |s| {
        let shim = serve_shim.clone();
        let busy = |s: TcpStream, why: &str| -> std::io::Result<()> {
            let mut s = s;
            // Read the request first: closing with it unread resets the
            // connection and the client never sees this answer.
            let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
            kiseki_httpd::consume_request(&mut s, Duration::from_millis(150));
            let body = json!({"error": {"code": 503, "message": why}}).to_string();
            send(
                &mut s,
                "GET",
                "503 Service Unavailable",
                "application/json",
                &[],
                body.as_bytes(),
            )
        };
        let Some(_permit) = limit.admit() else {
            return busy(s, "too many connections");
        };
        // No address may hold more than its share of the places.
        let Ok(ip) = s.peer_addr().map(|a| a.ip()) else {
            return busy(s, "the client address could not be read");
        };
        let Some(_peer_permit) = peers.admit(ip, MAX_PER_PEER) else {
            return busy(s, "too many connections from this address");
        };
        connection(&shim, s)
    })
}

/// One connection: the head decides what it is.
fn connection(shim: &Arc<Shim>, s: TcpStream) -> std::io::Result<()> {
    // A connection that has sent nothing at all is let go at once; one
    // that has begun its head gets the rest of the budget.
    let mut head = PeekedHead::peek(&s, SILENT_TIMEOUT)?;
    if head.request.method.is_empty() {
        return Ok(());
    }
    if !head.complete {
        head = PeekedHead::peek(&s, HEAD_TIMEOUT.saturating_sub(SILENT_TIMEOUT))?;
    }
    let head = head;
    let method = head.request.method.clone();
    let path = head.request.path.clone();
    let origin = head.get("origin").map(str::to_string);
    let fetch_site = head.get("sec-fetch-site").map(str::to_string);
    let peer = s.peer_addr().map(|a| a.ip());
    // What a page this shim served itself (`--static`) has as its origin:
    // the address this connection arrived on.
    let own = s.local_addr().map(|a| own_origins(&a)).unwrap_or_default();
    let cors = cors_headers(shim, origin.as_deref(), &own);

    // Who is asking.
    let allowed = peer.map(|ip| shim.opts.allows(ip)).unwrap_or(false);
    if !allowed {
        let mut s = s;
        return refuse(
            &mut s,
            &method,
            &cors,
            &RpcError::unauthorized(
                "this address is not trusted: name it with --trusted on ks-moonraker",
            ),
        );
    }
    if !shim.opts.allows_page(origin.as_deref(), &own) {
        let mut s = s;
        return refuse(
            &mut s,
            &method,
            &cors,
            &RpcError::new(
                403,
                "this origin is not allowed: name it with --cors on ks-moonraker",
            ),
        );
    }
    // A browser says who caused the request even when it sends no
    // `Origin` (an `<img>`, a `<script>`, a navigation): a page on
    // another site only gets in with an allowed origin.
    if !shim
        .opts
        .allows_fetch_site(fetch_site.as_deref(), origin.as_deref(), &own)
    {
        let mut s = s;
        return refuse(
            &mut s,
            &method,
            &cors,
            &RpcError::new(
                403,
                "a cross-site request from a browser: name its origin with --cors on ks-moonraker",
            ),
        );
    }
    // A browser's preflight.
    if method == "OPTIONS" {
        let mut s = s;
        let mut extra = cors.clone();
        extra.push((
            "Access-Control-Allow-Methods".into(),
            "GET, POST, PUT, DELETE, OPTIONS".into(),
        ));
        extra.push((
            "Access-Control-Allow-Headers".into(),
            "Origin, Accept, Content-Type, X-Requested-With, X-Api-Key, Authorization, X-Access-Token"
                .into(),
        ));
        return send(&mut s, &method, "204 No Content", "text/plain", &extra, b"");
    }
    if path == WS_PATH {
        return websocket(shim, s, own);
    }
    serve_http(shim, s, &head, &cors)
}

/// The `Access-Control-*` headers a response carries.
fn cors_headers(shim: &Arc<Shim>, origin: Option<&str>, own: &[String]) -> Vec<(String, String)> {
    match origin {
        Some(o) if shim.opts.allows_page(Some(o), own) => vec![
            ("Access-Control-Allow-Origin".into(), o.to_string()),
            ("Access-Control-Allow-Credentials".into(), "true".into()),
            ("Vary".into(), "Origin".into()),
        ],
        _ => Vec::new(),
    }
}

/// Write a response with extra headers.
fn send(
    s: &mut TcpStream,
    method: &str,
    status: &str,
    ctype: &str,
    extra: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let borrowed: Vec<(&str, &str)> = extra
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    reply_with(
        s,
        method,
        status,
        ctype,
        kiseki_httpd::NO_STORE,
        &borrowed,
        body,
    )
}

/// An error answer, in Moonraker's shape.
fn refuse(
    s: &mut TcpStream,
    method: &str,
    cors: &[(String, String)],
    e: &RpcError,
) -> std::io::Result<()> {
    // Read whatever is left of the request so that the client is not met
    // with a reset before it reads the answer, but briefly: an upload's
    // own read timeout is long and its body has already been read.
    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
    kiseki_httpd::consume_request(s, Duration::from_millis(500));
    let body = json!({"error": {"code": e.code, "message": e.message}}).to_string();
    send(
        s,
        method,
        e.status(),
        "application/json",
        cors,
        body.as_bytes(),
    )
}

/// A request that is not a WebSocket upgrade.
fn serve_http(
    shim: &Arc<Shim>,
    s: TcpStream,
    head: &PeekedHead,
    cors: &[(String, String)],
) -> std::io::Result<()> {
    let mut s = s;
    let method = head.request.method.clone();
    let path = head.request.path.clone();
    // The upload streams its body: read the head from a buffered reader
    // and leave the rest in it.
    if path == UPLOAD_PATH {
        return match method.as_str() {
            "POST" => upload(shim, s, head, cors),
            _ => refuse(&mut s, &method, cors, &RpcError::bad("upload is a POST")),
        };
    }
    // A download or a delete of one file.
    if let Some(rest) = path.strip_prefix(FILES_PREFIX)
        && !rest.is_empty()
        && routes::by_http(&method, &path).is_err()
    {
        return file_route(shim, s, &method, rest, cors);
    }
    // Only a route that takes parameters has its body read. A path that
    // is not a route at all is the front end's own files, and
    // `static_file` consumes the head itself: reading it here first would
    // leave that call waiting for a body nobody is going to send, until
    // the connection's read timeout (5 s on every asset).
    // A refusal reads the body first: closing a connection with the
    // client's body still unread resets it, and the client loses the
    // answer it is waiting for.
    let refuse_read = |s: &mut TcpStream, e: &RpcError| -> std::io::Result<()> {
        let _ = read_body(s, head);
        refuse(s, &method, cors, e)
    };
    if path == JSONRPC_PATH {
        if method != "POST" {
            return refuse_read(&mut s, &RpcError::bad("the JSON-RPC path takes a POST"));
        }
        let body = match read_body(&mut s, head) {
            Ok(b) => b,
            Err(e) => return refuse(&mut s, &method, cors, &e),
        };
        let text = String::from_utf8_lossy(&body);
        let answer = rpc_message(shim, None, &text).unwrap_or_default();
        return send(
            &mut s,
            &method,
            "200 OK",
            "application/json",
            cors,
            answer.as_bytes(),
        );
    }
    match routes::by_http(&method, &path) {
        Ok(found) => {
            let name = routes::rpc_name(
                found.route.path,
                found.route.verb_names.then_some(found.verb),
            );
            let body = match read_body(&mut s, head) {
                Ok(b) => b,
                Err(e) => return refuse(&mut s, &method, cors, &e),
            };
            let params = routes::http_params(&path, &head.request.query, &body);
            let mut ctx = Ctx {
                shim,
                params,
                client: None,
                id: None,
            };
            let reply = match methods::dispatch(&mut ctx, found.method) {
                Outcome::Done(r) => r,
                // No client thread of ours is ever deferred (`Ctx::answer`
                // is `None` without a WebSocket), but be explicit.
                Outcome::Deferred => Err(RpcError::internal(format!(
                    "{name} cannot be answered over HTTP"
                ))),
            };
            match reply {
                Ok(v) => {
                    let body = json!({"result": v}).to_string();
                    send(
                        &mut s,
                        &method,
                        "200 OK",
                        "application/json",
                        cors,
                        body.as_bytes(),
                    )
                }
                Err(e) => refuse(&mut s, &method, cors, &e),
            }
        }
        Err(Some(why)) => refuse_read(&mut s, &RpcError::bad(why)),
        // Not an endpoint: the front end's own files, if any.
        Err(None) => kiseki_httpd::static_file(
            s,
            &method,
            &path,
            shim.opts.static_dir.as_deref(),
            PLACEHOLDER,
        ),
    }
}

/// `GET`, `HEAD` or `DELETE` of `/server/files/<root>/<name>`.
fn file_route(
    shim: &Arc<Shim>,
    mut s: TcpStream,
    method: &str,
    rest: &str,
    cors: &[(String, String)],
) -> std::io::Result<()> {
    kiseki_httpd::consume_request(&mut s, Duration::from_secs(2));
    let decoded = routes::decode(rest, false);
    // A thumbnail: `gcodes/.thumbs/<file>`, the path Moonraker's own
    // metadata gives, served from the shim's data directory.
    if let Some(file) = thumb_of(&decoded) {
        return thumbnail(shim, s, method, &file, cors);
    }
    // A file of the read-only config root.
    if let (crate::configroot::ROOT, name) = files::split_root(&decoded) {
        return config_file(shim, s, method, name, cors);
    }
    let name = match files::name_in_root(&decoded) {
        Ok(n) => n,
        Err(e) => return refuse(&mut s, method, cors, &e),
    };
    match method {
        // The head carries the CORS headers, so a page on an allowed
        // origin can read a file with `fetch`, not only `<a download>`.
        // Once that head has gone out a failure can no longer be
        // answered: the connection is closed instead of a second
        // response being written onto it.
        "GET" | "HEAD" => match shim.files.send(&mut s, method, &name, cors) {
            Ok(()) => Ok(()),
            Err(e) if e.sent => Err(std::io::Error::other(e.error.message)),
            Err(e) => refuse(&mut s, method, cors, &e.error),
        },
        "DELETE" => {
            let params: Map<String, Value> =
                [("path".to_string(), json!(name))].into_iter().collect();
            let mut ctx = Ctx {
                shim,
                params,
                client: None,
                id: None,
            };
            let reply = match methods::dispatch(&mut ctx, Method::FilesDeleteFile) {
                Outcome::Done(r) => r,
                Outcome::Deferred => Err(RpcError::internal("a delete cannot be deferred")),
            };
            match reply {
                Ok(v) => {
                    let body = json!({"result": v}).to_string();
                    send(
                        &mut s,
                        method,
                        "200 OK",
                        "application/json",
                        cors,
                        body.as_bytes(),
                    )
                }
                Err(e) => refuse(&mut s, method, cors, &e),
            }
        }
        _ => refuse(
            &mut s,
            method,
            cors,
            &RpcError::bad("a file takes GET, HEAD or DELETE"),
        ),
    }
}

/// `GET`, `HEAD` or a refused write of `/server/files/config/<name>`:
/// the printer's own config file or one it includes
/// ([`crate::configroot`]). Only a file the listing holds is served, so
/// a request cannot name one of its own.
fn config_file(
    shim: &Arc<Shim>,
    mut s: TcpStream,
    method: &str,
    name: &str,
    cors: &[(String, String)],
) -> std::io::Result<()> {
    if !matches!(method, "GET" | "HEAD") {
        return refuse(&mut s, method, cors, &crate::configroot::read_only());
    }
    let path = match shim.config_root.path_of(name) {
        Ok(p) => p,
        Err(e) => return refuse(&mut s, method, cors, &e),
    };
    let file = name.rsplit('/').next().unwrap_or(name).replace('"', "");
    match files::send_path(
        &mut s,
        method,
        &path,
        &format!("attachment; filename=\"{file}\""),
        "text/plain; charset=utf-8",
        cors,
        "no such config file",
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.sent => Err(std::io::Error::other(e.error.message)),
        Err(e) => refuse(&mut s, method, cors, &e.error),
    }
}

/// The thumbnail file a `<root>/<path>` reference means, if it is one:
/// `gcodes/.thumbs/<file>` (or a bare `.thumbs/<file>`).
fn thumb_of(reference: &str) -> Option<String> {
    let text = reference.trim_start_matches('/');
    let rest = match text.split_once('/') {
        Some((root, rest)) if root == files::ROOT => rest,
        _ => text,
    };
    let file = rest.strip_prefix(&format!("{}/", crate::metastore::THUMBS))?;
    (!file.is_empty()).then(|| file.to_string())
}

/// Serve one thumbnail image.
fn thumbnail(
    shim: &Arc<Shim>,
    mut s: TcpStream,
    method: &str,
    file: &str,
    cors: &[(String, String)],
) -> std::io::Result<()> {
    if !matches!(method, "GET" | "HEAD") {
        return refuse(
            &mut s,
            method,
            cors,
            &RpcError::bad("a thumbnail takes GET or HEAD"),
        );
    }
    let path = match shim.meta.thumb_path(file) {
        Ok(p) => p,
        Err(e) => return refuse(&mut s, method, cors, &e),
    };
    let ctype = if file.to_ascii_lowercase().ends_with(".jpg") {
        "image/jpeg"
    } else {
        "image/png"
    };
    // `inline`: a front end shows it in an `<img>`, it does not download
    // it.
    match files::send_path(
        &mut s,
        method,
        &path,
        "inline",
        ctype,
        cors,
        "no such thumbnail",
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.sent => Err(std::io::Error::other(e.error.message)),
        Err(e) => refuse(&mut s, method, cors, &e.error),
    }
}

/// Read the head again (consuming it) and then the body, at most
/// [`MAX_BODY`] bytes.
fn read_body(s: &mut TcpStream, head: &PeekedHead) -> Result<Vec<u8>, RpcError> {
    let len: usize = head
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if len > MAX_BODY {
        return Err(RpcError::new(
            413,
            format!("a request body of at most {MAX_BODY} bytes"),
        ));
    }
    if !head.complete {
        return Err(RpcError::bad("incomplete or oversized request head"));
    }
    let total = head.len + len;
    let mut all = vec![0u8; total];
    let mut got = 0;
    while got < total {
        match s.read(&mut all[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(RpcError::internal(format!("reading the request: {e}"))),
        }
    }
    if got < total {
        return Err(RpcError::bad("the request body was cut short"));
    }
    Ok(all.split_off(head.len))
}

/// `POST /server/files/upload`: the multipart body is spooled to the
/// shim's data directory and handed to the daemon as one `PUT`.
fn upload(
    shim: &Arc<Shim>,
    s: TcpStream,
    head: &PeekedHead,
    cors: &[(String, String)],
) -> std::io::Result<()> {
    let mut out = s.try_clone()?;
    let method = head.request.method.clone();
    let Some(boundary) = head.get("content-type").and_then(multipart::boundary_of) else {
        return refuse(
            &mut out,
            &method,
            cors,
            &RpcError::bad("an upload is multipart/form-data with a boundary"),
        );
    };
    let declared: u64 = head
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if declared > MAX_UPLOAD {
        return refuse(
            &mut out,
            &method,
            cors,
            &RpcError::new(413, format!("an upload of at most {MAX_UPLOAD} bytes")),
        );
    }
    // An upload may pause between segments; the listener's head timeout
    // is far too short for a file.
    let _ = s.set_read_timeout(Some(UPLOAD_TIMEOUT));
    // The head was only peeked: read past it, then the body is next.
    let mut r = BufReader::new(s);
    if let Err(e) = skip_head(&mut r) {
        return refuse(&mut out, &method, cors, &e);
    }
    let spool_dir = shim
        .data
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(std::env::temp_dir);
    // One file per upload: two at once must not clobber each other.
    let spool = spool_dir.join(format!(
        "upload-{}-{}.part",
        std::process::id(),
        UPLOADS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_file(&spool);
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut filename: Option<String> = None;
    let mut file: Option<std::fs::File> = None;
    let mut current = multipart::Part::default();
    let mut text = String::new();
    let outcome = multipart::parse(&mut r, &boundary, MAX_UPLOAD, |e| match e {
        multipart::Event::Start(p) => {
            current = p.clone();
            text.clear();
            if p.filename.is_some() {
                filename = p.filename.clone();
                file = Some(std::fs::File::create(&spool)?);
            }
            Ok(())
        }
        multipart::Event::Data(d) => match file.as_mut() {
            Some(f) => f.write_all(d),
            None => {
                if text.len() + d.len() <= 4096 {
                    text.push_str(&String::from_utf8_lossy(d));
                }
                Ok(())
            }
        },
        multipart::Event::End => {
            if let Some(f) = file.take() {
                drop(f);
            } else {
                fields.push((current.name.clone(), text.clone()));
            }
            Ok(())
        }
    });
    let answer = (|| -> Result<Value, RpcError> {
        outcome.map_err(|e| match e {
            multipart::Error::TooLarge => RpcError::new(413, e.to_string()),
            other => RpcError::bad(other.to_string()),
        })?;
        let field = |name: &str| -> Option<String> {
            fields
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.trim().to_string())
        };
        if let Some(root) = field("root").filter(|r| !r.is_empty())
            && root != files::ROOT
        {
            if root == crate::configroot::ROOT {
                return Err(crate::configroot::read_only());
            }
            return Err(RpcError::bad(format!(
                "an upload goes to the {} root, not {root}",
                files::ROOT
            )));
        }
        if let Some(path) = field("path").filter(|p| !p.trim_matches('/').is_empty()) {
            return Err(RpcError::bad(format!(
                "the Kiseki G-code store is flat: {path} is a directory"
            )));
        }
        let name = filename
            .clone()
            .or_else(|| field("filename"))
            .ok_or_else(|| RpcError::bad("the upload has no file part"))?;
        // A browser may send a path in the file name.
        let name = name.rsplit('/').next().unwrap_or(&name).to_string();
        files::check_name(&name)?;
        let result = shim.files.upload(&name, &spool)?;
        let print = field("print")
            .map(|p| matches!(p.to_ascii_lowercase().as_str(), "true" | "1"))
            .unwrap_or(false);
        let entry = shim.files.entry(&name).unwrap_or(files::Entry {
            path: name.clone(),
            modified: 0.0,
            size: result.get("size").and_then(Value::as_u64).unwrap_or(0),
        });
        // Parse the slicer's figures and write the thumbnails now, in
        // this thread: the upload announces itself to the clients (so
        // the directory watcher will not parse it), and a front end asks
        // for the metadata of a file it has just uploaded at once.
        if let Err(e) = shim.meta.metadata(&shim.files, &name, true) {
            eprintln!("ks-moonraker: {name}: {e}");
        }
        announce(shim, "create_file", &entry);
        let mut started = false;
        if print {
            shim.link
                .call(kiseki_api::Call::JobStart(kiseki_api::JobStartParams {
                    file: name.clone(),
                    run: None,
                }))?;
            started = true;
        }
        Ok(json!({
            "item": {
                "path": entry.path,
                "root": files::ROOT,
                "modified": entry.modified,
                "size": entry.size,
                "permissions": "rw",
            },
            "print_started": started,
            "print_queued": false,
            "action": "create_file",
        }))
    })();
    let _ = std::fs::remove_file(&spool);
    match answer {
        Ok(v) => {
            let body = json!({"result": v}).to_string();
            let mut extra = cors.to_vec();
            extra.push((
                "Location".into(),
                format!(
                    "/server/files/{}/{}",
                    files::ROOT,
                    routes::encode(v["item"]["path"].as_str().unwrap_or(""))
                ),
            ));
            send(
                &mut out,
                &method,
                "201 Created",
                "application/json",
                &extra,
                body.as_bytes(),
            )
        }
        Err(e) => refuse(&mut out, &method, cors, &e),
    }
}

/// Read past a request head that was only peeked.
fn skip_head(r: &mut impl BufRead) -> Result<(), RpcError> {
    let mut total = 0;
    loop {
        let mut line = Vec::new();
        let n = r
            .take((MAX_HEAD - total) as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| RpcError::internal(format!("reading the request: {e}")))?;
        total += n;
        if n == 0 || total > MAX_HEAD {
            return Err(RpcError::bad("incomplete or oversized request head"));
        }
        if line == b"\r\n" || line == b"\n" {
            return Ok(());
        }
    }
}

/// Tell every client that the file store changed.
fn announce(shim: &Arc<Shim>, action: &str, entry: &files::Entry) {
    // Take the fresh listing so that the directory watcher does not say
    // the same thing again.
    shim.files.sync_listing();
    shim.broadcast(
        "notify_filelist_changed",
        vec![json!({
            "action": action,
            "item": {
                "path": entry.path,
                "root": files::ROOT,
                "modified": entry.modified,
                "size": entry.size,
                "permissions": "rw",
            },
        })],
    );
}

/// Serve one WebSocket client. `own` is what a page this shim served
/// itself has as its origin: a browser sends `Origin` on **every**
/// WebSocket handshake, same-origin included.
fn websocket(shim: &Arc<Shim>, s: TcpStream, own: Vec<String>) -> std::io::Result<()> {
    let raw = s.try_clone()?;
    let origins = shim.clone();
    let mut ws =
        kiseki_httpd::accept_websocket(s, MAX_MESSAGE, move |o| origins.opts.allows_page(o, &own))?;
    raw.set_read_timeout(Some(WS_READ_POLL))?;
    let client = shim.add_client();
    let outcome = ws_loop(shim, &client, &mut ws);
    shim.remove_client(client.id);
    outcome
}

fn ws_loop(
    shim: &Arc<Shim>,
    client: &Arc<Client>,
    ws: &mut kiseki_httpd::WebSocket,
) -> std::io::Result<()> {
    loop {
        if shim.stopping() || client.dead() {
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        for line in client.take() {
            ws.write(Message::text(line))
                .map_err(std::io::Error::other)?;
        }
        ws.flush().map_err(std::io::Error::other)?;
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Some(answer) = rpc_message(shim, Some(client.clone()), t.as_str()) {
                    ws.write(Message::text(answer))
                        .map_err(std::io::Error::other)?;
                    ws.flush().map_err(std::io::Error::other)?;
                }
            }
            Ok(Message::Close(_)) => {
                kiseki_httpd::answer_close(ws);
                return Ok(());
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(());
            }
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

/// One JSON-RPC message: the answer to send now, if any (a method
/// answered late sends its own answer through the client's outbox).
pub fn rpc_message(shim: &Arc<Shim>, client: Option<Arc<Client>>, text: &str) -> Option<String> {
    match jsonrpc::parse(text) {
        Incoming::Nothing(None) => None,
        Incoming::Nothing(Some(e)) => Some(jsonrpc::error(None, &e).to_string()),
        Incoming::One(call) => {
            let reply = serve_call(shim, client, &call);
            jsonrpc::answer(&call, reply?).map(|v| v.to_string())
        }
        Incoming::Batch(calls) => {
            let mut answers: Vec<Value> = Vec::new();
            for call in &calls {
                let Some(reply) = serve_call(shim, client.clone(), call) else {
                    continue;
                };
                if let Some(a) = jsonrpc::answer(call, reply) {
                    answers.push(a);
                }
            }
            (!answers.is_empty()).then(|| Value::Array(answers).to_string())
        }
    }
}

/// Serve one call; `None` when the answer will be sent later.
fn serve_call(
    shim: &Arc<Shim>,
    client: Option<Arc<Client>>,
    call: &Result<jsonrpc::Call, (Option<Value>, RpcError)>,
) -> Option<jsonrpc::Reply> {
    let Ok(call) = call else {
        // A malformed member answers with its error.
        return Some(Ok(Value::Null));
    };
    let Some(found) = routes::by_name(&call.method) else {
        return Some(Err(RpcError::no_method(&call.method)));
    };
    if found.route.serve == Where::HttpOnly {
        return Some(Err(RpcError::bad(format!(
            "{} is only served over HTTP",
            call.method
        ))));
    }
    let mut ctx = Ctx {
        shim,
        params: call.params.clone(),
        client,
        id: call.id.clone(),
    };
    match methods::dispatch(&mut ctx, found.method) {
        Outcome::Done(r) => Some(r),
        Outcome::Deferred => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::Options;
    use std::path::PathBuf;

    fn shim() -> Arc<Shim> {
        Shim::new(Options {
            socket: Some(PathBuf::from("/nonexistent/kiseki.sock")),
            ..Options::default()
        })
    }

    #[test]
    fn an_unknown_method_is_answered_with_its_id() {
        let shim = shim();
        let answer = rpc_message(
            &shim,
            None,
            r#"{"jsonrpc":"2.0","method":"server.nonsense","id":3}"#,
        )
        .expect("an answer");
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["id"], json!(3));
        assert_eq!(v["error"]["code"], json!(jsonrpc::METHOD_NOT_FOUND));
    }

    #[test]
    fn server_info_is_served_over_the_json_rpc_path() {
        let shim = shim();
        let answer = rpc_message(
            &shim,
            None,
            r#"{"jsonrpc":"2.0","method":"server.info","id":1}"#,
        )
        .expect("an answer");
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["result"]["klippy_state"], json!("disconnected"));
    }

    #[test]
    fn a_socket_only_method_needs_a_client() {
        let shim = shim();
        let answer = rpc_message(
            &shim,
            None,
            r#"{"jsonrpc":"2.0","method":"server.websocket.id","id":2}"#,
        )
        .expect("an answer");
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert!(
            v["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("WebSocket")),
            "{v}"
        );
        let client = shim.add_client();
        let answer = rpc_message(
            &shim,
            Some(client.clone()),
            r#"{"jsonrpc":"2.0","method":"server.websocket.id","id":2}"#,
        )
        .expect("an answer");
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v["result"]["websocket_id"], json!(client.id));
    }

    #[test]
    fn a_notification_is_run_and_not_answered() {
        let shim = shim();
        assert_eq!(
            rpc_message(
                &shim,
                None,
                r#"{"jsonrpc":"2.0","method":"server.database.post_item","params":{"namespace":"n","key":"k","value":1}}"#
            ),
            None
        );
        assert_eq!(
            shim.db.get("n", &json!("k")).unwrap()["value"],
            json!(1),
            "it still ran"
        );
    }

    #[test]
    fn a_batch_answers_as_an_array() {
        let shim = shim();
        let answer = rpc_message(
            &shim,
            None,
            r#"[{"jsonrpc":"2.0","method":"server.info","id":1},
                {"jsonrpc":"2.0","method":"server.files.roots","id":2}]"#,
        )
        .expect("an answer");
        let v: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(v.as_array().map(Vec::len), Some(2));
        assert_eq!(v[0]["id"], json!(1));
        assert_eq!(v[1]["id"], json!(2));
    }

    #[test]
    fn the_cors_headers_follow_the_allowed_origins() {
        let shim = Shim::new(Options {
            socket: Some(PathBuf::from("/x.sock")),
            cors: vec!["http://pi.local".into()],
            ..Options::default()
        });
        let own = own_origins(&"127.0.0.1:7125".parse().unwrap());
        let allowed = cors_headers(&shim, Some("http://pi.local"), &own);
        assert!(
            allowed
                .iter()
                .any(|(k, v)| k == "Access-Control-Allow-Origin" && v == "http://pi.local")
        );
        assert!(cors_headers(&shim, Some("http://evil.test"), &own).is_empty());
        assert!(cors_headers(&shim, None, &own).is_empty());
        // The shim's own page gets them too, with no --cors at all.
        assert!(
            cors_headers(&shim, Some("http://127.0.0.1:7125"), &own)
                .iter()
                .any(|(k, v)| k == "Access-Control-Allow-Origin" && v == "http://127.0.0.1:7125")
        );
    }
}
