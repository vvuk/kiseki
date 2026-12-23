// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw build --use-remote-builder` (K-884), the printer's side: a
//! listener that serves one build request to a builder on the LAN and
//! takes its images back, with the paths and answers of the daemon's
//! firmware paths (K-788), so `ks-fw remote-builder` and `ks-fw build
//! --printer` both talk to it:
//!
//! * `GET` (or `HEAD`) [`kiseki_api::FIRMWARE_REQUEST_PATH`]: the request
//!   zip (`application/zip`), with the build session in
//!   [`SESSION_HEADER`].
//! * `PUT` [`kiseki_api::FIRMWARE_IMAGES_PATH`]: the images zip (a
//!   `Content-Length` body, at most [`kiseki_api::MAX_FIRMWARE_UPLOAD`]),
//!   imported by the caller's [`Import`]; `200` with a
//!   [`kiseki_api::FirmwareImport`] when every image was stored, `422`
//!   when any was refused, `400` with a [`kiseki_api::FirmwareToolError`]
//!   when the zip was refused whole. One upload at a time (`429`).
//! * `POST` [`FAILED_PATH`]: the builder's failed build (its message as
//!   the body, at most [`MAX_FAILURE`] bytes, with the session).
//!
//! An upload whose import ran (or panicked: `500`), or a failure report,
//! ends the session: the
//! answer goes out first, then [`Listener::next`] returns the
//! [`Event`] that ends it, and every later request is answered `503`. No
//! authentication: the LAN is trusted (user decision 2026-12-15); every
//! event names the peer's address.

use kiseki_api::{ApiError, ErrorCode, FirmwareImport, FirmwareToolError, ToolRun};
use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The port `--use-remote-builder` listens on and `remote-builder`
/// connects to when none is given.
pub const DEFAULT_PORT: u16 = 8781;
/// `POST`: a builder's failed build, the message as the body.
pub const FAILED_PATH: &str = "/api/firmware/failed";
/// The header naming the build session: sent with the request zip, sent
/// back with the upload (checked when present) and the failure report
/// (required). A printer daemon sends none.
pub const SESSION_HEADER: &str = "Kiseki-Build-Session";
/// Largest failure report taken, bytes.
pub const MAX_FAILURE: usize = 64 * 1024;
/// How long a request head may take to arrive.
const HEAD_WITHIN: Duration = Duration::from_secs(5);
/// A body of `n` bytes must arrive within this plus `n` at
/// [`BODY_RATE`]: a trickling client does not hold the upload for good.
const BODY_WITHIN: Duration = Duration::from_secs(60);
/// The slowest upload taken, bytes per second.
const BODY_RATE: u64 = 100_000;
/// After an answer: the longest wait for one read of what the client
/// still sends, and how many reads (16 KiB each) are taken at most.
const DRAIN_WITHIN: Duration = Duration::from_secs(1);
const DRAIN_READS: usize = 64;

/// What the listener saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A builder fetched the build request.
    Fetched(SocketAddr),
    /// A builder began an upload of this many bytes.
    Uploading(SocketAddr, u64),
    /// A request that changed nothing was refused (a bad path or method,
    /// an upload cut short or too large, another session's upload): the
    /// line to print. The session goes on.
    Refused(SocketAddr, String),
    /// The upload was imported (ends the session).
    Imported(SocketAddr, FirmwareImport),
    /// The upload was refused whole (not an images zip, a damaged one):
    /// why (ends the session).
    ZipRefused(SocketAddr, String),
    /// The import of the upload panicked: what it said (ends the session;
    /// some images may be stored).
    ImportPanicked(SocketAddr, String),
    /// The builder reported a failed build: its message (ends the
    /// session).
    Failed(SocketAddr, String),
}

impl Event {
    /// The event ends the session.
    pub fn ends(&self) -> bool {
        matches!(
            self,
            Event::Imported(..)
                | Event::ZipRefused(..)
                | Event::ImportPanicked(..)
                | Event::Failed(..)
        )
    }
}

/// The import of an upload's bytes, `origin` naming the sender: the
/// per-image result, or why the zip was refused whole.
pub type Import = dyn Fn(&[u8], &str) -> Result<FirmwareImport, String> + Send + Sync;

struct Shared {
    request: Vec<u8>,
    session: String,
    import: Box<Import>,
    max_upload: u64,
    uploading: AtomicBool,
    over: AtomicBool,
    events: kiseki_time::Monitor<VecDeque<Event>>,
}

/// A running listener.
pub struct Listener {
    addr: SocketAddr,
    shared: Arc<Shared>,
}

impl Listener {
    /// Listen on `bind` (`0.0.0.0:8781`) serving `request` as build
    /// session `session`; uploads go to `import`. Uploads over
    /// `max_upload` bytes are refused (`413`).
    pub fn start(
        bind: &str,
        request: Vec<u8>,
        session: String,
        max_upload: u64,
        import: Box<Import>,
    ) -> std::io::Result<Listener> {
        let shared = Arc::new(Shared {
            request,
            session,
            import,
            max_upload,
            uploading: AtomicBool::new(false),
            over: AtomicBool::new(false),
            events: kiseki_time::Monitor::new(&kiseki_time::Clock::real(), VecDeque::new()),
        });
        let sh = shared.clone();
        let addr = kiseki_httpd::serve(bind, "fw-listen", move |s| handle(&sh, s))?;
        Ok(Listener { addr, shared })
    }

    /// The bound address.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The next event, waiting for it.
    pub fn next(&self) -> Option<Event> {
        // No deadline: `None` never comes back.
        self.shared.events.wait_until(None, VecDeque::pop_front)
    }
}

impl Shared {
    fn push(&self, e: Event) {
        self.events.lock().push_back(e);
        self.events.notify_all();
    }
}

/// A fresh build session id: 16 hex digits.
pub fn new_session() -> String {
    format!("{:016x}", kiseki_time::Clock::real().random_u64())
}

/// Write an answer and end the sending side (a body left unread then
/// still lets the client see it rather than a reset).
fn answer(
    s: &mut TcpStream,
    method: &str,
    status: &str,
    ctype: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let r = kiseki_httpd::reply_with(
        s,
        method,
        status,
        ctype,
        kiseki_httpd::NO_STORE,
        extra,
        body,
    );
    let _ = s.shutdown(std::net::Shutdown::Write);
    // Closing with unread input sends a reset, which can discard the
    // answer at the client before it is read: what is left (a refused
    // body) is read and dropped until the client closes, within bounds.
    let _ = s.set_read_timeout(Some(DRAIN_WITHIN));
    let mut buf = [0u8; 16 * 1024];
    for _ in 0..DRAIN_READS {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    r
}

fn api_error(
    s: &mut TcpStream,
    method: &str,
    status: &str,
    code: ErrorCode,
    message: &str,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(&ApiError::new(code, message)).unwrap_or_default();
    answer(s, method, status, "application/json", &[], &body)
}

/// Read exactly `n` body bytes after the head, within the time `n`
/// allows ([`BODY_WITHIN`], [`BODY_RATE`]).
fn body(s: &mut TcpStream, n: u64) -> std::io::Result<Vec<u8>> {
    read_body(s, n, BODY_WITHIN + Duration::from_secs(n / BODY_RATE))
}

/// Each read is bounded by the connection's own timeout; `within` bounds
/// them all.
fn read_body(s: &mut impl std::io::Read, n: u64, within: Duration) -> std::io::Result<Vec<u8>> {
    let clock = kiseki_time::Clock::real();
    let end = clock.now() + within;
    let mut b = Vec::with_capacity(usize::try_from(n.min(1 << 20)).unwrap_or(0));
    let mut s = s.take(n);
    let mut buf = [0u8; 16 * 1024];
    while (b.len() as u64) < n {
        if clock.now() >= end {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("too slow: {} of {n} bytes in {within:?}", b.len()),
            ));
        }
        match s.read(&mut buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    format!("the body ended after {} of {n} bytes", b.len()),
                ));
            }
            Ok(k) => b.extend_from_slice(&buf[..k]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(b)
}

/// The declared body length: `Ok(None)` for none; chunked bodies are not
/// taken (both clients send a length).
fn length(head: &kiseki_httpd::PeekedHead) -> Result<Option<u64>, &'static str> {
    if head.get("transfer-encoding").is_some() {
        return Err("only a body with a Content-Length is taken here (no chunked encoding)");
    }
    match head.get("content-length") {
        None => Ok(None),
        Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => v
            .parse()
            .map(Some)
            .map_err(|_| "a malformed Content-Length"),
        Some(_) => Err("a malformed Content-Length"),
    }
}

fn handle(sh: &Shared, mut s: TcpStream) -> std::io::Result<()> {
    let peer = s.peer_addr()?;
    let head = kiseki_httpd::PeekedHead::peek(&s, HEAD_WITHIN)?;
    let method = head.request.method.clone();
    if !head.complete {
        return api_error(
            &mut s,
            &method,
            "400 Bad Request",
            ErrorCode::BadRequest,
            "the request head did not arrive whole",
        );
    }
    // Consume the head: the body follows.
    let mut skip = vec![0u8; head.len];
    s.read_exact(&mut skip)?;
    let path = head.request.path.as_str();
    let refuse = |s: &mut TcpStream, status: &str, code: ErrorCode, m: String| {
        // Before the answer: with it the client may send its last request,
        // whose event would end the program without this one.
        sh.push(Event::Refused(peer, m.clone()));
        api_error(s, &method, status, code, &m)
    };
    if sh.over.load(Ordering::SeqCst) {
        return api_error(
            &mut s,
            &method,
            "503 Service Unavailable",
            ErrorCode::Unavailable,
            "this build session is over",
        );
    }
    let session_ok = |want: bool| match head.get(&SESSION_HEADER.to_ascii_lowercase()) {
        Some(v) => v == sh.session,
        None => !want,
    };
    match (method.as_str(), path) {
        ("GET" | "HEAD", kiseki_api::FIRMWARE_REQUEST_PATH) => {
            let r = answer(
                &mut s,
                &method,
                "200 OK",
                "application/zip",
                &[
                    (
                        "Content-Disposition",
                        "attachment; filename=\"request.zip\"",
                    ),
                    (SESSION_HEADER, &sh.session),
                ],
                &sh.request,
            );
            if r.is_ok() && method == "GET" {
                sh.push(Event::Fetched(peer));
            }
            r
        }
        ("PUT", kiseki_api::FIRMWARE_IMAGES_PATH) => {
            if !session_ok(false) {
                return refuse(
                    &mut s,
                    "409 Conflict",
                    ErrorCode::BadRequest,
                    format!("{peer}: an upload for another build session was refused"),
                );
            }
            let n = match length(&head) {
                Ok(Some(n)) => n,
                Ok(None) => {
                    return refuse(
                        &mut s,
                        "400 Bad Request",
                        ErrorCode::BadRequest,
                        format!("{peer}: an upload without a Content-Length was refused"),
                    );
                }
                Err(m) => {
                    return refuse(
                        &mut s,
                        "400 Bad Request",
                        ErrorCode::BadRequest,
                        format!("{peer}: an upload was refused: {m}"),
                    );
                }
            };
            if n > sh.max_upload {
                return refuse(
                    &mut s,
                    "413 Content Too Large",
                    ErrorCode::TooLarge,
                    format!(
                        "{peer}: an images zip of {n} bytes was refused (at most {} bytes)",
                        sh.max_upload
                    ),
                );
            }
            if sh
                .uploading
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return refuse(
                    &mut s,
                    "429 Too Many Requests",
                    ErrorCode::Busy,
                    format!("{peer}: a second upload was refused: one at a time"),
                );
            }
            let expect = head
                .get("expect")
                .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"));
            let r = upload(sh, &mut s, peer, n, expect);
            sh.uploading.store(false, Ordering::SeqCst);
            r
        }
        ("POST", FAILED_PATH) => {
            if !session_ok(true) {
                return refuse(
                    &mut s,
                    "409 Conflict",
                    ErrorCode::BadRequest,
                    format!("{peer}: a failure report for another build session was refused"),
                );
            }
            let n = match length(&head) {
                Ok(Some(n)) if n <= MAX_FAILURE as u64 => n,
                Ok(Some(_)) => {
                    return refuse(
                        &mut s,
                        "413 Content Too Large",
                        ErrorCode::TooLarge,
                        format!("{peer}: a failure report over {MAX_FAILURE} bytes was refused"),
                    );
                }
                Ok(None) => {
                    return refuse(
                        &mut s,
                        "400 Bad Request",
                        ErrorCode::BadRequest,
                        format!("{peer}: a failure report without a Content-Length was refused"),
                    );
                }
                Err(m) => {
                    return refuse(
                        &mut s,
                        "400 Bad Request",
                        ErrorCode::BadRequest,
                        format!("{peer}: a failure report was refused: {m}"),
                    );
                }
            };
            let text = match body(&mut s, n) {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => {
                    sh.push(Event::Refused(
                        peer,
                        format!("{peer}: a failure report was cut short ({e})"),
                    ));
                    return Err(e);
                }
            };
            if sh.over.swap(true, Ordering::SeqCst) {
                return api_error(
                    &mut s,
                    &method,
                    "503 Service Unavailable",
                    ErrorCode::Unavailable,
                    "this build session is over",
                );
            }
            let r = answer(&mut s, &method, "200 OK", "application/json", &[], b"{}");
            sh.push(Event::Failed(peer, text));
            r
        }
        (_, kiseki_api::FIRMWARE_REQUEST_PATH | kiseki_api::FIRMWARE_IMAGES_PATH | FAILED_PATH) => {
            refuse(
                &mut s,
                "400 Bad Request",
                ErrorCode::BadRequest,
                format!(
                    "{peer}: {method} {path} was refused: the request zip is GET {}, images are PUT {}, a failure is POST {FAILED_PATH}",
                    kiseki_api::FIRMWARE_REQUEST_PATH,
                    kiseki_api::FIRMWARE_IMAGES_PATH
                ),
            )
        }
        _ => api_error(
            &mut s,
            &method,
            "404 Not Found",
            ErrorCode::NotFound,
            "ks-fw build --use-remote-builder serves the firmware paths only",
        ),
    }
}

/// An upload of `n` bytes: read whole, imported, answered; ends the
/// session once the import ran.
fn upload(
    sh: &Shared,
    s: &mut TcpStream,
    peer: SocketAddr,
    n: u64,
    expect_continue: bool,
) -> std::io::Result<()> {
    if expect_continue {
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    sh.push(Event::Uploading(peer, n));
    let bytes = match body(s, n) {
        Ok(b) => b,
        Err(e) => {
            let m = format!("{peer}: the upload was cut short ({e}); still waiting");
            // Before the answer, as in `handle`.
            sh.push(Event::Refused(peer, m));
            return api_error(
                s,
                "PUT",
                "400 Bad Request",
                ErrorCode::BadRequest,
                &format!("the upload ended early: {e}"),
            );
        }
    };
    if sh.over.swap(true, Ordering::SeqCst) {
        return api_error(
            s,
            "PUT",
            "503 Service Unavailable",
            ErrorCode::Unavailable,
            "this build session is over",
        );
    }
    let origin = format!("remote builder {}", peer.ip());
    // A panic must still end the session: `over` is set, so nothing else
    // would, and the printer would wait for ever.
    let import = std::panic::AssertUnwindSafe(|| (sh.import)(&bytes, &origin));
    let imported = match std::panic::catch_unwind(import) {
        Ok(r) => r,
        Err(panic) => {
            let why = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".to_string());
            let r = api_error(
                s,
                "PUT",
                "500 Internal Server Error",
                ErrorCode::Io,
                &format!("the import failed: {why}"),
            );
            sh.push(Event::ImportPanicked(peer, why));
            return r;
        }
    };
    match imported {
        Ok(imp) => {
            let status = if imp.refused.is_empty() && imp.tool.exit == Some(0) {
                "200 OK"
            } else {
                "422 Unprocessable Content"
            };
            let body = serde_json::to_vec(&imp).unwrap_or_default();
            let r = answer(s, "PUT", status, "application/json", &[], &body);
            sh.push(Event::Imported(peer, imp));
            r
        }
        Err(why) => {
            let e = FirmwareToolError {
                code: ErrorCode::BadRequest,
                message: format!("ks-fw import refused the upload: {why}"),
                tool: ToolRun {
                    exit: Some(1),
                    stderr: format!("{why}\n"),
                },
            };
            let body = serde_json::to_vec(&e).unwrap_or_default();
            let r = answer(s, "PUT", "400 Bad Request", "application/json", &[], &body);
            sh.push(Event::ZipRefused(peer, why));
            r
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_body_has_an_overall_deadline() {
        let e = read_body(&mut &b"abc"[..], 3, Duration::ZERO).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        let b = read_body(&mut &b"abcd"[..], 3, BODY_WITHIN).unwrap();
        assert_eq!(b, b"abc");
        let e = read_body(&mut &b"ab"[..], 3, BODY_WITHIN).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof);
    }
}
