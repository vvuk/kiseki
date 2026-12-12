// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli [--socket SOCK] COMMAND`: the client of a running
//! `kiseki-printer` over its Unix socket (`docs/binaries-proposal.md`
//! section 6; one JSON message per line, types in `kiseki-api`).
//!
//! ```text
//! kiseki-cli [--socket SOCK] COMMAND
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
//!   heater calibrate H T [FAN]   identify a heater's model (progress shown live)
//!   resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel MM/S2] [--accel NAME]
//!                                pre-flight (moves nothing) or measure one axis's
//!                                resonances with the accelerometer (progress shown live)
//!   resonance last [X|Y] | resonance apply X|Y [zv|mzv|zvd]
//!                                the last results; set a shaper of one now (until restart)
//!   accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]
//!                                record an accelerometer at rest (moves nothing):
//!                                summary, timing fit, clock models; FILE gets
//!                                every sample and read as CSV
//!   probe-at X Y                 measure the bed at one point (Z probe)
//!   offset [z+MM|z-MM ...|z=MM ...]  live G-code offset: adjust or set
//!                                (several axes, all one form); none: show
//!   eddy status|start|accept|abort
//!   console                      interactive session (`console.rs`)
//! ```
//!
//! `SOCK` defaults to `$XDG_RUNTIME_DIR/kiseki.sock`. Exit codes: 0 ok, 1
//! the daemon answered with an error (refused, failed line, fault, a job
//! `failed`), 2 the followed job was cancelled, 3 no daemon (cannot
//! connect, or the connection was lost), 64 usage.

use kiseki_api::objects::{
    GcodeOffsetObj, Mirror, ObjectsGetParams, ObjectsGetResult, ObjectsListResult,
    ObjectsSubscribeParams, Selection,
};
use kiseki_api::{
    AbortEffect, AbortResult, Ack, ApiError, BatchResult, Call, EddyAbortResult, EddyAcceptParams,
    EddyAcceptResult, EddyStartResult, EddyStatusResult, EndstopsResult, EstopResult,
    ExcludeObjectParams, FilesDeleteParams, FilesDeleteResult, FilesResult, ForceMoveParams,
    GcodeBatchParams, GcodeOffsetParams, GcodeOffsetState, GcodeRunParams, HeaterCalibrateParams,
    HeaterCalibrateResult, HeaterHold, Hello, HomeParams, JobObjectsResult, JobStartParams,
    JobStartResult, JobStatus, LogGetParams, LogResult, MeshGetResult, Notification, OutputResult,
    ProbeAtParams, ProbeAtResult, QueueClearResult, ReloadOutcome, ReloadResult, Response,
    ServerMessage, SkipDwellResult, StateDoc, Topic, TopicsParams, UploadResult, text,
};
use kiseki_time::Clock;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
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
}

impl SocketTransport {
    /// Connect.
    pub fn connect(path: &Path) -> Res<SocketTransport> {
        let s = UnixStream::connect(path).map_err(|e| {
            Fail::no_daemon(format!(
                "{}: {e} (is kiseki-printer running? its socket: --socket PATH)",
                path.display()
            ))
        })?;
        Ok(SocketTransport {
            w: s.try_clone()?,
            r: BufReader::new(s),
            next: 1,
            buf: Vec::new(),
        })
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
        self.w.write_all(line.as_bytes()).map_err(lost)?;
        Ok(id)
    }

    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>> {
        self.r
            .get_ref()
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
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
pub const COMMANDS: [&str; 40] = [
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

/// The usage text.
pub const USAGE: &str = "usage: kiseki-cli [--socket SOCK] COMMAND
  status [--verbose] | temps [--verbose] | endstops | mesh [show|calibrate|clear] | log [--after SEQ] [--limit N]
  gcode LINE... | batch FILE|- [--stats] | home [x] [y] [z]
  force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]
  enable | disable | recover | reconnect | estop | abort | skip-dwell | clear-queue | reload
  files | upload LOCAL [NAME] [--http ADDR:PORT] | delete NAME
  print NAME [--no-wait] | print --run MACRO [KEY=VALUE]... | pause | resume | cancel
  objects | exclude NAME        the running job's labelled objects; cancel one (a unique prefix of its name)
  heater calibrate H T [FAN] | probe-at X Y | eddy status|start|accept|abort
  resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel MM/S2] [--accel NAME]
  resonance last [X|Y] | resonance apply X|Y [zv|mzv|zvd]   (apply: run time only, not in the config)
  accel record NAME [--rate HZ] [--range G] [--seconds S] [FILE]   (at rest, moves nothing; FILE: CSV of the samples and reads)
  model list | model get [SELECT]... | model watch [--count N] [SELECT]...
                               (the object model as JSON; SELECT is ID or ID:FIELD,FIELD; none: every object)
  offset [z+MM | z-MM | z=MM ...]   live G-code offset (none: show it)
  console                      interactive session (line editing on a terminal)
  tui                          full-screen session: status panel, log, input line
  monitor [--plain] [--record FILE[.gz]] [--url [ws://]HOST:PORT] [--token-file FILE]
                               (the telemetry monitor over the daemon's TCP port, default 127.0.0.1:8780)
SOCK defaults to $XDG_RUNTIME_DIR/kiseki.sock. Device-level commands: kiseki-device.";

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
        other => vec![format!("{other} requested")],
    })
}

/// The socket and the command words from the arguments (`--socket SOCK`
/// before the command).
pub fn parse_args(args: &[String]) -> Res<(PathBuf, Vec<String>)> {
    let mut sock = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--daemon" => {
                return Err(Fail::usage(
                    "kiseki-cli is the daemon client; drop --daemon (the socket is --socket SOCK)",
                ));
            }
            "--socket" => {
                let p = args
                    .get(i + 1)
                    .ok_or_else(|| Fail::usage("--socket SOCK"))?;
                sock = Some(PathBuf::from(p));
                i += 2;
            }
            a if a.starts_with("--socket=") => {
                sock = Some(PathBuf::from(&a["--socket=".len()..]));
                i += 1;
            }
            _ => break,
        }
    }
    let rest = args[i..].to_vec();
    if rest.is_empty() {
        return Err(Fail::usage(USAGE));
    }
    let sock = match sock {
        Some(s) => s,
        None => kiseki_api::default_socket().ok_or_else(|| {
            Fail::usage(format!("{}: --socket SOCK", kiseki_api::NO_DEFAULT_SOCKET))
        })?,
    };
    Ok((sock, rest))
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
    let mut out = Escaped::new(out);
    let out: &mut dyn Write = &mut out;
    let (sock, rest) = parse_args(args)?;
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words[0] {
        // Over the TCP port, not the socket.
        "upload" => upload(&words[1..], out).map(|_| EXIT_OK),
        "help" | "--help" | "-h" => {
            writeln!(out, "{USAGE}")?;
            Ok(EXIT_OK)
        }
        "console" => crate::console::main(&sock),
        "tui" => crate::tui::main(&sock),
        // Over the TCP port, not the socket.
        "monitor" => crate::monitor_cmd::main(&words[1..]),
        w if !COMMANDS.contains(&w) || matches!(w, "sleep" | "quit") => {
            Err(Fail::usage(format!("unknown command `{w}`\n{USAGE}")))
        }
        _ => {
            let mut c = Conn::open(&sock)?;
            command(&mut c, &words, out, false)
        }
    }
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

/// The usage of `model`.
const MODEL_USAGE: &str = "model list | model get [SELECT]... | model watch [--count N] [SELECT]... (SELECT: ID or ID:FIELD,FIELD)";

/// `model watch` arguments: `--count N` anywhere, then the selection.
fn parse_watch<'a>(args: &[&'a str]) -> Result<(Option<u64>, Vec<&'a str>), String> {
    let mut count = None;
    let mut sel = Vec::new();
    let mut it = args.iter().copied();
    while let Some(a) = it.next() {
        if a == "--count" {
            let n = it.next().ok_or("--count N")?;
            count = Some(
                n.parse::<u64>()
                    .map_err(|_| format!("--count {n}: not a number"))?,
            );
        } else if a.starts_with("--") {
            return Err(format!("`{a}`: unknown option\n{MODEL_USAGE}"));
        } else {
            sel.push(a);
        }
    }
    Ok((count, sel))
}

/// `model` arguments into a selection: `ID` (every field) or
/// `ID:FIELD,FIELD`; none is every object.
pub fn parse_select(args: &[&str]) -> Result<Selection, String> {
    if args.is_empty() {
        return Ok(every_object());
    }
    let mut sel = Selection::new();
    for a in args {
        let (id, fields) = match a.split_once(':') {
            None => (*a, None),
            Some((id, f)) => {
                let fields: Vec<String> = f.split(',').map(str::to_string).collect();
                if fields.iter().any(String::is_empty) {
                    return Err(format!("`{a}`: an empty field path\n{MODEL_USAGE}"));
                }
                (id, Some(fields))
            }
        };
        if id.is_empty() {
            return Err(format!("`{a}`: no object id\n{MODEL_USAGE}"));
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
fn model(c: &mut Conn, rest: &[&str], out: &mut dyn Write, console: bool) -> Res {
    match rest {
        ["list"] => {
            let r: ObjectsListResult = c.call(&Call::ObjectsList, |_| {})?;
            writeln!(out, "generation {}", r.generation)?;
            for e in &r.objects {
                writeln!(out, "{} {}", e.id, e.kind.name())?;
            }
        }
        ["get", sel @ ..] => {
            let select = parse_select(sel).map_err(Fail::usage)?;
            let r = objects_get(c, select)?;
            writeln!(out, "{}", serde_json::to_string_pretty(&r)?)?;
        }
        ["watch", args @ ..] => {
            if console {
                return Err(Fail::usage(
                    "model watch runs until interrupted: run it outside the console",
                ));
            }
            let (count, sel) = parse_watch(args).map_err(Fail::usage)?;
            let select = parse_select(&sel).map_err(Fail::usage)?;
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
        _ => return Err(Fail::usage(MODEL_USAGE)),
    }
    Ok(())
}

const RESONANCE_USAGE: &str = "resonance check|measure X|Y [--from HZ] [--to HZ] [--max-accel MM/S2] [--accel NAME] | resonance last [X|Y] | resonance apply X|Y [zv|mzv|zvd]";

/// `resonance ...`: the accelerometer measurement (`docs/user/`, "Measuring
/// resonances").
fn resonance(c: &mut Conn, rest: &[&str], out: &mut dyn Write) -> Res<()> {
    let ignore = |_: Notification| {};
    let axis = |a: &str| -> Res<String> {
        match a.to_ascii_lowercase().as_str() {
            v @ ("x" | "y") => Ok(v.to_string()),
            _ => Err(Fail::usage(format!("`{a}`: the axis is X or Y"))),
        }
    };
    match rest {
        [cmd @ ("check" | "measure"), a, opts @ ..] => {
            let mut p = kiseki_api::ResonanceParams {
                axis: axis(a)?,
                ..kiseki_api::ResonanceParams::default()
            };
            let mut it = opts.iter();
            while let Some(k) = it.next() {
                let v = it
                    .next()
                    .ok_or_else(|| Fail::usage(format!("{k} needs a value")))?;
                let num = || {
                    v.parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .ok_or_else(|| Fail::usage(format!("{k}: `{v}` is not a number")))
                };
                match *k {
                    "--from" => p.f_min = Some(num()?),
                    "--to" => p.f_max = Some(num()?),
                    "--max-accel" => p.max_accel = Some(num()?),
                    "--accel" => p.accel = Some(v.to_string()),
                    _ => return Err(Fail::usage(RESONANCE_USAGE)),
                }
            }
            if *cmd == "check" {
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
        ["last", sel @ ..] => {
            let only = match sel {
                [] => None,
                [a] => Some(axis(a)?),
                _ => return Err(Fail::usage(RESONANCE_USAGE)),
            };
            let r: kiseki_api::ResonanceLastResult = c.call(&Call::ResonanceLast, ignore)?;
            for (name, a) in [("x", &r.x), ("y", &r.y)] {
                if only.as_deref().is_some_and(|o| o != name) {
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
                }
            }
        }
        ["apply", a, kind @ ..] => {
            let shaper = match kind {
                [] => None,
                [k] => Some(k.to_ascii_lowercase()),
                _ => return Err(Fail::usage(RESONANCE_USAGE)),
            };
            let r: kiseki_api::ResonanceApplyResult = c.call(
                &Call::ResonanceApply(kiseki_api::ResonanceApplyParams {
                    axis: axis(a)?,
                    shaper,
                }),
                ignore,
            )?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        _ => return Err(Fail::usage(RESONANCE_USAGE)),
    }
    Ok(())
}

const ACCEL_USAGE: &str =
    "accel record NAME [--rate 800|1600|3200] [--range 2|4|8|16] [--seconds S] [FILE]";

/// `accel record ...`: a raw recording of an accelerometer at rest
/// (`accel.record`), its rows fetched by `accel.data` into FILE as CSV
/// (`docs/user/`, "kiseki-cli").
fn accel(c: &mut Conn, rest: &[&str], out: &mut dyn Write) -> Res<()> {
    let ["record", name, opts @ ..] = rest else {
        return Err(Fail::usage(ACCEL_USAGE));
    };
    let mut p = kiseki_api::AccelRecordParams {
        accel: (*name).to_string(),
        rate: 1600,
        range: 16,
        seconds: 10.0,
    };
    let mut file = None;
    let mut it = opts.iter();
    while let Some(k) = it.next() {
        if !k.starts_with("--") {
            if file.replace(*k).is_some() {
                return Err(Fail::usage(ACCEL_USAGE));
            }
            continue;
        }
        let v = it
            .next()
            .ok_or_else(|| Fail::usage(format!("{k} needs a value")))?;
        let bad = || Fail::usage(format!("{k}: `{v}` is not a number"));
        match *k {
            // A number too big for the field is refused naming the values
            // allowed; the machine checks the rest.
            "--rate" => {
                let n: u32 = v.parse().map_err(|_| bad())?;
                p.rate = u16::try_from(n)
                    .map_err(|_| Fail::usage(format!("--rate {n}: give 800, 1600 or 3200")))?;
            }
            "--range" => {
                let n: u32 = v.parse().map_err(|_| bad())?;
                p.range = u8::try_from(n)
                    .map_err(|_| Fail::usage(format!("--range {n}: give 2, 4, 8 or 16")))?;
            }
            "--seconds" => {
                p.seconds = v
                    .parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite())
                    .ok_or_else(bad)?;
            }
            _ => return Err(Fail::usage(ACCEL_USAGE)),
        }
    }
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
/// per read that emptied the FIFO (index of the newest sample, device tick
/// of the read, ticks above its stretch's line, 1 if left out as late).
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
/// follow the job; `batch -` is refused).
pub fn command(c: &mut Conn, words: &[&str], out: &mut dyn Write, console: bool) -> Res<u8> {
    let Some((cmd, rest)) = words.split_first() else {
        return Err(Fail::usage(USAGE));
    };
    let ignore = |_: Notification| {};
    match *cmd {
        "status" => {
            let verbose = verbose_flag(rest, "status [--verbose]")?;
            let d = state_now(c)?;
            write!(out, "{}", text::status_text(&c.hello.printer, &d))?;
            if verbose {
                write!(out, "{}", text::temps_detail_text(&d))?;
                write!(out, "{}", text::diagnostics_text(&d))?;
            }
        }
        "temps" => {
            let verbose = verbose_flag(rest, "temps [--verbose]")?;
            let d = state_now(c)?;
            write!(out, "{}", text::temps_text(&d))?;
            if verbose {
                write!(out, "{}", text::temps_detail_text(&d))?;
            }
        }
        "endstops" => {
            let r: EndstopsResult = call_live(c, &Call::MachineEndstops, out)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        "mesh" => match rest {
            [] | ["show"] => {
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
            ["calibrate"] => gcode(c, "BED_MESH_CALIBRATE", out)?,
            ["clear"] => gcode(c, "BED_MESH_CLEAR", out)?,
            _ => return Err(Fail::usage("mesh [show | calibrate | clear]")),
        },
        "gcode" => {
            if rest.is_empty() {
                return Err(Fail::usage("gcode LINE"));
            }
            gcode(c, &rest.join(" "), out)?;
        }
        "batch" => return batch(c, rest, out, console),
        "home" => {
            let axes = rest.iter().map(|a| a.to_lowercase()).collect();
            let o = call_live(c, &Call::MachineHome(HomeParams { axes }), out)?;
            output(out, o)?;
        }
        "force-move" => {
            let p = parse_force_move(rest).map_err(Fail::usage)?;
            let o = call_live(c, &Call::MachineForceMove(p), out)?;
            output(out, o)?;
        }
        "enable" => output(out, c.call(&Call::MachineEnable, ignore)?)?,
        "disable" => output(out, c.call(&Call::MachineDisable, ignore)?)?,
        "recover" => output(out, c.call(&Call::MachineRecover, ignore)?)?,
        // End the session (motors released, heaters off) and bring the
        // devices up again: after a lost link.
        "reconnect" => output(out, c.call(&Call::SessionReconnect, ignore)?)?,
        "files" => {
            let f: FilesResult = c.call(&Call::FilesList, ignore)?;
            writeln!(out, "{}", f.dir)?;
            for x in &f.files {
                writeln!(out, "  {:>10}  {}", x.size, x.name)?;
            }
        }
        "upload" => {
            upload(rest, out)?;
        }
        "delete" => {
            let [name] = rest else {
                return Err(Fail::usage(
                    "delete NAME (a file in the daemon's G-code directory: `files`)",
                ));
            };
            let r: FilesDeleteResult = c.call(
                &Call::FilesDelete(FilesDeleteParams {
                    name: (*name).into(),
                }),
                ignore,
            )?;
            writeln!(out, "deleted {}", r.name)?;
        }
        "print" => {
            let wait = !console && !rest.contains(&"--no-wait");
            // `print --run MACRO KEY=VALUE...`: one macro call is the job.
            if let Some(i) = rest.iter().position(|a| *a == "--run") {
                let call: Vec<&str> = rest[i + 1..]
                    .iter()
                    .copied()
                    .filter(|a| *a != "--no-wait")
                    .collect();
                if call.is_empty() {
                    return Err(Fail::usage(
                        "print --run MACRO [KEY=VALUE]... (a macro of the config)",
                    ));
                }
                return print(c, "", Some(call.join(" ")), wait, out);
            }
            let file = rest.iter().find(|a| !a.starts_with("--")).ok_or_else(|| {
                Fail::usage("print NAME (a name in the daemon's G-code directory: `files`), or print --run MACRO [KEY=VALUE]...")
            })?;
            return print(c, file, None, wait, out);
        }
        "objects" => {
            if !rest.is_empty() {
                return Err(Fail::usage("objects"));
            }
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
        "model" => model(c, rest, out, console)?,
        "exclude" => {
            // The rest of the line is the name (the console splits on
            // whitespace and has no quoting): words joined by one space,
            // one pair of single quotes stripped.
            let joined = rest.join(" ");
            let prefix = joined
                .strip_prefix('\'')
                .and_then(|t| t.strip_suffix('\''))
                .unwrap_or(&joined);
            if rest.is_empty() {
                return Err(Fail::usage(
                    "exclude NAME (an object of the running job, or a unique prefix of its name: `objects`)",
                ));
            }
            let r: JobObjectsResult = c.call(&Call::JobObjects, ignore)?;
            let names: Vec<&str> = r.objects.iter().map(|o| o.name.as_str()).collect();
            let name = resolve_object(&names, prefix).map_err(Fail::failed)?;
            let _: Ack = c.call(&exclude_call(&r, name), ignore)?;
            writeln!(out, "excluded {name}")?;
        }
        w if immediate_call(w).is_some() => {
            let call = immediate_call(w).ok_or("immediate")?;
            let v = c.call_value(&call, &mut |_| {})?;
            for l in immediate_text(w, v)? {
                writeln!(out, "{l}")?;
            }
        }
        "reload" => {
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
        "log" => {
            let num = |flag: &str| -> Res<Option<u64>> {
                match rest.iter().position(|a| *a == flag) {
                    None => Ok(None),
                    Some(i) => Ok(Some(
                        rest.get(i + 1)
                            .ok_or_else(|| Fail::usage(format!("{flag} N")))?
                            .parse()
                            .map_err(|e| Fail::usage(format!("{flag}: {e}")))?,
                    )),
                }
            };
            let p = LogGetParams {
                after: num("--after")?,
                limit: num("--limit")?.map(|n| n.min(u64::from(u32::MAX)) as u32),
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
        "heater" => {
            let (heater, target, fan) = match rest {
                ["calibrate", h, t] => (h, t, None),
                ["calibrate", h, t, f] => (h, t, Some(f.to_string())),
                _ => return Err(Fail::usage("heater calibrate HEATER TARGET [FAN]")),
            };
            let target: f64 = target
                .parse()
                .ok()
                .filter(|t: &f64| t.is_finite() && *t > 0.0)
                .ok_or_else(|| Fail::usage(format!("`{target}`: not a target in °C")))?;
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
                }),
                out,
            )?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(out, "{}", r.config_text)?;
        }
        "resonance" => resonance(c, rest, out)?,
        "accel" => accel(c, rest, out)?,
        "probe-at" => {
            let [x, y] = rest else {
                return Err(Fail::usage("probe-at X Y"));
            };
            let num = |s: &str| {
                s.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| Fail::usage(format!("`{s}`: not a position in mm")))
            };
            let p = ProbeAtParams {
                x: num(x)?,
                y: num(y)?,
            };
            let r: ProbeAtResult = call_live(c, &Call::ProbeAt(p), out)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
            writeln!(out, "machine {}", r.machine)?;
        }
        "offset" => {
            let u = match parse_offset(rest).map_err(Fail::usage)? {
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
        "eddy" => eddy(c, rest, out)?,
        other => return Err(Fail::usage(format!("unknown command `{other}`\n{USAGE}"))),
    }
    Ok(EXIT_OK)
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

fn batch(c: &mut Conn, rest: &[&str], out: &mut dyn Write, console: bool) -> Res<u8> {
    const U: &str = "batch FILE|- [--stats]";
    let stats = rest.contains(&"--stats");
    let files: Vec<&&str> = rest.iter().filter(|a| **a != "--stats").collect();
    let [file] = files[..] else {
        return Err(Fail::usage(U));
    };
    let text_in = if *file == "-" {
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
             upload it and `print` it, or run it with `kiseki-printer exec --file` without a daemon",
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

/// `--verbose` (or `-v`) as the only argument of `status` and `temps`.
fn verbose_flag(rest: &[&str], usage: &str) -> Res<bool> {
    match rest {
        [] => Ok(false),
        ["--verbose" | "-v"] => Ok(true),
        _ => Err(Fail::usage(format!("usage: {usage}"))),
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

/// `upload LOCAL [NAME] [--http ADDR:PORT]`: one `PUT /api/files/NAME`;
/// a leading `~` of LOCAL is the home directory.
fn upload(rest: &[&str], out: &mut dyn Write) -> Res<UploadResult> {
    use std::io::Read;
    let mut addr = kiseki_api::DEFAULT_ADDR.to_string();
    let mut pos = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if *a == "--http" {
            addr = it
                .next()
                .ok_or_else(|| Fail::usage("--http ADDR:PORT"))?
                .to_string();
        } else {
            pos.push(*a);
        }
    }
    let (local, name) = match pos[..] {
        [l] => (
            crate::editor::expand_tilde(l),
            Path::new(l)
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| Fail::usage("upload LOCAL: not a file name"))?
                .to_string(),
        ),
        [l, n] => (crate::editor::expand_tilde(l), n.to_string()),
        _ => return Err(Fail::usage("upload LOCAL [NAME] [--http ADDR:PORT]")),
    };
    let mut f = std::fs::File::open(&local).map_err(|e| format!("{}: {e}", local.display()))?;
    let len = f.metadata()?.len();
    let mut s = std::net::TcpStream::connect(&addr).map_err(|e| {
        Fail::no_daemon(format!(
            "{addr}: {e} (the daemon's TCP port: --listen of kiseki-printer; --http here)"
        ))
    })?;
    write!(
        s,
        "PUT {}{} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        kiseki_api::FILES_PATH,
        encode_name(&name)
    )?;
    // A refusal can come before the body is all sent: read the answer
    // whatever the copy did.
    let sent = std::io::copy(&mut f, &mut s);
    let mut answer = Vec::new();
    let _ = s.read_to_end(&mut answer);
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
/// least one.
fn parse_force_move(rest: &[&str]) -> Result<ForceMoveParams, String> {
    const U: &str = "force-move [x=MM] [y=MM] [z=MM] [speed=MM/S]";
    let mut p = ForceMoveParams::default();
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("`{a}` is not AXIS=MM ({U})"))?;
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
            _ => return Err(format!("`{a}`: the key is x, y, z or speed ({U})")),
        };
        if slot.replace(v).is_some() {
            return Err(format!("`{k}` given twice ({U})"));
        }
    }
    if p.x.is_none() && p.y.is_none() && p.z.is_none() {
        return Err(format!("no distance given ({U})"));
    }
    Ok(p)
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
fn eddy(c: &mut Conn, rest: &[&str], out: &mut dyn Write) -> Res {
    let ignore = |_: Notification| {};
    match rest {
        ["status"] => {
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
        ["start"] => {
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
                "  WARNING: force-move moves blind and has no limit (Z is unhomed): each step goes exactly as far as you type."
            )?;
        }
        ["accept"] => {
            let session = eddy_session(c)?;
            writeln!(
                out,
                "this position is Z = 0; up to the top, then sampling every height on the way down"
            )?;
            let r: EddyAcceptResult =
                c.call(&Call::EddyAccept(EddyAcceptParams { session }), ignore)?;
            for l in &r.output {
                writeln!(out, "{l}")?;
            }
        }
        ["abort"] => {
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
        _ => {
            return Err(Fail::usage("eddy status | start | accept | abort"));
        }
    }
    Ok(())
}

/// `gcode offset X:.. Y:.. Z:..`.
fn offset_text(u: GcodeOffsetState) -> String {
    format!("gcode offset X:{:.4} Y:{:.4} Z:{:.4}", u.x, u.y, u.z)
}

/// `offset` arguments: `z+0.02`, `z-0.02` (adjust) or `z=0.1` (set), one
/// form per call, each axis once; none: `None` (show).
fn parse_offset(rest: &[&str]) -> Result<Option<Call>, String> {
    const USAGE: &str = "offset [z+MM | z-MM | z=MM] (x, y, z; all adjust or all set)";
    if rest.is_empty() {
        return Ok(None);
    }
    let mut p = GcodeOffsetParams::default();
    let mut set = None;
    for a in rest {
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

    /// Every command the usage text names is a word the binary, the console
    /// and its completion accept (`COMMANDS`), and the other way round
    /// (ksk-bc92: `resonance` was in the usage and in `command()`, but not
    /// in `COMMANDS`, so the binary answered "unknown command" and the
    /// console sent the line as G-code).
    #[test]
    fn the_usage_and_the_command_list_agree() {
        let mut named = std::collections::BTreeSet::new();
        for line in USAGE.lines().skip(1) {
            if line.starts_with("SOCK ") {
                break;
            }
            for part in line.split(" | ") {
                let Some(w) = part.split_whitespace().next() else {
                    continue;
                };
                if w.len() > 1 && w.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    named.insert(w);
                }
            }
        }
        for w in &named {
            assert!(
                COMMANDS.contains(w),
                "`{w}` is in USAGE but not in COMMANDS"
            );
        }
        for w in COMMANDS {
            if !matches!(w, "help" | "sleep" | "quit") {
                assert!(named.contains(w), "`{w}` is in COMMANDS but not in USAGE");
            }
        }
        // The console's completion offers them too.
        let words = crate::term::completer().words;
        assert!(words.contains(&"resonance"), "{words:?}");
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
        assert_eq!(parse_offset(&[]).unwrap(), None);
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

    #[test]
    #[allow(clippy::unwrap_used)]
    fn model_watch_arguments() {
        use super::parse_watch;
        // `--count` before or after the selection.
        let (c, s) = parse_watch(&["--count", "2", "heaters.bed:temp"]).unwrap();
        assert_eq!((c, s.as_slice()), (Some(2), &["heaters.bed:temp"][..]));
        let (c, s) = parse_watch(&["heaters.bed:temp", "daemon", "--count", "1"]).unwrap();
        assert_eq!(
            (c, s.as_slice()),
            (Some(1), &["heaters.bed:temp", "daemon"][..])
        );
        let (c, s) = parse_watch(&["heaters.bed"]).unwrap();
        assert_eq!((c, s.as_slice()), (None, &["heaters.bed"][..]));
        // Unknown options and a missing or non-number count are usage errors.
        for bad in [
            &["--bogus"][..],
            &["heaters.bed", "--count"][..],
            &["heaters.bed", "--count", "z"][..],
        ] {
            assert!(parse_watch(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn force_move_arguments() {
        let p = parse_force_move(&["z=-120", "X=5"]).unwrap();
        assert_eq!((p.x, p.y, p.z), (Some(5.0), None, Some(-120.0)));
        assert_eq!(p.speed, None);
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
        ] {
            assert!(parse_force_move(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn status_and_temps_take_only_verbose() {
        use super::verbose_flag;
        assert!(matches!(verbose_flag(&[], "status"), Ok(false)));
        assert!(matches!(verbose_flag(&["--verbose"], "status"), Ok(true)));
        assert!(matches!(verbose_flag(&["-v"], "temps"), Ok(true)));
        assert!(verbose_flag(&["--all"], "status").is_err());
        assert!(verbose_flag(&["-v", "-v"], "status").is_err());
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
                text.contains(USAGE) && !text.contains("unknown command"),
                "{h}: {text}"
            );
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn arguments_socket_and_daemon() {
        let (p, r) = parse_args(&s(&["--socket", "/x.sock", "gcode", "G28"])).unwrap();
        assert_eq!(p, PathBuf::from("/x.sock"));
        assert_eq!(r, s(&["gcode", "G28"]));
        let (p, _) = parse_args(&s(&["--socket=/y", "status"])).unwrap();
        assert_eq!(p, PathBuf::from("/y"));
        let e = parse_args(&s(&["--daemon", "/x", "status"])).unwrap_err();
        assert_eq!(e.code, EXIT_USAGE);
        assert!(e.msg.contains("drop --daemon"), "{e}");
        assert_eq!(parse_args(&s(&["--socket"])).unwrap_err().code, EXIT_USAGE);
        assert_eq!(
            parse_args(&s(&["--socket", "/x"])).unwrap_err().code,
            EXIT_USAGE
        );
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
        assert!(e.msg.contains("is kiseki-printer running?"), "{e}");
    }
}
