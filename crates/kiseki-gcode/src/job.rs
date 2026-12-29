// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Print jobs: run a G-code file through the [`Interpreter`] with a job
//! state machine, progress reporting and pause / resume / cancel
//! (`docs/host-architecture.md`, "Print jobs").
//!
//! The runner runs on the command thread (the caller's, the one thread that
//! queues motion). Control comes from any thread through a [`JobHandle`]
//! (flags only: nothing blocks, so a thread outside a virtual-time world,
//! a keyboard reader or a signal handler, may use it). The runner looks at
//! the flags between lines, while it waits in M109/M190 or
//! `TEMPERATURE_WAIT` and while paused.
//!
//! Progress has two views: what was *read* (handed to the machine) and
//! what has *executed* (print time reached it). The host reads ahead of
//! the motion by the lookahead window and the committed horizon (up to a
//! few seconds), so the executed view comes from markers queued through
//! the print-time hook ([`Machine::queue_action`]) every
//! [`MARK_EVERY_LINES`] lines and at every layer change.
//!
//! Pause drains: no further line is read, the motion already queued runs
//! to its end at rest (the lookahead plans that stop as a normal stop at a
//! move boundary), heaters keep their targets. Resume reads on from the
//! next line, so the toolpath is exactly the unpaused one with one extra
//! stop. The queue holds at most about
//! [`kiseki_machine::MAX_PLANNED_AHEAD`] (2 s) of motion ahead, so a pause
//! ends within about that plus the commit horizon, the pending motion
//! ([`kiseki_machine::PENDING_AHEAD`]) and the move under way. A cancel
//! while pausing acts at once; a resume while pausing drops the pending
//! pause (the job goes on reading without stopping).
//!
//! Cancel is acted on between lines and during drains, and stops cleanly
//! ([`Machine::stop_motion`]: the shortest stop along the queued path),
//! then turns every heater and fan off; the motors stay enabled and homed
//! (the machine stays Ready). It is not an instant stop: moves are
//! committed whole, so the move under way finishes, and one more if the
//! cancel lands within the commit horizon (250 ms) of its end, heaters
//! still on (tens of seconds on long slow moves; user decision
//! 2026-12-15, K-825 won't do). The emergency stop halts at once.
//! With the planner full, the runner waits for queue room in 100 ms steps
//! with the flags looked at between them, before it reads a line, runs a
//! macro step, queues an arc chord or a progress mark (K-826): a cancel,
//! pause or console line is seen within 100 ms, not when the queue takes
//! the next move. Not so inside a command queued in several items: every
//! extruding move longer than 1 s (queued in 1 s pieces: slow perimeters,
//! purge lines, not only long E-only moves), a move cut at the bed mesh,
//! a retraction with its hop. The runner waits inside the queue between
//! those items, so a request is seen at the command's end (0.9 to 9 s on
//! 10 s extruding moves; K-835).

use crate::extents::{ExtentsScan, PrintArea};
use crate::objects::{Gate, ObjectBounds, ObjectCell, ObjectCommand, ObjectView};
use crate::plugin::{
    NotRun, Patience, PluginSession, SessionNext, Skipped, Unanswered, next_op, one_line,
    parse_line_with,
};
use crate::{Command, GcodeError, Interpreter, UnknownPolicy, fan_name, temp_heater};
use kiseki_api::ext::SessionOp;
use kiseki_machine::{
    Machine, MachineError, QueueHealth, RangeWait, State, TempWait, TemperatureSource,
};
use std::collections::VecDeque;
use std::io::{BufRead, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A marker for the executed view is queued at least every this many
/// lines read. PROPOSED.
pub const MARK_EVERY_LINES: usize = 25;

/// How often the runner looks at the flags while it waits (M109, paused).
const POLL: Duration = Duration::from_millis(100);

/// The job state machine.
///
/// ```text
/// Idle -> Running <-> Pausing -> Paused -> Running ...
///         Running | Pausing | Paused -> Cancelling -> Cancelled
///         Running -> Done          any -> Failed
/// ```
#[derive(Debug, Clone, PartialEq)]
pub enum JobState {
    /// Not started.
    Idle,
    /// Reading lines and printing.
    Running,
    /// Pause requested: no line is read, queued motion runs to rest.
    Pausing,
    /// At rest, heaters at their targets, waiting for resume or cancel.
    Paused,
    /// Stopping motion, heaters and fans going off.
    Cancelling,
    /// Every line ran (final).
    Done,
    /// Cancelled on request (final).
    Cancelled,
    /// Stopped by an error or a machine fault (final): the reason.
    Failed(String),
}

impl JobState {
    /// The state's word in the object model (`job.state`, the API's
    /// `JobStatus.state`, a macro's `printer.job.state`): `running`, not
    /// the `printing` of [`Display`](std::fmt::Display); a failure's
    /// reason is not part of it.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Cancelling => "cancelling",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Failed(_) => "failed",
        }
    }

    /// A final state.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Cancelled | Self::Failed(_))
    }
}

impl std::fmt::Display for JobState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Idle => write!(f, "idle"),
            Self::Running => write!(f, "printing"),
            Self::Pausing => write!(f, "pausing"),
            Self::Paused => write!(f, "paused"),
            Self::Cancelling => write!(f, "cancelling"),
            Self::Done => write!(f, "done"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Failed(r) => write!(f, "failed: {r}"),
        }
    }
}

/// A point in the file.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FilePoint {
    /// Bytes up to and including this line.
    pub bytes: u64,
    /// Lines up to and including this one.
    pub lines: usize,
    /// Layer (1 = first) at this line, if known.
    pub layer: Option<u32>,
    /// A macro job's own progress (`PROGRESS`), 0..1, if it gave one.
    pub progress: Option<f64>,
}

/// One heater in the status.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaterReading {
    /// Config name.
    pub name: String,
    /// °C (`None`: no valid reading).
    pub temp: Option<f64>,
    /// Target, °C (0 = off).
    pub target: f64,
}

/// A status snapshot ([`JobHandle::status`], the runner's callback).
#[derive(Debug, Clone, PartialEq)]
pub struct JobStatus {
    /// Job name (the file name).
    pub name: String,
    /// State.
    pub state: JobState,
    /// File size, bytes (`None`: a stream of unknown length).
    pub total_bytes: Option<u64>,
    /// Lines in the file (`None`: unknown).
    pub total_lines: Option<usize>,
    /// Read and handed to the machine.
    pub read: FilePoint,
    /// Executed (print time passed it; at most [`MARK_EVERY_LINES`]
    /// behind the motion).
    pub done: FilePoint,
    /// Toolhead Z now (`None`: not homed or unknown).
    pub z: Option<f64>,
    /// Since the job started (pauses included).
    pub elapsed: Duration,
    /// Time spent paused or pausing.
    pub paused: Duration,
    /// Estimated time left: the active (unpaused) time so far, scaled by
    /// the executed fraction of the file's bytes: `active * (1 - f) / f`.
    /// `None` until 1 % has executed or without a file size. Heat-up time
    /// at the start inflates it early on.
    pub remaining: Option<Duration>,
    /// Heaters.
    pub heaters: Vec<HeaterReading>,
    /// What the job is waiting for now, as display text set where the
    /// wait starts: `heating hotend` for an M109/M190, `waiting for
    /// sensor chamber` or `waiting for heater bed` for a
    /// `TEMPERATURE_WAIT`.
    pub waiting: Option<String>,
    /// Motion queue health.
    pub queue: QueueHealth,
}

impl JobStatus {
    /// Executed fraction of the file, 0..1 (bytes); for a macro job, its
    /// `PROGRESS` once it gave one.
    pub fn fraction(&self) -> Option<f64> {
        if let Some(p) = self.done.progress {
            return Some(p.clamp(0.0, 1.0));
        }
        self.total_bytes
            .filter(|&t| t > 0)
            .map(|t| (self.done.bytes as f64 / t as f64).clamp(0.0, 1.0))
    }

    /// A one-line summary (the CLI's progress line).
    pub fn line(&self) -> String {
        let mut s = format!("{}", self.state);
        if let Some(f) = self.fraction() {
            s += &format!(" {:5.1}%", f * 100.0);
        }
        match self.total_lines {
            Some(t) => s += &format!(" line {}/{t}", self.done.lines),
            None => s += &format!(" line {}", self.done.lines),
        }
        if let Some(l) = self.done.layer {
            s += &format!(" layer {l}");
        }
        if let Some(z) = self.z {
            s += &format!(" Z{z:.2}");
        }
        s += &format!(" {}", hms(self.elapsed));
        if let Some(r) = self.remaining {
            s += &format!(" left ~{}", hms(r));
        }
        for h in &self.heaters {
            let t = h.temp.map_or("--".into(), |t| format!("{t:.0}"));
            s += &format!(" {} {t}/{:.0}", h.name, h.target);
        }
        if let Some(w) = &self.waiting {
            s += &format!(" ({w})");
        }
        if !self.queue.idle {
            s += &format!(" q {:.2}s", self.queue.ahead.as_secs_f64());
            let least = self
                .queue
                .buffered
                .iter()
                .flatten()
                .fold(f64::INFINITY, |a, b| a.min(*b));
            if least.is_finite() {
                s += &format!(" buf {:.0}ms", least * 1e3);
            }
        }
        s
    }
}

/// `h:mm:ss`.
pub fn hms(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Console lines that may wait for the runner ([`JobHandle::inject`]);
/// one more is answered [`InjectError::Busy`]. PROPOSED.
pub const INJECT_BOUND: usize = 16;

/// Why a console line given to a job ([`JobHandle::inject`]) did not run
/// or did not succeed.
#[derive(Debug, Clone, PartialEq)]
pub enum InjectError {
    /// Not allowed while a job prints or is paused, or a parse error:
    /// nothing was done.
    Refused(String),
    /// The machine refused or failed it.
    Failed(String),
    /// Dropped before it ran (the job ended, a `queue.clear`, an
    /// emergency stop), or a console macro ended by the job's cancel.
    Cancelled(String),
    /// [`INJECT_BOUND`] lines already wait.
    Busy(String),
}

impl std::fmt::Display for InjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(s) | Self::Failed(s) | Self::Cancelled(s) | Self::Busy(s) => {
                f.write_str(s)
            }
        }
    }
}

/// The answer of a console line given to a job: called exactly once, on
/// the runner's (command) thread or on the thread that dropped the line.
pub type InjectReply = Box<dyn FnOnce(Result<Vec<String>, InjectError>) + Send>;

#[derive(Default)]
struct Inbox {
    items: VecDeque<(String, InjectReply)>,
    /// The job has ended: why (lines given now are answered at once).
    closed: Option<String>,
}

#[derive(Default)]
struct Flags {
    pause: AtomicBool,
    resume: AtomicBool,
    cancel: AtomicBool,
}

/// Controls a running job from any thread, and reads its status. Cheap to
/// clone. Requests are flags the runner acts on at its next check (between
/// lines, macro steps and the chords of an arc, every 100 ms while
/// waiting): they never block.
#[derive(Clone)]
pub struct JobHandle {
    flags: Arc<Flags>,
    status: Arc<Mutex<JobStatus>>,
    inbox: Arc<Mutex<Inbox>>,
    objects: ObjectCell,
}

fn lock_inbox(m: &Mutex<Inbox>) -> std::sync::MutexGuard<'_, Inbox> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl JobHandle {
    /// Request a pause (ignored unless running).
    pub fn pause(&self) {
        self.flags.resume.store(false, Ordering::SeqCst);
        self.flags.pause.store(true, Ordering::SeqCst);
    }
    /// Request a resume (ignored unless paused or pausing; while pausing it
    /// drops the pending pause).
    pub fn resume(&self) {
        self.flags.pause.store(false, Ordering::SeqCst);
        self.flags.resume.store(true, Ordering::SeqCst);
    }
    /// Request a cancel (final).
    pub fn cancel(&self) {
        self.flags.cancel.store(true, Ordering::SeqCst);
    }
    /// Whether a cancel was requested.
    pub fn is_cancelled(&self) -> bool {
        self.flags.cancel.load(Ordering::SeqCst)
    }
    /// Give the job a console line:
    /// the runner runs it at its next look at the flags (between file
    /// lines, macro steps and arc chords, while pausing, paused or waiting
    /// for a heater) and calls
    /// `reply` with its output. Never blocks; `reply` is called exactly
    /// once: here (job ended, [`INJECT_BOUND`] lines waiting) or later.
    pub fn inject(&self, line: impl Into<String>, reply: InjectReply) {
        let mut g = lock_inbox(&self.inbox);
        if let Some(why) = g.closed.clone() {
            drop(g);
            return reply(Err(InjectError::Cancelled(why)));
        }
        if g.items.len() >= INJECT_BOUND {
            drop(g);
            return reply(Err(InjectError::Busy(format!(
                "{INJECT_BOUND} console lines already wait for the job"
            ))));
        }
        g.items.push_back((line.into(), reply));
    }

    /// Drop every console line not yet run, each answered
    /// [`InjectError::Cancelled`] with `why`; returns how many.
    pub fn drop_injected(&self, why: &str) -> usize {
        let items: Vec<_> = lock_inbox(&self.inbox).items.drain(..).collect();
        let n = items.len();
        for (_, reply) in items {
            reply(Err(InjectError::Cancelled(why.to_string())));
        }
        n
    }

    /// Console lines waiting.
    pub fn injected_waiting(&self) -> usize {
        lock_inbox(&self.inbox).items.len()
    }

    /// The job's labelled objects, in file order (empty: the file labels
    /// none, or the markers were not read yet).
    pub fn objects(&self) -> Vec<ObjectView> {
        self.objects.views()
    }

    /// Count, current name and excluded names only (no outlines copied):
    /// what the state document and the `job` topic need.
    pub fn object_summary(&self) -> crate::objects::ObjectSummary {
        self.objects.summary()
    }

    /// Exclude the object `name`: `Ok(true)` newly excluded, `Ok(false)` already
    /// excluded. Refused without a running job (not started, final), while
    /// cancelling, for a file without labels, an unknown name, or the last
    /// object not excluded. It takes effect at the next line the runner
    /// reads; what is already queued still prints. Never blocks on the
    /// runner.
    pub fn exclude_object(&self, name: &str) -> Result<bool, String> {
        match self.status().state {
            JobState::Idle | JobState::Done | JobState::Cancelled | JobState::Failed(_) => {
                Err("no job".into())
            }
            JobState::Cancelling => Err("the job is cancelling".into()),
            _ => self.objects.exclude(name),
        }
    }

    /// The latest status snapshot (refreshed at least every
    /// [`JobOptions::status_interval`] of machine time while the job runs).
    pub fn status(&self) -> JobStatus {
        self.status
            .lock()
            .map_or_else(|p| p.into_inner().clone(), |g| g.clone())
    }
}

/// Job options.
#[derive(Debug, Clone)]
pub struct JobOptions {
    /// Unknown-command policy.
    pub unknown: UnknownPolicy,
    /// Status refresh (and callback) interval, machine time. PROPOSED 250 ms.
    pub status_interval: Duration,
    /// The live G-code offset cell the job's interpreter shares (the
    /// daemon session's; default: a cell of its own).
    pub gcode_offset: crate::GcodeOffset,
    /// The part of the offset already in the machine position when the
    /// job starts (the console interpreter's `offset_applied`).
    pub offset_applied: [f64; 3],
    /// The speed and flow factor cell the job's interpreter shares (the
    /// daemon session's; default: a cell of its own). The job sets it to
    /// 100 % when it starts and when it ends.
    pub factors: crate::MotionFactors,
    /// The job is one macro call ([`Job::macro_call`]): its `PROGRESS`
    /// lines are the job's progress (in a file job they are ignored).
    pub macro_job: bool,
    /// Where the job's macros read the object fields `kiseki-gcode` does
    /// not read itself (the daemon's; [`crate::macros::ObjectSource`]).
    pub object_source: Option<crate::macros::ObjectSourceRef>,
    /// Who serves the plugins' commands ([`crate::plugin`]).
    pub plugins: Option<crate::plugin::PluginHostRef>,
}

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            unknown: UnknownPolicy::Harmless,
            status_interval: Duration::from_millis(250),
            gcode_offset: crate::GcodeOffset::default(),
            offset_applied: [0.0; 3],
            factors: crate::MotionFactors::default(),
            macro_job: false,
            object_source: None,
            plugins: None,
        }
    }
}

/// What a finished job reports ([`Job::run`]).
#[derive(Debug, Clone)]
pub struct JobReport {
    /// Final status (state Done, Cancelled or Failed).
    pub status: JobStatus,
    /// Output lines (M114, notes, warnings).
    pub output: Vec<String>,
    /// The interpreter at the end (E position, counters; without the
    /// job's object table).
    pub interpreter: Interpreter,
    /// The job's labelled objects at the end, excluded ones marked.
    pub objects: Vec<ObjectView>,
}

impl JobReport {
    /// Process exit code for the state: 0 done, 1 failed, 2 cancelled.
    /// PROPOSED (the CLI uses 130 instead of 2 when Ctrl-C cancelled).
    pub fn exit_code(&self) -> i32 {
        match self.status.state {
            JobState::Done => 0,
            JobState::Cancelled => 2,
            _ => 1,
        }
    }
}

/// What the next step of the loop is.
enum Flow {
    Go,
    Cancel,
    Fail(String),
}

/// A print job over a line source.
pub struct Job {
    input: Box<dyn BufRead + Send>,
    opts: JobOptions,
    /// The print's X/Y extents, read ahead from the file
    /// ([`crate::extents`]).
    print_area: PrintArea,
    /// The labelled objects' bounds, read ahead from the file
    /// ([`crate::extents`]): macros read them as `printer.job.objects`.
    /// `None`: the file was not read ahead (a stream, a macro job).
    objects: Option<Vec<ObjectBounds>>,
    handle: JobHandle,
    /// The layer the executed markers carry.
    shared_done: Arc<Mutex<FilePoint>>,
}

impl Job {
    /// A job over a file (sizes it, counts its lines and finds the
    /// print's X/Y extents first, [`crate::extents`]).
    pub fn open(path: impl AsRef<std::path::Path>, opts: JobOptions) -> std::io::Result<Self> {
        let path = path.as_ref();
        let bytes = std::fs::metadata(path)?.len();
        let mut lines = 0usize;
        let mut scan = ExtentsScan::default();
        let mut r = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            // Every chunk is a line (the last one may lack its newline).
            if r.read_until(b'\n', &mut raw)? == 0 {
                break;
            }
            lines += 1;
            scan.line(&String::from_utf8_lossy(&raw));
        }
        let f = std::fs::File::open(path)?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let mut job = Self::from_reader(
            name,
            Box::new(std::io::BufReader::new(f)),
            Some(bytes),
            Some(lines),
            opts,
        );
        job.print_area = scan.finish();
        job.objects = Some(scan.objects().to_vec());
        Ok(job)
    }

    /// A job over any line source (sizes if known).
    pub fn from_reader(
        name: impl Into<String>,
        input: Box<dyn BufRead + Send>,
        total_bytes: Option<u64>,
        total_lines: Option<usize>,
        opts: JobOptions,
    ) -> Self {
        let status = JobStatus {
            name: name.into(),
            state: JobState::Idle,
            total_bytes,
            total_lines,
            read: FilePoint::default(),
            done: FilePoint::default(),
            z: None,
            elapsed: Duration::ZERO,
            paused: Duration::ZERO,
            remaining: None,
            heaters: Vec::new(),
            waiting: None,
            queue: QueueHealth::default(),
        };
        Self {
            input,
            opts,
            print_area: PrintArea::NotScanned,
            objects: None,
            handle: JobHandle {
                flags: Arc::default(),
                status: Arc::new(Mutex::new(status)),
                inbox: Arc::default(),
                objects: ObjectCell::default(),
            },
            shared_done: Arc::default(),
        }
    }

    /// A job over G-code text in memory.
    pub fn from_text(name: impl Into<String>, text: String, opts: JobOptions) -> Self {
        let (b, l) = (text.len() as u64, text.lines().count());
        let (area, objects) = crate::extents::scan_text_objects(&text);
        let mut job = Self::from_reader(
            name,
            Box::new(std::io::Cursor::new(text)),
            Some(b),
            Some(l),
            opts,
        );
        job.print_area = area;
        job.objects = Some(objects);
        job
    }

    /// A job that is one macro call (`PA_TOWER START=0 END=0.06`): the
    /// macro's `PROGRESS` is the job's progress, its name the job's name.
    /// The macro must exist in the machine's config when the job runs
    /// (else the job fails as an unknown command would).
    pub fn macro_call(line: impl Into<String>, mut opts: JobOptions) -> Self {
        let line = line.into();
        opts.macro_job = true;
        let mut job = Self::from_text(line.clone(), line, opts);
        // The call line itself has no moves: the macro's are not known.
        job.print_area = PrintArea::NotScanned;
        job.objects = None;
        job
    }

    /// The print's X/Y extents as read ahead ([`crate::extents`]).
    pub fn print_area(&self) -> PrintArea {
        self.print_area
    }

    /// The control handle.
    pub fn handle(&self) -> JobHandle {
        self.handle.clone()
    }

    /// Run the job to a final state on the calling (command) thread;
    /// `on_status` gets every status refresh. The machine must be Ready
    /// (enabled). End states (PROPOSED):
    /// - Done: every line ran and the motion finished; then every heater
    ///   and fan is turned off (the file's end code normally did already);
    ///   motors as the file left them.
    /// - Cancelled: motion stopped cleanly ([`Machine::stop_motion`]),
    ///   heaters and fans off, motors enabled, machine Ready and homed.
    /// - Failed: a G-code error (refused line, cold-extrusion stop) stops
    ///   motion cleanly as a cancel does, heaters and fans off, machine
    ///   Ready; a machine fault leaves it Faulted (the fault path turned
    ///   every heater off and halted the devices), not recovered.
    /// - A panic in the runner or in `on_status` ends the job Failed, with
    ///   motion stopped and heaters and fans off as for an error.
    ///
    /// On every end the toolhead limits are the config's again and the
    /// input shapers those in force when the job started
    /// ([`Machine::restore_shaping`]; user decision 9).
    pub fn run(mut self, m: &Machine, mut on_status: impl FnMut(&JobStatus)) -> JobReport {
        // A job, running or paused, is never idle (user decision
        // 2026-12-16): the idle timeout waits for its end.
        let _busy = m.hold_busy();
        // `SET_VELOCITY_LIMIT` lasts one job: the config's toolhead limits
        // at its start and again at its end (user decision 2026-12-02).
        m.reset_toolhead_limits();
        // Shapers changed by the job last only for the job: those in force
        // now come back at its end, on every path (user decision 9, 2026-12-06).
        let shapers = m.shapers();
        // Every print starts at the rates its file assumes
        //; reset again at its end.
        self.opts.factors.reset();
        let mut r = Runner {
            m,
            it: Interpreter {
                unknown: self.opts.unknown.clone(),
                gcode_offset: self.opts.gcode_offset.clone(),
                factors: self.opts.factors.clone(),
                offset_applied: self.opts.offset_applied,
                in_job: true,
                print_area: self.print_area,
                job_objects: self.objects.take(),
                objects: Some(self.handle.objects.clone()),
                moves_before_job: m.last_queued_move().0,
                object_source: self.opts.object_source.clone(),
                plugins: self.opts.plugins.clone(),
                ..Interpreter::default()
            },
            opts: self.opts.clone(),
            handle: self.handle.clone(),
            done: self.shared_done.clone(),
            t0: m.clock().now(),
            paused: Duration::ZERO,
            last_refresh: None,
            read: FilePoint::default(),
            line_start: FilePoint::default(),
            in_flush: false,
            layer_z: None,
            layer_comments: false,
            since_mark: 0,
            waiting: None,
            output: Vec::new(),
            patience: Patience::default(),
            skipped: Skipped::default(),
        };
        if r.opts.macro_job {
            // A macro job's progress is its own from the start.
            r.read.progress = Some(0.0);
            r.done_set(r.read);
        }
        let input = &mut self.input;
        crate::plugin::job_starts_with(m, true);
        let end = match catch(|| r.main(input, &mut on_status)) {
            Ok(f) => f,
            // The runner or the callback panicked: stop like a failure
            // (heaters and fans off below).
            Err(p) => r.fail(format!("job {p}")),
        };
        let state = match end {
            Flow::Go => {
                r.done_set(r.read);
                JobState::Done
            }
            Flow::Cancel => JobState::Cancelled,
            Flow::Fail(e) => JobState::Failed(e),
        };
        crate::plugin::job_starts_with(m, false);
        m.reset_toolhead_limits();
        if !matches!(m.state(), State::Faulted(_)) {
            r.all_off();
        }
        // After the heaters and fans are off, so that nothing can delay
        // them. Every end comes here with the queue empty (done: drained;
        // cancel and error: stopped; fault: dropped), so this replaces
        // the settings at once, Faulted included; else it waits for rest.
        if let Err(e) = m.restore_shaping(shapers) {
            r.output
                .push(format!("warning: input shapers not restored: {e}"));
        }
        // The job is the command an abort raised during it was meant for:
        // it ends with the job (review finding 1), as a console line's
        // ends with the line. Never cleared while a halt is pending.
        m.clear_abort_after_command();
        // Console lines still waiting are answered; later ones at once.
        let left: Vec<_> = {
            let mut g = lock_inbox(&self.handle.inbox);
            g.closed = Some(format!("the job ended ({state})"));
            g.items.drain(..).collect()
        };
        for (_, reply) in left {
            reply(Err(InjectError::Cancelled(format!(
                "the job ended ({state}) before the line ran"
            ))));
        }
        let u = r.it.gcode_offset.get();
        if u != [0.0; 3] {
            r.output.push(crate::format_offset(u));
        }
        // The print ran on with the values from before.
        if let Some(text) = r.skipped.summary() {
            r.it.warn_beside(&text);
            r.output.push(format!("warning: {text}"));
        }
        let excluded = self.handle.objects.excluded_names();
        if !excluded.is_empty() {
            r.output
                .push(format!("excluded objects: {}", excluded.join(", ")));
        }
        // The table ends with the job: the console has none.
        r.it.objects = None;
        r.it.stretch = None;
        r.it.retraction_depth = 0.0;
        r.it.in_job = false;
        r.it.moves_before_job = 0;
        r.it.print_area = PrintArea::NoJob;
        // Firmware retraction is forgotten with the job: the console
        // starts unretracted, without a hop.
        r.it.clear_retraction();
        // The speed and flow factors last one job: back to 100 % on every
        // end, before the final state is visible.
        r.it.factors.reset();
        r.set_state(state);
        // A panicking callback cannot undo the stop above.
        let _ = catch(|| r.refresh(&mut on_status, true));
        JobReport {
            status: self.handle.status(),
            output: r.output,
            interpreter: r.it,
            objects: self.handle.objects.views(),
        }
    }
}

struct Runner<'a> {
    m: &'a Machine,
    it: Interpreter,
    opts: JobOptions,
    handle: JobHandle,
    done: Arc<Mutex<FilePoint>>,
    t0: Instant,
    paused: Duration,
    last_refresh: Option<Instant>,
    read: FilePoint,
    /// `read` before the file line being executed now.
    line_start: FilePoint,
    /// Inside the drain before a flush command: a pause there reports
    /// `done` up to `line_start`, the command itself has not run.
    in_flush: bool,
    /// Z of the current layer (Z-change detection).
    layer_z: Option<f64>,
    /// The file has `;LAYER:` comments: they number the layers.
    layer_comments: bool,
    since_mark: usize,
    waiting: Option<String>,
    output: Vec<String>,
    /// For the plugin commands beside the motion.
    patience: Patience,
    skipped: Skipped,
}

impl Runner<'_> {
    fn main(
        &mut self,
        input: &mut Box<dyn BufRead + Send>,
        cb: &mut dyn FnMut(&JobStatus),
    ) -> Flow {
        if !matches!(self.m.state(), State::Ready) {
            return Flow::Fail(format!("machine {} (enable it first)", self.m.state()));
        }
        self.set_state(JobState::Running);
        self.refresh(cb, true);
        let mut raw = Vec::new();
        loop {
            match self.room(cb) {
                Flow::Go => {}
                f => return f,
            }
            raw.clear();
            // Bytes, decoded lossily: comments often carry odd bytes.
            let n = match read_line_bytes(&mut **input, &mut raw) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => return self.fail(m_err_io(e)),
            };
            let buf = String::from_utf8_lossy(&raw);
            self.line_start = self.read;
            self.read.bytes += n as u64;
            self.read.lines += 1;
            let line_no = self.read.lines;
            let mut new_layer = self.layer_of(&buf);
            let called = crate::macros::called(&self.m.config().macros, &buf);
            let r = if let Some((def, args)) = called {
                let r = match args {
                    Ok(args) => self.run_macro(def, &args, line_no, cb),
                    Err(msg) => Err(GcodeError::Macro {
                        line: line_no,
                        msg,
                        source: None,
                    }
                    .to_string()),
                };
                match r {
                    Ok(Flow::Go) => Ok(()),
                    Ok(f) => return self.end_wait(f),
                    Err(e) => Err(e),
                }
            } else {
                match parse_line_with(&self.m.config(), &buf) {
                    Err(msg) => Err(GcodeError::Parse { line: line_no, msg }.to_string()),
                    Ok(None) => Ok(()),
                    Ok(Some(c)) => {
                        self.it.lines += 1;
                        let move_z = matches!(c, Command::Move { .. } | Command::Arc { .. });
                        let e_before = self.it.e;
                        match self.exec(c, cb) {
                            Ok(Flow::Go) => {
                                if move_z && !self.layer_comments && self.z_layer(e_before) {
                                    new_layer = true;
                                }
                                Ok(())
                            }
                            Ok(f) => return self.end_wait(f),
                            Err(e) => Err(GcodeError::Machine {
                                line: line_no,
                                source: e,
                            }
                            .to_string()),
                        }
                    }
                }
            };
            if let Err(e) = r {
                return self.fail(e);
            }
            self.since_mark += 1;
            if new_layer || self.since_mark >= MARK_EVERY_LINES {
                match self.room(cb) {
                    Flow::Go => {}
                    f => return f,
                }
                if let Err(source) = self.mark() {
                    let line = line_no;
                    return self.fail(GcodeError::Machine { line, source }.to_string());
                }
            }
            self.refresh(cb, false);
        }
        // A stretch still open (the file ended after or inside an excluded
        // object): the end of the print is kept, Z up and the retraction.
        if self.it.stretch.is_some()
            && let Err(e) = self.it.end_stretch(self.m)
        {
            return self.fail(e.to_string());
        }
        match self.room(cb) {
            Flow::Go => {}
            f => return f,
        }
        if let Err(e) = self.mark() {
            return self.fail(e.to_string());
        }
        // The motion still queued runs out with cancel, pause and console
        // lines served, as between lines (K-819).
        match self.drain(cb) {
            Ok(f) => f,
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Between lines, macro steps, arc chords and before a mark: act on
    /// the flags ([`Self::check`]), then wait until the queue takes one
    /// more item, looking at the flags again every [`POLL`] (K-826). With
    /// the planner full, the next item is queued only when it fits, so the
    /// runner never sits inside a queue call for a whole move: a cancel,
    /// pause or console line is seen within [`POLL`]. Same rule as the
    /// queue's own wait ([`Machine::wait_queue_room`]), so the items queued
    /// are the same; but a line is read and planned only once it fits, so
    /// a factor or G-code offset set from the API meanwhile applies from
    /// that line (one move sooner than when the runner blocked inside the
    /// queue). A command queued in several items (every extruding move
    /// longer than 1 s, in 1 s pieces; a move cut at the bed mesh's cells;
    /// a retraction with its hop) still waits inside the queue between its
    /// items (K-835): it is never split by a pause or a console line, and
    /// a request is seen at its end.
    fn room(&mut self, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        loop {
            match self.check(cb) {
                Flow::Go => {}
                f => return f,
            }
            if self.m.wait_queue_room(POLL) {
                return Flow::Go;
            }
            self.refresh(cb, false);
        }
    }

    /// Wait until everything queued so far has run and the toolhead is at
    /// rest, looking at cancel, pause and console lines every [`POLL`] as
    /// between file lines ([`Self::check`]): a cancel stops the motion
    /// still queued, a pause drains to rest and waits for resume (then the
    /// drain goes on). Used at the end of the file and before every
    /// command that waits for the queue itself ([`flushes`]), so that no
    /// plain [`Machine::wait_idle`] on the job's path holds a cancel back
    /// for the length of the queued motion. A queue stop or fault is the
    /// error, as from [`Machine::wait_idle`].
    fn drain(&mut self, cb: &mut dyn FnMut(&JobStatus)) -> Result<Flow, MachineError> {
        let ticket = self.m.begin_drain()?;
        let clk = self.m.clock().clone();
        loop {
            match self.check(cb) {
                Flow::Go => {}
                f => return Ok(f),
            }
            if self.m.poll_drain(&ticket)? {
                return Ok(Flow::Go);
            }
            self.refresh(cb, false);
            clk.sleep(POLL);
        }
    }

    /// Run a macro called by a file line (or that is the job) through the
    /// job's interpreter: pause, cancel and console lines are served
    /// between its steps as between file lines.
    fn run_macro(
        &mut self,
        def: std::sync::Arc<kiseki_config::macros::MacroDef>,
        args: &[kiseki_config::macros::Arg],
        line_no: usize,
        cb: &mut dyn FnMut(&JobStatus),
    ) -> Result<Flow, String> {
        use crate::macros::{MacroRun, Yield};
        let fail = |msg: String| {
            GcodeError::Macro {
                line: line_no,
                msg,
                source: None,
            }
            .to_string()
        };
        let mut run =
            MacroRun::start(def, args, self.m, &self.it, self.state_word()).map_err(fail)?;
        let was_stopped = crate::macros::is_stopped(self.m);
        loop {
            // Before every step (each `next` does one): cancel, pause and
            // console lines (`check`), then the machine (a fault or an
            // emergency stop ends the job even inside a loop with no
            // command lines). With the planner full, wait for room here.
            match self.room(cb) {
                Flow::Go => {}
                f => {
                    run.unwind(&mut self.it);
                    return Ok(f);
                }
            }
            if let Some(why) = crate::macros::machine_stop(self.m, was_stopped) {
                run.unwind(&mut self.it);
                return Ok(Flow::Fail(why));
            }
            let word = self.state_word();
            let mut new_layer = false;
            let r: Result<(), String> = match run.next(self.m, &mut self.it, word) {
                Ok(None) => return Ok(Flow::Go),
                Ok(Some(y @ (Yield::Line(_) | Yield::Command(..)))) => match y.parsed() {
                    None | Some((_, Ok(None))) => Ok(()),
                    Some((t, Err(msg))) => Err(format!("{t}: {msg}")),
                    Some((t, Ok(Some(c)))) => {
                        self.it.lines += 1;
                        let move_z = matches!(c, Command::Move { .. } | Command::Arc { .. });
                        let e_before = self.it.e;
                        match self.exec(c, cb) {
                            Ok(Flow::Go) => {
                                new_layer =
                                    move_z && !self.layer_comments && self.z_layer(e_before);
                                Ok(())
                            }
                            Ok(f) => {
                                run.unwind(&mut self.it);
                                return Ok(f);
                            }
                            Err(e) => Err(format!("{t}: {e}")),
                        }
                    }
                },
                Ok(Some(Yield::Echo(s))) => {
                    self.output.push(s);
                    Ok(())
                }
                Ok(Some(Yield::Progress(f, _))) => {
                    if self.opts.macro_job {
                        self.read.progress = Some(f);
                        self.mark().map_err(|e| e.to_string())
                    } else {
                        Ok(())
                    }
                }
                Ok(Some(Yield::Step)) => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                let at = run.location();
                run.unwind(&mut self.it);
                return Err(fail(format!("{at}: {e}")));
            }
            if new_layer {
                match self.room(cb) {
                    Flow::Go => {}
                    f => {
                        run.unwind(&mut self.it);
                        return Ok(f);
                    }
                }
                if let Err(e) = self.mark() {
                    let at = run.location();
                    run.unwind(&mut self.it);
                    return Err(fail(format!("{at}: {e}")));
                }
            }
            self.refresh(cb, false);
        }
    }

    fn end_wait(&mut self, f: Flow) -> Flow {
        self.waiting = None;
        match f {
            Flow::Fail(e) => self.fail(e),
            f => f,
        }
    }

    /// Execute one command; M109/M190 wait here, interruptibly.
    fn exec(&mut self, c: Command, cb: &mut dyn FnMut(&JobStatus)) -> Result<Flow, MachineError> {
        // A command that waits for the queued motion first: drain here,
        // serving cancel, pause and console lines; its own wait then finds
        // the queue at rest.
        if flushes(&c) {
            self.in_flush = true;
            let r = self.drain(cb);
            self.in_flush = false;
            match r? {
                Flow::Go => {}
                f => return Ok(f),
            }
        }
        match c {
            Command::SetTemp {
                bed,
                target,
                wait: Some(any),
                tool,
            } => {
                let name = temp_heater(self.m, bed, tool)?;
                let waited = self.it.begin_wait_on(self.m, name, target, any)?;
                // Motion flushed: everything read so far has executed.
                self.done_set(self.read);
                let Some((name, w)) = waited else {
                    return Ok(Flow::Go);
                };
                self.waiting = Some(format!("heating {name}"));
                let f = self.wait_heater(&name, w, cb);
                self.waiting = None;
                Ok(f)
            }
            Command::TemperatureWait {
                source,
                minimum,
                maximum,
            } => {
                // The deadline starts here and covers the drain of the
                // motion read so far.
                let mut w = self.m.begin_temperature_range(
                    source,
                    minimum,
                    maximum,
                    kiseki_machine::RANGE_WAIT_MAX,
                )?;
                self.waiting = Some(match w.source() {
                    TemperatureSource::Sensor(n) => format!("waiting for sensor {n}"),
                    TemperatureSource::Heater(n) => format!("waiting for heater {n}"),
                });
                self.refresh(cb, true);
                let f = self.wait_range(&mut w, cb);
                self.waiting = None;
                if matches!(f, Flow::Go) {
                    // The wait drained motion: everything read has run.
                    self.done_set(self.read);
                }
                self.refresh(cb, true);
                Ok(f)
            }
            // An arc is queued chord by chord with cancel, pause and
            // console lines served between chords as between file lines:
            // one arc can hold minutes of motion, and `queue_move` blocks
            // once the planner is full. A cancel drops the chords not yet
            // queued; after a pause the rest of the arc follows.
            c @ Command::Arc { .. } => {
                // Inside an excluded object: skipped (tracked); after one:
                // the rejoin first.
                if let Gate::Done(s) = self.it.object_gate(self.m, &c)? {
                    self.output.extend(s);
                    return Ok(Flow::Go);
                }
                let Command::Arc {
                    xyz,
                    e,
                    feed,
                    centre,
                    clockwise,
                } = c
                else {
                    return Ok(Flow::Go);
                };
                let mut run = self.it.arc_begin(self.m, xyz, e, feed, centre, clockwise)?;
                while self.it.arc_step(self.m, &mut run)? {
                    match self.room(cb) {
                        Flow::Go => {}
                        f => return Ok(f),
                    }
                    self.refresh(cb, false);
                }
                Ok(Flow::Go)
            }
            Command::Plugin {
                name,
                args,
                still: true,
            } => match self.still(&name, &args, true) {
                Ok(r) => {
                    let out = r.map_err(|e| MachineError::Refused(format!("{name}: {e}")))?;
                    self.output.extend(out);
                    Ok(Flow::Go)
                }
                Err(NotRun::Bad(e)) => Err(MachineError::Refused(e)),
                Err(_) if self.flags().cancel.load(Ordering::SeqCst) => Ok(self.cancel(cb)),
                Err(NotRun::NoAnswer(why)) => {
                    if let Some(why) = crate::macros::machine_stop(self.m, false) {
                        return Ok(Flow::Fail(why));
                    }
                    self.skip(&name, &why);
                    Ok(Flow::Go)
                }
            },
            Command::Plugin { name, args, .. } => {
                let word = self.state_word();
                let mut s = match self.it.open_plugin(self.m, &name, &args, word) {
                    Ok(s) => s,
                    // Cancelled while it waited for its program to start.
                    Err(_) if self.flags().cancel.load(Ordering::SeqCst) => {
                        return Ok(self.cancel(cb));
                    }
                    Err(e) => return Err(e),
                };
                self.session(&mut *s, cb)
                    .map_err(|e| MachineError::Refused(format!("{name}: {e}")))
            }
            c => {
                if let Some(s) = self.it.execute(self.m, c)? {
                    self.output.push(s);
                }
                Ok(Flow::Go)
            }
        }
    }

    /// A plugin command that runs beside the job's motion
    /// ([`Interpreter::run_still`]).
    fn still(
        &mut self,
        name: &str,
        args: &[kiseki_config::macros::Arg],
        in_order: bool,
    ) -> Result<Result<Vec<String>, String>, NotRun> {
        let (flags, m) = (&self.handle.flags, self.m);
        let stop = || match flags.cancel.load(Ordering::SeqCst) {
            true => Some("job cancelled".into()),
            false => crate::macros::machine_stop(m, false),
        };
        let word = self.state_word();
        let patience = &mut self.patience;
        self.it
            .run_still(m, (name, args), word, in_order, patience, &stop)
    }

    /// The job goes on without a plugin command that was not answered.
    fn skip(&mut self, name: &str, why: &Unanswered) {
        let now = self.m.clock().now();
        if let Some(text) = self.skipped.note(now, name, why) {
            let text = format!("line {}: {text}", self.read.lines);
            self.it.warn_beside(&text);
            self.output.push(format!("warning: {text}"));
        }
    }

    /// Neither cancelled nor stopped by the machine.
    fn goes_on(&self) -> bool {
        !self.flags().cancel.load(Ordering::SeqCst)
            && crate::macros::machine_stop(self.m, false).is_none()
    }

    /// Run a plugin command's session inside the job: between its
    /// operations cancel, pause and console lines are served as between
    /// file lines, so a paused job takes no operation until it resumes. An
    /// error fails the line, and the job with it (motion stopped, heaters
    /// and fans off, as for any failed line). The file's modes (`G90`,
    /// `M83`, ...) are as before on every end.
    fn session(
        &mut self,
        s: &mut dyn PluginSession,
        cb: &mut dyn FnMut(&JobStatus),
    ) -> Result<Flow, String> {
        let modes = (self.it.absolute, self.it.relative_e);
        let r = self.session_loop(s, cb);
        (self.it.absolute, self.it.relative_e) = modes;
        r
    }

    fn session_loop(
        &mut self,
        s: &mut dyn PluginSession,
        cb: &mut dyn FnMut(&JobStatus),
    ) -> Result<Flow, String> {
        let mut silent = Duration::ZERO;
        let ended = |s: &mut dyn PluginSession, f: Flow| {
            s.end(match &f {
                Flow::Fail(why) => why,
                _ => "job cancelled",
            });
            Ok(f)
        };
        loop {
            // Pause, cancel and console lines, and room for one item: as
            // before every file line.
            match self.room(cb) {
                Flow::Go => {}
                f => return ended(s, f),
            }
            if let Some(why) = crate::macros::machine_stop(self.m, false) {
                return ended(s, Flow::Fail(why));
            }
            if let Err(why) = s.alive() {
                s.end(&why);
                return Err(why);
            }
            self.refresh(cb, false);
            let op = match next_op(self.m, s, &mut silent)? {
                None => continue,
                Some(SessionNext::Done(r)) => {
                    self.output.extend(r?);
                    return Ok(Flow::Go);
                }
                Some(SessionNext::Op(op)) => op,
            };
            let from = self.output.len();
            let r = match op {
                SessionOp::Gcode(l) => one_line(&l).and_then(|()| self.session_line(&l, cb)),
                SessionOp::Idle => self.session_exec(Command::WaitIdle, cb),
                SessionOp::Home(p) => {
                    crate::plugin::home_command(&p.axes).and_then(|c| self.session_exec(c, cb))
                }
                SessionOp::Move(p) => match self.it.move_pieces(self.m, &p) {
                    Err(e) => Err(e),
                    Ok(mut run) => loop {
                        match run.step(self.m) {
                            Ok(true) => match self.room(cb) {
                                Flow::Go => {}
                                f => break Ok(f),
                            },
                            Ok(false) => break Ok(Flow::Go),
                            Err(e) => break Err(e.to_string()),
                        }
                    },
                },
                op => self.it.session_op(self.m, op).map(|o| {
                    self.output.extend(o);
                    Flow::Go
                }),
            };
            match r {
                Ok(Flow::Go) => {
                    let out = self.output.get(from..).unwrap_or_default().to_vec();
                    s.answer(self.m, Ok(out));
                }
                Ok(f) => return ended(s, f),
                Err(e) => s.answer(self.m, Err(e)),
            }
        }
    }

    fn session_exec(&mut self, c: Command, cb: &mut dyn FnMut(&JobStatus)) -> Result<Flow, String> {
        self.exec(c, cb).map_err(|e| e.to_string())
    }

    /// One G-code line of a session, run as a line of the file.
    fn session_line(&mut self, l: &str, cb: &mut dyn FnMut(&JobStatus)) -> Result<Flow, String> {
        if let Some((def, args)) = crate::macros::called(&self.m.config().macros, l) {
            return self.run_macro(def, &args?, self.read.lines, cb);
        }
        let Some(c) = parse_line_with(&self.m.config(), l)? else {
            return Ok(Flow::Go);
        };
        self.it.lines += 1;
        self.session_exec(c, cb)
    }

    /// [`Machine::wait_temperature`]'s rule (within the tolerance for the
    /// window, at most the timeout, then that heater off), with pause and
    /// cancel looked at every 100 ms. A pause here pauses at once (nothing
    /// is queued: the wait flushed motion); resume restarts the wait.
    fn wait_heater(&mut self, name: &str, w: TempWait, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        let clk = self.m.clock().clone();
        let mut t0 = clk.now();
        let mut inside: Option<Instant> = None;
        loop {
            if self.flags().cancel.load(Ordering::SeqCst) {
                return self.cancel(cb);
            }
            self.serve_console();
            if self.flags().pause.swap(false, Ordering::SeqCst) {
                match self.paused_loop(cb) {
                    Flow::Go => {
                        t0 = clk.now();
                        inside = None;
                    }
                    f => return f,
                }
            }
            if let State::Faulted(r) = self.m.state() {
                return Flow::Fail(format!("machine faulted: {r}"));
            }
            let h = self.m.temperatures().into_iter().find(|h| h.name == name);
            let Some(h) = h else {
                return Flow::Fail(format!("no heater `{name}`"));
            };
            if h.target <= 0.0 {
                return Flow::Fail(format!("heater `{name}` turned off while waiting for it"));
            }
            if h.temp.is_some_and(|t| (t - h.target).abs() <= w.tolerance) {
                let s = *inside.get_or_insert(clk.now());
                if clk.elapsed(s) >= w.window {
                    return Flow::Go;
                }
            } else {
                inside = None;
            }
            if clk.elapsed(t0) >= w.timeout {
                let _ = self.m.set_temperature(name, 0.0);
                return Flow::Fail(format!(
                    "heater `{name}` did not reach {:.1} °C ± {} within {:?}; heater turned off",
                    h.target, w.tolerance, w.timeout
                ));
            }
            self.refresh(cb, false);
            clk.sleep(POLL);
        }
    }

    /// `TEMPERATURE_WAIT` in a job: the machine's range poll every 100 ms
    /// (never past the deadline), with cancel, console lines and pause
    /// looked at first. The deadline is the one `begin_temperature_range`
    /// started: a pause does not stop or renew it ([`Self::range_paused`]).
    /// Any poll error (timeout, abort, fault, shutdown, a sensor fault)
    /// fails the job; its cleanup turns heaters and free fans off (not
    /// after a fault, whose own path did).
    fn wait_range(&mut self, w: &mut RangeWait, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        let clk = self.m.clock().clone();
        loop {
            if self.flags().cancel.load(Ordering::SeqCst) {
                return self.cancel(cb);
            }
            self.serve_console();
            if self.flags().pause.swap(false, Ordering::SeqCst)
                && let Some(f) = self.range_paused(w, cb)
            {
                return f;
            }
            match self.m.poll_temperature_range(w) {
                Ok(Some(_)) => return Flow::Go,
                Ok(None) => {}
                Err(e) => return Flow::Fail(e.to_string()),
            }
            self.refresh(cb, false);
            clk.sleep(w.sleep_for(clk.now()));
        }
    }

    /// A pause inside `TEMPERATURE_WAIT`: Pausing until the motion queued
    /// before the wait has run, then Paused. The wait's deadline keeps
    /// running: every pass polls the wait for its errors (expiry, abort,
    /// fault, a sensor fault), so a wait that times out while paused fails
    /// the job; a reading in range is not acted on until resume. `None`:
    /// resumed (the wait goes on with its original deadline).
    fn range_paused(&mut self, w: &mut RangeWait, cb: &mut dyn FnMut(&JobStatus)) -> Option<Flow> {
        let clk = self.m.clock().clone();
        self.set_state(JobState::Pausing);
        self.refresh(cb, true);
        let mut paused = false;
        loop {
            let t = clk.now();
            if self.flags().cancel.load(Ordering::SeqCst) {
                return Some(self.cancel(cb));
            }
            self.serve_console();
            if self.flags().resume.swap(false, Ordering::SeqCst) {
                self.flags().pause.store(false, Ordering::SeqCst);
                self.set_state(JobState::Running);
                self.refresh(cb, true);
                return None;
            }
            if let Err(e) = self.m.poll_temperature_range(w) {
                return Some(Flow::Fail(e.to_string()));
            }
            if !paused && self.m.queue_health().idle {
                paused = true;
                self.set_state(JobState::Paused);
                self.refresh(cb, true);
            }
            self.refresh(cb, false);
            clk.sleep(w.sleep_for(clk.now()));
            self.paused += clk.elapsed(t);
        }
    }

    fn flags(&self) -> &Flags {
        &self.handle.flags
    }

    /// Between lines: act on the flags.
    fn check(&mut self, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        if self.flags().cancel.load(Ordering::SeqCst) {
            return self.cancel(cb);
        }
        self.serve_console();
        if self.flags().pause.swap(false, Ordering::SeqCst) {
            self.set_state(JobState::Pausing);
            self.refresh(cb, true);
            let clk = self.m.clock().clone();
            let p0 = clk.now();
            // Drain: the queued motion (bounded by the queue's
            // `MAX_PLANNED_AHEAD`) runs to its end at rest. Cancel acts at
            // once; resume drops the pending pause and goes on reading.
            loop {
                if self.flags().cancel.load(Ordering::SeqCst) {
                    self.paused += clk.elapsed(p0);
                    return self.cancel(cb);
                }
                self.serve_console();
                if self.flags().resume.swap(false, Ordering::SeqCst) {
                    self.paused += clk.elapsed(p0);
                    self.set_state(JobState::Running);
                    self.refresh(cb, true);
                    return Flow::Go;
                }
                if let State::Faulted(r) = self.m.state() {
                    return Flow::Fail(format!("machine faulted while pausing: {r}"));
                }
                if self.m.queue_health().idle {
                    break;
                }
                self.refresh(cb, false);
                clk.sleep(POLL);
            }
            // Idle: collect a queue stop or fault, if any.
            let r = self.m.wait_idle();
            self.paused += clk.elapsed(p0);
            if let Err(e) = r {
                return self.fail(e.to_string());
            }
            // Paused in the drain before a flush command: that line has
            // not run yet. A macro job's `line_start` is before its one
            // call line: its done point stays (its progress is its own).
            self.done_set(if self.in_flush && !self.opts.macro_job {
                FilePoint {
                    progress: self.read.progress,
                    ..self.line_start
                }
            } else {
                self.read
            });
            return self.paused_loop(cb);
        }
        self.flags().resume.store(false, Ordering::SeqCst);
        Flow::Go
    }

    /// Paused until resume (Go) or cancel.
    fn paused_loop(&mut self, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        let clk = self.m.clock().clone();
        // No `resume` clear here: a resume set between the pause draining
        // going idle and this point (during `wait_idle`, say) must not be
        // dropped on entering the paused state; the loop's first
        // `resume.swap(false)` picks it up.
        self.set_state(JobState::Paused);
        self.refresh(cb, true);
        loop {
            let t = clk.now();
            if self.flags().cancel.load(Ordering::SeqCst) {
                return self.cancel(cb);
            }
            self.serve_console();
            if self.flags().resume.swap(false, Ordering::SeqCst) {
                self.flags().pause.store(false, Ordering::SeqCst);
                self.set_state(JobState::Running);
                self.refresh(cb, true);
                return Flow::Go;
            }
            if let State::Faulted(r) = self.m.state() {
                return Flow::Fail(format!("machine faulted while paused: {r}"));
            }
            self.refresh(cb, false);
            clk.sleep(POLL);
            self.paused += clk.elapsed(t);
        }
    }

    /// Run the console lines that wait, in order, each answered as it
    /// ends. A line takes effect at the planning point (after everything
    /// the job has already handed to the machine), except heater and fan
    /// changes, which take effect at once.
    fn serve_console(&mut self) {
        loop {
            let Some((line, reply)) = lock_inbox(&self.handle.inbox).items.pop_front() else {
                return;
            };
            let t = self.m.clock().now();
            let r = self.console_line(&line);
            reply(r);
            // It waited for a plugin: the job feeds the queue before the next
            // line may do the same.
            if self.m.clock().elapsed(t) >= POLL / 4 && !self.m.queue_health().idle {
                return;
            }
        }
    }

    /// One console line during the job (what it may
    /// do while a job runs).
    fn console_line(&mut self, line: &str) -> Result<Vec<String>, InjectError> {
        if let Some((def, args)) = crate::macros::called(&self.m.config().macros, line) {
            let args = args.map_err(InjectError::Refused)?;
            return self.console_macro(def, &args);
        }
        self.console_command(parse_line_with(&self.m.config(), line), false)
    }

    /// A parsed console line, or a line a console macro yields (never a
    /// macro call: the run entered those), through the allow-list.
    fn console_command(
        &mut self,
        parsed: Result<Option<Command>, String>,
        in_macro: bool,
    ) -> Result<Vec<String>, InjectError> {
        let c = match parsed {
            Err(msg) => return Err(InjectError::Refused(msg)),
            Ok(None) => return Ok(Vec::new()),
            Ok(Some(c)) => c,
        };
        let failed = |e: MachineError| InjectError::Failed(e.to_string());
        let printing = matches!(
            self.handle.status().state,
            JobState::Running | JobState::Pausing
        );
        match c {
            // Immediate, not at the print time of the planning point.
            Command::SetTemp {
                bed,
                target,
                wait: None,
                tool,
            } => {
                let name = temp_heater(self.m, bed, tool).map_err(failed)?;
                if printing && let Some(min) = self.extrusion_min(&name)
                    && target < min
                {
                    return Err(InjectError::Refused(format!(
                        "heater `{name}` to {target} °C while the job prints: below the extrusion minimum ({min} °C), the next extruding move would fault the machine; pause the job first"
                    )));
                }
                self.m.set_temperature(&name, target).map_err(failed)?;
                Ok(Vec::new())
            }
            Command::Fan { index, duty } => {
                let name = fan_name(self.m, index).map_err(failed)?;
                self.m.set_fan(&name, duty).map_err(failed)?;
                Ok(Vec::new())
            }
            // SET_FAN_SPEED (user decision 2026-12-03): as M106, at once; a fan
            // bound by `with-motors` or `cool` is refused by `set_fan`.
            Command::NamedFan { name, duty } => {
                self.m.set_fan(&name, duty).map_err(failed)?;
                Ok(Vec::new())
            }
            // From a macro: the daemon takes a typed `M112` before it gets
            // here.
            c @ Command::EmergencyStop => {
                Ok(self.it.execute(self.m, c).map_err(failed)?.into_iter().collect())
            }
            // Read only, or the job's own factors (the stated intent of
            // M220/M221 during a print): through the job's interpreter.
            c @ (Command::ReportTemps
            | Command::ReportPosition
            | Command::SpeedFactor(_)
            | Command::FlowFactor(_)
            | Command::Led { .. }
            | Command::Pixels { .. }
            | Command::GetGcodeOffset
            | Command::Nothing) => Ok(self.it.execute(self.m, c).map_err(failed)?.into_iter().collect()),
            // It moves nothing and waits for nothing.
            Command::Plugin {
                name,
                args,
                still: true,
            } => match self.still(&name, &args, false) {
                Ok(Ok(out)) => Ok(out),
                Ok(Err(e)) => Err(InjectError::Failed(format!("{name}: {e}"))),
                // As from a file; a typed line has its own answer.
                Err(NotRun::NoAnswer(why)) if in_macro && self.goes_on() => {
                    self.skip(&name, &why);
                    Ok(vec![format!("warning: {name}: {why}; skipped")])
                }
                Err(NotRun::NoAnswer(e)) => Err(InjectError::Failed(format!("{name}: {e}"))),
                Err(NotRun::Bad(e)) => Err(InjectError::Refused(e)),
            },
            // The live offset (user decision 2026-12-03): applies at the
            // next move the job plans; MOVE=1 is refused by the interpreter.
            c @ Command::SetGcodeOffset { .. } => {
                Ok(self.it.execute(self.m, c).map_err(failed)?.into_iter().collect())
            }
            // Exclude an object of this job, or list them: the next line
            // the job reads honours it.
            c @ Command::Object(ObjectCommand::Exclude(_)) => {
                Ok(self.it.execute(self.m, c).map_err(failed)?.into_iter().collect())
            }
            // As M104: at once, with the same extrusion-minimum refusal.
            Command::NamedHeater { name, target } => {
                if printing && let Some(min) = self.extrusion_min(&name)
                    && target < min
                {
                    return Err(InjectError::Refused(format!(
                        "heater `{name}` to {target} °C while the job prints: below the extrusion minimum ({min} °C), the next extruding move would fault the machine; pause the job first"
                    )));
                }
                self.m.set_temperature(&name, target).map_err(failed)?;
                Ok(Vec::new())
            }
            // Every heater off: when paused, at once; while printing only
            // if no extruder heater has an extrusion minimum (0 °C would
            // fail the next extruding move). A refusal changes nothing.
            Command::TurnOffHeaters => {
                if printing {
                    let cfg = self.m.config();
                    if let Some((name, min)) = cfg
                        .heaters
                        .iter()
                        .find_map(|h| self.extrusion_min(&h.name).map(|m| (h.name.clone(), m)))
                        .filter(|(_, min)| 0.0 < *min)
                    {
                        return Err(InjectError::Refused(format!(
                            "TURN_OFF_HEATERS while the job prints: heater `{name}` at 0 °C is below the extrusion minimum ({min} °C), the next extruding move would fault the machine; pause the job first, or cancel it"
                        )));
                    }
                }
                self.m.turn_off_heaters().map_err(failed)?;
                Ok(Vec::new())
            }
            Command::SetTemp { wait: Some(_), .. } => Err(InjectError::Refused(
                "M109/M190 wait for the heater: not from the console while a job prints or is paused (M104/M140 set the target at once)".into(),
            )),
            Command::TemperatureWait { .. } => Err(InjectError::Refused(
                "TEMPERATURE_WAIT waits: not from the console while a job prints or is paused".into(),
            )),
            c => Err(InjectError::Refused(format!(
                "{} is not allowed from the console while a job prints or is paused (only M112, M104, M140, M105, M106, M107, M114, M220, M221, SET_FAN_SPEED, SET_HEATER_TEMPERATURE, TURN_OFF_HEATERS, SET_LED, SET_GCODE_OFFSET, GET_GCODE_OFFSET, EXCLUDE_OBJECT, and plugin commands with during-job in their manifest); cancel the job first",
                command_name(&c)
            ))),
        }
    }

    /// A macro called from the console during the job: every line it
    /// yields goes through the same allow-list as a typed line; the first
    /// refused or failed line ends it.
    ///
    /// It runs on the job's thread (from [`Self::serve_console`]), so the
    /// job feeds no motion while it runs. Before every step it looks at
    /// the job's cancel flag and the machine: a cancel ends it (answered
    /// [`InjectError::Cancelled`]; the job then cancels at its next
    /// check), so does a fault or an emergency stop. A pause request is
    /// left for the job: the macro cannot move the toolhead, so it runs to
    /// its end (bounded by the run's `WHILE` budget) and the job pauses at
    /// its next check after it. A nested console macro is a call inside
    /// this run, so it is covered by the same checks.
    fn console_macro(
        &mut self,
        def: std::sync::Arc<kiseki_config::macros::MacroDef>,
        args: &[kiseki_config::macros::Arg],
    ) -> Result<Vec<String>, InjectError> {
        use crate::macros::{MacroRun, Yield};
        let mut run = MacroRun::start(def, args, self.m, &self.it, self.state_word())
            .map_err(InjectError::Refused)?;
        let was_stopped = crate::macros::is_stopped(self.m);
        let mut out = Vec::new();
        loop {
            let stop = if self.flags().cancel.load(Ordering::SeqCst) {
                Some(InjectError::Cancelled("job cancelled".into()))
            } else {
                crate::macros::machine_stop(self.m, was_stopped).map(InjectError::Failed)
            };
            if let Some(e) = stop {
                run.unwind(&mut self.it);
                return Err(e);
            }
            let word = self.state_word();
            let r = match run.next(self.m, &mut self.it, word) {
                Ok(None) => {
                    return Ok(out);
                }
                Ok(Some(y @ (Yield::Line(_) | Yield::Command(..)))) => {
                    let Some((t, parsed)) = y.parsed() else {
                        continue;
                    };
                    match self.console_command(parsed, true) {
                        Ok(o) => {
                            out.extend(o);
                            Ok(())
                        }
                        Err(e) => Err(match e {
                            InjectError::Refused(s) => InjectError::Refused(format!("{t}: {s}")),
                            InjectError::Failed(s) => InjectError::Failed(format!("{t}: {s}")),
                            e => e,
                        }),
                    }
                }
                Ok(Some(Yield::Echo(s))) => {
                    out.push(s);
                    Ok(())
                }
                Ok(Some(_)) => Ok(()),
                Err(e) => Err(InjectError::Failed(e)),
            };
            if let Err(e) = r {
                let at = run.location();
                run.unwind(&mut self.it);
                return Err(match e {
                    InjectError::Refused(s) => InjectError::Refused(format!("{at}: {s}")),
                    InjectError::Failed(s) => InjectError::Failed(format!("{at}: {s}")),
                    e => e,
                });
            }
        }
    }

    /// The extrusion minimum of the extruder `heater` melts for (`None`:
    /// no extruder uses it, or cold extrusion is allowed).
    fn extrusion_min(&self, heater: &str) -> Option<f64> {
        self.m.extrusion_minimum(heater)
    }

    fn cancel(&mut self, cb: &mut dyn FnMut(&JobStatus)) -> Flow {
        self.set_state(JobState::Cancelling);
        self.refresh(cb, true);
        match self.m.stop_motion("job cancelled") {
            Ok(()) => Flow::Cancel,
            Err(e) => Flow::Fail(format!("cancel: {e}")),
        }
    }

    /// A job error: if the machine is still Ready, stop motion cleanly.
    fn fail(&mut self, e: String) -> Flow {
        if matches!(self.m.state(), State::Ready) {
            let _ = self.m.stop_motion("job failed");
        }
        Flow::Fail(e)
    }

    /// Every heater and every free fan (no heater link) off.
    fn all_off(&mut self) {
        let cfg = self.m.config();
        for h in &cfg.heaters {
            if let Err(e) = self.m.set_temperature(&h.name, 0.0) {
                self.output
                    .push(format!("warning: heater `{}` off: {e}", h.name));
            }
        }
        for f in cfg
            .fans
            .iter()
            .filter(|f| f.heater.is_none() && f.bound().is_none())
        {
            if let Err(e) = self.m.set_fan(&f.name, 0.0) {
                self.output
                    .push(format!("warning: fan `{}` off: {e}", f.name));
            }
        }
    }

    /// `;LAYER:n` (0-based) comments number the layers when present.
    /// Returns whether the layer changed.
    fn layer_of(&mut self, line: &str) -> bool {
        let t = line.trim();
        if let Some(n) = t.strip_prefix(";LAYER:")
            && let Ok(n) = n.trim().parse::<u32>()
        {
            self.layer_comments = true;
            self.read.layer = Some(n + 1);
            return true;
        }
        false
    }

    /// Without layer comments: a new layer starts at the first extruding
    /// move at a Z above the current layer's (z-hops do not extrude).
    /// Returns whether the layer changed; the caller queues the mark after
    /// [`Self::room`], as for every mark (the move just queued may have
    /// filled the planner).
    fn z_layer(&mut self, e_before: f64) -> bool {
        if self.it.e <= e_before + 1e-9 {
            return false;
        }
        let Ok(q) = self.m.queued_pose() else {
            return false;
        };
        // A z-hop of G10 is not a layer.
        let z = q[2] - self.it.hop;
        if self.layer_z.is_none_or(|l| z > l + 1e-6) {
            self.layer_z = Some(z);
            self.read.layer = Some(self.read.layer.unwrap_or(0) + 1);
            return true;
        }
        false
    }

    /// Queue a marker: when print time reaches it, the executed view is
    /// this line. The error is a stop of the queue, which the queue tells
    /// once, to whoever calls it next. A marker that cannot be queued for
    /// another reason is none: a fault stays, so the next line meets it, and
    /// a file may have released the motors.
    fn mark(&mut self) -> Result<(), MachineError> {
        self.since_mark = 0;
        let (d, p) = (self.done.clone(), self.read);
        let r = self.m.queue_action(
            Duration::ZERO,
            Box::new(move |_| {
                if let Ok(mut g) = d.lock() {
                    *g = p;
                }
                Ok(())
            }),
        );
        match r {
            Err(e @ MachineError::Stopped(_)) => Err(e),
            _ => Ok(()),
        }
    }

    fn done_set(&self, p: FilePoint) {
        if let Ok(mut g) = self.done.lock() {
            *g = p;
        }
    }

    /// `printer.job.state` for a macro run now: the job's real state in
    /// the model's words ([`JobState::word`]).
    fn state_word(&self) -> &'static str {
        self.handle
            .status
            .lock()
            .map_or("running", |g| g.state.word())
    }

    fn set_state(&self, s: JobState) {
        if let Ok(mut g) = self.handle.status.lock() {
            g.state = s;
        }
    }

    /// Refresh the status snapshot (at most every `status_interval` unless
    /// `force`) and call back.
    fn refresh(&mut self, cb: &mut dyn FnMut(&JobStatus), force: bool) {
        let now = self.m.clock().now();
        if !force
            && self
                .last_refresh
                .is_some_and(|t| now.saturating_duration_since(t) < self.opts.status_interval)
        {
            return;
        }
        self.last_refresh = Some(now);
        let done = self.done.lock().map_or_else(|p| *p.into_inner(), |g| *g);
        let heaters = self
            .m
            .temperatures()
            .into_iter()
            .map(|h| HeaterReading {
                name: h.name,
                temp: h.temp,
                target: h.target,
            })
            .collect();
        let z = self.m.position().toolhead[2];
        let queue = self.m.queue_health();
        let elapsed = now.saturating_duration_since(self.t0);
        let snap = {
            let Ok(mut g) = self.handle.status.lock() else {
                return;
            };
            g.read = self.read;
            g.done = done;
            g.z = z;
            g.elapsed = elapsed;
            g.paused = self.paused;
            g.heaters = heaters;
            g.waiting = self.waiting.clone();
            g.queue = queue;
            g.remaining = g.fraction().filter(|f| *f >= 0.01).map(|f| {
                let active = elapsed.saturating_sub(self.paused).as_secs_f64();
                Duration::from_secs_f64((active * (1.0 - f) / f).clamp(0.0, 1e7))
            });
            g.clone()
        };
        cb(&snap);
    }
}

/// Commands that wait for every queued move to run before they act (a
/// flush point): the job runner drains before them ([`Runner::drain`]).
/// A command that flushes only sometimes (pressure advance, input
/// shaping) is not listed; it keeps its own wait.
pub(crate) fn flushes(c: &Command) -> bool {
    matches!(
        c,
        Command::WaitIdle
            | Command::SetTemp { wait: Some(_), .. }
            | Command::Home(_)
            | Command::HomeZ(_)
            | Command::Enable
            | Command::Disable
            | Command::ForceMove(..)
            | Command::ForceMoveStepper { .. }
            | Command::StepperBuzz(_)
            | Command::Plugin { still: false, .. }
            | Command::SetTmcField { .. }
            | Command::ZTiltAdjust(_)
            | Command::QuadGantryLevel(_)
            | Command::StallGuardTune { .. }
            | Command::LoadCellRead { .. }
            | Command::LoadCellCalibrateDelay { .. }
            | Command::BedMeshCalibrate { .. }
            | Command::Probe(_)
            | Command::BedMeshClear
    )
}

/// What a refused console line was, for the message.
fn command_name(c: &Command) -> String {
    match c {
        Command::Move { .. } => "a move (G0/G1)".into(),
        Command::Arc { .. } => "an arc (G2/G3)".into(),
        Command::Dwell(_) => "G4".into(),
        Command::Home(_) => "homing (G28, HOME_AXIS)".into(),
        Command::HomeZ(_) => "HOME_AXIS".into(),
        Command::Absolute => "G90".into(),
        Command::Relative => "G91".into(),
        Command::SetPosition { .. } => "G92".into(),
        Command::Retract => "G10".into(),
        Command::Unretract => "G11".into(),
        Command::AbsoluteE => "M82".into(),
        Command::RelativeE => "M83".into(),
        Command::Enable => "M17".into(),
        Command::Disable => "M18/M84".into(),
        Command::WaitIdle => "M400".into(),
        Command::Recover => "M999".into(),
        Command::ForceMove(..) | Command::ForceMoveStepper { .. } => "FORCE_MOVE".into(),
        Command::StepperBuzz(_) => "STEPPER_BUZZ".into(),
        Command::SetTmcField { .. } => "SET_TMC_FIELD".into(),
        Command::ZTiltAdjust(_) => "Z_TILT_ADJUST".into(),
        Command::QuadGantryLevel(_) => "QUAD_GANTRY_LEVEL".into(),
        Command::StallGuardTune { .. } => "STALLGUARD_TUNE".into(),
        Command::LoadCellRead { .. } => "LOAD_CELL_READ".into(),
        Command::LoadCellCalibrateDelay { .. } => "LOAD_CELL_CALIBRATE_DELAY".into(),
        Command::BedMeshCalibrate { .. } => "BED_MESH_CALIBRATE".into(),
        Command::Probe(_) => "PROBE".into(),
        Command::BedMeshClear => "BED_MESH_CLEAR".into(),
        Command::PressureAdvance { .. } => "SET_PRESSURE_ADVANCE/M900".into(),
        Command::InputShaper { .. } => "SET_INPUT_SHAPER".into(),
        Command::VelocityLimit { .. } => "SET_VELOCITY_LIMIT".into(),
        Command::SelectTool(n) => format!("T{n}"),
        Command::Unknown(n) => format!("`{n}`"),
        Command::Plugin { name, .. } => format!("the plugin command {name}"),
        Command::Object(_) => "an object label (EXCLUDE_OBJECT_DEFINE/_START/_END)".into(),
        _ => "this command".into(),
    }
}

/// Longest line read, bytes: a longer one ends the job (bounds memory on
/// a malformed file). PROPOSED 64 KiB.
const MAX_LINE: usize = 64 * 1024;

/// Read one line (with its newline) as bytes; 0 at the end.
fn read_line_bytes(input: &mut dyn BufRead, out: &mut Vec<u8>) -> std::io::Result<usize> {
    let n = input.take(MAX_LINE as u64 + 1).read_until(b'\n', out)?;
    if n > MAX_LINE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("a line is longer than {MAX_LINE} bytes"),
        ));
    }
    Ok(n)
}

/// Run `f`; a panic becomes `Err(message)`. The unwinding of a virtual
/// world that ends continues.
fn catch<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Ok(r),
        Err(p) => {
            let clock = kiseki_time::current();
            if p.is::<kiseki_time::WorldShutdown>() || clock.world().is_some_and(|w| w.ending()) {
                resume_unwind(p);
            }
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            Err(format!("panicked: {msg}"))
        }
    }
}

fn m_err_io(e: std::io::Error) -> String {
    format!("reading the file: {e}")
}
