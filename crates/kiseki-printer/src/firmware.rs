// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Firmware built on another machine, the daemon's part
//! (K-788): the build
//! request of the printer config and the upload of an images zip, both
//! done by the release package's own `ks-fw` run as a child process. The
//! daemon links no zip reader and no cargo logic: everything inside a zip
//! is `ks-fw`'s to check.
//!
//! * [`locate_tool`]: `ks-fw` beside `ks-printer` in a release package
//!   (`<package>/bin/`, the package root holding `fw/Cargo.toml` and
//!   `configs/`, `kiseki_config::search::package_root`) or in a deploy
//!   tree. In a checkout there is none. There and in a deploy tree, which
//!   has no firmware source, the firmware paths answer `404 unavailable`.
//! * [`Firmware::request`]: `ks-fw build-request --config FILE
//!   [--board-dir D].. [--include-dir D].. --out TMP`, the zip read back
//!   (at most [`MAX_REQUEST_ZIP`]) and the temporary removed. The child
//!   is the same package's `ks-fw`, so it searches the package's
//!   `configs/` and `configs/boards/` last as the daemon does
//!   (`kiseki_config::LoadOptions::package`); only the explicit
//!   directories are passed.
//! * [`Firmware::begin_upload`] (one at a time), [`Upload::stage`] (the
//!   body streamed to `<data>/firmware-upload/<name>.zip`, counted on the
//!   bytes received), [`Upload::import`] (`ks-fw import FILE --origin
//!   TEXT`, its `stored:`/`refused:` lines parsed). Dropping the
//!   [`Upload`] removes the staged file and frees the slot.
//! * [`clear_staging`]: what an earlier run left (a crash, a restart
//!   during an upload) is removed when the daemon starts.
//!
//! Every child: no shell (the program and its arguments as given), stdin
//! closed, `NO_COLOR=1`, `KISEKI_DATA` the daemon's data directory
//! ([`FirmwareOptions::kiseki_data`]), the daemon's working directory and
//! environment otherwise; at most [`TOOL_TIME_LIMIT`] (killed past it), at most
//! [`OUTPUT_LIMIT`] of each output kept (the rest read and dropped).
// A child process and the pipes it writes: real time only (the clock is
// the real one; the waits go through it).

use kiseki_api::{
    ApiError, ErrorCode, FirmwareImport, FirmwareRefused, FirmwareToolError, ToolRun,
};
use kiseki_time::Clock;
use std::ffi::OsString;
use std::io::{BufRead, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The longest a `ks-fw` child may run; killed past it (`504`).
pub const TOOL_TIME_LIMIT: Duration = Duration::from_secs(60);
/// Bytes of a child's standard output and of its standard error kept.
pub const OUTPUT_LIMIT: usize = 64 * 1024;
/// The largest request zip read back (`ks-fw`'s own limit for one).
pub const MAX_REQUEST_ZIP: u64 = 4 << 20;
/// The staging directory under the daemon's data directory.
pub const STAGING_DIR: &str = "firmware-upload";
/// How often a running child is looked at.
const POLL: Duration = Duration::from_millis(20);
/// How long the output pipes may stay open after the child ended (a
/// grandchild holding them): what arrived by then is what is reported.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

/// [`locate_tool`]'s second value for a deploy tree's `ks-fw`.
pub const FROM_DEPLOY: &str = "deploy";

/// `ks-fw` beside the binary `exe` when that runs from a release package
/// or a deploy tree, and which: `package` or [`FROM_DEPLOY`]; `None` in a
/// checkout or when there is no `ks-fw`.
pub fn locate_tool(exe: Option<&Path>) -> Option<(PathBuf, &'static str)> {
    let from = if kiseki_config::search::package_root(exe).is_some() {
        "package"
    } else {
        kiseki_config::search::deploy_root(exe)?;
        FROM_DEPLOY
    };
    let tool = exe?.parent()?.join("ks-fw");
    tool.is_file().then_some((tool, from))
}

/// What the daemon needs to run `ks-fw` for its printer.
#[derive(Debug, Clone)]
pub struct FirmwareOptions {
    /// The package's `ks-fw` ([`locate_tool`]).
    pub tool: PathBuf,
    /// The printer config file (what `ks-fw flash` reads), absolute.
    pub config: PathBuf,
    /// The daemon's `--board-dir`s.
    pub board_dirs: Vec<PathBuf>,
    /// The daemon's `--include-dir`s.
    pub include_dirs: Vec<PathBuf>,
    /// The printer's state directory in the data directory; staging is
    /// [`STAGING_DIR`] in it.
    pub data: PathBuf,
    /// The data directory itself (`--data`, else `$KISEKI_DATA`...),
    /// given to every child as `KISEKI_DATA` so that `ks-fw import` stores
    /// where this printer's `ks-fw flash` looks; `None`: the child takes
    /// the daemon's environment as it is.
    pub kiseki_data: Option<PathBuf>,
    /// The largest upload ([`kiseki_api::MAX_FIRMWARE_UPLOAD`]; tests make
    /// it smaller).
    pub max_upload: u64,
    /// The child's time limit ([`TOOL_TIME_LIMIT`]; tests make it
    /// shorter).
    pub time_limit: Duration,
}

impl FirmwareOptions {
    /// The defaults for `tool`, `config` and `data`.
    pub fn new(tool: PathBuf, config: PathBuf, data: PathBuf) -> Self {
        FirmwareOptions {
            tool,
            config,
            board_dirs: Vec::new(),
            include_dirs: Vec::new(),
            data,
            kiseki_data: None,
            max_upload: kiseki_api::MAX_FIRMWARE_UPLOAD,
            time_limit: TOOL_TIME_LIMIT,
        }
    }
}

/// A refusal or failure of a firmware path: the HTTP status and the JSON
/// body (an [`ApiError`] or a [`FirmwareToolError`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The status line's code and text.
    pub status: &'static str,
    /// The body.
    pub body: Vec<u8>,
}

impl Failure {
    fn api(status: &'static str, e: &ApiError) -> Self {
        Failure {
            status,
            body: serde_json::to_vec(e).unwrap_or_default(),
        }
    }

    fn tool(status: &'static str, code: ErrorCode, message: String, tool: ToolRun) -> Self {
        let e = FirmwareToolError {
            code,
            message,
            tool,
        };
        Failure {
            status,
            body: serde_json::to_vec(&e).unwrap_or_default(),
        }
    }

    /// `413` for an upload over `max` bytes.
    pub fn too_large(max: u64) -> Self {
        Self::api(
            "413 Content Too Large",
            &ApiError::new(
                ErrorCode::TooLarge,
                format!("an images zip is at most {max} bytes"),
            ),
        )
    }

    /// `400` with `message`.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::api(
            "400 Bad Request",
            &ApiError::new(ErrorCode::BadRequest, message),
        )
    }

    /// `404 unavailable`: the daemon does not run from a release package.
    pub fn unavailable() -> Self {
        Self::api(
            "404 Not Found",
            &ApiError::new(
                ErrorCode::Unavailable,
                "the daemon does not run from a release package: it has no ks-fw that can make a \
                 build request or import firmware",
            ),
        )
    }

    /// `409`: a flash job runs (`e` is the daemon's `busy` answer).
    pub fn flashing(e: &ApiError) -> Self {
        Self::api("409 Conflict", e)
    }

    /// `429`: another `what` (an upload, a request) is being served.
    pub fn busy(what: &str) -> Self {
        Self::api(
            "429 Too Many Requests",
            &ApiError::new(
                ErrorCode::Busy,
                format!("another firmware {what} is in progress: one at a time"),
            ),
        )
    }

    fn io(what: &str, e: &std::io::Error) -> Self {
        Self::api(
            "500 Internal Server Error",
            &ApiError::new(ErrorCode::Io, format!("{what}: {e}")),
        )
    }
}

/// How a request body is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// `Content-Length: n`.
    Length(u64),
    /// `Transfer-Encoding: chunked`.
    Chunked,
}

/// The firmware paths of one daemon.
#[derive(Debug)]
pub struct Firmware {
    o: FirmwareOptions,
    staging: PathBuf,
    clock: Clock,
    /// The upload slot.
    busy: AtomicBool,
    /// The request slot (a request runs one `ks-fw` child and holds its
    /// zip in memory).
    request_busy: AtomicBool,
    /// The server is shutting down: a running child is killed.
    stop: AtomicBool,
    seq: AtomicU64,
}

/// A finished child.
struct Ran {
    run: ToolRun,
    stdout: String,
}

/// A child that did not finish.
enum RunError {
    Spawn(std::io::Error),
    Timeout(ToolRun),
    /// Killed because the server is shutting down.
    Stopped(ToolRun),
}

impl Firmware {
    /// The firmware paths for `o`; the staging directory is made (mode
    /// 0700) and emptied ([`clear_staging`]). Returns it with the number
    /// of files an earlier run left there.
    pub fn new(o: FirmwareOptions) -> std::io::Result<(Firmware, usize)> {
        let staging = o.data.join(STAGING_DIR);
        std::fs::create_dir_all(&staging)?;
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700))?;
        let left = clear_staging(&staging);
        Ok((
            Firmware {
                o,
                staging,
                clock: Clock::real(),
                busy: AtomicBool::new(false),
                request_busy: AtomicBool::new(false),
                stop: AtomicBool::new(false),
                seq: AtomicU64::new(0),
            },
            left,
        ))
    }

    /// The staging directory.
    pub fn staging(&self) -> &Path {
        &self.staging
    }

    /// The largest upload taken.
    pub fn max_upload(&self) -> u64 {
        self.o.max_upload
    }

    /// Tell a running child to be killed now (the server is shutting
    /// down) and refuse new ones.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// The time an upload body may take (each read is also bounded by the
    /// request timeout): the HTTP upload's rule for the declared
    /// `Content-Length`; a chunked body declares none, so it gets the rule
    /// for the largest upload.
    pub fn upload_deadline(&self, framing: Framing) -> Duration {
        match framing {
            Framing::Length(n) => crate::server::upload_deadline(n.min(self.o.max_upload)),
            Framing::Chunked => crate::server::upload_deadline(self.o.max_upload),
        }
    }

    /// A fresh name in the staging directory.
    fn staged_name(&self, prefix: &str) -> PathBuf {
        let n = self.seq.fetch_add(1, Ordering::SeqCst);
        let r = self.clock.random_u64();
        self.staging
            .join(format!("{prefix}-{}-{n}-{r:016x}.zip", std::process::id()))
    }

    /// `GET /api/firmware/request`: the request zip of the config.
    /// One at a time (`429 busy` otherwise), for `GET` and `HEAD` alike.
    pub fn request(&self) -> Result<Vec<u8>, Failure> {
        if self
            .request_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(Failure::busy("request"));
        }
        let r = self.request_slot_held();
        self.request_busy.store(false, Ordering::SeqCst);
        r
    }

    fn request_slot_held(&self) -> Result<Vec<u8>, Failure> {
        let out = self.staged_name("request");
        let mut args: Vec<OsString> = vec!["build-request".into(), "--config".into()];
        args.push(self.o.config.clone().into());
        for d in &self.o.board_dirs {
            args.push("--board-dir".into());
            args.push(d.clone().into());
        }
        for d in &self.o.include_dirs {
            args.push("--include-dir".into());
            args.push(d.clone().into());
        }
        args.push("--out".into());
        args.push(out.clone().into());
        let r = self.run(&args);
        let read = || -> std::io::Result<Vec<u8>> {
            let mut b = Vec::new();
            std::fs::File::open(&out)?
                .take(MAX_REQUEST_ZIP + 1)
                .read_to_end(&mut b)?;
            Ok(b)
        };
        let result = match r {
            Err(e) => Err(self.run_failure("ks-fw build-request", e)),
            Ok(ran) if ran.run.exit != Some(0) => Err(Failure::tool(
                "500 Internal Server Error",
                ErrorCode::Io,
                format!(
                    "ks-fw build-request failed{}",
                    last_line(&ran.run.stderr).map_or(String::new(), |l| format!(": {l}"))
                ),
                ran.run,
            )),
            Ok(ran) => match read() {
                Ok(b) if b.len() as u64 > MAX_REQUEST_ZIP => Err(Failure::tool(
                    "500 Internal Server Error",
                    ErrorCode::Io,
                    format!("the request zip is over {MAX_REQUEST_ZIP} bytes"),
                    ran.run,
                )),
                Ok(b) => Ok(b),
                Err(e) => Err(Failure::tool(
                    "500 Internal Server Error",
                    ErrorCode::Io,
                    format!("ks-fw build-request wrote no request zip: {e}"),
                    ran.run,
                )),
            },
        };
        let _ = std::fs::remove_file(&out);
        result
    }

    /// The one upload slot; `None` while another upload holds it.
    pub fn begin_upload(&self) -> Option<Upload<'_>> {
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()?;
        Some(Upload {
            fw: self,
            path: self.staged_name("images"),
        })
    }

    fn run_failure(&self, what: &str, e: RunError) -> Failure {
        match e {
            RunError::Spawn(e) => Failure::io(&format!("{what}: {}", self.o.tool.display()), &e),
            RunError::Stopped(run) => Failure::tool(
                "503 Service Unavailable",
                ErrorCode::Unavailable,
                format!("{what} was stopped: the daemon is shutting down"),
                run,
            ),
            RunError::Timeout(run) => Failure::tool(
                "504 Gateway Timeout",
                ErrorCode::Timeout,
                format!(
                    "{what} took longer than {} s and was stopped",
                    self.o.time_limit.as_secs()
                ),
                run,
            ),
        }
    }

    /// Run the tool with `args`: no shell, stdin closed, at most the time
    /// limit, at most [`OUTPUT_LIMIT`] of each output kept.
    fn run(&self, args: &[OsString]) -> Result<Ran, RunError> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(RunError::Spawn(std::io::Error::other(
                "the daemon is shutting down",
            )));
        }
        let mut cmd = std::process::Command::new(&self.o.tool);
        if let Some(d) = &self.o.kiseki_data {
            cmd.env(kiseki_config::data_dir::ENV, d);
        }
        let mut child = cmd
            .args(args)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(RunError::Spawn)?;
        let out = Arc::new(Mutex::new(Vec::new()));
        let err = Arc::new(Mutex::new(Vec::new()));
        let drains = [
            child.stdout.take().map(|p| self.drain(p, out.clone())),
            child.stderr.take().map(|p| self.drain(p, err.clone())),
        ];
        let start = self.clock.now();
        let mut timed_out = false;
        let mut stopped = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
            if self.stop.load(Ordering::SeqCst) {
                // The server is shutting down: do not hold it up.
                stopped = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            if self.clock.elapsed(start) >= self.o.time_limit {
                timed_out = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            self.clock.sleep(POLL);
        };
        // The pipes close when the child (and anything it started that
        // holds them) is gone; a grandchild holding them is not waited for.
        let end = self.clock.now();
        while drains
            .iter()
            .flatten()
            .any(|d| d.as_ref().is_ok_and(|j| !j.is_finished()))
            && self.clock.elapsed(end) < DRAIN_GRACE
        {
            self.clock.sleep(POLL);
        }
        let text = |b: &Arc<Mutex<Vec<u8>>>| {
            let g = b.lock().unwrap_or_else(|e| e.into_inner());
            String::from_utf8_lossy(&g).into_owned()
        };
        let run = ToolRun {
            exit: if timed_out || stopped {
                None
            } else {
                status.and_then(|s| s.code())
            },
            stderr: text(&err),
        };
        if stopped {
            return Err(RunError::Stopped(run));
        }
        if timed_out {
            return Err(RunError::Timeout(run));
        }
        Ok(Ran {
            run,
            stdout: text(&out),
        })
    }

    /// Read `pipe` to its end on a thread of its own, keeping the first
    /// [`OUTPUT_LIMIT`] bytes in `into`.
    fn drain(
        &self,
        mut pipe: impl Read + Send + 'static,
        into: Arc<Mutex<Vec<u8>>>,
    ) -> std::io::Result<kiseki_time::Joiner<()>> {
        self.clock.spawn("fw-tool-output", move || {
            let mut buf = [0u8; 8192];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => return,
                    Ok(n) => {
                        let mut g = into.lock().unwrap_or_else(|e| e.into_inner());
                        let room = OUTPUT_LIMIT.saturating_sub(g.len());
                        g.extend_from_slice(&buf[..n.min(room)]);
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
        })
    }
}

/// The upload slot: at most one at a time. Dropping it removes the staged
/// file (on success, failure or a dropped connection) and frees the slot.
#[derive(Debug)]
pub struct Upload<'a> {
    fw: &'a Firmware,
    path: PathBuf,
}

impl Drop for Upload<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        self.fw.busy.store(false, Ordering::SeqCst);
    }
}

impl Upload<'_> {
    /// The staged file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Stream the body from `r` to the staged file, counting the bytes
    /// received: more than the limit is `413` (whatever a header said),
    /// a body shorter than its `Content-Length` `400`. Returns the bytes
    /// staged.
    pub fn stage(&mut self, r: &mut impl BufRead, framing: Framing) -> Result<u64, Failure> {
        let max = self.fw.o.max_upload;
        if let Framing::Length(n) = framing
            && n > max
        {
            return Err(Failure::too_large(max));
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)
            .map_err(|e| Failure::io("staging the upload", &e))?;
        let mut body: Box<dyn Read + '_> = match framing {
            Framing::Length(n) => Box::new(r.take(n)),
            Framing::Chunked => Box::new(Chunked::new(r)),
        };
        let mut buf = vec![0u8; 64 * 1024];
        let mut total: u64 = 0;
        loop {
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::InvalidData => {
                    return Err(Failure::bad_request(format!("the upload: {e}")));
                }
                Err(e) => {
                    return Err(Failure::bad_request(format!(
                        "the upload ended after {total} bytes: {e}"
                    )));
                }
            };
            total += n as u64;
            if total > max {
                return Err(Failure::too_large(max));
            }
            f.write_all(&buf[..n])
                .map_err(|e| Failure::io("staging the upload", &e))?;
        }
        if let Framing::Length(n) = framing
            && total < n
        {
            return Err(Failure::bad_request(format!(
                "the upload ended after {total} of {n} bytes"
            )));
        }
        // No fsync: `ks-fw import` reads the file at once through the page
        // cache and it is deleted after; durability is not wanted, and
        // 128 MiB of sync on an SD card would compete with a print's reads.
        drop(f);
        Ok(total)
    }

    /// `ks-fw import <staged> --origin <origin>`: `Ok` with the stored and
    /// refused images when `ks-fw` named any (a refusal among them is the
    /// caller's `422`), else the failure.
    pub fn import(&self, origin: &str) -> Result<FirmwareImport, Failure> {
        let args: Vec<OsString> = vec![
            "import".into(),
            self.path.clone().into(),
            "--origin".into(),
            origin.into(),
        ];
        let ran = self
            .fw
            .run(&args)
            .map_err(|e| self.fw.run_failure("ks-fw import", e))?;
        let (stored, refused) = parse_import(&ran.stdout);
        if ran.run.exit == Some(0) || !stored.is_empty() || !refused.is_empty() {
            return Ok(FirmwareImport {
                stored,
                refused,
                tool: ran.run,
            });
        }
        // Refused whole (not an images zip, another kind, a damaged one)
        // or the tool failed: what it said goes back.
        let why = last_line(&ran.run.stderr).unwrap_or("no reason given");
        Err(Failure::tool(
            "400 Bad Request",
            ErrorCode::BadRequest,
            format!("ks-fw import refused the upload: {why}"),
            ran.run,
        ))
    }
}

/// `text` as a decimal number: digits only (RFC 9112 `1*DIGIT`: no sign,
/// no space), at most [`u64::MAX`].
pub fn parse_decimal(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The `stored: STEM` and `refused: STEM: REASON` lines of `ks-fw import`.
pub fn parse_import(stdout: &str) -> (Vec<String>, Vec<FirmwareRefused>) {
    let mut stored = Vec::new();
    let mut refused = Vec::new();
    for l in stdout.lines() {
        if let Some(s) = l.strip_prefix("stored: ") {
            stored.push(s.trim().to_string());
        } else if let Some(r) = l.strip_prefix("refused: ") {
            let (stem, reason) = r.split_once(": ").unwrap_or((r, ""));
            refused.push(FirmwareRefused {
                stem: stem.trim().to_string(),
                reason: reason.trim().to_string(),
            });
        }
    }
    (stored, refused)
}

/// The last non-empty line of `text` that is not the `Failed.` line
/// `ks-fw` ends a failure with: the reason.
fn last_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && *l != "Failed.")
}

/// Remove every file in the staging directory `dir` (an upload or request
/// an earlier run left); run at start. Returns how many went.
pub fn clear_staging(dir: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// The `--origin` text of an upload: who sent it, as `ks-fw flash` shows
/// it later.
pub fn origin(token: Option<&str>, peer: Option<std::net::SocketAddr>) -> String {
    let from = peer.map_or_else(|| "an unknown address".to_string(), |p| p.ip().to_string());
    match token {
        Some(t) => format!("daemon token {t} from {from}"),
        None => format!("daemon without a token from {from}"),
    }
}

/// Longest chunk-size line or trailer line, bytes.
const CHUNK_LINE_MAX: usize = 1024;
/// Trailer lines taken after the last chunk.
const TRAILERS_MAX: usize = 64;

/// A `Transfer-Encoding: chunked` body (RFC 9112 section 7.1): the chunk
/// data in order; extensions and trailers read and dropped. A malformed
/// body fails the read with `InvalidData`, one cut short with
/// `UnexpectedEof`.
pub struct Chunked<R> {
    inner: R,
    /// Bytes left in the current chunk.
    left: u64,
    /// A chunk's data ended: its line end is read before the next size
    /// (only then, so a read returns as soon as the data is in).
    after_chunk: bool,
    done: bool,
}

impl<R: BufRead> Chunked<R> {
    /// Decode the body that follows in `inner`.
    pub fn new(inner: R) -> Self {
        Chunked {
            inner,
            left: 0,
            after_chunk: false,
            done: false,
        }
    }

    fn line(&mut self) -> std::io::Result<String> {
        let mut l = Vec::new();
        let n = (&mut self.inner)
            .take(CHUNK_LINE_MAX as u64 + 1)
            .read_until(b'\n', &mut l)?;
        if n == 0 {
            return Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "the chunked body was cut short",
            ));
        }
        if !l.ends_with(b"\n") {
            return Err(if n > CHUNK_LINE_MAX {
                bad("a chunk line is too long")
            } else {
                std::io::Error::new(ErrorKind::UnexpectedEof, "the chunked body was cut short")
            });
        }
        let s = String::from_utf8(l).map_err(|_| bad("a chunk line is not text"))?;
        Ok(s.trim_end_matches(['\r', '\n']).to_string())
    }
}

fn bad(m: &str) -> std::io::Error {
    std::io::Error::new(
        ErrorKind::InvalidData,
        format!("malformed chunked body: {m}"),
    )
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            if self.after_chunk {
                if !self.line()?.is_empty() {
                    return Err(bad("no line end after a chunk"));
                }
                self.after_chunk = false;
            }
            let l = self.line()?;
            let size = l.split(';').next().unwrap_or("").trim();
            if size.is_empty() || size.len() > 16 {
                return Err(bad("a chunk size is missing or too long"));
            }
            if !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad("a chunk size is not hex"));
            }
            let n = u64::from_str_radix(size, 16).map_err(|_| bad("a chunk size is not hex"))?;
            if n == 0 {
                // Trailers up to the blank line.
                for _ in 0..TRAILERS_MAX {
                    if self.line()?.is_empty() {
                        self.done = true;
                        return Ok(0);
                    }
                }
                return Err(bad("too many trailer lines"));
            }
            self.left = n;
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "the chunked body was cut short",
            ));
        }
        self.left -= n as u64;
        self.after_chunk = self.left == 0;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(raw: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        Chunked::new(std::io::BufReader::new(raw)).read_to_end(&mut out)?;
        Ok(out)
    }

    #[test]
    fn chunked_bodies_decode() {
        assert_eq!(
            decode(b"4\r\nWiki\r\n5;x=y\r\npedia\r\n0\r\nT: 1\r\n\r\nNEXT").unwrap(),
            b"Wikipedia"
        );
        assert_eq!(decode(b"0\r\n\r\n").unwrap(), b"");
        // Bare LF line ends are taken.
        assert_eq!(decode(b"3\nabc\n0\n\n").unwrap(), b"abc");
        for (raw, kind) in [
            (&b"zz\r\nab\r\n"[..], ErrorKind::InvalidData),
            (b"\r\n", ErrorKind::InvalidData),
            (b"2\r\nabX\r\n0\r\n\r\n", ErrorKind::InvalidData),
            (b"10000000000000000\r\n", ErrorKind::InvalidData),
            (b"+3\r\nabc\r\n0\r\n\r\n", ErrorKind::InvalidData),
            (b"-0\r\n\r\n", ErrorKind::InvalidData),
            (b"5\r\nab", ErrorKind::UnexpectedEof),
            (b"2\r\nab\r\n", ErrorKind::UnexpectedEof),
            (b"0\r\n", ErrorKind::UnexpectedEof),
        ] {
            assert_eq!(
                decode(raw).unwrap_err().kind(),
                kind,
                "{}",
                String::from_utf8_lossy(raw)
            );
        }
        let long = format!("1;{}\r\n", "x".repeat(CHUNK_LINE_MAX + 10));
        assert_eq!(
            decode(long.as_bytes()).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn decimal_numbers_are_digits_only() {
        assert_eq!(parse_decimal("0"), Some(0));
        assert_eq!(parse_decimal("0123"), Some(123));
        for bad in [
            "",
            "+5",
            "-5",
            " 5",
            "5 ",
            "0x5",
            "5k",
            "99999999999999999999",
        ] {
            assert_eq!(parse_decimal(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_upload_deadline_follows_the_declared_length() {
        let (fw, _) = Firmware::new(FirmwareOptions::new(
            "ks-fw".into(),
            "p.kdl".into(),
            std::env::temp_dir().join(format!("kiseki-fw-dl-{}", std::process::id())),
        ))
        .unwrap();
        let max = fw.max_upload();
        assert!(fw.upload_deadline(Framing::Length(10)) < Duration::from_secs(120));
        assert_eq!(
            fw.upload_deadline(Framing::Chunked),
            crate::server::upload_deadline(max)
        );
        assert_eq!(
            fw.upload_deadline(Framing::Length(max)),
            fw.upload_deadline(Framing::Chunked)
        );
        let _ = std::fs::remove_dir_all(fw.staging().parent().unwrap());
    }

    #[test]
    fn the_reason_is_the_line_before_failed() {
        assert_eq!(
            last_line("x.zip is a build request: build it\n\nFailed.\n"),
            Some("x.zip is a build request: build it")
        );
        assert_eq!(last_line("a\nb\n"), Some("b"));
        assert_eq!(last_line("\nFailed.\n"), None);
    }

    #[test]
    fn import_lines_parse() {
        let (s, r) = parse_import(
            "stored: a-main-00\nsomething else\nrefused: b-eddy-01: built from firmware source x: y\n",
        );
        assert_eq!(s, ["a-main-00"]);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].stem, "b-eddy-01");
        assert_eq!(r[0].reason, "built from firmware source x: y");
    }

    #[test]
    fn the_tool_is_found_only_in_a_package() {
        let d = std::env::temp_dir().join(format!("kiseki-fw-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let exe = d.join("bin/ks-printer");
        assert_eq!(locate_tool(Some(&exe)), None, "no package");
        std::fs::create_dir_all(d.join("fw")).unwrap();
        std::fs::create_dir_all(d.join("configs")).unwrap();
        std::fs::write(d.join("fw/Cargo.toml"), "").unwrap();
        assert_eq!(locate_tool(Some(&exe)), None, "no ks-fw");
        std::fs::write(d.join("bin/ks-fw"), "").unwrap();
        assert_eq!(
            locate_tool(Some(&exe)),
            Some((d.join("bin/ks-fw"), "package"))
        );
        std::fs::remove_file(d.join("fw/Cargo.toml")).unwrap();
        assert_eq!(locate_tool(Some(&exe)), None, "neither");
        std::fs::write(d.join("DEPLOY"), "").unwrap();
        assert_eq!(
            locate_tool(Some(&exe)),
            Some((d.join("bin/ks-fw"), FROM_DEPLOY))
        );
        assert_eq!(locate_tool(None), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn origin_text_names_token_and_address() {
        let a: std::net::SocketAddr = "192.168.1.5:41000".parse().unwrap();
        assert_eq!(
            origin(Some("desk"), Some(a)),
            "daemon token desk from 192.168.1.5"
        );
        assert_eq!(
            origin(None, Some(a)),
            "daemon without a token from 192.168.1.5"
        );
    }
}
