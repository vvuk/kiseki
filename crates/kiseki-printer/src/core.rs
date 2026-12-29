// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon core: session, command queue, intake, publisher
//!. Everything here takes
//! time and blocks only through `kiseki_time`.
//!
//! Threads (spawned through the clock):
//!
//! * **command** (participant): brings the session up, then executes the
//!   queued commands one at a time; every blocking machine call happens
//!   here and nowhere else. A print job occupies it until the job's final
//!   state.
//! * **intake** (participant, wakes with a deadline of [`INTAKE_POLL`]):
//!   takes requests out of the inbox; answers reads from the published
//!   state and the kept event log (`log.get`); runs immediate commands
//!   (`estop`, `machine.abort`, `queue.clear`, job pause/resume/cancel);
//!   puts queued commands (`config.reload` among them) on the command
//!   queue.
//! * **files** (participant): `files.list` and `files.delete`, so that
//!   directory I/O never sits on the intake in front of an `estop`
//!   (slice 3a). Uploads are written by the server's connection threads
//!   ([`crate::files::store`]), which ask [`DaemonHandle::file_in_use`].
//! * **publisher** (daemon participant): every [`STATE_INTERVAL`] and on a
//!   kick, one look at the machine if its lock is free (it never waits for
//!   it); builds the object model and the state document (a view of it),
//!   derives events, hands each object subscriber its delta.
//!
//! The emergency stop is a latch ([`Live::latched`]): see [`intake`]'s
//! `estop` arm.
//!
//! Clients are [`Sink`]s: whatever a core thread hands them must never
//! block (the server's are bounded queues, [`LocalClient`] is a monitor).

use crate::convert;
use crate::eddy::{self, EddyLive, EddyOpen};
use crate::files;
use crate::journal::{self, Journal};
use crate::model;
use kiseki_api::objects::{self as objects, Model, ObjectsDelta, Selection};
use kiseki_api::{
    AbortEffect, AbortResult, Ack, ApiError, BatchDeviceStats, BatchFailure, BatchOutput,
    BatchResult, BatchStats, Call, Class, ConfigState, ConsoleEntry, ErrorCode, EstopResult, Event,
    FilesDeleteResult, FilesResult, Hello, JobReport, JobStartResult, LOG_PAGE_DEFAULT,
    LOG_PAGE_MAX, Level, LogGetParams, LogResult, METHODS, Notification, OutputResult,
    QueueClearResult, QueueState, ReloadOutcome, ReloadResult, Response, ServerMessage, Session,
    StateDoc, Summary, Topic, TopicsResult,
};
use kiseki_config::PrinterConfig;
use kiseki_gcode::job::{InjectError, Job, JobHandle, JobOptions, JobState};
use kiseki_gcode::macros::{ObjectSource, ObjectSourceRef};
use kiseki_gcode::outputs::Beside;
use kiseki_gcode::{
    Command, GcodeError, GcodeOffset, Interpreter, MotionFactors, OffsetChange, UnknownPolicy,
};
use kiseki_machine::telemetry::{BoundTap, Tap};
use kiseki_machine::{
    EddyProbeSessionInfo, FanStatus, Machine, MachineError, MachineLink, MachineOptions, State,
    Status, StopBy,
};
use kiseki_time::{Clock, Joiner, Monitor};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

#[path = "core_driver.rs"]
mod driver;
#[path = "core_ext.rs"]
mod ext;
#[path = "core_flash.rs"]
mod flash;

pub use ext::{
    CRASH_LIMIT, CRASH_WINDOW, HostIo, HostLimits, HostMessage, MAX_HOST_MESSAGE, SocketIo,
};

/// A test hook of a flash job ([`FlashHookAt`]).
type FlashHook = Arc<dyn Fn() + Send + Sync>;

/// Where a test hook runs in a flash job (on the command thread).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashHookAt {
    /// Just before the session ends (the last checks are done).
    SessionEnd,
    /// After the session's end, just before the decision to start the
    /// tool ([`DaemonHandle::set_flash_hook`]).
    Commit,
    /// After the decision, just before the tool is started.
    Spawn,
}

/// How often the intake looks at the inbox when nothing wakes it (a
/// thread outside a virtual world does not: see [`DaemonHandle::submit`]).
pub const INTAKE_POLL: Duration = Duration::from_millis(10);
/// Longest interval between two state documents (the publisher's period),
/// and the shortest default interval between two `objects` deltas that
/// are not urgent. The machine part of a document can be
/// older while an operation holds the machine lock (`machine_age_s`).
pub const STATE_INTERVAL: Duration = Duration::from_millis(250);
/// Commands that may wait in the queue; one more is refused `busy`.
pub const QUEUE_BOUND: usize = 64;
/// Requests one client may have waiting for the intake; one more is
/// refused `busy` at once (an `estop` is always taken).
pub const INBOX_BOUND: usize = 256;
/// Events kept (and replayed to a new `event` subscriber).
pub const EVENT_LOG: usize = 500;
/// Bytes one event's message is cut to (live and kept; a cut one ends in
/// `" (truncated)"`).
pub const EVENT_TEXT_KEPT: usize = 4096;
/// Serialised bytes the whole kept event log may hold, counted as
/// [`CONSOLE_LOG_BYTES`] is.
pub const EVENT_LOG_BYTES: usize = 256 * 1024;
/// Console entries kept (and replayed to a new `console` subscriber).
pub const CONSOLE_LOG: usize = 200;
/// Bytes of one kept console entry's `line` copy (its `output` is kept to
/// [`CONSOLE_OUTPUT_KEPT`] lines each at [`CONSOLE_TEXT_KEPT`]). A
/// client-sized line (up to [`crate::server::MAX_REQUEST`]) is truncated to
/// this in the kept copy.
pub const CONSOLE_LINE_KEPT: usize = 4096;
/// Output lines of one kept console entry.
pub const CONSOLE_OUTPUT_KEPT: usize = 50;
/// Bytes one kept output line and one kept `error` message are each cut
/// to (a character boundary, marked `truncated`), so one long line or
/// error cannot evict the whole kept log.
pub const CONSOLE_TEXT_KEPT: usize = 4096;
/// Serialised bytes the whole kept console log may hold, counted as sent
/// ([`ServerMessage::to_line`], so an escaped control character costs 6,
/// not 1): a replay to a new subscriber is at most this plus one framing
/// byte per entry (≤ [`CONSOLE_LOG`]): 262 144 + 200 = 262 344 bytes. One
/// `subscribe` may also replay the event log ([`EVENT_LOG_BYTES`] +
/// [`EVENT_LOG`] = 262 644 bytes): both, with the subscribe response and one
/// objects delta, stay well under [`crate::server::MAX_BACKLOG`] (1 MiB).
pub const CONSOLE_LOG_BYTES: usize = 256 * 1024;
/// Serialised bytes one live `console` notification's entry is cut to
/// (line, output and error trimmed as needed, marked `truncated`), so a
/// client-sized line cannot close every console subscriber. The caller's
/// own response stays whole.
pub const CONSOLE_LIVE_BYTES: usize = 64 * 1024;
/// Output lines of a finished job kept in `last_job`.
pub const JOB_OUTPUT_KEPT: usize = 200;
/// Serialised bytes of them, the newest first: `last_job` goes to every
/// client that follows the objects, in one message with the largest mesh,
/// which must stay under [`crate::server::MAX_BACKLOG`].
pub const JOB_OUTPUT_BYTES: usize = 128 * 1024;
/// How often [`Daemon::shutdown`] repeats its cancel or abort while a
/// command is still running.
const SHUTDOWN_POLL: Duration = Duration::from_millis(20);
/// Shutdown polls (of [`SHUTDOWN_POLL`]) of cancel/abort before the
/// machine is halted instead: 1 s (PROPOSED).
const SHUTDOWN_HALT_AFTER: u32 = 50;
/// Shutdown polls after which the daemon closes even with a command still
/// running: 5 s (PROPOSED). The machine was halted 4 s before.
const SHUTDOWN_MAX_POLLS: u32 = 250;
/// How long [`Daemon::shutdown`] waits for each thread that can hang on
/// a file system (intake: the latch file; publisher) before it halts the
/// machine (heaters off) and closes the session without it; and for the
/// files thread, which is only waited for after the machine is closed
/// ("Shutdown").
pub const SHUTDOWN_JOIN_MAX: Duration = Duration::from_secs(2);
/// How long [`Daemon::shutdown`] waits, after the machine is closed, for
/// the journal writer to put the last record on disk.
pub const JOURNAL_FLUSH_MAX: Duration = Duration::from_secs(5);
/// The latch file's text when an estop overtook a recover's removal of it
/// and its own reason is not at hand.
const ESTOP_DURING_RECOVER: &str = "emergency stop (during a machine.recover)";
/// How often a bring-up is tried again while there is no session
/// (`no-device`; decision 6). Only then: after a fault or a lost link the
/// daemon waits for a `session.reconnect`.
pub const BRING_UP_RETRY: Duration = Duration::from_secs(2);
/// Bit rate the load of a simulated CAN bus is computed at (the
/// simulator does not model bit timing), bit/s.
const SIM_CAN_BIT_RATE: u64 = 1_000_000;
/// Bits of one 8-byte classic CAN frame, stuffing included (the figure
/// the load is computed with).
const CAN_FRAME_BITS: f64 = 125.0;
/// The reason of an API emergency stop (the machine's fault reason).
pub const ESTOP_REASON: &str = "emergency stop (api)";
/// The machine's fault reason after a SIGUSR1 emergency stop.
pub const ESTOP_SIGNAL_REASON: &str = "emergency stop (signal)";
/// The machine's fault reason after an `M112`.
pub const ESTOP_GCODE_REASON: &str = kiseki_gcode::ESTOP_REASON;

/// Lock, recovering the data of a poisoned lock.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The device links of a session, from a [`LinkSource`].
pub struct Links {
    /// One per device of the config, in its order.
    pub links: Vec<MachineLink>,
    /// Notes for the event log.
    pub notes: Vec<String>,
    /// Runs after the session's machine is gone (a simulator stops here).
    pub on_close: Option<Box<dyn FnOnce() + Send>>,
    /// A simulator's own figures for the diagnostics (`--sim`): read by
    /// the publisher outside the machine lock; must not block.
    pub sim: Option<SimDiagFn>,
}

/// Reads a simulator's figures ([`Links::sim`]).
pub type SimDiagFn = Arc<dyn Fn() -> convert::SimDiag + Send + Sync>;

/// Opens the device links for a bring-up: a simulated printer
/// ([`crate::sim_source`]) or the config's real devices
/// ([`crate::real_source`]). Called again for every bring-up (a retry in
/// `no-device`, a `session.reconnect`).
///
/// The second argument tells the event log of a long wait inside the
/// source (the CAN bring-up waiting for the devices' previous host).
pub type LinkSource = Box<
    dyn FnMut(&PrinterConfig, &kiseki_host::can_discovery::Progress) -> Result<Links, String>
        + Send,
>;

/// Loads the printer config again for a `config.reload` (`ks-printer`:
/// the same file, board directories and simulator adjustments as at
/// start): the config, or its diagnostics. Runs on the command thread.
pub type ConfigLoader = Box<dyn FnMut() -> Result<PrinterConfig, Vec<String>> + Send>;

/// The client id of requests that come from a signal (`SIGHUP`): never a
/// connection, so their answers go nowhere; the outcome is in the event
/// log.
pub const SIGNAL_CLIENT: ClientId = ClientId(0);

/// The least gap between two logged refusals of a signal reload.
const SIGNAL_REFUSAL_GAP_MS: u64 = 1000;

/// What a daemon is started with.
pub struct DaemonOptions {
    /// The printer's name (the config file's stem).
    pub printer: String,
    /// The config file, for the state document.
    pub config_file: String,
    /// The loaded config, or the diagnostics when it did not load (the
    /// daemon then stays in `config-error`).
    pub config: Result<PrinterConfig, Vec<String>>,
    /// Where the links come from.
    pub source: LinkSource,
    /// The device locks `source` keeps between sessions, which a flash
    /// job releases. `None`: it keeps none (a simulator).
    pub locks: Option<crate::DeviceLocks>,
    /// The G-code directory.
    pub gcode_dir: PathBuf,
    /// Machine options.
    pub machine: MachineOptions,
    /// Unknown-command policy of the console and of jobs.
    pub unknown: UnknownPolicy,
    /// A bound telemetry tap, started on the session's machine.
    pub telemetry: Option<BoundTap>,
    /// Job status interval (the `job` topic's rate).
    pub job_status_interval: Duration,
    /// Bring-up retry interval while there is no session (`None`: one
    /// bring-up at start, never retried by itself).
    pub retry: Option<Duration>,
    /// The file that keeps the emergency-stop latch across a restart
    /// (`ks-printer`: `estop-latched` in the data directory). Present at
    /// start: the daemon comes up latched. `None`: the latch lives in
    /// memory only.
    pub latch_file: Option<PathBuf>,
    /// Called once after a daemon thread failed and the machine was halted
    /// (`ks-printer` exits non-zero). `None`: the daemon stays up,
    /// latched, with the queue closed.
    pub on_fatal: Option<FatalHook>,
    /// How `config.reload` (and `SIGHUP`) loads the config again. `None`:
    /// `config.reload` is refused.
    pub reload: Option<ConfigLoader>,
    /// The job journal (`ks-printer`: `job.json` in the data
    /// directory): read at start (an unfinished job becomes the
    /// `interrupted` `last_job`), rewritten on every job state and layer
    /// change. `None`: no journal.
    pub journal_file: Option<PathBuf>,
    /// When the daemon started, UNIX seconds (`daemon.started_wall`);
    /// `None` under a virtual clock.
    pub started_wall: Option<f64>,
    /// The setup side (`setup.*` methods; the config's kind and structured
    /// diagnostics after every load). `None`: `setup.*` is unavailable and
    /// the config's kind is `ok` or `errors`.
    pub setup: Option<Arc<crate::setup::Setup>>,
    /// Start the extension hosts of the config's plugins, with these limits
    /// (`ks-printer`). `None`: a plugin has only the host that
    /// [`DaemonHandle::attach_host`] is given.
    pub run_plugins: Option<HostLimits>,
    /// Where each plugin's own directory is made (`ext.data_dir`); `None`:
    /// that is refused.
    pub plugin_data: Option<PathBuf>,
}

impl DaemonOptions {
    /// Options with the defaults for everything but the config and the
    /// link source.
    pub fn new(
        printer: impl Into<String>,
        config: Result<PrinterConfig, Vec<String>>,
        source: LinkSource,
        gcode_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            printer: printer.into(),
            config_file: String::new(),
            config,
            source,
            locks: None,
            gcode_dir: gcode_dir.into(),
            machine: MachineOptions::default(),
            unknown: UnknownPolicy::Harmless,
            telemetry: None,
            job_status_interval: Duration::from_millis(250),
            retry: Some(BRING_UP_RETRY),
            latch_file: None,
            on_fatal: None,
            reload: None,
            journal_file: None,
            started_wall: None,
            setup: None,
            run_plugins: None,
            plugin_data: None,
        }
    }
}

/// A connection, as the core numbers them (from 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClientId(pub u64);

/// Where a client's messages go. Called from core threads: must not block
/// (and must not block on the clock at all).
pub trait Sink: Send + Sync {
    /// Take one message. Must not block: it is called on the job
    /// runner's thread for the answers to console lines given during a
    /// job (section 16), where a wait would starve the planner.
    fn send(&self, m: &Arc<ServerMessage>);
}

struct ClientEntry {
    sink: Arc<dyn Sink>,
    topics: BTreeSet<Topic>,
    /// The connection's object selection (`objects.subscribe`).
    objects: Option<ObjSub>,
}

/// One connection's object subscription: what it selected and what it
/// was last sent (`docs/dev/09-host.md`, "The object model").
struct ObjSub {
    select: Selection,
    /// At least [`STATE_INTERVAL`] between two deltas.
    min_interval: Duration,
    /// The selected values as last sent (the subscribe answer, then every
    /// delta applied), by id.
    sent: BTreeMap<String, Value>,
    /// When the last delta went out.
    at: Option<Instant>,
}

/// The object model of the last build. `values` (every object as JSON) is
/// computed lazily: a pass with no object subscriber or reader never pays
/// for it (hwtest 307).
struct Built {
    model: Model,
    values: OnceLock<BTreeMap<String, Value>>,
}

impl Built {
    /// Every object as JSON, by id, computed once.
    fn values(&self) -> &BTreeMap<String, Value> {
        self.values.get_or_init(|| self.model.values())
    }
}

enum Incoming {
    Text(ClientId, String),
    Call(ClientId, u64, Call),
    /// An emergency stop from outside the API (SIGUSR1:
    /// [`DaemonHandle::estop_from_signal`]); nobody to answer.
    SignalEstop,
    /// `M112` in a file, a macro, a batch or a session was reached, or an
    /// emergency stop button was pressed: the machine halts itself (and the
    /// interpreter answers for its line); the rest of the stop (the latch,
    /// the queue) is the intake's.
    MachineEstop(StopBy),
    /// A `config.reload` from outside the API (SIGHUP:
    /// [`DaemonHandle::reload_from_signal`]); nobody to answer.
    SignalReload,
    /// An event from a thread outside the core (an upload finished on a
    /// server connection): logged by the intake.
    Note(Level, String),
    /// A host answered an `ext.invoke`: behind the calls it sent before.
    ExtReturned(ClientId, Response),
    /// A `session.call` of a host refused before the daemon core (its
    /// `needs`, not understood): answered in its turn.
    ExtRefused(ClientId, Option<u64>, ApiError),
    /// A client that owns the open session has left.
    Left(ClientId, String),
    /// A client no longer waits for its `job.start`
    /// ([`DaemonHandle::withdraw_start`]): behind the request itself.
    Withdraw(ClientId, u64),
}

/// Requests for the files thread.
#[derive(Default)]
struct FilesQueue {
    items: VecDeque<(ClientId, u64, Call)>,
    /// Test hook ([`DaemonHandle::hold_files`]): the files thread takes
    /// nothing while set (a slow file system).
    hold: bool,
    /// Test hook ([`DaemonHandle::stall_files_io`]): the files thread,
    /// having taken a request, does not return from its I/O while set,
    /// whatever `stop` says (a hung mount).
    stall: bool,
    stop: bool,
}

/// The journal writer's slot: the newest record wins (a record not yet
/// written is replaced, never queued behind), so a slow disk delays only
/// the journal, never the command thread.
#[derive(Default)]
struct JournalSlot {
    pending: Option<Journal>,
    /// The writer is inside a write.
    busy: bool,
    /// Test hook ([`DaemonHandle::hold_journal`]): the writer, having
    /// taken a record, does not finish writing it while set.
    hold: bool,
    /// A failed write was reported (once until a write succeeds).
    failed: bool,
    stop: bool,
}

/// File requests that may wait for the files thread; one more is refused
/// `busy`.
pub const FILES_BOUND: usize = 64;

struct Queued {
    client: ClientId,
    id: u64,
    call: Call,
    /// [`Live::estop_seq`] when the intake accepted it: an emergency stop
    /// since then cancels it.
    estop_seq: u64,
}

#[derive(Default)]
struct CmdQueue {
    items: VecDeque<Queued>,
    running: Option<&'static str>,
    /// [`Daemon::shutdown`] has begun: nothing more is taken from the
    /// queue.
    closing: bool,
    /// The command thread ends (after the intake and the publisher).
    stop: bool,
    /// Test hook ([`DaemonHandle::inject_panic`]): the command thread
    /// panics at its next look at the queue.
    inject: bool,
    /// A `machine.abort` arrived while the running command was taken:
    /// it does not start a machine operation (reset at every take).
    aborted: bool,
    /// A session is open and runs nothing that waits on the machine: a
    /// `machine.abort` only marks the command, and the session stops the
    /// motion by a planned stop (the machine's abort flag would fault it).
    session_quiet: bool,
    /// Test hook ([`DaemonHandle::hold_close`]): the command thread does
    /// not close the session at shutdown while set.
    hold_close: bool,
    /// Test hook ([`DaemonHandle::hold_commands`]): the command thread
    /// takes nothing from the queue while set.
    hold_take: bool,
    /// Test hook ([`DaemonHandle::hold_after_command`]): the command
    /// thread does not end the command it ran while set.
    #[cfg(feature = "test-hooks")]
    hold_done: bool,
    /// Test hook ([`DaemonHandle::pause_command_at`]): the command thread
    /// stops at this point of a command ([`Shared::test_point`]) while set.
    #[cfg(feature = "test-hooks")]
    pause_at: Option<&'static str>,
    /// Test hook: the point the command thread is stopped at now.
    #[cfg(feature = "test-hooks")]
    paused_at: Option<&'static str>,
}

#[derive(Default)]
struct Inbox {
    items: VecDeque<Incoming>,
    /// Items waiting, per client ([`INBOX_BOUND`]).
    waiting: BTreeMap<ClientId, usize>,
    /// Items the intake has taken so far. With what `items` holds: the
    /// number of the last one received.
    taken: u64,
    stop: bool,
    /// Test hook ([`DaemonHandle::hold_intake`]): the intake, having
    /// taken a batch, does not go on while set, whatever `stop` says (a
    /// stuck intake at shutdown).
    hold: bool,
}

/// Output actions (`fan.set`, `heater.set_target`) that may wait for the
/// actions thread, the one it is applying included; one more is refused
/// `busy` (`docs/dev/09-host.md`, "Typed methods for the panels").
pub const ACTIONS_BOUND: usize = 16;

/// Calls of [`read_intake`] that one client may have waiting.
const READS_BOUND: usize = 16;

/// One output action, as the intake accepted it.
struct Action {
    client: ClientId,
    id: u64,
    call: Call,
    /// Its `console` topic line (`fan.set part 0.50`).
    line: String,
    /// [`Live::estop_seq`] at intake: an emergency stop or a failed daemon
    /// thread since then drops it.
    estop_seq: u64,
    /// [`Shared::stop_epoch`] at intake: a stop accepted since then drops
    /// it when it would raise a heater's target.
    epoch: u64,
    /// [`Shared::recover_gen`] at intake: a `machine.recover`,
    /// `session.reconnect` or `config.reload` run since then drops it (a
    /// request made before a fault never lands on the recovered machine).
    recover_seq: u64,
}

/// The actions thread's inbox.
#[derive(Default)]
struct ActionInbox {
    items: VecDeque<Action>,
    /// The calls of [`read_intake`]: apart, so that they never take an
    /// action's place, and served when no action waits.
    reads: VecDeque<Action>,
    /// The thread has taken an action and not answered it yet.
    in_flight: bool,
    /// Shutdown: what waits is answered `cancelled`, the thread ends.
    stop: bool,
    /// Test hook ([`DaemonHandle::inject_panic`]): the thread panics at its
    /// next look at the inbox.
    inject: bool,
    /// Test hook ([`DaemonHandle::hold_actions`]): the thread, having taken
    /// an action, does not apply it while set.
    #[cfg(feature = "test-hooks")]
    hold: bool,
    /// Test hook: the thread holds an action on `hold` now.
    #[cfg(feature = "test-hooks")]
    held: bool,
}

#[derive(Default)]
struct PubSignal {
    kick: bool,
    stop: bool,
}

/// What the intake and the publisher may look at without the command
/// thread.
struct Live {
    session: Session,
    machine: Option<Arc<Machine>>,
    job: Option<JobHandle>,
    /// The identifier of `job` (`instance-N`); it stays on the last job's
    /// status.
    job_id: Option<String>,
    /// Jobs started so far (the N of the identifier).
    job_seq: u64,
    /// A `job.start` is queued or opening its file: nothing else queues.
    starting: bool,
    /// What the clients asked of the job (the runner shows it up to
    /// 100 ms later): job control is answered from these.
    want_paused: bool,
    cancelling: bool,
    last_job: Option<JobReport>,
    /// The file of the job that is queued, starting or running (uploads
    /// over it and `files.delete` of it are refused).
    job_file: Option<String>,
    /// Names an upload is renaming into place right now, with how many
    /// ([`DaemonHandle::reserve_upload`]): a `job.start` of one is
    /// refused until the rename is done.
    uploading: BTreeMap<String, u32>,
    last_error: Option<String>,
    /// Emergency stops so far.
    estop_seq: u64,
    /// The emergency stop latch: set by every `estop`, cleared only by a
    /// `machine.recover` that was requested after the latest `estop` and
    /// succeeded. While set: nothing but `machine.recover` queues, the
    /// machine's recover gate refuses every other recover (`M999` from the
    /// console or a job file), and a machine that comes into existence
    /// (bring-up) is halted at once.
    latched: bool,
    /// The command thread is running the `machine.recover` that may clear
    /// the latch (reset by the next `estop`).
    recover_permit: bool,
    /// Why the latch is set, when not by an `estop` of this process (a
    /// latch restored from [`DaemonOptions::latch_file`], a fault the board
    /// held at bring-up, a failed daemon thread): the halt reason of the
    /// next machine.
    latch_reason: Option<String>,
    /// The latch file could not be read, written or removed: shown in the
    /// state's `last_error` until a later write or remove succeeds.
    latch_file_error: Option<String>,
    /// The session's simulator figures ([`Links::sim`]).
    sim: Option<SimDiagFn>,
    /// The last bring-up was refused for an image not built for the config
    /// (`setup.firmware.status`); cleared by the next bring-up unless it
    /// is refused for the same reason (a retry that does not reach the
    /// device clears it too).
    fw_mismatch: Option<crate::setup_firmware::Mismatch>,
    /// A flash job holds the devices (`setup.flash.start` accepted until
    /// its job ended): nothing is queued, no output action taken, no
    /// config file written, no job started (`core_flash.rs`).
    flash_busy: bool,
}

/// The last look at the machine.
#[derive(Clone)]
struct Snap {
    /// Taken before the look (so never later than what the look saw).
    at: Instant,
    status: Status,
    fans: Vec<FanStatus>,
    lock_hold: Duration,
    /// The eddy probe's calibration state (`None`: no eddy probe).
    eddy: Option<EddyProbeSessionInfo>,
    /// When the look `eddy` came from began (a look that could not take
    /// the machine lock keeps the previous `eddy` with its own time, never
    /// this look's).
    eddy_at: Instant,
    /// The simulator's figures at the look (`--sim`).
    sim: Option<convert::SimDiag>,
}

struct Published {
    doc: Arc<StateDoc>,
    snap: Option<Snap>,
    events: VecDeque<Event>,
    /// [`event_size`] of what `events` holds.
    event_bytes: usize,
    event_seq: u64,
    /// The last [`CONSOLE_LOG`] console entries, truncated and capped to
    /// [`CONSOLE_LOG_BYTES`] total (the live notification is whole).
    console: VecDeque<Arc<ConsoleEntry>>,
    /// `line` + `output` + `error` bytes of what `console` holds.
    console_bytes: usize,
    console_seq: u64,
    /// The object model the document is a view of.
    built: Arc<Built>,
    /// The machine's last idle release already logged as an event.
    idle_released_at: Option<std::time::Instant>,
}

/// A sweep's samples and when it ended, daemon time, s.
type KeptSweep = (f64, Arc<kiseki_machine::SweepRecording>);

struct Shared {
    clock: Clock,
    /// The live G-code offset of the session:
    /// shared by the console interpreter and every job's; kept across
    /// recover, reconnect and reload, 0 at daemon start.
    gcode_offset: GcodeOffset,
    /// The speed and flow factors of the session
    /// (`docs/dev/09-host.md`, "Typed methods for the panels"): shared as the
    /// offset is, written by `M220`/`M221` lines and `factors.set`, 100 %
    /// at daemon start and at every job's start and end; kept across
    /// recover, reconnect and reload.
    factors: MotionFactors,
    t0: Instant,
    hello: Hello,
    /// The config part of the state (changed by `config.reload`).
    config: Mutex<ConfigState>,
    /// The setup side, if the daemon has one.
    setup: Option<Arc<crate::setup::Setup>>,
    /// A config file is being written: `job.start` is refused (`JobGate`).
    config_writing: AtomicBool,
    /// Firmware images are being imported (`PUT /api/firmware/images`): a
    /// flash start is refused ([`DaemonHandle::images_gate`]).
    images_importing: AtomicBool,
    /// The flash job and its log (`setup.flash.*`, `core_flash.rs`).
    flash: Mutex<crate::setup_flash::Jobs>,
    /// Test hooks ([`DaemonHandle::set_flash_hook`],
    /// [`DaemonHandle::set_flash_hook_at`]): run on the command thread at a
    /// point of a flash job ([`FlashHookAt`]).
    flash_hooks: Mutex<Vec<(FlashHookAt, FlashHook)>>,
    /// A config loaded (at start or by a reload): a machine can come up.
    config_ok: AtomicBool,
    /// `macros.list`: the macros of the config in use.
    macros: Mutex<Vec<kiseki_api::MacroInfo>>,
    /// The new names of that config's overridden built-in commands (no
    /// macro is in the list).
    renamed: Mutex<kiseki_config::macros::Macros>,
    /// `job.objects`: the config's X and Y axis limits.
    bed: Mutex<kiseki_api::BedRange>,
    gcode_dir: PathBuf,
    /// Job files given by path from inside the process
    /// ([`DaemonHandle::start_job_path`]), by (client, request id): taken
    /// by the `job.start` they belong to.
    job_paths: Mutex<HashMap<(u64, u64), PathBuf>>,
    unknown: UnknownPolicy,
    job_status_interval: Duration,
    inbox: Monitor<Inbox>,
    /// The number of the item the intake is at ([`Inbox::taken`]).
    intake_at: AtomicU64,
    queue: Monitor<CmdQueue>,
    /// The last client (or host) that went with its session open: a heater
    /// raise of it still under way is dropped.
    session_gone: AtomicU64,
    /// The open session (`core_ext.rs`).
    sessions: Monitor<ext::Sessions>,
    /// The extension hosts.
    hosts: Mutex<ext::Hosts>,
    /// [`DaemonOptions::run_plugins`].
    run_plugins: Option<HostLimits>,
    /// What the state says of the hosts the daemon runs, by plugin.
    host_states: Mutex<BTreeMap<String, kiseki_api::ext::HostState>>,
    /// The motion stages of plugins, loaded (`core_stage.rs`).
    stages: Mutex<ext::stage::Libraries>,
    /// What became of the stages of the last machine: the next one starts
    /// with it.
    stages_gone: Mutex<kiseki_machine::OffsetsGone>,
    /// Held by the thread that logs the machine's stage events.
    stage_events: Mutex<()>,
    /// The plugins of the config in use.
    plugins: Mutex<Vec<kiseki_config::plugin::PluginConfig>>,
    /// The number of the last stream.
    last_stream: AtomicU64,
    /// What the running plugins gave for their objects.
    plugin_values: Mutex<ext::state::Values>,
    /// [`DaemonOptions::plugin_data`].
    plugin_data: Option<PathBuf>,
    /// Output actions for the `daemon-actions` thread.
    actions: Monitor<ActionInbox>,
    /// [`Live::estop_seq`] as an atomic, stored under `live` with every
    /// bump: what an action's stop check reads inside the machine lock.
    estop_gen: AtomicU64,
    /// Stops accepted so far that drop a heater raise recorded before them
    /// (`docs/dev/09-host.md`, "Typed methods for the panels"): `machine.abort` answered `signalled`, `job.cancel`
    /// accepted, `heater.off_all` accepted at intake. Each bumps it on the
    /// intake before it acts.
    stop_epoch: AtomicU64,
    /// `machine.recover`, `session.reconnect` and `config.reload` started
    /// on the command thread (each clears a fault, the last two replace
    /// the machine): bumped before it takes the machine lock, so an action
    /// taken before it and set after it is dropped.
    recover_gen: AtomicU64,
    pubsig: Monitor<PubSignal>,
    files: Monitor<FilesQueue>,
    journal: Monitor<JournalSlot>,
    /// The job journal ([`DaemonOptions::journal_file`]).
    journal_file: Option<PathBuf>,
    live: Mutex<Live>,
    /// Eddy-probe calibration ([`crate::eddy`]); never held across a
    /// machine call or another lock's wait.
    eddy: Mutex<EddyLive>,
    /// The last resonance measurement per axis (`resonance.last`): kept in
    /// memory from the daemon's start; never held across a machine call.
    resonance: Mutex<kiseki_api::ResonanceLastResult>,
    /// The samples of the latest sweep of X and Y that ran to its end, and
    /// when it did (`resonance.data`).
    sweeps: Mutex<[Option<KeptSweep>; 2]>,
    /// The last calibration per heater (`heater.last`), kept as
    /// `resonance` is.
    heaters: Mutex<kiseki_api::HeaterLastResult>,
    /// The last accelerometer recording (`accel.record`, read by
    /// `accel.data`) with its id; replaced by the next.
    accel_last: Mutex<Option<(u64, Arc<kiseki_machine::AccelRecording>)>>,
    /// The id of the next recording.
    accel_next: AtomicU64,
    published: Mutex<Published>,
    clients: Mutex<BTreeMap<ClientId, ClientEntry>>,
    next_client: AtomicU64,
    /// Motor events taken from the machine and not sent (`core_driver.rs`);
    /// taken under the machine lock, never held across another lock.
    motor_events: Mutex<driver::MotorQueue>,
    /// One sender of them at a time.
    motor_send: Mutex<()>,
    /// Serialises assembling and storing the state document (never held
    /// across a look at the machine or any wait).
    build: Mutex<()>,
    /// [`Daemon::shutdown`] has begun: nothing new starts.
    stopping: AtomicBool,
    /// Lines of the running `gcode.batch` done so far (the one-shot
    /// `exec --file` reads it for its progress count).
    batch_lines: AtomicU64,
    /// What the config fixes for the object model (changed by
    /// `config.reload`).
    statics: Mutex<Arc<model::Statics>>,
    /// The G-code directory as last listed (`files` object).
    files_list: Mutex<Option<Vec<kiseki_api::FileInfo>>>,
    /// [`DaemonOptions::started_wall`].
    started_wall: Option<f64>,
    /// The sequence number of the last model whose deltas are queued:
    /// what a response carries.
    model_seq: AtomicU64,
    /// A signal stop is in the inbox and not yet taken: repeated signals
    /// before the intake runs it add nothing.
    signal_estop: AtomicBool,
    /// A signal reload is in the inbox and not yet taken (the same
    /// coalescing as `signal_estop`).
    signal_reload: AtomicBool,
    /// When (milliseconds since start, plus one) a refused signal reload
    /// was last logged: at most one such event per
    /// `SIGNAL_REFUSAL_GAP_MS`, so a stream of SIGHUPs while printing
    /// cannot push the rest out of the 500-event log. 0: never.
    signal_refusal_ms: AtomicU64,
    /// Where the latch is kept across restarts (`None`: not kept).
    latch_file: Option<PathBuf>,
    /// A daemon thread failed ([`Shared::fatal`] began).
    failed: AtomicBool,
    /// [`Shared::fatal`]'s halt has finished (machine halted, queue
    /// closed, latch written): what an exit waits for.
    halt_done: Monitor<bool>,
    /// Test hook ([`DaemonHandle::stall_latch_remove`]): the removal of
    /// the latch file does not return while set (a hung mount).
    latch_stall: Monitor<bool>,
    /// Called once after a failed thread's halt ([`DaemonOptions::on_fatal`]).
    on_fatal: Option<FatalHook>,
    /// Test hook: the thread named here panics at its next look
    /// ([`DaemonHandle::inject_panic`]).
    inject: Mutex<Option<&'static str>>,
    /// Test hook ([`DaemonHandle::inject_abort_in_window`]): the next
    /// console line or batch line sees a `machine.abort` land after the
    /// daemon's check of its mark and before the line's operation starts.
    #[cfg(feature = "test-hooks")]
    abort_in_window: AtomicBool,
    /// Test hook ([`DaemonHandle::inject_abort_before_op`]): the next
    /// command sees a `machine.abort` land after the daemon's last look at
    /// its mark and before its operation starts.
    #[cfg(feature = "test-hooks")]
    abort_before_op: AtomicBool,
    /// Test hook ([`DaemonHandle::flash_tool_deaf`]).
    #[cfg(feature = "test-hooks")]
    flash_deaf: AtomicBool,
    /// The running command's request, with the command thread's id, until
    /// that thread answers it ([`Shared::respond`]): `running` in [`CmdQueue`] with this `None`
    /// is a command that has ended (the idle rule of `heater.off_all`,
    /// [`off_all_not_idle`]).
    running_req: Mutex<Option<(ThreadId, ClientId, u64)>>,
}

/// Why a command that a `machine.abort` ended did.
const ABORTED: &str = "aborted (machine.abort)";

/// Prefix of the latch reason when the latch file could not be read.
const LATCH_UNREADABLE: &str = "the latch file";

/// How long a second [`Shared::fatal`] caller waits for the first one's
/// halt (on the daemon's clock; `ks-printer` also exits 3 s of real
/// time after a failure whatever the halt does).
pub const FATAL_WAIT: Duration = Duration::from_secs(3);

/// What the process does once a daemon thread has failed and the machine
/// is halted (`ks-printer`: exit non-zero). Gets the thread's name.
pub type FatalHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Halts the machine and ends the daemon's service if the thread holding
/// it unwinds (a bug): [`Shared::fatal`]. Every thread of the daemon core
/// and of its server holds one ([`DaemonHandle::fatal_guard`]); it is the
/// first local of the thread's function, so it drops last, after every
/// lock that thread held has been released (and recovered if poisoned).
pub struct FatalGuard {
    shared: Arc<Shared>,
    thread: &'static str,
}

impl std::fmt::Debug for FatalGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FatalGuard")
            .field("thread", &self.thread)
            .finish()
    }
}

impl Drop for FatalGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.shared.fatal(self.thread);
        }
    }
}

impl Shared {
    /// A daemon thread failed: latch the stop (kept in the latch file),
    /// halt the machine (heaters off, every device halted), close the
    /// queue, then hand over to [`DaemonOptions::on_fatal`]. Once per
    /// daemon. Takes no lock the failed thread can still hold (its guard
    /// drops after its own locks; poisoned ones are recovered) and waits
    /// only in `Machine::halt`, which ends what holds the machine lock
    /// through its abort flag.
    ///
    /// A later caller (the process's exit path while a guard's halt runs)
    /// does not return before that halt has finished, bounded by
    /// [`FATAL_WAIT`]: it must not exit the process (links closed, CAN
    /// boards left heating until their host-loss timeout) half way.
    fn fatal(&self, thread: &'static str) {
        if self.failed.swap(true, Ordering::SeqCst) {
            let _ = self.halt_done.wait_timeout(FATAL_WAIT, |d| d.then_some(()));
            return;
        }
        let why = format!("daemon thread `{thread}` failed (a bug)");
        let m = {
            let mut l = lock(&self.live);
            l.estop_seq += 1;
            self.estop_gen.store(l.estop_seq, Ordering::SeqCst);
            l.latched = true;
            l.recover_permit = false;
            l.latch_reason = Some(why.clone());
            l.machine.clone()
        };
        if let Some(m) = m {
            m.halt(&why);
        }
        {
            let mut q = self.queue.lock();
            q.closing = true;
            if thread == "daemon-command" {
                q.running = None;
            }
        }
        self.queue.notify_all();
        let _ = self.persist_latch(&why);
        *self.halt_done.lock() = true;
        self.halt_done.notify_all();
        self.event(
            Level::Error,
            format!("{why}: machine halted, heaters off; the daemon stops serving"),
        );
        if let Some(f) = &self.on_fatal {
            f(thread);
        }
    }

    /// Whether the thread `name` is to panic now (test hook).
    fn injected(&self, name: &str) -> bool {
        let mut g = lock(&self.inject);
        if *g == Some(name) {
            *g = None;
            true
        } else {
            false
        }
    }

    /// Change what is kept of `heater`'s last calibration (`heater.last`).
    fn heater_last(&self, heater: &str, f: impl FnOnce(&mut kiseki_api::HeaterLast)) {
        let mut l = lock(&self.heaters);
        let i = l
            .heaters
            .iter()
            .position(|h| h.heater == heater)
            .unwrap_or(l.heaters.len());
        if i == l.heaters.len() {
            l.heaters.push(kiseki_api::HeaterLast {
                heater: heater.into(),
                ..Default::default()
            });
        }
        f(&mut l.heaters[i]);
    }

    /// Keep the latch across a restart (best effort: a write error is an
    /// event and is added to the latch reason in the state; the in-memory
    /// latch holds regardless). Returns the error.
    fn persist_latch(&self, why: &str) -> Option<String> {
        let p = self.latch_file.as_ref()?;
        let Err(e) = std::fs::write(p, format!("{why}\n")) else {
            lock(&self.live).latch_file_error = None;
            return None;
        };
        let msg = format!(
            "{}: the latch is not kept across a restart: {e}",
            p.display()
        );
        self.event(Level::Error, msg.clone());
        {
            let mut l = lock(&self.live);
            if l.latched {
                let r = l.latch_reason.take().unwrap_or_else(|| why.to_string());
                l.latch_reason = Some(format!("{r} ({msg})"));
            }
            l.latch_file_error = Some(msg.clone());
        }
        self.kick();
        Some(msg)
    }

    /// Remove the latch file. Called WITHOUT `live` locked: a hung file
    /// system must never hold the lock an estop and the shutdown take
    /// (review 3a-delta finding 2). An error is returned: every later
    /// start would come up latched again. The caller decides the race
    /// with an estop ([`CommandThread`]'s `machine.recover`).
    fn remove_latch_file(&self) -> Result<(), String> {
        let Some(p) = &self.latch_file else {
            return Ok(());
        };
        // Test hook: the removal does not return (a hung mount).
        self.latch_stall.wait_until(None, |st| (!*st).then_some(()));
        match std::fs::remove_file(p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "{}: could not be removed ({e}): the next start of the daemon comes up latched again",
                p.display()
            )),
        }
    }

    /// The refusal for `name` when it is the file of the job that is
    /// queued, starting or running.
    fn file_in_use(&self, name: &str) -> Option<ApiError> {
        let busy = lock(&self.live).job_file.as_deref() == Some(name);
        busy.then(|| files::in_use_error(name, self.quick_summary()))
    }

    fn t_s(&self) -> f64 {
        self.clock.elapsed(self.t0).as_secs_f64()
    }

    fn sink(&self, c: ClientId) -> Option<Arc<dyn Sink>> {
        lock(&self.clients).get(&c).map(|e| e.sink.clone())
    }

    fn respond(&self, c: ClientId, id: Option<u64>, r: Result<Value, ApiError>) {
        // The running command is answered: it has ended for the idle rule
        // of `heater.off_all` (the command thread clears `running` only
        // after this). Only that thread's own answer counts: ids are the
        // client's, so another thread's answer may carry the same one.
        if let Some(id) = id {
            let mut r = lock(&self.running_req);
            if *r == Some((std::thread::current().id(), c, id)) {
                *r = None;
            }
        }
        let Some(sink) = self.sink(c) else {
            // The client left; its answer has nowhere to go.
            return;
        };
        let (result, error) = match r {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        sink.send(&Arc::new(ServerMessage::Response(Response {
            id,
            result,
            error,
            seq: Some(self.model_seq.load(Ordering::SeqCst)),
        })));
    }

    fn respond_ok<T: serde::Serialize>(&self, c: ClientId, id: u64, v: &T) {
        self.respond(c, Some(id), to_value(v));
    }

    fn notify(&self, n: Notification) {
        let topic = n.topic();
        let sinks: Vec<Arc<dyn Sink>> = lock(&self.clients)
            .values()
            .filter(|e| e.topics.contains(&topic))
            .map(|e| e.sink.clone())
            .collect();
        if sinks.is_empty() {
            return;
        }
        let m = Arc::new(ServerMessage::Notification(n));
        for s in sinks {
            s.send(&m);
        }
    }

    fn event(&self, level: Level, message: impl Into<String>) {
        self.event_of(level, message.into(), None, None);
    }

    /// A progress line of the long operation `op` (an `info` event with
    /// `progress` set).
    fn progress_event(&self, op: &str, line: &str) {
        self.event_of(
            Level::Info,
            format!("{op}: {line}"),
            Some(op.to_string()),
            None,
        );
    }

    fn event_of(
        &self,
        level: Level,
        mut message: String,
        progress: Option<String>,
        motors: Option<kiseki_api::driver::MotorsEvent>,
    ) {
        let nozzle_on_bed = level == Level::Error && kiseki_api::nozzle_on_bed(&message);
        if let (cut, true) = bounded_str(&message, EVENT_TEXT_KEPT) {
            message = cut + " (truncated)";
        }
        let ev = {
            let mut p = lock(&self.published);
            p.event_seq += 1;
            let ev = Event {
                seq: p.event_seq,
                t_s: self.t_s(),
                level,
                message,
                progress,
                motors,
                nozzle_on_bed,
            };
            p.event_bytes += event_size(&ev);
            p.events.push_back(ev.clone());
            while p.events.len() > EVENT_LOG || p.event_bytes > EVENT_LOG_BYTES {
                if let Some(old) = p.events.pop_front() {
                    p.event_bytes = p.event_bytes.saturating_sub(event_size(&old));
                }
            }
            ev
        };
        self.notify(Notification::Event(ev));
    }

    /// Thermal warnings that are not faults (a temperature sensor failing
    /// or reading again, a `cool` fan at its fault duty, a heater's hold duty
    /// somewhat off its calibrated model): the machine raises each once per
    /// change (the hold duty once per target), and each becomes one `warn` event here
    /// (`thermal: ...`; the machine has written its own log line); and the
    /// machine's other warnings raised after bring-up, and what happened to
    /// motion stages. Read-only:
    /// never waits for the machine lock (a held lock leaves them for the
    /// next pass) and changes nothing in the machine.
    fn thermal_warnings(&self) {
        let Some(m) = self.machine() else { return };
        for w in m.try_take_thermal_warnings().unwrap_or_default() {
            self.event(Level::Warn, format!("thermal: {w}"));
        }
        // Raised after bring-up: a load cell whose configuration failed at
        // a recover (`M999` from the console replies with them instead).
        for w in m.try_take_warnings().unwrap_or_default() {
            self.event(Level::Warn, w);
        }
        ext::stage::publish_events(self, &m);
    }

    fn kick(&self) {
        self.pubsig.lock().kick = true;
        self.pubsig.notify_all();
    }

    fn machine(&self) -> Option<Arc<Machine>> {
        lock(&self.live).machine.clone()
    }

    /// Test hook ([`DaemonHandle::pause_command_at`]): on the command
    /// thread, with no `std` lock held, stop here while `name` is the
    /// pause point (not past the shutdown's close). A no-op without the
    /// `test-hooks` feature.
    #[cfg(feature = "test-hooks")]
    fn test_point(&self, name: &'static str) {
        let mut q = self.queue.lock();
        if q.pause_at != Some(name) {
            return;
        }
        q.paused_at = Some(name);
        drop(q);
        self.queue.notify_all();
        self.queue.wait_until(None, |q| {
            (q.pause_at != Some(name) || q.closing).then(|| q.paused_at = None)
        });
    }

    #[cfg(not(feature = "test-hooks"))]
    fn test_point(&self, _name: &'static str) {}

    fn doc(&self) -> Arc<StateDoc> {
        lock(&self.published).doc.clone()
    }

    /// The one rule for the summary, from the session, the machine state
    /// as last seen and the job.
    fn summary_of(&self, l: &Live, machine: Option<&State>) -> Summary {
        if !self.config_ok.load(Ordering::SeqCst) {
            return Summary::ConfigError;
        }
        match l.session {
            Session::None => Summary::NoDevice,
            Session::Connecting => Summary::Connecting,
            Session::Closing => Summary::Shutdown,
            Session::Up => match machine {
                // Up, not looked at yet (the instant after bring-up).
                None => Summary::Connecting,
                Some(State::Faulted(_)) => Summary::Faulted,
                Some(State::Shutdown) => Summary::Shutdown,
                Some(_) => match l.job.as_ref().map(|j| j.status().state) {
                    Some(JobState::Paused) => Summary::Paused,
                    Some(_) => Summary::Printing,
                    // A `job.start` is accepted: printing from then on.
                    None if l.starting => Summary::Printing,
                    None => Summary::Idle,
                },
            },
        }
    }

    /// The summary now, without a look at the machine (no machine lock):
    /// the session and the job as they are, the machine state as last
    /// seen. For refusals and their messages only: nothing that decides
    /// whether the machine is halted reads it.
    /// What `setup.firmware.status` reports of the devices: the build
    /// hashes of the running session (from the last published look), or
    /// the device a refused bring-up named.
    fn fw_observed(&self) -> crate::setup_firmware::Observed {
        let (machine, mismatch) = {
            let l = lock(&self.live);
            (
                l.machine
                    .clone()
                    .filter(|_| matches!(l.session, Session::Up)),
                l.fw_mismatch.clone(),
            )
        };
        let devices = match &machine {
            Some(m) => lock(&self.published)
                .snap
                .as_ref()
                .map(|s| crate::setup_firmware::seen_devices(&s.status, &m.config()))
                .unwrap_or_default(),
            None => Vec::new(),
        };
        crate::setup_firmware::Observed {
            session: machine.is_some(),
            devices,
            mismatch,
        }
    }

    fn quick_summary(&self) -> Summary {
        let state = lock(&self.published)
            .snap
            .as_ref()
            .map(|s| s.status.state.clone());
        self.summary_of(&lock(&self.live), state.as_ref())
    }

    /// The `daemon` object read now, with what `with` reads under the same
    /// `live` lock: the summary (from `machine`, the machine state as the
    /// caller saw it), session, last error and latch under `live`; then,
    /// with `live` released, the queue. The one build of the object for
    /// the publisher ([`Shared::daemon_part`]) and a macro's fresh read
    /// ([`daemon_object`]): the two never differ in how a field is made.
    fn daemon_obj<T>(
        &self,
        machine: Option<&State>,
        with: impl FnOnce(&Live) -> T,
    ) -> (objects::DaemonObj, T) {
        let (summary, session, last_error, estop_latched, t) = {
            let l = lock(&self.live);
            (
                self.summary_of(&l, machine),
                l.session,
                match (&l.last_error, &l.latch_file_error) {
                    (Some(a), Some(b)) => Some(format!("{a}; {b}")),
                    (a, b) => a.clone().or_else(|| b.clone()),
                },
                l.latched,
                with(&l),
            )
        };
        let (queue_running, queue_pending) = {
            let q = self.queue.lock();
            (q.running.map(String::from), q.items.len() as u32)
        };
        let o = objects::DaemonObj {
            summary,
            session,
            last_error,
            queue_running,
            queue_pending,
            estop_latched,
            instance: self.hello.instance.clone(),
            version: self.hello.daemon.clone(),
            started_wall: self.started_wall,
            ext_hosts: lock(&self.host_states).values().cloned().collect(),
        };
        (o, t)
    }

    /// What the daemon itself knows for the model, read now: session, job,
    /// queue, config, latch, the eddy calibration state from the look.
    fn daemon_part(&self, snap: Option<&Snap>) -> model::DaemonPart {
        let (daemon, (job, last_job)) = self.daemon_obj(snap.map(|s| &s.status.state), |l| {
            (
                l.job.as_ref().map(|h| {
                    convert::job_status_summary(&h.status(), &h.object_summary(), l.job_id.clone())
                }),
                l.last_job.clone(),
            )
        });
        let busy = daemon.queue_running.is_some();
        let eddy = snap.and_then(|s| self.eddy_doc(s, busy));
        model::DaemonPart {
            daemon,
            config: lock(&self.config).clone(),
            job,
            last_job,
            gcode_offset: self.gcode_offset.get(),
            factors: self.factors.get(),
            files_dir: self.gcode_dir.display().to_string(),
            files: lock(&self.files_list).clone(),
            eddy,
            plugins: ext::stage::objects(self, snap.map_or(&[], |s| &s.status.offsets)),
        }
    }

    /// The objects of the model from the last look (`snap`) and `d`, at
    /// `now`.
    fn build_objects(
        &self,
        snap: Option<&Snap>,
        d: &model::DaemonPart,
        now: Instant,
    ) -> Vec<(String, objects::Object)> {
        let statics = lock(&self.statics).clone();
        let look = snap.map(|s| model::Look {
            status: &s.status,
            fans: &s.fans,
            lock_hold: s.lock_hold,
            age_s: now.saturating_duration_since(s.at).as_secs_f64(),
            sim: s.sim,
        });
        model::build(&statics, d, look.as_ref())
    }

    /// Store a new model of `objs`: the next sequence number, and a new
    /// generation when the set of ids changed.
    fn store_model(&self, objs: Vec<(String, objects::Object)>) -> Arc<Built> {
        let mut p = lock(&self.published);
        let prev = &p.built.model;
        let ids: BTreeSet<&str> = objs.iter().map(|(i, _)| i.as_str()).collect();
        let same = prev.generation > 0
            && prev.objects.len() == ids.len()
            && prev.objects.iter().all(|(i, _)| ids.contains(i.as_str()));
        let model = Model {
            seq: prev.seq + 1,
            generation: if same {
                prev.generation
            } else {
                prev.generation + 1
            },
            objects: objs,
        };
        let b = Arc::new(Built {
            model,
            values: OnceLock::new(),
        });
        p.built = b.clone();
        // The model's sequence is visible before the lock is released, so
        // an answer given from this model can never read an older `seq`
        // (review finding 7): `model_seq` is always `built.model.seq`.
        self.model_seq.store(b.model.seq, Ordering::SeqCst);
        b
    }

    /// The first model, before the publisher's first pass (no look, no
    /// subscriber yet).
    fn init_model(&self) {
        let _g = lock(&self.build);
        let d = self.daemon_part(None);
        let objs = self.build_objects(None, &d, self.clock.now());
        // `store_model` sets `model_seq` too.
        let _b = self.store_model(objs);
    }

    /// The `eddy` object from a look at the machine. A session the daemon
    /// holds that the machine closed after it was opened (a fault while
    /// the command thread is idle: a lost link, a thermal fault) is closed
    /// here. While a command runs (`busy`) the command thread does it
    /// itself afterwards, with the command as the reason.
    fn eddy_doc(&self, snap: &Snap, busy: bool) -> Option<kiseki_api::EddyState> {
        let info = snap.eddy.as_ref()?;
        let mut e = lock(&self.eddy);
        let gone = !busy
            && e.session
                .as_ref()
                .is_some_and(|o| !o.sweeping && o.opened < snap.eddy_at && info.session.is_none());
        if gone {
            let opened = e.session.as_ref().map(|o| o.opened);
            let why = match &snap.status.state {
                State::Faulted(r) => format!("the machine faulted: {r}"),
                _ if snap
                    .status
                    .idle_released_at
                    .zip(opened)
                    .is_some_and(|(r, o)| r >= o) =>
                {
                    "the idle timeout released the machine".into()
                }
                _ => "the machine closed the session".into(),
            };
            e.close(why);
        }
        Some(e.state(info))
    }

    /// Hand each object subscriber the changes of its selection in `b`
    /// (`docs/dev/09-host.md`, "The object model"): nothing for
    /// diagnostic fields alone; at most one delta per its interval unless
    /// `force` (the connection the caller is about to answer: the answer
    /// must not precede the state it caused) or the change is urgent (a new
    /// generation, `daemon.summary`, `machine.state`, `job.state`).
    fn push_objects(&self, b: &Built, force: Option<ClientId>) {
        let now = self.clock.now();
        let mut cl = lock(&self.clients);
        for (cid, e) in cl.iter_mut() {
            let Some(sub) = e.objects.as_mut() else {
                continue;
            };
            let cur = objects::select_values(b.values(), &b.model, &sub.select);
            let Some((changed, added, removed)) = objects::compute_delta(&sub.sent, &cur) else {
                continue;
            };
            let urgent = !added.is_empty() || !removed.is_empty() || objects::is_urgent(&changed);
            if !urgent
                && !objects::has_non_diagnostic(&changed, |id| {
                    b.model.get(id).map(objects::Object::kind)
                })
            {
                continue;
            }
            let due = sub
                .at
                .is_none_or(|t| now.saturating_duration_since(t) >= sub.min_interval);
            if !(force == Some(*cid) || urgent || due) {
                continue;
            }
            sub.sent = cur;
            sub.at = Some(now);
            e.sink.send(&Arc::new(ServerMessage::Notification(
                Notification::Objects(ObjectsDelta {
                    seq: b.model.seq,
                    generation: b.model.generation,
                    changed,
                    added,
                    removed,
                }),
            )));
        }
    }

    /// Look at the machine, build the object model and the state document
    /// (a view of it, for `state.get`), store both, derive events from what
    /// changed and send each object subscriber its delta.
    ///
    /// `wait`: wait for the machine lock (the command thread after its own
    /// operation, the intake after a halt and never otherwise: see
    /// [`intake`]). Without it the look is taken
    /// only if the lock is free; otherwise the document is built from the
    /// previous look (`machine_age_s` says how old) and everything the
    /// daemon itself knows (session, queue, job) is current. Never called
    /// with a `std` lock held.
    ///
    /// `force`: the connection about to be answered, whose object delta is
    /// sent whatever its rate so the answer never precedes the state it
    /// caused; only that connection (urgent changes still go to everyone).
    fn refresh(&self, wait: bool, force: Option<ClientId>) -> Arc<StateDoc> {
        let machine = self.machine();
        // Taken before the look, sent after it is published: who gets one
        // finds the state that goes with it.
        if let Some(m) = &machine {
            self.take_motor_events(m, wait);
        }
        let motors = lock(&self.motor_events).mark();
        // Stamped before the look: whatever the look sees happened at or
        // after `at`, so a session opened after `at` is never judged by it
        // (the idle reconcile in `eddy_doc`, finding 2 of the review).
        let at = self.clock.now();
        // The eddy look: `None` when it could not be taken (the lock was
        // held), then the previous one stands, with its own time.
        let look = machine.as_ref().and_then(|m| {
            if wait {
                Some((m.status(), m.fans(), Some(m.eddy_probe_session())))
            } else {
                m.try_status()
                    .map(|(st, f)| (st, f, m.try_eddy_probe_session()))
            }
        });
        // No look (the lock was held): they wait for the next.
        let motors = (machine.is_none() || look.is_some()).then_some(motors);
        let lock_hold = machine
            .as_ref()
            .map_or(Duration::ZERO, |m| m.longest_lock_hold().0);
        drop(machine);
        // Outside the machine lock (the simulator has its own).
        let sim_fn = lock(&self.live).sim.clone();
        let sim = sim_fn.map(|f| f());
        let _g = lock(&self.build);
        let snap = {
            let mut p = lock(&self.published);
            if lock(&self.live).machine.is_none() {
                p.snap = None;
            } else if let Some((status, fans, eddy)) = look
                && p.snap.as_ref().is_none_or(|s| s.at <= at)
            {
                let (eddy, eddy_at) = match (eddy, p.snap.as_ref()) {
                    (Some(e), _) => (e, at),
                    (None, Some(prev)) => (prev.eddy.clone(), prev.eddy_at),
                    (None, None) => (None, at),
                };
                p.snap = Some(Snap {
                    at,
                    status,
                    fans,
                    lock_hold,
                    eddy,
                    eddy_at,
                    sim,
                });
            }
            p.snap.clone()
        };
        // An idle release (`machine { idle-timeout }`) is logged once.
        let idle = snap.as_ref().and_then(|sn| {
            let at = sn.status.idle_released_at?;
            let mut p = lock(&self.published);
            (p.idle_released_at != Some(at)).then(|| {
                p.idle_released_at = Some(at);
                (
                    sn.status.idle_timeout.unwrap_or_default(),
                    sn.status.idle_release_errors.clone(),
                )
            })
        });
        if let Some((t, errs)) = idle {
            self.event(
                Level::Info,
                format!(
                    "machine idle for {} s (idle-timeout): motors released, heaters and free fans off",
                    t.as_secs_f64()
                ),
            );
            for e in errs {
                self.event(Level::Warn, format!("idle release: {e}"));
            }
        }
        let d = self.daemon_part(snap.as_ref());
        let now = self.clock.now();
        let t_s = self.t_s();
        let built = self.store_model(self.build_objects(snap.as_ref(), &d, now));
        let doc = Arc::new(built.model.state_doc(t_s));
        let prev = std::mem::replace(&mut lock(&self.published).doc, doc.clone());
        let fault = |d: &StateDoc| {
            d.machine
                .as_ref()
                .filter(|m| m.state == "faulted")
                .map(|m| m.reason.clone().unwrap_or_default())
        };
        if let (None, Some(r)) = (fault(&prev), fault(&doc)) {
            self.event(Level::Error, format!("machine faulted: {r}"));
        }
        if prev.summary != doc.summary {
            self.event(
                Level::Info,
                format!("state: {} -> {}", prev.summary, doc.summary),
            );
        }
        self.push_objects(&built, force);
        if let Some(mark) = motors {
            self.send_motor_events(mark);
        }
        doc
    }

    /// The machine's recover gate: no latch, or the command thread is
    /// running the recover that may clear it.
    fn recover_allowed(&self) -> bool {
        let l = lock(&self.live);
        !l.latched || l.recover_permit
    }

    /// Whether an emergency stop arrived after `seq` was read.
    fn estopped_since(&self, seq: u64) -> bool {
        lock(&self.live).estop_seq != seq
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, ApiError> {
    serde_json::to_value(v).map_err(|e| ApiError::new(ErrorCode::Io, format!("encode: {e}")))
}

/// A running daemon. [`Daemon::shutdown`] ends it.
pub struct Daemon {
    shared: Arc<Shared>,
    command: Option<Joiner<()>>,
    intake: Option<Joiner<()>>,
    actions: Option<Joiner<()>>,
    files: Option<Joiner<()>>,
    journal: Option<Joiner<()>>,
    publisher: Option<Joiner<()>>,
    /// Follows a flash an earlier run left running (`core_flash.rs`).
    flash: Option<Joiner<()>>,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon")
            .field("printer", &self.shared.hello.printer)
            .finish()
    }
}

impl Daemon {
    /// Start the core's threads on `clock` (the link source's clock: in a
    /// virtual world the caller is one of its participants). Returns at
    /// once; bring-up runs on the command thread (`summary` goes
    /// `connecting`, then `idle`, `no-device` or `config-error`).
    pub fn spawn(clock: &Clock, opts: DaemonOptions) -> std::io::Result<Daemon> {
        let DaemonOptions {
            printer,
            config_file,
            config,
            source,
            locks,
            gcode_dir,
            machine,
            unknown,
            telemetry,
            job_status_interval,
            retry,
            latch_file,
            on_fatal,
            reload,
            journal_file,
            started_wall,
            setup,
            run_plugins,
            plugin_data,
        } = opts;
        // The last job of an earlier run: an unfinished one is reported
        // `interrupted` (never resumed). An unreadable journal is an
        // event, never a reason not to start.
        let restored_job = journal_file.as_ref().map(|p| journal::restore(p));
        // A latch kept by an earlier run of the daemon.
        // Not found: no latch. Any other error (no permission, an I/O
        // error, a directory at the path) fails safe: latched, with the
        // error as the reason.
        let restored = latch_file
            .as_ref()
            .and_then(|p| match std::fs::read_to_string(p) {
                Ok(t) => {
                    let t = t.trim();
                    Some(if t.is_empty() {
                        "emergency stop".to_string()
                    } else {
                        t.to_string()
                    })
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => Some(format!(
                    "{LATCH_UNREADABLE} {} could not be read ({e}); assumed latched",
                    p.display()
                )),
            });
        let (cfg, config) = match config {
            Ok(c) => {
                let errors = c
                    .warnings
                    .iter()
                    .map(|w| w.to_string().replace(": error: ", ": warning: "))
                    .collect();
                (
                    Some(c),
                    ConfigState {
                        ok: true,
                        file: config_file,
                        errors,
                        kind: kiseki_api::setup::ConfigKind::Ok,
                        diagnostics: Vec::new(),
                    },
                )
            }
            Err(errors) => (
                None,
                ConfigState {
                    ok: false,
                    file: config_file,
                    errors,
                    kind: kiseki_api::setup::ConfigKind::Errors,
                    diagnostics: Vec::new(),
                },
            ),
        };
        let mut config = config;
        if let Some(st) = setup.as_ref().map(|s| s.status()) {
            config.kind = st.kind;
            config.diagnostics = st.diagnostics;
        }
        let config_ok = cfg.is_some();
        let statics = Arc::new(model::Statics::of(cfg.as_ref()));
        let first = StateDoc {
            summary: if config_ok {
                Summary::Connecting
            } else {
                Summary::ConfigError
            },
            t_s: 0.0,
            config: config.clone(),
            session: if config_ok {
                Session::Connecting
            } else {
                Session::None
            },
            last_error: None,
            machine: None,
            machine_age_s: 0.0,
            heaters: Vec::new(),
            fans: Vec::new(),
            sensors: Vec::new(),
            leds: Vec::new(),
            job: None,
            last_job: None,
            queue: QueueState {
                running: None,
                pending: 0,
            },
            ext: BTreeMap::new(),
            eddy: None,
            gcode_offset: kiseki_api::GcodeOffsetState::default(),
            diagnostics: None,
        };
        let shared = Arc::new(Shared {
            gcode_offset: GcodeOffset::default(),
            factors: MotionFactors::default(),
            clock: clock.clone(),
            t0: clock.now(),
            hello: Hello {
                kind: "hello".into(),
                api: kiseki_api::API_VERSION,
                daemon: env!("CARGO_PKG_VERSION").into(),
                printer,
                instance: format!("{:016x}", clock.random_u64()),
                methods: METHODS
                    .iter()
                    .map(|(n, _)| *n)
                    .chain(
                        setup
                            .is_some()
                            .then_some(kiseki_api::setup::METHODS)
                            .into_iter()
                            .flatten(),
                    )
                    .map(str::to_string)
                    .collect(),
            },
            config: Mutex::new(config),
            setup,
            config_writing: AtomicBool::new(false),
            images_importing: AtomicBool::new(false),
            // Job ids name this run (its start, in ms, base 36).
            flash: Mutex::new(crate::setup_flash::Jobs::new(&base36(
                crate::setup_flash::wall_ms(),
            ))),
            flash_hooks: Mutex::new(Vec::new()),
            config_ok: AtomicBool::new(config_ok),
            macros: Mutex::new(cfg.as_ref().map(convert::macros).unwrap_or_default()),
            renamed: Mutex::new(cfg.as_ref().map(convert::renamed).unwrap_or_default()),
            bed: Mutex::new(
                cfg.as_ref()
                    .map(convert::bed)
                    .unwrap_or(kiseki_api::BedRange {
                        x: [0.0, 0.0],
                        y: [0.0, 0.0],
                    }),
            ),
            gcode_dir,
            job_paths: Mutex::default(),
            unknown,
            job_status_interval,
            inbox: Monitor::new(clock, Inbox::default()),
            intake_at: AtomicU64::new(0),
            session_gone: AtomicU64::new(0),
            queue: Monitor::new(clock, CmdQueue::default()),
            sessions: Monitor::new(clock, ext::Sessions::default()),
            hosts: Mutex::default(),
            run_plugins,
            host_states: Mutex::default(),
            stages: Mutex::default(),
            stages_gone: Mutex::default(),
            stage_events: Mutex::default(),
            last_stream: AtomicU64::new(0),
            plugin_values: Mutex::default(),
            plugin_data,
            plugins: Mutex::new(cfg.as_ref().map(|c| c.plugins.clone()).unwrap_or_default()),
            actions: Monitor::new(clock, ActionInbox::default()),
            estop_gen: AtomicU64::new(0),
            stop_epoch: AtomicU64::new(0),
            recover_gen: AtomicU64::new(0),
            pubsig: Monitor::new(clock, PubSignal::default()),
            files: Monitor::new(clock, FilesQueue::default()),
            journal: Monitor::new(clock, JournalSlot::default()),
            journal_file,
            live: Mutex::new(Live {
                session: first.session,
                machine: None,
                job: None,
                job_id: None,
                job_seq: 0,
                starting: false,
                want_paused: false,
                cancelling: false,
                last_job: restored_job.clone().and_then(Result::ok).flatten(),
                job_file: None,
                uploading: BTreeMap::new(),
                last_error: None,
                estop_seq: 0,
                latched: restored.is_some(),
                recover_permit: false,
                latch_reason: restored
                    .as_ref()
                    .map(|r| format!("{r} (latched before the daemon restarted)")),
                sim: None,
                fw_mismatch: None,
                flash_busy: false,
                latch_file_error: restored
                    .as_ref()
                    .filter(|r| r.starts_with(LATCH_UNREADABLE))
                    .cloned(),
            }),
            eddy: Mutex::new(EddyLive::default()),
            resonance: Mutex::new(kiseki_api::ResonanceLastResult::default()),
            sweeps: Mutex::new([None, None]),
            heaters: Mutex::default(),
            accel_last: Mutex::new(None),
            accel_next: AtomicU64::new(1),
            published: Mutex::new(Published {
                doc: Arc::new(first),
                snap: None,
                idle_released_at: None,
                events: VecDeque::new(),
                event_bytes: 0,
                event_seq: 0,
                console: VecDeque::new(),
                console_bytes: 0,
                console_seq: 0,
                built: Arc::new(Built {
                    model: Model::default(),
                    values: OnceLock::new(),
                }),
            }),
            clients: Mutex::new(BTreeMap::new()),
            next_client: AtomicU64::new(1),
            motor_events: Mutex::default(),
            motor_send: Mutex::new(()),
            build: Mutex::new(()),
            stopping: AtomicBool::new(false),
            batch_lines: AtomicU64::new(0),
            statics: Mutex::new(statics),
            files_list: Mutex::new(None),
            started_wall,
            model_seq: AtomicU64::new(0),
            signal_estop: AtomicBool::new(false),
            signal_reload: AtomicBool::new(false),
            signal_refusal_ms: AtomicU64::new(0),
            latch_file,
            failed: AtomicBool::new(false),
            latch_stall: Monitor::new(clock, false),
            halt_done: Monitor::new(clock, false),
            on_fatal,
            inject: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            abort_in_window: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            abort_before_op: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            flash_deaf: AtomicBool::new(false),
            running_req: Mutex::new(None),
        });
        shared.init_model();
        match &restored_job {
            Some(Ok(Some(r))) if r.status.state == journal::INTERRUPTED => {
                shared.event(
                    Level::Warn,
                    format!(
                        "job {}: interrupted (the daemon stopped during it at line {}, layer {}); not resumed",
                        r.status.name,
                        r.status.line,
                        r.status.layer.map_or("-".into(), |l| l.to_string())
                    ),
                );
                // Kept as final, so that a later start reports it the same.
                if let Some(p) = &shared.journal_file
                    && let Err(e) = journal::write(
                        p,
                        &Journal {
                            version: journal::VERSION,
                            status: r.status.clone(),
                            output: r.output.clone(),
                        },
                    )
                {
                    shared.event(
                        Level::Warn,
                        format!("job journal {}: not written ({e})", p.display()),
                    );
                }
            }
            Some(Err(e)) => shared.event(
                Level::Warn,
                format!("job journal unreadable, ignored ({e})"),
            ),
            _ => {}
        }
        // Upload temporaries a crash left behind (never listed, never
        // used again).
        let swept = files::sweep_partials(&shared.gcode_dir);
        if swept > 0 {
            shared.event(
                Level::Info,
                format!("removed {swept} unfinished upload(s) left by an earlier run"),
            );
        }
        if let Some(r) = &restored {
            shared.event(
                Level::Error,
                format!(
                    "emergency stop latched before the daemon restarted ({r}): the machine comes up halted; machine.recover clears it"
                ),
            );
        }
        // A flash an earlier run left running holds the first bring-up.
        let flash_follower = flash::adopt(&shared);
        let command = {
            let s = shared.clone();
            clock.spawn("daemon-command", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-command",
                };
                CommandThread {
                    s,
                    it: Interpreter::default(),
                    tap: None,
                    bound: telemetry,
                    on_close: None,
                    cfg,
                    source,
                    locks,
                    mopts: machine,
                    retry,
                    loader: reload,
                }
                .run();
            })?
        };
        let intake = {
            let s = shared.clone();
            clock.spawn("daemon-intake", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-intake",
                };
                intake_loop(&s);
            })?
        };
        let actions = {
            let s = shared.clone();
            clock.spawn("daemon-actions", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-actions",
                };
                actions_loop(&s);
            })?
        };
        let files = {
            let s = shared.clone();
            clock.spawn("daemon-files", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-files",
                };
                files_loop(&s);
            })?
        };
        let journal_writer = {
            let s = shared.clone();
            clock.spawn("daemon-journal", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-journal",
                };
                journal_loop(&s);
            })?
        };
        let publisher = {
            let s = shared.clone();
            clock.spawn_daemon("daemon-publisher", move || {
                let _guard = FatalGuard {
                    shared: s.clone(),
                    thread: "daemon-publisher",
                };
                publisher_loop(&s);
            })?
        };
        let plugins = lock(&shared.plugins).clone();
        ext::supervise_all(&shared, &plugins);
        Ok(Daemon {
            shared,
            command: Some(command),
            intake: Some(intake),
            actions: Some(actions),
            files: Some(files),
            journal: Some(journal_writer),
            publisher: Some(publisher),
            flash: flash_follower,
        })
    }

    /// The entry for clients.
    pub fn handle(&self) -> DaemonHandle {
        DaemonHandle {
            shared: self.shared.clone(),
        }
    }

    /// End the daemon: a running job is cancelled (motion stopped cleanly,
    /// heaters off), a running console command is aborted, the machine is
    /// shut down (`Machine::shutdown`: every device halted, motors
    /// released) and the link source closed. Blocks on the clock.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if self.command.is_none() {
            return;
        }
        let s = self.shared.clone();
        s.stopping.store(true, Ordering::SeqCst);
        // No further command starts: the command thread sees `closing`
        // under the lock it pops with.
        s.queue.lock().closing = true;
        s.queue.notify_all();
        // Stop what runs, and keep at it until the command thread has left
        // it: one look could fall between a `job.start` being taken and
        // its job existing, or before an operation that drops an abort
        // requested while idle.
        // Bounded: an abort does not end everything (a console dwell, a
        // job that takes long to cancel); after SHUTDOWN_HALT_AFTER polls
        // the machine is halted (it is shut down next anyway), and after
        // SHUTDOWN_MAX_POLLS the daemon goes on closing regardless.
        let mut polls = 0u32;
        while s.queue.lock().running.is_some() && polls < SHUTDOWN_MAX_POLLS {
            let (job, machine) = {
                let l = lock(&s.live);
                (l.job.clone(), l.machine.clone())
            };
            match (job, machine) {
                (_, Some(m)) if polls == SHUTDOWN_HALT_AFTER => {
                    m.halt("daemon shutting down");
                }
                (Some(j), _) => j.cancel(),
                // A session stops its motion itself (`stopping`).
                (None, Some(_)) if s.queue.lock().session_quiet => {}
                (None, Some(m)) => m.abort(),
                _ => {}
            }
            polls += 1;
            let _ = s
                .queue
                .wait_timeout(SHUTDOWN_POLL, |q| q.running.is_none().then_some(()));
        }
        ext::close_hosts(&s);
        s.inbox.lock().stop = true;
        s.inbox.notify_all();
        s.pubsig.lock().stop = true;
        s.pubsig.notify_all();
        s.files.lock().stop = true;
        s.files.notify_all();
        // The actions thread answers what waits `cancelled` and ends; one
        // still waiting for the machine lock is dropped by `stopping` in
        // its set's stop check, so nothing is applied after the session's
        // heaters-off. Joined before the machine is shut down.
        s.actions.lock().stop = true;
        s.actions.notify_all();
        // The command thread drops the machine last: the intake and the
        // publisher, which may hold a reference to it for the length of a
        // look or a halt, have ended before it is told to close the
        // session. Each is waited for at most SHUTDOWN_JOIN_MAX (the
        // intake writes the latch file); one still running then gets the
        // machine halted (heaters off) and is left behind. The files
        // thread never touches the machine and is waited for only after
        // the session is closed: a hung mount never holds a heater on.
        let mut late = Vec::new();
        for (name, j) in [
            ("daemon-intake", self.intake.take()),
            ("daemon-actions", self.actions.take()),
            ("daemon-publisher", self.publisher.take()),
        ] {
            if let Some(j) = j
                && !join_within(&s.clock, j, SHUTDOWN_JOIN_MAX)
            {
                late.push(name);
            }
        }
        if !late.is_empty() {
            let m = lock(&s.live).machine.clone();
            if let Some(m) = m {
                m.halt("daemon shutting down");
            }
            s.event(
                Level::Error,
                format!("shutdown: {} did not end; machine halted", late.join(", ")),
            );
        }
        s.queue.lock().stop = true;
        s.queue.notify_all();
        if let Some(j) = self.command.take() {
            let _ = j.join();
        }
        // The machine is closed. The last journal record (the job's end)
        // goes to disk if the disk answers within JOURNAL_FLUSH_MAX.
        s.journal.lock().stop = true;
        s.journal.notify_all();
        let flushed = s.journal.wait_timeout(JOURNAL_FLUSH_MAX, |j| {
            (j.pending.is_none() && !j.busy).then_some(())
        });
        if flushed.is_none() {
            // The last job record may not be on disk: the next start can
            // report a job that ended as `interrupted` (never the reverse).
            s.event(
                Level::Error,
                "shutdown: the job journal was not written within 5 s; the next start may report the last job as interrupted",
            );
        }
        if let Some(j) = self.journal.take() {
            let _ = join_within(&s.clock, j, SHUTDOWN_POLL);
        }
        if let Some(j) = self.files.take() {
            let _ = join_within(&s.clock, j, SHUTDOWN_JOIN_MAX);
        }
        if let Some(j) = self.flash.take() {
            let _ = join_within(&s.clock, j, SHUTDOWN_JOIN_MAX);
        }
        ext::join_supervised(&s);
    }
}

/// Join `j` if it ends within `bound` (polled on the clock); otherwise
/// leave it running (detached) and say so.
fn join_within(clock: &Clock, j: Joiner<()>, bound: Duration) -> bool {
    let t0 = clock.now();
    while !j.is_finished() {
        if clock.elapsed(t0) >= bound {
            return false;
        }
        clock.sleep(SHUTDOWN_POLL);
    }
    let _ = j.join();
    true
}

/// A daemon dropped without [`Daemon::shutdown`] is shut down the same
/// way (its threads own the machine): the drop blocks on the clock.
impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An upload's hold on a name ([`DaemonHandle::reserve_upload`]).
struct UploadReservation {
    shared: Arc<Shared>,
    name: String,
}

impl Drop for UploadReservation {
    fn drop(&mut self) {
        let mut l = lock(&self.shared.live);
        if let Some(n) = l.uploading.get_mut(&self.name) {
            *n -= 1;
            if *n == 0 {
                l.uploading.remove(&self.name);
            }
        }
    }
}

/// The entry every client uses: the server's connections, in-process
/// users and tests ([`DaemonHandle::client`]). Cheap to clone.
#[derive(Clone)]
pub struct DaemonHandle {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for DaemonHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DaemonHandle").finish()
    }
}

/// Holds flash starts off while firmware images are imported
/// ([`DaemonHandle::images_gate`]); dropped, it lets them go again.
pub struct ImagesGate(Arc<Shared>);

impl Drop for ImagesGate {
    fn drop(&mut self) {
        self.0.images_importing.store(false, Ordering::SeqCst);
    }
}

/// `n` in base 36 (lower case).
fn base36(mut n: u64) -> String {
    let mut d = Vec::new();
    loop {
        d.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    d.reverse();
    String::from_utf8(d).unwrap_or_default()
}

impl DaemonHandle {
    /// Firmware images may be imported now: `Err` (`busy`) while a flash
    /// job holds the devices, so that what is flashed is what was planned.
    /// The flag is set before `live` is read and the flash intake reads it
    /// under `live` as it takes its slot, so one of the two always sees
    /// the other (as for config writes, `JobGate`).
    pub fn images_gate(&self) -> Result<ImagesGate, ApiError> {
        let s = &self.shared;
        s.images_importing.store(true, Ordering::SeqCst);
        let gate = ImagesGate(s.clone());
        if lock(&s.live).flash_busy {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "not while a flash job runs: the image flashed must be the one planned",
            ));
        }
        Ok(gate)
    }

    /// The daemon's clock.
    pub fn clock(&self) -> &Clock {
        &self.shared.clock
    }

    /// A guard for a thread serving this daemon (the server's acceptors and
    /// connections): if the thread unwinds, the machine is halted and the
    /// daemon stops serving ([`FatalGuard`]). Hold it as the thread's
    /// first local.
    pub fn fatal_guard(&self, thread: &'static str) -> FatalGuard {
        FatalGuard {
            shared: self.shared.clone(),
            thread,
        }
    }

    /// A thread outside the daemon failed (`ks-printer`'s panic hook):
    /// as [`FatalGuard`]'s path, from a thread that holds none of the
    /// daemon's locks. Once per daemon; a later call returns when the
    /// first one's halt has finished (at most [`FATAL_WAIT`]).
    pub fn fatal(&self, thread: &'static str) {
        self.shared.fatal(thread);
    }

    /// Whether a daemon thread failed (its halt has begun).
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::SeqCst)
    }

    /// Lines done so far of the latest `gcode.batch` started on this
    /// daemon. One counter for the whole daemon: only meaningful when a
    /// single client runs batches (the `exec` one-shot's private daemon);
    /// concurrent batches interleave their counts.
    pub fn batch_lines(&self) -> u64 {
        self.shared.batch_lines.load(Ordering::Relaxed)
    }

    /// Whether the halt after a failed thread has finished.
    pub fn halt_done(&self) -> bool {
        *self.shared.halt_done.lock()
    }

    /// Test hook (review finding 6): the next console line or batch line
    /// gets a `machine.abort` (the mark and the machine's flag) after the
    /// daemon looked at the mark and before the line's operation starts,
    /// the window in which the operation's start would clear the flag.
    /// Compiled only with the `test-hooks` feature (never in a release
    /// build).
    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn inject_abort_in_window(&self) {
        self.shared.abort_in_window.store(true, Ordering::SeqCst);
    }

    /// Test hook: the next command taken (any method) gets a
    /// `machine.abort` (the mark and the machine's flag) after the daemon's
    /// last look at the mark and before the command's operation starts
    /// (K-142). Compiled only with the `test-hooks` feature.
    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn inject_abort_before_op(&self) {
        self.shared.abort_before_op.store(true, Ordering::SeqCst);
    }

    /// Test hook (feature `test-hooks`): change the kept resonance results
    /// (`resonance.last`), as a measurement whose analysis flagged its
    /// result or could not resolve it would have left them.
    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn edit_resonance_last(&self, f: impl FnOnce(&mut kiseki_api::ResonanceLastResult)) {
        f(&mut lock(&self.shared.resonance));
    }

    /// Test hook (feature `test-hooks`): whether the machine's abort flag
    /// is raised now (`None` without a machine).
    #[doc(hidden)]
    #[cfg(feature = "test-hooks")]
    pub fn abort_flag_raised(&self) -> Option<bool> {
        self.shared.machine().map(|m| m.abort_raised())
    }

    /// Test hook: the daemon thread `thread` (`daemon-intake`,
    /// `daemon-command`, `daemon-actions`, `daemon-publisher`) panics at
    /// its next look at its work, as a bug in it would.
    /// `kiseki-telemetry` (feature `test-hooks`): the telemetry sampler
    /// panics at its next look at a running job.
    #[doc(hidden)]
    pub fn inject_panic(&self, thread: &'static str) {
        *lock(&self.shared.inject) = Some(thread);
        if thread == "daemon-command" {
            self.shared.queue.lock().inject = true;
        }
        if thread == "daemon-actions" {
            self.shared.actions.lock().inject = true;
        }
        self.shared.queue.notify_all();
        self.shared.inbox.notify_all();
        self.shared.actions.notify_all();
        self.shared.kick();
    }

    /// Test hook (feature `test-hooks`): while `on`, the actions thread
    /// holds the action it takes next between its intake and its set (the
    /// stops and the calibration race of `tests/integration/actions.rs`).
    /// [`DaemonHandle::action_held`] tells when it holds one.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn hold_actions(&self, on: bool) {
        self.shared.actions.lock().hold = on;
        self.shared.actions.notify_all();
    }

    /// Test hook (feature `test-hooks`): the actions thread holds an
    /// action on [`DaemonHandle::hold_actions`] now.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn action_held(&self) -> bool {
        self.shared.actions.lock().held
    }

    /// Register a connection; the hello goes to `sink` at once. Any thread.
    pub fn connect(&self, sink: Arc<dyn Sink>) -> ClientId {
        let s = &self.shared;
        let id = ClientId(s.next_client.fetch_add(1, Ordering::SeqCst));
        sink.send(&Arc::new(ServerMessage::Hello(s.hello.clone())));
        lock(&s.clients).insert(
            id,
            ClientEntry {
                sink,
                topics: BTreeSet::new(),
                objects: None,
            },
        );
        id
    }

    /// Forget a connection (its subscriptions end; answers to requests it
    /// still has in the daemon are dropped, the commands themselves run).
    /// Any thread.
    pub fn disconnect(&self, c: ClientId) {
        lock(&self.shared.clients).remove(&c);
        if ext::owns(&self.shared, c) {
            self.left(c, ext::LEFT.into());
        }
    }

    /// The intake is told that `c` has gone, behind what it sent.
    fn left(&self, c: ClientId, why: String) {
        let left = Incoming::Left(c, why);
        self.shared.inbox.lock().items.push_back(left);
        if self.shared.clock.can_block() {
            self.shared.inbox.notify_all();
        }
    }

    /// Take back the `job.start` that `c` sent as request `id`, if it still
    /// waits behind another command: it is then answered `timeout` and never
    /// runs. One that has begun is answered as usual. Any thread; never
    /// blocks.
    pub fn withdraw_start(&self, c: ClientId, id: u64) {
        let s = &self.shared;
        s.inbox.lock().items.push_back(Incoming::Withdraw(c, id));
        if s.clock.can_block() {
            s.inbox.notify_all();
        }
    }

    /// Hand one received message (a line, a text frame) to the intake.
    /// Any thread; never blocks.
    pub fn submit_text(&self, c: ClientId, text: String) {
        self.push(Incoming::Text(c, text));
    }

    /// The G-code directory.
    pub fn gcode_dir(&self) -> &std::path::Path {
        &self.shared.gcode_dir
    }

    /// `Some(refusal)` when `name` is the file of the job that is queued,
    /// starting or running (an upload over it is refused, as is
    /// `files.delete`). Any thread; never blocks on the clock.
    pub fn file_in_use(&self, name: &str) -> Option<ApiError> {
        self.shared.file_in_use(name)
    }

    /// Reserve `name` for an upload's rename: refused like
    /// [`DaemonHandle::file_in_use`]; while the returned value lives, a
    /// `job.start` of `name` is refused (`state`). Takes only the short
    /// state lock; never blocks on the clock. For [`crate::files::store`].
    pub fn reserve_upload(&self, name: &str) -> Result<Box<dyn std::any::Any>, ApiError> {
        let s = &self.shared;
        {
            let mut l = lock(&s.live);
            if l.job_file.as_deref() != Some(name) {
                *l.uploading.entry(name.to_string()).or_insert(0) += 1;
                return Ok(Box::new(UploadReservation {
                    shared: s.clone(),
                    name: name.to_string(),
                }));
            }
        }
        Err(files::in_use_error(name, s.quick_summary()))
    }

    /// Log an event from a thread outside the core (the intake writes it).
    /// Any thread; never blocks.
    pub fn note(&self, level: Level, text: String) {
        let s = &self.shared;
        s.inbox.lock().items.push_back(Incoming::Note(level, text));
        if s.clock.can_block() {
            s.inbox.notify_all();
        }
    }

    /// Test hook: while `on`, the files thread takes no request (a file
    /// system that does not answer). Shows that the intake, and so an
    /// `estop`, never waits for file I/O.
    #[doc(hidden)]
    pub fn hold_files(&self, on: bool) {
        self.shared.files.lock().hold = on;
        self.shared.files.notify_all();
    }

    /// Test hook: while `on`, the files thread does not return from the
    /// I/O of a request it has taken, even when told to stop (a hung
    /// mount). Shows that shutdown closes the machine regardless.
    #[doc(hidden)]
    pub fn stall_files_io(&self, on: bool) {
        self.shared.files.lock().stall = on;
        self.shared.files.notify_all();
    }

    /// Test hook: while `on`, the intake does not go on with the batch it
    /// has taken, even when told to stop (a stuck intake). Shows that
    /// shutdown halts the machine when the intake misses its bound.
    #[doc(hidden)]
    pub fn hold_intake(&self, on: bool) {
        self.shared.inbox.lock().hold = on;
        self.shared.inbox.notify_all();
    }

    /// Test hook: while `on`, the command thread does not close the
    /// session at shutdown. Shows that what `Daemon::stop` halts before
    /// the close is halted by `stop` itself.
    #[doc(hidden)]
    pub fn hold_close(&self, on: bool) {
        self.shared.queue.lock().hold_close = on;
        self.shared.queue.notify_all();
    }

    /// Test hook: while `on`, the command thread takes nothing from the
    /// queue (what is running goes on). Lines commands up in the queue
    /// with nothing running, as at the instant a command is queued.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn hold_commands(&self, on: bool) {
        self.shared.queue.lock().hold_take = on;
        self.shared.queue.notify_all();
    }

    /// For tests: run `f` on the command thread just before a flash job
    /// starts its tool (the session has ended by then).
    #[doc(hidden)]
    pub fn set_flash_hook(&self, f: Arc<dyn Fn() + Send + Sync>) {
        self.set_flash_hook_at(FlashHookAt::Commit, f);
    }

    /// For tests: run `f` on the command thread at `at` of every flash job.
    #[doc(hidden)]
    pub fn set_flash_hook_at(&self, at: FlashHookAt, f: Arc<dyn Fn() + Send + Sync>) {
        let mut h = lock(&self.shared.flash_hooks);
        h.retain(|(a, _)| *a != at);
        h.push((at, f));
    }

    /// For tests (feature `test-hooks`): mark the daemon as stopping, as
    /// [`Daemon::shutdown`] does first, without stopping it.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn mark_stopping(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
    }

    /// For tests (feature `test-hooks`): the next flash tool is watched as
    /// one that signals do not reach (a process stuck in the kernel).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn flash_tool_deaf(&self, on: bool) {
        self.shared.flash_deaf.store(on, Ordering::SeqCst);
    }

    /// Test hook (feature `test-hooks`): while `on`, the command thread
    /// stays between a command's answer and its end (`running` still
    /// set).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn hold_after_command(&self, on: bool) {
        self.shared.queue.lock().hold_done = on;
        self.shared.queue.notify_all();
    }

    /// Test hook (feature `test-hooks`): the command thread stops at the
    /// point `at` of a command (`heater.off_all`, `job.start`,
    /// `config.reload`, `session.reconnect`: just before the machine read
    /// that K-782 moved ahead of the `eddy` or `live` lock) and stays
    /// there until this is called again with another value (`None`).
    /// [`DaemonHandle::command_paused_at`] tells when it got there.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn pause_command_at(&self, at: Option<&'static str>) {
        self.shared.queue.lock().pause_at = at;
        self.shared.queue.notify_all();
    }

    /// Test hook (feature `test-hooks`): the point the command thread is
    /// stopped at now ([`DaemonHandle::pause_command_at`]).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn command_paused_at(&self) -> Option<&'static str> {
        self.shared.queue.lock().paused_at
    }

    /// Test hook (feature `test-hooks`): the machine of the session, to
    /// run an operation on it from a thread of the test (as a thread
    /// other than the command thread would).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn machine(&self) -> Option<Arc<Machine>> {
        self.shared.machine()
    }

    /// Test hook: while `on`, removing the latch file (a
    /// `machine.recover`) does not return (a hung mount). Shows that an
    /// estop is never blocked by it.
    #[doc(hidden)]
    pub fn stall_latch_remove(&self, on: bool) {
        *self.shared.latch_stall.lock() = on;
        self.shared.latch_stall.notify_all();
    }

    /// Test hook: while `on`, the journal writer does not finish the write
    /// it is in (a slow disk). Shows that a job never waits for it.
    #[doc(hidden)]
    pub fn hold_journal(&self, on: bool) {
        self.shared.journal.lock().hold = on;
        self.shared.journal.notify_all();
    }

    /// Hand a typed request to the intake. Any thread; never blocks.
    pub fn submit(&self, c: ClientId, id: u64, call: Call) {
        self.push(Incoming::Call(c, id, call));
    }

    /// `job.start` of a file given by any path, from inside the process
    /// only (the one-shot `ks-printer run FILE`): the job runs `path`, under
    /// its file name, with no copy into the G-code directory. On the wire
    /// `job.start` still names a file of the G-code directory. Queued and
    /// answered exactly as a `job.start` with request id `id`.
    pub fn start_job_path(&self, c: ClientId, id: u64, path: &std::path::Path) {
        let file = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        lock(&self.shared.job_paths).insert((c.0, id), path.to_path_buf());
        self.submit(
            c,
            id,
            Call::JobStart(kiseki_api::JobStartParams { file, run: None }),
        );
    }

    /// Emergency stop from outside the API (the SIGUSR1 thread of
    /// `ks-printer`): exactly an API `estop` (latch, queue drained with
    /// `cancelled`, `Machine::halt`; during bring-up remembered and applied
    /// once the machine exists; cleared only by a `machine.recover`
    /// requested afterwards). Run by the intake thread, never behind the
    /// command queue, and independent of every socket. Any thread; never
    /// blocks; repeated calls before the intake takes it are one stop
    /// (later ones are further, harmless stops).
    pub fn estop_from_signal(&self) {
        let s = &self.shared;
        if s.signal_estop.swap(true, Ordering::SeqCst) {
            return;
        }
        s.inbox.lock().items.push_back(Incoming::SignalEstop);
        if s.clock.can_block() {
            s.inbox.notify_all();
        }
    }

    /// `config.reload` from outside the API (the SIGHUP thread of
    /// `ks-printer`): queued exactly as an API request, refused in the
    /// same states; nobody is answered, the outcome is an event. Any
    /// thread; never blocks.
    pub fn reload_from_signal(&self) {
        let s = &self.shared;
        if s.signal_reload.swap(true, Ordering::SeqCst) {
            return;
        }
        s.inbox.lock().items.push_back(Incoming::SignalReload);
        if s.clock.can_block() {
            s.inbox.notify_all();
        }
    }

    fn push(&self, i: Incoming) {
        let s = &self.shared;
        let (c, estop) = match &i {
            Incoming::SignalEstop => return self.estop_from_signal(),
            Incoming::SignalReload => return self.reload_from_signal(),
            Incoming::MachineEstop(..)
            | Incoming::Note(..)
            | Incoming::ExtReturned(..)
            | Incoming::Left(..)
            | Incoming::Withdraw(..) => return,
            // A stop is taken whatever waits (a line that only mentions
            // the word passes too: the bound is about memory, and this
            // errs towards taking a stop).
            Incoming::Text(c, t) => (
                *c,
                t.contains("\"estop\"")
                    || t.contains("\"gcode.run\"")
                        && kiseki_api::parse_request(t).is_ok_and(|(_, call)| call.is_estop()),
            ),
            Incoming::Call(c, _, call) => (*c, call.is_estop()),
            Incoming::ExtRefused(c, ..) => (*c, false),
        };
        let refused = {
            let mut g = s.inbox.lock();
            let n = g.waiting.entry(c).or_insert(0);
            if *n >= INBOX_BOUND && !estop {
                Some(i)
            } else {
                *n += 1;
                g.items.push_back(i);
                None
            }
        };
        if let Some(i) = refused {
            let id = match i {
                Incoming::Call(_, id, _) => Some(id),
                Incoming::ExtRefused(_, id, _) => id,
                Incoming::SignalEstop
                | Incoming::MachineEstop(..)
                | Incoming::SignalReload
                | Incoming::Note(..)
                | Incoming::ExtReturned(..)
                | Incoming::Left(..)
                | Incoming::Withdraw(..) => None,
                Incoming::Text(_, t) => match kiseki_api::parse_request(&t) {
                    Ok((id, _)) => Some(id),
                    Err((id, _)) => id,
                },
            };
            let e = ApiError::new(
                ErrorCode::Busy,
                format!("too many requests waiting ({INBOX_BOUND}); read the answers first"),
            );
            return s.respond(c, id, Err(e));
        }
        // A thread outside a virtual world (a server connection) does not
        // wake a participant: the wake-up would land at whatever virtual
        // instant the world happens to be at. The intake's poll picks the
        // request up within INTAKE_POLL instead. On a real clock, and from
        // a participant, the intake wakes at once.
        if s.clock.can_block() {
            s.inbox.notify_all();
        }
    }

    /// The G-code directory changed outside the files thread (an upload
    /// finished): list it again for the `files` object. Any thread; never
    /// blocks (dropped when the files queue is full).
    pub fn files_changed(&self) {
        let s = &self.shared;
        {
            let mut q = s.files.lock();
            if q.items.len() >= FILES_BOUND {
                return;
            }
            q.items.push_back((SIGNAL_CLIENT, 0, Call::FilesList));
        }
        if s.clock.can_block() {
            s.files.notify_all();
        }
    }

    /// Connected clients.
    pub fn clients(&self) -> usize {
        lock(&self.shared.clients).len()
    }

    /// An in-process client (tests, later extensions). Its blocking calls
    /// need a thread that may block on the daemon's clock.
    pub fn client(&self) -> LocalClient {
        let q = Arc::new(LocalQueue(Monitor::new(
            &self.shared.clock,
            LocalInbox::default(),
        )));
        let id = self.connect(q.clone());
        LocalClient {
            handle: self.clone(),
            id,
            q,
            next: AtomicU64::new(1),
        }
    }
}

#[derive(Default)]
struct LocalInbox {
    hello: Option<Hello>,
    responses: Vec<Response>,
    notes: VecDeque<Notification>,
    /// Messages received so far: `resp_n` and `note_n` hold each queued
    /// response's and notification's arrival number (the order the daemon
    /// sent them, as a connection reads them).
    n: u64,
    resp_n: Vec<u64>,
    note_n: VecDeque<u64>,
}

struct LocalQueue(Monitor<LocalInbox>);

impl Sink for LocalQueue {
    fn send(&self, m: &Arc<ServerMessage>) {
        {
            let mut g = self.0.lock();
            match &**m {
                ServerMessage::Hello(h) => g.hello = Some(h.clone()),
                ServerMessage::Response(r) => {
                    g.n += 1;
                    let n = g.n;
                    g.responses.push(r.clone());
                    g.resp_n.push(n);
                }
                ServerMessage::Notification(note) => {
                    g.n += 1;
                    let n = g.n;
                    g.notes.push_back(note.clone());
                    g.note_n.push_back(n);
                }
            }
        }
        self.0.notify_all();
    }
}

/// A client inside the daemon's process: the same requests and messages
/// as a connection, without a socket.
pub struct LocalClient {
    handle: DaemonHandle,
    id: ClientId,
    q: Arc<LocalQueue>,
    next: AtomicU64,
}

impl std::fmt::Debug for LocalClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LocalClient({})", self.id.0)
    }
}

impl LocalClient {
    /// Its connection number.
    pub fn id(&self) -> ClientId {
        self.id
    }

    /// The hello it got.
    pub fn hello(&self) -> Option<Hello> {
        self.q.0.lock().hello.clone()
    }

    /// Send a request without waiting; returns its id.
    pub fn send(&self, call: Call) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.handle.submit(self.id, id, call);
        id
    }

    /// [`DaemonHandle::start_job_path`] from this client; returns the
    /// request id.
    pub fn start_job_path(&self, path: &std::path::Path) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.handle.start_job_path(self.id, id, path);
        id
    }

    /// The daemon it is a client of.
    pub fn handle(&self) -> &DaemonHandle {
        &self.handle
    }

    /// Send raw text, as a connection would.
    pub fn send_text(&self, text: &str) {
        self.handle.submit_text(self.id, text.to_string());
    }

    /// Wait for the response with `id` (`None`: any, e.g. the answer to a
    /// message without a readable id).
    pub fn wait(&self, id: Option<u64>, timeout: Duration) -> Option<Response> {
        self.q.0.wait_timeout(timeout, |g| {
            let i = g
                .responses
                .iter()
                .position(|r| id.is_none() || r.id == id)?;
            g.resp_n.remove(i);
            Some(g.responses.remove(i))
        })
    }

    /// Wait for the next message, responses and notifications in the
    /// order the daemon sent them (as a connection reads them).
    pub fn next_message(&self, timeout: Duration) -> Option<ServerMessage> {
        self.q.0.wait_timeout(timeout, |g| {
            match (g.resp_n.first().copied(), g.note_n.front().copied()) {
                (Some(r), Some(n)) if n < r => {
                    g.note_n.pop_front();
                    g.notes.pop_front().map(ServerMessage::Notification)
                }
                (Some(_), _) => {
                    g.resp_n.remove(0);
                    Some(ServerMessage::Response(g.responses.remove(0)))
                }
                (None, Some(_)) => {
                    g.note_n.pop_front();
                    g.notes.pop_front().map(ServerMessage::Notification)
                }
                (None, None) => None,
            }
        })
    }

    /// Whether the response with `id` has arrived (it stays queued).
    pub fn answered(&self, id: u64) -> bool {
        self.q.0.lock().responses.iter().any(|r| r.id == Some(id))
    }

    /// Send a request and wait for its answer (up to `timeout`).
    pub fn call_within(&self, call: Call, timeout: Duration) -> Result<Value, ApiError> {
        let method = call.method();
        let id = self.send(call);
        match self.wait(Some(id), timeout) {
            Some(r) => r.into_result(),
            None => Err(ApiError::new(
                ErrorCode::Io,
                format!("{method}: no answer within {timeout:?}"),
            )),
        }
    }

    /// [`LocalClient::call_within`] an hour.
    pub fn call(&self, call: Call) -> Result<Value, ApiError> {
        self.call_within(call, Duration::from_secs(3600))
    }

    /// `state.get`.
    pub fn state(&self) -> Result<StateDoc, ApiError> {
        let v = self.call(Call::StateGet)?;
        serde_json::from_value(v).map_err(|e| ApiError::new(ErrorCode::Io, e.to_string()))
    }

    /// Poll `state.get` every 20 ms until `pred` holds; `None` on timeout.
    pub fn wait_state(
        &self,
        timeout: Duration,
        mut pred: impl FnMut(&StateDoc) -> bool,
    ) -> Option<StateDoc> {
        let clock = self.handle.clock();
        let end = clock.now() + timeout;
        loop {
            let d = self.state().ok()?;
            if pred(&d) {
                return Some(d);
            }
            if clock.now() >= end {
                return None;
            }
            clock.sleep(Duration::from_millis(20));
        }
    }

    /// Wait for the next notification.
    pub fn next_notification(&self, timeout: Duration) -> Option<Notification> {
        self.q.0.wait_timeout(timeout, |g| {
            g.note_n.pop_front();
            g.notes.pop_front()
        })
    }

    /// Every notification received and not yet taken.
    pub fn take_notifications(&self) -> Vec<Notification> {
        let mut g = self.q.0.lock();
        g.note_n.clear();
        g.notes.drain(..).collect()
    }
}

impl Drop for LocalClient {
    fn drop(&mut self) {
        self.handle.disconnect(self.id);
    }
}

fn publisher_loop(s: &Shared) {
    loop {
        let stop = s.pubsig.wait_timeout(STATE_INTERVAL, |p| {
            (p.stop || p.kick).then(|| {
                p.kick = false;
                p.stop
            })
        });
        if stop == Some(true) {
            return;
        }
        if s.injected("daemon-publisher") {
            #[allow(clippy::panic)]
            {
                panic!("injected panic (daemon-publisher)");
            }
        }
        // Never waits for the machine lock.
        s.refresh(false, None);
        s.thermal_warnings();
        ext::look_for_the_dead(s);
    }
}

/// The files thread: `files.list` and `files.delete`, one at a time.
fn files_loop(s: &Arc<Shared>) {
    // The `files` object's first listing.
    if let Ok(files) = files::list(&s.gcode_dir) {
        *lock(&s.files_list) = Some(files);
        s.kick();
    }
    loop {
        let item = s.files.wait_until(None, |q| {
            if q.stop {
                Some(None)
            } else if q.hold {
                None
            } else {
                q.items.pop_front().map(Some)
            }
        });
        let Some(Some((c, id, call))) = item else {
            return;
        };
        // Test hook: the I/O below does not return (a hung mount).
        s.files.wait_until(None, |q| (!q.stall).then_some(()));
        if s.injected("daemon-files") {
            #[allow(clippy::panic)]
            {
                panic!("injected panic (daemon-files)");
            }
        }
        let dir = &s.gcode_dir;
        // The `files` object follows every listing this thread makes.
        let relist = |files: &[kiseki_api::FileInfo]| {
            let mut l = lock(&s.files_list);
            if l.as_deref() != Some(files) {
                *l = Some(files.to_vec());
                drop(l);
                s.kick();
            }
        };
        let r = match call {
            Call::FilesList => files::list(dir)
                .map_err(|e| ApiError::new(ErrorCode::Io, format!("{}: {e}", dir.display())))
                .and_then(|files| {
                    relist(&files);
                    to_value(&FilesResult {
                        dir: dir.display().to_string(),
                        files,
                    })
                }),
            Call::FilesDelete(p) => {
                let r = files::delete(dir, &p.name, &|n| s.file_in_use(n));
                if r.is_ok() {
                    s.event(
                        Level::Info,
                        format!("file {} deleted by client {}", p.name, c.0),
                    );
                    if let Ok(files) = files::list(dir) {
                        relist(&files);
                    }
                }
                r.and_then(|()| to_value(&FilesDeleteResult { name: p.name }))
            }
            Call::Setup(sc) => match &s.setup {
                Some(setup) => {
                    let r = if sc == kiseki_api::setup::SetupCall::FirmwareStatus {
                        let mut st = crate::setup_firmware::status(setup, &s.fw_observed());
                        st.flash_job = lock(&s.flash).current(s.clock.now());
                        to_value(&st)
                    } else if let kiseki_api::setup::SetupCall::FlashPlan(p) = &sc {
                        if lock(&s.flash).running() {
                            Err(ApiError::new(
                                ErrorCode::Busy,
                                "setup.flash.plan: a flash job runs",
                            ))
                        } else {
                            let stopping = || s.stopping.load(Ordering::SeqCst);
                            crate::setup_flash::plan(setup, &p.device, &s.clock, &stopping)
                                .and_then(|v| to_value(&v))
                        }
                    } else {
                        setup.handle(&sc, s.quick_summary(), &JobGate(s))
                    };
                    if r.is_ok()
                        && let kiseki_api::setup::SetupCall::Write(p) = &sc
                    {
                        s.event(
                            Level::Info,
                            format!("config file {} written by client {}", p.id, c.0),
                        );
                    }
                    if r.is_ok()
                        && let kiseki_api::setup::SetupCall::Delete(p) = &sc
                    {
                        s.event(
                            Level::Info,
                            format!("config file {} deleted by client {}", p.id, c.0),
                        );
                    }
                    r
                }
                None => Err(ApiError::new(
                    ErrorCode::Unavailable,
                    format!("{}: this daemon has no config file to edit", sc.method()),
                )),
            },
            other => Err(ApiError::new(
                ErrorCode::BadRequest,
                format!("{}: not a file request", other.method()),
            )),
        };
        s.respond(c, Some(id), r);
    }
}

/// Holds job starts off while `setup.write` or `setup.delete` changes a
/// file: [`crate::setup::Gate`]. The flag is set before the live state is
/// read and checked by the intake under the same `live` lock when it takes
/// a `job.start`, so a job either started before the check (and the change
/// is refused) or is refused itself; the lock is not held across the file
/// I/O (a slow disk must not hold the intake up).
struct JobGate<'a>(&'a Shared);

impl crate::setup::Gate for JobGate<'_> {
    fn open(&self) -> Result<(), ApiError> {
        let s = self.0;
        s.config_writing.store(true, Ordering::SeqCst);
        let (busy, flashing) = {
            let l = lock(&s.live);
            (l.starting || l.job.is_some(), l.flash_busy)
        };
        if flashing {
            s.config_writing.store(false, Ordering::SeqCst);
            return Err(ApiError::new(
                ErrorCode::Busy,
                "not while a flash job runs: the config applied after it is the one it read",
            ));
        }
        if busy {
            s.config_writing.store(false, Ordering::SeqCst);
            let summary = s.quick_summary();
            return Err(ApiError::state(
                summary,
                format!(
                    "not while a job runs ({summary}): a file changed under a job would be loaded by the next reload"
                ),
            ));
        }
        Ok(())
    }

    fn close(&self) {
        self.0.config_writing.store(false, Ordering::SeqCst);
    }
}

/// The journal writer: writes the newest record it is handed, one at a
/// time, until told to stop with nothing left to write.
fn journal_loop(s: &Arc<Shared>) {
    loop {
        let j = s.journal.wait_until(None, |q| {
            if let Some(j) = q.pending.take() {
                q.busy = true;
                Some(Some(j))
            } else {
                q.stop.then_some(None)
            }
        });
        let Some(j) = j.flatten() else { return };
        // Test hook: the write below does not finish (a slow disk).
        s.journal.wait_until(None, |q| (!q.hold).then_some(()));
        let r = match &s.journal_file {
            Some(p) => journal::write(p, &j).map_err(|e| (p.clone(), e)),
            None => Ok(()),
        };
        let report = {
            let mut q = s.journal.lock();
            q.busy = false;
            let report = r.is_err() && !q.failed;
            q.failed = r.is_err();
            report
        };
        s.journal.notify_all();
        if let (true, Err((p, e))) = (report, r) {
            s.event(
                Level::Warn,
                format!(
                    "job journal {}: not written ({e}); a restart would not report this job",
                    p.display()
                ),
            );
        }
    }
}

fn intake_loop(s: &Arc<Shared>) {
    loop {
        let batch = s.inbox.wait_timeout(INTAKE_POLL, |i| {
            (i.stop || !i.items.is_empty()).then(|| {
                i.waiting.clear();
                let first = i.taken + 1;
                i.taken += i.items.len() as u64;
                (i.stop, first, std::mem::take(&mut i.items))
            })
        });
        if s.injected("daemon-intake") {
            #[allow(clippy::panic)]
            {
                panic!("injected panic (daemon-intake)");
            }
        }
        let Some((stop, first, batch)) = batch else {
            continue;
        };
        if stop {
            return;
        }
        // Test hook: the intake does not go on (a stuck intake).
        s.inbox.wait_until(None, |i| (!i.hold).then_some(()));
        for (n, inc) in (first..).zip(batch) {
            s.intake_at.store(n, Ordering::SeqCst);
            if let Incoming::Text(c, _) | Incoming::Call(c, ..) = &inc {
                ext::heard(s, *c);
            }
            match inc {
                Incoming::Text(c, text) => match kiseki_api::parse_request(&text) {
                    Ok((id, call)) => intake(s, c, id, call),
                    Err((id, e)) if ext::is_session_call(&text) => ext::refused(s, c, id, e),
                    Err((id, e)) => s.respond(c, id, Err(e)),
                },
                Incoming::Call(c, id, call) => intake(s, c, id, call),
                Incoming::ExtRefused(c, id, e) => ext::refused(s, c, id, e),
                Incoming::SignalEstop => {
                    s.signal_estop.store(false, Ordering::SeqCst);
                    estop(s, "signal SIGUSR1", ESTOP_SIGNAL_REASON, None);
                }
                Incoming::MachineEstop(StopBy::Gcode) => {
                    estop(s, "M112 in G-code", ESTOP_GCODE_REASON, None);
                }
                Incoming::MachineEstop(StopBy::Button(name)) => {
                    let why = kiseki_machine::emergency_stop::button_reason(&name);
                    estop(s, &format!("the button `{name}`"), &why, None);
                }
                Incoming::SignalReload => {
                    s.signal_reload.store(false, Ordering::SeqCst);
                    intake(s, SIGNAL_CLIENT, 0, Call::ConfigReload);
                }
                Incoming::Note(level, text) => s.event(level, text),
                Incoming::ExtReturned(c, r) => ext::returned(s, c, r),
                Incoming::Left(c, why) => ext::client_left(s, c, &why),
                Incoming::Withdraw(c, id) => withdraw_start(s, c, id),
            }
        }
    }
}

/// The emergency stop ([`Call::Estop`] from client `by`, or a signal):
/// on the intake thread, never behind the command queue. `answer` is the
/// client whose answer follows (a signal has none).
fn estop(s: &Arc<Shared>, by: &str, reason: &str, answer: Option<ClientId>) -> EstopResult {
    // 1. The latch, before anything that can wait: from here on
    //    nothing but a later `machine.recover` queues, the
    //    machine's recover gate is shut, and a command the command
    //    thread has already taken sees a newer `estop_seq`.
    let (session, machine) = {
        let mut l = lock(&s.live);
        l.estop_seq += 1;
        s.estop_gen.store(l.estop_seq, Ordering::SeqCst);
        l.latched = true;
        l.recover_permit = false;
        l.latch_reason = None;
        (l.session, l.machine.clone())
    };
    // A calibration session ends with the halt (the machine closes its
    // own as it faults); an accept built before now is refused.
    if lock(&s.eddy).close(format!("emergency stop ({by})")) {
        s.event(
            Level::Warn,
            "eddy calibration session closed by the emergency stop",
        );
    }
    // 2. Everything queued before the stop is refused, each with
    //    its own typed answer. Only this thread queues, so nothing
    //    can slip in behind the drain. A flash job past its queue is
    //    told what the stop means for it (after the latch: one that has
    //    not committed to its tool yet sees the stop and is cancelled).
    let flash_note = s.flash_estop_note(by);
    let n = drop_queued(s, "cancelled by an emergency stop");
    let mut note = if n == 0 {
        String::new()
    } else {
        format!("; {n} queued command(s) cancelled")
    };
    if let Some(f) = flash_note {
        note.push_str("; ");
        note.push_str(&f);
    }
    // 3. The halt, whenever a machine exists: never decided from
    //    the published state. `Machine::halt` is idempotent (the
    //    heaters-off and the halts are sent again, the first fault
    //    reason is kept). It raises the machine's halt-pending
    //    marker and the abort flag at once and then takes the
    //    machine lock ahead of every other caller; whatever holds
    //    the lock ends on the abort flag, and no operation can
    //    start (or clear the flag) until the halt has run
    //    (docs/host-architecture.md "Halt and exit paths").
    let mut r = match (session, machine) {
        (_, Some(m)) => {
            // The halt is not delayed by anything that takes the clients
            // lock (the event's `notify`, later a publisher pass under
            // `push_objects`): what holds the machine lock ends on the
            // abort flag, and the event goes out after the halt has asked.
            m.halt(reason);
            s.event(
                Level::Warn,
                format!("emergency stop requested by {by}{note}"),
            );
            EstopResult {
                halted: true,
                pending: false,
                dropped: n,
            }
        }
        (session, None) => {
            // No machine: bring-up, a reconnect's session end or the gap
            // before its bring-up, no device, a config error. The latch
            // halts the next machine as it is published (`bring_up`); a
            // machine being shut down has had its heaters turned off and
            // its devices halted first.
            let when = match session {
                Session::Connecting => "during bring-up",
                Session::Closing => "while the session closes",
                Session::None | Session::Up => "with no machine",
            };
            // With a config that did not load no machine ever comes.
            let pending = s.config_ok.load(Ordering::SeqCst);
            let then = if pending {
                "halting the next machine as it comes up"
            } else {
                "no machine can come up (the config did not load)"
            };
            s.event(
                Level::Warn,
                format!("emergency stop requested by {by} {when}{note}: latched, {then}"),
            );
            EstopResult {
                halted: false,
                pending,
                dropped: n,
            }
        }
    };
    // 4. Console lines waiting for a job (section 16): after the halt, so
    //    their answers never delay it (one the runner takes meanwhile
    //    meets a faulted machine and is refused).
    // (The live lock is released first: the replies take `published` and
    // `clients` and send. None reads the machine, K-705.)
    let job = lock(&s.live).job.clone();
    if let Some(j) = job {
        r.dropped += j.drop_injected("cancelled by an emergency stop") as u32;
    }
    ext::end(s, |_, _| true, "cancelled by an emergency stop");
    // 5. Output actions not yet taken by the actions thread: after the halt, answered
    //    `cancelled`. One already taken is dropped by its `estop_seq` in
    //    the set's stop check.
    let waiting: Vec<Action> = s.actions.lock().items.drain(..).collect();
    r.dropped += waiting.len() as u32;
    for a in waiting {
        let e = ApiError::new(
            ErrorCode::Cancelled,
            format!("{}: cancelled by an emergency stop", a.call.method()),
        );
        action_answer(s, a.client, a.id, a.line, Err(e));
    }
    let _ = s.persist_latch(reason);
    // The answer follows the published state, whatever it changed: the
    // latch (daemon.estop_latched) with no machine, or the halt's state
    // with one. With no machine there is no lock to wait for; after a
    // halt the abort flag has released the machine lock.
    s.refresh(true, answer);
    r
}

/// Drop every queued command not yet started, each answered `cancelled`
/// with `why`; returns how many. Only the intake queues, and this runs on
/// it, so nothing slips in behind the drain.
fn drop_queued(s: &Shared, why: &str) -> u32 {
    let dropped: Vec<Queued> = s.queue.lock().items.drain(..).collect();
    answer_dropped(s, &dropped, ErrorCode::Cancelled, why)
}

/// `machine.abort` while the state is printing only because a `job.start`
/// waits behind a command an abort can end: drop that job, so that it does
/// not start on the abort. PROPOSED. `false`: there is none (the job is
/// starting or runs, which `job.cancel` ends). On the intake thread.
fn drop_waiting_job(s: &Shared, why: &str) -> bool {
    let dropped: Vec<Queued> = {
        let mut q = s.queue.lock();
        if !q
            .running
            .is_some_and(|r| r != "job.start" && is_abortable(r))
        {
            return false;
        }
        let (jobs, rest) = std::mem::take(&mut q.items)
            .into_iter()
            .partition::<Vec<_>, _>(|i| matches!(i.call, Call::JobStart(_)));
        q.items = rest.into();
        jobs
    };
    if dropped.is_empty() {
        return false;
    }
    answer_dropped(s, &dropped, ErrorCode::Cancelled, why);
    s.event(
        Level::Warn,
        format!("the job waiting to start was dropped: {why}"),
    );
    s.refresh(false, None);
    true
}

/// [`DaemonHandle::withdraw_start`], on the intake thread.
fn withdraw_start(s: &Shared, c: ClientId, id: u64) {
    let dropped: Vec<Queued> = {
        let mut q = s.queue.lock();
        let at = q
            .items
            .iter()
            .position(|i| i.client == c && i.id == id && matches!(i.call, Call::JobStart(_)));
        at.and_then(|at| q.items.remove(at)).into_iter().collect()
    };
    if dropped.is_empty() {
        return;
    }
    let why = "the printer is busy with another command";
    answer_dropped(s, &dropped, ErrorCode::Timeout, why);
    s.event(
        Level::Warn,
        format!("the job waiting to start was dropped: {why}"),
    );
    s.refresh(false, None);
}

/// The answers of [`drop_queued`]; returns how many.
fn answer_dropped(s: &Shared, dropped: &[Queued], code: ErrorCode, why: &str) -> u32 {
    if dropped.iter().any(|q| matches!(q.call, Call::JobStart(_))) {
        let mut l = lock(&s.live);
        l.starting = false;
        l.job_file = None;
    }
    flash::dropped(s, dropped, why);
    for q in dropped {
        let e = ApiError::new(code, format!("{}: {why}", q.call.method()));
        s.respond(q.client, Some(q.id), Err(e));
    }
    dropped.len() as u32
}

/// One page of the kept event log (`log.get`): a copy taken under the
/// published lock (never held across anything else).
fn log_page(s: &Shared, p: &LogGetParams) -> LogResult {
    let limit = p.limit.unwrap_or(LOG_PAGE_DEFAULT).clamp(1, LOG_PAGE_MAX) as usize;
    let after = p.after.unwrap_or(0);
    let pb = lock(&s.published);
    let first_seq = pb.events.front().map_or(0, |e| e.seq);
    let mut from = pb.events.iter().skip_while(|e| e.seq <= after);
    let events: Vec<Event> = from.by_ref().take(limit).cloned().collect();
    LogResult {
        events,
        more: from.next().is_some(),
        first_seq,
    }
}

/// The state's `config` after a reload whose file loads with `warnings`.
/// Returns the structured diagnostics.
fn config_loaded(s: &Shared, warnings: Vec<String>) -> Vec<kiseki_api::setup::Diagnostic> {
    let diagnostics = s
        .setup
        .as_ref()
        .map(|x| x.status().diagnostics)
        .unwrap_or_default();
    let mut c = lock(&s.config);
    c.ok = true;
    c.errors = warnings;
    c.kind = kiseki_api::setup::ConfigKind::Ok;
    c.diagnostics.clone_from(&diagnostics);
    diagnostics
}

/// Whether two loaded configs are the same printer: compared through
/// `Debug` (`PrinterConfig` has no `PartialEq`), without what only
/// diagnostics use: the warnings, the notes on overridden values, and the
/// positions, which move with comments, blank lines and the length of a
/// value (each `Origin` and `Spots`, and the board files' `origins` maps,
/// `HashMap`s whose order differs between two loads). A macro's line
/// numbers do count: the running machine reports them. Errs
/// towards "changed", which only costs a session restart: when the text
/// cannot be cut cleanly the configs count as different.
fn same_config(a: &PrinterConfig, b: &PrinterConfig) -> bool {
    let text = |c: &PrinterConfig| {
        let mut c = c.clone();
        c.warnings.clear();
        c.overridden.clear();
        // Which overlays there are and what they set: none is in force.
        c.overlays.clear();
        without_blocks(&format!("{c:?}"), POSITIONS)
    };
    match (text(a), text(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// What `Debug` prints before a block of positions.
const POSITIONS: &[&str] = &[" origins: {", "Origin {", "Spots {"];

/// `text` without every `{...}` that follows one of `keys` (each ends in
/// the opening brace). Aware of the string literals `Debug` prints (quotes
/// escaped inside), so a brace or the key itself inside a user string
/// counts for nothing. `None` when the text is not cleanly cut (an
/// unterminated string or an unbalanced brace).
fn without_blocks(text: &str, keys: &[&str]) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut in_str = false;
    let mut esc = false;
    // Brace depth inside a block being skipped (0: not skipping).
    let mut depth = 0usize;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let ch = rest.chars().next()?;
        let n = ch.len_utf8();
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
        } else if depth == 0
            && let Some(key) = keys.iter().find(|k| rest.starts_with(**k))
        {
            // The key's last character is the brace that opens the block.
            depth = 1;
            i += key.len();
            continue;
        } else if ch == '"' {
            in_str = true;
        } else if depth > 0 {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        i += n;
                        continue;
                    }
                }
                _ => {}
            }
        }
        if depth == 0 {
            out.push(ch);
        }
        i += n;
    }
    (!in_str && depth == 0).then_some(out)
}

/// Whether `machine.abort` can end the queued command `method`: the ones
/// that run a machine operation (which looks at the machine's abort flag)
/// or may be about to start one. A reload, a reconnect and a recover are
/// bounded and look at nothing.
fn is_abortable(method: &str) -> bool {
    matches!(
        method,
        "gcode.run"
            | "gcode.batch"
            | "machine.home"
            | "machine.enable"
            | "machine.disable"
            | "job.start"
            | "eddy.status"
            | "eddy.start"
            | "machine.force_move"
            | "machine.jog"
            | "eddy.accept"
            | "eddy.sensitivity"
            | "heater.calibrate"
            | "resonance.measure"
            | "accel.record"
            | "probe.at"
            | "machine.endstops"
            | "session.open"
    )
}

/// Whether a fault a board held at bring-up (cleared by `Machine::start`)
/// is only a warning: `HostLost`, which a previous host leaves behind
/// when it ended with something moving, enabled or heating (it died, or
/// its link was cut; the device stopped motion and, after the timeout,
/// released its drivers on its own). A normal daemon stop releases and
/// turns off everything first and leaves none
/// (`tests/integration/shutdown_host_lost.rs`). Every other fault latches the daemon.
pub fn bring_up_fault_is_benign(f: &kiseki_proto::Fault) -> bool {
    f.code == kiseki_proto::FaultCode::HostLost
}

/// `mesh.get`: from the last look at the machine (never waits for it).
fn mesh_get(s: &Shared) -> kiseki_api::MeshGetResult {
    let p = lock(&s.published);
    match &p.snap {
        Some(snap) => kiseki_api::MeshGetResult {
            mesh: snap
                .status
                .mesh
                .as_ref()
                .map(|(m, active)| convert::mesh(m, *active)),
            age_s: s
                .clock
                .now()
                .saturating_duration_since(snap.at)
                .as_secs_f64(),
        },
        None => kiseki_api::MeshGetResult {
            mesh: None,
            age_s: 0.0,
        },
    }
}

/// `objects.subscribe`: replace the connection's selection and answer
/// with its full values; deltas follow from the next model on. Under the
/// clients lock, so that no delta of the old selection or of a newer model
/// can come between the answer and the new selection taking effect. A
/// refused selection leaves the old one in place.
fn objects_subscribe(s: &Shared, c: ClientId, id: u64, p: objects::ObjectsSubscribeParams) {
    let min = match p.min_interval_s {
        None => STATE_INTERVAL,
        Some(v) if (0.0..=86_400.0).contains(&v) => STATE_INTERVAL.max(Duration::from_secs_f64(v)),
        Some(v) => {
            let e = ApiError::new(
                ErrorCode::BadRequest,
                format!("objects.subscribe: min_interval_s {v} is outside 0..=86400"),
            );
            return s.respond(c, Some(id), Err(e));
        }
    };
    let mut cl = lock(&s.clients);
    let Some(e) = cl.get_mut(&c) else { return };
    let b = lock(&s.published).built.clone();
    let (result, error) = match objects::resolve(&b.model, &p.select) {
        Err(err) => (None, Some(err)),
        Ok(sel) => {
            let cur = objects::select_values(b.values(), &b.model, &sel);
            let r = objects::ObjectsGetResult {
                seq: b.model.seq,
                generation: b.model.generation,
                objects: cur.clone().into_iter().collect(),
            };
            e.objects = Some(ObjSub {
                select: sel,
                min_interval: min,
                sent: cur,
                at: Some(s.clock.now()),
            });
            match to_value(&r) {
                Ok(v) => (Some(v), None),
                Err(err) => (None, Some(err)),
            }
        }
    };
    e.sink.send(&Arc::new(ServerMessage::Response(Response {
        id: Some(id),
        result,
        error,
        seq: Some(b.model.seq),
    })));
}

/// One request on the intake thread: reads and immediate commands are
/// answered here; queued ones are refused or put on the queue.
///
/// **The intake never takes the machine lock** (K-705): it serves
/// `estop`, and an operation can hold that lock for minutes (a homing, a
/// Z tilt, a bed mesh, an eddy sweep, every one in one guard). So no arm
/// calls `Machine::state`, `status`, `fans`, `homed` or
/// `eddy_probe_session`, nor `refresh(true, ..)`, nor anything that does
/// (an inject reply runs here when the job refuses it: it must not either).
/// The machine state an arm needs is the last look (`quick_summary`, the
/// published snapshot); a state change of the daemon's own publishes with
/// `refresh(false, ..)` or `kick`. Calls that only raise a flag or take
/// the machine's queue lock (`abort`, `skip_dwell`) are fine. The one
/// exception is [`estop`]: `Machine::halt` takes the lock ahead of every
/// other caller once the abort flag has ended its holder, and its
/// `refresh(true, ..)` and the state in the answer to an `M112` follow the
/// halt.
///
/// Nor does it wait on the machine lock through another thread (K-782).
/// The rule is a lock order: **the machine lock comes before every daemon
/// `std` lock and every job handle lock** (`status`, `inbox`, the object
/// cell). A thread may take those while it holds the machine lock (the
/// recover gate, the eddy progress callback, progress events, macro
/// object reads do); **none waits for the machine lock while holding
/// one**, whichever the intake or the publisher may take (`live`, `eddy`,
/// `published`, `clients`, `queue`, ... are examples, not the list). Read
/// the machine first, or copy what is needed out of the `std` lock and
/// release it, then read the machine. (In a virtual-time test a breach
/// stops the world: the intake or the publisher blocks on the `std` lock
/// holding the run token.)
fn intake(s: &Arc<Shared>, c: ClientId, id: u64, call: Call) {
    use kiseki_api::setup::SetupCall;
    // `M112` typed on a console: the emergency stop, whatever else runs or
    // would refuse a line.
    let call = match call {
        Call::GcodeRun(p) if kiseki_api::is_m112(&p.line) => {
            let r = estop(
                s,
                &format!("client {} (M112)", c.0),
                ESTOP_GCODE_REASON,
                Some(c),
            );
            let text = if r.halted {
                "emergency stop: heaters off, every device halted; recover to go on"
            } else if r.pending {
                "emergency stop: latched, the machine is halted as it comes up; recover to go on"
            } else {
                "emergency stop: latched; there is no machine"
            };
            // The stop has ended whatever held the machine lock.
            let machine = s
                .machine()
                .map_or_else(|| "none".into(), |m| m.state().to_string());
            let out = OutputResult {
                output: vec![text.into()],
                machine,
            };
            return console_answer(s, c, id, p.line, Ok(out));
        }
        call => call,
    };
    // A flash job: its own slot (`core_flash.rs`); while one holds the
    // devices nothing else is queued and no output action is taken.
    let call = match call {
        Call::Setup(SetupCall::FlashStart(p)) => return flash::intake_start(s, c, id, p),
        Call::Setup(SetupCall::FlashCancel(p)) => return flash::intake_cancel(s, c, id, &p.job_id),
        Call::Setup(SetupCall::FlashJob(p)) => {
            let v = lock(&s.flash).view(p.since, s.clock.now());
            return s.respond_ok(c, id, &v);
        }
        call if (call.class() == Class::Queued
            || matches!(call, Call::HeaterSetTarget(_) | Call::FanSet(_)))
            && lock(&s.live).flash_busy =>
        {
            let e = ApiError::new(
                ErrorCode::Busy,
                format!(
                    "{}: a flash job holds the devices; try again when it has ended",
                    call.method()
                ),
            );
            return s.respond(c, Some(id), Err(e));
        }
        call => call,
    };
    // A plugin's own session is open: it would wait for itself.
    if call.class() == Class::Queued
        && !matches!(
            call,
            Call::SessionCall(_)
                | Call::SessionClose(_)
                | Call::StreamOpen(_)
                | Call::StreamClose(_)
        )
        && let Some(e) = ext::waits_for_itself(s, c, &call)
    {
        return s.respond(c, Some(id), Err(e));
    }
    // A console line: to the running job's runner, refused, or queued,
    // decided under one look at the live state (section 16).
    let call = match call {
        Call::GcodeRun(p) => match console_route(s) {
            ConsoleRoute::Queue => Call::GcodeRun(p),
            ConsoleRoute::Job(job) => return inject_console_line(s, c, id, job, p.line),
            ConsoleRoute::Refuse(summary, why) => {
                let e = ApiError::state(summary, format!("gcode.run: {why}"));
                return s.respond(c, Some(id), Err(e));
            }
        },
        Call::GcodeBatch(p) => match console_route(s) {
            ConsoleRoute::Queue => Call::GcodeBatch(p),
            ConsoleRoute::Job(_) | ConsoleRoute::Refuse(..) => {
                let summary = s.quick_summary();
                let e = ApiError::state(
                    summary,
                    format!(
                        "gcode.batch: not while {summary} (a batch is console G-code; job.cancel first)"
                    ),
                );
                return s.respond(c, Some(id), Err(e));
            }
        },
        // A measurement, a shaper change or a heater's new gains are refused
        // during a job (decision 6; a job's shapers are its own, decision 9).
        call @ (Call::ResonanceMeasure(_)
        | Call::ResonanceApply(_)
        | Call::HeaterApply(_)
        | Call::EddySensitivity
        | Call::EddySensitivityApply
        | Call::EddyOffsetApply
        | Call::AccelRecord(_)) => {
            let summary = s.quick_summary();
            if matches!(summary, Summary::Printing | Summary::Paused) {
                let e = ApiError::state(summary, format!("{}: not while {summary}", call.method()));
                return s.respond(c, Some(id), Err(e));
            }
            call
        }
        // An output action: to the actions thread in every state that has
        // a machine, never behind the queue or a job's lines
        // (`docs/dev/09-host.md`, "Typed methods for the panels").
        call @ (Call::HeaterSetTarget(_) | Call::FanSet(_)) => {
            return action_intake(s, c, id, call);
        }
        call @ (Call::SessionCall(_)
        | Call::SessionClose(_)
        | Call::StreamOpen(_)
        | Call::StreamClose(_)) => {
            return ext::intake(s, c, id, call);
        }
        // Takes the machine lock, which this thread must not (K-705).
        Call::ExtRestart(p) => {
            return s.respond(c, Some(id), ext::restart(s, &p));
        }
        call if is_read(&call) => return read_intake(s, c, id, call),
        // A plugin's own do not come here (`core_ext`, `Bridge::stage`).
        call @ (Call::StageConfigure(_)
        | Call::StageSet(_)
        | Call::ExtDataDir
        | Call::ExtStateSet(_)) => {
            let e = ApiError::new(
                ErrorCode::Forbidden,
                format!("{}: only for a plugin's own program", call.method()),
            );
            return s.respond(c, Some(id), Err(e));
        }
        // Queued in order behind what is already queued, refused unless the
        // printer is idle (user decision 2026-12-07).
        Call::HeaterOffAll => {
            if let Some(why) = off_all_not_idle(s) {
                let e = ApiError::state(
                    s.quick_summary(),
                    format!("heater.off_all: only while the printer is idle: {why}"),
                );
                return s.respond(c, Some(id), Err(e));
            }
            Call::HeaterOffAll
        }
        // A job does not wait behind a running measurement or recording, nor
        // behind a session, open or waiting for its turn: refused.
        call @ Call::JobStart(_) => {
            let what = {
                let q = s.queue.lock();
                match q.running {
                    Some("resonance.measure") => Some("a resonance measurement is running"),
                    Some("accel.record") => Some("an accelerometer recording is running"),
                    Some("session.open") => Some("a session is running"),
                    _ if q.items.iter().any(|i| matches!(i.call, Call::SessionOpen)) => {
                        Some("a session waits to be opened")
                    }
                    _ => None,
                }
            };
            if let Some(what) = what {
                let e = ApiError::new(
                    ErrorCode::Refused,
                    format!("job.start: {what} (machine.abort ends it)"),
                );
                return s.respond(c, Some(id), Err(e));
            }
            call
        }
        call => call,
    };
    match call {
        Call::StateGet => s.respond_ok(c, id, &*s.doc()),
        Call::Subscribe(p) if p.topics.contains(&Topic::Objects) => s.respond(
            c,
            Some(id),
            Err(ApiError::new(
                ErrorCode::BadRequest,
                "subscribe: the `objects` topic is started by `objects.subscribe`",
            )),
        ),
        Call::ObjectsList => {
            let b = lock(&s.published).built.clone();
            s.respond_ok(
                c,
                id,
                &objects::ObjectsListResult {
                    generation: b.model.generation,
                    objects: b.model.list(),
                },
            );
        }
        Call::ObjectsSchema(p) => {
            // Deduplicate before building the answer: a client could send
            // the same kind many thousand times, and each clone of a
            // `KindSchema` would cost the intake (in front of an `estop`).
            // The `Kind` enum parse already refuses unknown names.
            let wanted: BTreeSet<objects::Kind> = p
                .kinds
                .unwrap_or_else(|| objects::KINDS.to_vec())
                .into_iter()
                .collect();
            let r = objects::ObjectsSchemaResult {
                kinds: wanted
                    .into_iter()
                    .map(|k| (k.name().to_string(), objects::kind_schema(k).clone()))
                    .collect(),
            };
            s.respond_ok(c, id, &r);
        }
        Call::ObjectsGet(p) => {
            let b = lock(&s.published).built.clone();
            let r = objects::resolve(&b.model, &p.select).and_then(|sel| {
                to_value(&objects::ObjectsGetResult {
                    seq: b.model.seq,
                    generation: b.model.generation,
                    objects: objects::select_values(b.values(), &b.model, &sel)
                        .into_iter()
                        .collect(),
                })
            });
            s.respond(c, Some(id), r);
        }
        Call::ObjectsSubscribe(p) => objects_subscribe(s, c, id, p),
        Call::ObjectsUnsubscribe => {
            if let Some(e) = lock(&s.clients).get_mut(&c) {
                e.objects = None;
            }
            s.respond_ok(c, id, &Ack {});
        }
        Call::HeaterLast => {
            let r = lock(&s.heaters).clone();
            s.respond_ok(c, id, &r);
        }
        Call::ResonanceLast => {
            let r = lock(&s.resonance).clone();
            s.respond_ok(c, id, &r);
        }
        Call::ResonanceData(p) => {
            let r = parse_axis(&p.axis, "resonance.data").and_then(|axis| {
                match lock(&s.sweeps).get(axis.index()).cloned().flatten() {
                    Some((t_s, rec)) => to_value(&convert::resonance_data(t_s, &rec, &p)),
                    None => Err(ApiError::new(
                        ErrorCode::Refused,
                        format!(
                            "resonance.data: no samples of {}: its latest run did not get to the end of the sweep, or there was none on this machine",
                            axis.name().to_uppercase()
                        ),
                    )),
                }
            });
            s.respond(c, Some(id), r);
        }
        Call::AccelData(p) => {
            let last = lock(&s.accel_last).clone();
            let r = match last {
                Some((rid, rec)) if p.id == 0 || rid == p.id => convert::accel_data(rid, &rec, &p)
                    .map_err(|e| ApiError::new(ErrorCode::BadRequest, e))
                    .and_then(|d| to_value(&d)),
                Some((rid, _)) => Err(ApiError::new(
                    ErrorCode::Refused,
                    format!(
                        "accel.data: recording {} was replaced by recording {rid}",
                        p.id
                    ),
                )),
                None => Err(ApiError::new(
                    ErrorCode::Refused,
                    "accel.data: no recording since the daemon started (accel.record first)",
                )),
            };
            s.respond(c, Some(id), r);
        }
        Call::Subscribe(p) => {
            let (topics, new) = {
                let mut cl = lock(&s.clients);
                let Some(e) = cl.get_mut(&c) else { return };
                let new: Vec<Topic> = p
                    .topics
                    .iter()
                    .copied()
                    .filter(|t| e.topics.insert(*t))
                    .collect();
                (e.topics.iter().copied().collect::<Vec<_>>(), new)
            };
            s.respond_ok(c, id, &TopicsResult { topics });
            // What a new subscriber starts from.
            let Some(sink) = s.sink(c) else { return };
            let send = |n| sink.send(&Arc::new(ServerMessage::Notification(n)));
            for t in new {
                match t {
                    Topic::Event => {
                        let evs: Vec<Event> = lock(&s.published).events.iter().cloned().collect();
                        evs.into_iter().for_each(|e| send(Notification::Event(e)));
                    }
                    Topic::Job => {
                        let (j, jid) = {
                            let l = lock(&s.live);
                            (l.job.as_ref().map(JobHandle::status), l.job_id.clone())
                        };
                        if let Some(j) = j {
                            send(Notification::Job(convert::job_status(&j, jid)));
                        }
                    }
                    Topic::Console => {
                        // The snapshot under `published` copies pointers, not
                        // text; the (bounded) text is cloned only as each
                        // entry is sent below.
                        let es: Vec<Arc<ConsoleEntry>> =
                            lock(&s.published).console.iter().cloned().collect();
                        es.into_iter()
                            .for_each(|e| send(Notification::Console((*e).clone())));
                    }
                    Topic::Objects => {}
                }
            }
        }
        Call::Unsubscribe(p) => {
            let topics = {
                let mut cl = lock(&s.clients);
                let Some(e) = cl.get_mut(&c) else { return };
                for t in &p.topics {
                    e.topics.remove(t);
                }
                e.topics.iter().copied().collect::<Vec<_>>()
            };
            s.respond_ok(c, id, &TopicsResult { topics });
        }
        // Directory I/O goes to the files thread: a slow file system never
        // holds the intake (and so an `estop`) up.
        call @ (Call::FilesList | Call::FilesDelete(_) | Call::Setup(_)) => {
            let full = {
                let mut q = s.files.lock();
                if q.items.len() >= FILES_BOUND {
                    true
                } else {
                    q.items.push_back((c, id, call));
                    false
                }
            };
            if full {
                let e = ApiError::new(
                    ErrorCode::Busy,
                    format!("too many file requests waiting ({FILES_BOUND})"),
                );
                return s.respond(c, Some(id), Err(e));
            }
            s.files.notify_all();
        }
        Call::JobPause | Call::JobResume | Call::JobCancel => {
            // Answered from what was asked of the job so far, not from the
            // runner's status (which follows up to 100 ms later).
            let r: Result<(), String> = {
                let mut l = lock(&s.live);
                let job = l.job.clone();
                let state = job.as_ref().map(|j| j.status().state);
                match (job, state) {
                    (Some(j), Some(st)) if !st.is_final() => match call {
                        Call::JobCancel => {
                            l.cancelling = true;
                            // A heater raise accepted before the cancel is
                            // dropped, before the cancel acts.
                            s.stop_epoch.fetch_add(1, Ordering::SeqCst);
                            j.cancel();
                            Ok(())
                        }
                        _ if l.cancelling => Err("the job is cancelling".into()),
                        Call::JobPause if l.want_paused => Err(format!(
                            "the job is {}",
                            if st == JobState::Paused {
                                "paused"
                            } else {
                                "pausing"
                            }
                        )),
                        Call::JobPause => {
                            l.want_paused = true;
                            j.pause();
                            Ok(())
                        }
                        _ if !l.want_paused => Err("the job is not paused".into()),
                        _ => {
                            l.want_paused = false;
                            j.resume();
                            Ok(())
                        }
                    },
                    (_, Some(st)) => Err(format!("the job is {st}")),
                    _ => Err("no job".into()),
                }
            };
            match r {
                Ok(()) => s.respond_ok(c, id, &Ack {}),
                Err(what) => s.respond(
                    c,
                    Some(id),
                    Err(ApiError::state(
                        s.quick_summary(),
                        format!("{}: {what}", call.method()),
                    )),
                ),
            }
        }
        Call::JobObjects => {
            // Handle and identifier in one snapshot under one lock, so the
            // list and the id always belong to the same job.
            let (job, jid) = {
                let l = lock(&s.live);
                (l.job.clone(), l.job_id.clone())
            };
            match job {
                Some(j) => s.respond_ok(
                    c,
                    id,
                    &kiseki_api::JobObjectsResult {
                        job: jid,
                        objects: convert::object_states(&j.objects()),
                        bed: lock(&s.bed).clone(),
                    },
                ),
                None => s.respond(
                    c,
                    Some(id),
                    Err(ApiError::state(s.quick_summary(), "job.objects: no job")),
                ),
            }
        }
        Call::JobExcludeObject(ref p) => {
            // `job` and `cancelling` under one lock: the cancel is known
            // here at once, the runner's status shows it up to one status
            // interval later.
            let (job, cancelling, running) = {
                let l = lock(&s.live);
                (l.job.clone(), l.cancelling, l.job_id.clone())
            };
            let r = match job {
                Some(_) if p.job.is_some() && p.job != running => Err(
                    "the job has changed since the object list was read (job id mismatch)"
                        .to_string(),
                ),
                Some(_) if cancelling => Err("the job is cancelling".to_string()),
                Some(j) => j.exclude_object(&p.name),
                None => Err("no job".to_string()),
            };
            match r {
                Ok(newly) => {
                    if newly {
                        s.event(
                            Level::Info,
                            format!("object excluded: {} (by client {})", p.name, c.0),
                        );
                        // The excluded list is daemon-sourced (the job's
                        // object cell): the look need not wait for the
                        // machine lock, and must not (K-705).
                        s.refresh(false, Some(c));
                    }
                    s.respond_ok(c, id, &Ack {});
                }
                Err(what) => {
                    s.event(
                        Level::Warn,
                        format!(
                            "exclude object `{}` refused (by client {}): {what}",
                            p.name, c.0
                        ),
                    );
                    s.respond(
                        c,
                        Some(id),
                        Err(ApiError::state(
                            s.quick_summary(),
                            format!("job.exclude_object: {what}"),
                        )),
                    );
                }
            }
        }
        Call::Estop => {
            let r = estop(s, &format!("client {}", c.0), ESTOP_REASON, Some(c));
            s.respond_ok(c, id, &r);
        }
        Call::LogGet(p) => s.respond_ok(c, id, &log_page(s, &p)),
        Call::MeshGet => s.respond_ok(c, id, &mesh_get(s)),
        Call::MacrosList => s.respond_ok(
            c,
            id,
            &kiseki_api::MacrosResult {
                macros: lock(&s.macros).clone(),
            },
        ),
        Call::GcodeOffsetSet(ref p) | Call::GcodeOffsetAdjust(ref p) => {
            let v = [p.x, p.y, p.z];
            let change = if matches!(call, Call::GcodeOffsetSet(_)) {
                OffsetChange {
                    set: v,
                    ..OffsetChange::default()
                }
            } else {
                OffsetChange {
                    adjust: v,
                    ..OffsetChange::default()
                }
            };
            let line = offset_line(&call, p);
            let r = match s.gcode_offset.apply(&change) {
                Ok((old, new)) => {
                    if old != new {
                        s.event(
                            Level::Info,
                            format!(
                                "{} by client {}: {}",
                                call.method(),
                                c.0,
                                kiseki_gcode::format_offset(new)
                            ),
                        );
                        // The offset is daemon-sourced (the session's
                        // cell): the look need not wait for the machine
                        // lock, and must not (K-705).
                        s.refresh(false, Some(c));
                    }
                    to_value(&convert::gcode_offset(new))
                }
                Err(e) => Err(ApiError::new(
                    ErrorCode::Refused,
                    e.replacen("SET_GCODE_OFFSET", call.method(), 1),
                )),
            };
            // An action's console entry; no machine read.
            action_answer(s, c, id, line, r);
        }
        // A cell action (docs/dev/09-host.md, "Cells"): written here in every
        // state, read by the interpreter at its next planned move.
        Call::FactorsSet(ref p) => {
            let line = factors_line(p);
            let r = if p.speed.is_none() && p.flow.is_none() {
                Err(ApiError::new(
                    ErrorCode::BadRequest,
                    "factors.set: give speed or flow (percent)",
                ))
            } else {
                match s.factors.apply(p.speed, p.flow) {
                    Ok((old, new)) => {
                        if old != new {
                            s.event(
                                Level::Info,
                                format!(
                                    "factors.set by client {}: speed {} %, flow {} %",
                                    c.0, new.speed, new.flow
                                ),
                            );
                            // Daemon-sourced (the session's cell): never
                            // the machine lock (K-705).
                            s.refresh(false, Some(c));
                        }
                        to_value(&convert::factors(new))
                    }
                    Err(e) => Err(ApiError::new(
                        ErrorCode::BadRequest,
                        format!("factors.set: {e}"),
                    )),
                }
            };
            action_answer(s, c, id, line, r);
        }
        Call::QueueClear => {
            let why = format!("cancelled by queue.clear (client {})", c.0);
            let mut n = drop_queued(s, &why);
            // Console lines waiting for a job are queued commands too.
            // (The live lock is released first: the replies take
            // `published` and `clients` and send. None reads the machine,
            // K-705.)
            let job = lock(&s.live).job.clone();
            if let Some(j) = job {
                n += j.drop_injected(&why) as u32;
            }
            if n > 0 {
                s.event(
                    Level::Info,
                    format!(
                        "queue.clear by client {}: {n} queued command(s) cancelled",
                        c.0
                    ),
                );
                // The answer follows the new `daemon.queue_pending` (the
                // queue is daemon-sourced only, so the look need not wait
                // for the machine lock).
                s.refresh(false, Some(c));
            }
            s.respond_ok(c, id, &QueueClearResult { dropped: n });
        }
        Call::MachineAbort => {
            let summary = s.quick_summary();
            let why = format!("cancelled by machine.abort (client {})", c.0);
            if matches!(summary, Summary::Printing | Summary::Paused) && !drop_waiting_job(s, &why)
            {
                let e = ApiError::state(
                    summary,
                    format!(
                        "machine.abort: not while {summary}: job.cancel ends a job, estop stops everything"
                    ),
                );
                return s.respond(c, Some(id), Err(e));
            }
            // Read and marked under the queue lock the command thread takes
            // its commands with: the mark belongs to the command running now.
            // Only a command that looks at the abort is marked and signalled
            // (a reload, reconnect or recover is bounded and does not).
            // The machine's flag is raised in the same critical section (an
            // atomic store; the machine is fetched under `live`, which nests
            // inside the queue lock as `job.start`'s intake does, and is
            // released at once), so the raise belongs to the command marked:
            // the next command is taken under this lock and its abort hold
            // clears an older flag, so a raise for this command cannot land
            // in the next one's hold (K-142). The motion thread is woken
            // after the lock is released (a late wake-up is harmless).
            let (running, abortable, machine) = {
                let mut q = s.queue.lock();
                let abortable = q.running.is_some_and(is_abortable);
                let machine = abortable.then(|| s.machine()).flatten();
                if abortable {
                    q.aborted = true;
                    // Answered `signalled`: a heater raise accepted before
                    // it is dropped, before the abort acts.
                    s.stop_epoch.fetch_add(1, Ordering::SeqCst);
                    if !q.session_quiet
                        && let Some(m) = &machine
                    {
                        m.raise_abort();
                    }
                }
                (q.running, abortable, machine)
            };
            let effect = match (running, abortable) {
                (None, _) => AbortEffect::Nothing,
                (Some(_), false) => AbortEffect::NotAbortable,
                (Some(_), true) => AbortEffect::Signalled,
            };
            if let Some(r) = running {
                if abortable {
                    if let Some(m) = &machine {
                        m.wake_after_abort();
                    }
                    s.event(
                        Level::Warn,
                        format!("machine.abort by client {}: {r} told to end", c.0),
                    );
                } else {
                    s.event(
                        Level::Info,
                        format!(
                            "machine.abort by client {}: {r} cannot be aborted (estop stops everything)",
                            c.0
                        ),
                    );
                }
            }
            s.respond_ok(
                c,
                id,
                &AbortResult {
                    running: running.map(String::from),
                    effect,
                },
            );
        }
        Call::MachineSkipDwell => {
            // Any dwell being waited out (console line, batch, job; also
            // while printing): ended, the next line goes on. Nothing else
            // (heat waits included) is touched.
            let skipped = s.machine().is_some_and(|m| m.skip_dwell());
            if skipped {
                s.event(
                    Level::Info,
                    format!("machine.skip_dwell by client {}: the dwell was ended", c.0),
                );
            }
            s.respond_ok(c, id, &kiseki_api::SkipDwellResult { skipped });
        }
        call => {
            debug_assert_eq!(call.class(), Class::Queued);
            let summary = s.quick_summary();
            // Faulted passes: `machine.recover` is allowed there, the rest
            // is refused by the command thread, which looks at the machine.
            // `session.reconnect` also with no device and on a shut-down
            // machine (section 3's table).
            // `config.reload` also with a config error (section 3's table),
            // and while connecting: the bring-up runs on the command thread
            // (often a reload's own), and the reload queues behind it. A
            // SIGHUP sent while an earlier reload brings the machine up is
            // not refused: it runs after the bring-up, unless an emergency
            // stop, a shutdown or a full queue cancels it as any queued
            // command (K-951).
            let reconnect = matches!(call, Call::SessionReconnect);
            let reload = matches!(call, Call::ConfigReload);
            let allowed = matches!(summary, Summary::Idle | Summary::Faulted)
                || ((reconnect || reload)
                    && matches!(summary, Summary::NoDevice | Summary::Shutdown))
                || (reload && matches!(summary, Summary::ConfigError | Summary::Connecting));
            // A request from a signal has nobody to answer: its refusal is
            // an event.
            let refuse = |e: ApiError| {
                if c == SIGNAL_CLIENT {
                    let now = (s.t_s() * 1000.0) as u64 + 1;
                    let last = s.signal_refusal_ms.load(Ordering::SeqCst);
                    if last == 0 || now >= last + SIGNAL_REFUSAL_GAP_MS {
                        s.signal_refusal_ms.store(now, Ordering::SeqCst);
                        s.event(
                            Level::Warn,
                            format!("config reload (signal SIGHUP) refused: {}", e.message),
                        );
                    }
                }
                s.respond(c, Some(id), Err(e));
            };
            if !allowed {
                let e = ApiError::state(summary, format!("{}: not while {summary}", call.method()));
                return refuse(e);
            }
            let (latched, estop_seq) = {
                let l = lock(&s.live);
                (l.latched, l.estop_seq)
            };
            // A reconnect is taken while latched: its new machine is
            // halted as it comes up and the latch stays until a recover
            // requested after the stop (the way back after a stop on a
            // lost link, which no recover can clear). A reload likewise
            // (it ends the session the same way, or changes nothing).
            if latched
                && !matches!(
                    call,
                    Call::MachineRecover | Call::SessionReconnect | Call::ConfigReload
                )
            {
                let e = ApiError::state(
                    Summary::Faulted,
                    format!(
                        "{}: an emergency stop is latched; machine.recover first",
                        call.method()
                    ),
                );
                return refuse(e);
            }
            let eddy_refusal = match &call {
                Call::JobStart(_) if lock(&s.eddy).session.is_some() => Some(ApiError::state(
                    summary,
                    "job.start: an eddy calibration session is open: eddy.accept or eddy.abort first",
                )),
                _ => None,
            };
            // A signal's reload while another one still waits in the queue
            // (a SIGHUP burst during a bring-up): that one reads the file as
            // it is when it runs, so this one adds nothing. Nobody waits
            // for an answer; API reloads stay one per request.
            let signal_reload = c == SIGNAL_CLIENT && matches!(call, Call::ConfigReload);
            let mut coalesced = false;
            let full = {
                let mut q = s.queue.lock();
                // Once more: its session may have begun since the first look.
                if let Some(e) = ext::waits_for_itself(s, c, &call) {
                    drop(q);
                    return refuse(e);
                }
                if eddy_refusal.is_some() {
                    false
                } else if signal_reload
                    && q.items
                        .iter()
                        .any(|i| i.client == SIGNAL_CLIENT && matches!(i.call, Call::ConfigReload))
                {
                    coalesced = true;
                    false
                } else if q.items.len() >= QUEUE_BOUND {
                    true
                } else {
                    if let Call::JobStart(p) = &call {
                        // From here on nothing else queues (decision 7).
                        let mut l = lock(&s.live);
                        if p.run.is_none() && l.uploading.contains_key(&p.file) {
                            drop(l);
                            drop(q);
                            let e = ApiError::state(
                                s.quick_summary(),
                                format!(
                                    "`{}` is being uploaded; start it once the upload is done",
                                    p.file
                                ),
                            );
                            return refuse(e);
                        }
                        // A config file being written (setup.write):
                        // the job would run on a config that changes under
                        // it (`JobGate`).
                        if s.config_writing.load(Ordering::SeqCst) {
                            drop(l);
                            drop(q);
                            let e = ApiError::state(
                                s.quick_summary(),
                                "a config file is being written; start the job again in a moment",
                            );
                            return refuse(e);
                        }
                        // A flash job holds the devices (taken under
                        // this lock: `core_flash.rs`).
                        if l.flash_busy {
                            drop(l);
                            drop(q);
                            let e = ApiError::new(
                                ErrorCode::Busy,
                                "job.start: a flash job holds the devices",
                            );
                            return refuse(e);
                        }
                        l.starting = true;
                        l.job_file = Some(p.run.clone().unwrap_or_else(|| p.file.clone()));
                    }
                    if matches!(call, Call::HeaterOffAll) {
                        // Accepted: a heater raise accepted before it is
                        // dropped; the all-off runs later.
                        s.stop_epoch.fetch_add(1, Ordering::SeqCst);
                    }
                    q.items.push_back(Queued {
                        client: c,
                        id,
                        call,
                        estop_seq,
                    });
                    false
                }
            };
            if let Some(e) = eddy_refusal {
                return refuse(e);
            }
            if full {
                let e = ApiError::new(
                    ErrorCode::Busy,
                    format!("the command queue is full ({QUEUE_BOUND})"),
                );
                return refuse(e);
            }
            if coalesced {
                return;
            }
            if c == SIGNAL_CLIENT {
                s.event(Level::Info, "config reload requested by signal SIGHUP");
            }
            s.queue.notify_all();
            // The document shows what waits.
            s.kick();
        }
    }
}

/// Where a `gcode.run` goes ([`console_route`]).
enum ConsoleRoute {
    /// No job: the command queue, as any queued call.
    Queue,
    /// To the running or paused job's runner.
    Job(JobHandle),
    /// Refused `state` with this summary and reason.
    Refuse(Summary, &'static str),
}

/// Route a `gcode.run`: the summary, the job and the reason are all read
/// under one `live` lock, so a job that ends in between cannot give the
/// line the wrong reason (the review's finding 2). A job that has ended
/// but is not yet cleared still takes the line: its handle answers
/// `cancelled` ("the job ended ...").
fn console_route(s: &Shared) -> ConsoleRoute {
    let state = lock(&s.published)
        .snap
        .as_ref()
        .map(|x| x.status.state.clone());
    let l = lock(&s.live);
    let summary = s.summary_of(&l, state.as_ref());
    if !matches!(summary, Summary::Printing | Summary::Paused) {
        return ConsoleRoute::Queue;
    }
    if l.latched {
        return ConsoleRoute::Refuse(
            summary,
            "an emergency stop is latched; machine.recover first",
        );
    }
    if l.cancelling {
        return ConsoleRoute::Refuse(summary, "the job is cancelling");
    }
    match &l.job {
        Some(j) => ConsoleRoute::Job(j.clone()),
        // Printing with no job: a `job.start` is queued or opening its file.
        None => ConsoleRoute::Refuse(summary, "the job is starting"),
    }
}

/// The API error of a line a job did not run or that failed
/// ([`inject_console_line`]).
fn inject_error(s: &Shared, method: &str, e: &InjectError) -> ApiError {
    let code = match e {
        InjectError::Refused(_) => ErrorCode::Refused,
        // Only the job's runner answers `Failed` (never the intake), so
        // this look at the machine never holds the intake up (K-705).
        InjectError::Failed(_) => {
            if s.machine()
                .is_some_and(|m| matches!(m.state(), State::Faulted(_)))
            {
                ErrorCode::Fault
            } else {
                ErrorCode::Refused
            }
        }
        InjectError::Cancelled(_) => ErrorCode::Cancelled,
        InjectError::Busy(_) => ErrorCode::Busy,
    };
    ApiError::new(code, format!("{method}: {e}"))
}

/// An output action's own check against the config, at intake (the
/// machine's config needs no machine lock): a configured name, a number
/// in range. The machine checks them again under its lock.
fn check_action(m: &Machine, call: &Call) -> Result<(), ApiError> {
    let method = call.method();
    let bad = |msg: String| ApiError::new(ErrorCode::BadRequest, format!("{method}: {msg}"));
    let cfg = m.config();
    match call {
        Call::HeaterSetTarget(p) => {
            let names: Vec<&str> = cfg.heaters.iter().map(|h| h.name.as_str()).collect();
            let Some(h) = cfg.heaters.iter().find(|h| h.name == p.heater) else {
                return Err(bad(format!(
                    "no heater `{}` (heaters: {})",
                    p.heater,
                    list_or_none(&names)
                )));
            };
            if !(p.target.is_finite() && (0.0..=h.max_target).contains(&p.target)) {
                return Err(ApiError::new(
                    ErrorCode::Refused,
                    format!(
                        "{method}: heater `{}` target {} °C is outside 0..={} °C (its max-target)",
                        h.name, p.target, h.max_target
                    ),
                ));
            }
            Ok(())
        }
        Call::FanSet(p) => {
            let names: Vec<&str> = cfg.fans.iter().map(|f| f.name.as_str()).collect();
            if !cfg.fans.iter().any(|f| f.name == p.fan) {
                return Err(bad(format!(
                    "no fan `{}` (fans: {})",
                    p.fan,
                    list_or_none(&names)
                )));
            }
            if !(p.duty.is_finite() && (0.0..=1.0).contains(&p.duty)) {
                return Err(bad(format!("fan duty {}: must be 0..1", p.duty)));
            }
            Ok(())
        }
        _ => Err(bad("not an output action".into())),
    }
}

fn list_or_none(names: &[&str]) -> String {
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

/// The `console` topic line of an output action:
/// `heater.set_target hotend 210`, `fan.set part 0.50`.
fn action_line(call: &Call) -> String {
    match call {
        Call::HeaterSetTarget(p) => format!("heater.set_target {} {}", p.heater, p.target),
        Call::FanSet(p) => format!("fan.set {} {:.2}", p.fan, p.duty),
        c => c.method().to_string(),
    }
}

/// The `console` topic line of a `gcode_offset.*` call:
/// `gcode_offset.adjust z=+0.02`, `gcode_offset.set z=0.1`.
fn offset_line(call: &Call, p: &kiseki_api::GcodeOffsetParams) -> String {
    let adjust = matches!(call, Call::GcodeOffsetAdjust(_));
    let mut line = call.method().to_string();
    for (n, v) in [("x", p.x), ("y", p.y), ("z", p.z)] {
        if let Some(v) = v {
            line += &if adjust {
                format!(" {n}={v:+}")
            } else {
                format!(" {n}={v}")
            };
        }
    }
    line
}

/// The `console` topic line of a `factors.set` call:
/// `factors.set speed=90 flow=105`.
fn factors_line(p: &kiseki_api::FactorsParams) -> String {
    let mut line = "factors.set".to_string();
    for (n, v) in [("speed", p.speed), ("flow", p.flow)] {
        if let Some(v) = v {
            line += &format!(" {n}={v}");
        }
    }
    line
}

/// An action's answer: one entry on the `console` topic (applied or
/// refused, with the error), then the caller's answer. Takes `published`
/// and `clients` only: never the machine lock.
fn action_answer(s: &Shared, c: ClientId, id: u64, line: String, r: Result<Value, ApiError>) {
    // `motion.position` and `driver.reg.*` have none.
    if !line.is_empty() {
        console_entry(s, c, line, Vec::new(), r.as_ref().err().cloned());
    }
    s.respond(c, Some(id), r);
}

/// `fan.set`, `heater.set_target` on the intake: refused from
/// the published state and `live` (never the machine lock, K-705), checked
/// against the config, then handed to the actions thread with the stop
/// counters as they are now.
fn action_intake(s: &Arc<Shared>, c: ClientId, id: u64, call: Call) {
    // (Refused while a flash job holds the devices: [`intake`].)
    let method = call.method();
    let line = action_line(&call);
    let summary = s.quick_summary();
    let (latched, estop_seq, machine) = {
        let l = lock(&s.live);
        (l.latched, l.estop_seq, l.machine.clone())
    };
    let refusal = if latched {
        Some(ApiError::state(
            summary,
            format!("{method}: an emergency stop is latched; machine.recover first"),
        ))
    } else {
        match (summary, &machine) {
            (Summary::Faulted, _) => Some(ApiError::new(
                ErrorCode::Fault,
                format!("{method}: the machine is faulted (machine.recover first)"),
            )),
            (Summary::Idle | Summary::Printing | Summary::Paused, Some(m)) => {
                check_action(m, &call).err()
            }
            (summary, _) => Some(ApiError::state(
                summary,
                format!("{method}: not while {summary}"),
            )),
        }
    };
    if let Some(e) = refusal {
        return action_answer(s, c, id, line, Err(e));
    }
    action_queue(s, c, id, call, line, estop_seq);
}

/// `motion.position`, `driver.reg.*` and a client's `stage.clear`: answered by
/// the actions thread when no output action waits.
fn read_intake(s: &Arc<Shared>, c: ClientId, id: u64, call: Call) {
    let estop_seq = lock(&s.live).estop_seq;
    action_queue(s, c, id, call, String::new(), estop_seq);
}

/// The calls of [`read_intake`].
fn is_read(call: &Call) -> bool {
    matches!(
        call,
        Call::MotionPosition
            | Call::MotionMoves(_)
            | Call::MotionHistory(_)
            | Call::DriverRegRead(_)
            | Call::DriverRegWrite(_)
            | Call::StageClear(_)
    )
}

fn action_queue(s: &Arc<Shared>, c: ClientId, id: u64, call: Call, line: String, estop_seq: u64) {
    let method = call.method();
    let a = Action {
        client: c,
        id,
        call,
        line,
        estop_seq,
        epoch: s.stop_epoch.load(Ordering::SeqCst),
        recover_seq: s.recover_gen.load(Ordering::SeqCst),
    };
    let refused = {
        let mut q = s.actions.lock();
        if q.stop {
            Some((
                a,
                ErrorCode::Cancelled,
                "the daemon is shutting down".into(),
            ))
        } else if is_read(&a.call) {
            if q.reads.iter().filter(|r| r.client == c).count() >= READS_BOUND {
                let why = format!("too many of these calls waiting ({READS_BOUND})");
                Some((a, ErrorCode::Busy, why))
            } else {
                q.reads.push_back(a);
                None
            }
        } else if q.items.len() + usize::from(q.in_flight) >= ACTIONS_BOUND {
            let why = format!("too many output actions waiting ({ACTIONS_BOUND})");
            Some((a, ErrorCode::Busy, why))
        } else {
            q.items.push_back(a);
            None
        }
    };
    match refused {
        Some((a, code, why)) => {
            let e = ApiError::new(code, format!("{method}: {why}"));
            action_answer(s, a.client, a.id, a.line, Err(e));
        }
        None => s.actions.notify_all(),
    }
}

/// The `daemon-actions` thread: one output action at a time, each through
/// the machine's conditional set. Holds no daemon lock while
/// it waits for the machine lock (the lock order on [`intake`]).
fn actions_loop(s: &Arc<Shared>) {
    loop {
        let next = s.actions.wait_until(None, |q| {
            if q.inject {
                q.inject = false;
                return Some(None);
            }
            if q.stop {
                return Some(None);
            }
            if let Some(a) = q.items.pop_front() {
                q.in_flight = true;
                return Some(Some(a));
            }
            q.reads.pop_front().map(Some)
        });
        if s.injected("daemon-actions") {
            #[allow(clippy::panic)]
            {
                panic!("injected panic (daemon-actions)");
            }
        }
        let Some(Some(a)) = next else {
            if !s.actions.lock().stop {
                continue;
            }
            // Shutdown: what waits is answered, nothing is applied.
            let left: Vec<Action> = {
                let mut q = s.actions.lock();
                let q = &mut *q;
                q.items.drain(..).chain(q.reads.drain(..)).collect()
            };
            for a in left {
                let e = ApiError::new(
                    ErrorCode::Cancelled,
                    format!("{}: the daemon is shutting down", a.call.method()),
                );
                action_answer(s, a.client, a.id, a.line, Err(e));
            }
            return;
        };
        // Test hook: the action waits here, between intake and set.
        #[cfg(feature = "test-hooks")]
        {
            s.actions.lock().held = true;
            s.actions.notify_all();
            s.actions
                .wait_until(None, |q| (!q.hold || q.stop).then(|| q.held = false));
        }
        let r = apply_action(s, &a);
        action_answer(s, a.client, a.id, a.line, r);
        s.actions.lock().in_flight = false;
    }
}

/// What runs for the extrusion-minimum crossing rule: a job
/// printing (running or pausing) or a queued command other than a job
/// that has not been answered yet; `None` idle or paused. The text is the
/// refusal's tail with the way out: `machine.abort` is refused during a
/// job, which `job.pause` (the rule does not apply paused) or
/// `job.cancel` ends. Daemon state only, read before the machine lock
/// (lock order).
fn crossing_context(s: &Shared) -> Option<String> {
    let job = lock(&s.live).job.clone();
    if let Some(j) = job {
        match j.status().state {
            JobState::Paused => return None,
            st if !st.is_final() => {
                return Some("while the job prints; job.pause or job.cancel first".into());
            }
            _ => {}
        }
    }
    let running = s.queue.lock().running;
    let open = lock(&s.running_req).is_some();
    running
        .filter(|_| open)
        .map(|r| format!("while `{r}` runs; machine.abort ends it"))
}

/// One output action on the actions thread: the machine's conditional set
/// with the stop check on atomics, an `info` event when it
/// changed something, the state published before the answer.
fn apply_action(s: &Arc<Shared>, a: &Action) -> Result<Value, ApiError> {
    if matches!(a.call, Call::MotionPosition) {
        return ext::position(s);
    }
    if let Call::MotionMoves(p) = &a.call {
        return ext::moves(s, p);
    }
    if let Call::MotionHistory(p) = &a.call {
        return ext::history(s, p);
    }
    if matches!(a.call, Call::StageClear(_)) {
        return ext::stage::clear_for_client(s, a.client, &a.call);
    }
    if is_read(&a.call) {
        return driver::register(s, a);
    }
    let method = a.call.method();
    let Some(m) = s.machine() else {
        return Err(ApiError::state(
            s.quick_summary(),
            format!("{method}: no machine"),
        ));
    };
    // An output action is activity (the machine's idle timeout).
    let _busy = m.hold_busy();
    let crossing = crossing_context(s);
    // Asked inside the machine lock: atomics only.
    let raised = std::cell::Cell::new(false);
    let stop = |raise: bool| -> Option<String> {
        raised.set(raise);
        if s.estop_gen.load(Ordering::SeqCst) != a.estop_seq {
            Some("overtaken by an emergency stop".into())
        } else if s.stopping.load(Ordering::SeqCst) {
            Some("the daemon is shutting down".into())
        } else if s.recover_gen.load(Ordering::SeqCst) != a.recover_seq {
            Some("overtaken by machine.recover, session.reconnect or config.reload".into())
        } else if raise && s.session_gone.load(Ordering::SeqCst) == a.client.0 {
            Some("its session ended with its client gone".into())
        } else if raise && s.stop_epoch.load(Ordering::SeqCst) != a.epoch {
            Some("the raise was overtaken by machine.abort, job.cancel or heater.off_all".into())
        } else {
            None
        }
    };
    let check = kiseki_machine::ActionCheck {
        stop: &stop,
        crossing: crossing.as_deref(),
    };
    let (r, change) = match &a.call {
        Call::HeaterSetTarget(p) => {
            // Told to the client's open session before it is set, so that
            // the session's end cannot miss it.
            let note = |n| ext::beside(s, a.client, &p.heater, n);
            let at = s.clock.now();
            let set = |raised| Beside {
                target: p.target,
                raised,
                at,
            };
            let before = note(Some(set(true)));
            let r = m.set_temperature_action(&p.heater, p.target, &check);
            note(match r {
                Ok(kiseki_machine::ActionSet::Applied { .. }) => {
                    ext::set_by(s, a.client, &p.heater);
                    Some(set(raised.get() || before.is_some_and(|b| b.raised)))
                }
                _ => before,
            });
            (r, format!("{} {} °C", p.heater, p.target))
        }
        Call::FanSet(p) => (
            m.set_fan_action(&p.fan, p.duty, &check),
            format!("{} {:.0} %", p.fan, p.duty * 100.0),
        ),
        c => {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                format!("{}: not an output action", c.method()),
            ));
        }
    };
    match r {
        Ok(kiseki_machine::ActionSet::Dropped(why)) => Err(ApiError::new(
            ErrorCode::Cancelled,
            format!("{method}: {why}"),
        )),
        Ok(kiseki_machine::ActionSet::Applied { changed }) => {
            if changed {
                s.event(
                    Level::Info,
                    format!("{method} by client {}: {change}", a.client.0),
                );
            }
            // The answer follows the state it caused (no daemon lock held).
            s.refresh(true, Some(a.client));
            to_value(&OutputResult {
                output: Vec::new(),
                machine: m.state().to_string(),
            })
        }
        // A machine shut down (the daemon or the session ending): `state`.
        Err(e @ MachineError::State { .. }) => {
            Err(ApiError::state(s.quick_summary(), format!("{method}: {e}")))
        }
        Err(e) => {
            let mut err = machine_error(&m, &e);
            err.message = format!("{method}: {}", err.message);
            Err(err)
        }
    }
}

/// Why the printer is not idle for a `heater.off_all` at intake, or
/// `None` when it is (user decision 2026-12-07: a convenience, not a
/// safety stop, which is `estop`; only while idle). Idle: a session whose
/// machine, as last seen, is Connected, Configured or Ready (not faulted,
/// no emergency stop latched); no job printing, paused, starting (a
/// `job.start` queued) or cancelling; no eddy calibration session open;
/// nothing running on the command thread (any command: a console line may
/// be a homing, a Z tilt, a mesh or a macro; likewise `machine.home`,
/// `probe.at`, `heater.calibrate`, `resonance.measure`, a jog), a command
/// already answered counting as ended. Commands queued and not started do
/// not count: the all-off runs after them, in order. Reads daemon state
/// only: never the machine lock.
fn off_all_not_idle(s: &Shared) -> Option<String> {
    let summary = s.quick_summary();
    if lock(&s.live).latched {
        return Some("an emergency stop is latched: every heater is off already".into());
    }
    match summary {
        Summary::Idle => {}
        Summary::Faulted => {
            return Some("the machine is faulted: a fault turns every heater off".into());
        }
        other => return Some(format!("the printer is {other}")),
    }
    let running = s.queue.lock().running;
    if let Some(r) = running
        && lock(&s.running_req).is_some()
    {
        return Some(format!("`{r}` is running"));
    }
    if lock(&s.eddy).session.is_some() {
        return Some("an eddy calibration session is open".into());
    }
    None
}

/// `gcode.run` while a job prints or is paused (section 16): the line is
/// given to the job's runner, which runs it between its own lines and
/// answers through [`console_answer`].
fn inject_console_line(s: &Arc<Shared>, c: ClientId, id: u64, job: JobHandle, line: String) {
    let s2 = s.clone();
    let l2 = line.clone();
    job.inject(
        line,
        Box::new(move |r| {
            // The machine state is read only for a line the runner ran:
            // a refusal (`Cancelled`, `Busy`) is answered on the intake
            // (`inject` with the job ended or full, `drop_injected` from
            // `estop` and `queue.clear`), which never takes the machine
            // lock (K-705).
            let r = r
                .map_err(|e| inject_error(&s2, "gcode.run", &e))
                .map(|output| OutputResult {
                    output,
                    machine: s2
                        .machine()
                        .map_or_else(|| "none".into(), |m| m.state().to_string()),
                });
            console_answer(&s2, c, id, l2, r);
            s2.kick();
        }),
    );
}

/// A console line's answer: to the client that sent it, and on the
/// `console` topic for every subscriber.
fn console_answer(
    s: &Shared,
    client: ClientId,
    id: u64,
    line: String,
    r: Result<OutputResult, ApiError>,
) {
    let (output, error) = match &r {
        Ok(o) => (o.output.clone(), None),
        Err(e) => (Vec::new(), Some(e.clone())),
    };
    console_entry(s, client, line, output, error);
    s.respond(client, Some(id), r.and_then(|o| to_value(&o)));
}

/// One entry on the `console` topic, numbered and kept for a later
/// subscriber's replay (the last [`CONSOLE_LOG`]).
fn console_entry(
    s: &Shared,
    client: ClientId,
    line: String,
    output: Vec<String>,
    error: Option<ApiError>,
) {
    let entry = {
        let mut pb = lock(&s.published);
        pb.console_seq += 1;
        let seq = pb.console_seq;
        let t_s = s.t_s();
        // The kept (replayed) copy is tightly bounded and counted at its
        // serialised width; the live copy below is bounded per entry so
        // one huge line cannot close every console subscriber.
        let kept = Arc::new(bounded_console(
            seq,
            t_s,
            client.0,
            &line,
            &output,
            error.clone(),
        ));
        pb.console_bytes += console_size(&kept);
        pb.console.push_back(kept);
        while pb.console.len() > CONSOLE_LOG || pb.console_bytes > CONSOLE_LOG_BYTES {
            if let Some(old) = pb.console.pop_front() {
                pb.console_bytes = pb.console_bytes.saturating_sub(console_size(&old));
            }
        }
        bounded_live(seq, t_s, client.0, &line, &output, error)
    };
    s.notify(Notification::Console(entry));
}

/// One kept console entry: the line truncated to [`CONSOLE_LINE_KEPT`]
/// bytes, the output to [`CONSOLE_OUTPUT_KEPT`] lines each truncated to
/// [`CONSOLE_TEXT_KEPT`], the `error` text to [`CONSOLE_TEXT_KEPT`], with
/// `truncated` marking any cut so a client can show it.
fn bounded_console(
    seq: u64,
    t_s: f64,
    client: u64,
    line: &str,
    output: &[String],
    error: Option<ApiError>,
) -> ConsoleEntry {
    let (line, mut cut) = bounded_str(line, CONSOLE_LINE_KEPT);
    cut |= output.len() > CONSOLE_OUTPUT_KEPT;
    let output: Vec<String> = output
        .iter()
        .take(CONSOLE_OUTPUT_KEPT)
        .map(|o| {
            let (s, c) = bounded_str(o, CONSOLE_TEXT_KEPT);
            cut |= c;
            s
        })
        .collect();
    let error = error.map(|e| {
        let (message, c) = bounded_str(&e.message, CONSOLE_TEXT_KEPT);
        cut |= c;
        ApiError { message, ..e }
    });
    ConsoleEntry {
        seq,
        t_s,
        client,
        line,
        output,
        error,
        truncated: cut,
    }
}

/// The retained bytes of a kept console entry as sent: the serialised
/// notification line, so escaped characters count at their wire width and
/// the replay's bytes are bounded whatever the characters.
fn console_size(e: &ConsoleEntry) -> usize {
    ServerMessage::Notification(Notification::Console(e.clone()))
        .to_line()
        .len()
}

/// The bytes of a kept event as sent (as [`console_size`]).
fn event_size(e: &Event) -> usize {
    ServerMessage::Notification(Notification::Event(e.clone()))
        .to_line()
        .len()
}

/// `s` cut to at most `max` bytes on a character boundary.
fn bounded_str(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_string(), false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

/// The end of a job's output that `last_job` keeps: at most
/// [`JOB_OUTPUT_KEPT`] entries and [`JOB_OUTPUT_BYTES`] bytes as sent. An
/// entry too long for that by itself is cut.
fn job_output_kept(output: &[String]) -> Vec<String> {
    let size = |s: &str| serde_json::to_string(s).map_or(usize::MAX, |t| t.len() + 1);
    let mut left = JOB_OUTPUT_BYTES;
    let mut kept = Vec::new();
    for o in output.iter().rev().take(JOB_OUTPUT_KEPT) {
        // A byte is at most 6 as sent (an escaped control character).
        let o = if size(o) > JOB_OUTPUT_BYTES {
            bounded_str(o, JOB_OUTPUT_BYTES / 8).0 + " (truncated)"
        } else {
            o.clone()
        };
        let n = size(&o);
        if n > left {
            break;
        }
        left -= n;
        kept.push(o);
    }
    kept.reverse();
    kept
}

/// One live `console` notification's entry: cut so it serialises within
/// [`CONSOLE_LIVE_BYTES`] bytes ([`ServerMessage::to_line`], escaped
/// characters counted). The largest field (the line, an output line, the
/// error text) is halved on a character boundary until it fits, and any
/// cut sets `truncated`; the loop is log-bounded. The caller's own
/// response stays whole.
fn bounded_live(
    seq: u64,
    t_s: f64,
    client: u64,
    line: &str,
    output: &[String],
    error: Option<ApiError>,
) -> ConsoleEntry {
    let mut e = ConsoleEntry {
        seq,
        t_s,
        client,
        line: line.to_string(),
        output: output.to_vec(),
        error,
        truncated: false,
    };
    while console_size(&e) > CONSOLE_LIVE_BYTES {
        e.truncated = true;
        // The longest content: the line (0), an output line (its index +
        // 1), or the error text (usize::MAX).
        let mut pick = (0usize, e.line.len());
        for (i, o) in e.output.iter().enumerate() {
            if o.len() > pick.1 {
                pick = (i + 1, o.len());
            }
        }
        if let Some(er) = &e.error
            && er.message.len() > pick.1
        {
            pick = (usize::MAX, er.message.len());
        }
        let keep = pick.1 / 2;
        match pick.0 {
            0 => {
                let s = bounded_str(&e.line, keep).0;
                e.line = s;
            }
            usize::MAX => {
                if let Some(er) = &mut e.error {
                    let s = bounded_str(&er.message, keep).0;
                    er.message = s;
                }
            }
            i => {
                if let Some(o) = e.output.get_mut(i - 1) {
                    if keep == 0 {
                        e.output.remove(i - 1);
                    } else {
                        let s = bounded_str(o, keep).0;
                        *o = s;
                    }
                }
            }
        }
    }
    e
}

/// A batch's answer: to the client, and one entry on the `console` topic
/// (`gcode.batch: N lines`, its output and the failure, if any).
fn batch_answer(s: &Shared, client: ClientId, id: u64, r: BatchResult) {
    console_entry(
        s,
        client,
        format!("gcode.batch: {} lines", r.lines),
        r.output.iter().map(|o| o.text.clone()).collect(),
        r.failed.as_ref().map(|f| {
            ApiError::new(
                f.error.code,
                format!("line {} `{}`: {}", f.line, f.text, f.error.message),
            )
        }),
    );
    s.respond(client, Some(id), to_value(&r));
}

/// The daemon's [`ObjectSource`] for macros
/// (`docs/dev/09-host.md`, "The object model"): every object field
/// `kiseki-gcode` does not read itself. Machine-sourced objects are built
/// by the publisher's builders from a live look at the machine (taken now,
/// on the thread that runs the macro, under the machine lock every macro
/// read takes); `daemon` and `job` are read live too ([`daemon_object`],
/// [`job_object`]), so a job's first macro and a console command read
/// their own values; the other daemon objects (`config`, `last_job`,
/// `files`, `calibration.eddy`, `sim`) are those of the last
/// published model (at most one publisher pass old). Holds the daemon
/// weakly: an interpreter outliving it reads nothing.
struct DaemonObjects(std::sync::Weak<Shared>);

impl ObjectSource for DaemonObjects {
    fn object(&self, m: &Machine, id: &str) -> Option<objects::Object> {
        let s = self.0.upgrade()?;
        let statics = lock(&s.statics).clone();
        if let Some(o) = model::live_object(&statics, m, id) {
            return o;
        }
        match id {
            "daemon" => Some(objects::Object::Daemon(daemon_object(&s, m))),
            "job" => Some(objects::Object::Job(job_object(&s))),
            _ => lock(&s.published).built.model.get(id).cloned(),
        }
    }
}

/// The `daemon` object read now, for a macro: `summary` from the live
/// machine state and the live job, the rest from `live` and the queue,
/// built by the publisher's own [`Shared::daemon_obj`]. Each lock is taken
/// alone and released before the next: the machine state, then `live`
/// (with the job's status inside it, as the publisher's `daemon_part`
/// does), then the queue. Never nested with another
/// daemon lock and never held while the machine lock is held, so there is
/// no order with the publisher (`build` -> `published` -> `live`), the
/// intake or the emergency stop.
fn daemon_object(s: &Shared, m: &Machine) -> objects::DaemonObj {
    let state = m.state();
    s.daemon_obj(Some(&state), |_| ()).0
}

/// The `job` object read now, for a macro: the same build as the
/// publisher's `daemon_part`, the running job's status and object summary
/// under the `live` lock alone.
fn job_object(s: &Shared) -> objects::JobObj {
    let l = lock(&s.live);
    let job = l
        .job
        .as_ref()
        .map(|h| convert::job_status_summary(&h.status(), &h.object_summary(), l.job_id.clone()));
    objects::JobObj::from_status(job.as_ref())
}

fn object_source(s: &Arc<Shared>) -> ObjectSourceRef {
    ObjectSourceRef(Arc::new(DaemonObjects(Arc::downgrade(s))))
}

struct CommandThread {
    s: Arc<Shared>,
    /// The console's interpreter (modal state shared by every client).
    it: Interpreter,
    /// The telemetry tap on the session's machine.
    tap: Option<Tap>,
    /// The tap's sockets between sessions (started on the next machine).
    bound: Option<BoundTap>,
    on_close: Option<Box<dyn FnOnce() + Send>>,
    /// The config every bring-up starts from (`None`: `config-error`).
    cfg: Option<PrinterConfig>,
    source: LinkSource,
    /// [`DaemonOptions::locks`].
    locks: Option<crate::DeviceLocks>,
    mopts: MachineOptions,
    retry: Option<Duration>,
    /// Loads the config again for `config.reload`.
    loader: Option<ConfigLoader>,
}

impl CommandThread {
    fn run(mut self) {
        self.it.unknown = self.s.unknown.clone();
        self.it.gcode_offset = self.s.gcode_offset.clone();
        self.it.factors = self.s.factors.clone();
        self.it.object_source = Some(object_source(&self.s));
        self.it.plugins = Some(ext::plugin_host(&self.s));
        if let Some(c) = &self.cfg {
            self.s
                .gcode_offset
                .set_max_change(c.gcode_offset.max_change);
        }
        // Z tilt and bed mesh progress as events while they run (the
        // lines are in the command's output as well).
        let weak = Arc::downgrade(&self.s);
        self.it.progress = Some(kiseki_gcode::ProgressSink(Arc::new(move |op, line| {
            if let Some(s) = weak.upgrade() {
                s.progress_event(op, line);
            }
        })));
        self.bring_up(false);
        self.s.refresh(true, None);
        loop {
            // No session (bring-up failed): try again every `retry`, and
            // at once on a `session.reconnect` (it is in the queue).
            let deadline = match (lock(&self.s.live).session, self.cfg.is_some(), self.retry) {
                (Session::None, true, Some(r)) => Some(self.s.clock.now() + r),
                _ => None,
            };
            let me = std::thread::current().id();
            let next = self.s.queue.wait_until(deadline, |q| {
                if q.stop || q.inject {
                    return Some(None);
                }
                if q.closing || q.hold_take {
                    return None;
                }
                let c = q.items.pop_front()?;
                q.running = Some(c.call.method());
                *lock(&self.s.running_req) = Some((me, c.client, c.id));
                q.aborted = false;
                Some(Some(c))
            });
            if self.s.injected("daemon-command") {
                #[allow(clippy::panic)]
                {
                    panic!("injected panic (daemon-command)");
                }
            }
            let cmd = match next {
                Some(Some(cmd)) => cmd,
                Some(None) => break,
                None if deadline.is_some() && !self.s.stopping.load(Ordering::SeqCst) => {
                    // The retry's deadline passed with nothing queued.
                    self.bring_up(true);
                    self.s.refresh(true, None);
                    continue;
                }
                None => continue,
            };
            self.execute(cmd);
            #[cfg(feature = "test-hooks")]
            self.s
                .queue
                .wait_until(None, |q| (!q.hold_done).then_some(()));
            *lock(&self.s.running_req) = None;
            self.s.queue.lock().running = None;
            // `Daemon::shutdown` waits for this.
            self.s.queue.notify_all();
            self.s.kick();
        }
        self.close();
    }

    /// One bring-up from the config through the link source: `connecting`,
    /// then `idle` (session up) or `no-device` (`last_error` says why).
    ///
    /// `retry`: the periodic retry in `no-device`. The summary stays
    /// `no-device` while it runs and a failure is logged only when its
    /// reason changed, so an absent device does not flood the event log.
    fn bring_up(&mut self, retry: bool) {
        let Some(cfg) = self.cfg.clone() else { return };
        let s = self.s.clone();
        if !retry {
            let mut l = lock(&s.live);
            l.session = Session::Connecting;
            l.fw_mismatch = None;
            drop(l);
            s.kick();
            s.test_point("bring-up");
        }
        // `mismatch`: the device a refusal for an image not built for the
        // config named; any other failure clears the last one, so the
        // record is always what the last bring-up saw.
        let fail = |e: String, mismatch: Option<crate::setup_firmware::Mismatch>| {
            let same = {
                let mut l = lock(&s.live);
                l.session = Session::None;
                l.fw_mismatch = mismatch;
                l.last_error.replace(e.clone()).as_deref() == Some(e.as_str())
            };
            if !(retry && same) {
                s.event(Level::Error, format!("bring-up failed: {e}"));
            }
        };
        // A flash an earlier daemon run started still holds the board.
        if let Some(why) = s.flash_hold() {
            return fail(why, None);
        }
        let progress = {
            let s = s.clone();
            kiseki_host::can_discovery::Progress::new(move |m| s.event(Level::Info, m))
        };
        let links = match (self.source)(&cfg, &progress) {
            Ok(l) => l,
            Err(e) => return fail(e, None),
        };
        self.on_close = links.on_close;
        let sim = links.sim;
        for n in &links.notes {
            s.event(Level::Info, n.clone());
        }
        // Faults the boards held from before this session: a `HostLost`
        // alone is what every daemon exit leaves behind (a warning); any
        // other (a halt, a heater or sensor fault, a stall), latched or
        // only reported, latches the daemon as an emergency stop would,
        // until a `machine.recover`. Latched
        // and kept in the latch file as each is cleared on its board,
        // before the rest of the bring-up, so that a crash during the
        // bring-up does not lose it.
        let mut held = Vec::new();
        let mut on_fault = |f: &kiseki_machine::ClearedFault| {
            if bring_up_fault_is_benign(&f.fault) {
                return;
            }
            held.push(f.to_string());
            let why = format!("fault held at bring-up: {}", held.join("; "));
            {
                let mut l = lock(&s.live);
                l.estop_seq += 1;
                s.estop_gen.store(l.estop_seq, Ordering::SeqCst);
                l.latched = true;
                l.recover_permit = false;
                l.latch_reason = Some(why.clone());
            }
            let _ = s.persist_latch(&why);
        };
        // A session's motors never have an epoch of an earlier one's.
        self.mopts.epochs_above += 1 << 32;
        let started = Machine::start_with(cfg, links.links, self.mopts, &mut on_fault);
        let m = match started {
            Ok(m) => Arc::new(m),
            Err(e) => {
                if let Some(f) = self.on_close.take() {
                    f();
                }
                let mismatch = match &e {
                    MachineError::BoardMismatch {
                        device,
                        expected,
                        got,
                        why,
                        ..
                    } => Some(crate::setup_firmware::Mismatch {
                        device: device.clone(),
                        expected: *expected,
                        got: *got,
                        why: why.clone(),
                    }),
                    _ => None,
                };
                return fail(e.to_string(), mismatch);
            }
        };
        for f in m.cleared_faults() {
            if bring_up_fault_is_benign(&f.fault) {
                s.event(Level::Warn, f.to_string());
            } else {
                s.event(
                    Level::Error,
                    format!("{f}: held by the board at bring-up; latched until machine.recover"),
                );
            }
        }
        for w in m.warnings().iter().chain(&m.thermal_notices()) {
            s.event(Level::Warn, w.clone());
        }
        // Real-time priority for the link threads (real devices, as the
        // CLI): a refusal is a warning, not a failure.
        for (n, r) in m.rt_status() {
            if let Err(e) = r {
                s.event(
                    Level::Warn,
                    format!("{n}: real-time priority refused ({e}); running at normal priority"),
                );
            }
        }
        if let Some(b) = self.bound.take() {
            match b.start(&m) {
                Ok(t) => self.tap = Some(t),
                Err(e) => s.event(Level::Warn, format!("telemetry tap not started: {e}")),
            }
        }
        // The latch reaches into the machine: while it is set no recover
        // (API, `M999` on the console or in a job file) clears a fault.
        let gate = Arc::downgrade(&s);
        m.set_recover_gate(Some(Arc::new(move || {
            gate.upgrade().is_none_or(|s| s.recover_allowed())
        })));
        // `M112` reached in a file, a macro, a batch or a session, or an
        // emergency stop button: latched as every emergency stop. A later
        // recover is behind it in the inbox.
        let stopped = Arc::downgrade(&s);
        m.set_stop_notice(Some(Arc::new(move |by| {
            if let Some(s) = stopped.upgrade() {
                s.inbox.lock().items.push_back(Incoming::MachineEstop(by));
                if s.clock.can_block() {
                    s.inbox.notify_all();
                }
            }
        })));
        // Taken: what it says is old from here on.
        m.motor_offsets_were(std::mem::take(&mut *lock(&s.stages_gone)));
        // An `estop` during bring-up (or latched before it: a reconnect
        // keeps the latch) is acted on under the lock that makes the
        // machine visible, so a stop either finds the machine (and halts
        // it itself) or is acted on here.
        let estop = {
            clear_results(&s);
            let mut l = lock(&s.live);
            l.machine = Some(m.clone());
            l.sim = sim;
            l.session = Session::Up;
            l.last_error = None;
            l.fw_mismatch = None;
            l.latched.then(|| {
                l.latch_reason
                    .clone()
                    .unwrap_or_else(|| ESTOP_REASON.into())
            })
        };
        if let Some(why) = estop {
            m.halt(&why);
        }
        s.event(Level::Info, format!("machine {}", m.state()));
    }

    /// End the session for a `session.reconnect`: as at shutdown (every
    /// device halted, heaters off, motors released), the daemon itself
    /// stays. The telemetry tap keeps its sockets for the next machine.
    fn end_session(&mut self) {
        let _ = self.end_session_checked();
    }

    /// [`Self::end_session`], with how every device took it
    /// ([`kiseki_machine::Machine::shutdown_report`]): `Some(empty)` with
    /// no machine, `None` for a machine that was already shut down (its end
    /// was not seen here).
    fn end_session_checked(&mut self) -> Option<Vec<kiseki_machine::DeviceEnd>> {
        let s = self.s.clone();
        let mut report = Some(Vec::new());
        let m = {
            let mut l = lock(&s.live);
            l.job = None;
            l.starting = false;
            if l.session == Session::Up {
                l.session = Session::Closing;
            }
            l.sim = None;
            l.machine.take()
        };
        // Kept calibration results belong to the machine (and config) they
        // were measured on: gone with it.
        clear_results(&s);
        if let Some(t) = self.tap.take() {
            self.bound = t.detach();
        }
        if let Some(m) = m {
            report = m.shutdown_report();
            // Its release of the motors: sent with the next refresh.
            s.take_motor_events(&m, true);
            for d in report.iter().flatten().filter(|d| !d.confirmed()) {
                let mut what = d.unconfirmed.clone();
                if let Some(why) = &d.link_failed {
                    what.insert(0, format!("link failed ({why})"));
                }
                s.event(
                    Level::Warn,
                    format!("session end: device `{}`: {}", d.device, what.join("; ")),
                );
            }
            m.set_recover_gate(None);
            m.set_stop_notice(None);
            // The log's last word on a stage is that it is off.
            *lock(&s.stages_gone) = m.motor_offsets_gone("the session ended");
            ext::stage::publish_events(&s, &m);
            drop(m);
        }
        if let Some(f) = self.on_close.take() {
            f();
        }
        lock(&s.live).session = Session::None;
        s.event(Level::Info, "session ended (motors released, heaters off)");
        report
    }

    fn close(&mut self) {
        let s = &self.s;
        // Test hook: the close waits (shows what halts before it).
        s.queue.wait_until(None, |q| (!q.hold_close).then_some(()));
        let m = {
            let mut l = lock(&s.live);
            l.job = None;
            l.starting = false;
            if l.session == Session::Up {
                l.session = Session::Closing;
            }
            l.sim = None;
            l.machine.take()
        };
        // Queued and never started.
        let left: Vec<Queued> = s.queue.lock().items.drain(..).collect();
        flash::dropped(s, &left, "the daemon is shutting down");
        for q in left {
            let e = ApiError::new(ErrorCode::Cancelled, "the daemon is shutting down");
            s.respond(q.client, Some(q.id), Err(e));
        }
        if let Some(t) = self.tap.take() {
            t.stop();
        }
        if let Some(m) = m {
            if m.state() != State::Shutdown {
                let _ = m.shutdown();
            }
            m.set_recover_gate(None);
            m.set_stop_notice(None);
            drop(m);
        }
        if let Some(f) = self.on_close.take() {
            f();
        }
        lock(&s.live).session = Session::None;
    }

    fn execute(&mut self, cmd: Queued) {
        let s = self.s.clone();
        let Queued {
            client,
            id,
            call,
            estop_seq,
        } = cmd;
        let call = match call {
            Call::Setup(kiseki_api::setup::SetupCall::FlashStart(p)) => {
                return self.flash_start(client, id, p, estop_seq);
            }
            call => call,
        };
        let method = call.method();
        // Taken from the queue as a stop or the shutdown arrived. (A stop
        // landing between this check and the operation's start is not
        // lost: the operation is refused by the machine's halt-pending
        // marker, or ends on the abort flag.)
        let cancelled = if s.estopped_since(estop_seq) {
            Some("cancelled by an emergency stop")
        } else if s.stopping.load(Ordering::SeqCst) {
            Some("the daemon is shutting down")
        } else {
            None
        };
        if let Some(why) = cancelled {
            self.clear_starting(&call);
            let e = ApiError::new(ErrorCode::Cancelled, format!("{method}: {why}"));
            return s.respond(client, Some(id), Err(e));
        }
        if matches!(
            call,
            Call::MachineRecover | Call::SessionReconnect | Call::ConfigReload
        ) {
            // Before the machine lock: an output action taken before this
            // (perhaps before a fault) is dropped, not set on the
            // recovered or new machine.
            s.recover_gen.fetch_add(1, Ordering::SeqCst);
        }
        if matches!(call, Call::SessionReconnect | Call::ConfigReload) {
            // Decision 6 (2026-12-02): not refused during a calibration
            // session; the session ends first, as by `eddy.abort`.
            self.end_calibration(&format!("{method} by client {}", client.0));
        }
        if matches!(call, Call::SessionReconnect) {
            let r = self.reconnect();
            s.refresh(true, Some(client));
            return s.respond(client, Some(id), r);
        }
        if matches!(call, Call::ConfigReload) {
            let r = self.reload();
            s.refresh(true, Some(client));
            return s.respond(client, Some(id), r);
        }
        let Some(m) = s.machine() else {
            self.clear_starting(&call);
            let e = ApiError::state(s.quick_summary(), format!("{method}: no machine"));
            return s.respond(client, Some(id), Err(e));
        };
        // The precise state check, with a look at the machine.
        let refused = match (m.state(), &call) {
            (State::Shutdown, _) => Some(Summary::Shutdown),
            (State::Faulted(_), c) if !matches!(c, Call::MachineRecover) => Some(Summary::Faulted),
            _ => None,
        };
        if let Some(summary) = refused {
            self.clear_starting(&call);
            let e = ApiError::state(summary, format!("{method}: not while {summary}"));
            return s.respond(client, Some(id), Err(e));
        }
        // A `machine.abort` that came between this command's take and here
        // (its operation had not started, so the machine's abort flag would
        // be cleared by the operation's start): the command does not start.
        // Otherwise the flag is held for this command (K-142): looked at and
        // taken under the queue lock `machine.abort` sets its mark under, so
        // an abort after this look raises the flag after the hold's clear,
        // and no operation start can drop it. Released when the command
        // ends (the end of this function).
        let _abort_hold = {
            let q = s.queue.lock();
            if q.aborted {
                drop(q);
                self.clear_starting(&call);
                let e = ApiError::new(
                    ErrorCode::Cancelled,
                    format!("{method}: aborted (machine.abort) before it started"),
                );
                return s.respond(client, Some(id), Err(e));
            }
            is_abortable(method).then(|| m.hold_abort())
        };
        // The machine is busy while the command runs (its idle timeout).
        // Reads are not activity; console lines are held per command by
        // the interpreter, so a polled `M105` keeps nothing awake.
        let _busy = (!matches!(
            call,
            Call::EddyStatus
                | Call::MachineEndstops
                | Call::ResonanceCheck(_)
                // Its operations hold their own: a client that leaves a
                // session open keeps nothing hot.
                | Call::SessionOpen
                | Call::GcodeRun(_)
                | Call::GcodeBatch(_)
        ))
        .then(|| m.hold_busy());
        #[cfg(feature = "test-hooks")]
        if s.abort_before_op.swap(false, Ordering::SeqCst) {
            s.queue.lock().aborted = true;
            m.abort();
        }
        s.kick();
        let after = match &call {
            Call::GcodeRun(p) => Some(format!("gcode.run `{}`", p.line)),
            Call::GcodeBatch(p) => Some(format!("gcode.batch of {} lines", p.lines.len())),
            Call::MachineDisable => Some("machine.disable: the motors were released".into()),
            Call::EddyStatus
            | Call::EddyStart
            | Call::EddyAccept(_)
            | Call::EddyAbort
            | Call::EddySensitivity
            | Call::EddySensitivityApply
            | Call::EddyOffsetApply => None,
            _ => Some(method.to_string()),
        };
        match call {
            call @ (Call::EddyStatus
            | Call::EddyStart
            | Call::EddyAccept(_)
            | Call::EddyAbort
            | Call::EddySensitivity
            | Call::EddySensitivityApply
            | Call::EddyOffsetApply) => {
                let r = self.eddy(&m, client, call);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::GcodeRun(p) => {
                let r = self.console_line(&m, &p.line);
                self.end_console_abort(&m);
                s.refresh(true, Some(client));
                console_answer(&s, client, id, p.line, r);
            }
            Call::GcodeBatch(p) => {
                let r = self.console_batch(&m, &p, estop_seq);
                self.end_console_abort(&m);
                s.refresh(true, Some(client));
                batch_answer(&s, client, id, r);
            }
            Call::SessionOpen => self.session(&m, client, id),
            Call::MachineHome(p) => {
                let axes: Result<Vec<_>, _> = p
                    .axes
                    .iter()
                    .map(|a| {
                        kiseki_config::Axis::parse(a).ok_or_else(|| {
                            ApiError::new(
                                ErrorCode::BadRequest,
                                format!("machine.home: unknown axis `{a}` (x, y, z)"),
                            )
                        })
                    })
                    .collect();
                let r = axes.and_then(|axes| self.typed(&m, Command::Home(axes)));
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::MachineForceMove(p) => {
                let axes = p.x.is_some() || p.y.is_some() || p.z.is_some();
                let one = p.stepper.is_some() || p.distance.is_some();
                let r = if axes && one {
                    Err(ApiError::new(
                        ErrorCode::BadRequest,
                        "machine.force_move: move axes (x, y, z) or one stepper (stepper, distance), not both",
                    ))
                } else if !axes && !one {
                    Err(ApiError::new(
                        ErrorCode::BadRequest,
                        "machine.force_move: no distance given (x, y, z in mm, or stepper and distance)",
                    ))
                } else if p.speed.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
                    Err(ApiError::new(
                        ErrorCode::BadRequest,
                        "machine.force_move: speed must be finite and above 0 (mm/s)",
                    ))
                } else if one {
                    match (p.stepper, p.distance) {
                        (Some(stepper), Some(distance)) => self.typed(
                            &m,
                            Command::ForceMoveStepper {
                                stepper,
                                distance,
                                speed: p.speed,
                            },
                        ),
                        _ => Err(ApiError::new(
                            ErrorCode::BadRequest,
                            "machine.force_move: stepper and distance go together",
                        )),
                    }
                } else {
                    self.typed(&m, Command::ForceMove([p.x, p.y, p.z], p.speed))
                };
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::MachineJog(p) => {
                let r = self.jog(&m, &p);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::HeaterOffAll => {
                let r = self.off_all(&m, client);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::MachineEnable | Call::MachineDisable => {
                let c = match call {
                    Call::MachineEnable => Command::Enable,
                    _ => Command::Disable,
                };
                let r = self.typed(&m, c);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::MachineRecover => {
                // The one recover that may clear the latch: requested after
                // the latest stop. A stop from here on shuts the gate again
                // (`recover_permit`); one that arrives after the machine's
                // gate was passed halts the machine once the recover has
                // released the machine lock.
                {
                    let mut l = lock(&s.live);
                    l.recover_permit = l.estop_seq == estop_seq;
                }
                let mut r = self.typed(&m, Command::Recover);
                let mut remove_failed = None;
                let mut clear = false;
                {
                    let mut l = lock(&s.live);
                    l.recover_permit = false;
                    if l.estop_seq != estop_seq {
                        if r.is_ok() {
                            r = Err(ApiError::new(
                                ErrorCode::Fault,
                                "machine.recover: overtaken by an emergency stop; the machine is halted",
                            ));
                        }
                    } else if r.is_ok() && l.latched {
                        l.latched = false;
                        l.latch_reason = None;
                        clear = true;
                    }
                }
                if clear {
                    // The file is removed without `live` held (a hung
                    // mount never blocks an estop or the shutdown), and
                    // the race with an estop is decided by `estop_seq`
                    // after the removal: an estop raises it under `live`
                    // BEFORE it writes the file. If the look below still
                    // sees `estop_seq` unchanged, any later estop raised
                    // it after this removal returned, so its write comes
                    // after the removal and the file stays. If it sees a
                    // newer one, the estop's write may have come before
                    // the removal; the file is written again here. Either
                    // order ends latched, in memory (the estop set it) and
                    // on disk.
                    let res = s.remove_latch_file();
                    let rewrite = {
                        let mut l = lock(&s.live);
                        if l.estop_seq != estop_seq {
                            Some(
                                l.latch_reason
                                    .clone()
                                    .unwrap_or_else(|| ESTOP_DURING_RECOVER.to_string()),
                            )
                        } else {
                            match &res {
                                Ok(()) => l.latch_file_error = None,
                                Err(e) => l.latch_file_error = Some(e.clone()),
                            }
                            None
                        }
                    };
                    match rewrite {
                        Some(why) => {
                            let _ = s.persist_latch(&why);
                            r = Err(ApiError::new(
                                ErrorCode::Fault,
                                "machine.recover: overtaken by an emergency stop; the machine is halted",
                            ));
                        }
                        None => remove_failed = res.err(),
                    }
                }
                // The machine is recovered and the latch cleared in this
                // process; the answer's output says that the file stays
                // (a recover is not refused for it: the machine would stay
                // halted for a storage error, and every later recover would
                // meet the same one).
                if let Some(e) = remove_failed {
                    s.event(Level::Error, e.clone());
                    if let Ok(v) = &mut r
                        && let Some(o) = v.get_mut("output").and_then(Value::as_array_mut)
                    {
                        o.push(Value::String(e));
                    }
                }
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::JobStart(p) => self.job(&m, client, id, &p.file, p.run.as_deref(), estop_seq),
            Call::MachineEndstops => {
                let r = m
                    .endstops()
                    .map_err(|e| machine_error(&m, &e))
                    .and_then(|v| to_value(&convert::endstops(&v)));
                s.respond(client, Some(id), r);
            }
            Call::ProbeAt(p) => {
                let r = if !(p.x.is_finite() && p.y.is_finite()) {
                    Err(ApiError::new(
                        ErrorCode::BadRequest,
                        "probe.at: x and y must be finite numbers (mm)",
                    ))
                } else {
                    probe_method(p.method.as_deref())
                        .and_then(|method| {
                            m.probe(&kiseki_machine::ProbeRequest {
                                x: Some(p.x),
                                y: Some(p.y),
                                method,
                            })
                            .map_err(|e| machine_error(&m, &e))
                        })
                        .and_then(|r| {
                            to_value(&convert::probe_at(p.x, p.y, &r, m.state().to_string()))
                        })
                };
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::HeaterCalibrate(p) => {
                let r = self.calibrate(&m, &p, estop_seq);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::HeaterApply(p) => {
                let r = self.heater_apply(&m, &p);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::ResonanceCheck(p) => {
                let r = resonance_request(&p).and_then(|q| {
                    m.resonance_check(&q)
                        .map_err(|e| machine_error(&m, &e))
                        .and_then(|c| to_value(&convert::resonance_check(&c)))
                });
                s.respond(client, Some(id), r);
            }
            Call::ResonanceMeasure(p) => {
                let r = self.resonance(&m, &p, estop_seq);
                // An abort meant for the measurement ends with it: the
                // machine's flag would otherwise stay raised until an
                // operation that starts afresh drops it, and a console
                // `TEMPERATURE_WAIT` before one would be refused as
                // aborted and turn every heater off.
                self.end_console_abort(&m);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::ResonanceApply(p) => {
                let r = self.resonance_apply(&m, &p);
                s.refresh(true, Some(client));
                s.respond(client, Some(id), r);
            }
            Call::AccelRecord(p) => {
                let r = self.accel_record(&m, &p, estop_seq);
                self.end_console_abort(&m);
                s.respond(client, Some(id), r);
            }
            // Reads and immediate commands never reach the queue.
            _ => s.respond(
                client,
                Some(id),
                Err(ApiError::new(
                    ErrorCode::BadRequest,
                    format!("{method} is not a queued method"),
                )),
            ),
        }
        if let Some(why) = after {
            self.eddy_follow(&m, &why);
        }
    }

    /// After a command other than `eddy.*`: if it ended the machine's
    /// calibration session (`machine.disable`, `M84`, a fault), the
    /// daemon's ends too, with the reason shown in the state.
    fn eddy_follow(&self, m: &Machine, why: &str) {
        if lock(&self.s.eddy).session.is_none() {
            return;
        }
        if m.eddy_probe_session().is_some_and(|i| i.session.is_some()) {
            return;
        }
        let why = match m.state() {
            State::Faulted(r) => format!("{why}: the machine faulted: {r}"),
            _ => why.to_string(),
        };
        if lock(&self.s.eddy).close(why.clone()) {
            self.s.event(
                Level::Warn,
                format!("eddy calibration session closed: {why}"),
            );
        }
    }

    /// End a calibration session (machine and daemon) before an operation
    /// that ends it (`config.reload`, `session.reconnect`; decision 6).
    fn end_calibration(&self, why: &str) {
        let s = &self.s;
        let machine_open = s
            .machine()
            .filter(|m| m.eddy_probe_session().is_some_and(|i| i.session.is_some()));
        if let Some(m) = &machine_open {
            m.eddy_probe_calibrate_abort();
        }
        let daemon_open = lock(&s.eddy).close(why);
        if daemon_open || machine_open.is_some() {
            s.event(
                Level::Warn,
                format!("eddy calibration session closed: {why} (Z is not homed)"),
            );
            s.kick();
        }
    }

    /// The answer after a setting of the tap was saved.
    fn saved_tap(
        &mut self,
        m: &Machine,
        value: f64,
        file: &std::path::Path,
        what: String,
        more: Vec<String>,
    ) -> Result<Value, ApiError> {
        self.take_saved(m);
        let line = format!("tap: {what} in force now and saved to {}", file.display());
        self.s.event(Level::Info, line.clone());
        let mut output = vec![line];
        output.extend(more);
        to_value(&kiseki_api::EddySavedResult {
            value,
            file: file.display().to_string(),
            output,
        })
    }

    /// The `eddy.*` methods.
    fn eddy(&mut self, m: &Arc<Machine>, client: ClientId, call: Call) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let method = call.method();
        let merr = |e: &MachineError| machine_error(m, e);
        // `eddy.accept` names the open session (an older page's view of a
        // closed or replaced session is refused; nothing moves).
        if let Call::EddyAccept(p) = &call {
            let e = lock(&s.eddy);
            match &e.session {
                Some(o) if o.id == p.session && !o.sweeping => {}
                Some(o) => {
                    return Err(ApiError::state(
                        s.quick_summary(),
                        format!(
                            "{method}: session {} is not the open session {}; nothing moved",
                            p.session, o.id
                        ),
                    ));
                }
                None => {
                    return Err(ApiError::state(
                        s.quick_summary(),
                        format!(
                            "{method}: no calibration session is open (session {} has ended); nothing moved",
                            p.session
                        ),
                    ));
                }
            }
        }
        let now_t = s.t_s();
        match call {
            Call::EddyStatus => {
                let st = m.eddy_probe_status().map_err(|e| merr(&e))?;
                let mut output = vec![match &st.ready {
                    Ok(id) => format!(
                        "eddy-probe {}: chip ids 0x{:04x} 0x{:04x}",
                        st.name, id.manufacturer, id.device
                    ),
                    Err(e) => format!("eddy-probe {}: not working: {e}", st.name),
                }];
                match &st.calibration {
                    Ok(c) => output.push(format!(
                        "  calibrated {:.3}..{:.3} mm, {:.0}..{:.0} Hz, {} points, fit RMS {:.4} mm",
                        c.h_lo,
                        c.h_hi,
                        c.f_lo,
                        c.f_hi,
                        c.points.len(),
                        c.rms
                    )),
                    Err(e) => output.push(format!("  {e}")),
                }
                if let Some(c) = &st.correction {
                    output.push(format!(
                        "  corrected by the homing tap: {c} (measured heights only)"
                    ));
                }
                let info = m.eddy_probe_session().ok_or_else(|| {
                    ApiError::new(ErrorCode::Refused, "the config has no `eddy probe`")
                })?;
                output.extend(eddy::tap_lines(&lock(&s.eddy).state(&info)));
                let mut reading_error = None;
                match &st.reading {
                    Some(Ok(r)) => {
                        if r.far > 0 {
                            output.push(format!("  reading: far (amplitude-high): {r}"));
                            output.push(eddy::FAR_ADVICE.into());
                        } else {
                            output.push(format!(
                                "  reading: {}",
                                eddy::reading_text(r, st.corrected)
                            ));
                        }
                        lock(&s.eddy).last_reading = Some((eddy::reading(r, st.corrected), now_t));
                    }
                    Some(Err(e)) => {
                        output.push(format!("  reading: {e}"));
                        reading_error = Some(e.clone());
                    }
                    None => reading_error = Some("the eddy probe is not working".into()),
                }
                let (polls, polls_error) = match &st.eddy_polls {
                    Some(Ok(p)) => {
                        output.push(eddy::polls_line(p));
                        (Some(eddy::polls(p)), None)
                    }
                    Some(Err(e)) => {
                        output.push(format!("  eddy probe poll timing: {e}"));
                        (None, Some(e.clone()))
                    }
                    None => (None, None),
                };
                let eddy = lock(&s.eddy).state(&info);
                to_value(&kiseki_api::EddyStatusResult {
                    eddy,
                    reading_error,
                    output,
                    polls,
                    polls_error,
                })
            }
            Call::EddyStart => {
                if let Some(o) = &lock(&s.eddy).session {
                    return Err(ApiError::new(
                        ErrorCode::Refused,
                        format!(
                            "eddy.start: calibration session {} is open: eddy.accept or eddy.abort first",
                            o.id
                        ),
                    ));
                }
                match m.eddy_probe_calibrate_start() {
                    Ok(r) => {
                        let id = (s.clock.random_u64() & eddy::SESSION_ID_MASK).max(1);
                        let reading = eddy::reading(&r, None);
                        {
                            let mut e = lock(&s.eddy);
                            e.session = Some(EddyOpen {
                                id,
                                started_by: client.0,
                                sweeping: false,
                                opened: s.clock.now(),
                            });
                            e.closed = None;
                            e.last_result = None;
                            e.sweep = None;
                            e.last_reading = Some((reading.clone(), now_t));
                        }
                        s.event(
                            Level::Info,
                            format!(
                                "eddy calibration session {id} started by client {} (Z is not homed)",
                                client.0
                            ),
                        );
                        to_value(&kiseki_api::EddyStartResult {
                            session: id,
                            output: vec![
                                "at the calibration X/Y; Z is not homed now".into(),
                                format!("reading: {r}"),
                            ],
                            reading,
                        })
                    }
                    Err(err) => {
                        // A start that failed after the machine opened its
                        // session (the reading): closed again, so the
                        // daemon and the machine agree.
                        if m.eddy_probe_session().is_some_and(|i| i.session.is_some()) {
                            m.eddy_probe_calibrate_abort();
                        }
                        lock(&s.eddy).closed = Some(format!("eddy.start failed: {err}"));
                        Err(merr(&err))
                    }
                }
            }
            Call::EddyAccept(_) => {
                {
                    let mut e = lock(&s.eddy);
                    if let Some(o) = e.session.as_mut() {
                        o.sweeping = true;
                    }
                    e.sweep = None;
                }
                s.kick();
                let s2 = s.clone();
                let r = m.eddy_probe_calibrate_accept_with(&mut |ev| {
                    {
                        let mut e = lock(&s2.eddy);
                        if e.session.is_some() {
                            e.sweep = Some(kiseki_api::EddySweep {
                                index: ev.index as u32,
                                total: ev.total as u32,
                                z: ev.z,
                            });
                        }
                    }
                    s2.kick();
                });
                match r {
                    Ok(rep) => {
                        let cal = eddy::calibration(&rep.map);
                        let message = format!(
                            "{} points {:.3}..{:.3} mm, {:.0}..{:.0} Hz, fit RMS {:.4} mm (largest {:.4} mm); written to {}",
                            rep.map.points.len(),
                            rep.map.h_lo,
                            rep.map.h_hi,
                            rep.map.f_lo,
                            rep.map.f_hi,
                            rep.map.rms,
                            rep.map.max_residual,
                            rep.file.display()
                        );
                        {
                            let mut e = lock(&s.eddy);
                            e.session = None;
                            e.sweep = None;
                            e.closed = None;
                            e.last_result = Some(kiseki_api::EddyLastResult {
                                ok: true,
                                message: message.clone(),
                                calibration: Some(cal.clone()),
                            });
                        }
                        s.event(Level::Info, format!("eddy calibration: {message}"));
                        let mut output = vec![message];
                        output.extend(rep.warnings.iter().map(|w| format!("warning: {w}")));
                        if let Some(w) = self.take_calibration(&rep.map) {
                            s.event(Level::Warn, w.clone());
                            output.push(w);
                        }
                        output.push(
                            "Z is not homed: home it with the eddy probe now (machine.home z)"
                                .into(),
                        );
                        to_value(&kiseki_api::EddyAcceptResult {
                            calibration: cal,
                            warnings: rep.warnings,
                            file: rep.file.display().to_string(),
                            output,
                        })
                    }
                    Err(err) => {
                        let why = format!("eddy.accept failed: {err}");
                        {
                            let mut e = lock(&s.eddy);
                            e.close(why.clone());
                            e.last_result = Some(kiseki_api::EddyLastResult {
                                ok: false,
                                message: err.to_string(),
                                calibration: None,
                            });
                        }
                        s.event(
                            Level::Warn,
                            format!("{why}; nothing written, Z is not homed"),
                        );
                        Err(merr(&err))
                    }
                }
            }
            Call::EddySensitivity => {
                let r = m
                    .measure_tap_sensitivity(&mut |e| {
                        if s.queue.lock().aborted {
                            m.abort();
                        }
                        s.progress_event(
                            "eddy-sensitivity",
                            &format!("descent {} of at most {}", e.index, e.total),
                        );
                    })
                    .map_err(|e| merr(&e))?;
                let f = eddy::sensitivity(&r);
                let output = vec![
                    format!(
                        "sensitivity {} to {} Hz fires at the bed in each of {} touches and never in {} descents above it",
                        f.lowest_hz, f.highest_hz, f.touches, f.above_bed
                    ),
                    format!(
                        "recommended: {} Hz, which fires {:.3} mm past the contact (at most {:.3} mm; the stop comes on top); in force: {} Hz",
                        f.recommended_hz, f.press_mm, f.press_max_mm, r.in_force
                    ),
                ];
                lock(&s.eddy).measured = Some(f.clone());
                s.event(
                    Level::Info,
                    format!("eddy.sensitivity: {}", output.join("; ")),
                );
                to_value(&kiseki_api::EddySensitivityResult {
                    measured: f,
                    output,
                })
            }
            Call::EddySensitivityApply => {
                let hz = lock(&s.eddy)
                    .measured
                    .as_ref()
                    .map(|f| f.recommended_hz)
                    .ok_or_else(|| {
                        ApiError::new(
                            ErrorCode::Refused,
                            format!("{method}: no measured sensitivity (eddy.sensitivity first)"),
                        )
                    })?;
                let file = m.save_tap_sensitivity(hz).map_err(|e| merr(&e))?;
                self.saved_tap(m, hz, &file, format!("sensitivity {hz} Hz"), Vec::new())
            }
            Call::EddyOffsetApply => {
                let r = self.it.save_tap_offset(m).map_err(|e| merr(&e))?;
                let what = format!("adjust {:.4} mm (before: {:.4} mm)", r.adjust.1, r.adjust.0);
                let more = if r.shifted {
                    "the live Z offset is 0 and Z counts from the new zero already: the nozzle's height for a G-code Z is unchanged"
                } else {
                    "the live Z offset is 0; home Z by tap before printing (HOME_AXIS Z METHOD=tap)"
                };
                self.saved_tap(m, r.adjust.1, &r.file, what, vec![more.into()])
            }
            Call::EddyAbort => {
                m.eddy_probe_calibrate_abort();
                let was_open = lock(&s.eddy).close(format!("eddy.abort by client {}", client.0));
                if was_open {
                    s.event(
                        Level::Info,
                        format!(
                            "eddy calibration session aborted by client {} (Z is not homed)",
                            client.0
                        ),
                    );
                }
                to_value(&kiseki_api::EddyAbortResult { was_open })
            }
            _ => Err(ApiError::new(
                ErrorCode::BadRequest,
                format!("{method} is not an eddy method"),
            )),
        }
    }

    /// After a successful accept: the held config takes the calibration as
    /// the config loader would read it now, so the next `config.reload`
    /// compares equal (finding F1). Through the loader when there is one
    /// (under `--sim` that is the simulator's model calibration, which the
    /// loader always puts in); otherwise the new map. A warning when the
    /// loader fails.
    fn take_calibration(&mut self, map: &kiseki_config::eddy_probe::FreqMap) -> Option<String> {
        let cfg = self.cfg.as_mut()?;
        let held = cfg.eddy_probe.as_mut()?;
        match self.loader.as_mut().map(|l| l()) {
            Some(Ok(new)) => {
                let Some(n) = new.eddy_probe else {
                    return Some(
                        "the config file no longer has an eddy probe: the next config.reload ends the session".into(),
                    );
                };
                held.calibration = n.calibration;
                held.calibration_problem = n.calibration_problem;
                None
            }
            Some(Err(e)) => Some(format!(
                "the config file does not load now ({}): the next config.reload will not see the new calibration as unchanged",
                e.join("; ")
            )),
            None => {
                held.calibration = Some(map.clone());
                held.calibration_problem = None;
                None
            }
        }
    }

    /// `session.reconnect`: end the session (if any), bring up again.
    fn reconnect(&mut self) -> Result<Value, ApiError> {
        if self.cfg.is_none() {
            return Err(ApiError::state(
                Summary::ConfigError,
                "session.reconnect: the config did not load",
            ));
        }
        let mut output = Vec::new();
        if lock(&self.s.live).machine.is_some() {
            self.end_session();
            output.push("session ended: every device halted, heaters off, motors released".into());
        }
        // The console's modal state belonged to the old machine.
        self.it = Interpreter {
            unknown: self.s.unknown.clone(),
            gcode_offset: self.s.gcode_offset.clone(),
            factors: self.s.factors.clone(),
            object_source: Some(object_source(&self.s)),
            plugins: Some(ext::plugin_host(&self.s)),
            ..Interpreter::default()
        };
        // A shutdown that arrived while the session ended: no new bring-up
        // (which would only be shut down again; its device timeouts would
        // lengthen the shutdown).
        if self.s.stopping.load(Ordering::SeqCst) {
            return Err(ApiError::new(
                ErrorCode::Cancelled,
                "session.reconnect: the daemon is shutting down",
            ));
        }
        self.bring_up(false);
        self.s.test_point("session.reconnect");
        match self.brought_up() {
            (Some(state), _) => {
                output.push(format!("bring-up: machine {state}"));
                to_value(&OutputResult {
                    output,
                    machine: state.to_string(),
                })
            }
            (None, e) => Err(ApiError::new(
                ErrorCode::Io,
                format!(
                    "session.reconnect: bring-up failed: {}; retried every {} s",
                    e.as_deref().unwrap_or("unknown"),
                    self.retry.map_or(0, |r| r.as_secs())
                ),
            )),
        }
    }

    /// `config.reload`: load the file again. Invalid: the diagnostics,
    /// nothing else changes (with a config error: the state's diagnostics
    /// are replaced). Unchanged: nothing happens. Changed: the session (if
    /// any) ends as for a reconnect (heaters off, every device halted,
    /// motors released), the new config is taken and a bring-up runs. The
    /// emergency-stop latch is untouched: a latched daemon halts the new
    /// machine as it comes up. Every outcome is also an event (a reload
    /// from SIGHUP has nobody to answer).
    fn reload(&mut self) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let Some(loader) = self.loader.as_mut() else {
            return Err(ApiError::new(
                ErrorCode::Refused,
                "config.reload: this daemon has no config file to load again",
            ));
        };
        let machine_text = |s: &Shared| s.machine().map(|m| m.state().to_string());
        let new = match loader() {
            Err(errors) => {
                s.event(
                    Level::Error,
                    format!(
                        "config reload: the file does not load; {} ({})",
                        if self.cfg.is_some() {
                            "the running config stays"
                        } else {
                            "still no config"
                        },
                        errors.join("; ")
                    ),
                );
                let diagnostics = s.setup.as_ref().map(|x| x.status());
                if self.cfg.is_none() {
                    let mut c = lock(&s.config);
                    c.errors = errors.clone();
                    if let Some(st) = &diagnostics {
                        c.kind = st.kind;
                        c.diagnostics = st.diagnostics.clone();
                    }
                }
                return to_value(&ReloadResult {
                    outcome: ReloadOutcome::Invalid,
                    errors,
                    output: vec!["the config file does not load; nothing changed".into()],
                    machine: machine_text(&s),
                    diagnostics: diagnostics.map(|d| d.diagnostics).unwrap_or_default(),
                });
            }
            Ok(c) => c,
        };
        let warnings: Vec<String> = new
            .warnings
            .iter()
            .map(|w| w.to_string().replace(": error: ", ": warning: "))
            .collect();
        let notes: Vec<String> = new
            .overridden
            .iter()
            .map(|n| format!("note: {n}"))
            .collect();
        for n in &notes {
            s.event(Level::Info, format!("config reload: {n}"));
        }
        if self.cfg.as_ref().is_some_and(|old| same_config(old, &new)) {
            s.event(Level::Info, "config reload: unchanged");
            // A host that was given up is tried again.
            ext::supervise_all(&s, &new.plugins);
            // The same printer; its positions may have moved, in the
            // warnings the state shows too.
            self.cfg = Some(new);
            config_loaded(&s, warnings);
            let mut output = notes;
            output.push("the config is unchanged; nothing done".into());
            return to_value(&ReloadResult {
                outcome: ReloadOutcome::Unchanged,
                errors: Vec::new(),
                output,
                machine: machine_text(&s),
                diagnostics: Vec::new(),
            });
        }
        let mut output = notes;
        if lock(&s.live).machine.is_some() {
            self.end_session();
            output.push("session ended: every device halted, heaters off, motors released".into());
        }
        // The new config from here on, also when the bring-up below fails
        // (the retry in `no-device` then uses it).
        s.gcode_offset.set_max_change(new.gcode_offset.max_change);
        *lock(&s.macros) = convert::macros(&new);
        *lock(&s.renamed) = convert::renamed(&new);
        *lock(&s.bed) = convert::bed(&new);
        *lock(&s.statics) = Arc::new(model::Statics::of(Some(&new)));
        self.reload_plugins(&new);
        self.cfg = Some(new);
        let diagnostics = config_loaded(&s, warnings.clone());
        s.config_ok.store(true, Ordering::SeqCst);
        lock(&s.live).last_error = None;
        self.it = Interpreter {
            unknown: s.unknown.clone(),
            gcode_offset: s.gcode_offset.clone(),
            factors: s.factors.clone(),
            object_source: Some(object_source(&s)),
            plugins: Some(ext::plugin_host(&s)),
            ..Interpreter::default()
        };
        s.event(Level::Info, "config reload: a new config applies");
        if s.stopping.load(Ordering::SeqCst) {
            return Err(ApiError::new(
                ErrorCode::Cancelled,
                "config.reload: the daemon is shutting down (the new config was not brought up)",
            ));
        }
        self.bring_up(false);
        s.test_point("config.reload");
        let (state, last_error) = self.brought_up();
        match (&state, &last_error) {
            (Some(state), _) => output.push(format!("bring-up: machine {state}")),
            (None, e) => output.push(format!(
                "bring-up failed: {}; retried every {} s",
                e.as_deref().unwrap_or("unknown"),
                self.retry.map_or(0, |r| r.as_secs())
            )),
        }
        to_value(&ReloadResult {
            outcome: ReloadOutcome::Reloaded,
            errors: warnings,
            output,
            machine: state.map(|st| st.to_string()),
            diagnostics,
        })
    }

    /// After a bring-up: the new machine's state (`None`: no machine) and
    /// the last bring-up error. The state is read with `live` released:
    /// the intake takes `live` (the rule on [`intake`], K-782).
    fn brought_up(&self) -> (Option<State>, Option<String>) {
        let (machine, last_error) = {
            let l = lock(&self.s.live);
            (l.machine.clone(), l.last_error.clone())
        };
        (machine.map(|m| m.state()), last_error)
    }

    fn clear_starting(&self, call: &Call) {
        if matches!(call, Call::JobStart(_)) {
            let mut l = lock(&self.s.live);
            l.starting = false;
            if l.job.is_none() {
                l.job_file = None;
            }
        }
    }

    /// The error of the wait for a console line's or batch's motion: a
    /// `machine.abort` that ended it (an idle dwell ends without a fault)
    /// is answered `cancelled`.
    fn wait_error(&self, m: &Machine, e: &MachineError) -> ApiError {
        if !matches!(m.state(), State::Faulted(_)) && self.s.queue.lock().aborted {
            return ApiError::new(
                ErrorCode::Cancelled,
                format!("aborted (machine.abort): {e}"),
            );
        }
        machine_error(m, e)
    }

    /// What a macro and a session look at between their steps: the abort
    /// mark and the shutdown (an emergency stop halts the machine: the next
    /// line fails).
    fn stop_check(&self) -> kiseki_gcode::MacroCheck {
        let sh = self.s.clone();
        kiseki_gcode::MacroCheck(Arc::new(move || {
            if sh.queue.lock().aborted {
                Err(ABORTED.into())
            } else if sh.stopping.load(Ordering::SeqCst) {
                Err("the daemon is shutting down".into())
            } else {
                Ok(())
            }
        }))
    }

    /// Run one console or batch line through the interpreter. The line's
    /// operation start (`begin_op`) clears the machine's abort flag; a
    /// `machine.abort` whose mark was set before that clear would then be
    /// lost and, for a dwell, the whole dwell would run (review finding 6).
    /// So after the line the mark is looked at again and, when set, the
    /// flag raised again. Sound by order: `machine.abort` sets the mark
    /// (under the queue lock) before it raises the flag, so an abort either
    /// set its mark before this look (raised again here) or raises the
    /// flag after it, which is after the clear.
    #[allow(clippy::result_large_err)] // the interpreter's own error, passed through
    fn run_console_line(
        &mut self,
        m: &Machine,
        line: &str,
        n: usize,
    ) -> Result<Vec<String>, kiseki_gcode::GcodeError> {
        #[cfg(feature = "test-hooks")]
        if self.s.abort_in_window.swap(false, Ordering::SeqCst) {
            self.s.queue.lock().aborted = true;
            m.abort();
        }
        self.it.macro_check = Some(self.stop_check());
        let r = self.it.run_line(m, line, n);
        if self.s.queue.lock().aborted {
            m.abort();
        }
        r.map(|o| o.into_iter().collect())
    }

    /// A console or batch line's error; a macro or a plugin's command that
    /// a `machine.abort` ended (its check, or a line of it the abort cut short) is
    /// answered `cancelled`, as a plain line's motion is.
    fn line_error(&self, m: &Machine, e: &GcodeError) -> ApiError {
        let ended = matches!(e, GcodeError::Macro { .. }) || e.to_string().contains(ABORTED);
        if ended && !matches!(m.state(), State::Faulted(_)) && self.s.queue.lock().aborted {
            let mut a = gcode_error(m, e);
            a.code = ErrorCode::Cancelled;
            a.data = None;
            return a;
        }
        gcode_error(m, e)
    }

    /// After a console line or batch (its motion has ended): an abort
    /// meant for it, raised again by [`Self::run_console_line`], ends with
    /// it, so no later operation inherits the flag (delta review finding 4).
    fn end_console_abort(&self, m: &Machine) {
        if self.s.queue.lock().aborted {
            m.clear_abort_after_command();
        }
    }

    /// One console line: executed, then its motion runs to its end.
    fn console_line(&mut self, m: &Machine, line: &str) -> Result<OutputResult, ApiError> {
        let out = self
            .run_console_line(m, line, 1)
            .map_err(|e| self.line_error(m, &e))?;
        m.wait_idle().map_err(|e| self.wait_error(m, &e))?;
        Ok(OutputResult {
            output: out.into_iter().collect(),
            machine: m.state().to_string(),
        })
    }

    /// `gcode.batch`: every line through the console interpreter without
    /// waiting for its motion (so the print-time queue plans across the
    /// lines, as the standalone `gcode FILE`); the motion runs to its end
    /// before the answer. Stops at the first error; between lines it looks
    /// for an emergency stop and a `machine.abort` (the queue's mark), so
    /// a stop also ends a batch whose lines queue nothing that looks at the
    /// machine's abort flag.
    fn console_batch(
        &mut self,
        m: &Machine,
        p: &kiseki_api::GcodeBatchParams,
        estop_seq: u64,
    ) -> BatchResult {
        let s = self.s.clone();
        m.start_heater_window();
        let (t0, before, it_moves, it_skipped) = (
            m.clock().now(),
            m.motion_stats(),
            self.it.moves,
            self.it.skipped,
        );
        let sim_fn = lock(&s.live).sim.clone();
        let links_of = |m: &Machine| -> Vec<kiseki_api::LinkCounters> {
            m.status()
                .devices
                .iter()
                .map(|d| convert::link(&d.link))
                .collect()
        };
        let links0 = p.stats.then(|| links_of(m));
        let bus0 = sim_fn.as_ref().and_then(|f| f().can_frames);
        let mut output = Vec::new();
        let mut failed = None;
        let mut ok = 0;
        s.batch_lines.store(0, Ordering::Relaxed);
        for (i, line) in p.lines.iter().enumerate() {
            let n = i + 1;
            s.batch_lines.store(i as u64, Ordering::Relaxed);
            let stop = if s.estopped_since(estop_seq) {
                Some("cancelled by an emergency stop")
            } else if s.queue.lock().aborted {
                Some(ABORTED)
            } else if s.stopping.load(Ordering::SeqCst) {
                Some("the daemon is shutting down")
            } else {
                None
            };
            if let Some(why) = stop {
                failed = Some(BatchFailure {
                    line: n,
                    text: line.clone(),
                    error: ApiError::new(ErrorCode::Cancelled, format!("gcode.batch: {why}")),
                });
                break;
            }
            match self.run_console_line(m, line, n) {
                Ok(o) => {
                    ok += 1;
                    s.batch_lines.store(n as u64, Ordering::Relaxed);
                    output.extend(o.into_iter().map(|text| BatchOutput { line: n, text }));
                }
                Err(e) => {
                    failed = Some(BatchFailure {
                        line: n,
                        text: line.clone(),
                        error: self.line_error(m, &e),
                    });
                    break;
                }
            }
        }
        // The motion queued so far runs to its end (or is dropped by the
        // fault that ended it).
        if let Err(e) = m.wait_idle()
            && failed.is_none()
        {
            failed = Some(BatchFailure {
                line: p.lines.len(),
                text: p.lines.last().cloned().unwrap_or_default(),
                error: self.wait_error(m, &e),
            });
        }
        let stats = p.stats.then(|| {
            let st = m.motion_stats();
            let moves = st.moves - before.moves;
            let names: Vec<String> = m.config().devices.iter().map(|d| d.name.clone()).collect();
            let planned_s = st.planned_s - before.planned_s;
            let links1 = links_of(m);
            let links0 = links0.clone().unwrap_or_default();
            let links = links1
                .iter()
                .enumerate()
                .map(|(i, l)| kiseki_api::BatchLinkStats {
                    name: names.get(i).cloned().unwrap_or_default(),
                    link: links0
                        .get(i)
                        .map_or(l.clone(), |b| convert::link_delta(l, b)),
                })
                .collect();
            let can_bus = match (bus0, sim_fn.as_ref().and_then(|f| f().can_frames)) {
                (Some(a), Some(b)) => {
                    let frames = b.saturating_sub(a);
                    Some(kiseki_api::BatchCanBus {
                        frames,
                        bit_rate: SIM_CAN_BIT_RATE,
                        load: (planned_s > 0.0).then(|| {
                            frames as f64 * CAN_FRAME_BITS / planned_s / SIM_CAN_BIT_RATE as f64
                        }),
                    })
                }
                _ => None,
            };
            BatchStats {
                machine_s: m.clock().elapsed(t0).as_secs_f64(),
                moves,
                queued_moves: (self.it.moves - it_moves) as u64,
                dwells: st.dwells - before.dwells,
                runs: st.runs - before.runs,
                stops: st.stops - before.stops,
                distance_mm: st.distance - before.distance,
                planned_s,
                junction_mean: if moves == 0 {
                    0.0
                } else {
                    (st.sum_junction - before.sum_junction) / moves as f64
                },
                junction_max: st.max_junction,
                unknown_skipped: (self.it.skipped - it_skipped) as u64,
                min_queue_time_s: m.queue_options().min_queue_time.as_secs_f64(),
                devices: st
                    .per_device
                    .iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let b = before.per_device.get(i).copied().unwrap_or((0, 0, 0));
                        BatchDeviceStats {
                            name: names.get(i).cloned().unwrap_or_default(),
                            segments: d.0 - b.0,
                            bytes: d.1 - b.1,
                            can_frames: d.2 - b.2,
                            least_queued_s: st.min_buffered.get(i).copied().unwrap_or(0.0),
                            below_guarantee_s: st.below_guarantee.get(i).copied().unwrap_or(0.0),
                        }
                    })
                    .collect(),
                heaters: convert::holds(&m.heater_window()),
                links,
                can_bus,
            }
        });
        BatchResult {
            lines: ok,
            output,
            failed,
            stats,
            machine: m.state().to_string(),
        }
    }

    /// `heater.calibrate`: the machine's calibration with its phases as
    /// `progress` events; its result is saved and in force, and kept for
    /// `heater.last`. Its own guards (machine state, target range,
    /// fan) and the thermal supervision apply as for the standalone
    /// command; `machine.abort` ends it (heater off, no fault) and `estop`
    /// through the halt (every heater off).
    fn calibrate(
        &mut self,
        m: &Machine,
        p: &kiseki_api::HeaterCalibrateParams,
        estop_seq: u64,
    ) -> Result<Value, ApiError> {
        let s = self.s.clone();
        if !p.target.is_finite() {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "heater.calibrate: target must be a number (°C)",
            ));
        }
        let pid = p.method == kiseki_api::HeaterCalibrateMethod::Pid;
        if pid && p.fan.is_some() {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "heater.calibrate: the PID method takes no fan (PID control does not know the fan)",
            ));
        }
        // An abort that came before the operation cleared the machine's
        // flag (it would otherwise be lost).
        if s.queue.lock().aborted {
            return Err(ApiError::new(
                ErrorCode::Cancelled,
                "heater.calibrate: aborted (machine.abort) before it started",
            ));
        }
        let fan = p.fan.as_deref();
        // The queue's abort mark and the estop count are asked with the
        // machine's abort flag every 250 ms: an abort that lands between
        // the check above and the operation's start (which clears the
        // machine's flag) is not lost.
        // Asked by the machine with its own lock released (lock order:
        // the daemon queue before the machine's, never inside it).
        let stop = || s.queue.lock().aborted || s.estopped_since(estop_seq);
        let mut started = false;
        let mut progress = |line: &str| {
            started = true;
            s.progress_event("heater-calibrate", line);
        };
        let r = if pid {
            m.calibrate_heater_pid(&p.heater, p.target, &mut progress, &stop)
                .map(|c| convert::pid_calibration(&p.heater, &c))
        } else {
            m.calibrate_heater_with(&p.heater, p.target, fan, &mut progress, &stop)
                .map(|c| convert::calibration(&p.heater, &c))
        };
        match r {
            Ok(c) => {
                self.take_saved(m);
                match (&c.saved, &c.not_saved) {
                    (Some(file), _) => s.event(
                        Level::Info,
                        format!(
                            "heater.calibrate: {} {} in force, saved to {file}",
                            c.heater, c.config_text
                        ),
                    ),
                    (None, why) => s.event(
                        Level::Warn,
                        format!(
                            "heater.calibrate: {}: the result is not saved and not in force: {}",
                            c.heater,
                            why.as_deref().unwrap_or("")
                        ),
                    ),
                }
                s.heater_last(&p.heater, |l| {
                    l.gains = (c.pid.is_some() && c.saved.is_some())
                        .then_some(kiseki_api::HeaterGains::Standard);
                    l.result = Some(c.clone());
                    l.error = None;
                    l.cleared = false;
                });
                to_value(&c)
            }
            Err(e) => {
                // A refusal before the run started (bad heater, target,
                // fan) is only the answer; a run that started and gave no
                // result is the heater's latest.
                if started {
                    s.progress_event("heater-calibrate", &format!("ended: {e}"));
                    s.heater_last(&p.heater, |l| {
                        l.error = Some(e.to_string());
                        l.cleared = false;
                    });
                }
                Err(machine_error(m, &e))
            }
        }
    }

    /// `heater.apply`: one set of gains of the heater's last PID
    /// calibration, saved in the saved data and in force.
    fn heater_apply(
        &mut self,
        m: &Machine,
        p: &kiseki_api::HeaterApplyParams,
    ) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let summary = s.quick_summary();
        if matches!(summary, Summary::Printing | Summary::Paused) {
            return Err(ApiError::state(
                summary,
                format!("heater.apply: not while {summary}"),
            ));
        }
        let name = &p.heater;
        let refused =
            |why: String| ApiError::new(ErrorCode::Refused, format!("heater.apply: {why}"));
        if !m.config().heaters.iter().any(|h| &h.name == name) {
            return Err(refused(format!("no heater `{name}`")));
        }
        let last = lock(&s.heaters)
            .heaters
            .iter()
            .find(|l| &l.heater == name)
            .cloned()
            .unwrap_or_default();
        // The latest run decides, as for `resonance.apply`.
        if let Some(e) = &last.error {
            return Err(refused(format!(
                "the latest calibration of `{name}` gave no result ({e}); calibrate again (an older result is not applied)"
            )));
        }
        let Some(pid) = last.result.as_ref().and_then(|r| r.pid.clone()) else {
            return Err(refused(if last.cleared {
                format!(
                    "the calibration of `{name}` was cleared by a config reload or reconnect; calibrate again"
                )
            } else if last.result.is_some() {
                format!("the last calibration of `{name}` gave a model, not PID gains")
            } else {
                format!(
                    "no PID calibration of `{name}` since the daemon started (heater.calibrate with method `pid` first)"
                )
            }));
        };
        let (gains, what) = match p.gains {
            kiseki_api::HeaterGains::Standard => (pid.gains, "standard"),
            kiseki_api::HeaterGains::Aggressive => (pid.ziegler_nichols, "aggressive"),
        };
        let set = kiseki_machine::PidGains {
            kp: gains.kp,
            ki: gains.ki,
            kd: gains.kd,
        };
        let file = m
            .save_heater_pid(name, &set)
            .map_err(|e| machine_error(m, &e))?
            .display()
            .to_string();
        self.take_saved(m);
        let config_text = kiseki_machine::pid_config_text(&set);
        s.heater_last(name, |l| {
            l.gains = Some(p.gains);
            if let Some(r) = &mut l.result {
                r.config_text.clone_from(&config_text);
                r.saved = Some(file.clone());
                r.not_saved = None;
            }
        });
        s.event(
            Level::Info,
            format!("heater.apply: {name} {config_text} in force, saved to {file}"),
        );
        to_value(&kiseki_api::HeaterApplyResult {
            heater: name.clone(),
            gains: p.gains,
            pid: gains,
            output: vec![format!(
                "{name}: the {what} gains are in force now and saved to {file}:\n    {config_text}"
            )],
            config_text,
            saved: file,
        })
    }

    /// After a save of a heater's control or a shaper: the held config
    /// takes what the machine now runs, so that a `session.reconnect`
    /// starts with it and a `config.reload` finds the file unchanged (under
    /// `--sim` the loader does not read that file: a reload drops it).
    fn take_saved(&mut self, m: &Machine) {
        let Some(held) = self.cfg.as_mut() else {
            return;
        };
        let now = m.config();
        for h in &mut held.heaters {
            if let Some(n) = now.heaters.iter().find(|n| n.name == h.name) {
                h.control.clone_from(&n.control);
            }
        }
        for (a, n) in held.axes.iter_mut().zip(&now.axes) {
            a.input_shaper = n.input_shaper;
        }
        if let (Some(h), Some(n)) = (&mut held.eddy_probe, &now.eddy_probe) {
            h.tap = n.tap;
        }
    }

    /// `resonance.measure`: the machine's measurement with its progress as
    /// `progress` events (`resonance`). Runs on the command thread, owned by
    /// the daemon: a client that disconnects does not stop it.
    /// `machine.abort` (and an `estop`, which also halts) is passed to the
    /// machine from the progress callback as well as by the intake, so an
    /// abort that lands before the run cleared the machine's flag is not
    /// lost. The result, or the refusal, is kept for `resonance.last`.
    fn resonance(
        &mut self,
        m: &Machine,
        p: &kiseki_api::ResonanceParams,
        estop_seq: u64,
    ) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let q = resonance_request(p)?;
        if s.queue.lock().aborted {
            return Err(ApiError::new(
                ErrorCode::Cancelled,
                "resonance.measure: aborted (machine.abort) before it started",
            ));
        }
        fn slot(
            l: &mut kiseki_api::ResonanceLastResult,
            axis: Option<kiseki_config::Axis>,
        ) -> Option<&mut kiseki_api::ResonanceAxisLast> {
            match axis {
                Some(kiseki_config::Axis::X) => Some(&mut l.x),
                Some(kiseki_config::Axis::Y) => Some(&mut l.y),
                _ => None,
            }
        }
        let axis = p.axis.to_ascii_uppercase();
        let mut started = false;
        let mut step = -1.0f64;
        let mut sweep: Option<Arc<kiseki_machine::SweepRecording>> = None;
        let mut response = None;
        let r = m.resonance_measure(&q, &mut |pr| {
            if s.queue.lock().aborted || s.estopped_since(estop_seq) {
                m.abort();
            }
            match pr {
                kiseki_machine::MeasureProgress::Started(c) => {
                    started = true;
                    // What is kept of a run without a result is the latest's.
                    if let Some(k) = lock(&s.sweeps).get_mut(c.axis.index()) {
                        *k = None;
                    }
                    if let Some(a) = slot(&mut lock(&s.resonance), q.axis) {
                        a.response = None;
                        a.samples = 0;
                    }
                    let lines =
                        kiseki_api::text::resonance_check_lines(&convert::resonance_check(&c));
                    s.progress_event("resonance", &lines.join("; "));
                }
                kiseki_machine::MeasureProgress::Frequency(f) => {
                    // One line per 10 Hz of the sweep.
                    let k = (f / 10.0).floor();
                    if k > step {
                        step = k;
                        s.progress_event("resonance", &format!("{axis}: {f:.0} Hz"));
                    }
                }
                kiseki_machine::MeasureProgress::Analysing { samples, lost } => {
                    s.progress_event(
                        "resonance",
                        &format!("{axis}: analysing {samples} samples ({lost} lost)"),
                    );
                }
                kiseki_machine::MeasureProgress::Recorded(r) => {
                    for l in r.timing.lines() {
                        s.progress_event("resonance", &format!("{axis}: {l}"));
                    }
                    if let Some(k) = lock(&s.sweeps).get_mut(r.check.axis.index()) {
                        *k = Some((s.t_s(), r.clone()));
                    }
                    if let Some(a) = slot(&mut lock(&s.resonance), q.axis) {
                        a.samples = r.samples.len() as u64;
                    }
                    sweep = Some(r);
                }
                kiseki_machine::MeasureProgress::Response(p) => response = Some(p),
            }
        });
        match r {
            Ok(res) => {
                let scv = m.config().kinematics.square_corner_velocity;
                let out = convert::resonance_result(&res, s.t_s(), scv);
                if let Some(a) = slot(&mut lock(&s.resonance), q.axis) {
                    a.result = Some(out.clone());
                    a.error = None;
                    a.cleared = false;
                }
                to_value(&out)
            }
            Err(e) => {
                let err = machine_error(m, &e);
                // A refusal before the run started (pre-flight) changes
                // nothing kept; a run that started and gave no result is
                // recorded as the axis's latest.
                if started {
                    s.progress_event("resonance", &format!("ended: {e}"));
                    if let Some(a) = slot(&mut lock(&s.resonance), q.axis) {
                        a.error = Some(e.to_string());
                        a.response = response
                            .as_ref()
                            .zip(sweep.as_ref())
                            .map(|(p, r)| convert::resonance_response(p, r));
                        a.cleared = false;
                    }
                }
                Err(err)
            }
        }
    }

    /// `accel.record`: the machine's recording with its progress as
    /// `progress` events (`accel`), kept for `accel.data`. `machine.abort`
    /// (and an `estop`) is passed to the machine from the progress
    /// callback as for `resonance.measure`.
    fn accel_record(
        &mut self,
        m: &Machine,
        p: &kiseki_api::AccelRecordParams,
        estop_seq: u64,
    ) -> Result<Value, ApiError> {
        let s = self.s.clone();
        if s.queue.lock().aborted {
            return Err(ApiError::new(
                ErrorCode::Cancelled,
                "accel.record: aborted (machine.abort) before it started",
            ));
        }
        let q = kiseki_machine::AccelRecordRequest {
            accel: p.accel.clone(),
            rate_hz: p.rate,
            range_g: p.range,
            seconds: p.seconds,
        };
        let name = p.accel.clone();
        let total = p.seconds;
        let r = m.accel_record(&q, &mut |done| {
            if s.queue.lock().aborted || s.estopped_since(estop_seq) {
                m.abort();
            }
            // One line per 10 s.
            if done > 0.0 && (done as u64).is_multiple_of(10) {
                s.progress_event("accel", &format!("{name}: {done:.0} of {total} s"));
            }
        });
        match r {
            Ok(rec) => {
                let id = s.accel_next.fetch_add(1, Ordering::Relaxed);
                let out = convert::accel_record(id, &rec);
                *lock(&s.accel_last) = Some((id, Arc::new(rec)));
                to_value(&out)
            }
            Err(e) => Err(machine_error(m, &e)),
        }
    }

    /// `resonance.apply`: one shaper of the axis's last result, saved in the
    /// saved data and in force through the machine's shaper path (as
    /// `SET_INPUT_SHAPER`). Without a shaper named it is the suggestion,
    /// which only a clear result of the latest run gives. A named shaper is
    /// the user's own choice: it is taken from any result still held, and
    /// the reply says what is not known about it.
    fn resonance_apply(
        &mut self,
        m: &Machine,
        p: &kiseki_api::ResonanceApplyParams,
    ) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let summary = s.quick_summary();
        if matches!(summary, Summary::Printing | Summary::Paused) {
            return Err(ApiError::state(
                summary,
                format!("resonance.apply: not while {summary}"),
            ));
        }
        let axis = parse_axis(&p.axis, "resonance.apply")?;
        let name = p.axis.to_uppercase();
        let last = {
            let l = lock(&s.resonance);
            match axis {
                kiseki_config::Axis::X => l.x.clone(),
                _ => l.y.clone(),
            }
        };
        let named = p.shaper.is_some();
        // The latest run decides the suggestion: one that gave no result is
        // not replaced by an older result.
        if let Some(e) = &last.error
            && !(named && last.result.is_some())
        {
            return Err(ApiError::new(
                ErrorCode::Refused,
                format!(
                    "resonance.apply: the latest measurement of {name} gave no result ({e}); measure again{}",
                    if last.result.is_some() {
                        " (an older result is not applied unless you name the shaper)"
                    } else {
                        ""
                    }
                ),
            ));
        }
        let Some(r) = last.result else {
            let why = if last.cleared {
                format!(
                    "the measurement of {name} was cleared by a config reload or reconnect; measure again"
                )
            } else {
                format!(
                    "no measurement of {name} since the daemon started (resonance.measure first)"
                )
            };
            return Err(ApiError::new(
                ErrorCode::Refused,
                format!("resonance.apply: {why}"),
            ));
        };
        if let Some(advice) = &r.advice
            && !named
        {
            return Err(ApiError::new(
                ErrorCode::Refused,
                format!("resonance.apply: the result for {name} is not applied: {advice}"),
            ));
        }
        if r.unresolved && !named {
            return Err(ApiError::new(
                ErrorCode::Refused,
                format!(
                    "resonance.apply: {}, so no figure backs a shaper: measure again, or name the one to use anyway (`resonance apply {} mzv`) and check with a test print",
                    if r.by_magnitude {
                        format!(
                            "the resonances of {name} were found from the height of the response alone"
                        )
                    } else {
                        format!("the resonance frequency of {name} is not clear")
                    },
                    p.axis.to_lowercase()
                ),
            ));
        }
        let c = match &p.shaper {
            None => r.candidates.get(r.suggested).cloned(),
            Some(k) => r.candidates.iter().find(|c| c.shaper == *k).cloned(),
        }
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::BadRequest,
                format!(
                    "resonance.apply: shaper `{}`: the result has zv, mzv and zvd",
                    p.shaper.as_deref().unwrap_or("")
                ),
            )
        })?;
        let kind = kiseki_config::ShaperKind::ALL
            .iter()
            .find(|(_, n)| *n == c.shaper)
            .map(|(k, _)| *k)
            .ok_or_else(|| {
                ApiError::new(ErrorCode::BadRequest, "resonance.apply: unknown shaper")
            })?;
        let file = m
            .save_input_shaper(
                axis,
                &kiseki_config::ShaperConfig {
                    kind,
                    frequency: c.frequency,
                    damping: c.damping,
                },
            )
            .map_err(|e| machine_error(m, &e))?
            .display()
            .to_string();
        self.take_saved(m);
        s.event(
            Level::Info,
            format!(
                "resonance.apply: {name} {} in force, saved to {file}",
                c.config_line
            ),
        );
        let mut output = vec![format!(
            "{name}: {} in force now and saved to {file}",
            c.config_line
        )];
        if last.error.is_some() {
            output.push(format!(
                "{name}: from an earlier measurement: the latest one gave no result"
            ));
        }
        if let Some(w) = &r.warning {
            output.push(format!("{name}: {w} Check with a test print."));
        }
        if r.unresolved {
            output.push(format!(
                "{name}: the measurement is not certain, so the vibration left is not known. Check with a test print."
            ));
        } else if !c.passes {
            // Of an estimate only the worst case is given.
            let leaves = if r.warning.is_some() {
                format!(
                    "probably under {} of the vibration is left with the resonances up to ±{:.0} % off",
                    kiseki_machine::resonance::under(c.worst),
                    r.tolerance * 100.0
                )
            } else {
                format!(
                    "this shaper leaves {:.0} % of the vibration predicted ({:.0} % at worst within ±{:.0} % of the frequency)",
                    c.remaining * 100.0,
                    c.worst * 100.0,
                    r.tolerance * 100.0
                )
            };
            output.push(format!(
                "{name}: above the 10 % target: {leaves}{}",
                match r.candidates.get(r.suggested) {
                    Some(best) if r.flagged && best.shaper == c.shaper =>
                        "; no candidate reaches the target, this is the best",
                    _ => "",
                }
            ));
        }
        to_value(&kiseki_api::ResonanceApplyResult {
            axis: p.axis.to_lowercase(),
            shaper: c,
            saved: Some(file),
            output,
        })
    }

    /// `machine.jog`: a relative move from the queued position in machine
    /// coordinates (no G-code offset; the console interpreter's modal
    /// state, its G-code E and its offset bookkeeping untouched), queued
    /// as one move and run to its end. The machine refuses it, with
    /// nothing queued, on an unhomed axis, outside the limits, for a cold
    /// extrusion or while not Ready.
    fn jog(&mut self, m: &Machine, p: &kiseki_api::JogParams) -> Result<Value, ApiError> {
        let d = [p.x, p.y, p.z, p.e];
        if d.iter().all(Option::is_none) {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "machine.jog: no distance given (x, y, z, e in mm)",
            ));
        }
        if d.iter().flatten().any(|v| !v.is_finite()) {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "machine.jog: distances must be finite numbers (mm)",
            ));
        }
        if p.speed.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "machine.jog: speed must be finite and above 0 (mm/s)",
            ));
        }
        let xyz = d[..3].iter().flatten().any(|v| *v != 0.0);
        let speed = p.speed.unwrap_or(if xyz {
            kiseki_api::JOG_SPEED
        } else {
            kiseki_api::JOG_E_SPEED
        });
        let q = m.queued_pose().map_err(|e| machine_error(m, &e))?;
        let target = [0, 1, 2].map(|i| d[i].map(|v| q[i] + v));
        let e = d[3].map(|v| q[3] + v);
        m.queue_move(target, e, speed)
            .map_err(|e| machine_error(m, &e))?;
        m.wait_idle().map_err(|e| self.wait_error(m, &e))?;
        to_value(&OutputResult {
            output: Vec::new(),
            machine: m.state().to_string(),
        })
    }

    /// `heater.off_all` on the command thread: every heater off when the
    /// printer is still idle; it was idle at intake ([`off_all_not_idle`]),
    /// and a command queued before it may have changed that (an eddy
    /// calibration session opened, a fault). Not idle now: the machine is
    /// faulted with the reason (user decision 2026-12-07), which turns
    /// every heater off as every fault does; already faulted: answered so,
    /// the fault turned them off. Idle here: no job (jobs run on this
    /// thread, and a `job.start` queued after this one has not started),
    /// a machine Connected, Configured or Ready, no emergency stop
    /// latched, no eddy calibration session.
    fn off_all(&mut self, m: &Machine, client: ClientId) -> Result<Value, ApiError> {
        let s = self.s.clone();
        let state = m.state();
        if let State::Faulted(r) = &state {
            return Err(ApiError::new(
                ErrorCode::Fault,
                format!("heater.off_all: the machine is faulted ({r}): every heater is off"),
            ));
        }
        s.test_point("heater.off_all");
        let why = {
            let l = lock(&s.live);
            if l.session != Session::Up {
                Some("no session".to_string())
            } else if l.latched {
                Some("an emergency stop is latched".into())
            } else if l.job.is_some() || l.cancelling {
                Some("a job is running".into())
            } else {
                None
            }
        }
        .or_else(|| {
            (!matches!(state, State::Connected | State::Configured | State::Ready))
                .then(|| format!("the machine is {state}"))
        })
        .or_else(|| {
            // The machine first, `eddy` after: no lock the intake takes is
            // held while this waits for the machine lock (the rule on
            // [`intake`], K-782).
            let machine_open = m.eddy_probe_session().is_some_and(|i| i.session.is_some());
            (machine_open || lock(&s.eddy).session.is_some())
                .then(|| "an eddy calibration session is open".into())
        });
        if let Some(why) = why {
            let reason = format!("heater.off_all ran while the printer was not idle ({why})");
            s.event(
                Level::Error,
                format!(
                    "client {}: {reason}: machine faulted, every heater off",
                    client.0
                ),
            );
            m.halt(&reason);
            return Err(ApiError::new(
                ErrorCode::Fault,
                format!("{reason}: the machine is faulted, every heater is off"),
            ));
        }
        m.turn_off_heaters().map_err(|e| machine_error(m, &e))?;
        s.event(
            Level::Info,
            format!(
                "heater.off_all by client {}: every heater target 0",
                client.0
            ),
        );
        to_value(&OutputResult {
            output: Vec::new(),
            machine: m.state().to_string(),
        })
    }

    /// A typed machine call: the same path as its G-code.
    fn typed(&mut self, m: &Machine, c: Command) -> Result<Value, ApiError> {
        let out = self.it.execute(m, c).map_err(|e| machine_error(m, &e))?;
        to_value(&OutputResult {
            output: out.into_iter().collect(),
            machine: m.state().to_string(),
        })
    }

    /// `job.start`: answered when the job has started; occupies this
    /// thread until the job's final state.
    fn job(
        &mut self,
        m: &Arc<Machine>,
        client: ClientId,
        id: u64,
        file: &str,
        run: Option<&str>,
        estop_seq: u64,
    ) {
        let s = self.s.clone();
        let given = lock(&s.job_paths).remove(&(client.0, id));
        let both = run.is_some() && !file.is_empty();
        // A macro job is named by its call line.
        let file = run.map_or(file, str::trim);
        let open = || -> Result<Job, ApiError> {
            let path = match (&given, run) {
                (_, Some(line)) => {
                    if both {
                        return Err(ApiError::new(
                            ErrorCode::BadRequest,
                            "job.start: give `file` or `run`, not both",
                        ));
                    }
                    use kiseki_gcode::plugin;
                    let bad = |e: String| {
                        ApiError::new(ErrorCode::BadRequest, format!("job.start: `{line}`: {e}"))
                    };
                    let command = plugin::parse_line_with(&m.config(), line);
                    match kiseki_gcode::macros::called(&m.config().macros, line) {
                        // A plugin's command: its host must run (the same
                        // text as the console's) and take the parameters.
                        None if let Ok(Some(Command::Plugin { name, args, .. })) = &command => {
                            if let Some((p, _)) = m.config().plugin_command(name) {
                                let up = ext::await_start(&s, &p.name, None)
                                    .and_then(|()| ext::running(&s, &p.name));
                                up.map_err(|e| {
                                    ApiError::new(ErrorCode::Refused, format!("{name}: {e}"))
                                })?;
                            }
                            plugin::bind(m, &self.it, name, args, "none").map_err(bad)?;
                        }
                        None => {
                            return Err(ApiError::new(
                                ErrorCode::BadRequest,
                                format!(
                                    "job.start: `{line}` does not call a macro or plugin command of the config (run takes one call; a file is `file`)"
                                ),
                            ));
                        }
                        Some((_, Err(e))) => {
                            return Err(ApiError::new(
                                ErrorCode::BadRequest,
                                format!("job.start: `{line}`: {e}"),
                            ));
                        }
                        Some((_, Ok(_))) => {}
                    }
                    None
                }
                (Some(p), None) => Some(p.clone()),
                (None, None) => Some(files::resolve(&s.gcode_dir, file)?),
            };
            // Not during an eddy calibration session (PROPOSED, review of
            // slice 1): it would switch heaters on and then fail at its
            // first move. Also checked at intake; here for a job queued
            // behind an `eddy.start`.
            // The machine first, `eddy` after: no lock the intake takes is
            // held while this waits for the machine lock (the rule on
            // [`intake`], K-782).
            s.test_point("job.start");
            let machine_open = m.eddy_probe_session().is_some_and(|i| i.session.is_some());
            if machine_open || lock(&s.eddy).session.is_some() {
                return Err(ApiError::state(
                    s.quick_summary(),
                    "job.start: an eddy calibration session is open: eddy.accept or eddy.abort first",
                ));
            }
            // As the CLI's print: enable if the motors are released.
            if m.state() == State::Configured {
                m.enable().map_err(|e| machine_error(m, &e))?;
            }
            if m.state() != State::Ready {
                return Err(ApiError::new(
                    ErrorCode::Refused,
                    format!("job.start: the machine is {}", m.state()),
                ));
            }
            let opts = JobOptions {
                unknown: s.unknown.clone(),
                status_interval: s.job_status_interval,
                gcode_offset: s.gcode_offset.clone(),
                offset_applied: self.it.offset_applied,
                factors: s.factors.clone(),
                macro_job: false,
                object_source: Some(object_source(&s)),
                plugins: Some(ext::plugin_host(&s)),
            };
            match path {
                None => Ok(Job::macro_call(file, opts)),
                Some(path) => Job::open(&path, opts)
                    .map_err(|e| ApiError::new(ErrorCode::Io, format!("{file}: {e}"))),
            }
        };
        // The job becomes visible under the lock an `estop` latches with:
        // a stop that came while the file was opened (or the motors were
        // enabled) is seen here and the job never runs.
        let opened = open().and_then(|job| {
            let h = job.handle();
            let mut l = lock(&s.live);
            if l.estop_seq != estop_seq {
                return Err(ApiError::new(
                    ErrorCode::Cancelled,
                    "job.start: cancelled by an emergency stop",
                ));
            }
            l.job_seq += 1;
            let jid = format!("{}-{}", s.hello.instance, l.job_seq);
            l.job = Some(h.clone());
            l.job_id = Some(jid.clone());
            l.starting = false;
            l.want_paused = false;
            l.cancelling = false;
            l.last_job = None;
            Ok((job, h, jid))
        });
        let (job, h, jid) = match opened {
            Ok(j) => j,
            Err(e) => {
                {
                    let mut l = lock(&s.live);
                    l.starting = false;
                    l.job_file = None;
                }
                s.refresh(true, Some(client));
                return s.respond(client, Some(id), Err(e));
            }
        };
        let first = h.status();
        // The journal: a record at the start, on every state and layer
        // change and at the end, handed to the journal writer (newest
        // wins; never waited for here, so a slow disk never stalls the
        // job). A write that fails is an event, never a reason to stop the
        // job.
        let write_journal = |st: kiseki_api::JobStatus, output: Vec<String>| {
            if s.journal_file.is_none() {
                return;
            }
            s.journal.lock().pending = Some(Journal {
                version: journal::VERSION,
                status: st,
                output,
            });
            // Always true here: this closure runs on the command thread,
            // a participant of a virtual world (and every thread may block
            // in real time). A non-participant would leave the record to
            // the next notify (the writer waits without a timeout).
            if s.clock.can_block() {
                s.journal.notify_all();
            }
        };
        let status_of =
            |st: &kiseki_gcode::job::JobStatus| convert::job_status(st, Some(jid.clone()));
        write_journal(status_of(&first), Vec::new());
        if s.stopping.load(Ordering::SeqCst) {
            // `Daemon::shutdown` may have looked before the job existed.
            h.cancel();
        }
        if let Some(t) = &self.tap {
            let h = h.clone();
            #[cfg(feature = "test-hooks")]
            let s = s.clone();
            t.set_job(Some(Box::new(move || {
                // Test hook: `inject_panic("kiseki-telemetry")` fails the
                // sampler thread, which calls this.
                #[cfg(feature = "test-hooks")]
                #[allow(clippy::panic)] // the injected failure itself
                if s.injected("kiseki-telemetry") {
                    panic!("injected (kiseki-telemetry)");
                }
                Some(convert::job_telemetry(&h.status()))
            })));
        }
        s.event(Level::Info, format!("job {file}: started"));
        s.respond_ok(
            client,
            id,
            &JobStartResult {
                file: file.to_string(),
                total_bytes: first.total_bytes,
                total_lines: first.total_lines.map(|n| n as u64),
            },
        );
        let mut last = JobState::Idle;
        let mut last_layer = first.done.layer;
        m.start_heater_window();
        let report = job.run(m, |st| {
            let changed = st.state != last || st.done.layer != last_layer;
            if changed && !st.state.is_final() {
                last_layer = st.done.layer;
                write_journal(status_of(st), Vec::new());
            }
            if st.state != last {
                if last != JobState::Idle || st.state != JobState::Running {
                    let level = match st.state {
                        JobState::Failed(_) => Level::Error,
                        _ => Level::Info,
                    };
                    s.event(level, format!("job {file}: {}", st.state));
                }
                last = st.state.clone();
                // The state document follows at once.
                s.kick();
            }
            let js = convert::job_status_summary(st, &h.object_summary(), Some(jid.clone()));
            s.notify(Notification::Job(js));
        });
        if let Some(t) = &self.tap {
            t.set_job(None);
        }
        let final_status =
            convert::job_status_objects(&report.status, &report.objects, Some(jid.clone()));
        let last_job = JobReport {
            status: final_status,
            output: job_output_kept(&report.output),
            heaters: convert::holds(&m.heater_window()),
        };
        write_journal(last_job.status.clone(), last_job.output.clone());
        {
            let mut l = lock(&s.live);
            l.job = None;
            l.job_file = None;
            l.want_paused = false;
            l.cancelling = false;
            l.last_job = Some(last_job);
        }
        // The console goes on from where the job left the modal state.
        self.it = report.interpreter;
        s.refresh(true, Some(client));
    }
}

/// The kept resonance and heater calibration results belong to the machine
/// (and config) they were measured on: forget them with it, remembering
/// which axes and heaters had some.
fn clear_results(s: &Shared) {
    for h in &mut lock(&s.heaters).heaters {
        *h = kiseki_api::HeaterLast {
            heater: std::mem::take(&mut h.heater),
            cleared: true,
            ..Default::default()
        };
    }
    *lock(&s.sweeps) = [None, None];
    let mut l = lock(&s.resonance);
    let l = &mut *l;
    for a in [&mut l.x, &mut l.y] {
        *a = kiseki_api::ResonanceAxisLast {
            cleared: a.cleared || a.result.is_some() || a.error.is_some(),
            ..Default::default()
        };
    }
}

/// An axis parameter of a `resonance.*` call: `x` or `y`.
fn parse_axis(a: &str, method: &str) -> Result<kiseki_config::Axis, ApiError> {
    match a.to_ascii_lowercase().as_str() {
        "x" => Ok(kiseki_config::Axis::X),
        "y" => Ok(kiseki_config::Axis::Y),
        _ => Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("{method}: axis `{a}`: x or y"),
        )),
    }
}

/// `resonance.*` parameters as the machine's request; numbers must be
/// finite (the machine refuses what is out of bounds).
fn resonance_request(
    p: &kiseki_api::ResonanceParams,
) -> Result<kiseki_machine::MeasureRequest, ApiError> {
    let axis = parse_axis(&p.axis, "resonance")?;
    for v in [
        p.f_min,
        p.f_max,
        p.max_accel,
        p.accel_per_hz,
        p.glide_distance,
        p.glide_accel,
    ]
    .into_iter()
    .flatten()
    {
        if !v.is_finite() {
            return Err(ApiError::new(
                ErrorCode::BadRequest,
                "resonance: f_min, f_max, max_accel, accel_per_hz, glide_distance and glide_accel must be numbers",
            ));
        }
    }
    Ok(kiseki_machine::MeasureRequest {
        axis: Some(axis),
        accel: p.accel.clone(),
        f_min: p.f_min,
        f_max: p.f_max,
        max_accel: p.max_accel,
        accel_per_hz: p.accel_per_hz,
        glide_distance: p.glide_distance,
        glide_accel: p.glide_accel,
        ..kiseki_machine::MeasureRequest::default()
    })
}

/// A machine error as an API error: `fault` when the machine is faulted
/// afterwards, else `refused`.
fn machine_error(m: &Machine, e: &MachineError) -> ApiError {
    let code = if matches!(m.state(), State::Faulted(_)) {
        ErrorCode::Fault
    } else if matches!(e, MachineError::NotAtRest(_)) {
        ErrorCode::Busy
    } else {
        ErrorCode::Refused
    };
    ApiError::new(code, e.to_string()).mark_nozzle_on_bed()
}

fn gcode_error(m: &Machine, e: &GcodeError) -> ApiError {
    let a = match e {
        GcodeError::Macro {
            msg,
            source: Some(source),
            ..
        } => {
            let mut a = machine_error(m, source);
            a.message = msg.clone();
            a
        }
        GcodeError::Macro { msg, .. } => ApiError::new(ErrorCode::Refused, msg.clone()),
        GcodeError::Machine { source, .. } => machine_error(m, source),
        GcodeError::Parse { msg, .. } => ApiError::new(ErrorCode::Refused, msg.clone()),
        GcodeError::Io(e) => ApiError::new(ErrorCode::Io, e.to_string()),
    };
    a.mark_nozzle_on_bed()
}

/// The `method` of `probe.at`.
fn probe_method(m: Option<&str>) -> Result<Option<kiseki_machine::ProbeMethod>, ApiError> {
    match m {
        None => Ok(None),
        Some("scan") => Ok(Some(kiseki_machine::ProbeMethod::Scan)),
        Some("tap") => Ok(Some(kiseki_machine::ProbeMethod::Tap)),
        Some(o) => Err(ApiError::new(
            ErrorCode::BadRequest,
            format!("probe.at: method must be scan or tap, got `{o}`"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{same_config, without_blocks};
    use kiseki_config::{LoadOptions, PrinterConfig};
    use std::path::{Path, PathBuf};

    const KEY: &[&str] = &[" origins: {"];

    #[test]
    fn a_jobs_kept_output_is_bounded_in_entries_and_bytes() {
        let sent = |v: &Vec<String>| serde_json::to_string(v).unwrap().len();
        let short: Vec<String> = (0..300).map(|i| format!("line {i}")).collect();
        assert_eq!(super::job_output_kept(&short), short[100..]);
        // Many long ones: the newest stay whole.
        let long: Vec<String> = (0..50)
            .map(|i| format!("{i} {}", "x".repeat(9000)))
            .collect();
        let k = super::job_output_kept(&long);
        assert!(k.len() > 10 && k[..] == long[50 - k.len()..]);
        assert!(sent(&k) <= super::JOB_OUTPUT_BYTES + 2, "{}", sent(&k));
        // One too long by itself, every byte escaped.
        let k = super::job_output_kept(&["a".into(), "\u{1}".repeat(1 << 20), "end".into()]);
        assert_eq!((k.len(), k[2].as_str()), (3, "end"));
        assert!(k[1].ends_with(" (truncated)"));
        assert!(sent(&k) <= super::JOB_OUTPUT_BYTES + 2, "{}", sent(&k));
    }

    #[test]
    fn maps_after_the_key_are_left_out() {
        assert_eq!(
            without_blocks(
                "a { origins: {(x): O { l: 1 }, (y): O { l: 2 }} }, b: 1",
                KEY
            )
            .as_deref(),
            Some("a { }, b: 1")
        );
        assert_eq!(without_blocks("no maps", KEY).as_deref(), Some("no maps"));
        assert_eq!(
            without_blocks("o origins: {1} x origins: {2}", KEY).as_deref(),
            Some("o x")
        );
    }

    #[test]
    fn braces_and_the_key_inside_strings_count_for_nothing() {
        // A string that holds the key, an unbalanced brace and a quote.
        let t = r#"P { file: "a origins: {\" }", n: 1 }, m { origins: {"}": 1} }"#;
        assert_eq!(
            without_blocks(t, KEY).as_deref(),
            Some(r#"P { file: "a origins: {\" }", n: 1 }, m { }"#)
        );
        // Unbalanced or unterminated: not cleanly cut.
        assert_eq!(without_blocks("a { origins: {{1}", KEY), None);
        assert_eq!(without_blocks("a \"open", KEY), None);
    }

    fn config() -> PrinterConfig {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// Text that moves (a comment, a longer line) is no change. A value is:
    /// an edit of one digit moves nothing, so whatever it changes in the
    /// uncut text must count.
    #[test]
    fn positions_are_no_change() {
        let dir = std::env::temp_dir().join(format!("kiseki-same-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text =
            std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
                .unwrap();
        let load = |text: &str| {
            let file = dir.join("p.kdl");
            std::fs::write(&file, text).unwrap();
            let opts = LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                ..Default::default()
            };
            PrinterConfig::load(&file, &opts)
        };
        let was = "hysteresis 2;";
        assert!(text.contains(was));
        let a = load(&text).unwrap();
        let moved = text
            .replacen("\naxis \"x\"", "\n// a comment\n\naxis \"x\"", 1)
            .replacen(was, "  hysteresis   2;", 1);
        assert_ne!(moved.len(), text.len());
        assert!(same_config(&a, &load(&moved).unwrap()));
        let uncut = |c: &PrinterConfig| {
            let mut c = c.clone();
            c.warnings.clear();
            without_blocks(&format!("{c:?}"), KEY).unwrap()
        };
        let before = uncut(&a);
        let mut changed = 0;
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            // The line's last digit outside a comment.
            let code = line.split("//").next().unwrap_or_default();
            if let Some(i) = code.rfind(|c: char| c.is_ascii_digit()) {
                let i = start + i;
                let digit = if &text[i..=i] == "1" { "2" } else { "1" };
                let edited = format!("{}{digit}{}", &text[..i], &text[i + 1..]);
                if let Ok(b) = load(&edited)
                    && uncut(&b) != before
                {
                    changed += 1;
                    assert!(!same_config(&a, &b), "missed: {line}");
                }
            }
            start += line.len();
        }
        assert!(changed > 40, "{changed}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No overlay is in force, so what the config's overlays set, and
    /// which there are, is no change to the running printer.
    #[test]
    fn an_edited_overlay_is_no_change() {
        let dir = std::env::temp_dir().join(format!("kiseki-same-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let load = |text: &str| {
            let file = dir.join("p.kdl");
            let head = "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n";
            std::fs::write(&file, format!("{head}{text}\n")).unwrap();
            let opts = LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                include_dirs: vec![root.join("configs/printers")],
                ..Default::default()
            };
            PrinterConfig::load(&file, &opts).unwrap()
        };
        let a = load("");
        let b = load("overlay \"x\" { eddy-probe \"eddy\" { calibration; }; }");
        let c = load("overlay \"x\" { alias \"y\"; }\noverlay \"z\"");
        assert!(same_config(&a, &b) && same_config(&b, &c));
        let d = load("overlay \"x\"\nstepper \"stepper-x\" { run-current 0.31; }");
        assert!(!same_config(&c, &d));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_change_after_a_brace_in_a_string_is_seen() {
        let mut a = config();
        a.file = PathBuf::from("dir/x origins: {/y.kdl");
        let mut b = a.clone();
        assert!(same_config(&a, &b));
        // Something after the string that holds the key and a brace.
        b.steppers.pop();
        assert!(!same_config(&a, &b));
        // Also when the unbalanced brace sits in a path that ends the text
        // of the earlier fields.
        let mut c = a.clone();
        c.file = PathBuf::from("{");
        let mut d = c.clone();
        d.steppers.pop();
        assert!(!same_config(&c, &d));
        assert!(same_config(&c, &c.clone()));
    }
}
