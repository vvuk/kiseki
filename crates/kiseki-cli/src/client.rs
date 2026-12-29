// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks [--socket SOCK] COMMAND`: the client of a running
//! `ks-printer` over its Unix socket (one JSON message per line, types in `kiseki-api`).
//!
//! ```text
//! ks [--socket SOCK] COMMAND
//!   status                       state summary, machine, heaters, sensors, fans, LEDs, job
//!   temps                        heaters and temperature sensors
//!   endstops                     every endstop's level, read now
//!   mesh [show]                  the bed mesh held (mesh calibrate | clear: the G-code)
//!   log [--after SEQ] [--limit N]  the kept event log, oldest first
//!   gcode LINE...                one console line (answered when its motion ended)
//!   batch FILE|- [--stats]       a file of console lines as one batch (gcode.batch),
//!                                continuous lookahead, stops at the first error
//!   home [x] [y] [z]             home (all axes without arguments)
//!   force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]
//!                                relative move, homed or not, no limit check;
//!                                every moved axis becomes unhomed
//!   enable | disable | recover | reconnect
//!   estop                        emergency stop (never waits for the queue)
//!   abort                        end the running console or typed command
//!   skip-dwell                   end the dwell (G4) being waited out now
//!   clear-queue                  drop the queued commands not yet started
//!   reload                       load the config file again (exit 1: it does not load)
//!   files | upload LOCAL [NAME] [--http ADDR:PORT] | delete NAME
//!   print NAME [--no-wait] | print --run MACRO [KEY=VALUE]... | pause | resume | cancel
//!   objects | exclude NAME       the running job's labelled objects; cancel one
//!                                (an exact name or a unique prefix of it)
//!   heater calibrate H T [FAN|--pid]  measure a heater's model or PID gains, save
//!                                them and use them (progress shown live)
//!   heater apply H [--aggressive]  save and use the last PID calibration's gains
//!   resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel MM/S2] [--accel-per-hz N]
//!           [--glide-distance MM] [--glide-accel MM/S2] [--accel NAME]
//!                                pre-flight (moves nothing) or measure one axis's
//!                                resonances with the accelerometer (progress shown live)
//!   resonance last [X|Y] | resonance apply X|Y [zv|mzv|zvd]
//!                                the last results; use a shaper of one and save it
//!   accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]
//!                                record an accelerometer at rest (moves nothing):
//!                                summary, timing fit, clock models; FILE gets
//!                                every sample and read as CSV
//!   heater set NAME TARGET | heater off NAME   target now, °C (off: 0)
//!   fan set NAME DUTY            fan duty now, 0..1 or N%
//!   speed [PCT] | flow [PCT]     the speed / flow factor: show, or set (1..=1000)
//!   probe-at X Y                 measure the bed at one point (Z probe)
//!   offset [z+MM|z-MM ...|z=MM ...]  live G-code offset: adjust or set
//!                                (several axes, all one form); none: show
//!   eddy status|start|accept|abort|sensitivity|apply-sensitivity|apply-offset
//!   console                      interactive session (`console.rs`)
//! ```
//!
//! `SOCK` defaults to `$XDG_RUNTIME_DIR/kiseki.sock`. Exit codes: 0 ok, 1
//! the daemon answered with an error (refused, failed line, fault, a job
//! `failed`), 2 the followed job was cancelled, 3 no daemon (cannot
//! connect, or the connection was lost), 64 usage.

use crate::cli::{
    AccelCmd, Axis, Cli, Cmd, EddyCmd, FanCmd, HeaterCmd, MeshAction, ModelCmd, ResonanceCmd,
};
use kiseki_api::objects::{
    FactorsObj, GcodeOffsetObj, Mirror, ObjectsGetParams, ObjectsGetResult, ObjectsListResult,
    ObjectsSubscribeParams, Selection,
};
use kiseki_api::{
    AbortEffect, AbortResult, Ack, ApiError, BatchResult, Call, EddyAbortResult, EddyAcceptParams,
    EddyAcceptResult, EddyStartResult, EddyStatusResult, EndstopsResult, EstopResult,
    ExcludeObjectParams, FactorsParams, FactorsState, FanSetParams, FilesDeleteParams,
    FilesDeleteResult, FilesResult, ForceMoveParams, GcodeBatchParams, GcodeOffsetParams,
    GcodeOffsetState, GcodeRunParams, HeaterCalibrateMethod, HeaterCalibrateParams,
    HeaterCalibrateResult, HeaterHold, HeaterSetTargetParams, Hello, HomeParams, JobObjectsResult,
    JobStartParams, JobStartResult, JobStatus, LogGetParams, LogResult, MeshGetResult,
    Notification, OutputResult, ProbeAtParams, ProbeAtResult, QueueClearResult, ReloadOutcome,
    ReloadResult, Response, ServerMessage, SkipDwellResult, StateDoc, Topic, TopicsParams,
    UploadResult, text,
};
use kiseki_time::Clock;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// Exit code: done.
pub const EXIT_OK: u8 = 0;
/// Exit code: the daemon answered with an error, or a followed job failed.
pub const EXIT_FAILED: u8 = 1;
/// Exit code: the followed job was cancelled.
pub const EXIT_CANCELLED: u8 = 2;
/// Exit code: no daemon to talk to (or the connection was lost).
pub const EXIT_NO_DAEMON: u8 = 3;
/// Exit code: usage.
pub const EXIT_USAGE: u8 = 64;
/// A signal ended a terminal console or the TUI (PROPOSED, ksk-opou: the
/// one-shot binaries' code for a first signal).
pub const EXIT_SIGNALLED: u8 = 130;

/// A failure with the exit code it ends the client with.
#[derive(Debug, Clone, PartialEq)]
pub struct Fail {
    /// Exit code.
    pub code: u8,
    /// What to print.
    pub msg: String,
}

impl Fail {
    /// Exit 64.
    pub fn usage(m: impl Into<String>) -> Fail {
        Fail {
            code: EXIT_USAGE,
            msg: m.into(),
        }
    }
    /// Exit 3.
    pub fn no_daemon(m: impl Into<String>) -> Fail {
        Fail {
            code: EXIT_NO_DAEMON,
            msg: m.into(),
        }
    }
    /// Exit 130.
    pub fn signalled(m: impl Into<String>) -> Fail {
        Fail {
            code: EXIT_SIGNALLED,
            msg: m.into(),
        }
    }
    /// Exit 1.
    pub fn failed(m: impl Into<String>) -> Fail {
        Fail {
            code: EXIT_FAILED,
            msg: m.into(),
        }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Fail {}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Fail {
        Fail::failed(e.to_string())
    }
}
impl From<serde_json::Error> for Fail {
    fn from(e: serde_json::Error) -> Fail {
        Fail::failed(format!("bad message from the daemon: {e}"))
    }
}
impl From<ApiError> for Fail {
    fn from(e: ApiError) -> Fail {
        Fail::failed(e.to_string())
    }
}
impl From<String> for Fail {
    fn from(m: String) -> Fail {
        Fail::failed(m)
    }
}
impl From<&str> for Fail {
    fn from(m: &str) -> Fail {
        Fail::failed(m)
    }
}

/// Result of the client.
pub type Res<T = ()> = Result<T, Fail>;

/// How often a waiting client looks at its inputs (console) between
/// messages.
pub const TICK: Duration = Duration::from_millis(50);

/// A way to the daemon: the Unix socket, or (tests) an in-process client.
pub trait Transport {
    /// Send a request; its id.
    fn send(&mut self, call: &Call) -> Res<u64>;
    /// The next message, waiting at most `wait` (`None`: nothing yet).
    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>>;
    /// The clock waits are measured on.
    fn clock(&self) -> Clock;
}

/// The daemon's Unix socket.
pub struct SocketTransport {
    r: BufReader<UnixStream>,
    w: UnixStream,
    next: u64,
    buf: Vec<u8>,
    /// Reads and writes never wait ([`SocketTransport::set_nonblocking`]).
    nonblocking: bool,
}

impl SocketTransport {
    /// Connect.
    pub fn connect(path: &Path) -> Res<SocketTransport> {
        let s = UnixStream::connect(path).map_err(|e| {
            Fail::no_daemon(format!(
                "{}: {e} (is ks-printer running? its socket: --socket PATH)",
                path.display()
            ))
        })?;
        Ok(SocketTransport {
            w: s.try_clone()?,
            r: BufReader::new(s),
            next: 1,
            buf: Vec::new(),
            nonblocking: false,
        })
    }

    /// Never wait: a poll returns at once whatever its `wait`, and a write
    /// the socket has no room for fails at once (a daemon that does not
    /// read: stopped, wedged) instead of blocking the caller for good.
    /// Such a write leaves none of a request behind (it is not sent): on
    /// Linux a short line goes whole or fails with `EAGAIN`; elsewhere
    /// (BSD, macOS) a write may be partial when room is short, which the
    /// stop line's cap of four requests keeps far away.
    pub fn set_nonblocking(&mut self) -> Res {
        // `r` and `w` share one open socket: the flag is for both.
        self.w.set_nonblocking(true)?;
        self.nonblocking = true;
        Ok(())
    }
}

fn lost(e: impl std::fmt::Display) -> Fail {
    Fail::no_daemon(format!("the connection to the daemon was lost: {e}"))
}

impl Transport for SocketTransport {
    fn send(&mut self, call: &Call) -> Res<u64> {
        let id = self.next;
        self.next += 1;
        let mut line = serde_json::to_string(&call.request(id))?;
        line.push('\n');
        self.w.write_all(line.as_bytes()).map_err(|e| {
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) {
                Fail::no_daemon("the daemon is not reading its connection (no room to write)")
            } else {
                lost(e)
            }
        })?;
        Ok(id)
    }

    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>> {
        if !self.nonblocking {
            self.r
                .get_ref()
                .set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        }
        match self.r.read_until(b'\n', &mut self.buf) {
            Ok(0) => Err(lost("the daemon closed it")),
            Ok(_) if self.buf.ends_with(b"\n") => {
                let m = serde_json::from_slice(&self.buf);
                self.buf.clear();
                Ok(Some(m?))
            }
            Ok(_) => Ok(None),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(lost(e)),
        }
    }

    fn clock(&self) -> Clock {
        Clock::real()
    }
}

/// Looks at the console's inputs while a request waits, and takes the
/// messages that belong to the console (events, answers to requests it
/// sent itself).
pub trait Watcher {
    /// Called every [`TICK`] while waiting; may send requests.
    fn tick(&mut self, t: &mut dyn Transport) -> Res;
    /// A message arrived; `true`: taken.
    fn message(&mut self, m: &ServerMessage) -> bool;
}

/// A connection to the daemon.
pub struct Conn {
    t: Box<dyn Transport>,
    /// The hello.
    pub hello: Hello,
    /// The console's watcher.
    pub watcher: Option<Box<dyn Watcher>>,
    /// Events are subscribed and shown by the watcher (console): commands
    /// do not subscribe to them themselves.
    pub events_shown: bool,
}

impl Conn {
    /// Over `t`: wait for the hello (up to 10 s).
    pub fn new(mut t: Box<dyn Transport>) -> Res<Conn> {
        let clock = t.clock();
        let end = clock.now() + Duration::from_secs(10);
        let hello = loop {
            match t.poll(Duration::from_millis(100))? {
                Some(ServerMessage::Hello(h)) => break h,
                Some(other) => {
                    return Err(Fail::no_daemon(format!(
                        "expected a hello, got {}",
                        other.to_line()
                    )));
                }
                None if clock.now() >= end => {
                    return Err(Fail::no_daemon("no hello from the daemon within 10 s"));
                }
                None => {}
            }
        };
        if hello.api != kiseki_api::API_VERSION {
            return Err(Fail::no_daemon(format!(
                "the daemon speaks API version {}, this client {}",
                hello.api,
                kiseki_api::API_VERSION
            )));
        }
        Ok(Conn {
            t,
            hello,
            watcher: None,
            events_shown: false,
        })
    }

    /// Connect to the socket at `path`.
    pub fn open(path: &Path) -> Res<Conn> {
        Conn::new(Box::new(SocketTransport::connect(path)?))
    }

    /// The transport's clock.
    pub fn clock(&self) -> Clock {
        self.t.clock()
    }

    /// Send a request without waiting for its answer: its id. The answer
    /// comes back through [`Conn::pump`] (to the watcher, or returned).
    pub fn send(&mut self, call: &Call) -> Res<u64> {
        self.t.send(call)
    }

    /// The watcher's turn alone (inputs looked at, immediate words sent):
    /// for a command that waits on something other than this connection
    /// (an upload's HTTP request).
    pub fn watch(&mut self) -> Res {
        if let Some(w) = &mut self.watcher {
            w.tick(&mut *self.t)?;
        }
        Ok(())
    }

    /// One wait of at most [`TICK`]: the watcher's turn, then one message
    /// routed (to the watcher, or notifications to `on_note`); a response
    /// not taken by the watcher is returned.
    pub fn pump(&mut self, on_note: &mut dyn FnMut(Notification)) -> Res<Option<Response>> {
        if let Some(w) = &mut self.watcher {
            w.tick(&mut *self.t)?;
        }
        let Some(m) = self.t.poll(TICK)? else {
            return Ok(None);
        };
        if let Some(w) = &mut self.watcher
            && w.message(&m)
        {
            return Ok(None);
        }
        match m {
            ServerMessage::Response(r) => Ok(Some(r)),
            ServerMessage::Notification(n) => {
                on_note(n);
                Ok(None)
            }
            ServerMessage::Hello(_) => Ok(None),
        }
    }

    /// Send a request and wait for its answer (as raw JSON).
    pub fn call_value(
        &mut self,
        call: &Call,
        on_note: &mut dyn FnMut(Notification),
    ) -> Result<Value, CallError> {
        let id = self.t.send(call).map_err(CallError::Fail)?;
        loop {
            if let Some(r) = self.pump(on_note).map_err(CallError::Fail)?
                && r.id == Some(id)
            {
                return r.into_result().map_err(CallError::Api);
            }
        }
    }

    /// Send a request and wait for its answer; notifications that arrive
    /// meanwhile go to `on_note`.
    pub fn call<T: serde::de::DeserializeOwned>(
        &mut self,
        call: &Call,
        mut on_note: impl FnMut(Notification),
    ) -> Res<T> {
        let v = self.call_value(call, &mut on_note)?;
        Ok(serde_json::from_value(v)?)
    }

    /// The next notification.
    pub fn next_note(&mut self) -> Res<Notification> {
        loop {
            let mut got = None;
            self.pump(&mut |n| got = Some(n))?;
            if let Some(n) = got {
                return Ok(n);
            }
        }
    }

    /// Wait `d` on the transport's clock (the watcher keeps running);
    /// ends early when `stop` says so.
    pub fn sleep(&mut self, d: Duration, stop: &dyn Fn() -> bool) -> Res {
        let clock = self.t.clock();
        let end = clock.now() + d;
        while clock.now() < end && !stop() {
            self.pump(&mut |_| {})?;
        }
        Ok(())
    }
}

/// A request that did not succeed: the daemon's error, or the client's.
#[derive(Debug)]
pub enum CallError {
    /// Answered with an error.
    Api(ApiError),
    /// No answer (connection, decoding).
    Fail(Fail),
}

impl From<CallError> for Fail {
    fn from(e: CallError) -> Fail {
        match e {
            CallError::Api(e) => e.into(),
            CallError::Fail(f) => f,
        }
    }
}

/// The client commands (lower-case words) and, in the console, the
/// words that are not G-code.
pub const COMMANDS: [&str; 43] = [
    "status",
    "temps",
    "endstops",
    "mesh",
    "log",
    "gcode",
    "batch",
    "home",
    "force-move",
    "enable",
    "disable",
    "recover",
    "reconnect",
    "estop",
    "abort",
    "skip-dwell",
    "clear-queue",
    "reload",
    "files",
    "upload",
    "delete",
    "print",
    "pause",
    "resume",
    "cancel",
    "objects",
    "exclude",
    "model",
    "heater",
    "fan",
    "speed",
    "flow",
    "resonance",
    "accel",
    "probe-at",
    "offset",
    "eddy",
    "console",
    "tui",
    "monitor",
    "help",
    "sleep",
    "quit",
];

/// The commands that are answered at once even while a queued command
/// runs (immediate class): the console sends them at once when typed
/// while a line waits.
pub const IMMEDIATE: [&str; 7] = [
    "estop",
    "abort",
    "skip-dwell",
    "clear-queue",
    "pause",
    "resume",
    "cancel",
];

/// Whether a typed line is an immediate word (sent at once while a line
/// runs): one of [`IMMEDIATE`], an action word: `heater set|off`,
/// `fan set`, `speed`, `flow` (the last two also show), or the G-code
/// emergency stop `M112`.
pub fn is_immediate(line: &str) -> bool {
    if is_m112(line) {
        return true;
    }
    let mut w = line.split_whitespace();
    match (w.next(), w.next()) {
        (Some(a), _) if IMMEDIATE.contains(&a) => true,
        (Some("heater"), Some("set" | "off")) | (Some("fan"), Some("set")) => true,
        (Some("speed" | "flow"), _) => true,
        _ => false,
    }
}

/// `M112`, as G-code or behind the word `gcode`.
fn is_m112(line: &str) -> bool {
    let line = line.trim_start();
    kiseki_api::is_m112(line.strip_prefix("gcode ").unwrap_or(line))
}

/// An immediate line as its label (for the answer) and request; `None`:
/// not an immediate line. A line that is one but does not parse is an
/// `Err` (the usage, said at once).
pub fn immediate_line(line: &str) -> Option<Result<(String, Call), String>> {
    if !is_immediate(line) {
        return None;
    }
    if is_m112(line) {
        return Some(Ok(("estop".into(), Call::Estop)));
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let w = words[0];
    if let Some(call) = immediate_call(w) {
        return Some(Ok((w.to_string(), call)));
    }
    Some(match w {
        "heater" => parse_heater(&words[1..]).map(|c| ("heater".to_string(), c)),
        "fan" => parse_fan(&words[1..]).map(|c| ("fan".to_string(), c)),
        _ => parse_factor(w, words.get(1..).unwrap_or(&[])).map(|c| (w.to_string(), c)),
    })
}

/// The request of an immediate word.
pub fn immediate_call(word: &str) -> Option<Call> {
    Some(match word {
        "estop" => Call::Estop,
        "abort" => Call::MachineAbort,
        "skip-dwell" => Call::MachineSkipDwell,
        "clear-queue" => Call::QueueClear,
        "pause" => Call::JobPause,
        "resume" => Call::JobResume,
        "cancel" => Call::JobCancel,
        _ => return None,
    })
}

/// The `job.exclude_object` call for a name resolved against `r`: it
/// carries the job `r` was read from, so a job that ended and was replaced
/// in between refuses it.
pub fn exclude_call(r: &JobObjectsResult, name: &str) -> Call {
    Call::JobExcludeObject(ExcludeObjectParams {
        name: name.to_string(),
        job: r.job.clone(),
    })
}

/// The object `prefix` names, in this order: an exact name; the one name
/// that equals it apart from case; the one name it is a case-insensitive
/// prefix of. Unknown and ambiguous prefixes are refused with the
/// candidates listed (at most 20); two names that differ only by case are
/// ambiguous unless the case matches one exactly.
pub fn resolve_object<'a>(names: &[&'a str], prefix: &str) -> Result<&'a str, String> {
    if let Some(n) = names.iter().find(|n| **n == prefix) {
        return Ok(n);
    }
    let low = prefix.to_lowercase();
    let same: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.to_lowercase() == low)
        .collect();
    if let [one] = same.as_slice() {
        return Ok(one);
    }
    let hits: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.to_lowercase().starts_with(&low))
        .collect();
    let list = |v: &[&str]| {
        let more = v.len().saturating_sub(20);
        let mut s = v.iter().take(20).copied().collect::<Vec<_>>().join(", ");
        if more > 0 {
            s += &format!(" and {more} more");
        }
        s
    };
    match hits.as_slice() {
        [one] => Ok(one),
        [] if names.is_empty() => Err(format!(
            "no object `{prefix}`: the job's file labels no objects"
        )),
        [] => Err(format!("no object `{prefix}` (objects: {})", list(names))),
        _ => Err(format!(
            "`{prefix}` is ambiguous (matches: {})",
            list(&hits)
        )),
    }
}

/// The text of an immediate word's answer.
pub fn immediate_text(word: &str, v: Value) -> Res<Vec<String>> {
    Ok(match word {
        "estop" => {
            let r: EstopResult = serde_json::from_value(v)?;
            let mut o = vec![
                match (r.halted, r.pending) {
                    (true, _) => "halted: heaters off, every device halted, motors kept enabled; `recover` when the cause is fixed",
                    (false, true) => "bring-up is running: the machine is halted as soon as it exists",
                    (false, false) => "nothing to halt (no machine)",
                }
                .to_string(),
            ];
            if r.dropped > 0 {
                o.push(format!("{} queued command(s) cancelled", r.dropped));
            }
            o
        }
        "abort" => {
            let r: AbortResult = serde_json::from_value(v)?;
            vec![match (r.effect, r.running) {
                (AbortEffect::Signalled, Some(m)) => format!(
                    "abort requested for {m} (it ends at its next check; estop is the reliable stop)"
                ),
                (AbortEffect::NotAbortable, Some(m)) => format!(
                    "{m} is running and cannot be aborted; nothing was done (estop stops everything)"
                ),
                _ => "nothing was running".into(),
            }]
        }
        "skip-dwell" => {
            let r: SkipDwellResult = serde_json::from_value(v)?;
            vec![
                if r.skipped {
                    "dwell ended; the next line runs"
                } else {
                    "no dwell was being waited out; nothing done"
                }
                .into(),
            ]
        }
        "clear-queue" => {
            let r: QueueClearResult = serde_json::from_value(v)?;
            vec![format!("{} queued command(s) cancelled", r.dropped)]
        }
        "heater" | "fan" => {
            let r: OutputResult = serde_json::from_value(v)?;
            let mut o = r.output;
            o.push(format!("machine {}", r.machine));
            o
        }
        "speed" | "flow" => vec![factor_text(word, &v)?],
        other => vec![format!("{other} requested")],
    })
}

/// `inner` with every line's control characters escaped
/// ([`text::escape_controls`]): the one-shot commands print daemon text (a
/// G-code line, a job's output) and none of it may reach a terminal raw
/// (audit finding 18). Lines go out as they end; the rest at a flush or
/// the drop.
pub struct Escaped<'a> {
    inner: &'a mut dyn Write,
    part: Vec<u8>,
}

impl<'a> Escaped<'a> {
    /// Escape what is written to `inner`.
    pub fn new(inner: &'a mut dyn Write) -> Self {
        Escaped {
            inner,
            part: Vec::new(),
        }
    }

    fn emit(&mut self, newline: bool) -> std::io::Result<()> {
        let l = text::escape_controls(&String::from_utf8_lossy(&self.part));
        self.part.clear();
        self.inner.write_all(l.as_bytes())?;
        if newline {
            self.inner.write_all(b"\n")?;
        }
        Ok(())
    }
}

impl Write for Escaped<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        for &c in b {
            if c == b'\n' {
                self.emit(true)?;
            } else {
                self.part.push(c);
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.part.is_empty() {
            self.emit(false)?;
        }
        self.inner.flush()
    }
}

impl Drop for Escaped<'_> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// The whole client from the arguments: the exit code. What it prints
/// goes through [`Escaped`].
pub fn main(args: &[String], out: &mut dyn Write) -> Res<u8> {
    use clap::Parser as _;
    use clap::error::ErrorKind as K;
    if args.iter().any(|a| a == "--daemon") {
        return Err(Fail::usage(
            "ks is the daemon client; drop --daemon (the socket is --socket SOCK)",
        ));
    }
    let mut out = Escaped::new(out);
    let out: &mut dyn Write = &mut out;
    let cli =
        match Cli::try_parse_from(std::iter::once("ks").chain(args.iter().map(String::as_str))) {
            Ok(c) => c,
            Err(e) if matches!(e.kind(), K::DisplayHelp | K::DisplayVersion) => {
                write!(out, "{}", e.render())?;
                return Ok(EXIT_OK);
            }
            Err(e) if e.kind() == K::DisplayHelpOnMissingArgumentOrSubcommand => {
                let _ = e.print();
                return Ok(EXIT_USAGE);
            }
            Err(e) => return Err(clap_fail(&e)),
        };
    let sock = || match &cli.socket {
        Some(s) => Ok(s.clone()),
        None => kiseki_api::default_socket().ok_or_else(|| {
            Fail::usage(format!("{}: --socket SOCK", kiseki_api::NO_DEFAULT_SOCKET))
        }),
    };
    match &cli.cmd {
        // Over the TCP port, not the socket.
        Cmd::Upload { .. } | Cmd::Monitor(_) => {}
        _ => {
            sock()?;
        }
    }
    match &cli.cmd {
        Cmd::Upload {
            local,
            name,
            http,
            token,
        } => upload(
            local,
            name.as_deref(),
            http,
            token.as_deref(),
            out,
            &mut || Ok(()),
        )
        .map(|_| EXIT_OK),
        Cmd::Console => crate::console::main(&sock()?),
        Cmd::Tui(a) => crate::tui::main(cli.socket.as_deref(), a),
        Cmd::Monitor(m) => crate::monitor_cmd::main(cli.socket.as_deref(), m),
        cmd => {
            let mut c = Conn::open(&sock()?)?;
            run(&mut c, cmd, out, false)
        }
    }
}

/// A clap error as a usage failure (its text without the `error: `
/// prefix, which the caller adds).
pub fn clap_fail(e: &clap::Error) -> Fail {
    let t = e.render().to_string();
    let t = t.trim_end();
    Fail::usage(t.strip_prefix("error: ").unwrap_or(t))
}

/// The console's list of commands (`help`).
pub fn console_help() -> String {
    use clap::CommandFactory as _;
    // `console`, `tui` and `monitor` answer "already in the console" there,
    // and clap's own `help` entry is the console's `help`.
    let mut c = crate::cli::Line::command();
    c.build();
    for w in ["console", "tui", "monitor", "help"] {
        c = c.mut_subcommand(w, |s| s.hide(true));
    }
    c.render_help().to_string()
}

/// The highest event `seq` kept now (events up to it are not shown
/// live).
pub fn last_event_seq(c: &mut Conn) -> Res<u64> {
    Ok(last_event(c)?.0)
}

/// The highest event `seq` kept now and that event's daemon time.
pub fn last_event(c: &mut Conn) -> Res<(u64, Option<f64>)> {
    let mut after = None;
    let mut last = 0;
    let mut t = None;
    loop {
        let r: LogResult = c.call(
            &Call::LogGet(LogGetParams {
                after,
                limit: Some(kiseki_api::LOG_PAGE_MAX),
            }),
            |_| {},
        )?;
        if let Some(e) = r.events.last() {
            last = e.seq;
            after = Some(e.seq);
            t = Some(e.t_s);
        }
        if !r.more {
            return Ok((last, t));
        }
    }
}

/// The selection of every object, every field.
pub fn every_object() -> Selection {
    [("*".to_string(), None)].into()
}

/// The objects now: `objects.list` (for the daemon's order), then
/// `objects.get` of every object.
pub fn objects_now(c: &mut Conn) -> Res<Mirror> {
    let list: ObjectsListResult = c.call(&Call::ObjectsList, |_| {})?;
    let r: ObjectsGetResult = c.call(
        &Call::ObjectsGet(ObjectsGetParams {
            select: every_object(),
        }),
        |_| {},
    )?;
    let mut m = Mirror::new(&list);
    m.snapshot(r);
    Ok(m)
}

/// The state document as a view of the objects now: what `status`,
/// `temps` and the eddy words read (its `t_s` is not known here: 0).
fn state_now(c: &mut Conn) -> Res<StateDoc> {
    Ok(objects_now(c)?.model()?.state_doc(0.0))
}

/// `objects.get` of `select`.
fn objects_get(c: &mut Conn, select: Selection) -> Res<ObjectsGetResult> {
    c.call(&Call::ObjectsGet(ObjectsGetParams { select }), |_| {})
}

/// `model` arguments into a selection: `ID` (every field) or
/// `ID:FIELD,FIELD`; none is every object.
pub fn parse_select<S: AsRef<str>>(args: &[S]) -> Result<Selection, String> {
    if args.is_empty() {
        return Ok(every_object());
    }
    let mut sel = Selection::new();
    for a in args {
        let a = a.as_ref();
        let (id, fields) = match a.split_once(':') {
            None => (a, None),
            Some((id, f)) => {
                let fields: Vec<String> = f.split(',').map(str::to_string).collect();
                if fields.iter().any(String::is_empty) {
                    return Err(format!(
                        "`{a}`: an empty field path (SELECT: ID or ID:FIELD,FIELD)"
                    ));
                }
                (id, Some(fields))
            }
        };
        if id.is_empty() {
            return Err(format!(
                "`{a}`: no object id (SELECT: ID or ID:FIELD,FIELD)"
            ));
        }
        // The same id twice: the field lists join (every field wins).
        match (sel.get_mut(id), fields) {
            (Some(Some(have)), Some(more)) => have.extend(more),
            (Some(slot), None) => *slot = None,
            (Some(None), Some(_)) => {}
            (None, f) => {
                sel.insert(id.to_string(), f);
            }
        }
    }
    Ok(sel)
}

/// `model list|get|watch`: the object model for scripts (one JSON
/// document per line, `get` pretty-printed).
fn model(c: &mut Conn, what: &ModelCmd, out: &mut dyn Write, console: bool) -> Res {
    match what {
        ModelCmd::List => {
            let r: ObjectsListResult = c.call(&Call::ObjectsList, |_| {})?;
            writeln!(out, "generation {}", r.generation)?;
            for e in &r.objects {
                writeln!(out, "{} {}", e.id, e.kind.name())?;
            }
        }
        ModelCmd::Get { select } => {
            let select = parse_select(select).map_err(Fail::usage)?;
            let r = objects_get(c, select)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&r)?)?;
        }
        ModelCmd::Watch { count, select } => {
            if console {
                return Err(Fail::usage(
                    "model watch runs until interrupted: run it outside the console",
                ));
            }
            let (count, select) = (*count, parse_select(select).map_err(Fail::usage)?);
            let r: ObjectsGetResult = c.call(
                &Call::ObjectsSubscribe(ObjectsSubscribeParams {
                    select,
                    min_interval_s: None,
                }),
                |_| {},
            )?;
            writeln!(out, "{}", serde_json::to_string(&r)?)?;
            out.flush()?;
            let mut seen = 0;
            while count.is_none_or(|n| seen < n) {
                if let Notification::Objects(d) = c.next_note()? {
                    writeln!(out, "{}", serde_json::to_string(&d)?)?;
                    out.flush()?;
                    seen += 1;
                }
            }
        }
    }
    Ok(())
}

/// `resonance ...`: the accelerometer measurement (`docs/user/`, "Measuring
/// resonances").
fn resonance(c: &mut Conn, what: &ResonanceCmd, out: &mut dyn Write) -> Res<()> {
    let ignore = |_: Notification| {};
    match what {
        ResonanceCmd::Check(w) | ResonanceCmd::Measure(w) => {
            let p = kiseki_api::ResonanceParams {
                axis: w.axis.name().to_string(),
                f_min: w.from,
                f_max: w.to,
                max_accel: w.max_accel,
                accel_per_hz: w.accel_per_hz,
                glide_distance: w.glide_distance,
                glide_accel: w.glide_accel,
                accel: w.accel.clone(),
            };
            if matches!(what, ResonanceCmd::Check(_)) {
                let r: kiseki_api::ResonanceCheckResult =
                    c.call(&Call::ResonanceCheck(p), ignore)?;
                for l in text::resonance_check_lines(&r) {
                    writeln!(out, "{l}")?;
                }
            } else {
                writeln!(
                    out,
                    "measuring {} (about a minute, the axis shakes; abort stops it at rest)",
                    p.axis.to_uppercase()
                )?;
                let r: kiseki_api::ResonanceResult = call_live(c, &Call::ResonanceMeasure(p), out)?;
                for l in &r.output {
                    writeln!(out, "{l}")?;
                }
                writeln!(out, "{}", r.config_text)?;
            }
        }
        ResonanceCmd::Last { axis } => {
            let only = axis.map(Axis::name);
            let r: kiseki_api::ResonanceLastResult = c.call(&Call::ResonanceLast, ignore)?;
            for (name, a) in [("x", &r.x), ("y", &r.y)] {
                if only.is_some_and(|o| o != name) {
                    continue;
                }
                match &a.result {
                    Some(res) => {
                        writeln!(out, "{}: measured at {:.0} s", name.to_uppercase(), res.t_s)?;
                        for l in &res.output {
                            writeln!(out, "{l}")?;
                        }
                        writeln!(out, "{}", res.config_text)?;
                    }
                    // The latest run's refusal follows.
                    None if a.error.is_some() => {}
                    None if a.cleared => writeln!(
                        out,
                        "{}: the measurement was cleared by a config reload or reconnect: measure again",
                        name.to_uppercase()
                    )?,
                    None => writeln!(
                        out,
                        "{}: no measurement since the daemon started",
                        name.to_uppercase()
                    )?,
                }
                if let Some(e) = &a.error {
                    writeln!(
                        out,
                        "{}: the latest run gave no result: {e}",
                        name.to_uppercase()
                    )?;
                    for l in a.response.iter().flat_map(|r| &r.output) {
                        writeln!(out, "{l}")?;
                    }
                }
                if a.samples > 0 {
                    writeln!(
                        out,
                        "{} samples of the latest run: `resonance save {name} FILE` writes them",
                        a.samples
                    )?;
                }
            }
        }
        ResonanceCmd::Save { axis, file } => {
            let (csv, n) = resonance_csv(c, axis.name())?;
            std::fs::write(crate::editor::expand_tilde(file), csv)
                .map_err(|e| Fail::failed(format!("{file}: {e}")))?;
            writeln!(out, "wrote {n} samples to {file}")?;
        }
        ResonanceCmd::Apply { axis, shaper } => {
            let r: kiseki_api::ResonanceApplyResult = c.call(
                &Call::ResonanceApply(kiseki_api::ResonanceApplyParams {
                    axis: axis.name().to_string(),
                    shaper: shaper.as_ref().map(|k| k.to_ascii_lowercase()),
                }),
                ignore,
            )?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
    }
    Ok(())
}

/// The samples of the latest sweep of `axis` as CSV, and how many: the notes
/// as `#` lines, the columns, one line per sample.
fn resonance_csv(c: &mut Conn, axis: &str) -> Res<(String, u64)> {
    let mut s = String::new();
    let mut from = 0u64;
    let mut t_s = None;
    loop {
        let d: kiseki_api::ResonanceDataResult = c.call(
            &Call::ResonanceData(kiseki_api::ResonanceDataParams {
                axis: axis.into(),
                from,
                count: kiseki_api::RESONANCE_DATA_MAX,
            }),
            |_| {},
        )?;
        if *t_s.get_or_insert(d.t_s) != d.t_s {
            return Err(Fail::failed(
                "another sweep replaced the samples meanwhile: save again",
            ));
        }
        if from == 0 {
            for n in &d.notes {
                s.push_str(&format!("# {n}\n"));
            }
            s.push_str(&d.columns.join(","));
            s.push('\n');
        }
        for r in &d.rows {
            let v: Vec<String> = r.iter().map(f64::to_string).collect();
            s.push_str(&v.join(","));
            s.push('\n');
        }
        from += d.rows.len() as u64;
        if d.rows.is_empty() || from >= d.total {
            return Ok((s, from));
        }
    }
}

/// `accel record ...`: a raw recording of an accelerometer at rest
/// (`accel.record`), its rows fetched by `accel.data` into FILE as CSV
/// (`docs/user/`, "ks").
fn accel(c: &mut Conn, what: &AccelCmd, out: &mut dyn Write) -> Res<()> {
    let AccelCmd::Record {
        name,
        rate,
        range,
        seconds,
        file,
    } = what;
    let p = kiseki_api::AccelRecordParams {
        accel: name.clone(),
        rate: *rate,
        range: *range,
        seconds: *seconds,
    };
    let file = file.as_deref();
    writeln!(
        out,
        "recording `{}` at {} Hz ±{} g for {} s (nothing moves; abort ends it early)",
        p.accel, p.rate, p.range, p.seconds
    )?;
    let r: kiseki_api::AccelRecordResult = call_live(c, &Call::AccelRecord(p), out)?;
    for l in text::accel_record_lines(&r) {
        writeln!(out, "{l}")?;
    }
    if let Some(f) = file {
        let csv = accel_csv(c, r.id)?;
        std::fs::write(crate::editor::expand_tilde(f), csv)
            .map_err(|e| Fail::failed(format!("{f}: {e}")))?;
        writeln!(
            out,
            "wrote {} samples and {} reads to {f}",
            r.samples, r.reads
        )?;
    }
    Ok(())
}

/// The CSV header of `accel record FILE`.
pub const ACCEL_CSV_HEADER: &str = "kind,index,tick,x,y,z,residual,late";

/// Every row of recording `id` as CSV: one `sample` row per sample (index,
/// device tick from its stretch's fit, raw X, Y, Z), then one `read` row
/// per batch's read (index of the newest sample in the FIFO at its poll,
/// device tick of the read, ticks from that sample to the poll, 1 if left
/// out as late).
/// A field without a value (no fit) is empty.
/// One `read` row of the CSV: `late` is empty where `residual` is (a
/// stretch without a fit).
pub fn accel_read_row(r: &kiseki_api::AccelReadRow) -> String {
    let res = r.r.map_or(String::new(), |v| format!("{v:.1}"));
    let late = if r.r.is_some() {
        u8::from(r.late).to_string()
    } else {
        String::new()
    };
    format!("read,{},{},,,,{res},{late}", r.i, r.t)
}

fn accel_csv(c: &mut Conn, id: u64) -> Res<String> {
    use std::fmt::Write as _;
    let mut s = String::from(ACCEL_CSV_HEADER);
    s.push('\n');
    for part in ["samples", "reads"] {
        let mut from = 0u64;
        loop {
            let d: kiseki_api::AccelDataResult = c.call(
                &Call::AccelData(kiseki_api::AccelDataParams {
                    id,
                    part: part.into(),
                    from,
                    count: kiseki_api::ACCEL_DATA_MAX,
                }),
                |_| {},
            )?;
            let n = (d.samples.len() + d.reads.len()) as u64;
            for r in &d.samples {
                let t = r.t.map_or(String::new(), |t| format!("{t:.1}"));
                let _ = writeln!(s, "sample,{},{t},{},{},{},,", r.i, r.x, r.y, r.z);
            }
            for r in &d.reads {
                let _ = writeln!(s, "{}", accel_read_row(r));
            }
            from += n;
            if n == 0 || from >= d.total {
                break;
            }
        }
    }
    Ok(s)
}

/// A queued call with its progress events shown as they arrive (outside
/// the console, which shows every event itself).
fn call_live<T: serde::de::DeserializeOwned>(
    c: &mut Conn,
    call: &Call,
    out: &mut dyn Write,
) -> Res<T> {
    if c.events_shown {
        return c.call(call, |_| {});
    }
    let after = last_event_seq(c)?;
    let _: kiseki_api::TopicsResult = c.call(
        &Call::Subscribe(TopicsParams {
            topics: vec![Topic::Event],
        }),
        |_| {},
    )?;
    let mut err = None;
    let r = c.call(call, |n| {
        if let Notification::Event(e) = n
            && e.seq > after
            && e.progress.is_some()
            && err.is_none()
        {
            err = writeln!(out, "{}", text::event_line(&e)).err();
        }
    });
    if let Some(e) = err {
        return Err(e.into());
    }
    r
}

fn output(out: &mut dyn Write, o: OutputResult) -> Res {
    for l in &o.output {
        writeln!(out, "{l}")?;
    }
    writeln!(out, "machine {}", o.machine)?;
    Ok(())
}

/// One command (`words[0]` is the command word) on an open connection:
/// the exit code. `console`: run from the console (`print` does not
/// follow the job; `batch -` is refused). `--help` after a command (or
/// `help COMMAND`) prints its help.
pub fn command(c: &mut Conn, words: &[&str], out: &mut dyn Write, console: bool) -> Res<u8> {
    use clap::Parser as _;
    use clap::error::ErrorKind as K;
    match crate::cli::Line::try_parse_from(words) {
        Ok(l) => run(c, &l.cmd, out, console),
        Err(e) if matches!(e.kind(), K::DisplayHelp | K::DisplayVersion) => {
            write!(out, "{}", e.render())?;
            Ok(EXIT_OK)
        }
        Err(e) => Err(clap_fail(&e)),
    }
}

/// One parsed command on an open connection: the exit code.
pub fn run(c: &mut Conn, cmd: &Cmd, out: &mut dyn Write, console: bool) -> Res<u8> {
    let ignore = |_: Notification| {};
    match cmd {
        Cmd::Status(v) => {
            let d = state_now(c)?;
            write!(out, "{}", text::status_text(&c.hello.printer, &d))?;
            if v.verbose {
                write!(out, "{}", text::temps_detail_text(&d))?;
                write!(out, "{}", text::diagnostics_text(&d))?;
            }
        }
        Cmd::Temps(v) => {
            let d = state_now(c)?;
            write!(out, "{}", text::temps_text(&d))?;
            if v.verbose {
                write!(out, "{}", text::temps_detail_text(&d))?;
            }
        }
        Cmd::Endstops => {
            let r: EndstopsResult = call_live(c, &Call::MachineEndstops, out)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        Cmd::Mesh { action } => match action {
            MeshAction::Show => {
                let r: MeshGetResult = c.call(&Call::MeshGet, ignore)?;
                match r.mesh {
                    Some(m) => {
                        for l in &m.text {
                            writeln!(out, "{l}")?;
                        }
                    }
                    None => writeln!(out, "no bed mesh")?,
                }
            }
            MeshAction::Calibrate => gcode(c, "BED_MESH_CALIBRATE", out)?,
            MeshAction::Clear => gcode(c, "BED_MESH_CLEAR", out)?,
        },
        Cmd::Gcode { line } => gcode(c, &line.join(" "), out)?,
        Cmd::Batch { file, stats } => return batch(c, file, *stats, out, console),
        Cmd::Home { axes, tap: true } => {
            if !matches!(axes.as_slice(), [a] if a.eq_ignore_ascii_case("z")) {
                return Err(Fail::usage("`--tap` homes Z alone: `home z --tap`"));
            }
            let line = "HOME_AXIS Z METHOD=tap".to_string();
            let o = call_live(c, &Call::GcodeRun(GcodeRunParams { line }), out)?;
            output(out, o)?;
        }
        Cmd::Home { axes, tap: false } => {
            let axes = axes.iter().map(|a| a.to_lowercase()).collect();
            let o = call_live(c, &Call::MachineHome(HomeParams { axes }), out)?;
            output(out, o)?;
        }
        Cmd::ForceMove { moves } => {
            let p = parse_force_move(moves).map_err(Fail::usage)?;
            let o = call_live(c, &Call::MachineForceMove(p), out)?;
            output(out, o)?;
        }
        Cmd::Enable => output(out, c.call(&Call::MachineEnable, ignore)?)?,
        Cmd::Disable => output(out, c.call(&Call::MachineDisable, ignore)?)?,
        Cmd::Recover => output(out, c.call(&Call::MachineRecover, ignore)?)?,
        // End the session (motors released, heaters off) and bring the
        // devices up again: after a lost link.
        Cmd::Reconnect => output(out, c.call(&Call::SessionReconnect, ignore)?)?,
        Cmd::Files => {
            let f: FilesResult = c.call(&Call::FilesList, ignore)?;
            writeln!(out, "{}", f.dir)?;
            for x in &f.files {
                writeln!(out, "  {:>10}  {}", x.size, x.name)?;
            }
        }
        Cmd::Upload {
            local,
            name,
            http,
            token,
        } => {
            upload(
                local,
                name.as_deref(),
                http,
                token.as_deref(),
                out,
                &mut || c.watch(),
            )?;
        }
        Cmd::Delete { name } => {
            let r: FilesDeleteResult = c.call(
                &Call::FilesDelete(FilesDeleteParams { name: name.clone() }),
                ignore,
            )?;
            writeln!(out, "deleted {}", r.name)?;
        }
        Cmd::Print { name, run, no_wait } => {
            let wait = !console && !no_wait;
            // `print --run MACRO KEY=VALUE...`: one macro call is the job.
            if let Some(call) = run {
                return print(c, "", Some(call.join(" ")), wait, out);
            }
            return print(c, name.as_deref().unwrap_or(""), None, wait, out);
        }
        Cmd::Objects => {
            let r: JobObjectsResult = c.call(&Call::JobObjects, ignore)?;
            if r.objects.is_empty() {
                writeln!(out, "the job's file labels no objects")?;
            }
            for o in &r.objects {
                let mut l = o.name.clone();
                if o.excluded {
                    l += " [excluded]";
                }
                if o.current {
                    l += " [current]";
                }
                if let Some([x, y]) = o.center {
                    l += &format!(" center X{x:.1} Y{y:.1}");
                }
                writeln!(out, "{l}")?;
            }
        }
        Cmd::Model { what } => model(c, what, out, console)?,
        Cmd::Exclude { name } => {
            // The rest of the line is the name (the console splits on
            // whitespace and has no quoting): words joined by one space,
            // one pair of single quotes stripped.
            let joined = name.join(" ");
            let prefix = joined
                .strip_prefix('\'')
                .and_then(|t| t.strip_suffix('\''))
                .unwrap_or(&joined);
            let r: JobObjectsResult = c.call(&Call::JobObjects, ignore)?;
            let names: Vec<&str> = r.objects.iter().map(|o| o.name.as_str()).collect();
            let name = resolve_object(&names, prefix).map_err(Fail::failed)?;
            let _: Ack = c.call(&exclude_call(&r, name), ignore)?;
            writeln!(out, "excluded {name}")?;
        }
        Cmd::Estop
        | Cmd::Abort
        | Cmd::SkipDwell
        | Cmd::ClearQueue
        | Cmd::Pause
        | Cmd::Resume
        | Cmd::Cancel => {
            let w = cmd_word(cmd);
            let call = immediate_call(w).ok_or("immediate")?;
            let v = c.call_value(&call, &mut |_| {})?;
            for l in immediate_text(w, v)? {
                writeln!(out, "{l}")?;
            }
        }
        Cmd::Reload => {
            let r: ReloadResult = c.call(&Call::ConfigReload, ignore)?;
            for e in &r.errors {
                writeln!(out, "{e}")?;
            }
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            if let Some(m) = &r.machine {
                writeln!(out, "machine {m}")?;
            }
            if r.outcome == ReloadOutcome::Invalid {
                return Ok(EXIT_FAILED);
            }
        }
        Cmd::Log { after, limit } => {
            let p = LogGetParams {
                after: *after,
                limit: limit.map(|n| n.min(u64::from(u32::MAX)) as u32),
            };
            let r: LogResult = c.call(&Call::LogGet(p), ignore)?;
            for e in &r.events {
                writeln!(out, "{}", text::log_line(e))?;
            }
            if r.more
                && let Some(l) = r.events.last()
            {
                writeln!(out, "(more: --after {})", l.seq)?;
            }
        }
        Cmd::Heater {
            what:
                HeaterCmd::Calibrate {
                    heater,
                    target,
                    fan,
                    pid,
                },
        } => {
            let target = Some(*target)
                .filter(|t: &f64| t.is_finite() && *t > 0.0)
                .ok_or_else(|| Fail::usage(format!("`{target}`: not a target in °C")))?;
            let fan = fan.clone();
            writeln!(
                out,
                "calibrating {heater} at {target:.0} °C (several minutes; abort ends it with the heater off)"
            )?;
            let r: HeaterCalibrateResult = call_live(
                c,
                &Call::HeaterCalibrate(HeaterCalibrateParams {
                    heater: heater.to_string(),
                    target,
                    fan,
                    method: if *pid {
                        HeaterCalibrateMethod::Pid
                    } else {
                        HeaterCalibrateMethod::Model
                    },
                }),
                out,
            )?;
            if *pid && r.pid.is_none() {
                writeln!(
                    out,
                    "the daemon is older than this ks and knows no PID calibration: it measured a model instead"
                )?;
            }
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            if r.saved.is_none() && r.not_saved.is_none() {
                writeln!(
                    out,
                    "the daemon is older than this ks and has not saved it: put it in the config yourself"
                )?;
            }
            writeln!(out, "{}", r.config_text)?;
            if r.not_saved.is_some() {
                return Ok(EXIT_FAILED);
            }
        }
        Cmd::Heater {
            what: HeaterCmd::Apply { heater, aggressive },
        } => {
            let r: kiseki_api::HeaterApplyResult = c.call(
                &Call::HeaterApply(kiseki_api::HeaterApplyParams {
                    heater: heater.clone(),
                    gains: if *aggressive {
                        kiseki_api::HeaterGains::Aggressive
                    } else {
                        kiseki_api::HeaterGains::Standard
                    },
                }),
                ignore,
            )?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        Cmd::Heater {
            what: HeaterCmd::Set { heater, target },
        } => {
            let call = parse_heater(&["set", heater, target]).map_err(Fail::usage)?;
            output(out, c.call(&call, ignore)?)?;
        }
        Cmd::Heater {
            what: HeaterCmd::Off { heater },
        } => {
            let call = parse_heater(&["off", heater]).map_err(Fail::usage)?;
            output(out, c.call(&call, ignore)?)?;
        }
        Cmd::Fan {
            what: FanCmd::Set { fan, duty },
        } => {
            let call = parse_fan(&["set", fan, duty]).map_err(Fail::usage)?;
            output(out, c.call(&call, ignore)?)?;
        }
        Cmd::Speed { pct } | Cmd::Flow { pct } => {
            let w = if matches!(cmd, Cmd::Speed { .. }) {
                "speed"
            } else {
                "flow"
            };
            let args: Vec<&str> = pct.iter().map(String::as_str).collect();
            let call = parse_factor(w, &args).map_err(Fail::usage)?;
            let v = c.call_value(&call, &mut |_| {})?;
            writeln!(out, "{}", factor_text(w, &v)?)?;
        }
        Cmd::Resonance { what } => resonance(c, what, out)?,
        Cmd::Accel { what } => accel(c, what, out)?,
        Cmd::ProbeAt { x, y, method } => {
            let num = |v: f64| {
                Some(v)
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| Fail::usage(format!("`{v}`: not a position in mm")))
            };
            let p = ProbeAtParams {
                x: num(*x)?,
                y: num(*y)?,
                method: method.clone(),
            };
            let r: ProbeAtResult = call_live(c, &Call::ProbeAt(p), out)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(out, "machine {}", r.machine)?;
        }
        Cmd::Offset { adjust } => {
            let u = match parse_offset(adjust).map_err(Fail::usage)? {
                None => {
                    let r = objects_get(c, [("gcode_offset".to_string(), None)].into())?;
                    let o: GcodeOffsetObj = serde_json::from_value(
                        r.objects.get("gcode_offset").cloned().unwrap_or_default(),
                    )?;
                    GcodeOffsetState {
                        x: o.x,
                        y: o.y,
                        z: o.z,
                    }
                }
                Some(call) => c.call::<GcodeOffsetState>(&call, ignore)?,
            };
            writeln!(out, "{}", offset_text(u))?;
        }
        Cmd::Eddy { what } => eddy(c, what, out)?,
        Cmd::Console | Cmd::Tui(_) | Cmd::Monitor(_) => {
            return Err(Fail::usage("already in the console"));
        }
    }
    Ok(EXIT_OK)
}

/// The word of an immediate command.
fn cmd_word(cmd: &Cmd) -> &'static str {
    match cmd {
        Cmd::Estop => "estop",
        Cmd::Abort => "abort",
        Cmd::SkipDwell => "skip-dwell",
        Cmd::ClearQueue => "clear-queue",
        Cmd::Pause => "pause",
        Cmd::Resume => "resume",
        Cmd::Cancel => "cancel",
        _ => "",
    }
}

/// One console line through `gcode.run`, progress shown.
pub fn gcode(c: &mut Conn, line: &str, out: &mut dyn Write) -> Res {
    let o = call_live(
        c,
        &Call::GcodeRun(GcodeRunParams {
            line: line.to_string(),
        }),
        out,
    )?;
    output(out, o)
}

/// `batch FILE|- [--stats]`.
/// Room left in a request for the envelope around a batch's call (id,
/// method name, framing).
const BATCH_ENVELOPE: usize = 256;

/// The daemon's limit on one request (`kiseki_printer::server::MAX_REQUEST`;
/// a test checks they agree).
pub const DAEMON_MAX_REQUEST: usize = 1 << 20;

fn batch(c: &mut Conn, file: &str, stats: bool, out: &mut dyn Write, console: bool) -> Res<u8> {
    let text_in = if file == "-" {
        if console {
            return Err(Fail::usage("batch -: not in the console (give a file)"));
        }
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)?;
        s
    } else {
        std::fs::read_to_string(crate::editor::expand_tilde(file))
            .map_err(|e| Fail::failed(format!("{file}: {e}")))?
    };
    let lines: Vec<String> = text_in.lines().map(String::from).collect();
    let call = Call::GcodeBatch(GcodeBatchParams { lines, stats });
    // One request carries the whole file; the daemon ends a connection
    // whose request is longer than its limit (review finding 8), so a
    // file that would not fit is refused here with the way round.
    let size = serde_json::to_vec(&call.request(0)).map_or(usize::MAX, |v| v.len());
    if size + BATCH_ENVELOPE > DAEMON_MAX_REQUEST {
        return Err(Fail::failed(format!(
            "batch {file}: {size} bytes as a request, over the daemon's limit of {} bytes; \
             upload it and `print` it, or run it with `ks-printer exec --file` without a daemon",
            DAEMON_MAX_REQUEST - BATCH_ENVELOPE
        )));
    }
    let b: BatchResult = call_live(c, &call, out)?;
    for o in &b.output {
        writeln!(out, "{}", o.text)?;
    }
    writeln!(out, "{} lines ok; machine {}", b.lines, b.machine)?;
    if let Some(st) = &b.stats {
        for l in text::batch_stats_lines(st) {
            writeln!(out, "{l}")?;
        }
    }
    match &b.failed {
        Some(f) => Err(Fail::failed(text::batch_failure_line(f))),
        None => Ok(EXIT_OK),
    }
}

fn is_final(state: &str) -> bool {
    matches!(state, "done" | "cancelled" | "failed")
}

fn print(
    c: &mut Conn,
    file: &str,
    run: Option<String>,
    wait: bool,
    out: &mut dyn Write,
) -> Res<u8> {
    // Subscribed first, so that no status of a short job is missed.
    let mut seen: Vec<JobStatus> = Vec::new();
    if wait {
        let _: kiseki_api::TopicsResult = c.call(
            &Call::Subscribe(TopicsParams {
                topics: vec![Topic::Job],
            }),
            |_| {},
        )?;
    }
    let s: JobStartResult = c.call(
        &Call::JobStart(JobStartParams {
            file: file.into(),
            run,
        }),
        |n| {
            if let Notification::Job(j) = n {
                seen.push(j);
            }
        },
    )?;
    writeln!(
        out,
        "job {} started ({} lines)",
        s.file,
        s.total_lines.map_or("?".into(), |t| t.to_string())
    )?;
    if !wait {
        return Ok(EXIT_OK);
    }
    let (mut last_state, mut last_at) = (String::new(), f64::MIN);
    let mut pending = seen.into_iter();
    loop {
        let j = match pending.next() {
            Some(j) => j,
            None => match c.next_note()? {
                Notification::Job(j) => j,
                _ => continue,
            },
        };
        if j.state != last_state || j.elapsed_s >= last_at + 10.0 {
            last_state = j.state.clone();
            last_at = j.elapsed_s;
            writeln!(out, "{}", text::job_summary(&j))?;
        }
        if is_final(&j.state) {
            // The heater hold summary is in the finished job's report,
            // stored just after the final status (at most 1 s of polls).
            let select: Selection = [
                ("job".to_string(), Some(vec!["state".to_string()])),
                ("last_job".to_string(), Some(vec!["heaters".to_string()])),
            ]
            .into();
            for _ in 0..50 {
                let r = objects_get(c, select.clone())?;
                let no_job =
                    r.objects.get("job").and_then(|j| j.get("state")) == Some(&Value::from("none"));
                let held = r
                    .objects
                    .get("last_job")
                    .and_then(|j| j.get("heaters"))
                    .filter(|h| !h.is_null())
                    .cloned();
                if no_job && let Some(held) = held {
                    let held: Vec<HeaterHold> = serde_json::from_value(held)?;
                    for h in &held {
                        writeln!(out, "{}", text::hold_line(h))?;
                    }
                    break;
                }
                c.sleep(Duration::from_millis(20), &|| false)?;
            }
            return Ok(match j.state.as_str() {
                "done" => EXIT_OK,
                "cancelled" => EXIT_CANCELLED,
                _ => EXIT_FAILED,
            });
        }
    }
}

/// Percent-encode a file name for the upload path (everything but the
/// unreserved characters).
fn encode_name(name: &str) -> String {
    let mut o = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// How long an upload's TCP connect to one address may take (the
/// console's screen and keys wait for it; each address of the name is
/// tried in turn).
pub const UPLOAD_CONNECT: Duration = Duration::from_secs(5);

/// `upload LOCAL [NAME] [--http ADDR:PORT] [--token T]`: one `PUT
/// /api/files/NAME`, with `Authorization: Bearer` when a token or
/// password is given (`--token`, else `$KISEKI_TOKEN`, else the default
/// password: [`kiseki_api::credential_or_default_from_env`]; a password is
/// hashed: [`kiseki_api::credential`]); a leading `~` of LOCAL is the
/// home directory. `tick` runs at least every [`TICK`] while the request
/// waits (the console's watcher: its keys and screen); only the name
/// lookup (unbounded) and the connect ([`UPLOAD_CONNECT`] for each
/// address) can hold it longer.
pub(crate) fn upload(
    local: &str,
    name: Option<&str>,
    addr: &str,
    token: Option<&str>,
    out: &mut dyn Write,
    tick: &mut dyn FnMut() -> Res,
) -> Res<UploadResult> {
    upload_progress(local, name, addr, token, out, &mut |_, _| tick())
}

/// The API token or password in `path`: its first line, without the
/// line end and the blanks around it (read at most 4 KiB; an empty first
/// line is refused). For `--token-file`: unlike `--token`, the value is
/// not in the process list or the shell history. The file's content is
/// never part of an error.
pub fn token_file(path: &Path) -> Res<String> {
    use std::io::Read as _;
    let mut s = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(4096).read_to_string(&mut s))
        .map_err(|e| Fail::usage(format!("--token-file {}: {e}", path.display())))?;
    let first = s.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        return Err(Fail::usage(format!(
            "--token-file {}: its first line is empty",
            path.display()
        )));
    }
    Ok(first.to_string())
}

/// What a file of `meta`'s type is called, when it is not a regular file.
fn not_regular(meta: &std::fs::Metadata) -> Option<&'static str> {
    use std::os::unix::fs::FileTypeExt as _;
    let t = meta.file_type();
    if t.is_file() {
        None
    } else if t.is_dir() {
        Some("a directory")
    } else if t.is_fifo() {
        Some("a FIFO")
    } else if t.is_char_device() || t.is_block_device() {
        Some("a device")
    } else if t.is_socket() {
        Some("a socket")
    } else {
        Some("not a regular file")
    }
}

/// The local file of an upload, open, and its size: only a regular file
/// (a directory, a FIFO, a device or a socket is refused with what it
/// is, by its metadata before it is opened). It is opened without
/// blocking (`O_NONBLOCK`: a FIFO swapped in after the check cannot hold
/// the open) and checked again once open (the same file, still regular),
/// so the size sent as `Content-Length` is the file's.
pub fn open_upload_source(local: &Path) -> Res<(std::fs::File, u64)> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let at = |e: &dyn std::fmt::Display| Fail::failed(format!("{}: {e}", local.display()));
    let before = std::fs::metadata(local).map_err(|e| at(&e))?;
    if let Some(what) = not_regular(&before) {
        return Err(at(&format!("{what}, not a regular file: nothing sent")));
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(local)
        .map_err(|e| at(&e))?;
    let after = f.metadata().map_err(|e| at(&e))?;
    if let Some(what) = not_regular(&after) {
        return Err(at(&format!("{what}, not a regular file: nothing sent")));
    }
    if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
        return Err(at(&"it changed while it was opened: nothing sent"));
    }
    Ok((f, after.len()))
}

/// [`upload`] with its progress: `tick(sent, total)` runs once with
/// `(0, total)` when connected (before anything is written), after every
/// chunk written and at least every [`TICK`] while the request waits; an
/// error from it ends the upload with that error (the daemon keeps
/// nothing of a partial upload). The name on the daemon is sent as it is
/// (percent-encoded in the path).
pub fn upload_progress(
    local: &str,
    name: Option<&str>,
    addr: &str,
    token: Option<&str>,
    out: &mut dyn Write,
    tick: &mut dyn FnMut(u64, u64) -> Res,
) -> Res<UploadResult> {
    use std::io::Read;
    use std::net::ToSocketAddrs as _;
    let cred = kiseki_api::credential_or_default_from_env(token);
    let sent_default = cred
        .as_deref()
        .is_some_and(kiseki_api::is_default_credential);
    let auth = cred
        .map(|c| format!("Authorization: Bearer {c}\r\n"))
        .unwrap_or_default();
    let name = match name {
        Some(n) => n.to_string(),
        None => Path::new(local)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Fail::usage("upload LOCAL: not a file name"))?
            .to_string(),
    };
    let local = crate::editor::expand_tilde(local);
    let (mut f, len) = open_upload_source(&local)?;
    let no_daemon = |e: &dyn std::fmt::Display| {
        Fail::no_daemon(format!(
            "{addr}: {e} (the daemon's TCP port: --listen of ks-printer; --http here)"
        ))
    };
    let mut last = None;
    let mut conn = None;
    for a in addr.to_socket_addrs().map_err(|e| no_daemon(&e))? {
        match std::net::TcpStream::connect_timeout(&a, UPLOAD_CONNECT) {
            Ok(s) => {
                conn = Some(s);
                break;
            }
            Err(e) => last = Some(e),
        }
    }
    let mut s = match (conn, last) {
        (Some(s), _) => s,
        (None, Some(e)) => return Err(no_daemon(&e)),
        (None, None) => return Err(no_daemon(&"no address")),
    };
    // Connected, nothing sent yet: a stop seen here sends nothing.
    tick(0, len)?;
    write!(
        s,
        "PUT {}{} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Length: {len}\r\nConnection: close\r\n\r\n",
        kiseki_api::FILES_PATH,
        encode_name(&name)
    )?;
    // Every wait on the socket is at most a tick, so the console's
    // watcher keeps its turn.
    s.set_write_timeout(Some(TICK))?;
    s.set_read_timeout(Some(TICK))?;
    let waits = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::Interrupted
        )
    };
    // A refusal can come before the body is all sent: read the answer
    // whatever the copy did.
    let mut chunk = vec![0u8; 64 * 1024];
    let mut sent_n: u64 = 0;
    let mut copy = || -> Res<std::io::Result<()>> {
        loop {
            let n = match f.read(&mut chunk) {
                Ok(0) => return Ok(Ok(())),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Ok(Err(e)),
            };
            let mut off = 0;
            while off < n {
                match s.write(&chunk[off..n]) {
                    Ok(0) => return Ok(Err(std::io::ErrorKind::WriteZero.into())),
                    Ok(k) => {
                        off += k;
                        sent_n += k as u64;
                        tick(sent_n, len)?;
                    }
                    Err(e) if waits(&e) => tick(sent_n, len)?,
                    Err(e) => return Ok(Err(e)),
                }
            }
        }
    };
    let sent = copy()?;
    let mut answer = Vec::new();
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
            Err(e) if waits(&e) => tick(len, len)?,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&answer);
    let body = text.split_once("\r\n\r\n").map_or("", |x| x.1);
    let ok = text
        .split_whitespace()
        .nth(1)
        .is_some_and(|c| c == "200" || c == "201");
    if ok {
        let u: UploadResult = serde_json::from_str(body)?;
        writeln!(
            out,
            "uploaded {} ({} bytes{})",
            u.name,
            u.size,
            if u.replaced { ", replaced" } else { "" }
        )?;
        return Ok(u);
    }
    if sent_default && text.split_whitespace().nth(1) == Some("401") {
        return Err(format!(
            "upload: {} (--token, or KISEKI_TOKEN)",
            kiseki_api::DEFAULT_REFUSED
        )
        .into());
    }
    match serde_json::from_str::<ApiError>(body) {
        Ok(e) => Err(e.into()),
        Err(_) => match sent {
            Err(e) => Err(format!("upload: {e}").into()),
            Ok(_) => Err(format!(
                "upload: unexpected answer: {}",
                text.lines().next().unwrap_or("")
            )
            .into()),
        },
    }
}

/// `force-move` arguments: `x=MM`, `y=MM`, `z=MM`, each at most once, at
/// least one, or `stepper=NAME distance=MM`.
fn parse_force_move<S: AsRef<str>>(rest: &[S]) -> Result<ForceMoveParams, String> {
    const U: &str = "force-move [x=MM] [y=MM] [z=MM] [speed=MM/S], or force-move stepper=NAME distance=MM [speed=MM/S]";
    let mut p = ForceMoveParams::default();
    for a in rest {
        let a = a.as_ref();
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("`{a}` is not AXIS=MM ({U})"))?;
        if k.eq_ignore_ascii_case("stepper") {
            if v.is_empty() {
                return Err(format!("`{a}`: no name ({U})"));
            }
            if p.stepper.replace(v.into()).is_some() {
                return Err(format!("`{k}` given twice ({U})"));
            }
            continue;
        }
        let speed = k.eq_ignore_ascii_case("speed");
        let v: f64 = v
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite() && (!speed || *v > 0.0))
            .ok_or_else(|| {
                if speed {
                    format!("`{a}`: not a speed above 0 mm/s ({U})")
                } else {
                    format!("`{a}`: not a distance in mm ({U})")
                }
            })?;
        let slot = match k.to_ascii_lowercase().as_str() {
            "x" => &mut p.x,
            "y" => &mut p.y,
            "z" => &mut p.z,
            "speed" => &mut p.speed,
            "distance" => &mut p.distance,
            _ => {
                return Err(format!(
                    "`{a}`: the key is x, y, z, stepper, distance or speed ({U})"
                ));
            }
        };
        if slot.replace(v).is_some() {
            return Err(format!("`{k}` given twice ({U})"));
        }
    }
    let axes = p.x.is_some() || p.y.is_some() || p.z.is_some();
    match (axes, p.stepper.is_some(), p.distance.is_some()) {
        (true, false, false) | (false, true, true) => Ok(p),
        (false, false, false) => Err(format!("no distance given ({U})")),
        (true, _, _) => Err(format!("move axes or one stepper, not both ({U})")),
        _ => Err(format!("stepper and distance go together ({U})")),
    }
}

/// The open calibration session's id from the state.
fn eddy_session(c: &mut Conn) -> Res<u64> {
    let d = state_now(c)?;
    let e = d
        .eddy
        .ok_or("no eddy probe (or no machine): see `status`")?;
    let s = e.session.ok_or_else(|| {
        format!(
            "no calibration session is open{} (`eddy start`)",
            e.closed
                .map_or(String::new(), |c| format!("; the last one ended: {c}"))
        )
    })?;
    Ok(s.id)
}

/// `eddy ...`: one request each, never retried.
fn eddy(c: &mut Conn, what: &EddyCmd, out: &mut dyn Write) -> Res {
    let ignore = |_: Notification| {};
    match what {
        EddyCmd::Status => {
            let r: EddyStatusResult = c.call(&Call::EddyStatus, ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            match &r.eddy.session {
                Some(s) => writeln!(
                    out,
                    "  calibration session {} open (started by client {}, {})",
                    s.id, s.started_by, s.step
                )?,
                None => writeln!(out, "  no calibration session")?,
            }
            if let Some(why) = &r.eddy.closed {
                writeln!(out, "  last session ended: {why}")?;
            }
        }
        EddyCmd::Start => {
            let r: EddyStartResult = c.call(&Call::EddyStart, ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(
                out,
                "  Move the nozzle down until it just touches the bed with `force-move z=-MM` (large steps only while the gap is clearly larger), then `eddy accept` (or `eddy abort`)."
            )?;
            writeln!(
                out,
                "  force-move moves blind and has no limit (Z is unhomed): each step goes exactly as far as you type."
            )?;
        }
        EddyCmd::Accept => {
            let session = eddy_session(c)?;
            writeln!(
                out,
                "this position is Z = 0; up to the top, then sampling every height on the way down, and up off the bed again"
            )?;
            let r: EddyAcceptResult =
                c.call(&Call::EddyAccept(EddyAcceptParams { session }), ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        EddyCmd::Sensitivity => {
            let r: kiseki_api::EddySensitivityResult = call_live(c, &Call::EddySensitivity, out)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(out, "`eddy apply-sensitivity` uses and saves it")?;
        }
        EddyCmd::ApplySensitivity | EddyCmd::ApplyOffset => {
            let call = if *what == EddyCmd::ApplyOffset {
                Call::EddyOffsetApply
            } else {
                Call::EddySensitivityApply
            };
            let r: kiseki_api::EddySavedResult = c.call(&call, ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        EddyCmd::Abort => {
            let r: EddyAbortResult = c.call(&Call::EddyAbort, ignore)?;
            writeln!(
                out,
                "{}",
                if r.was_open {
                    "calibration session aborted; Z is not homed"
                } else {
                    "no calibration session was open"
                }
            )?;
        }
    }
    Ok(())
}

/// `heater set NAME TARGET` / `heater off NAME` (the words after `heater`).
fn parse_heater(rest: &[&str]) -> Result<Call, String> {
    const USAGE: &str = "heater set NAME TARGET | heater off NAME";
    let (name, target) = match rest {
        ["set", n, t] => {
            let t: f64 = t
                .parse()
                .ok()
                .filter(|t: &f64| t.is_finite() && *t >= 0.0)
                .ok_or_else(|| format!("`{t}`: not a target in °C, 0 or more ({USAGE})"))?;
            (n, t)
        }
        ["off", n] => (n, 0.0),
        _ => return Err(USAGE.into()),
    };
    Ok(Call::HeaterSetTarget(HeaterSetTargetParams {
        heater: (*name).to_string(),
        target,
    }))
}

/// `fan set NAME DUTY`, DUTY 0..1 or `N%` (the words after `fan`).
fn parse_fan(rest: &[&str]) -> Result<Call, String> {
    const USAGE: &str = "fan set NAME DUTY (DUTY: 0..1 or N%)";
    let ["set", name, duty] = rest else {
        return Err(USAGE.into());
    };
    let (num, scale) = match duty.strip_suffix('%') {
        Some(n) => (n, 100.0),
        None => (*duty, 1.0),
    };
    let duty = num
        .parse::<f64>()
        .ok()
        .map(|d| d / scale)
        .filter(|d| (0.0..=1.0).contains(d))
        .ok_or_else(|| format!("`{duty}`: not a duty, 0..1 or 0%..100% ({USAGE})"))?;
    Ok(Call::FanSet(FanSetParams {
        fan: (*name).to_string(),
        duty,
    }))
}

/// `speed [PCT]` / `flow [PCT]` (`word`, then its arguments): the set
/// request, or with none the `factors` read.
fn parse_factor(word: &str, rest: &[&str]) -> Result<Call, String> {
    let usage = format!("{word} [PCT] (1..=1000, e.g. 120 or 120%)");
    let pct = match rest {
        [] => {
            return Ok(Call::ObjectsGet(ObjectsGetParams {
                select: [("factors".to_string(), None)].into(),
            }));
        }
        [p] => *p,
        _ => return Err(usage),
    };
    let (num, has_pct) = match pct.strip_suffix('%') {
        Some(n) => (n, true),
        None => (pct, false),
    };
    let v = num
        .parse::<f64>()
        .ok()
        .filter(|v| (1.0..=1000.0).contains(v))
        .ok_or_else(|| format!("`{pct}`: not a percent, 1..=1000 ({usage})"))?;
    // A bare number is percent, but a fan-style ratio (`speed 1.2`) must
    // not silently slow a print to 1.2 %: ask for the `%`.
    if !has_pct && v < 10.0 {
        return Err(format!(
            "{word} {pct}: did you mean {} %? write {pct}% for {pct} %",
            v * 100.0
        ));
    }
    let mut p = FactorsParams::default();
    if word == "speed" {
        p.speed = Some(v);
    } else {
        p.flow = Some(v);
    }
    Ok(Call::FactorsSet(p))
}

/// `speed 120 %` from a `factors.set` result or an `objects.get` result.
fn factor_text(word: &str, v: &Value) -> Res<String> {
    let f: FactorsState = match v.get("objects") {
        Some(o) => {
            let o: FactorsObj =
                serde_json::from_value(o.get("factors").cloned().unwrap_or_default())?;
            FactorsState {
                speed: o.speed,
                flow: o.flow,
            }
        }
        None => serde_json::from_value(v.clone())?,
    };
    let x = if word == "speed" { f.speed } else { f.flow };
    Ok(format!("{word} {x} %"))
}

/// `gcode offset X:.. Y:.. Z:..`.
fn offset_text(u: GcodeOffsetState) -> String {
    format!("gcode offset X:{:.4} Y:{:.4} Z:{:.4}", u.x, u.y, u.z)
}

/// `offset` arguments: `z+0.02`, `z-0.02` (adjust) or `z=0.1` (set), one
/// form per call, each axis once; none: `None` (show).
fn parse_offset<S: AsRef<str>>(rest: &[S]) -> Result<Option<Call>, String> {
    const USAGE: &str = "offset [z+MM | z-MM | z=MM] (x, y, z; all adjust or all set)";
    if rest.is_empty() {
        return Ok(None);
    }
    let mut p = GcodeOffsetParams::default();
    let mut set = None;
    for a in rest {
        let a = a.as_ref();
        let mut ch = a.chars();
        let axis = ch.next().map(|c| c.to_ascii_lowercase());
        let tail = ch.as_str();
        let (is_set, num) = match tail.strip_prefix('=') {
            Some(n) => (true, n),
            None if tail.starts_with('+') || tail.starts_with('-') => (false, tail),
            None => return Err(format!("`{a}`: {USAGE}")),
        };
        if set.is_some_and(|s| s != is_set) {
            return Err(format!(
                "`{a}`: give all axes as adjust (z+MM) or all as set (z=MM)"
            ));
        }
        set = Some(is_set);
        let v = num
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("`{a}`: not a distance in mm ({USAGE})"))?;
        let slot = match axis {
            Some('x') => &mut p.x,
            Some('y') => &mut p.y,
            Some('z') => &mut p.z,
            _ => return Err(format!("`{a}`: the axis is x, y or z ({USAGE})")),
        };
        if slot.is_some() {
            return Err(format!("`{a}`: axis given twice"));
        }
        *slot = Some(v);
    }
    Ok(Some(if set == Some(true) {
        Call::GcodeOffsetSet(p)
    } else {
        Call::GcodeOffsetAdjust(p)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap_or_default();
        d
    }

    /// TUI stage 2 review finding 5: only a regular file is uploaded; a
    /// FIFO (never opened: the open would block with no writer), a
    /// directory, a device are refused with what they are, before any
    /// connection.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn only_a_regular_file_is_an_upload_source() {
        let d = scratch("src");
        let file = d.join("a.gcode");
        std::fs::write(&file, "G28\n").unwrap();
        let (_, len) = open_upload_source(&file).unwrap();
        assert_eq!(len, 4);
        let fifo = d.join("fifo.gcode");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        for (p, what) in [
            (fifo.as_path(), "a FIFO, not a regular file"),
            (d.as_path(), "a directory, not a regular file"),
            (Path::new("/dev/zero"), "a device, not a regular file"),
            (Path::new("/nonexistent/x"), "No such file"),
        ] {
            let e = open_upload_source(p).unwrap_err();
            assert!(e.msg.contains(what), "{p:?}: {}", e.msg);
        }
        // `upload` refuses it before it connects (no daemon at this
        // address: the refusal is the file's).
        let e = upload_progress(
            fifo.to_str().unwrap(),
            None,
            "127.0.0.1:9",
            None,
            &mut std::io::sink(),
            &mut |_, _| Ok(()),
        )
        .unwrap_err();
        assert!(e.msg.contains("a FIFO"), "{}", e.msg);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The first tick comes once connected, before anything is written:
    /// a stop seen there sends nothing (the TUI's `x` before the first
    /// byte). The listener never answers (bound, never accepted).
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_stop_at_the_first_tick_sends_nothing() {
        use std::io::Read as _;
        let d = scratch("tick0");
        let file = d.join("a.gcode");
        std::fs::write(&file, vec![b'G'; 100_000]).unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let mut ticks = Vec::new();
        let e = upload_progress(
            file.to_str().unwrap(),
            None,
            &addr,
            None,
            &mut std::io::sink(),
            &mut |sent, total| {
                ticks.push((sent, total));
                Err(Fail::failed("stopped"))
            },
        )
        .unwrap_err();
        assert_eq!(e.msg, "stopped");
        assert_eq!(ticks, vec![(0, 100_000)]);
        let (mut c, _) = l.accept().unwrap();
        let mut got = Vec::new();
        c.read_to_end(&mut got).unwrap();
        assert!(got.is_empty(), "{} bytes", got.len());
        let _ = std::fs::remove_dir_all(d);
    }

    /// `--token-file`: the first line, blanks around it dropped; an empty
    /// one refused; the error never shows the content.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn the_token_file_gives_its_first_line() {
        let d = scratch("tok");
        let f = d.join("token");
        std::fs::write(&f, "  s3cret-pass \nsecond line\n").unwrap();
        assert_eq!(token_file(&f).unwrap(), "s3cret-pass");
        std::fs::write(&f, "\nsecret-on-line-2\n").unwrap();
        let e = token_file(&f).unwrap_err();
        assert!(e.msg.contains("first line is empty"), "{}", e.msg);
        assert!(!e.msg.contains("secret"), "{}", e.msg);
        assert!(token_file(&d.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    /// K-889, K-920: `upload --token` sends `Authorization: Bearer`, a
    /// password hashed, a 64-hex token unchanged.
    #[test]
    #[allow(clippy::disallowed_methods, clippy::unwrap_used)] // a real socket's helper thread
    fn upload_sends_the_token_or_the_password_s_credential() {
        use std::io::{BufRead, BufReader, Read};
        let dir = std::env::temp_dir().join(format!("kiseki-cli-upload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.gcode");
        std::fs::write(&f, "G28\n").unwrap();
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for (given, want) in [
            ("kiseki", kiseki_api::password_credential("kiseki")),
            (token, token.to_string()),
        ] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = l.local_addr().unwrap().to_string();
            let j = std::thread::spawn(move || {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut auth = None;
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Authorization: Bearer ") {
                        auth = Some(v.to_string());
                    }
                    if let Some(v) = line.strip_prefix("Content-Length: ") {
                        len = v.parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let b = r#"{"name":"a.gcode","size":4,"replaced":false}"#;
                let mut s = s;
                write!(
                    s,
                    "HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{b}",
                    b.len()
                )
                .unwrap();
                auth
            });
            let mut out = Vec::new();
            let u = upload(
                f.to_str().unwrap(),
                None,
                &addr,
                Some(given),
                &mut out,
                &mut || Ok(()),
            )
            .unwrap();
            assert_eq!(u.name, "a.gcode");
            assert_eq!(j.join().unwrap().as_deref(), Some(want.as_str()), "{given}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit finding 18: one-shot output is escaped line by line, newlines
    /// kept, a partial last line written at the drop.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn one_shot_output_escapes_control_characters() {
        let mut v = Vec::new();
        {
            let mut e = Escaped::new(&mut v);
            write!(e, "ok \u{1b}[2J\nline \u{9b}31m").unwrap();
            write!(e, " end").unwrap();
        }
        assert_eq!(
            String::from_utf8(v).unwrap(),
            "ok \\x1b[2J\nline \\x9b31m end"
        );
    }

    /// Every command of the clap definition is a word the console and its
    /// completion accept (`COMMANDS`), and the other way round (ksk-bc92:
    /// `resonance` was in the usage and in `command()`, but not in
    /// `COMMANDS`, so the console sent the line as G-code). `sleep` and
    /// `quit` are the console's own; `help` is clap's.
    #[test]
    fn the_commands_and_the_command_list_agree() {
        use clap::CommandFactory as _;
        let named: std::collections::BTreeSet<String> = crate::cli::Line::command()
            .get_subcommands()
            .map(|c| c.get_name().to_string())
            .chain(["help", "sleep", "quit"].map(String::from))
            .collect();
        let listed: std::collections::BTreeSet<String> =
            COMMANDS.iter().map(|w| (*w).to_string()).collect();
        assert_eq!(named, listed);
    }

    #[test]
    fn the_command_line_definitions_are_consistent() {
        use clap::CommandFactory as _;
        crate::cli::Cli::command().debug_assert();
        crate::cli::Line::command().debug_assert();
    }

    #[test]
    fn config_knows_the_one_word_commands() {
        // A macro named like one of these gets a load warning
        // (`kiseki_config::macros::CLIENT_WORDS`).
        for c in COMMANDS {
            if !c.contains('-') {
                assert!(
                    kiseki_config::macros::CLIENT_WORDS.contains(&c),
                    "{c} missing from kiseki_config::macros::CLIENT_WORDS"
                );
            }
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    #[allow(clippy::panic)]
    fn offset_arguments() {
        assert_eq!(parse_offset::<&str>(&[]).unwrap(), None);
        let Some(Call::GcodeOffsetAdjust(p)) = parse_offset(&["z+0.02", "X-1"]).unwrap() else {
            panic!("adjust expected");
        };
        assert_eq!((p.x, p.y, p.z), (Some(-1.0), None, Some(0.02)));
        let Some(Call::GcodeOffsetSet(p)) = parse_offset(&["z=0.1", "y=-0.5"]).unwrap() else {
            panic!("set expected");
        };
        assert_eq!((p.x, p.y, p.z), (None, Some(-0.5), Some(0.1)));
        for bad in [
            &["z"][..],
            &["z0.1"],
            &["e+1"],
            &["z+a"],
            &["z+1", "z+2"],
            &["z+1", "x=2"],
            &["z=nan"],
            &[""],
        ] {
            assert!(parse_offset(bad).is_err(), "{bad:?}");
        }
    }

    /// A resonance command as the daemon's advice prints it.
    #[test]
    #[allow(clippy::unwrap_used, clippy::panic)]
    fn resonance_glide_arguments() {
        use crate::cli::{Cmd, Line, ResonanceCmd};
        use clap::Parser as _;
        let line = "resonance measure x --accel-per-hz 150 --glide-distance 0 --glide-accel 1250 --from 20";
        match Line::try_parse_from(line.split(' ')).map(|l| l.cmd) {
            Ok(Cmd::Resonance {
                what: ResonanceCmd::Measure(w),
            }) => {
                assert_eq!((w.glide_distance, w.glide_accel), (Some(0.0), Some(1250.0)));
                assert_eq!((w.accel_per_hz, w.from), (Some(150.0), Some(20.0)));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::panic)]
    fn model_watch_arguments() {
        use crate::cli::{Cmd, Line, ModelCmd};
        use clap::Parser as _;
        let watch = |w: &[&str]| {
            let mut v = vec!["model", "watch"];
            v.extend_from_slice(w);
            match Line::try_parse_from(v).map(|l| l.cmd) {
                Ok(Cmd::Model {
                    what: ModelCmd::Watch { count, select },
                }) => Ok((count, select)),
                Ok(other) => panic!("{other:?}"),
                Err(e) => Err(e),
            }
        };
        // `--count` before or after the selection.
        let (c, s) = watch(&["--count", "2", "heaters.bed:temp"]).unwrap();
        assert_eq!((c, s), (Some(2), vec!["heaters.bed:temp".to_string()]));
        let (c, s) = watch(&["heaters.bed:temp", "daemon", "--count", "1"]).unwrap();
        assert_eq!(
            (c, s),
            (Some(1), vec!["heaters.bed:temp".into(), "daemon".into()])
        );
        let (c, s) = watch(&["heaters.bed"]).unwrap();
        assert_eq!((c, s), (None, vec!["heaters.bed".to_string()]));
        // Unknown options and a missing or non-number count are usage errors.
        for bad in [
            &["--bogus"][..],
            &["heaters.bed", "--count"][..],
            &["heaters.bed", "--count", "z"][..],
        ] {
            assert!(watch(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn force_move_arguments() {
        let p = parse_force_move(&["z=-120", "X=5"]).unwrap();
        assert_eq!((p.x, p.y, p.z), (Some(5.0), None, Some(-120.0)));
        assert_eq!(p.speed, None);
        let p = parse_force_move(&["stepper=z1", "distance=-0.5"]).unwrap();
        assert_eq!((p.stepper.as_deref(), p.distance), (Some("z1"), Some(-0.5)));
        let p = parse_force_move(&["z=-1", "SPEED=2.5"]).unwrap();
        assert_eq!(p.speed, Some(2.5));
        for bad in [
            &[][..],
            &["z"],
            &["z=a"],
            &["e=1"],
            &["z=1", "z=2"],
            &["z=inf"],
            &["z=1", "speed=0"],
            &["z=1", "speed=-3"],
            &["z=1", "speed=nan"],
            &["z=1", "speed=1", "speed=2"],
            &["speed=5"],
            &["stepper=z1"],
            &["distance=1"],
            &["stepper=z1", "distance=1", "z=1"],
            &["stepper=", "distance=1"],
            &["stepper=z1", "stepper=z2", "distance=1"],
        ] {
            assert!(parse_force_move(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn status_and_temps_take_only_verbose() {
        use crate::cli::{Cmd, Line, Verbose};
        use clap::Parser as _;
        let v = |w: &[&str]| Line::try_parse_from(w).map(|l| l.cmd);
        let verbose = |on| Verbose { verbose: on };
        assert_eq!(v(&["status"]).ok(), Some(Cmd::Status(verbose(false))));
        assert_eq!(
            v(&["status", "--verbose"]).ok(),
            Some(Cmd::Status(verbose(true)))
        );
        assert_eq!(v(&["temps", "-v"]).ok(), Some(Cmd::Temps(verbose(true))));
        assert!(v(&["status", "--all"]).is_err());
        assert!(v(&["status", "-v", "-v"]).is_err());
        assert!(v(&["status", "x"]).is_err());
    }

    #[test]
    fn names_are_percent_encoded() {
        assert_eq!(encode_name("a b/c.gcode"), "a%20b%2Fc.gcode");
        assert_eq!(encode_name("Benchy_v2-x.gcode"), "Benchy_v2-x.gcode");
    }

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| (*x).to_string()).collect()
    }

    /// Review finding 8 of slice 6: `--help` and `-h` print the usage, no
    /// error (no daemon needed).
    #[test]
    #[allow(clippy::unwrap_used)]
    fn help_flags_print_the_usage() {
        for h in ["help", "--help", "-h"] {
            let mut out = Vec::new();
            let code = main(&s(&["--socket", "/nonexistent/kiseki.sock", h]), &mut out).unwrap();
            assert_eq!(code, EXIT_OK, "{h}");
            let text = String::from_utf8(out).unwrap();
            assert!(
                text.contains("Usage: ks") && text.contains("force-move"),
                "{h}: {text}"
            );
        }
    }

    /// The console's `help` lists no word the console refuses.
    #[test]
    fn console_help_hides_what_the_console_refuses() {
        let h = console_help();
        assert!(h.contains("force-move") && h.contains("status"), "{h}");
        for w in ["console", "tui", "monitor", "help"] {
            assert!(
                !h.lines().any(|l| l.split_whitespace().next() == Some(w)),
                "{w} listed: {h}"
            );
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn arguments_socket_and_daemon() {
        use crate::cli::{Cli, Cmd};
        use clap::Parser as _;
        let p = |a: &[&str]| Cli::try_parse_from(std::iter::once(&"ks").chain(a));
        let c = p(&["--socket", "/x.sock", "gcode", "G28"]).unwrap();
        assert_eq!(c.socket, Some(std::path::PathBuf::from("/x.sock")));
        assert_eq!(c.cmd, Cmd::Gcode { line: s(&["G28"]) });
        let c = p(&["--socket=/y", "status"]).unwrap();
        assert_eq!(c.socket, Some(std::path::PathBuf::from("/y")));
        // A G-code line keeps its words, dashes included.
        let c = p(&["gcode", "G1", "X-5", "-", "--x"]).unwrap();
        assert_eq!(
            c.cmd,
            Cmd::Gcode {
                line: s(&["G1", "X-5", "-", "--x"])
            }
        );
        let mut out = Vec::new();
        let e = main(&s(&["--daemon", "/x", "status"]), &mut out).unwrap_err();
        assert_eq!(e.code, EXIT_USAGE);
        assert!(e.msg.contains("drop --daemon"), "{e}");
        for bad in [
            &["--socket"][..],
            &["--socket", "/x"],
            &["status", "--socket", "/x"],
        ] {
            let e = main(&s(bad), &mut out).unwrap_err();
            assert_eq!(e.code, EXIT_USAGE, "{bad:?}");
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn unknown_words_and_no_daemon_exit_codes() {
        let mut out = Vec::new();
        let e = main(&s(&["--socket", "/nonexistent/k.sock", "dance"]), &mut out);
        assert_eq!(e.map_err(|e| e.code), Err(EXIT_USAGE));
        let e = main(&s(&["--socket", "/nonexistent/k.sock", "status"]), &mut out);
        let e = e.unwrap_err();
        assert_eq!(e.code, EXIT_NO_DAEMON);
        assert!(e.msg.contains("is ks-printer running?"), "{e}");
    }

    fn factor(word: &str, arg: &str) -> Result<Call, String> {
        parse_factor(word, &[arg])
    }

    fn factor_of(c: Call) -> Option<f64> {
        match c {
            Call::FactorsSet(p) => p.speed.or(p.flow),
            _ => None,
        }
    }

    /// `speed`/`flow`: a bare number is percent, a bare value below 10 is
    /// refused with a hint, `N%` is always accepted.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn factor_words_parse() {
        for w in ["speed", "flow"] {
            assert_eq!(factor(w, "120").ok().and_then(factor_of), Some(120.0));
            assert_eq!(factor(w, "120%").ok().and_then(factor_of), Some(120.0));
            assert_eq!(factor(w, "10").ok().and_then(factor_of), Some(10.0));
            assert_eq!(factor(w, "1.2%").ok().and_then(factor_of), Some(1.2));
            assert_eq!(factor(w, "1%").ok().and_then(factor_of), Some(1.0));
            assert_eq!(factor(w, "1000").ok().and_then(factor_of), Some(1000.0));
            let e = factor(w, "1.2").unwrap_err();
            assert!(
                e.contains("did you mean 120 %") && e.contains("1.2%"),
                "{e}"
            );
            assert!(factor(w, "5").unwrap_err().contains("500 %"));
            for bad in [
                "0", "0%", "0.5", "1001", "-5", "-0", "NaN", "inf", "-inf", "%", "5%%", "", "abc",
                "1e4",
            ] {
                assert!(factor(w, bad).is_err(), "{w} {bad}");
            }
            assert_eq!(factor(w, "1e2").ok().and_then(factor_of), Some(100.0));
            assert_eq!(factor(w, "+120").ok().and_then(factor_of), Some(120.0));
            assert!(parse_factor(w, &["1", "2"]).is_err());
            assert!(matches!(parse_factor(w, &[]), Ok(Call::ObjectsGet(_))));
        }
        assert_eq!(
            factor_of(parse_factor("flow", &["95"]).unwrap()),
            Some(95.0)
        );
    }

    fn fan_duty(arg: &str) -> Result<f64, String> {
        match parse_fan(&["set", "part", arg])? {
            Call::FanSet(p) => Ok(p.duty),
            _ => Err("not a fan call".into()),
        }
    }

    /// `fan set`: 0..1 or `N%`, nothing else.
    #[test]
    fn fan_duty_parses() {
        assert_eq!(fan_duty("0"), Ok(0.0));
        assert_eq!(fan_duty("1"), Ok(1.0));
        assert_eq!(fan_duty("0.25"), Ok(0.25));
        assert_eq!(fan_duty("50%"), Ok(0.5));
        assert_eq!(fan_duty("100%"), Ok(1.0));
        assert_eq!(fan_duty("1%"), Ok(0.01));
        assert_eq!(fan_duty("-0"), Ok(0.0));
        for bad in [
            "1.5", "101%", "-0.1", "-5%", "NaN", "inf", "%", "5%%", "", "x",
        ] {
            assert!(fan_duty(bad).is_err(), "{bad}");
        }
        assert!(parse_fan(&["set", "part"]).is_err());
        assert!(parse_fan(&["part", "1"]).is_err());
    }

    /// `heater set|off`: a finite target of 0 or more.
    #[test]
    fn heater_target_parses() {
        let t = |a: &[&str]| match parse_heater(a) {
            Ok(Call::HeaterSetTarget(p)) => Ok(p.target),
            Ok(_) => Err("other call".to_string()),
            Err(e) => Err(e),
        };
        assert_eq!(t(&["set", "hotend", "210"]), Ok(210.0));
        assert_eq!(t(&["set", "hotend", "0"]), Ok(0.0));
        assert_eq!(t(&["off", "hotend"]), Ok(0.0));
        for bad in ["-5", "NaN", "inf", "", "x"] {
            assert!(t(&["set", "hotend", bad]).is_err(), "{bad}");
        }
        assert!(t(&["set", "hotend"]).is_err());
        assert!(t(&["off"]).is_err());
        assert!(t(&[]).is_err());
    }

    /// Which words go at once and which wait their turn.
    #[test]
    fn immediate_action_words() {
        for l in [
            "heater set hotend 1",
            "heater off hotend",
            "fan set part 1",
            "speed",
            "speed 120",
            "flow 95%",
            "estop",
            "M112",
            "m112 ; now",
            "gcode M112",
        ] {
            assert!(is_immediate(l), "{l}");
        }
        for l in [
            "heater",
            "heater calibrate hotend",
            "fan",
            "fan on",
            "G4 S1",
            "",
        ] {
            assert!(!is_immediate(l), "{l}");
        }
        assert_eq!(
            immediate_line("N3 M112*7"),
            Some(Ok(("estop".into(), Call::Estop)))
        );
        // Malformed immediate lines are an error at once, not queued.
        for l in ["heater set hotend", "speed a b", "fan set part banana"] {
            assert!(matches!(immediate_line(l), Some(Err(_))), "{l}");
        }
    }
}
