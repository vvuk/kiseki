// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The part of OctoPrint's HTTP protocol with which a slicer (OrcaSlicer's
//! host type "Octo/Klipper", PrusaSlicer's "OctoPrint") tests its
//! connection, uploads a G-code file and starts it:
//!
//! * `GET /api/version` ([`version`]);
//! * `POST /api/files/local` ([`upload`]), `multipart/form-data` with the
//!   part `file`, and optionally `print` (`true` starts the file) and
//!   `path` (a folder: refused, the G-code directory is flat). Other parts
//!   are ignored.
//!
//! Neither needs a token, and an `X-Api-Key` header is not looked at. A
//! browser needs no preflight for such a `POST`, so a request with the
//! `Origin` of another site is refused, on a port that otherwise allows
//! every origin too. For the same reason the head must arrive within the
//! head wait, and only [`MAX_UPLOADS`] uploads are served at once.

use super::*;
use crate::files::Spool;
use kiseki_api::{Call, JobStartParams, UploadResult};
use kiseki_httpd::multipart;
use serde_json::json;
use std::sync::mpsc;

/// Slicers' uploads served at once: whoever sends one needs no token, so
/// they must not take every connection place, nor fill the disk with
/// temporary files.
pub(super) const MAX_UPLOADS: usize = 4;
/// How long a start may wait behind another command (a calibration, a long
/// macro) before it is withdrawn.
const START_WAIT: Duration = Duration::from_secs(5);
/// How long the answer to a withdrawal is waited for: at once, unless the
/// start had just begun.
const WITHDRAW_WAIT: Duration = Duration::from_secs(30);
/// Longest value of a form field that is read, bytes.
const MAX_FIELD: usize = 4096;

/// `GET /api/version`. A slicer accepts the printer when `text` begins with
/// `OctoPrint`.
pub(super) fn version(mut s: TcpStream, method: &str, left: Duration) -> std::io::Result<()> {
    let within = set_head_timeout(&s, left);
    kiseki_httpd::consume_request(&mut s, within);
    if kiseki_httpd::refuse_non_get(&mut s, method)? {
        return Ok(());
    }
    let v = env!("CARGO_PKG_VERSION");
    let body = json!({
        "api": "0.1",
        "server": v,
        "text": format!("OctoPrint (Kiseki {v})"),
    });
    kiseki_httpd::reply(
        &mut s,
        method,
        "200 OK",
        "application/json",
        body.to_string().as_bytes(),
    )
}

/// `POST /api/files/local`: `201 Created` once the file is stored and, with
/// `print`, its job has started; otherwise an error status with an
/// [`ApiError`]. A file whose job could not start stays, and the error says
/// so.
pub(super) fn upload(
    h: &DaemonHandle,
    ctl: &Ctl,
    mut s: TcpStream,
    allowed: &[String],
    limit: &Arc<kiseki_httpd::Limit>,
    left: Duration,
) -> std::io::Result<()> {
    let mut input = s.try_clone()?;
    let within = set_head_timeout(&s, left);
    let mut r = BufReader::new(Deadline::new(&mut input, within));
    let head = match read_head(&mut r) {
        Ok(hd) => hd,
        Err(e) => {
            let r = reply_error(&mut s, "POST", &e);
            kiseki_httpd::end_refused(&mut s);
            return r;
        }
    };
    s.set_read_timeout(Some(kiseki_httpd::REQUEST_TIMEOUT))?;
    let place = limit.admit().ok_or_else(|| {
        ApiError::new(
            ErrorCode::Busy,
            "too many uploads at once: try again in a moment",
        )
    });
    let received = match &place {
        Ok(_) => receive(h, &mut s, &mut r, &head, allowed),
        Err(e) => Err(e.clone()),
    };
    let result = received.and_then(|(u, print)| {
        h.files_changed();
        let from = s
            .peer_addr()
            .map_or_else(|_| "a slicer".into(), |a| a.ip().to_string());
        h.note(
            Level::Info,
            format!("file {} uploaded from {from} ({} bytes)", u.name, u.size),
        );
        if print {
            start(h, ctl, &u.name).map_err(|mut e| {
                e.message = format!("{} is uploaded but not started: {}", u.name, e.message);
                e
            })?;
        }
        Ok(u)
    });
    drop(place);
    match result {
        Ok(u) => {
            let body = json!({
                "done": true,
                "files": {"local": {"name": u.name, "path": u.name, "origin": "local"}},
            });
            kiseki_httpd::reply(
                &mut s,
                "POST",
                "201 Created",
                "application/json",
                body.to_string().as_bytes(),
            )
        }
        Err(e) => {
            let r = reply_error(&mut s, &head.method, &e);
            end_refusal(&mut s, true);
            r
        }
    }
}

/// Check the request and store its file; whether it is to be printed.
fn receive(
    h: &DaemonHandle,
    s: &mut TcpStream,
    r: &mut BufReader<Deadline<'_, TcpStream>>,
    head: &Head,
    allowed: &[String],
) -> Result<(UploadResult, bool), ApiError> {
    let bad = |m: String| ApiError::new(ErrorCode::BadRequest, m);
    if !origin_allowed(head.get("origin"), allowed) {
        return Err(ApiError::new(ErrorCode::Refused, "origin not allowed"));
    }
    // The path again: the routing peek may have seen a line cut short.
    if head.method != "POST" || head.path != OCTOPRINT_UPLOAD_PATH {
        return Err(bad(format!(
            "{} {}: a slicer's upload is POST {OCTOPRINT_UPLOAD_PATH}",
            head.method, head.path
        )));
    }
    let boundary = head
        .get("content-type")
        .and_then(multipart::boundary_of)
        .ok_or_else(|| bad("an upload is multipart/form-data with a boundary".into()))?;
    let len = upload_length(head)?;
    send_continue(s, head)?;

    r.get_mut().end = Instant::now() + upload_deadline(len);
    let mut body = r.take(len);
    let mut file: Option<(String, Spool)> = None;
    let (mut print, mut path) = (Vec::new(), Vec::new());
    let mut part = multipart::Part::default();
    // The parser carries only I/O errors: the daemon's own refusal is kept
    // here.
    let mut refused: Option<ApiError> = None;
    let parsed = multipart::parse(&mut body, &boundary, len, |e| {
        match e {
            multipart::Event::Start(p) => {
                part = p.clone();
                // Of a repeated field the last counts.
                match part.name.as_str() {
                    "print" => print.clear(),
                    "path" => path.clear(),
                    _ => {}
                }
                if part.name == "file" {
                    let made = begin(h, &part, file.is_some());
                    file = Some(made.map_err(|e| {
                        refused = Some(e);
                        std::io::Error::other("refused")
                    })?);
                }
            }
            multipart::Event::Data(d) => match (part.name.as_str(), &mut file) {
                ("file", Some((_, spool))) => spool.write_all(d)?,
                ("print", _) if print.len() + d.len() <= MAX_FIELD => print.extend_from_slice(d),
                ("path", _) if path.len() + d.len() <= MAX_FIELD => path.extend_from_slice(d),
                ("print" | "path", _) => {
                    refused = Some(bad(format!("the field `{}` is too long", part.name)));
                    return Err(std::io::Error::other("refused"));
                }
                _ => {}
            },
            multipart::Event::End => {}
        }
        Ok(())
    });
    if let Some(e) = refused {
        return Err(e);
    }
    parsed.map_err(|e| match e {
        multipart::Error::Io(_) => ApiError::new(ErrorCode::Io, e.to_string()),
        _ => bad(e.to_string()),
    })?;
    // What follows the last boundary: left unread, it could reset the
    // connection before the client has the answer.
    let _ = std::io::copy(&mut body, &mut std::io::sink());
    if body.limit() > 0 {
        return Err(bad("the upload is shorter than its Content-Length".into()));
    }

    let path = String::from_utf8_lossy(&path);
    if !path.trim().trim_matches('/').is_empty() {
        return Err(bad(format!(
            "the folder `{}`: print files have no folders, upload without one",
            path.trim().escape_debug()
        )));
    }
    let (name, spool) = file.ok_or_else(|| bad("the upload has no file".into()))?;
    let stored = spool.commit(&name, &|n| h.reserve_upload(n))?;
    let print = String::from_utf8_lossy(&print).trim().to_ascii_lowercase();
    Ok((stored, matches!(print.as_str(), "true" | "1" | "yes")))
}

/// The `file` part begins: its name is checked before any of it is written.
fn begin(
    h: &DaemonHandle,
    part: &multipart::Part,
    second: bool,
) -> Result<(String, Spool), ApiError> {
    if second {
        return Err(ApiError::new(ErrorCode::BadRequest, "one file per upload"));
    }
    let name = part.filename.clone().unwrap_or_default();
    crate::files::check_writable_name(&name)?;
    if let Some(e) = h.file_in_use(&name) {
        return Err(e);
    }
    Ok((name, Spool::create(h.gcode_dir())?))
}

/// The answers to one request, to the connection's thread.
struct Answers(mpsc::Sender<Option<ApiError>>);

impl Sink for Answers {
    fn send(&self, m: &Arc<ServerMessage>) {
        if let ServerMessage::Response(r) = &**m {
            let _ = self.0.send(r.error.clone());
        }
    }
}

/// `job.start` of `name`, as any client's; returns once the job has started
/// or was refused. One that waits longer than [`START_WAIT`] is withdrawn: a
/// slicer that was told of a failure must not have a print begin later.
fn start(h: &DaemonHandle, ctl: &Ctl, name: &str) -> Result<(), ApiError> {
    let (tx, rx) = mpsc::channel();
    let id = h.connect(Arc::new(Answers(tx)));
    h.submit(
        id,
        1,
        Call::JobStart(JobStartParams {
            file: name.to_string(),
            run: None,
        }),
    );
    let mut end = Instant::now() + START_WAIT;
    let mut withdrawn = false;
    let answer = loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(None) => break Ok(()),
            Ok(Some(e)) => break Err(e),
            // Ends the wait; the connection is closed already.
            Err(_) if ctl.stopping() => {
                break Err(ApiError::new(
                    ErrorCode::Cancelled,
                    "the daemon is stopping",
                ));
            }
            Err(_) if Instant::now() >= end && !withdrawn => {
                withdrawn = true;
                end = Instant::now() + WITHDRAW_WAIT;
                h.withdraw_start(id, 1);
            }
            Err(_) if Instant::now() >= end => {
                break Err(ApiError::new(
                    ErrorCode::Timeout,
                    "the printer does not answer; look at it, the print may still start",
                ));
            }
            Err(_) => {}
        }
    };
    h.disconnect(id);
    answer
}
