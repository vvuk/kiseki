// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw build --printer URL`: the client of a printer daemon's firmware paths. [`fetch_request`]
//! gets the request zip (`GET /api/firmware/request`), [`upload_images`]
//! sends the images zip (`PUT /api/firmware/images`) and turns the answer
//! into the lines to print. The build between them is `ks-fw build
//! <request.zip>`'s own (`main.rs`).
//!
//! `ks-fw remote-builder` (K-884) talks to the same paths of `ks-fw build
//! --use-remote-builder` ([`crate::listen`]): [`poll_request`] tells a
//! port nobody listens on (the idle state) from a failure and returns the
//! build session the listener names, [`report_failure`] sends a failed
//! build to it (`POST /api/firmware/failed`).
//!
//! The exchange is plain HTTP/1.1 over a `TcpStream`, one request per
//! connection (`Connection: close`), as `ks-moonraker` talks to the
//! daemon: the daemon has no TLS (`https://` is refused with the `ssh -L`
//! advice). The waits are the socket's own timeouts.

use kiseki_api::{ApiError, ErrorCode, FirmwareImport, FirmwareToolError, ToolRun};
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::Duration;

/// Longest wait for the connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest wait for one read or write: the daemon runs `ks-fw` for up to
/// 60 s before it answers (then `504`).
const IO_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest wait for the whole answer, from the end of the request: the
/// daemon's child has 60 s and 2 s to drain, then the answer; a peer that
/// drips bytes slower than that is given up on (each read alone is also
/// bound by [`IO_TIMEOUT`]).
const ANSWER_WITHIN: Duration = Duration::from_secs(120);
/// Longest wait for the host name lookup.
const RESOLVE_WITHIN: Duration = Duration::from_secs(10);
/// Interim (`1xx`) heads skipped before the final one.
const MAX_INTERIM: usize = 8;
/// Largest answer head read.
const MAX_HEAD: usize = 64 * 1024;
/// Largest JSON answer read (the tool's standard error is at most 64 KiB).
const MAX_JSON: u64 = 1024 * 1024;

/// A daemon named by `--printer`: `[http://]host[:port][/]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    /// `host:port` (port [`kiseki_api::DEFAULT_PORT`] when left out).
    pub addr: String,
    /// A `ks-fw build --use-remote-builder` listener, not a daemon: the
    /// messages say so.
    listener: bool,
}

impl Printer {
    /// Parse `--printer` (port [`kiseki_api::DEFAULT_PORT`] when left out).
    pub fn parse(s: &str) -> Result<Printer, String> {
        Self::parse_as(s, kiseki_api::DEFAULT_PORT, false)
    }

    /// Parse `remote-builder --printer`, `default_port` when left out.
    pub fn parse_listener(s: &str, default_port: u16) -> Result<Printer, String> {
        Self::parse_as(s, default_port, true)
    }

    fn parse_as(s: &str, default_port: u16, listener: bool) -> Result<Printer, String> {
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("https://") && listener {
            return Err(format!(
                "--printer {s}: no TLS in `ks-fw build --use-remote-builder`: give HOST[:PORT]"
            ));
        }
        if lower.starts_with("https://") {
            return Err(format!(
                "--printer {s}: no TLS in the daemon: use ssh -L and http://localhost:PORT \
                 (`ssh -L 8780:localhost:8780 <printer>`, then --printer http://localhost:8780)"
            ));
        }
        let rest = if lower.starts_with("http://") {
            &s[7..]
        } else if lower.contains("://") {
            return Err(format!("--printer {s}: expected http://HOST[:PORT]"));
        } else {
            s
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let bad = || {
            format!(
                "--printer {s}: expected http://HOST[:PORT] (no path, no user; port {default_port} when left out)"
            )
        };
        if rest.is_empty() || rest.contains(['/', '@', '?', '#', ' ']) {
            return Err(bad());
        }
        // `[v6]` or `[v6]:port`; else `host` or `host:port`.
        let (host, port) = if let Some(r) = rest.strip_prefix('[') {
            let (h, after) = r.split_once(']').ok_or_else(bad)?;
            match after {
                "" => (format!("[{h}]"), None),
                p => (format!("[{h}]"), Some(p.strip_prefix(':').ok_or_else(bad)?)),
            }
        } else {
            match rest.split_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (rest.to_string(), None),
            }
        };
        if host.is_empty() || host == "[]" {
            return Err(bad());
        }
        // The host goes into the `Host:` header as it is: a name of
        // letters, digits, `.`, `-` and `_`, or an IPv6 address in brackets.
        if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            if v6.contains('%') {
                return Err(format!(
                    "--printer {s}: an IPv6 address with a zone (`%`) is not taken: use the \
                     printer's name, or an address without a zone"
                ));
            }
            if v6.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(bad());
            }
        } else if !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return Err(bad());
        }
        let port = match port {
            None => default_port,
            Some(p) => Some(p)
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|p| p.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .ok_or_else(bad)?,
        };
        Ok(Printer {
            addr: format!("{host}:{port}"),
            listener,
        })
    }
}

impl Printer {
    /// A message of the daemon client, reworded for a listener.
    fn name_server(&self, m: String) -> String {
        if self.listener {
            m.replace("daemon", "printer's ks-fw")
        } else {
            m
        }
    }
}

impl std::fmt::Display for Printer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "http://{}", self.addr)
    }
}

/// The token of `--token-file FILE`: its first line, trimmed (as `ks
/// monitor` reads it).
pub fn read_token(path: &std::path::Path) -> Result<String, String> {
    let t = std::fs::read_to_string(path)
        .map_err(|e| format!("--token-file {}: {e}", path.display()))?;
    let t = t.lines().next().unwrap_or("").trim().to_string();
    if t.is_empty() {
        return Err(format!(
            "--token-file {}: the first line is empty",
            path.display()
        ));
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!(
            "--token-file {}: the token has characters a header cannot hold",
            path.display()
        ));
    }
    Ok(t)
}

/// An answer: its status and body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The body.
    pub body: Vec<u8>,
    /// The headers of the final head, names in lower case, values trimmed.
    pub headers: Vec<(String, String)>,
}

impl Answer {
    /// The first value of header `name` (lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Why an exchange failed: nothing listens at the address (every address
/// refused the connection), or anything else.
enum Failed {
    Refused(String),
    Other(String),
}

impl Failed {
    fn message(self) -> String {
        match self {
            Failed::Refused(m) | Failed::Other(m) => m,
        }
    }
}

/// One exchange: `head` (without the request line's `Host`, `Connection`
/// and `Authorization`, which are added), then `body`; the answer read up
/// to `limit` body bytes. A refusal the daemon sends before reading the
/// body (`401`, `413`, `429`) is read even when the body's write fails.
fn exchange(
    p: &Printer,
    token: Option<&str>,
    line: &str,
    extra: &str,
    body: &[u8],
    limit: u64,
    within: Duration,
) -> Result<Answer, String> {
    exchange_or_refused(p, token, line, extra, body, limit, within).map_err(Failed::message)
}

/// [`exchange`], telling a refused connection from other failures.
fn exchange_or_refused(
    p: &Printer,
    token: Option<&str>,
    line: &str,
    extra: &str,
    body: &[u8],
    limit: u64,
    within: Duration,
) -> Result<Answer, Failed> {
    let addrs = resolve(&p.addr, RESOLVE_WITHIN).map_err(|e| Failed::Other(format!("{p}: {e}")))?;
    let mut last = "no address".to_string();
    let mut stream = None;
    let mut refused = false;
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => {
                refused = e.kind() == std::io::ErrorKind::ConnectionRefused
                    && (refused || last == "no address");
                last = e.to_string();
            }
        }
    }
    let Some(mut s) = stream else {
        let m = if p.listener {
            format!("{p}: not reachable: {last} (is the printer on, and its name right?)")
        } else {
            format!(
                "{p}: {last} (is the daemon running with a TCP port, `ks-printer serve --listen \
             0.0.0.0:8780` (an address that is not loopback needs an API token)? a daemon bound to \
             loopback only: ssh -L {port}:localhost:{port} <printer> and \
             --printer http://localhost:{port})",
                port = p.addr.rsplit(':').next().unwrap_or("8780")
            )
        };
        return Err(if refused {
            Failed::Refused(m)
        } else {
            Failed::Other(m)
        });
    };
    s.set_read_timeout(Some(IO_TIMEOUT))
        .and_then(|()| s.set_write_timeout(Some(IO_TIMEOUT)))
        .map_err(|e| Failed::Other(format!("{p}: {e}")))?;
    let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let head = format!(
        "{line} HTTP/1.1\r\nHost: {}\r\n{auth}{extra}Connection: close\r\n\r\n",
        p.addr
    );
    let sent = s
        .write_all(head.as_bytes())
        .and_then(|()| s.write_all(body))
        .and_then(|()| s.flush());
    let clock = kiseki_time::Clock::real();
    let mut within = Within {
        s: &s,
        until: clock.now() + within,
        total: within,
        clock,
    };
    let answer = read_answer(&mut within, limit);
    match (answer, sent) {
        (Ok(a), _) => Ok(a),
        (Err(e), Err(w)) => Err(Failed::Other(p.name_server(format!(
            "{p}: the request could not be sent ({w}); {e}: if the daemon restarted, try again"
        )))),
        (Err(e), Ok(())) => Err(Failed::Other(p.name_server(format!("{p}: {e}")))),
    }
}

/// Name lookup, at most `within` (`getaddrinfo` has no timeout of its own:
/// it runs on a thread that is left to finish if it takes longer).
fn resolve(addr: &str, within: Duration) -> Result<Vec<std::net::SocketAddr>, String> {
    type Slot = Option<std::io::Result<Vec<std::net::SocketAddr>>>;
    let clock = kiseki_time::Clock::real();
    let slot = std::sync::Arc::new(kiseki_time::Monitor::<Slot>::new(&clock, None));
    let (s2, a2) = (slot.clone(), addr.to_string());
    let _ = clock
        .spawn("resolve", move || {
            let r = a2.to_socket_addrs().map(Iterator::collect);
            *s2.lock() = Some(r);
            s2.notify_all();
        })
        .map_err(|e| e.to_string())?;
    match slot.wait_timeout(within, |v| v.take()) {
        Some(Ok(a)) => Ok(a),
        Some(Err(e)) => Err(format!("{e} (is the name right?)")),
        None => Err(format!(
            "the name lookup took longer than {} s (is the name right? is the network up?)",
            within.as_secs()
        )),
    }
}

/// A socket read with one deadline over all its reads: before each read
/// the socket's timeout is set to what is left, so a peer that sends a
/// byte now and then cannot hold the client past `until`.
struct Within<'a> {
    s: &'a TcpStream,
    until: std::time::Instant,
    total: Duration,
    clock: kiseki_time::Clock,
}

impl std::io::Read for Within<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(self.clock.now());
        if left.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "no complete answer within {} s",
                    self.total.as_secs().max(1)
                ),
            ));
        }
        self.s
            .set_read_timeout(Some(left.clamp(Duration::from_millis(10), IO_TIMEOUT)))?;
        // A socket timeout shorter than IO_TIMEOUT is the deadline firing
        // (the socket rounds, so it may fire a little early): say so.
        (&*self.s).read(buf).map_err(|e| {
            if left < IO_TIMEOUT
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                )
            {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "no complete answer within {} s",
                        self.total.as_secs().max(1)
                    ),
                )
            } else {
                e
            }
        })
    }
}

/// Read an answer: the head (at most [`MAX_HEAD`]), then the body by its
/// `Content-Length` (else to the end), at most `limit` bytes.
fn read_answer(s: &mut impl std::io::Read, limit: u64) -> Result<Answer, String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut interim = 0;
    // The final head: an interim `1xx` one (the daemon sends none, a proxy
    // might) is skipped.
    let (end, status, length, headers) = loop {
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if buf.len() > MAX_HEAD {
                return Err("the answer's head is too long: not a Kiseki daemon?".into());
            }
            let n = s
                .read(&mut chunk)
                .map_err(|e| format!("no answer from the daemon ({e})"))?;
            if n == 0 {
                return Err(if buf.is_empty() {
                    "the connection closed with no answer".to_string()
                } else {
                    "the answer ended inside its head".to_string()
                });
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let status: u16 = status_line
            .strip_prefix("HTTP/1.")
            .and_then(|r| r.get(2..))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("not an HTTP answer (`{}`)", one_line(status_line, 80)))?;
        if (100..200).contains(&status) && status != 101 {
            interim += 1;
            if interim > MAX_INTERIM {
                return Err("the answer has too many interim heads: not a Kiseki daemon?".into());
            }
            buf.drain(..end);
            continue;
        }
        let mut length: Option<u64> = None;
        let mut headers = Vec::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                if k.trim().eq_ignore_ascii_case("content-length") {
                    let v = v.trim();
                    let n = Some(v)
                        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|n| length.is_none_or(|old| old == *n));
                    if n.is_none() {
                        return Err("the daemon's answer has a malformed or repeated \
                                    Content-Length: not a Kiseki daemon?"
                            .into());
                    }
                    length = n;
                } else if k.trim().eq_ignore_ascii_case("transfer-encoding") {
                    return Err(
                        "the daemon answered with a transfer coding this client does not read: \
                         not the daemon of this release?"
                            .into(),
                    );
                }
            }
        }
        break (end, status, length, headers);
    };
    if length.is_some_and(|n| n > limit) {
        return Err(format!(
            "the answer is too large ({} bytes, at most {limit})",
            length.unwrap_or(0)
        ));
    }
    let mut body = buf[end..].to_vec();
    let want = length.unwrap_or(limit + 1);
    let missing = want.saturating_sub(body.len() as u64);
    s.take(missing)
        .read_to_end(&mut body)
        .map_err(|e| format!("the answer was cut short ({e})"))?;
    if body.len() as u64 > limit {
        return Err(format!("the answer is too large (over {limit} bytes)"));
    }
    if let Some(n) = length
        && (body.len() as u64) < n
    {
        return Err(format!(
            "the answer was cut short ({} of {n} bytes): if the daemon restarted, try again",
            body.len()
        ));
    }
    body.truncate(usize::try_from(want).unwrap_or(usize::MAX));
    Ok(Answer {
        status,
        body,
        headers,
    })
}

fn one_line(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    t.trim().to_string()
}

/// The error an answer that is not a success carries: its code and
/// message when it is an [`ApiError`] (or a [`FirmwareToolError`]), and
/// the run.
fn error_of(a: &Answer) -> (Option<ErrorCode>, String, Option<ToolRun>) {
    if let Ok(e) = serde_json::from_slice::<FirmwareToolError>(&a.body) {
        return (Some(e.code), e.message, Some(e.tool));
    }
    if let Ok(e) = serde_json::from_slice::<ApiError>(&a.body) {
        return (Some(e.code), e.message, None);
    }
    (None, one_line(&String::from_utf8_lossy(&a.body), 300), None)
}

/// The refusal of an answer that is not a success, with what to do;
/// `what` names the step (`the request`, `the upload`).
pub fn explain(p: &Printer, a: &Answer, what: &str, token: bool) -> String {
    let (code, message, tool) = error_of(a);
    let said = if message.is_empty() {
        String::new()
    } else {
        let who = if p.listener { "it" } else { "the daemon" };
        format!(" ({who} says: {message})")
    };
    if p.listener {
        return match a.status {
            413 => format!("{p} refused the images zip as too large (413){said}"),
            400 if what == "the upload" => {
                format!("{p} refused the images zip whole (400){said}; nothing was stored")
            }
            s => format!("{p} answered {what} with {s}{said}"),
        };
    }
    let mut m = match (a.status, code) {
        (401, _) if token => format!(
            "{p} refused the token of --token-file (401){said}: it is not one of the daemon's \
             tokens; on the printer `ks-printer token list` shows them and `ks-printer token add \
             --config CONFIG desktop` makes a new one"
        ),
        (401, _) => format!(
            "{p} needs an API token (401){said}: on the printer run `ks-printer token add \
             --config CONFIG desktop`, save the token it prints in a file here and give \
             --token-file FILE"
        ),
        (403, _) => format!("{p} refused {what} (403){said}"),
        (404, Some(ErrorCode::Unavailable)) => format!(
            "{p} cannot build firmware requests: the daemon does not run from a release \
             package (404 unavailable){said}; run it from an unpacked release package (its \
             ks-fw makes the request), or build on that machine with `cargo fw`"
        ),
        (404, _) => format!(
            "{p} has no firmware paths (404){said}: not a Kiseki daemon, or one of a release \
             before `ks-fw build --printer`"
        ),
        (413, _) => format!(
            "{p} refused the images zip as too large (413, at most {} MiB){said}",
            kiseki_api::MAX_FIRMWARE_UPLOAD >> 20
        ),
        (429, _) => format!(
            "{p} is busy with another firmware {} (429){said}: try again when it is done",
            if what == "the upload" {
                "upload"
            } else {
                "request"
            }
        ),
        (503, _) => format!("{p} is shutting down (503){said}: try again when the daemon is back"),
        (504, _) => format!(
            "{p}: the daemon's ks-fw took longer than its time limit and was stopped \
             (504){said}"
        ),
        (400, _) if what == "the upload" => {
            format!("{p} refused the images zip whole (400){said}; nothing was stored")
        }
        (s, _) => format!("{p} answered {what} with {s}{said}"),
    };
    if let Some(t) = tool.filter(|t| !t.stderr.trim().is_empty() && a.status != 400) {
        m.push_str("\nthe daemon's ks-fw wrote:");
        for l in t.stderr.trim_end().lines() {
            m.push_str("\n  ");
            m.push_str(l);
        }
    }
    m
}

/// `GET /api/firmware/request`: the request zip's bytes.
pub fn fetch_request(p: &Printer, token: Option<&str>) -> Result<Vec<u8>, String> {
    let limit = crate::bundle::Kind::Request.limits().file;
    let a = exchange(
        p,
        token,
        &format!("GET {}", kiseki_api::FIRMWARE_REQUEST_PATH),
        "",
        b"",
        limit,
        ANSWER_WITHIN,
    )?;
    if a.status != 200 {
        return Err(explain(p, &a, "the request", token.is_some()));
    }
    Ok(a.body)
}

/// What an upload ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uploaded {
    /// One line per image: `stored: STEM` or `refused: STEM: WHY`.
    pub lines: Vec<String>,
    /// Images refused.
    pub refused: usize,
    /// Images named (stored and refused).
    pub total: usize,
    /// The import stored or refused what the lines say but ended with a
    /// failure (a non-zero exit with no image refused).
    pub failure: Option<String>,
}

/// `PUT /api/firmware/images` with `zip` as the body: the daemon's
/// per-image result (`200`, or `422` when some were refused); any other
/// answer is the refusal [`explain`] makes.
///
/// `session`: the build session of a `--use-remote-builder` listener
/// ([`crate::listen::SESSION_HEADER`]), sent back with the upload.
pub fn upload_images(
    p: &Printer,
    token: Option<&str>,
    zip: &[u8],
    session: Option<&str>,
) -> Result<Uploaded, String> {
    let session = session.map_or_else(String::new, |s| {
        format!("{}: {s}\r\n", crate::listen::SESSION_HEADER)
    });
    let a = exchange(
        p,
        token,
        &format!("PUT {}", kiseki_api::FIRMWARE_IMAGES_PATH),
        &format!(
            "Content-Type: application/zip\r\nContent-Length: {}\r\n{session}",
            zip.len()
        ),
        zip,
        MAX_JSON,
        ANSWER_WITHIN,
    )?;
    result_of(p, &a, token.is_some())
}

/// A build request a `--use-remote-builder` listener (or a daemon)
/// answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    /// The request zip's bytes.
    pub zip: Vec<u8>,
    /// The listener's build session ([`crate::listen::SESSION_HEADER`]);
    /// `None`: a printer daemon answered (it names none).
    pub session: Option<String>,
}

/// `GET /api/firmware/request` as `remote-builder` polls it: `Ok(None)`
/// when nothing listens at the address (the connection was refused: the
/// printer is not waiting for a builder), else the request or the failure.
pub fn poll_request(p: &Printer) -> Result<Option<Fetched>, String> {
    let limit = crate::bundle::Kind::Request.limits().file;
    let a = match exchange_or_refused(
        p,
        None,
        &format!("GET {}", kiseki_api::FIRMWARE_REQUEST_PATH),
        "",
        b"",
        limit,
        ANSWER_WITHIN,
    ) {
        Ok(a) => a,
        Err(Failed::Refused(_)) => return Ok(None),
        Err(Failed::Other(m)) => return Err(m),
    };
    // A session that just ended answers 503 until its process is gone:
    // idle as well.
    if a.status == 503 {
        return Ok(None);
    }
    if a.status != 200 {
        return Err(explain(p, &a, "the request", false));
    }
    let session = a
        .header(&crate::listen::SESSION_HEADER.to_ascii_lowercase())
        .map(str::to_string);
    Ok(Some(Fetched {
        zip: a.body,
        session,
    }))
}

/// `POST /api/firmware/failed`: tell the listener of build session
/// `session` that its build failed, with `message` (cut to
/// [`crate::listen::MAX_FAILURE`] bytes at a character).
///
/// `Ok(true)`: taken. `Ok(false)`: the session is over (nothing listens,
/// `409` or `503`). `Err`: not answered; try again.
pub fn report_failure(p: &Printer, session: &str, message: &str) -> Result<bool, String> {
    let mut end = message.len().min(crate::listen::MAX_FAILURE);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let body = &message.as_bytes()[..end];
    let a = match exchange_or_refused(
        p,
        None,
        &format!("POST {}", crate::listen::FAILED_PATH),
        &format!(
            "Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{}: {session}\r\n",
            body.len(),
            crate::listen::SESSION_HEADER
        ),
        body,
        MAX_JSON,
        ANSWER_WITHIN,
    ) {
        Ok(a) => a,
        Err(Failed::Refused(_)) => return Ok(false),
        Err(Failed::Other(m)) => return Err(m),
    };
    match a.status {
        200 => Ok(true),
        409 | 503 => Ok(false),
        _ => Err(explain(p, &a, "the failure report", false)),
    }
}

/// The per-image result of an upload's answer.
pub fn result_of(p: &Printer, a: &Answer, token: bool) -> Result<Uploaded, String> {
    if a.status != 200 && a.status != 422 {
        return Err(explain(p, a, "the upload", token));
    }
    let imp: FirmwareImport = serde_json::from_slice(&a.body).map_err(|e| {
        format!(
            "{p} answered the upload with {} but not with its result ({e}): `{}`",
            a.status,
            one_line(&String::from_utf8_lossy(&a.body), 200)
        )
    })?;
    let mut lines: Vec<String> = imp.stored.iter().map(|s| format!("stored: {s}")).collect();
    lines.extend(
        imp.refused
            .iter()
            .map(|r| format!("refused: {}: {}", r.stem, r.reason)),
    );
    let refused = imp.refused.len();
    let failure = (a.status == 422 && refused == 0).then(|| {
        let exit = imp.tool.exit.map_or("was stopped".to_string(), |c| {
            format!("ended with exit {c}")
        });
        format!(
            "{p}: the daemon's ks-fw import stored {} image{} but {exit}: {}",
            imp.stored.len(),
            if imp.stored.len() == 1 { "" } else { "s" },
            one_line(imp.tool.stderr.trim_end().lines().last().unwrap_or(""), 300)
        )
    });
    Ok(Uploaded {
        total: imp.stored.len() + refused,
        refused,
        lines,
        failure,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn printer_urls() {
        let ok = |s: &str| Printer::parse(s).unwrap().addr;
        assert_eq!(ok("http://zero"), "zero:8780");
        assert_eq!(ok("http://zero:9000/"), "zero:9000");
        assert_eq!(ok("HTTP://10.0.0.5"), "10.0.0.5:8780");
        assert_eq!(ok("zero:1234"), "zero:1234");
        assert_eq!(ok("http://[::1]:8781"), "[::1]:8781");
        assert_eq!(ok("http://[fe80::1]"), "[fe80::1]:8780");
        let e = Printer::parse("https://zero").unwrap_err();
        assert!(e.contains("no TLS in the daemon: use ssh -L"), "{e}");
        for bad in [
            "",
            "http://",
            "ws://zero",
            "http://zero/api",
            "http://u@zero",
            "http://zero:",
            "http://zero:0",
            "http://zero:+80",
            "http://zero:70000",
            "http://[::1",
            "http://[::1]x",
            "zero\r\nX-Evil",
            "http://zero\t",
            "http://ze ro",
            "http://zero\n:80",
            "http://[fe80::1%eth0]:8780",
            "http://[fe80::1%25eth0]",
            "http://[not-v6]",
            "http://\u{e9}t\u{e9}",
            "http://a:b:c",
        ] {
            assert!(Printer::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn answers_are_read_by_their_length() {
        let a = read_answer(
            &mut &b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcdef"[..],
            10,
        )
        .unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"abc"[..]));
        let e = read_answer(
            &mut &b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\nabc"[..],
            100,
        )
        .unwrap_err();
        assert!(e.contains("cut short (3 of 30 bytes)"), "{e}");
        let e = read_answer(
            &mut &b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\nabc"[..],
            10,
        )
        .unwrap_err();
        assert!(e.contains("too large"), "{e}");
        let e = read_answer(&mut &b"SSH-2.0-OpenSSH\r\n\r\n"[..], 10).unwrap_err();
        assert!(e.contains("not an HTTP answer"), "{e}");
        let a = read_answer(&mut &b"HTTP/1.0 404 Not Found\r\n\r\nnope"[..], 10).unwrap();
        assert_eq!((a.status, a.body.as_slice()), (404, &b"nope"[..]));
    }

    fn p() -> Printer {
        Printer::parse("http://zero").unwrap()
    }

    fn answer(status: u16, body: &str) -> Answer {
        Answer {
            status,
            body: body.as_bytes().to_vec(),
            headers: Vec::new(),
        }
    }

    #[test]
    fn refusals_say_what_to_do() {
        let e = explain(
            &p(),
            &answer(401, r#"{"code":"unauthorized","message":"no token"}"#),
            "the request",
            false,
        );
        assert!(e.contains("needs an API token (401)"), "{e}");
        assert!(
            e.contains("ks-printer token add --config CONFIG desktop"),
            "{e}"
        );
        assert!(e.contains("--token-file FILE"), "{e}");
        let e = explain(&p(), &answer(401, "{}"), "the request", true);
        assert!(e.contains("refused the token of --token-file (401)"), "{e}");
        let e = explain(
            &p(),
            &answer(
                404,
                r#"{"code":"unavailable","message":"the daemon does not run from a release package"}"#,
            ),
            "the request",
            false,
        );
        assert!(
            e.contains("does not run from a release package (404 unavailable)"),
            "{e}"
        );
        let e = explain(&p(), &answer(404, "Not Found"), "the request", false);
        assert!(e.contains("has no firmware paths (404)"), "{e}");
        let e = explain(
            &p(),
            &answer(429, r#"{"code":"busy","message":"another upload runs"}"#),
            "the upload",
            false,
        );
        assert!(e.contains("busy with another firmware upload (429)"), "{e}");
        assert!(e.contains("try again when it is done"), "{e}");
        let e = explain(
            &p(),
            &answer(
                504,
                r#"{"code":"timeout","message":"ks-fw import took over 60 s","tool":{"exit":null,"stderr":"line one\nline two\n"}}"#,
            ),
            "the upload",
            false,
        );
        assert!(e.contains("(504)") && e.contains("\n  line two"), "{e}");
        let e = explain(
            &p(),
            &answer(
                400,
                r#"{"code":"bad-request","message":"the zip was refused: x","tool":{"exit":1,"stderr":"x\n"}}"#,
            ),
            "the upload",
            false,
        );
        assert!(e.contains("refused the images zip whole (400)"), "{e}");
        assert!(e.contains("nothing was stored"), "{e}");
        let e = explain(&p(), &answer(413, "{}"), "the upload", false);
        assert!(e.contains("too large (413, at most 128 MiB)"), "{e}");
        let e = explain(&p(), &answer(503, "{}"), "the upload", false);
        assert!(e.contains("shutting down (503)"), "{e}");
    }

    #[test]
    fn an_upload_result_lists_every_image() {
        let u = result_of(
            &p(),
            &answer(
                422,
                r#"{"stored":["a"],"refused":[{"stem":"b","reason":"other source"}],"tool":{"exit":1,"stderr":""}}"#,
            ),
            false,
        )
        .unwrap();
        assert_eq!(u.lines, ["stored: a", "refused: b: other source"]);
        assert_eq!((u.refused, u.total), (1, 2));
        let u = result_of(
            &p(),
            &answer(
                200,
                r#"{"stored":["a","c"],"refused":[],"tool":{"exit":0,"stderr":""}}"#,
            ),
            false,
        )
        .unwrap();
        assert_eq!((u.refused, u.total), (0, 2));
        assert_eq!(u.failure, None);
        // 422 with every image stored but the import's exit not 0: the
        // counts are the daemon's, the failure its own line (a number, not
        // Debug output).
        let u = result_of(
            &p(),
            &answer(
                422,
                r#"{"stored":["a"],"refused":[],"tool":{"exit":1,"stderr":"x\nboom\n"}}"#,
            ),
            false,
        )
        .unwrap();
        assert_eq!(u.lines, ["stored: a"]);
        assert_eq!((u.refused, u.total), (0, 1));
        let f = u.failure.unwrap();
        assert!(
            f.contains("stored 1 image but ended with exit 1: boom"),
            "{f}"
        );
        assert!(!f.contains("Some("), "{f}");
        let u = result_of(
            &p(),
            &answer(
                422,
                r#"{"stored":["a","b"],"refused":[],"tool":{"exit":null,"stderr":""}}"#,
            ),
            false,
        )
        .unwrap();
        let f = u.failure.unwrap();
        assert!(f.contains("stored 2 images but was stopped"), "{f}");
        let e = result_of(&p(), &answer(200, "hello"), false).unwrap_err();
        assert!(e.contains("not with its result"), "{e}");
    }

    #[test]
    fn interim_heads_are_skipped_and_lengths_must_be_clean() {
        let a = read_answer(
            &mut &b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"[..],
            100,
        )
        .unwrap();
        assert_eq!((a.status, &a.body[..]), (200, &b"ok"[..]));
        let e = read_answer(&mut &b"HTTP/1.1 100 C\r\n\r\n".repeat(20)[..], 100).unwrap_err();
        assert!(e.contains("too many interim"), "{e}");
        for bad in [
            "Content-Length: zz",
            "Content-Length: +2",
            "Content-Length: 99999999999999999999999",
            "Content-Length: 50\r\nContent-Length: 2",
            "Content-Length:",
        ] {
            let v = format!("HTTP/1.1 200 OK\r\n{bad}\r\n\r\nokEXTRA");
            let e = read_answer(&mut v.as_bytes(), 100).unwrap_err();
            assert!(
                e.contains("malformed or repeated Content-Length"),
                "{bad}: {e}"
            );
        }
        let a = read_answer(
            &mut &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nok"[..],
            100,
        )
        .unwrap();
        assert_eq!(a.body, b"ok");
    }

    /// A one-connection peer on loopback running `f`.
    #[allow(clippy::disallowed_types)]
    fn peer<T: Send + 'static>(
        f: impl FnOnce(TcpStream) -> T + Send + 'static,
    ) -> (Printer, kiseki_time::Joiner<T>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let j = kiseki_time::Clock::real()
            .spawn("peer", move || f(l.accept().unwrap().0))
            .unwrap();
        (
            Printer::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            j,
        )
    }

    fn read_head(s: &mut TcpStream) {
        let mut b = Vec::new();
        let mut c = [0u8; 1];
        while !b.ends_with(b"\r\n\r\n") {
            if s.read(&mut c).unwrap() == 0 {
                break;
            }
            b.push(c[0]);
        }
    }

    /// A peer that sends a byte every 100 ms (each well inside any
    /// per-read timeout) is given up on at the one deadline of the answer.
    #[test]
    fn a_dripping_peer_is_given_up_on_at_the_deadline() {
        let (p, j) = peer(|mut s| {
            read_head(&mut s);
            let mut sent = 0;
            while sent < 50 && s.write_all(b"X").is_ok() {
                sent += 1;
                kiseki_time::Clock::real().sleep(Duration::from_millis(100));
            }
            sent
        });
        let clock = kiseki_time::Clock::real();
        let t = clock.now();
        let e = exchange(&p, None, "GET /x", "", b"", 100, Duration::from_secs(1)).unwrap_err();
        let took = clock.elapsed(t);
        assert!(e.contains("no complete answer within 1 s"), "{e}");
        assert!(took < Duration::from_secs(3), "{took:?}: {e}");
        // the same peer drips a valid head and body byte by byte: the
        // body read is bound by the same deadline
        let sent = j.join().unwrap();
        assert!(sent < 50, "the client kept reading ({sent} bytes)");
        let (p, j) = peer(|mut s| {
            read_head(&mut s);
            let mut sent = 0;
            for b in b"HTTP/1.1 200 OK\r\nContent-Length: 40\r\n\r\n" {
                let _ = s.write_all(&[*b]);
            }
            while sent < 40 && s.write_all(b"Y").is_ok() {
                sent += 1;
                kiseki_time::Clock::real().sleep(Duration::from_millis(100));
            }
        });
        let e = exchange(&p, None, "GET /x", "", b"", 100, Duration::from_secs(1)).unwrap_err();
        assert!(
            e.contains("cut short") && e.contains("no complete answer within 1 s"),
            "{e}"
        );
        j.join().unwrap();
    }

    #[test]
    fn a_connection_failure_names_the_real_flag() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let p = Printer::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let e = fetch_request(&p, None).unwrap_err();
        assert!(
            e.contains("`ks-printer serve --listen 0.0.0.0:8780`"),
            "{e}"
        );
        assert!(!e.contains("--tcp"), "{e}");
        assert!(
            e.contains(&format!("ssh -L {port}:localhost:{port}")),
            "{e}"
        );
    }

    /// A refusal the daemon sends before it reads the upload (`401`) and
    /// closes is read and explained while the body is still being written.
    #[test]
    fn an_early_refusal_is_read_while_the_upload_is_written() {
        let (p, j) = peer(|mut s| {
            read_head(&mut s);
            let b = br#"{"code":"unauthorized","message":"no token","summary":null}"#;
            write!(
                s,
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                b.len()
            )
            .unwrap();
            s.write_all(b).unwrap();
            let _ = s.shutdown(std::net::Shutdown::Write);
            // dropped with the upload unread
        });
        let body = vec![0u8; 32 << 20];
        let e = upload_images(&p, Some("t"), &body, None).unwrap_err();
        j.join().unwrap();
        assert!(e.contains("refused the token of --token-file (401)"), "{e}");
    }
}
