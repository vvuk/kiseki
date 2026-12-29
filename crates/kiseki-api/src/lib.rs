// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-api`: the wire types of the daemon API, the single source of its schema. No I/O.
//!
//! One JSON message per line (Unix socket) or per text frame (WebSocket):
//!
//! ```text
//! server, on connect:  {"type":"hello","api":0,"daemon":"0.1.0","printer":"trident","instance":"...","methods":[...]}
//! request:             {"id":7,"method":"gcode.run","params":{"line":"G28 X"}}
//! response:            {"id":7,"result":{"output":["..."]}}
//!                      {"id":7,"error":{"code":"state","message":"printing","summary":"printing"}}
//! notification:        {"topic":"event","data":{...}}        (no id; only to subscribers)
//! ```
//!
//! * A request is parsed in two steps ([`RawRequest`], then
//!   [`Call::parse`]) so that a message that is not JSON, a method this
//!   daemon does not know and parameters of the wrong shape get their own
//!   error codes ([`ErrorCode::BadRequest`], [`ErrorCode::UnknownMethod`]).
//!   `params` may be absent for a method without parameters; unknown
//!   fields are ignored.
//! * [`API_VERSION`] stays 0 (no compatibility promise) until a test
//!   version is tagged.
//! * The TypeScript model (`web/src/lib/api/types.ts`) is checked against
//!   `web/src/lib/api/fixture.json`, which `tests/fixture.rs` writes from
//!   these types.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub mod driver;
pub mod ext;
pub mod objects;
pub mod setup;
pub mod setup_board;
pub mod setup_firmware;
pub mod setup_flash;
pub mod setup_schema;
pub mod text;

/// The API version in the [`Hello`]. 0: no compatibility promise.
pub const API_VERSION: u32 = 0;

/// Default TCP address a client on the printer's host reaches the daemon
/// at (the WebSocket, the web app's files, uploads, the monitor feed).
pub const DEFAULT_ADDR: &str = "127.0.0.1:8780";
/// Default TCP address the daemon listens on: every address of the host
/// (user decision 2026-12-16, K-938), behind the token or password.
pub const DEFAULT_LISTEN: &str = "0.0.0.0:8780";
/// Default port of [`DEFAULT_ADDR`] and [`DEFAULT_LISTEN`].
pub const DEFAULT_PORT: u16 = 8780;

/// A `--listen` value as `ADDR:PORT`: a bare IP address (`0.0.0.0`,
/// `192.168.1.5`, `::`, `[::]`) gets `default_port`; anything else
/// (`ADDR:PORT`, `host:port`, a host name) is returned trimmed.
pub fn listen_addr(text: &str, default_port: u16) -> String {
    let t = text.trim();
    let bare = t
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(t);
    match bare.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => format!("{ip}:{default_port}"),
        Ok(std::net::IpAddr::V6(ip)) => format!("[{ip}]:{default_port}"),
        Err(_) => t.to_string(),
    }
}

/// Path of the WebSocket on the TCP port.
pub const WS_PATH: &str = "/api/ws";
/// Prefix of the upload path on the TCP port: `PUT /api/files/NAME` with
/// the file as the body (the name percent-encoded) answers an
/// [`UploadResult`], or an [`ApiError`] with an HTTP error status;
/// `GET /api/files/NAME` answers the file itself (download).
pub const FILES_PATH: &str = "/api/files/";
/// `GET`: the version answer of the OctoPrint upload protocol, with which a
/// slicer tests its connection. Open without a token.
pub const OCTOPRINT_VERSION_PATH: &str = "/api/version";
/// `POST`: a slicer's upload by the OctoPrint protocol
/// (`multipart/form-data`: `file`, and `print` to start it). Open without a
/// token.
pub const OCTOPRINT_UPLOAD_PATH: &str = "/api/files/local";
/// `GET`: whether this TCP port needs a token and whether the request had a
/// valid one, an [`AuthStatus`]. Open without a token.
pub const AUTH_PATH: &str = "/api/auth";
/// `POST` with a [`LoginRequest`] body: a valid token answers `204` and
/// sets the [`TOKEN_COOKIE`] cookie (`HttpOnly`, `SameSite=Strict`); a
/// wrong one `401`. Open without a token.
pub const LOGIN_PATH: &str = "/api/login";
/// `POST`: `204`, the cookie cleared. Open without a token.
pub const LOGOUT_PATH: &str = "/api/logout";
/// The cookie a browser holds after a login: the token itself.
pub const TOKEN_COOKIE: &str = "kiseki_token";

/// The answer of `GET` [`AUTH_PATH`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AuthStatus {
    /// This port needs a token on every request but the three auth paths
    /// and the web app's files.
    pub required: bool,
    /// The request may use the API: it carried a valid token, or none is
    /// required.
    pub ok: bool,
    /// The name of the valid token it carried, if any.
    pub name: Option<String>,
}

/// The body of `POST` [`LOGIN_PATH`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LoginRequest {
    /// The token as `ks-printer token add` printed it, or the password's
    /// credential ([`credential`]: a client hashes a password before it
    /// sends it).
    pub token: String,
}

/// The printer config's password when it sets none (`machine { password
/// }`; user decision 2026-12-16).
pub const DEFAULT_PASSWORD: &str = "kiseki";
/// The name the daemon gives the password's credential (as a token's
/// name in the log and in [`AuthStatus::name`]). Its parentheses are
/// outside the token-name alphabet, so no token in the file can share it
/// (revocation closes connections by name).
pub const PASSWORD_NAME: &str = "(password)";
/// What is hashed before the password.
pub const PASSWORD_PREFIX: &str = "kiseki-password:";

/// A token's shape: exactly 64 hex characters (32 bytes).
pub fn is_token_shaped(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The credential of a password: lowercase hex of
/// SHA-256(`kiseki-password:` + password), 64 characters, a token's
/// shape. The daemon accepts it as one more token; clients send it
/// instead of the password.
pub fn password_credential(password: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(PASSWORD_PREFIX.as_bytes());
    h.update(password.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The characters dropped around an entered token or password: ASCII
/// space, tab, line feed, form feed and carriage return, nothing else
/// (the web page drops the same set, `web/src/lib/credential.ts`; Rust's
/// and JavaScript's own `trim` differ on Unicode spaces).
pub const ENTRY_SPACE: [char; 5] = [' ', '\t', '\n', '\x0c', '\r'];

/// `entered` without the [`ENTRY_SPACE`] around it.
pub fn trim_entry(entered: &str) -> &str {
    entered.trim_matches(ENTRY_SPACE)
}

/// What a client sends for an entered token or password: the
/// [`ENTRY_SPACE`] around it dropped (a password cannot start or end with
/// one), then a token ([`is_token_shaped`]) in lower case (tokens are
/// printed and compared in lower case), anything else hashed as a
/// password ([`password_credential`]).
pub fn credential(entered: &str) -> String {
    let entered = trim_entry(entered);
    if is_token_shaped(entered) {
        entered.to_ascii_lowercase()
    } else {
        password_credential(entered)
    }
}

/// The environment variable a client reads its token or password from
/// when no `--token` is given.
pub const TOKEN_ENV: &str = "KISEKI_TOKEN";

/// A client's credential: `--token` if given, else [`TOKEN_ENV`] if set
/// passed through [`credential`]; an empty value is none. The flag wins
/// over the environment, even an empty one. `None`: no credential.
pub fn client_credential(flag: Option<&str>, env: Option<&str>) -> Option<String> {
    flag.or(env)
        .filter(|v| !trim_entry(v).is_empty())
        .map(credential)
}

/// [`client_credential`] with this process's [`TOKEN_ENV`]. The value is
/// always 64 hex characters, so it fits a header.
pub fn credential_from_env(flag: Option<&str>) -> Option<String> {
    client_credential(flag, std::env::var(TOKEN_ENV).ok().as_deref())
}

/// [`client_credential`], but with neither the flag nor the variable
/// given, the [`DEFAULT_PASSWORD`]'s credential: for the clients that
/// reach the daemon's TCP port on the printer's own host by default
/// (`ks monitor`, `ks upload`, `ks-moonraker`), which since the daemon
/// listens on every address (K-938) needs a token or password there. An
/// empty value still sends none.
pub fn client_credential_or_default(flag: Option<&str>, env: Option<&str>) -> Option<String> {
    if flag.is_none() && env.is_none() {
        return Some(password_credential(DEFAULT_PASSWORD));
    }
    client_credential(flag, env)
}

/// What a client says on a `401` to the [`DEFAULT_PASSWORD`] it sent for
/// want of one given (the daemon has its own); it adds how to give one.
pub const DEFAULT_REFUSED: &str =
    "401: the daemon refused the default password: give its password or an API token";

/// Whether `credential` is the [`DEFAULT_PASSWORD`]'s: a client that
/// gets `401` with it says [`DEFAULT_REFUSED`].
pub fn is_default_credential(credential: &str) -> bool {
    credential == password_credential(DEFAULT_PASSWORD)
}

/// [`client_credential_or_default`] with this process's [`TOKEN_ENV`].
pub fn credential_or_default_from_env(flag: Option<&str>) -> Option<String> {
    client_credential_or_default(flag, std::env::var(TOKEN_ENV).ok().as_deref())
}
/// Largest upload accepted, bytes (256 MiB; a bigger body is refused
/// `too-large` before any of it is written).
pub const MAX_UPLOAD: u64 = 256 << 20;

/// `GET`: the build request zip of the daemon's printer config, made by
/// its release package's `ks-fw build-request` (`application/zip`). `404`
/// [`ErrorCode::Unavailable`] outside a release package
///.
pub const FIRMWARE_REQUEST_PATH: &str = "/api/firmware/request";
/// `PUT` with an images zip as the body (a `Content-Length`, or chunked):
/// handed to the package's `ks-fw import`; answers a [`FirmwareImport`].
/// One upload at a time (a second answers `429` [`ErrorCode::Busy`]).
pub const FIRMWARE_IMAGES_PATH: &str = "/api/firmware/images";
/// Largest images zip taken, bytes (128 MiB, the images zip's own limit
/// in `ks-fw`), counted on the bytes received: `413`
/// [`ErrorCode::TooLarge`].
pub const MAX_FIRMWARE_UPLOAD: u64 = 128 << 20;

/// How a `ks-fw` run of the daemon ended (the firmware paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRun {
    /// The exit status; `None` when it was killed (over its time limit)
    /// or ended by a signal.
    pub exit: Option<i32>,
    /// Its standard error, at most 64 KiB (the start; cut at a character).
    pub stderr: String,
}

/// One image `ks-fw import` refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareRefused {
    /// The image's file stem.
    pub stem: String,
    /// Why.
    pub reason: String,
}

/// The answer to `PUT` [`FIRMWARE_IMAGES_PATH`]: `200` when every image
/// was stored, `422` when `ks-fw import` refused any (the others are
/// stored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareImport {
    /// The stems stored under `$KISEKI_DATA/firmware-builds/<release>/`.
    pub stored: Vec<String>,
    /// The images refused.
    pub refused: Vec<FirmwareRefused>,
    /// The `ks-fw import` run.
    pub tool: ToolRun,
}

/// The error answer of a firmware path whose `ks-fw` run failed: the
/// [`ApiError`] fields and the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareToolError {
    /// What kind ([`ErrorCode::Io`] for a failed run,
    /// [`ErrorCode::Timeout`] for one killed at its limit,
    /// [`ErrorCode::BadRequest`] for a zip `ks-fw import` refused whole).
    pub code: ErrorCode,
    /// For people.
    pub message: String,
    /// The run.
    pub tool: ToolRun,
}

/// The default Unix socket: `$XDG_RUNTIME_DIR/kiseki.sock`. `None`
/// without `XDG_RUNTIME_DIR`: there is no fallback to a fixed name in a
/// world-writable directory (another user could sit on it and a client
/// would talk to that user's process); the path is then given explicitly.
pub fn default_socket() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("kiseki.sock"))
}

/// What to say when [`default_socket`] has no answer.
pub const NO_DEFAULT_SOCKET: &str =
    "XDG_RUNTIME_DIR is not set, so there is no default socket: give the socket path";

/// How a method is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    /// One FIFO for all clients, served by the command thread; answered
    /// when it has finished or was refused.
    Queued,
    /// Acts now, never waits for the queue.
    Immediate,
    /// Sets a machine output or a live value apart from every G-code
    /// stream (`docs/dev/09-host.md`, "Typed methods
    /// for the panels"): never waits for the
    /// queue or a running command; answered when applied (an output waits
    /// only while an operation holds the machine, such as a homing).
    Action,
    /// Answered from the published state.
    Read,
}

/// The closed set of error codes; clients branch on these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// Not JSON, not a request, or parameters of the wrong shape.
    BadRequest,
    /// A method this daemon does not have.
    UnknownMethod,
    /// Not allowed in the daemon's current state; nothing was sent to a
    /// device.
    State,
    /// The machine refused (a `MachineError` refusal, a G-code error):
    /// nothing was sent.
    Refused,
    /// The machine faulted during the command.
    Fault,
    /// Not now: the command queue is full, somebody else's work goes first,
    /// or something moves, is measured or recorded, and this is done at rest
    /// only.
    Busy,
    /// Dropped before it started.
    Cancelled,
    /// No such file.
    NotFound,
    /// Reading or writing a file failed.
    Io,
    /// An upload larger than [`MAX_UPLOAD`].
    TooLarge,
    /// A TCP request without a valid API token where one is required
    /// (HTTP `401`; never on the Unix socket). See [`AUTH_PATH`].
    Unauthorized,
    /// What was asked for does not exist in this daemon (the firmware
    /// paths of a daemon that does not run from a release package).
    Unavailable,
    /// A step the daemon ran (a `ks-fw` child) took longer than its time
    /// limit and was stopped (HTTP `504`).
    Timeout,
    /// A plugin called something its manifest's `needs` does not declare.
    Forbidden,
    /// A write against a file that changed since the client read it
    /// (`setup.write`, `setup.delete`; HTTP `409`): the error's `data`
    /// holds the file as it is now ([`setup::ConflictData`]).
    Conflict,
}

/// The client-facing summary of the daemon state (section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Summary {
    /// The config does not load; the API is up, nothing else.
    ConfigError,
    /// Config ok, no session.
    NoDevice,
    /// Bring-up running.
    Connecting,
    /// Session up, no job.
    Idle,
    /// A job is running, pausing or cancelling.
    Printing,
    /// A job is paused.
    Paused,
    /// The machine is faulted.
    Faulted,
    /// The daemon is exiting or the machine was shut down.
    Shutdown,
}

impl std::fmt::Display for Summary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ConfigError => "config-error",
            Self::NoDevice => "no-device",
            Self::Connecting => "connecting",
            Self::Idle => "idle",
            Self::Printing => "printing",
            Self::Paused => "paused",
            Self::Faulted => "faulted",
            Self::Shutdown => "shutdown",
        })
    }
}

/// An error answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ApiError {
    /// What kind.
    pub code: ErrorCode,
    /// For people.
    pub message: String,
    /// The daemon's summary when the error was made (always set for
    /// [`ErrorCode::State`]).
    #[serde(default)]
    pub summary: Option<Summary>,
    /// More about the error, by code (a `conflict`:
    /// [`setup::ConflictData`]; a `refused` that leaves the nozzle on the
    /// bed: [`ApiError::mark_nozzle_on_bed`]); absent for most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// What a refusal says when the nozzle may already press on the bed and Z
/// must be lifted first. Nothing in the daemon says it now: a load-cell
/// approach tares on whatever the cell reads at its start. The words, the
/// marks made from them and the clients' lift step are kept for a check
/// that may come back.
pub const NOZZLE_ON_BED: [&str; 1] = ["the nozzle may be resting on the bed"];

/// `text`, the daemon's words for a command that failed, says that the
/// nozzle may rest on the bed ([`NOZZLE_ON_BED`]); for a client that has
/// only the words. [`ApiError::nozzle_on_bed`] checks the code too.
pub fn nozzle_on_bed(text: &str) -> bool {
    NOZZLE_ON_BED.iter().any(|t| text.contains(t))
}

impl ApiError {
    /// The refusal says that the nozzle may rest on the bed
    /// ([`NOZZLE_ON_BED`]), whichever command homed or probed: a client
    /// offers to lift Z, not the same command again.
    pub fn nozzle_on_bed(&self) -> bool {
        self.code == ErrorCode::Refused && nozzle_on_bed(&self.message)
    }

    /// This error with `data: {"nozzle_on_bed": true}` when it is such a
    /// refusal ([`Self::nozzle_on_bed`]): the daemon sends every machine
    /// error this way, so a client need not know the words.
    #[must_use]
    pub fn mark_nozzle_on_bed(mut self) -> Self {
        if self.data.is_none() && self.nozzle_on_bed() {
            self.data = Some(serde_json::json!({ "nozzle_on_bed": true }));
        }
        self
    }

    /// An error without a summary.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            summary: None,
            data: None,
        }
    }

    /// A [`ErrorCode::State`] refusal.
    pub fn state(summary: Summary, message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::State,
            message: message.into(),
            summary: Some(summary),
            data: None,
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = serde_json::to_value(self.code)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        write!(f, "{code}: {}", self.message)
    }
}

impl std::error::Error for ApiError {}

/// A topic a client subscribes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Topic {
    /// [`Event`]s; the kept ones (500 at most) are replayed on subscribing.
    Event,
    /// [`ConsoleEntry`]: every `gcode.run` line from any client with its
    /// output; the kept ones (200 at most) are replayed on subscribing.
    Console,
    /// [`JobStatus`] at the job's status interval while a job exists.
    Job,
    /// [`objects::ObjectsDelta`]: changes of the connection's object
    /// selection. Not taken by `subscribe`: `objects.subscribe` starts it.
    Objects,
}

/// Every topic.
pub const TOPICS: [Topic; 4] = [Topic::Event, Topic::Console, Topic::Job, Topic::Objects];

/// `subscribe` / `unsubscribe` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicsParams {
    /// The topics.
    pub topics: Vec<Topic>,
}

/// `gcode.run` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GcodeRunParams {
    /// One G-code line.
    pub line: String,
}

/// `gcode.batch` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GcodeBatchParams {
    /// Console G-code lines, run in order as one queued command.
    pub lines: Vec<String>,
    /// Answer with the motion statistics of the batch ([`BatchStats`]).
    #[serde(default)]
    pub stats: bool,
}

/// `machine.home` parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HomeParams {
    /// Axes `x`, `y`, `z`; empty or absent: all.
    #[serde(default)]
    pub axes: Vec<String>,
}

/// `job.start` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobStartParams {
    /// A file name in the daemon's G-code directory (one path component).
    /// Empty (absent) when `run` is given.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// Instead of a file: one macro call (`PA_TOWER START=0 END=0.06`)
    /// that is the job; its `PROGRESS` lines are the job's progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// `files.delete` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesDeleteParams {
    /// A file name in the daemon's G-code directory (one path component).
    pub name: String,
}

/// `log.get` parameters: one page of the event log, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogGetParams {
    /// Only events with a `seq` above this (absent: from the oldest kept).
    #[serde(default)]
    pub after: Option<u64>,
    /// At most this many ([`LOG_PAGE_DEFAULT`] when absent, at most
    /// [`LOG_PAGE_MAX`]).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `machine.force_move` parameters: relative distances, mm (absent: the
/// axis does not move; at least one given), or one stepper by itself
/// (`stepper` and `distance`, never with an axis). Homed or not, no limit
/// check; every moved axis becomes unhomed (user decision 2026-12-02).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForceMoveParams {
    /// X distance, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// Y distance, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Z distance, mm (negative: down).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
    /// Speed, mm/s (finite, above 0; absent: 5 mm/s, or 2 mm/s for one
    /// stepper), still capped by the configured axis limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// The stepper to move by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepper: Option<String>,
    /// How far, mm (+: the axis's + direction); at most 5 either way where
    /// the axis has other motors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f64>,
}

/// `machine.jog` parameters: relative distances in machine coordinates,
/// mm (absent: the axis does not move; at least one given). Every moved axis
/// must be homed and its end inside the axis limits (refused, nothing sent,
/// otherwise); E only where the machine allows extrusion (hot enough).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JogParams {
    /// X distance, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// Y distance, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Z distance, mm (negative: down).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
    /// Extruder distance, filament mm (negative: retract).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e: Option<f64>,
    /// Speed, mm/s (finite, above 0; absent: [`JOG_SPEED`], or
    /// [`JOG_E_SPEED`] for an extruder-only jog), capped by the configured
    /// limits. Along the path; the filament speed for an extruder-only jog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
}

/// `machine.jog` speed without `speed`, mm/s (X/Y/Z moves).
pub const JOG_SPEED: f64 = 20.0;
/// `machine.jog` speed without `speed` for an extruder-only jog, filament
/// mm/s.
pub const JOG_E_SPEED: f64 = 2.0;

/// `heater.set_target` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaterSetTargetParams {
    /// The heater's config name.
    pub heater: String,
    /// Target, °C (0: off; at most the heater's `max-target`).
    pub target: f64,
}

/// `fan.set` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanSetParams {
    /// The fan's config name (one set by hand: not `with-motors` or
    /// `cool`).
    pub fan: String,
    /// Duty, 0..1.
    pub duty: f64,
}

/// `eddy.accept` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyAcceptParams {
    /// The open session's id ([`EddySessionState::id`]); another (an
    /// older page's) is refused `state`.
    pub session: u64,
}

/// `heater.calibrate` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterCalibrateParams {
    /// The heater's config name.
    pub heater: String,
    /// Calibration target, °C (above 0, at most the heater's `max-target`).
    pub target: f64,
    /// A manual fan to run at full in the last hold (its fan loss);
    /// method `model` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan: Option<String>,
    /// For which control.
    #[serde(default, skip_serializing_if = "HeaterCalibrateMethod::is_model")]
    pub method: HeaterCalibrateMethod,
}

/// What `heater.calibrate` measures a heater for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaterCalibrateMethod {
    /// `control "model"`: fit the thermal model (starts cold).
    #[default]
    Model,
    /// `control "pid"`: switch the heater around the target and take the
    /// gains from the oscillation.
    Pid,
}

impl HeaterCalibrateMethod {
    fn is_model(&self) -> bool {
        *self == Self::Model
    }
}

/// `heater.apply` parameters: which gains of the heater's last PID
/// calibration to save and use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaterApplyParams {
    /// The heater's config name.
    pub heater: String,
    /// The set of gains.
    pub gains: HeaterGains,
}

/// The two sets of gains a PID calibration gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeaterGains {
    /// Tyreus-Luyben ([`HeaterPid::gains`]): what a calibration saves.
    Standard,
    /// Ziegler-Nichols ([`HeaterPid::ziegler_nichols`]): recovers sooner,
    /// overshoots more.
    Aggressive,
}

/// `resonance.check` / `resonance.measure` parameters
///: the axis, and values used
/// instead of the config's `resonance-test`. The range may be wider or
/// narrower than the config's, within 5 to 150 Hz; the acceleration only
/// lower. Anything else is refused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResonanceParams {
    /// `x` or `y`.
    pub axis: String,
    /// The accelerometer's config name (default: the one `resonance-test`
    /// names for the axis).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accel: Option<String>,
    /// Lowest frequency, Hz (at least 5; default: the config's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_min: Option<f64>,
    /// Highest frequency, Hz (at most 150; default: the config's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub f_max: Option<f64>,
    /// Acceleration cap, mm/s² (at most `resonance-test max-accel`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_accel: Option<f64>,
    /// How hard to shake: acceleration per frequency, mm/s² per Hz (10 to
    /// 500; default: the config's), up to the cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accel_per_hz: Option<f64>,
    /// How far the axis glides slowly back and forth while it shakes, mm (5
    /// to 200, 0: not at all; default: the config's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glide_distance: Option<f64>,
    /// The glide's acceleration, mm/s² (100 to 5000; default: the config's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glide_accel: Option<f64>,
}

/// `accel.record` parameters: record a named accelerometer at rest (K-635).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccelRecordParams {
    /// The accelerometer's config name.
    pub accel: String,
    /// Output data rate, Hz: 800, 1600 or 3200.
    pub rate: u16,
    /// Range, ±g: 2, 4, 8 or 16.
    pub range: u8,
    /// How long, s (above 0, at most the stream's 120 s limit).
    pub seconds: f64,
}

/// Rows of one part of the last recording at most per `accel.data` call.
pub const ACCEL_DATA_MAX: u32 = 4096;

/// `accel.data` parameters: rows of the last `accel.record`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccelDataParams {
    /// The recording's id ([`AccelRecordResult::id`]): refused once a newer
    /// recording replaced it; 0 is the latest one (to find a recording
    /// whose answer was lost).
    pub id: u64,
    /// `samples` or `reads`.
    pub part: String,
    /// First row.
    pub from: u64,
    /// Rows, at most [`ACCEL_DATA_MAX`].
    pub count: u32,
}

/// Rows of an axis's last sweep at most per `resonance.data` call.
pub const RESONANCE_DATA_MAX: u32 = 4096;

/// `resonance.data` parameters: rows of the axis's latest sweep.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResonanceDataParams {
    /// `x` or `y`.
    pub axis: String,
    /// First row.
    pub from: u64,
    /// Rows, at most [`RESONANCE_DATA_MAX`].
    pub count: u32,
}

/// `resonance.apply` parameters: use one shaper of the axis's last result
/// from now on, saved in the saved data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResonanceApplyParams {
    /// `x` or `y`.
    pub axis: String,
    /// `zv`, `mzv` or `zvd` from the result's candidates (default: the
    /// suggestion). The suggestion is refused when the result is
    /// `unresolved` or the latest run gave none; a named shaper is applied
    /// from any result still held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shaper: Option<String>,
}

/// `probe.at` parameters: the nozzle X/Y, mm, and how to measure.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbeAtParams {
    /// Nozzle X, mm.
    pub x: f64,
    /// Nozzle Y, mm.
    pub y: f64,
    /// `scan` (an eddy probe above the bed) or `tap` (the nozzle touches the
    /// bed, seen by an eddy probe with a `tap` block). Absent: what the
    /// probe does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
}

/// `gcode_offset.set` / `gcode_offset.adjust` parameters: per axis a new
/// value (set) or a change (adjust), mm; an absent axis is unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcodeOffsetParams {
    /// X, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// Y, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Z, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
}

/// The live G-code offset, mm (state document `gcode_offset`; result of
/// `gcode_offset.set` and `gcode_offset.adjust`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct GcodeOffsetState {
    /// X, mm.
    pub x: f64,
    /// Y, mm.
    pub y: f64,
    /// Z, mm.
    pub z: f64,
}

/// `factors.set` parameters: the speed and flow factors, percent
/// (1..=1000); an absent one is unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FactorsParams {
    /// Speed factor (as `M220 S`), percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Flow factor (as `M221 S`), percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<f64>,
}

/// The speed and flow factors, percent (result of `factors.set`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FactorsState {
    /// Speed factor, percent.
    pub speed: f64,
    /// Flow factor, percent.
    pub flow: f64,
}

/// `log.get` page size without a `limit`.
pub const LOG_PAGE_DEFAULT: u32 = 100;
/// The largest `log.get` page (the whole kept log).
pub const LOG_PAGE_MAX: u32 = 500;

/// A request's method with its parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// `state.get` -> [`StateDoc`].
    StateGet,
    /// `subscribe` -> [`TopicsResult`].
    Subscribe(TopicsParams),
    /// `unsubscribe` -> [`TopicsResult`].
    Unsubscribe(TopicsParams),
    /// `files.list` -> [`FilesResult`]. Served off the intake thread
    /// (directory I/O never delays an `estop`).
    FilesList,
    /// `files.delete` -> [`FilesDeleteResult`]: remove one file of the
    /// G-code directory. Refused (`state`) for the file of the job that is
    /// running or starting. Served off the intake thread.
    FilesDelete(FilesDeleteParams),
    /// `gcode.run` -> [`OutputResult`]: one console line, answered when
    /// its motion has finished. The line `M112` is an `estop`.
    GcodeRun(GcodeRunParams),
    /// `gcode.batch` -> [`BatchResult`]: console lines as ONE queued
    /// command with continuous lookahead across them (no print job); stops
    /// at the first error (answered in the result, not as an error).
    /// Refused while a job prints or is paused; `machine.abort` ends it.
    GcodeBatch(GcodeBatchParams),
    /// `machine.home` -> [`OutputResult`].
    MachineHome(HomeParams),
    /// `machine.force_move` -> [`OutputResult`]: relative move of the
    /// given axes, homed or not, no limit check; moved axes unhomed (the
    /// same as G-code `FORCE_MOVE`).
    MachineForceMove(ForceMoveParams),
    /// `machine.jog` -> [`OutputResult`]: a relative move in machine
    /// coordinates (no G-code offset, the console's G90/G91 state
    /// untouched), only on homed axes and inside the limits; refused while
    /// a job prints or is paused.
    MachineJog(JogParams),
    /// `heater.set_target` -> [`OutputResult`]: set one heater's target
    /// (as `SET_HEATER_TEMPERATURE`, at once); refused above its
    /// `max-target`. An action: applied in every state that has a
    /// machine, idle, during a console command or a job alike; refused
    /// when it takes an extruder heater's target from at or above its
    /// extrusion minimum to below it while a job prints or a command
    /// runs; a raise overtaken by `machine.abort`, `job.cancel` or
    /// `heater.off_all` is answered `cancelled`.
    HeaterSetTarget(HeaterSetTargetParams),
    /// `heater.off_all` -> [`OutputResult`]: every heater's target 0 (as
    /// `TURN_OFF_HEATERS`). A convenience, not a safety stop (that is
    /// `estop`): accepted only while the printer is idle (a machine,
    /// not faulted, no job, no operation running, no eddy calibration
    /// session; commands queued before it are allowed and run first),
    /// refused otherwise. Queued: earlier queued heater changes run before
    /// it. Should the printer not be idle when it runs (a command queued
    /// before it opened an eddy calibration session), the machine is
    /// faulted, which turns every heater off.
    HeaterOffAll,
    /// `fan.set` -> [`OutputResult`]: set one fan's duty (as `SET_FAN_SPEED`); a
    /// fan set by a rule (`with-motors`, `cool`) is refused. An action,
    /// as `heater.set_target`.
    FanSet(FanSetParams),
    /// `machine.enable` -> [`OutputResult`].
    MachineEnable,
    /// `machine.disable` -> [`OutputResult`].
    MachineDisable,
    /// `machine.recover` -> [`OutputResult`].
    MachineRecover,
    /// `session.reconnect` -> [`OutputResult`]: end the session (if any:
    /// every device halted, heaters off, motors released) and bring the
    /// machine up again on newly opened links. Allowed with no device,
    /// idle, faulted or shut down; the way back after a lost link.
    SessionReconnect,
    /// `job.start` -> [`JobStartResult`], answered when the job has
    /// started; its progress is in the state and on the `job` topic.
    JobStart(JobStartParams),
    /// `job.pause` -> [`Ack`].
    JobPause,
    /// `job.resume` -> [`Ack`].
    JobResume,
    /// `job.cancel` -> [`Ack`].
    JobCancel,
    /// `job.objects` -> [`JobObjectsResult`]: the running job's labelled
    /// objects (empty for a file without labels). Refused without a job.
    JobObjects,
    /// `job.exclude_object` -> [`Ack`]: exclude one object of the running
    /// (or paused) job, by its exact name; the rules of the G-code
    /// `EXCLUDE_OBJECT`.
    JobExcludeObject(ExcludeObjectParams),
    /// `estop` -> [`EstopResult`].
    Estop,
    /// `config.reload` -> [`ReloadResult`]: load the config file again;
    /// unchanged: nothing happens; invalid: the diagnostics are the answer
    /// and the session is untouched; changed: the session is ended
    /// (heaters off, every device halted, motors released) and brought up
    /// with the new config.
    ConfigReload,
    /// `machine.abort` -> [`AbortResult`]: end the operation the running
    /// console or typed command is in (`Machine::abort`). No latch, the
    /// queue is kept. Refused during a job (`job.cancel`, `estop`).
    MachineAbort,
    /// `queue.clear` -> [`QueueClearResult`]: drop every queued command not
    /// yet started, each answered `cancelled`; the running one goes on.
    QueueClear,
    /// `log.get` -> [`LogResult`]: a page of the kept event log.
    LogGet(LogGetParams),
    /// `eddy.status` -> [`EddyStatusResult`]: the eddy probe's state and a
    /// 100 ms reading.
    EddyStatus,
    /// `eddy.start` -> [`EddyStartResult`]: open a calibration session (X
    /// and Y homed; the toolhead goes to the calibration X/Y; Z unhomed).
    EddyStart,
    /// `eddy.accept` -> [`EddyAcceptResult`]: this position is Z = 0;
    /// sweep, fit, write the file.
    EddyAccept(EddyAcceptParams),
    /// `eddy.abort` -> [`EddyAbortResult`]: close the session without a
    /// result.
    EddyAbort,
    /// `eddy.sensitivity` -> [`EddySensitivityResult`]: measure which
    /// `sensitivity` of the tap fits the coil, with descents to the bed and
    /// above it (about two minutes; progress as `progress` events,
    /// `eddy-sensitivity`). X, Y and Z homed. Saves nothing. Refused while a
    /// job prints or is paused.
    EddySensitivity,
    /// `eddy.sensitivity_apply` -> [`EddySavedResult`]: use the recommended
    /// value of the last `eddy.sensitivity` from now on and save it in the
    /// saved data. Refused while a job prints or is paused.
    EddySensitivityApply,
    /// `eddy.offset_apply` -> [`EddySavedResult`]: save the live Z offset in
    /// the tap's `adjust` and set it to 0, with the nozzle's height for a
    /// G-code Z unchanged. Refused unless Z was last homed by tap, and while
    /// a job prints or is paused.
    EddyOffsetApply,
    /// `machine.endstops` -> [`EndstopsResult`]: every endstop's level and
    /// whether it counts as triggered, read now (no motion).
    MachineEndstops,
    /// `heater.calibrate` -> [`HeaterCalibrateResult`]: identify a heater's
    /// thermal model or its PID gains (several minutes, the heater energised; progress as
    /// `progress` events). `machine.abort` ends it with the heater off;
    /// `estop` halts the machine (every heater off). The result is saved in
    /// the saved data and in force when it answers
    /// ([`HeaterCalibrateResult::saved`]). Kept for `heater.last`.
    HeaterCalibrate(HeaterCalibrateParams),
    /// `heater.last` -> [`HeaterLastResult`]: the last calibration of each
    /// heater on the machine now up.
    HeaterLast,
    /// `heater.apply` -> [`HeaterApplyResult`]: save and use the standard or
    /// the more aggressive gains of the heater's last PID calibration.
    /// Refused while the heater is on and while a job prints or is paused.
    HeaterApply(HeaterApplyParams),
    /// `probe.at` -> [`ProbeAtResult`]: one measurement of the bed with
    /// the nozzle at X/Y by the Z endstop's probe, switch or eddy (X, Y, Z
    /// homed), or by touching it there with the nozzle (`method` `tap`).
    ProbeAt(ProbeAtParams),
    /// `mesh.get` -> [`MeshGetResult`]: the bed mesh held, from the last
    /// look at the machine.
    MeshGet,
    /// `macros.list` -> [`MacrosResult`]: the G-code macros and plugin
    /// commands of the loaded config, hidden ones included.
    MacrosList,
    /// `machine.skip_dwell` -> [`SkipDwellResult`]: end the dwell (`G4`)
    /// being waited out now and go on with the next line (console, batch
    /// or job; also while printing). Nothing dropped, no fault; heat waits
    /// are not ended. With no dwell it does nothing.
    MachineSkipDwell,
    /// `gcode_offset.set` -> [`GcodeOffsetState`]: set the live G-code
    /// offset of the given axes (as `SET_GCODE_OFFSET X= Y= Z=`); takes
    /// effect at the next planned move, also during a print.
    GcodeOffsetSet(GcodeOffsetParams),
    /// `gcode_offset.adjust` -> [`GcodeOffsetState`]: add to the live
    /// G-code offset (as `SET_GCODE_OFFSET Z_ADJUST=`).
    GcodeOffsetAdjust(GcodeOffsetParams),
    /// `factors.set` -> [`FactorsState`]: set the speed and/or flow factor
    /// (as `M220 S`/`M221 S`), percent 1..=1000. An action: applied at
    /// once in every state, from the next move planned (also during a
    /// print or a running command); a job sets both to 100 % when it
    /// starts and when it ends.
    FactorsSet(FactorsParams),
    /// `objects.list` -> [`objects::ObjectsListResult`]: every object id
    /// with its kind, and the generation.
    ObjectsList,
    /// `objects.schema` -> [`objects::ObjectsSchemaResult`]: the fields of
    /// each kind with type, unit and class, and the methods acting on it.
    ObjectsSchema(objects::ObjectsSchemaParams),
    /// `objects.get` -> [`objects::ObjectsGetResult`]: the selected fields
    /// as of the last look.
    ObjectsGet(objects::ObjectsGetParams),
    /// `objects.subscribe` -> [`objects::ObjectsGetResult`]: replace this
    /// connection's selection; answered with its full values, deltas
    /// follow on topic `objects`.
    ObjectsSubscribe(objects::ObjectsSubscribeParams),
    /// `objects.unsubscribe` -> [`Ack`]: end the selection.
    ObjectsUnsubscribe,
    /// `resonance.check` -> [`ResonanceCheckResult`]: whether a measurement
    /// could start now and with what figures (pre-flight only: moves
    /// nothing, sends nothing).
    ResonanceCheck(ResonanceParams),
    /// `resonance.measure` -> [`ResonanceResult`]: measure one axis's
    /// resonances (about a minute; progress as `progress` events). Owned by
    /// the daemon: a client that disconnects does not stop it;
    /// `machine.abort` stops the excitation at rest, `estop` halts. Refused
    /// while a job prints or is paused. Kept for `resonance.last`.
    ResonanceMeasure(ResonanceParams),
    /// `resonance.last` -> [`ResonanceLastResult`]: the last measurement of
    /// each axis on the machine now up.
    ResonanceLast,
    /// `resonance.data` -> [`ResonanceDataResult`]: samples of the latest
    /// sweep of an axis that ran to its end, whether it gave a result or
    /// not.
    ResonanceData(ResonanceDataParams),
    /// `resonance.apply` -> [`ResonanceApplyResult`]: use a shaper of the
    /// axis's last result from now on and save it in the saved data.
    /// Refused while a job prints or is paused.
    ResonanceApply(ResonanceApplyParams),
    /// `accel.record` -> [`AccelRecordResult`]: record a named accelerometer
    /// at a rate and range for a time, nothing moved (motors released or
    /// enabled); progress as `progress` events (`accel`). Refused while a
    /// job prints or is paused; `machine.abort` ends it early with what was
    /// recorded. The daemon keeps the last recording for `accel.data`.
    AccelRecord(AccelRecordParams),
    /// `accel.data` -> [`AccelDataResult`]: rows of the last recording.
    AccelData(AccelDataParams),
    /// `session.open` -> [`ext::SessionOpenResult`]: hold the command
    /// thread for a series of `session.call`s; answered when the session
    /// has it. Queued as any command; nothing else queued runs until the
    /// session is closed, its client leaves, or `machine.abort`, `estop`
    /// or a fault ends it.
    SessionOpen,
    /// `session.call` -> [`OutputResult`]: one operation in an open
    /// session, answered when it is **accepted**: a move once it is in the
    /// motion queue, so a series of moves is one continuous run.
    /// Operations that wait for the queue (`idle`, `home`, `M400`, `M109`)
    /// are answered when they have finished. In order, one at a time.
    SessionCall(ext::SessionCallParams),
    /// `session.close` -> [`OutputResult`]: end the session after the
    /// calls before it; answered when its motion has finished.
    SessionClose(ext::SessionCloseParams),
    /// `motion.position` -> [`ext::MotionPositionResult`]: where the queue
    /// ends and where the toolhead is. Waits while an operation holds the
    /// machine (a homing).
    MotionPosition,
    /// `ext.restart` -> [`Ack`]: stop a plugin's extension host and start it
    /// again (also one that was given up); answered at once, the state shows
    /// when it is ready. Refused while the host holds a session.
    ExtRestart(ext::ExtRestartParams),
    /// `driver.reg.read` -> [`driver::DriverRegResult`]: one register of a
    /// stepper's TMC2209 or TMC5160. Only with nothing moving; refused
    /// during a job, except to the job's own plugin command once its
    /// session is idle.
    DriverRegRead(driver::DriverRegReadParams),
    /// `driver.reg.write` -> [`driver::DriverRegResult`]: as
    /// `driver.reg.read`, and only with the motors released. Only a
    /// TMC5160's microstep table (0x60 to 0x69) is open to writes.
    DriverRegWrite(driver::DriverRegWriteParams),
    /// `stage.configure` -> [`Ack`]: put a motion stage on a motor. Only
    /// from the plugin whose stage it is, as `stage.set`. Refused unless
    /// nothing moves and nothing is queued.
    StageConfigure(ext::StageConfigureParams),
    /// `stage.clear` -> [`Ack`]: take it off (same condition, so also while
    /// a job is paused). From its plugin, or from a client that is no plugin
    /// and names it.
    StageClear(ext::StageClearParams),
    /// `stage.set` -> [`Ack`]: set its live controls, at any time; a move
    /// has one set of values.
    StageSet(ext::StageSetParams),
    /// `motion.moves` -> [`ext::MotionMovesResult`]: when the moves of a
    /// `session.call` run.
    MotionMoves(ext::MotionMovesParams),
    /// `motion.history` -> [`ext::MotionHistoryResult`]: where the motors
    /// and the toolhead were at past times. Never waits for the machine.
    MotionHistory(ext::MotionHistoryParams),
    /// `stream.open` -> [`ext::StreamOpenResult`]: sample a sensor while
    /// the session moves. Only from a plugin, in a session that is not a
    /// job's, with nothing moving; in order with its `session.call`s.
    StreamOpen(ext::StreamOpenParams),
    /// `stream.close` -> [`ext::StreamCloseResult`]: end it, in order too.
    /// It ends with its session as well.
    StreamClose(ext::StreamCloseParams),
    /// `ext.data_dir` -> [`ext::ExtDataDirResult`]: the directory of the
    /// plugin that asks.
    ExtDataDir,
    /// `ext.state.set` -> [`Ack`]: values of the plugin's own object.
    ExtStateSet(ext::ExtStateSetParams),
    /// A `setup.*` method ([`setup::SetupCall`]): the config and board
    /// files over the API. Not in [`METHODS`]; the hello lists
    /// [`setup::METHODS`] after them.
    Setup(setup::SetupCall),
}

/// Every method of this API version with its class (the `hello` lists the
/// names).
pub const METHODS: [(&str, Class); 74] = [
    ("state.get", Class::Read),
    ("subscribe", Class::Read),
    ("unsubscribe", Class::Read),
    ("files.list", Class::Read),
    ("gcode.run", Class::Queued),
    ("machine.home", Class::Queued),
    ("machine.enable", Class::Queued),
    ("machine.disable", Class::Queued),
    ("machine.recover", Class::Queued),
    ("session.reconnect", Class::Queued),
    ("job.start", Class::Queued),
    ("job.pause", Class::Immediate),
    ("job.resume", Class::Immediate),
    ("job.cancel", Class::Immediate),
    ("job.objects", Class::Read),
    ("job.exclude_object", Class::Immediate),
    ("estop", Class::Immediate),
    ("config.reload", Class::Queued),
    ("machine.abort", Class::Immediate),
    ("machine.skip_dwell", Class::Immediate),
    ("queue.clear", Class::Immediate),
    ("log.get", Class::Read),
    ("files.delete", Class::Immediate),
    ("eddy.status", Class::Queued),
    ("eddy.start", Class::Queued),
    ("eddy.accept", Class::Queued),
    ("eddy.abort", Class::Queued),
    ("eddy.sensitivity", Class::Queued),
    ("eddy.sensitivity_apply", Class::Queued),
    ("eddy.offset_apply", Class::Queued),
    ("machine.force_move", Class::Queued),
    ("gcode.batch", Class::Queued),
    ("machine.endstops", Class::Queued),
    ("heater.calibrate", Class::Queued),
    ("heater.last", Class::Read),
    ("heater.apply", Class::Queued),
    ("probe.at", Class::Queued),
    ("mesh.get", Class::Read),
    ("macros.list", Class::Read),
    ("gcode_offset.set", Class::Action),
    ("gcode_offset.adjust", Class::Action),
    ("factors.set", Class::Action),
    ("objects.list", Class::Read),
    ("objects.schema", Class::Read),
    ("objects.get", Class::Read),
    ("objects.subscribe", Class::Read),
    ("objects.unsubscribe", Class::Read),
    ("resonance.check", Class::Queued),
    ("resonance.measure", Class::Queued),
    ("resonance.last", Class::Read),
    ("resonance.data", Class::Read),
    ("resonance.apply", Class::Queued),
    ("machine.jog", Class::Queued),
    ("heater.set_target", Class::Action),
    ("heater.off_all", Class::Queued),
    ("fan.set", Class::Action),
    ("accel.record", Class::Queued),
    ("accel.data", Class::Read),
    ("session.open", Class::Queued),
    ("session.call", Class::Queued),
    ("session.close", Class::Queued),
    ("motion.position", Class::Read),
    ("ext.restart", Class::Immediate),
    ("driver.reg.read", Class::Read),
    ("driver.reg.write", Class::Action),
    ("stage.configure", Class::Immediate),
    ("stage.clear", Class::Immediate),
    ("stage.set", Class::Action),
    ("motion.moves", Class::Read),
    ("motion.history", Class::Read),
    ("stream.open", Class::Queued),
    ("stream.close", Class::Queued),
    ("ext.data_dir", Class::Immediate),
    ("ext.state.set", Class::Immediate),
];

/// Whether a G-code line is `M112`, the emergency stop: whatever follows the
/// number (`M112 now`, `M112S1`), with a line number, comments, a checksum
/// and space as on any line (`N5 M 112`). For what must know the command
/// before the line is run: a stop never waits behind other lines. The parser
/// is `kiseki-gcode`'s; a test there compares the two.
pub fn is_m112(line: &str) -> bool {
    /// Without leading space and `( ... )` comments.
    fn skip(mut s: &str) -> &str {
        loop {
            s = s.trim_start_matches(|c: char| c.is_whitespace() || c == ')');
            match s.strip_prefix('(') {
                Some(comment) => s = comment.split_once(')').map_or("", |(_, rest)| rest),
                None => return s,
            }
        }
    }
    let mut s = skip(line);
    if let Some(n) = s.strip_prefix(['N', 'n'])
        && n.starts_with(|c: char| c.is_ascii_digit())
    {
        s = skip(n.trim_start_matches(|c: char| c.is_ascii_digit() || c == ')'));
    }
    let Some(s) = s.strip_prefix(['M', 'm']) else {
        return false;
    };
    // The rest without comments; `;` and the checksum end the line.
    let (mut text, mut comment) = (String::new(), false);
    for c in s.chars() {
        match c {
            ')' => comment = false,
            _ if comment => {}
            '(' => comment = true,
            ';' | '*' => break,
            c => text.push(c),
        }
    }
    let text = text.trim_start();
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    // `M112_X` is a name, `M112.1` another number.
    text[..text.len() - rest.len()].parse::<u32>() == Ok(112) && !rest.starts_with(['_', '.'])
}

impl Call {
    /// Whether this is an emergency stop: `estop`, or `gcode.run` with the
    /// line `M112`. The daemon takes it in every state, ahead of everything
    /// else.
    pub fn is_estop(&self) -> bool {
        match self {
            Self::Estop => true,
            Self::GcodeRun(p) => is_m112(&p.line),
            _ => false,
        }
    }

    /// The method name.
    pub fn method(&self) -> &'static str {
        match self {
            Self::StateGet => "state.get",
            Self::Subscribe(_) => "subscribe",
            Self::Unsubscribe(_) => "unsubscribe",
            Self::FilesList => "files.list",
            Self::GcodeRun(_) => "gcode.run",
            Self::GcodeBatch(_) => "gcode.batch",
            Self::MachineHome(_) => "machine.home",
            Self::MachineEnable => "machine.enable",
            Self::MachineDisable => "machine.disable",
            Self::MachineRecover => "machine.recover",
            Self::SessionReconnect => "session.reconnect",
            Self::JobStart(_) => "job.start",
            Self::JobPause => "job.pause",
            Self::JobResume => "job.resume",
            Self::JobCancel => "job.cancel",
            Self::JobObjects => "job.objects",
            Self::JobExcludeObject(_) => "job.exclude_object",
            Self::Estop => "estop",
            Self::ConfigReload => "config.reload",
            Self::MachineAbort => "machine.abort",
            Self::MachineSkipDwell => "machine.skip_dwell",
            Self::QueueClear => "queue.clear",
            Self::LogGet(_) => "log.get",
            Self::FilesDelete(_) => "files.delete",
            Self::EddyStatus => "eddy.status",
            Self::EddyStart => "eddy.start",
            Self::EddyAccept(_) => "eddy.accept",
            Self::EddyAbort => "eddy.abort",
            Self::EddySensitivity => "eddy.sensitivity",
            Self::EddySensitivityApply => "eddy.sensitivity_apply",
            Self::EddyOffsetApply => "eddy.offset_apply",
            Self::MachineForceMove(_) => "machine.force_move",
            Self::MachineEndstops => "machine.endstops",
            Self::HeaterCalibrate(_) => "heater.calibrate",
            Self::HeaterLast => "heater.last",
            Self::HeaterApply(_) => "heater.apply",
            Self::ProbeAt(_) => "probe.at",
            Self::MeshGet => "mesh.get",
            Self::MacrosList => "macros.list",
            Self::GcodeOffsetSet(_) => "gcode_offset.set",
            Self::GcodeOffsetAdjust(_) => "gcode_offset.adjust",
            Self::FactorsSet(_) => "factors.set",
            Self::ObjectsList => "objects.list",
            Self::ObjectsSchema(_) => "objects.schema",
            Self::ObjectsGet(_) => "objects.get",
            Self::ObjectsSubscribe(_) => "objects.subscribe",
            Self::ObjectsUnsubscribe => "objects.unsubscribe",
            Self::ResonanceCheck(_) => "resonance.check",
            Self::ResonanceMeasure(_) => "resonance.measure",
            Self::ResonanceLast => "resonance.last",
            Self::ResonanceData(_) => "resonance.data",
            Self::ResonanceApply(_) => "resonance.apply",
            Self::MachineJog(_) => "machine.jog",
            Self::HeaterSetTarget(_) => "heater.set_target",
            Self::HeaterOffAll => "heater.off_all",
            Self::FanSet(_) => "fan.set",
            Self::AccelRecord(_) => "accel.record",
            Self::AccelData(_) => "accel.data",
            Self::SessionOpen => "session.open",
            Self::SessionCall(_) => "session.call",
            Self::SessionClose(_) => "session.close",
            Self::MotionPosition => "motion.position",
            Self::ExtRestart(_) => "ext.restart",
            Self::DriverRegRead(_) => "driver.reg.read",
            Self::DriverRegWrite(_) => "driver.reg.write",
            Self::StageConfigure(_) => "stage.configure",
            Self::StageClear(_) => "stage.clear",
            Self::StageSet(_) => "stage.set",
            Self::MotionMoves(_) => "motion.moves",
            Self::MotionHistory(_) => "motion.history",
            Self::StreamOpen(_) => "stream.open",
            Self::StreamClose(_) => "stream.close",
            Self::ExtDataDir => "ext.data_dir",
            Self::ExtStateSet(_) => "ext.state.set",
            Self::Setup(c) => c.method(),
        }
    }

    /// The method's class.
    pub fn class(&self) -> Class {
        let m = self.method();
        METHODS
            .iter()
            .find(|(n, _)| *n == m)
            .map_or(Class::Read, |(_, c)| *c)
    }

    /// The parameters as JSON (`{}` for a method without any).
    pub fn params(&self) -> Value {
        let v = match self {
            Self::Subscribe(p) | Self::Unsubscribe(p) => serde_json::to_value(p),
            Self::GcodeRun(p) => serde_json::to_value(p),
            Self::GcodeBatch(p) => serde_json::to_value(p),
            Self::MachineHome(p) => serde_json::to_value(p),
            Self::JobStart(p) => serde_json::to_value(p),
            Self::JobExcludeObject(p) => serde_json::to_value(p),
            Self::LogGet(p) => serde_json::to_value(p),
            Self::FilesDelete(p) => serde_json::to_value(p),
            Self::EddyAccept(p) => serde_json::to_value(p),
            Self::MachineForceMove(p) => serde_json::to_value(p),
            Self::HeaterCalibrate(p) => serde_json::to_value(p),
            Self::HeaterApply(p) => serde_json::to_value(p),
            Self::ProbeAt(p) => serde_json::to_value(p),
            Self::GcodeOffsetSet(p) | Self::GcodeOffsetAdjust(p) => serde_json::to_value(p),
            Self::FactorsSet(p) => serde_json::to_value(p),
            Self::ObjectsSchema(p) => serde_json::to_value(p),
            Self::ObjectsGet(p) => serde_json::to_value(p),
            Self::ObjectsSubscribe(p) => serde_json::to_value(p),
            Self::ResonanceCheck(p) | Self::ResonanceMeasure(p) => serde_json::to_value(p),
            Self::ResonanceApply(p) => serde_json::to_value(p),
            Self::ResonanceData(p) => serde_json::to_value(p),
            Self::MachineJog(p) => serde_json::to_value(p),
            Self::HeaterSetTarget(p) => serde_json::to_value(p),
            Self::FanSet(p) => serde_json::to_value(p),
            Self::AccelRecord(p) => serde_json::to_value(p),
            Self::AccelData(p) => serde_json::to_value(p),
            Self::SessionCall(p) => serde_json::to_value(p),
            Self::DriverRegRead(p) => serde_json::to_value(p),
            Self::DriverRegWrite(p) => serde_json::to_value(p),
            Self::SessionClose(p) => serde_json::to_value(p),
            Self::ExtRestart(p) => serde_json::to_value(p),
            Self::StageConfigure(p) => serde_json::to_value(p),
            Self::StageClear(p) => serde_json::to_value(p),
            Self::StageSet(p) => serde_json::to_value(p),
            Self::MotionMoves(p) => serde_json::to_value(p),
            Self::MotionHistory(p) => serde_json::to_value(p),
            Self::StreamOpen(p) => serde_json::to_value(p),
            Self::StreamClose(p) => serde_json::to_value(p),
            Self::ExtStateSet(p) => serde_json::to_value(p),
            Self::Setup(c) => Ok(c.params()),
            _ => Ok(Value::Object(serde_json::Map::new())),
        };
        v.unwrap_or_else(|_| Value::Object(serde_json::Map::new()))
    }

    /// From a method name and its parameters (`None` or `null`: none).
    pub fn parse(method: &str, params: Option<Value>) -> Result<Self, ApiError> {
        fn p<T: serde::de::DeserializeOwned>(
            method: &str,
            v: Option<Value>,
        ) -> Result<T, ApiError> {
            let v = match v {
                None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
                Some(v) => v,
            };
            serde_json::from_value(v)
                .map_err(|e| ApiError::new(ErrorCode::BadRequest, format!("{method}: params: {e}")))
        }
        Ok(match method {
            "state.get" => Self::StateGet,
            "subscribe" => Self::Subscribe(p(method, params)?),
            "unsubscribe" => Self::Unsubscribe(p(method, params)?),
            "files.list" => Self::FilesList,
            "gcode.run" => Self::GcodeRun(p(method, params)?),
            "gcode.batch" => Self::GcodeBatch(p(method, params)?),
            "machine.home" => Self::MachineHome(p(method, params)?),
            "machine.enable" => Self::MachineEnable,
            "machine.disable" => Self::MachineDisable,
            "machine.recover" => Self::MachineRecover,
            "session.reconnect" => Self::SessionReconnect,
            "job.start" => Self::JobStart(p(method, params)?),
            "job.pause" => Self::JobPause,
            "job.resume" => Self::JobResume,
            "job.cancel" => Self::JobCancel,
            "job.objects" => Self::JobObjects,
            "job.exclude_object" => Self::JobExcludeObject(p(method, params)?),
            "estop" => Self::Estop,
            "config.reload" => Self::ConfigReload,
            "machine.abort" => Self::MachineAbort,
            "machine.skip_dwell" => Self::MachineSkipDwell,
            "queue.clear" => Self::QueueClear,
            "log.get" => Self::LogGet(p(method, params)?),
            "files.delete" => Self::FilesDelete(p(method, params)?),
            "eddy.status" => Self::EddyStatus,
            "eddy.start" => Self::EddyStart,
            "eddy.accept" => Self::EddyAccept(p(method, params)?),
            "eddy.abort" => Self::EddyAbort,
            "eddy.sensitivity" => Self::EddySensitivity,
            "eddy.sensitivity_apply" => Self::EddySensitivityApply,
            "eddy.offset_apply" => Self::EddyOffsetApply,
            "machine.force_move" => Self::MachineForceMove(p(method, params)?),
            "machine.endstops" => Self::MachineEndstops,
            "heater.calibrate" => Self::HeaterCalibrate(p(method, params)?),
            "heater.last" => Self::HeaterLast,
            "heater.apply" => Self::HeaterApply(p(method, params)?),
            "probe.at" => Self::ProbeAt(p(method, params)?),
            "mesh.get" => Self::MeshGet,
            "macros.list" => Self::MacrosList,
            "gcode_offset.set" => Self::GcodeOffsetSet(p(method, params)?),
            "gcode_offset.adjust" => Self::GcodeOffsetAdjust(p(method, params)?),
            "factors.set" => Self::FactorsSet(p(method, params)?),
            "objects.list" => Self::ObjectsList,
            "objects.schema" => Self::ObjectsSchema(p(method, params)?),
            "objects.get" => Self::ObjectsGet(p(method, params)?),
            "objects.subscribe" => Self::ObjectsSubscribe(p(method, params)?),
            "objects.unsubscribe" => Self::ObjectsUnsubscribe,
            "resonance.check" => Self::ResonanceCheck(p(method, params)?),
            "resonance.measure" => Self::ResonanceMeasure(p(method, params)?),
            "resonance.last" => Self::ResonanceLast,
            "resonance.data" => Self::ResonanceData(p(method, params)?),
            "resonance.apply" => Self::ResonanceApply(p(method, params)?),
            "machine.jog" => Self::MachineJog(p(method, params)?),
            "heater.set_target" => Self::HeaterSetTarget(p(method, params)?),
            "heater.off_all" => Self::HeaterOffAll,
            "fan.set" => Self::FanSet(p(method, params)?),
            "accel.record" => Self::AccelRecord(p(method, params)?),
            "accel.data" => Self::AccelData(p(method, params)?),
            "session.open" => Self::SessionOpen,
            "session.call" => Self::SessionCall(p(method, params)?),
            "session.close" => Self::SessionClose(p(method, params)?),
            "motion.position" => Self::MotionPosition,
            "ext.restart" => Self::ExtRestart(p(method, params)?),
            "driver.reg.read" => Self::DriverRegRead(p(method, params)?),
            "driver.reg.write" => Self::DriverRegWrite(p(method, params)?),
            "stage.configure" => Self::StageConfigure(p(method, params)?),
            "stage.clear" => Self::StageClear(p(method, params)?),
            "stage.set" => Self::StageSet(p(method, params)?),
            "motion.moves" => Self::MotionMoves(p(method, params)?),
            "motion.history" => Self::MotionHistory(p(method, params)?),
            "stream.open" => Self::StreamOpen(p(method, params)?),
            "stream.close" => Self::StreamClose(p(method, params)?),
            "ext.data_dir" => Self::ExtDataDir,
            "ext.state.set" => Self::ExtStateSet(p(method, params)?),
            m if m.starts_with("setup.") => {
                let v = match params {
                    None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
                    Some(v) => v,
                };
                match setup::SetupCall::parse(m, v) {
                    Some(c) => Self::Setup(c?),
                    None => {
                        return Err(ApiError::new(
                            ErrorCode::UnknownMethod,
                            format!("unknown method `{m}`"),
                        ));
                    }
                }
            }
            other => {
                return Err(ApiError::new(
                    ErrorCode::UnknownMethod,
                    format!("unknown method `{other}`"),
                ));
            }
        })
    }

    /// The request message with `id`.
    pub fn request(&self, id: u64) -> Request {
        Request {
            id,
            method: self.method().into(),
            params: self.params(),
        }
    }
}

/// A request as it goes on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the client; the response carries it.
    pub id: u64,
    /// `namespace.verb`.
    pub method: String,
    /// The method's parameters.
    pub params: Value,
}

/// A request as received, before its method is looked up.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RawRequest {
    /// The id (required).
    pub id: u64,
    /// The method (required).
    pub method: String,
    /// The parameters.
    #[serde(default)]
    pub params: Option<Value>,
}

/// Parse one received message into an id and a call. The error carries the
/// id when the message had a usable one (so the answer can be matched).
pub fn parse_request(text: &str) -> Result<(u64, Call), (Option<u64>, ApiError)> {
    let v: Value = serde_json::from_str(text).map_err(|e| {
        (
            None,
            ApiError::new(ErrorCode::BadRequest, format!("not JSON: {e}")),
        )
    })?;
    let id = v.get("id").and_then(Value::as_u64);
    let raw: RawRequest = serde_json::from_value(v).map_err(|e| {
        (
            id,
            ApiError::new(
                ErrorCode::BadRequest,
                format!("not a request (`id`: unsigned integer, `method`: string): {e}"),
            ),
        )
    })?;
    let call = Call::parse(&raw.method, raw.params).map_err(|e| (Some(raw.id), e))?;
    Ok((raw.id, call))
}

/// The first message on every connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// Always `hello`.
    #[serde(rename = "type")]
    pub kind: String,
    /// [`API_VERSION`].
    pub api: u32,
    /// The daemon's version.
    pub daemon: String,
    /// The printer's name (the config file's stem).
    pub printer: String,
    /// Random per daemon start: a new value means the daemon restarted.
    pub instance: String,
    /// The methods this daemon has.
    pub methods: Vec<String>,
}

/// The answer to a request: `result` or `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// The request's id; `null` when the request had none that could be
    /// read.
    pub id: Option<u64>,
    /// The method's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
    /// The object model's sequence number when the answer was sent: the
    /// answer was given in that state or a later one (absent from an
    /// answer made outside the daemon's core).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

impl Response {
    /// As a `Result`.
    pub fn into_result(self) -> Result<Value, ApiError> {
        match (self.result, self.error) {
            (_, Some(e)) => Err(e),
            (Some(v), None) => Ok(v),
            (None, None) => Ok(Value::Null),
        }
    }
}

/// A topic's message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "topic", content = "data", rename_all = "kebab-case")]
pub enum Notification {
    /// An event.
    Event(Event),
    /// A console line and its output.
    Console(ConsoleEntry),
    /// Job progress.
    Job(JobStatus),
    /// Changes of the connection's object selection.
    Objects(objects::ObjectsDelta),
}

impl Notification {
    /// Its topic.
    pub fn topic(&self) -> Topic {
        match self {
            Self::Event(_) => Topic::Event,
            Self::Console(_) => Topic::Console,
            Self::Job(_) => Topic::Job,
            Self::Objects(_) => Topic::Objects,
        }
    }
}

/// Anything the daemon sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
// Short-lived, one at a time: not worth boxing the common variants.
#[allow(clippy::large_enum_variant)]
pub enum ServerMessage {
    /// On connect.
    Hello(Hello),
    /// To subscribers.
    Notification(Notification),
    /// The answer to a request.
    Response(Response),
}

impl ServerMessage {
    /// One line of JSON (no newline).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
}

/// `job.exclude_object` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExcludeObjectParams {
    /// The object's name, exactly as `job.objects` lists it.
    pub name: String,
    /// The job the name was resolved against (`job.objects`' `job`, or
    /// `id` of the job status). When given and it is not the running
    /// job's, the request is refused and nothing is excluded. Absent: the
    /// running job, whichever it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

/// One labelled object of the running job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectState {
    /// Name as the file gives it.
    pub name: String,
    /// Centre `[x, y]`, mm, if the file gives one.
    pub center: Option<[f64; 2]>,
    /// Outline, mm (closes implicitly; empty: none).
    pub polygon: Vec<[f64; 2]>,
    /// In the excluded set.
    pub excluded: bool,
    /// Between its start and end marker as the job has read them.
    pub current: bool,
}

/// The bed in the file's coordinates, from the X and Y axis limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BedRange {
    /// `[min, max]` of X, mm.
    pub x: [f64; 2],
    /// `[min, max]` of Y, mm.
    pub y: [f64; 2],
}

/// Result of `job.objects`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobObjectsResult {
    /// The identifier of the job these objects belong to (its status
    /// `id`): pass it back as `job.exclude_object`'s `job`.
    #[serde(default)]
    pub job: Option<String>,
    /// The objects in file order.
    pub objects: Vec<ObjectState>,
    /// For drawing them.
    pub bed: BedRange,
}

/// Result of a method that only acknowledges (`job.pause`, `job.resume`,
/// `job.cancel`, `job.exclude_object`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ack {}

/// Result of `estop`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EstopResult {
    /// The machine was halted now: heaters off and a halt sent to every
    /// device, also when it was faulted already (false: there is no
    /// machine, or see `pending`).
    pub halted: bool,
    /// Bring-up is running: the machine is halted as soon as it exists.
    pub pending: bool,
    /// Queued commands this stop cancelled (each answered `cancelled`).
    pub dropped: u32,
}

/// What a `config.reload` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReloadOutcome {
    /// The file loads and its settings equal the running config's (text
    /// may have moved): the session goes on.
    Unchanged,
    /// The file does not load: `errors` says why; the running session (if
    /// any) is untouched.
    Invalid,
    /// The new config applies: the session was ended and brought up again
    /// with it (or, with no session, the next bring-up uses it).
    Reloaded,
}

/// Result of `config.reload`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReloadResult {
    /// What happened.
    pub outcome: ReloadOutcome,
    /// The diagnostics when `invalid`; the new config's warnings when
    /// `reloaded`.
    pub errors: Vec<String>,
    /// What was done, for people. First, when the file loads, a line
    /// starting `note: ` for each value the saved data overrides.
    pub output: Vec<String>,
    /// The machine state afterwards as text; `null` without a machine (no
    /// device, a failed bring-up, the config never loaded).
    pub machine: Option<String>,
    /// `errors` as structured diagnostics.
    #[serde(default)]
    pub diagnostics: Vec<setup::Diagnostic>,
}

/// What a `machine.abort` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AbortEffect {
    /// Nothing was running: nothing was done.
    Nothing,
    /// The abort was passed to the running console or typed command (or
    /// stopped a taken command from starting). The operation ends at its
    /// next check (a dwell with nothing moving ends without a fault, the
    /// rest of the queue dropped); `estop` is the reliable stop.
    Signalled,
    /// A command is running that an abort cannot end (`config.reload`,
    /// `session.reconnect`, `machine.recover`: each is bounded): nothing
    /// was done.
    NotAbortable,
}

/// Result of `machine.abort`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbortResult {
    /// The queued command that was running (`null`: none).
    pub running: Option<String>,
    /// Whether the abort was passed on to it.
    pub effect: AbortEffect,
}

/// Result of `machine.skip_dwell`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkipDwellResult {
    /// A dwell was being waited out and was ended (`false`: none was; a
    /// dwell planned inside a run of moves is not ended either).
    pub skipped: bool,
}

/// Result of `queue.clear`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueClearResult {
    /// Queued commands dropped (each answered `cancelled`).
    pub dropped: u32,
}

/// Result of `log.get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogResult {
    /// The events, oldest first.
    pub events: Vec<Event>,
    /// More kept events follow the last one (ask again with `after` set to
    /// its `seq`).
    pub more: bool,
    /// The oldest kept event's `seq` (0: the log is empty); earlier ones
    /// have been dropped (the log keeps 500).
    pub first_seq: u64,
}

/// Result of `subscribe` / `unsubscribe`: the client's topics afterwards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicsResult {
    /// Subscribed topics.
    pub topics: Vec<Topic>,
}

/// Result of `gcode.run` and `machine.*`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputResult {
    /// Output lines (M114, M105, reports, notes).
    pub output: Vec<String>,
    /// The machine state afterwards, as text.
    pub machine: String,
}

/// One output line of a `gcode.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchOutput {
    /// The batch line it came from, counted from 1.
    pub line: usize,
    /// The text (M114, M105, reports, notes).
    pub text: String,
}

/// The line a `gcode.batch` stopped on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchFailure {
    /// Its number in the batch, counted from 1.
    pub line: usize,
    /// The line.
    pub text: String,
    /// What went wrong.
    pub error: ApiError,
}

/// Motion statistics of one device over a `gcode.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchDeviceStats {
    /// Device name.
    pub name: String,
    /// Segments sent.
    pub segments: u64,
    /// Bytes of those messages (header included).
    pub bytes: u64,
    /// Classic CAN frames they need (one ack frame per segment comes back).
    pub can_frames: u64,
    /// Least sent-but-not-run motion seen while a run streamed, s (since
    /// the session started).
    pub least_queued_s: f64,
    /// Time below the queue guarantee, s (since the session started).
    pub below_guarantee_s: f64,
}

/// Motion statistics of a `gcode.batch` (`stats: true`): the numbers of
/// the standalone `gcode` command. Counts are of this batch; the junction
/// maximum and the queue figures are since the session started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchStats {
    /// Machine time the batch took (simulated time under a virtual clock), s.
    pub machine_s: f64,
    /// Moves committed (dwells excluded).
    pub moves: u64,
    /// Moves the interpreter queued.
    pub queued_moves: u64,
    /// Dwells committed.
    pub dwells: u64,
    /// Runs (rest to rest) started.
    pub runs: u64,
    /// Full stops inside runs.
    pub stops: u64,
    /// Path length, mm.
    pub distance_mm: f64,
    /// Planned motion time, s.
    pub planned_s: f64,
    /// Mean junction (entry) speed of the batch's moves, mm/s.
    pub junction_mean: f64,
    /// Largest junction speed, mm/s.
    pub junction_max: f64,
    /// Unknown commands skipped.
    pub unknown_skipped: u64,
    /// The queue guarantee the device figures compare with, s.
    pub min_queue_time_s: f64,
    /// Per device.
    pub devices: Vec<BatchDeviceStats>,
    /// Heater hold summary at the end of the batch.
    #[serde(default)]
    pub heaters: Vec<HeaterHold>,
    /// Link counters of each device over the batch.
    #[serde(default)]
    pub links: Vec<BatchLinkStats>,
    /// `--sim` with a simulated CAN bus: its frames over the batch.
    #[serde(default)]
    pub can_bus: Option<BatchCanBus>,
}

/// One device's link counters over a `gcode.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchLinkStats {
    /// Device name.
    pub name: String,
    /// The counters (differences over the batch).
    pub link: LinkCounters,
}

/// A simulated CAN bus over a `gcode.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchCanBus {
    /// Frames on the bus, both directions.
    pub frames: u64,
    /// Bit rate the load is computed at (the simulated bus does not model
    /// bit timing), bit/s.
    pub bit_rate: u64,
    /// Load over the planned motion time at that bit rate (125 bits per
    /// 8-byte classic frame, stuffing included), 0..1; `null` without
    /// planned motion. An upper bound: every frame of the run counts
    /// (heat-up waits and dwells too), over the planned motion time only.
    pub load: Option<f64>,
}

/// Result of `gcode.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchResult {
    /// Lines answered OK (blank and comment lines included).
    pub lines: usize,
    /// Output, in order, with the line each came from.
    pub output: Vec<BatchOutput>,
    /// The line it stopped on (`None`: every line ran).
    pub failed: Option<BatchFailure>,
    /// With `stats: true`.
    pub stats: Option<BatchStats>,
    /// The machine state afterwards, as text.
    pub machine: String,
}

/// One endstop as read by `machine.endstops`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndstopState {
    /// The axis it homes (`x`, `y`, `z`).
    pub axis: String,
    /// Device name.
    pub device: String,
    /// Board input name.
    pub input: String,
    /// Effective MCU pull: `up`, `down` or `none`.
    pub pull: String,
    /// `pull` comes from the printer config (not the board default).
    pub pull_from_config: bool,
    /// Pull resistor fitted on the board: `up`, `down` or `none`.
    pub external_pull: String,
    /// Nothing pulls the input: an open contact's reading means nothing.
    pub floating: bool,
    /// The line reads high.
    pub level_high: bool,
    /// That level means triggered (`trigger=`).
    pub triggered: bool,
}

/// Result of `machine.endstops`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndstopsResult {
    /// Every configured endstop, X, Y, Z order.
    pub endstops: Vec<EndstopState>,
    /// The CLI's `endstops` text.
    pub output: Vec<String>,
}

/// A fitted heater model (`control "model"` of the config).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterModel {
    /// °C per unit of duty at steady state.
    pub gain: f64,
    /// s.
    pub time_constant: f64,
    /// s.
    pub dead_time: f64,
    /// Fraction of the gain lost with the fan at full.
    pub fan_loss: f64,
    /// A PTC heater: 100 °C above ambient its power is `1 / (1 + this)` of
    /// that when cold (0: constant power).
    #[serde(default)]
    pub power_fall: f64,
    /// °C.
    pub ambient: f64,
}

/// PID gains (`control "pid"` of the config), for a duty of 0..1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterPidGains {
    /// Duty per °C.
    pub kp: f64,
    /// Duty per °C and second.
    pub ki: f64,
    /// Duty per °C/s.
    pub kd: f64,
}

/// What the PID calibration measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterPid {
    /// The gains to use (Tyreus-Luyben), as in `config_text`.
    pub gains: HeaterPidGains,
    /// The more aggressive gains of the same run (Ziegler-Nichols).
    pub ziegler_nichols: HeaterPidGains,
    /// Period of the oscillation, s.
    pub period: f64,
    /// Its swing, lowest to highest reading, °C.
    pub swing: f64,
}

/// Result of `heater.calibrate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterCalibrateResult {
    /// The heater.
    pub heater: String,
    /// The fitted model (method `model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<HeaterModel>,
    /// Fit residual, °C/s (method `model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rms: Option<f64>,
    /// The gains (method `pid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<HeaterPid>,
    /// Duration of the run, s.
    pub seconds: f64,
    /// Samples used (method `model`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<u64>,
    /// The heater's `control ... { ... }` node with the result, as it is
    /// in the saved data.
    pub config_text: String,
    /// The saved data file that holds the result; it is in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<String>,
    /// Why the result is neither saved nor in force. With neither this nor
    /// `saved` the daemon is an older one that saves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_saved: Option<String>,
    /// For people.
    pub output: Vec<String>,
}

/// One heater in `heater.last`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeaterLast {
    /// The heater.
    pub heater: String,
    /// The last result (kept when a later run gives none). `heater.apply`
    /// brings `config_text`, `saved` and `not_saved` up to date.
    pub result: Option<HeaterCalibrateResult>,
    /// Why the latest run of this heater gave no result (`null` when it
    /// gave the one in `result`).
    pub error: Option<String>,
    /// The gains of `result` that are saved and in force (method `pid`):
    /// `null` for a model and when nothing was saved.
    #[serde(default)]
    pub gains: Option<HeaterGains>,
    /// This heater was calibrated, and that was cleared with its machine (a
    /// config reload that changed the config, a reconnect). What was saved
    /// stays saved.
    #[serde(default)]
    pub cleared: bool,
}

/// Result of `heater.last`: kept while the machine is up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeaterLastResult {
    /// The heaters calibrated since the daemon started, in the order of
    /// their first run.
    pub heaters: Vec<HeaterLast>,
}

/// Result of `heater.apply`: saved and in force.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterApplyResult {
    /// The heater.
    pub heater: String,
    /// The set asked for.
    pub gains: HeaterGains,
    /// Its values.
    pub pid: HeaterPidGains,
    /// The heater's `control "pid"` node, as it is in the saved data.
    pub config_text: String,
    /// The saved data file.
    pub saved: String,
    /// For people.
    pub output: Vec<String>,
}

/// Result of `resonance.check` (and the start of a measurement's result):
/// the pre-flight's figures. Nothing moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResonanceCheckResult {
    /// `x` or `y`.
    pub axis: String,
    /// The accelerometer's config name.
    pub accel: String,
    /// Its device.
    pub device: String,
    /// Sample rate, Hz.
    pub sample_rate: u16,
    /// Band swept, Hz: lowest, highest.
    pub band: [f64; 2],
    /// The run's acceleration cap, mm/s².
    pub max_accel: f64,
    /// The run's acceleration per frequency, mm/s² per Hz; absent from an
    /// older daemon (which has 75).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accel_per_hz: Option<f64>,
    /// How far the axis glides back and forth while it shakes, mm (0: not at
    /// all); absent from an older daemon (which does not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glide_distance: Option<f64>,
    /// The glide's acceleration, mm/s²; absent like `glide_distance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glide_accel: Option<f64>,
    /// Peak velocity, mm/s, a stop at any moment of the sweep included.
    pub peak_velocity: f64,
    /// Travel from the start: lowest, highest, mm, a stop at any moment of
    /// the sweep included (the sweep itself returns to the start; a stop
    /// leaves the head where it ends).
    pub travel: [f64; 2],
    /// The start position on the axis, mm (the sweep returns there).
    pub start: f64,
    /// The excitation's duration, s.
    pub duration_s: f64,
    /// Segments per second per moving motor at the busiest moment.
    pub segment_rate: f64,
    /// What the devices carry with the queued-time guarantee, segments/s.
    pub segment_capacity: f64,
    /// The smallest half-period travel, microsteps (at least 1).
    pub min_lobe_usteps: f64,
    /// The stream's duration asked of the device, s.
    pub stream_s: u16,
    /// The accelerometer's chip id (DEVID of an ADXL345, WHO_AM_I of a LIS2DW12) as it answered its
    /// configuration: `resonance.check` contacts the sensor (no stream, no
    /// motion). Absent when it was not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chip_id: Option<u8>,
}

/// One resonance found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResonanceMode {
    /// Natural frequency, Hz.
    pub frequency: f64,
    /// Damping ratio.
    pub damping: f64,
    /// Peak of the measured gain near it.
    pub peak_gain: f64,
    /// Below the resolution of the measurement (reported as at most 0.02).
    pub damping_unresolved: bool,
    /// Its frequency is not clear: it may be wrong.
    pub poorly_resolved: bool,
}

/// One shaper type scored on the measured resonances.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResonanceCandidate {
    /// `zv`, `mzv` or `zvd`.
    pub shaper: String,
    /// Hz (as in the config line).
    pub frequency: f64,
    /// Damping ratio (as in the config line).
    pub damping: f64,
    /// Predicted remaining vibration after a corner, fraction of unshaped.
    pub remaining: f64,
    /// Its worst case with the resonances up to `tolerance` off.
    pub worst: f64,
    /// Both at most 10 %.
    pub passes: bool,
    /// Shaper duration, ms.
    pub length_ms: f64,
    /// The corner it cuts at the config's square-corner velocity, mm.
    pub corner_cut_mm: f64,
    /// The config line for this shaper.
    pub config_line: String,
}

/// Plot data per frequency bin of the band.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResonancePlot {
    /// Hz.
    pub frequency: Vec<f64>,
    /// Measured gain |H|.
    pub gain: Vec<f64>,
    /// Coherence, 0 to 1.
    pub coherence: Vec<f64>,
    /// Whether the bin was used in the fit.
    pub used: Vec<bool>,
    /// |H| times each candidate's residual, in `candidates` order.
    pub shaped: Vec<Vec<f64>>,
}

/// Result of `resonance.measure`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResonanceResult {
    /// `x` or `y`.
    pub axis: String,
    /// When it ended: daemon time, s (the state's `t_s` clock).
    pub t_s: f64,
    /// The pre-flight's figures.
    pub check: ResonanceCheckResult,
    /// Strongest first.
    pub modes: Vec<ResonanceMode>,
    /// `zv`, `mzv`, `zvd`.
    pub candidates: Vec<ResonanceCandidate>,
    /// Index of the suggestion in `candidates`.
    pub suggested: usize,
    /// Nothing passes the 10 % target (the least worst case is suggested).
    pub flagged: bool,
    /// The resonance frequency is not clear: `resonance.apply` takes only a
    /// shaper named by the user.
    pub unresolved: bool,
    /// The frequency is clear but the shape of the response is not ideal, so
    /// the figures of the candidates are estimates: this says so, to show with
    /// the result and before applying it. Of such a result only `worst` is to
    /// be shown, as a bound ("probably under N %", rounded up): `remaining`
    /// is the figure for an ideal resonance. Never with `unresolved`; absent for
    /// a good result and from a daemon that does not know this state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// The frequency tolerance of `worst` (0.05; 0.1 with a `warning`).
    pub tolerance: f64,
    /// The suggested shaper as config text (the axis node).
    pub config_text: String,
    /// Sensor direction of the axis (unit vector in the sensor's frame).
    pub direction: [f64; 3],
    /// Measured gain over the orientation band.
    pub gain: f64,
    /// Measured scale against the fitted model (0.8 to 1.25 accepted).
    pub scale: f64,
    /// Samples analysed.
    pub samples: u64,
    /// Samples lost.
    pub lost: u64,
    /// Chip FIFO overflows.
    pub overflows: u64,
    /// Bound on the alignment of the samples with the motion, ms.
    pub alignment_ms: f64,
    /// The resonances were fitted to the height of the response alone, not
    /// to its phase: the sample times were in doubt, or the phase did not fit. Then
    /// `unresolved` is set too.
    #[serde(default)]
    pub by_magnitude: bool,
    /// Why the result cannot be trusted and what to do instead: the frequency
    /// is not clear, or the glide was too slow for the shaking. Then
    /// `unresolved` and `flagged` are set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
    /// Plot data.
    pub plot: ResonancePlot,
    /// For people.
    pub output: Vec<String>,
}

/// The measured response of a sweep that gave no result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResonanceResponse {
    /// The band swept, Hz.
    pub band: [f64; 2],
    /// Plot data, without `shaped`.
    pub plot: ResonancePlot,
    /// For people: the gains in short and the sample timing.
    pub output: Vec<String>,
}

/// Result of `resonance.data`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResonanceDataResult {
    /// `x` or `y`.
    pub axis: String,
    /// When the sweep ended: daemon time, s. Another sweep has another: rows
    /// of the two do not belong together.
    pub t_s: f64,
    /// What the sweep was, for the head of a file.
    pub notes: Vec<String>,
    /// The columns' names, with their units.
    pub columns: Vec<String>,
    /// Rows in all.
    pub total: u64,
    /// The first row given.
    pub from: u64,
    /// One value per column.
    pub rows: Vec<Vec<f64>>,
}

/// One axis in `resonance.last`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResonanceAxisLast {
    /// The last result (kept when a later run gives none).
    pub result: Option<ResonanceResult>,
    /// Why the latest run of this axis gave no result (`null` when it
    /// gave the one in `result`).
    pub error: Option<String>,
    /// The response the latest run measured when it gave no result; absent
    /// when it ended before there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<ResonanceResponse>,
    /// Samples of the latest run that `resonance.data` gives (0: none).
    #[serde(default)]
    pub samples: u64,
    /// This axis was measured, and that was cleared with its machine (a
    /// config reload that changed the config, a reconnect): measure again.
    #[serde(default)]
    pub cleared: bool,
}

/// Result of `resonance.last`: kept while the machine it was measured on is
/// up (not saved).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResonanceLastResult {
    /// X.
    pub x: ResonanceAxisLast,
    /// Y.
    pub y: ResonanceAxisLast,
}

/// The sample-timing fit of a recording or of one stretch of it
/// (`AccelStream::fit`): `tick = t0 + period x index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelFitInfo {
    /// Device ticks per sample.
    pub period_ticks: f64,
    /// The real rate, Hz (the device's tick rate over the period).
    pub rate_hz: f64,
    /// Reads used for the fit.
    pub reads: u64,
    /// Reads left out as late (more than two nominal periods above the
    /// line).
    pub late: u64,
    /// The largest residual above the line of the reads used, ticks.
    pub spread_ticks: f64,
    /// How far a sample's time can be off, ticks.
    pub error_ticks: f64,
    /// The same, ms.
    pub error_ms: f64,
}

/// One stretch of a recording between chip FIFO overflows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelStretchInfo {
    /// First sample index.
    pub from: u64,
    /// One past the last index; absent: to the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<u64>,
    /// Samples in it.
    pub samples: u64,
    /// Its fit; absent when the reads gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<AccelFitInfo>,
}

/// One device clock model's uncertainty over a recording, µs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelClockInfo {
    /// The device.
    pub device: String,
    /// It carries the accelerometer.
    pub accel: bool,
    /// At the start.
    pub start_us: f64,
    /// At the end.
    pub end_us: f64,
    /// The largest seen.
    pub max_us: f64,
    /// When that was, s after the start; absent from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_at_s: Option<f64>,
}

/// The alignment bound of a recording: what `resonance.measure` compares
/// with its 3 ms limit, by the clock models as they were meanwhile, ms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelAlignInfo {
    /// The bound.
    pub bound_ms: f64,
    /// The stretch fit's stated error at the worst sample.
    pub fit_ms: f64,
    /// The accelerometer device's clock uncertainty at that sample.
    pub clock_ms: f64,
    /// The motion devices' clock uncertainty (added to the bound).
    pub motion_ms: f64,
    /// The motion device that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_device: Option<String>,
    /// First sample index of the stretch that held the worst sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stretch_from: Option<u64>,
    /// The limit the bound is held against, ms.
    pub limit_ms: f64,
}

/// Batches of one status in a recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelStatusCount {
    /// `ok`, `overflow`, `bus error`, `not configured`, `time limit`,
    /// `trigger armed`.
    pub status: String,
    /// Batches.
    pub batches: u64,
}

/// Result of `accel.record`: the summary; the rows by `accel.data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelRecordResult {
    /// The recording's id (for `accel.data`).
    pub id: u64,
    /// The accelerometer's config name.
    pub accel: String,
    /// Its device.
    pub device: String,
    /// The chip (`ADXL345`, `LIS2DW12`).
    pub chip: String,
    /// The chip id as it answered the configuration.
    pub chip_id: u8,
    /// Nominal rate, Hz.
    pub rate_hz: u16,
    /// Range, ±g.
    pub range_g: u8,
    /// Asked, s.
    pub seconds_asked: f64,
    /// Recorded, s.
    pub seconds: f64,
    /// The device's tick rate, Hz.
    pub tick_rate_hz: f64,
    /// How it ended.
    pub end: String,
    /// Samples recorded.
    pub samples: u64,
    /// Reads of the chip's FIFO, one per batch (the fits' input).
    pub reads: u64,
    /// Batches taken.
    pub batches: u64,
    /// Batches by status (only those seen).
    pub statuses: Vec<AccelStatusCount>,
    /// Batches refused (duplicate, stale, another stream).
    pub refused: u64,
    /// Gaps in the sample indices.
    pub gaps: u64,
    /// Samples missing in them.
    pub lost: u64,
    /// Of those, dropped by the device for want of a buffer.
    pub device_dropped: u64,
    /// Batches that flagged a chip FIFO overflow.
    pub overflows: u64,
    /// Mean per axis, g.
    pub mean_g: [f64; 3],
    /// RMS about the mean per axis, g.
    pub rms_g: [f64; 3],
    /// Low bits zero in every raw word, per axis.
    pub low_zero_bits: [u8; 3],
    /// Lowest raw word per axis.
    pub raw_min: [i16; 3],
    /// Highest raw word per axis.
    pub raw_max: [i16; 3],
    /// The fit over the whole stream; absent when the reads gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<AccelFitInfo>,
    /// The fit per stretch between overflows.
    pub stretches: Vec<AccelStretchInfo>,
    /// Every device's clock model, the accelerometer's first.
    pub clocks: Vec<AccelClockInfo>,
    /// The alignment bound; absent from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<AccelAlignInfo>,
}

/// One sample row of `accel.data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelSampleRow {
    /// Index since the stream started.
    pub i: u64,
    /// Device tick from its stretch's fit; absent without a fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t: Option<f64>,
    /// Raw X.
    pub x: i16,
    /// Raw Y.
    pub y: i16,
    /// Raw Z.
    pub z: i16,
}

/// One read row of `accel.data`: the read of a batch's last sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelReadRow {
    /// Index of the newest sample in the FIFO at its poll.
    pub i: u64,
    /// Device tick of the read.
    pub t: u64,
    /// Ticks from that sample to the poll; absent without a fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<f64>,
    /// Left out of the fit as late.
    pub late: bool,
}

/// Result of `accel.data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccelDataResult {
    /// The recording's id.
    pub id: u64,
    /// `samples` or `reads`.
    pub part: String,
    /// Rows of the part in all.
    pub total: u64,
    /// The first row given.
    pub from: u64,
    /// Sample rows (part `samples`).
    pub samples: Vec<AccelSampleRow>,
    /// Read rows (part `reads`).
    pub reads: Vec<AccelReadRow>,
}

/// Result of `resonance.apply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResonanceApplyResult {
    /// `x` or `y`.
    pub axis: String,
    /// The shaper now in force.
    pub shaper: ResonanceCandidate,
    /// The saved data file that holds it; absent from an older daemon, whose
    /// shaper is lost at a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<String>,
    /// For people.
    pub output: Vec<String>,
}

/// Result of `probe.at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeAtResult {
    /// Nozzle X/Y, mm.
    pub nozzle: [f64; 2],
    /// Probe X/Y (nozzle + the probe's offset; the coil centre for the
    /// eddy probe; the nozzle itself for a tap): where the bed was measured,
    /// mm.
    pub probe: [f64; 2],
    /// Bed surface Z there (mean of the samples), mm, in the frame the
    /// last Z homing set: 0 = the bed where Z homing measured it, + = the
    /// bed higher (closer to the nozzle).
    pub z: f64,
    /// Every sample (switch: descent, eddy: reading), as a bed surface Z, mm.
    pub samples: Vec<f64>,
    /// The probe that measured: `"switch"`, `"eddy"` or `"load-cell"`;
    /// `"tap"` when the nozzle touched the bed under an eddy probe.
    pub kind: String,
    /// Max - min of the samples, mm.
    pub spread: f64,
    /// The CLI's `probe-at` text.
    pub output: Vec<String>,
    /// The machine state afterwards, as text.
    pub machine: String,
}

/// Statistics of a bed mesh (of the zero-shifted grid), mm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MeshStatsState {
    /// Lowest value.
    #[schemars(extend("x-unit" = "mm"))]
    pub min: f64,
    /// Highest value.
    #[schemars(extend("x-unit" = "mm"))]
    pub max: f64,
    /// max - min.
    #[schemars(extend("x-unit" = "mm"))]
    pub range: f64,
    /// RMS distance from the least-squares plane.
    #[schemars(extend("x-unit" = "mm"))]
    pub rms_from_plane: f64,
    /// Mean.
    #[schemars(extend("x-unit" = "mm"))]
    pub mean: f64,
}

/// The bed mesh held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MeshState {
    /// Lower grid corner, bed X/Y, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub min: [f64; 2],
    /// Upper grid corner, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub max: [f64; 2],
    /// Points along X and Y.
    #[schemars(extend("x-unit" = "count"))]
    pub count: [u32; 2],
    /// Values, mm, one row per Y (`z[j][i]`, X index `i`), zero at
    /// `reference`.
    #[schemars(extend("x-unit" = "mm"))]
    pub z: Vec<Vec<f64>>,
    /// The nozzle X/Y where the mesh is zero, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub reference: [f64; 2],
    /// What was subtracted to make it zero there, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub shift: f64,
    /// Fade start and end, logical Z, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub fade: [f64; 2],
    /// Statistics.
    #[schemars(extend("x-unit" = "mm"))]
    pub stats: MeshStatsState,
    /// In force now (false: held, but an axis is not homed).
    #[schemars(extend("x-unit" = "none"))]
    pub active: bool,
    /// The CLI's `mesh show` text.
    #[schemars(extend("x-unit" = "none"))]
    pub text: Vec<String>,
}

/// Result of `mesh.get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshGetResult {
    /// The mesh (`null`: none, or no machine).
    pub mesh: Option<MeshState>,
    /// Seconds since the look at the machine it comes from (as
    /// `machine_age_s` of the state document).
    pub age_s: f64,
}

/// One parameter of a G-code macro.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroParamInfo {
    /// Upper case.
    pub name: String,
    /// `number`, `bool` or `string`.
    #[serde(rename = "type")]
    pub ty: String,
    /// The default as written (a value, or `{expr}` evaluated at the
    /// call); `null`: required.
    pub default: Option<String>,
    /// Lowest number allowed (decimal text).
    pub min: Option<String>,
    /// Highest number allowed (decimal text).
    pub max: Option<String>,
    /// A call must give it (it has no default).
    #[serde(default)]
    pub required: bool,
    /// Front-end hint: what it does.
    #[serde(default)]
    pub description: Option<String>,
}

/// A G-code macro of the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroInfo {
    /// Upper case; called in any case.
    pub name: String,
    /// One line (may be empty).
    pub description: String,
    /// Front-end hint: `false` asks front ends that list macros to hide
    /// it. It is callable either way.
    pub visible: bool,
    /// Front-end hint: a label to group macros by.
    pub group: Option<String>,
    /// Parameters, in declaration order.
    pub params: Vec<MacroParamInfo>,
    /// The plugin that declares this command (`null`: a `gcode-macro`).
    /// Called and listed as a macro is; while the plugin is not running a
    /// call fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// A plugin's command that moves nothing: it also runs while a job
    /// prints or is paused (absent: it does not).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub during_job: bool,
}

/// Result of `macros.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacrosResult {
    /// By name. Empty without a loaded config.
    pub macros: Vec<MacroInfo>,
}

/// A file in the G-code directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileInfo {
    /// Name (one path component).
    #[schemars(extend("x-unit" = "none"))]
    pub name: String,
    /// Size, bytes.
    #[schemars(extend("x-unit" = "bytes"))]
    pub size: u64,
}

/// Result of `files.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesResult {
    /// The directory listed.
    pub dir: String,
    /// Its G-code files, by name.
    pub files: Vec<FileInfo>,
}

/// Result of `files.delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesDeleteResult {
    /// The file removed.
    pub name: String,
}

/// The answer to a successful upload (`PUT /api/files/NAME`, an HTTP
/// `201 Created`, or `200 OK` when it replaced a file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadResult {
    /// The file's name.
    pub name: String,
    /// Bytes written.
    pub size: u64,
    /// A file of that name was replaced.
    pub replaced: bool,
}

/// Result of `job.start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobStartResult {
    /// The file.
    pub file: String,
    /// Its size, bytes.
    pub total_bytes: Option<u64>,
    /// Its lines.
    pub total_lines: Option<u64>,
}

/// The session part of the daemon state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Session {
    /// No machine.
    None,
    /// Bring-up running.
    Connecting,
    /// A machine exists.
    Up,
    /// The machine is being shut down.
    Closing,
}

/// The config part of the state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigState {
    /// The config loaded.
    pub ok: bool,
    /// The config file.
    pub file: String,
    /// Diagnostics when it did not load, warnings when it did, as text.
    pub errors: Vec<String>,
    /// How the config stands: `missing` (no file), `empty` (no printer
    /// in it), `errors` (it does not load) or `ok`; in the first three
    /// nothing is driven.
    #[serde(default)]
    pub kind: setup::ConfigKind,
    /// `errors` as structured diagnostics (file id, line, column, help).
    #[serde(default)]
    pub diagnostics: Vec<setup::Diagnostic>,
}

/// A device of the machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceState {
    /// Name.
    pub name: String,
    /// Board id.
    pub board: String,
    /// Link failure, if any.
    pub link_failed: Option<String>,
    /// Faulted: the device's driver release is started and not yet
    /// confirmed (retried every second; an unreachable device stays so).
    #[serde(default)]
    pub drivers_unreleased: bool,
    /// Which firmware image the device runs, as it reported at bring-up
    /// (`kiseki_proto::ImageId`, eight hex digits, K-475); `null` when
    /// not known (firmware older than the image id, an image not built
    /// by `ks-fw build`, a simulated device) or from an older daemon.
    #[serde(default)]
    pub image_id: Option<String>,
}

/// The machine (`kiseki_machine::Status`), present while a session is up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineState {
    /// `connected`, `configured` (motors released), `ready` (motors
    /// enabled), `faulted`, `shutdown`.
    pub state: String,
    /// The fault reason while `faulted`.
    pub reason: Option<String>,
    /// Homed axes (X, Y, Z).
    pub homed: [bool; 3],
    /// Toolhead position, mm; `null` for an axis that is not homed.
    pub position: [Option<f64>; 3],
    /// Faulted: seconds until every driver is released; `null` when not
    /// pending.
    pub release_in_s: Option<f64>,
    /// Faulted and every reachable device released its drivers.
    pub fault_released: bool,
    /// The idle timeout, seconds (`machine { idle-timeout }`); `null`
    /// when it is off (or from an older daemon).
    #[serde(default)]
    pub idle_timeout_s: Option<f64>,
    /// Seconds until the idle timeout releases the motors and turns the
    /// heaters and free fans off; `null` when it is not counting (off, a
    /// command or job running, motion queued, or it already fired since
    /// the last command).
    #[serde(default)]
    pub idle_release_in_s: Option<f64>,
    /// Devices.
    pub devices: Vec<DeviceState>,
    /// The longest time anything has held the machine lock since the
    /// session's bring-up, seconds: an emergency stop waits at most this
    /// long for the lock (a diagnostic; `Machine::longest_lock_hold`).
    #[serde(default)]
    pub lock_hold_max_s: f64,
}

/// A heater.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterState {
    /// Name.
    pub name: String,
    /// Temperature, °C (`null`: no reading yet).
    pub temp: Option<f64>,
    /// Target, °C (0: off).
    pub target: f64,
    /// Output duty, 0..1.
    pub duty: f64,
    /// Control mode (`bang-bang`, `model`, ...); absent from an older
    /// daemon.
    #[serde(default)]
    pub control: Option<String>,
}

/// A fan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FanState {
    /// Name.
    pub name: String,
    /// The duty the fan runs at, 0..1 of its `max-power` (while `forced`,
    /// at least its `on-duty`, 1 by default).
    pub duty: f64,
    /// The duty set (M106, `SET_FAN_SPEED`, `fan.set`, a rule), 0..1 of its
    /// `max-power`; differs
    /// from `duty` while `forced`. Absent from an older daemon.
    #[serde(default)]
    pub set_duty: f64,
    /// The heater its config links it to (`None`: unlinked).
    #[serde(default)]
    pub heater: Option<String>,
    /// Held on by its heater link (host or device) or the device's
    /// cooling backstop, whatever was set.
    #[serde(default)]
    pub forced: bool,
}

/// Link counters of one device, host side, since the session's
/// bring-up. A field is absent where the link cannot know it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LinkCounters {
    /// Messages (datagrams) written to the link: client and priority
    /// (stop, alive) messages.
    #[schemars(extend("x-unit" = "count"))]
    pub sent_messages: u64,
    /// Bytes of the client messages written (datagram bytes, before link
    /// framing; priority messages not counted).
    #[schemars(extend("x-unit" = "bytes"))]
    pub sent_bytes: u64,
    /// Datagrams read from the device.
    #[schemars(extend("x-unit" = "count"))]
    pub received_messages: u64,
    /// Bytes of those datagrams.
    #[schemars(extend("x-unit" = "bytes"))]
    pub received_bytes: u64,
}

/// Clock and link figures of one device (`diagnostics.devices`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceDiagnostics {
    /// Device name.
    pub name: String,
    /// Clock rate error against nominal, ppm.
    pub clock_ppm: f64,
    /// Clock model uncertainty now, microseconds.
    pub clock_uncertainty_us: f64,
    /// Clock samples in the model.
    pub clock_samples: u64,
    /// Link counters.
    pub link: LinkCounters,
}

/// A heater's ADC resolution (`diagnostics.heaters`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaterDiagnostics {
    /// Heater name.
    pub name: String,
    /// °C per ADC code at the current temperature (`null`: no reading).
    pub c_per_code: Option<f64>,
}

/// A motor's position (`diagnostics.motors`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotorDiagnostics {
    /// Stepper name.
    pub stepper: String,
    /// Device name.
    pub device: String,
    /// Motor index on the device.
    pub index: u8,
    /// Whole microsteps; `null` from a fault to the recover.
    pub usteps: Option<i64>,
    /// Machine-frame travel, mm.
    pub mm: f64,
}

/// The bed mesh correction where the toolhead stands
/// (`diagnostics.mesh`): `motor_z - logical_z == mesh * fade`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MeshCorrection {
    /// Nozzle X, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub x: f64,
    /// Nozzle Y, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub y: f64,
    /// Logical Z (G-code, M114), mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub logical_z: f64,
    /// Motor-frame Z, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub motor_z: f64,
    /// The mesh value at X/Y, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub mesh: f64,
    /// The fade factor at the logical Z, 0..1.
    #[schemars(extend("x-unit" = "fraction"))]
    pub fade: f64,
}

/// A simulated CAN bus (`--sim` with a CAN device): every frame on it,
/// both directions, since the simulator started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanBusDiagnostics {
    /// Frames on the bus.
    pub frames: u64,
}

/// Diagnostic figures (`diagnostics`): refreshed with every look at the
/// machine but never a reason by themselves for an `objects` delta
/// (user decision 2026-12-03); `state.get` returns them as of the last
/// look (`machine_age_s`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostics {
    /// Per device, in config order.
    pub devices: Vec<DeviceDiagnostics>,
    /// Background clock samples taken since the bring-up.
    pub clock_samples: u64,
    /// Per heater.
    pub heaters: Vec<HeaterDiagnostics>,
    /// The toolhead in the motor frame (the bed mesh in force not
    /// removed), mm; `null` for an axis that is not homed.
    pub motor_position: [Option<f64>; 3],
    /// With a bed mesh in force, its correction where the toolhead stands.
    pub mesh: Option<MeshCorrection>,
    /// Every motor.
    pub motors: Vec<MotorDiagnostics>,
    /// `--sim`: the simulated toolhead from the emitted microsteps, mm.
    pub sim_toolhead: Option<[f64; 3]>,
    /// `--sim` with a simulated CAN bus.
    pub can_bus: Option<CanBusDiagnostics>,
}

/// One heater's hold over a run (a batch or a job): only readings taken
/// during the run count. Listed only for a heater that had a non-zero
/// target at some time in the run and has a reading. `target`..`samples`
/// are the last target that settled during the run (readings minus the
/// target once within 1 °C of it, until the target changed, only the
/// run's readings).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HeaterHold {
    /// Heater name.
    #[schemars(extend("x-unit" = "none"))]
    pub name: String,
    /// The target held, °C (`null`: no target settled during the run).
    #[schemars(extend("x-unit" = "degC"))]
    pub target: Option<f64>,
    /// Lowest reading minus the target, °C.
    #[schemars(extend("x-unit" = "degC"))]
    pub min: Option<f64>,
    /// Highest reading minus the target, °C.
    #[schemars(extend("x-unit" = "degC"))]
    pub max: Option<f64>,
    /// Readings counted.
    #[schemars(extend("x-unit" = "count"))]
    pub samples: u64,
    /// Targets that settled during the run before this one.
    #[serde(default)]
    #[schemars(extend("x-unit" = "count"))]
    pub earlier: u64,
    /// The target at the end settled during the run (`target` is it);
    /// false with `target_now` above 0: not reached by the end.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none"))]
    pub settled_now: bool,
    /// Temperature at the end, °C.
    #[schemars(extend("x-unit" = "degC"))]
    pub temp: Option<f64>,
    /// Target at the end, °C.
    #[schemars(extend("x-unit" = "degC"))]
    pub target_now: f64,
}

/// A temperature sensor without a heater (`temperature-sensor`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorState {
    /// Name.
    pub name: String,
    /// Temperature, °C (`null`: no reading yet, or a sensor fault).
    pub temp: Option<f64>,
    /// Why there is no reading, if a sensor fault.
    pub fault: Option<String>,
}

/// A light: a single-colour `led` or an addressable `neopixel` chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedState {
    /// Name.
    pub name: String,
    /// `led` or `neopixel`.
    pub kind: String,
    /// The last brightness set, 0..1 (`led`; `null` for a neopixel).
    pub brightness: Option<f64>,
    /// The last colour of each LED, `[r, g, b, w]` 0..1 (`neopixel`;
    /// empty for an `led`).
    pub colors: Vec<[f64; 4]>,
}

/// Job progress (`kiseki_gcode::job::JobStatus`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JobStatus {
    /// File name.
    #[schemars(extend("x-unit" = "none"))]
    pub name: String,
    /// `idle`, `running`, `pausing`, `paused`, `cancelling`, `done`,
    /// `cancelled`, `failed`; in `last_job` also `interrupted` (the daemon
    /// stopped while the job ran: restored from the job journal at start,
    /// never resumed).
    #[schemars(extend(
        "x-unit" = "none",
        "enum" = ["idle", "running", "pausing", "paused", "cancelling", "done", "cancelled", "failed", "interrupted"]
    ))]
    pub state: String,
    /// The job's identifier: new for every started job, unique across
    /// daemon restarts (it embeds the daemon's `instance`), `None` only in
    /// a record from before it existed.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none"))]
    pub id: Option<String>,
    /// Why, when `failed`.
    #[schemars(extend("x-unit" = "none"))]
    pub reason: Option<String>,
    /// Lines executed (print time reached them).
    #[schemars(extend("x-unit" = "count"))]
    pub line: u64,
    /// Lines read (handed to the machine; ahead of `line`).
    #[schemars(extend("x-unit" = "count"))]
    pub read_line: u64,
    /// Lines in the file.
    #[schemars(extend("x-unit" = "count"))]
    pub total_lines: Option<u64>,
    /// Bytes executed.
    #[schemars(extend("x-unit" = "bytes"))]
    pub bytes: u64,
    /// Bytes in the file.
    #[schemars(extend("x-unit" = "bytes"))]
    pub total_bytes: Option<u64>,
    /// Layer being printed.
    #[schemars(extend("x-unit" = "count"))]
    pub layer: Option<u32>,
    /// Executed fraction, 0..1.
    #[schemars(extend("x-unit" = "fraction"))]
    pub progress: Option<f64>,
    /// Z of the current layer, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub z_mm: Option<f64>,
    /// Time since the start, s.
    #[schemars(extend("x-unit" = "s"))]
    pub elapsed_s: f64,
    /// Of which paused, s.
    #[schemars(extend("x-unit" = "s"))]
    pub paused_s: f64,
    /// Estimate of the time left, s.
    #[schemars(extend("x-unit" = "s"))]
    pub remaining_s: Option<f64>,
    /// What the job waits for, as display text: `heating hotend` (an
    /// M109/M190), `waiting for sensor chamber` or `waiting for heater
    /// bed` (a `TEMPERATURE_WAIT`).
    #[schemars(extend("x-unit" = "none"))]
    pub waiting: Option<String>,
    /// The object being printed (between its start and end marker as read
    /// so far).
    #[serde(default)]
    #[schemars(extend("x-unit" = "none"))]
    pub current_object: Option<String>,
    /// Objects excluded, in file order.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none"))]
    pub excluded_objects: Vec<String>,
    /// Objects the file has named so far (0: no labels). Fetch
    /// `job.objects` when it changes.
    #[serde(default)]
    #[schemars(extend("x-unit" = "count"))]
    pub object_count: u32,
}

/// What a finished job left (`last_job`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobReport {
    /// Final status (`done`, `cancelled`, `failed` or `interrupted`).
    pub status: JobStatus,
    /// Its last output lines (200 at most).
    pub output: Vec<String>,
    /// Heater hold summary at the end of the job.
    #[serde(default)]
    pub heaters: Vec<HeaterHold>,
}

/// The command queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueState {
    /// The method being executed.
    pub running: Option<String>,
    /// Commands waiting behind it.
    pub pending: u32,
}

/// The state document (`state.get`): a view of the object model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateDoc {
    /// What most front ends need.
    pub summary: Summary,
    /// Seconds on the daemon's clock since it started.
    pub t_s: f64,
    /// The config.
    pub config: ConfigState,
    /// The session.
    pub session: Session,
    /// Why there is no session, or the last bring-up error.
    pub last_error: Option<String>,
    /// The machine while a session is up, as last looked at.
    pub machine: Option<MachineState>,
    /// Seconds since that look (`machine`, `heaters`, `fans`). The
    /// publisher never waits for the machine: while an operation holds
    /// the machine lock (a homing approach, the enable settle, a recover)
    /// this grows and the rest of the document stays current. 0 without a
    /// machine.
    pub machine_age_s: f64,
    /// Heaters.
    pub heaters: Vec<HeaterState>,
    /// Fans.
    pub fans: Vec<FanState>,
    /// Temperature sensors without a heater.
    #[serde(default)]
    pub sensors: Vec<SensorState>,
    /// LEDs and neopixel chains with their last value.
    #[serde(default)]
    pub leds: Vec<LedState>,
    /// The running job.
    pub job: Option<JobStatus>,
    /// The last finished job, until the next start.
    pub last_job: Option<JobReport>,
    /// The command queue.
    pub queue: QueueState,
    /// `hosts`: the plugins' extension hosts ([`ext::HostState`]) by plugin;
    /// absent when none is started. Every other key is a plugin's object
    /// ([`objects::PluginObj`]) under its name; absent for one without
    /// motion stages.
    pub ext: BTreeMap<String, Value>,
    /// The eddy probe's calibration state; absent when the config has no
    /// eddy probe or no machine is up.
    #[serde(default)]
    pub eddy: Option<EddyState>,
    /// The live G-code offset (kept for the daemon's life, 0 at start).
    #[serde(default)]
    pub gcode_offset: GcodeOffsetState,
    /// Diagnostic figures while a machine is up; absent from an older
    /// daemon.
    #[serde(default)]
    pub diagnostics: Option<Diagnostics>,
}

/// A stationary eddy probe reading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyReading {
    /// Mean sensor frequency, Hz (0 when every sample was far).
    #[schemars(extend("x-unit" = "Hz"))]
    pub freq_hz: f64,
    /// Its standard deviation over the samples, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub std_hz: f64,
    /// Error-free samples averaged.
    #[schemars(extend("x-unit" = "count"))]
    pub samples: u32,
    /// Samples with an error.
    #[schemars(extend("x-unit" = "count"))]
    pub errors: u32,
    /// Far (amplitude-high) samples.
    #[schemars(extend("x-unit" = "count"))]
    pub far: u32,
    /// `height`, `below` (under the calibrated range), `above`, `far`
    /// (amplitude-high: no height) or `uncalibrated`.
    #[schemars(extend("x-unit" = "none"))]
    pub at: String,
    /// The height through the calibration in force, mm (`at` = `height`),
    /// and through the correction of a homing tap if there is one.
    #[schemars(extend("x-unit" = "mm"))]
    pub height_mm: Option<f64>,
    /// The reading as the CLI prints it.
    #[schemars(extend("x-unit" = "none"))]
    pub text: String,
}

/// A calibration in force.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyCalibration {
    /// Points of the fit.
    #[schemars(extend("x-unit" = "count"))]
    pub points: u32,
    /// Calibrated height range, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub range_mm: [f64; 2],
    /// Its frequency range, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub freq_hz: [f64; 2],
    /// Fit RMS, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub rms_mm: f64,
    /// Largest residual, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub max_residual_mm: f64,
}

/// The correction of the eddy probe's readings that a homing tap found: a
/// reading `h` means the height `at_mm + offset_mm + scale * (h - at_mm)`.
/// Measured bed heights use it; homing and the travel guard do not.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyCorrection {
    /// The height it is centred on (`scan-height`), mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub at_mm: f64,
    /// Added to a reading of `at_mm`, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub offset_mm: f64,
    /// True millimetres per millimetre read.
    #[schemars(extend("x-unit" = "none"))]
    pub scale: f64,
}

/// The tap of the last homing of Z.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyTapHomed {
    /// The point of the bed the nozzle touched, X, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub x: f64,
    /// Y, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub y: f64,
    /// The height of the bed there against the Z 0 before, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub z: f64,
    /// Largest difference between the taps used, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub spread: f64,
    /// Taps used.
    #[schemars(extend("x-unit" = "none"))]
    pub samples: u32,
    /// Taps made.
    #[schemars(extend("x-unit" = "none"))]
    pub taps: u32,
    /// The deepest press of a tap, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub pressed: f64,
}

/// What `eddy.sensitivity` found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddySensitivity {
    /// The lowest `sensitivity` that fires at every contact and never above the
    /// bed, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub lowest_hz: f64,
    /// The highest, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub highest_hz: f64,
    /// The value to use, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub recommended_hz: f64,
    /// How far past the contact it fires, on average, mm. The stop comes on
    /// top.
    #[schemars(extend("x-unit" = "mm"))]
    pub press_mm: f64,
    /// At most, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub press_max_mm: f64,
    /// Descents that touched the bed.
    #[schemars(extend("x-unit" = "none"))]
    pub touches: u32,
    /// Descents that stayed above it.
    #[schemars(extend("x-unit" = "none"))]
    pub above_bed: u32,
}

/// The eddy probe's tap: its settings and what it measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyTap {
    /// `sensitivity` in force, Hz.
    #[schemars(extend("x-unit" = "Hz"))]
    pub sensitivity_hz: f64,
    /// `adjust` in force, mm.
    #[schemars(extend("x-unit" = "mm"))]
    pub adjust_mm: f64,
    /// The tap of the last homing of Z; `null`: Z was last homed another way,
    /// or not since the machine came up. Kept when the motors are released.
    #[schemars(extend("x-unit" = "mixed"))]
    pub homed: Option<EddyTapHomed>,
    /// The last `eddy.sensitivity` with a result, on the machine now up.
    #[schemars(extend("x-unit" = "mixed"))]
    pub measured: Option<EddySensitivity>,
}

/// An open calibration session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddySessionState {
    /// Made by the daemon at `eddy.start` (below 2^53: exact in a
    /// JavaScript number).
    #[schemars(extend("x-unit" = "none"))]
    pub id: u64,
    /// The connection that started it.
    #[schemars(extend("x-unit" = "none"))]
    pub started_by: u64,
    /// `open` or `sweeping` (an `eddy.accept` is running).
    #[schemars(extend("x-unit" = "none"))]
    pub step: String,
}

/// Sweep progress while `eddy.accept` runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddySweep {
    /// Points sampled so far.
    #[schemars(extend("x-unit" = "count"))]
    pub index: u32,
    /// Points in total.
    #[schemars(extend("x-unit" = "count"))]
    pub total: u32,
    /// The last sampled point's Z, mm above the accepted Z = 0.
    #[schemars(extend("x-unit" = "mm"))]
    pub z: f64,
}

/// The `eddy` object of the state document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyState {
    /// The eddy probe's name.
    pub name: String,
    /// Why the eddy probe is not working (`null`: configured).
    pub problem: Option<String>,
    /// The calibration in force.
    pub calibrated: Option<EddyCalibration>,
    /// Why there is none (`calibrated` is `null`).
    pub uncalibrated: Option<String>,
    /// The correction in force since a homing tap.
    pub correction: Option<EddyCorrection>,
    /// The tap; `null`: the probe has no `tap` block.
    pub tap: Option<EddyTap>,
    /// The open session.
    pub session: Option<EddySessionState>,
    /// The last reading (`eddy.status`, `eddy.start`).
    pub last_reading: Option<EddyReading>,
    /// When it was taken, seconds on the daemon's clock.
    pub last_reading_t_s: Option<f64>,
    /// While sweeping.
    pub sweep: Option<EddySweep>,
    /// The last accept's outcome, until the next `eddy.start`.
    pub last_result: Option<EddyLastResult>,
    /// Why the last session ended without an accept (abort, estop, fault,
    /// `machine.disable`, `config.reload`, `session.reconnect`), until the
    /// next `eddy.start`.
    pub closed: Option<String>,
}

/// The outcome of the last `eddy.accept`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EddyLastResult {
    /// The file was written and the map is in force.
    #[schemars(extend("x-unit" = "none"))]
    pub ok: bool,
    /// The report (ok) or why not.
    #[schemars(extend("x-unit" = "none"))]
    pub message: String,
    /// The new calibration (ok).
    #[schemars(extend("x-unit" = "mixed"))]
    pub calibration: Option<EddyCalibration>,
}

/// Result of `eddy.sensitivity`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddySensitivityResult {
    /// What was found.
    pub measured: EddySensitivity,
    /// The report.
    pub output: Vec<String>,
}

/// Result of `eddy.sensitivity_apply` and `eddy.offset_apply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddySavedResult {
    /// The value in force and saved: `sensitivity`, Hz, or `adjust`, mm.
    pub value: f64,
    /// The saved data file.
    pub file: String,
    /// The report.
    pub output: Vec<String>,
}

/// Result of `eddy.status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyStatusResult {
    /// The state (as in the state document).
    pub eddy: EddyState,
    /// Why there is no reading (the probe not working, a read error).
    pub reading_error: Option<String>,
    /// The CLI's `eddy-probe` text (with the poll timing line and, when the
    /// reading is far, the advice to check a numeric height before homing Z).
    pub output: Vec<String>,
    /// The device's eddy probe poll timing since the previous read (each
    /// `eddy.status` starts a new window); `None` when the probe is not
    /// working or the read failed (`polls_error`).
    #[serde(default)]
    pub polls: Option<EddyPolls>,
    /// Why the poll timing could not be read.
    #[serde(default)]
    pub polls_error: Option<String>,
}

/// The eddy probe task's poll timing on the device (`eddy.status`), in the
/// window since the previous read: polls that read data and their duration,
/// which on a slow bus shows the real bit rate, and the longest interval
/// between two polls. All zero on the simulator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyPolls {
    /// Polls that read data in the window.
    pub polls: u32,
    /// Shortest poll, µs (0 when `polls` is 0).
    pub poll_min_us: u32,
    /// Typical poll (running mean kept across windows), µs.
    pub poll_typical_us: u32,
    /// Longest poll, µs (0 when `polls` is 0).
    pub poll_max_us: u32,
    /// Longest interval between two poll starts, µs.
    pub interval_max_us: u32,
}

/// Result of `eddy.start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyStartResult {
    /// The new session's id.
    pub session: u64,
    /// A reading at the calibration point.
    pub reading: EddyReading,
    /// For people.
    pub output: Vec<String>,
}

/// Result of `eddy.accept`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyAcceptResult {
    /// The new calibration (in force now).
    pub calibration: EddyCalibration,
    /// Fit warnings.
    pub warnings: Vec<String>,
    /// The file written.
    pub file: String,
    /// For people.
    pub output: Vec<String>,
}

/// Result of `eddy.abort`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EddyAbortResult {
    /// A session was open.
    pub was_open: bool,
}

/// Event severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    /// A state change.
    Info,
    /// Something to look at.
    Warn,
    /// A fault or a failed job.
    Error,
}

/// One entry of the event log (topic `event`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Counts up from 1 per daemon start.
    pub seq: u64,
    /// Seconds on the daemon's clock.
    pub t_s: f64,
    /// Severity.
    pub level: Level,
    /// The text.
    pub message: String,
    /// A progress line of a long operation: its name (`z-tilt`, `quad-gantry-level`,
    /// `bed-mesh`, `heater-calibrate`); `null` for any other event.
    #[serde(default)]
    pub progress: Option<String>,
    /// Motors that lost or got their position reference (enabled,
    /// released, homed, ...); `null` for any other event.
    #[serde(default)]
    pub motors: Option<driver::MotorsEvent>,
    /// An `error` event that says that the nozzle may rest on the bed (a
    /// job that failed on such a refusal; see [`NOZZLE_ON_BED`]).
    #[serde(default)]
    pub nozzle_on_bed: bool,
}

/// One console line with its outcome (topic `console`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsoleEntry {
    /// Counts up from 1 per daemon start.
    pub seq: u64,
    /// Seconds on the daemon's clock when it finished.
    pub t_s: f64,
    /// The connection that sent it (a number per connection).
    pub client: u64,
    /// The line.
    pub line: String,
    /// Its output.
    pub output: Vec<String>,
    /// Why it failed, if it did.
    pub error: Option<ApiError>,
    /// A replayed (kept) copy whose `line` or `output` was truncated; a
    /// live entry is always whole.
    #[serde(default)]
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    /// The password hash vectors; `web/src/lib/credential.test.ts` pins the
    /// page's hash to the same values.
    pub const PASSWORD_VECTORS: [(&str, &str); 5] = [
        (
            "kiseki",
            "9347b09e5bf7ad9fe428c0a7b8c80c7661b4a879cbd3d2771204e1776de28fa8",
        ),
        (
            "secret",
            "51c542b537d42677eae43d93910309b501f8ff08bf6d9ce7b58511b06b147868",
        ),
        (
            "pässwörd",
            "a6ddbb52d21b564c00af8c92f2de4d89de093c741be2c3fa1f75aeef50dc6993",
        ),
        (
            "",
            "b78877d051171caca21f590e8d2d3e6a9ff11c5942e6b91c21d30470431a95e3",
        ),
        (
            "correct horse battery staple",
            "825ccc83899c724b539b7b617c5d4437611ee9401ecd8b3cedc2106a0258904c",
        ),
    ];

    #[test]
    fn the_password_hash_matches_its_vectors() {
        for (p, h) in PASSWORD_VECTORS {
            assert_eq!(super::password_credential(p), h, "{p:?}");
            assert!(super::is_token_shaped(h));
        }
    }

    /// The web page's test pins its hash to these same vectors.
    #[test]
    fn the_web_page_tests_the_same_vectors() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/src/lib/credential.test.ts"
        );
        let web = std::fs::read_to_string(p).expect("the web page's credential test");
        for (pw, h) in PASSWORD_VECTORS {
            assert!(
                web.contains(&format!("['{pw}', '{h}']")),
                "{pw:?} missing in {p}"
            );
        }
    }

    #[test]
    fn a_token_shaped_entry_passes_unchanged() {
        let t = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(super::credential(t), t);
        // Upper case hex is still a token's shape, sent in lower case (a
        // token is printed and compared in lower case; review finding 4).
        assert_eq!(super::credential(&t.to_uppercase()), t);
        assert_eq!(
            super::credential(" 0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef"),
            t
        );
        // One character short or long, or not hex: a password.
        assert_eq!(
            super::credential(&t[1..]),
            super::password_credential(&t[1..])
        );
        let long = format!("{t}0");
        assert_eq!(super::credential(&long), super::password_credential(&long));
        let g = t.replace('a', "g");
        assert_eq!(super::credential(&g), super::password_credential(&g));
        assert_eq!(super::credential("kiseki"), PASSWORD_VECTORS[0].1);
        // Spaces around an entry are dropped, as the web page does.
        assert_eq!(super::credential(" kiseki\n"), PASSWORD_VECTORS[0].1);
        assert_eq!(super::credential(&format!(" {t} ")), t);
    }

    /// K-938: a local client with no flag and no variable sends the
    /// default password; any given value, an empty one included, wins.
    #[test]
    fn a_local_client_falls_back_to_the_default_password() {
        let k = PASSWORD_VECTORS[0].1;
        let f = super::client_credential_or_default;
        assert_eq!(f(None, None).as_deref(), Some(k));
        assert_eq!(f(None, Some("x")), Some(super::password_credential("x")));
        assert_eq!(f(Some("y"), None), Some(super::password_credential("y")));
        assert_eq!(f(Some(""), None), None);
        assert_eq!(f(None, Some("")), None);
        // The plain form keeps "none" for none.
        assert_eq!(super::client_credential(None, None), None);
    }

    /// Review finding 5: only ASCII space, tab, LF, FF and CR are dropped
    /// around an entry, as in the web page (`credential.test.ts` tests the
    /// same entries); a Unicode space is part of the password.
    #[test]
    fn only_ascii_spaces_are_dropped_around_an_entry() {
        let k = PASSWORD_VECTORS[0].1;
        assert_eq!(super::credential(" \t\n\x0c\rkiseki \t\n\x0c\r"), k);
        for kept in [
            "\u{feff}kiseki",
            "kiseki\u{85}",
            "\u{a0}kiseki",
            "\x0bkiseki",
        ] {
            assert_eq!(
                super::credential(kept),
                super::password_credential(kept),
                "{kept:?}"
            );
            assert_eq!(super::trim_entry(kept), kept, "{kept:?}");
        }
        let web = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/src/lib/credential.ts"
        ))
        .expect("the web page's credential module");
        assert!(
            web.contains(r"const ENTRY_SPACE = ' \t\n\f\r';"),
            "the page drops another set of characters"
        );
    }

    #[test]
    fn the_flag_wins_over_the_environment() {
        let c = super::client_credential;
        assert_eq!(
            c(Some("kiseki"), Some("other")),
            Some(PASSWORD_VECTORS[0].1.into())
        );
        assert_eq!(c(None, Some("kiseki")), Some(PASSWORD_VECTORS[0].1.into()));
        assert_eq!(c(None, None), None);
        // Empty values are none; an empty flag still wins.
        assert_eq!(c(None, Some("")), None);
        assert_eq!(c(None, Some("  ")), None);
        assert_eq!(c(Some(""), Some("kiseki")), None);
    }

    #[test]
    fn a_bare_ip_gets_the_default_port() {
        let l = |t: &str| super::listen_addr(t, 8780);
        assert_eq!(l("0.0.0.0"), "0.0.0.0:8780");
        assert_eq!(l("192.168.1.5"), "192.168.1.5:8780");
        assert_eq!(l("::"), "[::]:8780");
        assert_eq!(l("[::]"), "[::]:8780");
        assert_eq!(l("::1"), "[::1]:8780");
        // Already with a port, or a name: unchanged.
        assert_eq!(l("0.0.0.0:9000"), "0.0.0.0:9000");
        assert_eq!(l("[::]:9000"), "[::]:9000");
        assert_eq!(l("printer.local:80"), "printer.local:80");
        assert_eq!(l("localhost"), "localhost");
        assert_eq!(super::listen_addr("10.0.0.2", 7125), "10.0.0.2:7125");
    }

    #[test]
    fn exclude_object_job_parameter_forms() {
        let p = |v: serde_json::Value| serde_json::from_value::<ExcludeObjectParams>(v);
        // Absent and null both mean "the running job".
        assert_eq!(p(serde_json::json!({"name": "a"})).unwrap().job, None);
        assert_eq!(
            p(serde_json::json!({"name": "a", "job": null}))
                .unwrap()
                .job,
            None
        );
        // An empty string is a value (the daemon refuses it as a mismatch).
        assert_eq!(
            p(serde_json::json!({"name": "a", "job": ""})).unwrap().job,
            Some(String::new())
        );
        // Not a string: a parameter error.
        assert!(p(serde_json::json!({"name": "a", "job": 7})).is_err());
        assert!(p(serde_json::json!({"name": "a", "job": true})).is_err());
    }

    use super::*;

    #[test]
    fn requests_parse_with_typed_errors() {
        let (id, c) =
            parse_request(r#"{"id":7,"method":"gcode.run","params":{"line":"G28 X"}}"#).unwrap();
        assert_eq!((id, c.method(), c.class()), (7, "gcode.run", Class::Queued));
        // No params, null params, unknown fields.
        for t in [
            r#"{"id":1,"method":"state.get"}"#,
            r#"{"id":1,"method":"state.get","params":null}"#,
            r#"{"id":1,"method":"state.get","params":{"x":1},"extra":true}"#,
        ] {
            assert_eq!(parse_request(t).unwrap().1, Call::StateGet, "{t}");
        }
        assert_eq!(
            parse_request(r#"{"id":1,"method":"machine.home"}"#)
                .unwrap()
                .1,
            Call::MachineHome(HomeParams::default())
        );
        let e = parse_request("{nope").unwrap_err();
        assert_eq!((e.0, e.1.code), (None, ErrorCode::BadRequest));
        let e = parse_request(r#"{"id":3,"method":"warp.drive"}"#).unwrap_err();
        assert_eq!((e.0, e.1.code), (Some(3), ErrorCode::UnknownMethod));
        let e = parse_request(r#"{"id":4,"method":"gcode.run","params":{"line":5}}"#).unwrap_err();
        assert_eq!((e.0, e.1.code), (Some(4), ErrorCode::BadRequest));
        let e = parse_request(r#"{"id":5}"#).unwrap_err();
        assert_eq!((e.0, e.1.code), (Some(5), ErrorCode::BadRequest));
        let e = parse_request(r#"{"method":"estop"}"#).unwrap_err();
        assert_eq!((e.0, e.1.code), (None, ErrorCode::BadRequest));
        let e = parse_request("[1,2]").unwrap_err();
        assert_eq!(e.1.code, ErrorCode::BadRequest);
    }

    #[test]
    fn every_method_is_listed_once_and_round_trips() {
        let calls = [
            Call::StateGet,
            Call::Subscribe(TopicsParams {
                topics: TOPICS.to_vec(),
            }),
            Call::Unsubscribe(TopicsParams {
                topics: vec![Topic::Job],
            }),
            Call::FilesList,
            Call::GcodeRun(GcodeRunParams {
                line: "M114".into(),
            }),
            Call::MachineHome(HomeParams {
                axes: vec!["x".into()],
            }),
            Call::MachineEnable,
            Call::MachineDisable,
            Call::MachineRecover,
            Call::SessionReconnect,
            // Both fields, so the web shape check sees `run` (the daemon
            // refuses the pair).
            Call::JobStart(JobStartParams {
                file: "a.gcode".into(),
                run: Some("PA_TOWER".into()),
            }),
            Call::JobPause,
            Call::JobResume,
            Call::JobCancel,
            Call::JobObjects,
            Call::JobExcludeObject(ExcludeObjectParams {
                name: "a".into(),
                job: None,
            }),
            Call::Estop,
            Call::ConfigReload,
            Call::MachineAbort,
            Call::MachineSkipDwell,
            Call::QueueClear,
            Call::LogGet(LogGetParams {
                after: Some(3),
                limit: Some(10),
            }),
            Call::FilesDelete(FilesDeleteParams {
                name: "a.gcode".into(),
            }),
            Call::EddyStatus,
            Call::EddyStart,
            Call::EddyAccept(EddyAcceptParams {
                session: (1 << 53) - 1,
            }),
            Call::EddyAbort,
            Call::EddySensitivity,
            Call::EddySensitivityApply,
            Call::EddyOffsetApply,
            Call::MachineForceMove(ForceMoveParams {
                x: Some(-10.0),
                y: None,
                z: Some(-0.05),
                speed: Some(2.5),
                ..Default::default()
            }),
            Call::GcodeBatch(GcodeBatchParams {
                lines: vec!["G28".into(), "M114".into()],
                stats: true,
            }),
            Call::MachineEndstops,
            Call::HeaterCalibrate(HeaterCalibrateParams {
                heater: "hotend".into(),
                target: 200.0,
                fan: Some("part".into()),
                method: HeaterCalibrateMethod::Model,
            }),
            Call::HeaterLast,
            Call::HeaterApply(HeaterApplyParams {
                heater: "hotend".into(),
                gains: HeaterGains::Aggressive,
            }),
            Call::ProbeAt(ProbeAtParams {
                x: 10.0,
                y: 20.5,
                method: Some("tap".into()),
            }),
            Call::MeshGet,
            Call::MacrosList,
            Call::GcodeOffsetSet(GcodeOffsetParams {
                x: None,
                y: None,
                z: Some(0.1),
            }),
            Call::GcodeOffsetAdjust(GcodeOffsetParams {
                x: Some(0.2),
                y: None,
                z: Some(-0.02),
            }),
            Call::FactorsSet(FactorsParams {
                speed: Some(90.0),
                flow: None,
            }),
            Call::ObjectsList,
            Call::ObjectsSchema(objects::ObjectsSchemaParams {
                kinds: Some(vec![objects::Kind::Heater]),
            }),
            Call::ObjectsGet(objects::ObjectsGetParams {
                select: [("heaters.bed".to_string(), Some(vec!["temp".to_string()]))].into(),
            }),
            Call::ObjectsSubscribe(objects::ObjectsSubscribeParams {
                select: [("*".to_string(), None)].into(),
                min_interval_s: Some(1.0),
            }),
            Call::ObjectsUnsubscribe,
            Call::ResonanceCheck(ResonanceParams {
                axis: "x".into(),
                ..ResonanceParams::default()
            }),
            Call::ResonanceMeasure(ResonanceParams {
                axis: "y".into(),
                accel: Some("toolhead".into()),
                f_min: Some(20.0),
                f_max: Some(70.0),
                max_accel: Some(4000.0),
                accel_per_hz: Some(150.0),
                glide_distance: Some(60.0),
                glide_accel: Some(800.0),
            }),
            Call::ResonanceLast,
            Call::ResonanceData(ResonanceDataParams {
                axis: "x".into(),
                from: 4096,
                count: 4096,
            }),
            Call::ResonanceApply(ResonanceApplyParams {
                axis: "x".into(),
                shaper: Some("mzv".into()),
            }),
            Call::MachineJog(JogParams {
                x: Some(10.0),
                y: None,
                z: Some(-0.1),
                e: Some(5.0),
                speed: Some(20.0),
            }),
            Call::HeaterSetTarget(HeaterSetTargetParams {
                heater: "hotend".into(),
                target: 210.0,
            }),
            Call::HeaterOffAll,
            Call::FanSet(FanSetParams {
                fan: "part".into(),
                duty: 0.5,
            }),
            Call::AccelRecord(AccelRecordParams {
                accel: "toolhead".into(),
                rate: 1600,
                range: 16,
                seconds: 120.0,
            }),
            Call::AccelData(AccelDataParams {
                id: 1,
                part: "samples".into(),
                from: 4096,
                count: 4096,
            }),
            Call::SessionOpen,
            Call::SessionCall(ext::SessionCallParams {
                session: 1,
                gcode: Some("G28".into()),
                ..Default::default()
            }),
            Call::SessionClose(ext::SessionCloseParams { session: 1 }),
            Call::MotionPosition,
            Call::ExtRestart(ext::ExtRestartParams {
                plugin: "tune".into(),
            }),
            Call::DriverRegRead(driver::DriverRegReadParams {
                motor: "stepper-x".into(),
                reg: 0x6A,
            }),
            Call::DriverRegWrite(driver::DriverRegWriteParams {
                motor: "stepper-x".into(),
                reg: 0x69,
                value: 0x00F7_0000,
            }),
            Call::StageConfigure(ext::StageConfigureParams::default()),
            Call::StageClear(ext::StageClearParams {
                stage: "s".into(),
                motor: "x".into(),
                plugin: None,
            }),
            Call::StageSet(ext::StageSetParams {
                stage: "s".into(),
                motor: None,
                controls: BTreeMap::new(),
            }),
            Call::MotionMoves(ext::MotionMovesParams { moves: vec![7] }),
            Call::MotionHistory(ext::MotionHistoryParams { times: vec![12.5] }),
            Call::StreamOpen(ext::StreamOpenParams::default()),
            Call::StreamClose(ext::StreamCloseParams { stream: 1 }),
            Call::ExtDataDir,
            Call::ExtStateSet(ext::ExtStateSetParams::default()),
        ];
        assert_eq!(calls.len(), METHODS.len());
        for (c, (name, class)) in calls.iter().zip(METHODS) {
            assert_eq!((c.method(), c.class()), (name, class));
            let line = serde_json::to_string(&c.request(9)).unwrap();
            assert_eq!(parse_request(&line).unwrap(), (9, c.clone()), "{line}");
        }
    }

    #[test]
    fn server_messages_round_trip() {
        let r = ServerMessage::Response(Response {
            id: Some(7),
            result: None,
            error: Some(ApiError::state(Summary::Printing, "printing")),
            seq: None,
        });
        let line = r.to_line();
        assert_eq!(
            line,
            r#"{"id":7,"error":{"code":"state","message":"printing","summary":"printing"}}"#
        );
        assert_eq!(serde_json::from_str::<ServerMessage>(&line).unwrap(), r);
        let n = ServerMessage::Notification(Notification::Event(Event {
            seq: 1,
            t_s: 0.5,
            level: Level::Warn,
            message: "x".into(),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        }));
        let line = n.to_line();
        assert!(line.starts_with(r#"{"topic":"event","data":{"#), "{line}");
        assert_eq!(serde_json::from_str::<ServerMessage>(&line).unwrap(), n);
    }
}
