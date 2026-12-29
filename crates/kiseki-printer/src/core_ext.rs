// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sessions and extension hosts
//! (`docs/dev/09-host.md`, "Sessions and extension hosts").
//!
//! **A session** is the command thread lent to one client: its
//! `session.call`s run there one at a time, answered when accepted
//! (`kiseki_gcode::plugin`). At most one is open ([`Sessions`]): opened by
//! a queued `session.open`, or for a plugin's command when a line calls it.
//! The intake puts calls into its inbox ([`intake`]); the command thread
//! takes them ([`Held`]). [`end`] ends it from any daemon thread: every
//! call in it is answered `cancelled`, later ones are refused, and the
//! command thread, which looks at least every 100 ms, stops the motion.
//!
//! **A host** is the process that serves one plugin, behind a [`HostIo`]:
//! one the daemon runs (`core_host.rs`) or a connection it is given
//! ([`DaemonHandle::attach_host`]). Its **bridge** is a thread of the
//! daemon's clock: it speaks the host protocol (`kiseki_api::ext`), is the
//! host's client of the daemon API, and refuses what the plugin's `needs`
//! do not declare ([`ACCESS`], [`line_access`]).
//!
//! In a virtual world the bridge reads the host with the world's run token
//! held, so time stands still until the host yields: what a host does
//! takes no virtual time and its requests arrive at one virtual instant,
//! whatever the real speed. On a real clock a second thread reads the host
//! as messages come, and the yields only tell a working host from a hung
//! one. That thread keeps the watch, because the bridge may be stuck in
//! [`HostIo::send`] behind a host that does not read.
//!
//! Lock order: `hosts`, then `sessions`, `plugins` and `host_states`; the
//! queue and inbox locks are never taken with any of them held.

use super::*;
use kiseki_api::ext::{
    CruiseMotor, CruiseTimes, ExtCancelParams, ExtHelloParams, ExtHelloResult, ExtInvokeParams,
    ExtInvokeResult, ExtTickParams, ExtYieldParams, FromHost, HISTORY_MAX, MOVES_MAX, Missing,
    MotionHistoryParams, MotionHistoryResult, MotionMovesParams, MotionMovesResult,
    MotionPositionResult, MoveTimes, Past, PastPosition, QueuedPosition, SessionCallResult,
    SessionOp, SessionOpenResult, ToHost,
};
use kiseki_config::macros::{Macros, Value as PluginValue};
use kiseki_config::plugin::{Need, PluginConfig};
use kiseki_gcode::outputs::Beside;
use kiseki_gcode::plugin::{
    PluginCall, PluginHost, PluginHostRef, PluginSession, SessionNext, Still,
};

#[path = "core_host.rs"]
mod host;
#[path = "core_stage.rs"]
pub(super) mod stage;
#[path = "core_plugin_state.rs"]
pub(super) mod state;
#[path = "core_stream.rs"]
pub(super) mod stream;

pub use host::{CRASH_LIMIT, CRASH_WINDOW, SocketIo};
pub(super) use host::{join_supervised, restart, supervise_all};

/// Calls that may wait in a session; one more is refused `busy`.
const CALLS_BOUND: usize = 64;
/// Messages that may wait for a host; one more and it has failed.
const HOST_BOUND: usize = 4096;
/// Log lines of hosts are dropped while this much waits for the intake.
const LOG_BOUND: usize = 1024;
/// A tick comes at least this long after the yield that asked for it: a
/// host asking for a time already past cannot hold virtual time still.
const TICK_MIN: Duration = Duration::from_millis(1);
/// How long a command waits for a host that is starting.
const START_WAIT: Duration = Duration::from_secs(5);
/// How often it looks.
const START_LOOK: Duration = Duration::from_millis(20);
/// How often the reader of a real host looks whether the bridge has ended.
const READ_POLL: Duration = Duration::from_millis(500);

/// The largest message a host may send, bytes (a client's limit).
pub const MAX_HOST_MESSAGE: usize = kiseki_api::ext::MAX_MESSAGE;

/// One message to or from an extension host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostMessage {
    /// A line of JSON without the newline.
    Text(String),
    /// A binary frame. Counts in `ext.yield`'s `seen` as a text does. One
    /// to a host is a batch of a stream (`kiseki_api::ext::StreamBatch`),
    /// one from a host has the parameters of the `stage.configure` right
    /// before it.
    Binary(Vec<u8>),
}

impl HostMessage {
    fn len(&self) -> usize {
        match self {
            Self::Text(t) => t.len(),
            Self::Binary(b) => b.len(),
        }
    }
}

/// The connection to one extension host: whole messages each way. The
/// calls block in real time, never on a clock.
pub trait HostIo: Send + Sync {
    /// Send one message. May block while the host does not read, until
    /// [`Self::close`].
    fn send(&self, message: &HostMessage) -> std::io::Result<()>;
    /// The next message; `None`: none within `wait`. An error: the host
    /// has gone. A message larger than [`MAX_HOST_MESSAGE`] is an error
    /// too, given before more than that is read into memory.
    fn recv(&self, wait: Duration) -> std::io::Result<Option<HostMessage>>;
    /// End it: both calls fail from now on, one that blocks included.
    /// Called from another thread than the one that sends.
    fn close(&self);
    /// The lines that the process has printed since the last call.
    fn output(&self) -> Vec<String> {
        Vec::new()
    }
    /// Whether the process behind it has exited. Asked only while the
    /// daemon still holds the host.
    fn exited(&self) -> bool {
        false
    }
}

/// Why a connection failed.
fn lost(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::InvalidData => format!("it sent {e}"),
        std::io::ErrorKind::TimedOut => e.to_string(),
        _ => format!("it exited ({e})"),
    }
}

/// How long a host may work without yielding, in real time, before it
/// counts as hung.
#[derive(Debug, Clone, Copy)]
pub struct HostLimits {
    /// While one of its sessions is open; in a virtual world always (below
    /// the world's own watchdog).
    pub in_session: Duration,
    /// Otherwise. A host that was at work before its session began keeps
    /// this time: it cannot know that a command waits for it.
    pub idle: Duration,
}

impl HostLimits {
    /// When a host counts as hung, and by which limit: it has not yielded
    /// since `unread`; its session, if one is open, began at `begun`.
    fn deadline(&self, unread: Instant, begun: Option<Instant>) -> (Instant, Duration) {
        let idle = (unread + self.idle, self.idle);
        match begun {
            None => idle,
            Some(b) if unread < b => idle.max((b + self.in_session, self.in_session)),
            Some(_) => (unread + self.in_session, self.in_session),
        }
    }
}

impl Default for HostLimits {
    fn default() -> Self {
        Self {
            in_session: Duration::from_secs(10),
            idle: Duration::from_secs(60),
        }
    }
}

// ----------------------------------------------------------------- sessions

/// The open session, if any ([`Shared::sessions`]).
#[derive(Default)]
pub(super) struct Sessions {
    last: u64,
    open: Option<Open>,
    /// The last one that ended, and why.
    ended: Option<(u64, String)>,
    /// The command beside the motion that was broken off last and that its
    /// host still works on: until it answers, or has gone on to a later one,
    /// nothing it asks for is done.
    owed: BTreeMap<ClientId, Owed>,
}

/// An answer that a host owes ([`Sessions::owed`]).
#[derive(Clone, Copy)]
struct Owed {
    /// The session of the command.
    id: u64,
    since: Instant,
    /// The log says what to do about it.
    told: bool,
}

/// A host that owes an answer for longer than this will hardly give it: a
/// command that is at work and says nothing for this long is taken for hung.
const OWED_LONG: Duration = Duration::from_secs(10);

impl Sessions {
    fn begin(
        &mut self,
        now: Instant,
        owner: ClientId,
        host: bool,
        command: bool,
        still: Option<Still>,
    ) -> Result<u64, String> {
        if let Some(o) = &self.open {
            // A line of the session itself, or of the console in a job.
            return Err(format!(
                "session {} is open; no other plugin command can start until it has ended",
                o.id
            ));
        }
        self.last += 1;
        self.open = Some(Open {
            id: self.last,
            owner,
            begun: now,
            host,
            command,
            still,
            acted: false,
            inbox: VecDeque::new(),
            current: None,
            close: None,
            closing: false,
            broken: None,
            returning: false,
            cancel_to: 0,
            heard: false,
            stream: None,
            beside: BTreeMap::new(),
            others: BTreeMap::new(),
            moves: 0,
            other_calls: 0,
        });
        Ok(self.last)
    }
}

struct Open {
    id: u64,
    owner: ClientId,
    begun: Instant,
    /// Its owner is an extension host.
    host: bool,
    /// Opened for a plugin's command: it ends with the command.
    command: bool,
    /// Its command promised not to move ([`kept_still`]).
    still: Option<Still>,
    /// That command has set a control.
    acted: bool,
    inbox: VecDeque<Req>,
    /// The operation that runs.
    current: Option<Current>,
    /// The `session.close` it ends with.
    close: Option<u64>,
    /// Its end is in the inbox: nothing more is taken.
    closing: bool,
    /// Why it was ended before its time.
    broken: Option<String>,
    /// Its host's answer to the command is on its way to the inbox.
    returning: bool,
    /// Calls received up to this number ([`received`]) are not run: one
    /// before them was refused.
    cancel_to: u64,
    /// Its owner has sent something since the last look.
    heard: bool,
    /// Its stream, until it is closed.
    stream: Option<Arc<Monitor<stream::Ctl>>>,
    /// The heater targets its owner set beside it.
    beside: BTreeMap<String, Beside>,
    /// The heaters another client has set, and when last.
    others: BTreeMap<String, Instant>,
    /// Moves run, and other operations.
    moves: u64,
    other_calls: u64,
}

struct Current {
    id: u64,
    /// For the console log: a line of G-code, or what the operation is.
    text: String,
    /// Logged when it succeeds too: a line of G-code that is not a move.
    logged: bool,
}

impl Current {
    fn new(id: u64, op: &SessionOp) -> (Self, bool) {
        let json = |name: &str, v: serde_json::Result<Value>| {
            format!("session.call {name} {}", v.unwrap_or_default())
        };
        let (text, is_move, logged) = match op {
            SessionOp::Gcode(l) => {
                let m = matches!(
                    kiseki_gcode::parse_line(l),
                    Ok(Some(Command::Move { .. } | Command::Arc { .. }))
                );
                (l.clone(), m, !m)
            }
            SessionOp::Move(p) => (json("move", serde_json::to_value(p)), true, false),
            SessionOp::Pa(p) => (json("pa", serde_json::to_value(p)), false, false),
            SessionOp::Idle => ("session.call idle".into(), false, false),
            SessionOp::Home(p) => (json("home", serde_json::to_value(p)), false, false),
        };
        (Self { id, text, logged }, is_move)
    }
}

enum Req {
    Call(u64, SessionOp),
    /// A call that is refused when its turn comes.
    Refused(Option<u64>, ApiError),
    /// `stream.open` or `stream.close`.
    Stream(u64, Call),
    Close(u64),
    Returned(Result<Vec<String>, String>),
}

/// The number of the last item the intake has been given.
fn received(s: &Shared) -> u64 {
    let g = s.inbox.lock();
    g.taken + g.items.len() as u64
}

/// The answer to a call received before the refusal of one before it.
fn after_refusal() -> ApiError {
    ApiError::new(
        ErrorCode::Cancelled,
        "session.call: not run: a call before it was refused",
    )
}

/// `c` sent something: its session is not silent.
pub(super) fn heard(s: &Shared, c: ClientId) {
    if let Some(o) = s.sessions.lock().open.as_mut().filter(|o| o.owner == c) {
        o.heard = true;
    }
}

/// `c` sets `heater` beside its open session: note it (`None`: forget it).
/// Returns the note before.
pub(super) fn beside(s: &Shared, c: ClientId, heater: &str, to: Option<Beside>) -> Option<Beside> {
    let mut g = s.sessions.lock();
    let o = g.open.as_mut().filter(|o| o.owner == c)?;
    match to {
        Some(t) => o.beside.insert(heater.into(), t),
        None => o.beside.remove(heater),
    }
}

/// `c` has set `heater`: if a session of another client is open, the heater
/// is no longer that session's.
pub(super) fn set_by(s: &Shared, c: ClientId, heater: &str) {
    let now = s.clock.now();
    if let Some(o) = s.sessions.lock().open.as_mut().filter(|o| o.owner != c) {
        o.others.insert(heater.into(), now);
    }
}

/// Whether a request that was not understood names `session.call`.
pub(super) fn is_session_call(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .is_ok_and(|v| v.get("method").and_then(Value::as_str) == Some("session.call"))
}

/// A `session.call` refused before its session saw it: answered in its
/// turn, so that the calls behind it are not run.
pub(super) fn refused(s: &Shared, c: ClientId, id: Option<u64>, e: ApiError) {
    let taken = {
        let mut g = s.sessions.lock();
        match g.open.as_mut().filter(|o| {
            o.owner == c && !o.closing && o.broken.is_none() && o.inbox.len() < CALLS_BOUND
        }) {
            Some(o) => {
                o.inbox.push_back(Req::Refused(id, e.clone()));
                true
            }
            None => false,
        }
    };
    match taken {
        true => s.sessions.notify_all(),
        false => s.respond(c, id, Err(e)),
    }
}

/// `session.call` and `session.close` on the intake thread.
pub(super) fn intake(s: &Shared, c: ClientId, id: u64, call: Call) {
    let method = call.method();
    let (sid, req) = match call {
        // They name no session: a client has at most one.
        Call::StreamOpen(_) | Call::StreamClose(_) => {
            let g = s.sessions.lock();
            match g.open.as_ref().filter(|o| o.owner == c) {
                Some(o) => (o.id, Req::Stream(id, call)),
                None => {
                    drop(g);
                    let e = ApiError::state(
                        s.quick_summary(),
                        format!("{method}: no session of this client is open"),
                    );
                    return s.respond(c, Some(id), Err(e));
                }
            }
        }
        Call::SessionClose(p) => (p.session, Req::Close(id)),
        Call::SessionCall(p) => {
            let sid = p.session;
            match p.op() {
                Ok(op) => (sid, Req::Call(id, op)),
                Err(e) => return refused(s, c, Some(id), e),
            }
        }
        _ => return,
    };
    let (at, last) = (s.intake_at.load(Ordering::SeqCst), received(s));
    let refused = {
        let mut g = s.sessions.lock();
        let ended = match &g.ended {
            Some((n, why)) if *n == sid => format!("has ended: {why}"),
            _ => "is not open".to_string(),
        };
        match g.open.as_mut().filter(|o| o.id == sid && o.owner == c) {
            None => Some((ErrorCode::State, ended)),
            Some(Open {
                broken: Some(why), ..
            }) => Some((ErrorCode::State, format!("has ended: {why}"))),
            Some(o) if o.closing => Some((ErrorCode::State, "is closing".into())),
            Some(o) if o.command && matches!(req, Req::Close(_)) => Some((
                ErrorCode::State,
                "belongs to a command and ends when it returns".into(),
            )),
            Some(o) if at <= o.cancel_to && matches!(req, Req::Call(..) | Req::Stream(..)) => {
                drop(g);
                return s.respond(c, Some(id), Err(after_refusal()));
            }
            Some(o) if o.inbox.len() >= CALLS_BOUND => {
                o.cancel_to = last;
                Some((
                    ErrorCode::Busy,
                    format!("has {CALLS_BOUND} calls waiting; read the answers first"),
                ))
            }
            Some(o) => {
                o.closing = matches!(req, Req::Close(_));
                o.inbox.push_back(req);
                None
            }
        }
    };
    match refused {
        None => s.sessions.notify_all(),
        Some((code, why)) => {
            let mut e = ApiError::new(code, format!("{method}: session {sid} {why}"));
            if code == ErrorCode::State {
                e.summary = Some(s.quick_summary());
            }
            s.respond(c, Some(id), Err(e));
        }
    }
}

/// The host `c` has answered its command `id`, or works on it: one before it
/// that was broken off is over.
fn goes_on(s: &Shared, c: ClientId, id: u64) {
    let owed = {
        let mut g = s.sessions.lock();
        g.owed.remove(&c).inspect(|&owed| {
            if id < owed.id {
                g.owed.insert(c, owed);
            }
        })
    };
    let Some(owed) = owed.map(|o| o.id).filter(|o| *o < id) else {
        return;
    };
    let plugin = {
        let hosts = lock(&s.hosts);
        let mut all = hosts.attached.iter();
        all.find(|(_, a)| a.client == c).map(|(n, _)| n.clone())
    };
    s.event(
        Level::Warn,
        format!(
            "plugin {}: it never answered the command of session {owed}, which was broken off; what it asked for since then was refused. A program answers every ext.invoke",
            plugin.unwrap_or_default()
        ),
    );
}

/// Whether `r` answers the command that runs on the host `c`, once: only
/// such an answer goes on to the intake.
fn answers(s: &Shared, c: ClientId, r: &Response) -> bool {
    if let Some(id) = r.id {
        goes_on(s, c, id);
    }
    let mut g = s.sessions.lock();
    let Some(o) = g.open.as_mut().filter(|o| {
        o.owner == c && o.command && Some(o.id) == r.id && !o.returning && o.broken.is_none()
    }) else {
        return false;
    };
    o.returning = true;
    true
}

/// A host's answer to an `ext.invoke` (on the intake thread, so that it
/// stays behind the calls the host sent before it). One that belongs to no
/// open session is a cancelled command's: ignored.
pub(super) fn returned(s: &Shared, c: ClientId, r: Response) {
    {
        let mut g = s.sessions.lock();
        let Some(o) = g.open.as_mut().filter(|o| {
            o.owner == c && o.command && Some(o.id) == r.id && !o.closing && o.broken.is_none()
        }) else {
            return;
        };
        let r = match r.into_result() {
            Err(e) => Err(e.message),
            Ok(Value::Null) => Ok(Vec::new()),
            Ok(v) => serde_json::from_value::<ExtInvokeResult>(v)
                .map(|r| r.output)
                .map_err(|e| format!("its host's answer is not understood: {e}")),
        };
        o.closing = true;
        o.inbox.push_back(Req::Returned(r));
    }
    s.sessions.notify_all();
}

/// End the open session `which` selects, from any daemon thread: its calls
/// are answered `cancelled`, its host is told, and the command thread stops
/// what it queued.
pub(super) fn end(s: &Shared, which: impl Fn(u64, ClientId) -> bool, why: &str) {
    let told;
    let (id, owner, current, waiting) = {
        let mut g = s.sessions.lock();
        let Some(o) = g
            .open
            .as_mut()
            .filter(|o| which(o.id, o.owner) && o.broken.is_none())
        else {
            return;
        };
        o.broken = Some(why.to_string());
        let current = o.current.take();
        let mut waiting: Vec<Option<u64>> = current.iter().map(|c| Some(c.id)).collect();
        waiting.extend(o.inbox.drain(..).filter_map(|r| match r {
            Req::Call(id, _) | Req::Close(id) | Req::Stream(id, _) => Some(Some(id)),
            Req::Refused(id, _) => Some(id),
            Req::Returned(_) => None,
        }));
        waiting.extend(o.close.take().map(Some));
        if let Some(c) = &o.stream {
            stream::end(c);
        }
        let still = o.still.is_some();
        let end = (o.id, o.owner, current, waiting);
        if still && !o.returning {
            let owed = Owed {
                id: end.0,
                since: s.clock.now(),
                told: false,
            };
            g.owed.insert(end.1, owed);
        }
        // Whoever ran the command says so.
        told = still;
        end
    };
    s.sessions.notify_all();
    if !told {
        s.event(Level::Warn, format!("session {id} ended: {why}"));
    }
    let e = ApiError::new(ErrorCode::Cancelled, format!("session {id} ended: {why}"));
    if let Some(c) = current.filter(|c| c.logged) {
        console_entry(s, owner, c.text, Vec::new(), Some(e.clone()));
    }
    for r in waiting {
        s.respond(owner, r, Err(e.clone()));
    }
    let hosts = lock(&s.hosts);
    if let Some(a) = hosts.attached.values().find(|a| a.client == owner) {
        let p = ExtCancelParams {
            session: id,
            reason: why.to_string(),
        };
        push(&a.out, HostMessage::Text(ToHost::Cancel(p).to_line()));
    }
}

/// A client (or host) has left, `why`: its session is broken off, unless
/// it had ended it itself (`session.close`, or its answer to the command).
/// On the intake thread, so behind everything it sent.
pub(super) fn client_left(s: &Shared, c: ClientId, why: &str) {
    let drives = {
        let g = s.sessions.lock();
        let o = g.open.as_ref();
        o.is_some_and(|o| o.owner == c && !o.closing)
    };
    if drives {
        s.session_gone.store(c.0, Ordering::SeqCst);
        end(s, |_, o| o == c, why);
    }
    s.sessions.lock().owed.remove(&c);
}

/// Why the session of a client whose connection closed ends.
pub(super) const LEFT: &str = "its client left";

/// The open session, as `driver.reg.*` asks for `c`.
pub(super) enum SessionUse {
    /// None is open.
    None,
    /// Another client's.
    Other,
    /// Its own, with a call that runs or waits.
    Busy,
    /// Its own, opened with `session.open`.
    Own,
    /// Its own, of a plugin command that runs.
    Command,
}

pub(super) fn session_use(s: &Shared, c: ClientId) -> SessionUse {
    match &s.sessions.lock().open {
        None => SessionUse::None,
        Some(o) if o.owner != c || o.broken.is_some() => SessionUse::Other,
        Some(o) if o.current.is_some() || !o.inbox.is_empty() => SessionUse::Busy,
        Some(o) if o.command => SessionUse::Command,
        Some(_) => SessionUse::Own,
    }
}

/// Whether `c` owns the open session.
pub(super) fn owns(s: &Shared, c: ClientId) -> bool {
    s.sessions
        .lock()
        .open
        .as_ref()
        .is_some_and(|o| o.owner == c)
}

/// When the open session began, if it is `c`'s.
fn begun(s: &Shared, c: ClientId) -> Option<Instant> {
    let g = s.sessions.lock();
    g.open.as_ref().filter(|o| o.owner == c).map(|o| o.begun)
}

/// The refusal of a queued `call` of a host whose own session is open: it
/// would wait for the end of that session, and the session for the host,
/// which waits for the answer. Asked by the intake, once more under the
/// queue lock: [`give_back`] takes what was queued before the session.
pub(super) fn waits_for_itself(s: &Shared, c: ClientId, call: &Call) -> Option<ApiError> {
    let g = s.sessions.lock();
    // One that is ending no longer needs its host.
    let o = g
        .open
        .as_ref()
        .filter(|o| o.host && o.owner == c && o.broken.is_none() && !o.closing)?;
    let what = if o.command {
        "runs a command"
    } else {
        "has a session open"
    };
    Some(ApiError::new(
        ErrorCode::Busy,
        format!(
            "{}: this plugin {what}, and the call would wait for its end: use session.call, or call it afterwards",
            call.method()
        ),
    ))
}

/// The refusal of a `call` of the host `c` while its command beside the
/// motion runs: the host has one thread, so what it asks for then is the
/// command's. It may read, stop the machine and set the controls of its stages
/// and the fields of its object. Once the command was broken off, only the
/// first two ([`given_up`]).
fn kept_still(s: &Shared, c: ClientId, call: &Call) -> Option<ApiError> {
    let sets = matches!(call, Call::StageSet(_) | Call::ExtStateSet(_));
    let reads = matches!(access(call), Access::Free) || matches!(call, Call::ExtDataDir);
    if reads && !sets {
        return None;
    }
    // Only a command that it has taken has a session to call in, and one that
    // was broken off ends nothing.
    if let Call::SessionCall(p) = call {
        let runs = |o: &Open| o.owner == c && o.id == p.session && o.broken.is_none();
        let taken = s.sessions.lock().open.as_ref().is_some_and(runs);
        if taken {
            goes_on(s, c, p.session);
        }
    }
    {
        // Both under one lock: a command is given up between two looks.
        let g = s.sessions.lock();
        if let Err(why) = given_up(&g, c) {
            let e = format!("{}: {why}", call.method());
            return Some(ApiError::new(ErrorCode::Cancelled, e));
        }
        let runs = |o: &Open| o.owner == c && o.still.is_some() && !o.returning;
        if sets || !g.open.as_ref().is_some_and(runs) {
            return None;
        }
    }
    let (code, what) = match call {
        Call::SessionCall(_) | Call::StreamOpen(_) | Call::StreamClose(_) => {
            (ErrorCode::Forbidden, "it can only read and set controls")
        }
        _ => (ErrorCode::Busy, "call it afterwards"),
    };
    Some(ApiError::new(
        code,
        format!(
            "{}: this plugin runs a command that runs during a job (during-job in plugin.kdl): {what}",
            call.method()
        ),
    ))
}

/// Refuses what the host `c` asks for when its command beside the motion was
/// broken off: the print went on without it, and it is not to take effect
/// later, in this job or another.
fn given_up(g: &Sessions, c: ClientId) -> Result<(), String> {
    match g.owed.get(&c) {
        None => Ok(()),
        Some(Owed { id, .. }) => Err(format!(
            "not done: the command of session {id} was broken off, and the plugin has not answered it yet"
        )),
    }
}

/// [`given_up`], asked right before the host `c` sets a control. One that is
/// let through counts for its command.
fn may_set(s: &Shared, c: ClientId) -> Result<(), String> {
    let mut g = s.sessions.lock();
    given_up(&g, c)?;
    if let Some(o) = g.open.as_mut().filter(|o| o.owner == c) {
        o.acted = true;
    }
    Ok(())
}

/// Whether the controls that the host `c` sets now hold from the first move
/// queued after them ([`Still::in_order`]).
fn in_order(s: &Shared, c: ClientId) -> bool {
    let g = s.sessions.lock();
    let o = g
        .open
        .as_ref()
        .filter(|o| o.owner == c && o.broken.is_none());
    o.and_then(|o| o.still).is_some_and(|b| b.in_order)
}

/// The session of the host `c` has begun: what it had queued before would
/// wait for the session's end ([`waits_for_itself`]) and is answered `busy`.
/// On the command thread, without a lock.
fn give_back(s: &Shared, c: ClientId) {
    let mine: Vec<Queued> = {
        let mut q = s.queue.lock();
        let (mine, rest) = std::mem::take(&mut q.items)
            .into_iter()
            .partition::<Vec<_>, _>(|i| i.client == c);
        q.items = rest.into();
        mine
    };
    if mine.is_empty() {
        return;
    }
    let why = "not run: this plugin's session began first, and the call would wait for its end; try again afterwards";
    answer_dropped(s, &mine, ErrorCode::Busy, why);
    s.kick();
}

/// The open session, held by the command thread that runs it; dropped, it
/// is over.
struct Held {
    s: Arc<Shared>,
    id: u64,
    /// The host that drives it, if one does.
    host: Option<Arc<Monitor<Out>>>,
    /// The handle of what the operation that runs queues.
    moves: Option<u64>,
    /// The thread of its last stream.
    stream: Option<Joiner<()>>,
}

impl Held {
    /// The session `id`, begun by this thread.
    fn new(s: Arc<Shared>, id: u64, host: Option<Arc<Monitor<Out>>>) -> Held {
        s.queue.lock().session_quiet = true;
        Held {
            s,
            id,
            host,
            moves: None,
            stream: None,
        }
    }

    /// Answer a refused call, and `cancelled` every call received before
    /// that answer.
    fn refuse(&self, id: Option<u64>, e: ApiError) {
        let last = received(&self.s);
        let Some((owner, calls)) = self.with(|o| {
            o.cancel_to = last;
            let mut calls = Vec::new();
            o.inbox.retain(|r| {
                calls.extend(match r {
                    Req::Call(id, _) | Req::Stream(id, _) => Some(Some(*id)),
                    Req::Refused(id, _) => Some(*id),
                    Req::Close(_) | Req::Returned(_) => return true,
                });
                false
            });
            (o.owner, calls)
        }) else {
            return;
        };
        self.s.respond(owner, id, Err(e));
        for id in calls {
            self.s.respond(owner, id, Err(after_refusal()));
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Open) -> R) -> Option<R> {
        let mut g = self.s.sessions.lock();
        g.open.as_mut().filter(|o| o.id == self.id).map(f)
    }
}

impl PluginSession for Held {
    fn next(&mut self, wait: Duration) -> Option<SessionNext> {
        let req = self
            .s
            .sessions
            .wait_timeout(wait, |g| {
                let o = g.open.as_mut()?;
                if o.broken.is_some() {
                    return Some(None);
                }
                let req = o.inbox.pop_front()?;
                match &req {
                    Req::Call(id, op) => {
                        let (current, is_move) = Current::new(*id, op);
                        o.current = Some(current);
                        o.moves += u64::from(is_move);
                        o.other_calls += u64::from(!is_move);
                    }
                    Req::Close(id) => o.close = Some(*id),
                    Req::Refused(..) | Req::Returned(_) | Req::Stream(..) => {}
                }
                Some(Some(req))
            })
            .flatten()?;
        Some(match req {
            Req::Call(_, op) => {
                self.moves = self.s.machine().map(|m| m.moves_begin());
                SessionNext::Op(op)
            }
            Req::Close(_) => SessionNext::Done(Ok(Vec::new())),
            Req::Returned(r) => SessionNext::Done(r),
            Req::Refused(id, e) => {
                self.refuse(id, e);
                return None;
            }
            Req::Stream(id, call) => {
                self.stream_call(id, call);
                return None;
            }
        })
    }

    fn heard(&mut self) -> bool {
        let timer = self
            .host
            .as_ref()
            .is_some_and(|out| out.lock().until.is_some());
        self.with(|o| std::mem::take(&mut o.heard)) == Some(true) || timer
    }

    fn acted(&self) -> bool {
        self.with(|o| o.acted) == Some(true)
    }

    fn answer(&mut self, m: &Machine, r: Result<Vec<String>, String>) {
        let ok = r.is_ok();
        let moves = self.moves.take().filter(|id| m.moves_end(*id, ok));
        let Some((owner, Some(c))) = self.with(|o| (o.owner, o.current.take())) else {
            return;
        };
        let state = m.state();
        let entry = |output, error| console_entry(&self.s, owner, c.text.clone(), output, error);
        let e = match r {
            Ok(output) => {
                if c.logged {
                    entry(output.clone(), None);
                }
                let r = SessionCallResult {
                    output,
                    machine: state.to_string(),
                    moves,
                };
                return self.s.respond(owner, Some(c.id), to_value(&r));
            }
            Err(e) if matches!(state, State::Faulted(_)) => ApiError::new(ErrorCode::Fault, e),
            Err(e) => ApiError::new(ErrorCode::Refused, e),
        };
        entry(Vec::new(), Some(e.clone()));
        self.refuse(Some(c.id), e);
    }

    fn alive(&self) -> Result<(), String> {
        match self.with(|o| o.broken.clone()) {
            Some(None) => Ok(()),
            Some(Some(why)) => Err(why),
            None => Err("the session is not open".into()),
        }
    }

    fn blocking(&mut self, on: bool) -> Result<(), String> {
        // Under the lock `machine.abort` marks the command with: an abort
        // is either seen here or raises the machine's flag.
        let mut q = self.s.queue.lock();
        if on && q.aborted {
            return Err(ABORTED.into());
        }
        q.session_quiet = !on;
        Ok(())
    }

    fn end(&mut self, why: &str) {
        let me = self.id;
        end(&self.s, |id, _| id == me, why);
    }

    fn beside(&self) -> BTreeMap<String, Beside> {
        self.with(|o| o.beside.clone()).unwrap_or_default()
    }

    fn others(&self) -> BTreeMap<String, Instant> {
        self.with(|o| o.others.clone()).unwrap_or_default()
    }

    fn note(&self, text: &str) {
        self.s
            .event(Level::Warn, format!("session {}: {text}", self.id));
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // A panic of the command thread, or a job ended by one: the calls
        // are answered as for any broken session.
        if self.with(|o| !o.closing && o.broken.is_none()) == Some(true) {
            self.end("its command ended");
        }
        if let (Some(id), Some(m)) = (self.moves.take(), self.s.machine()) {
            m.moves_end(id, false);
        }
        // Before the next command, which may move.
        self.stream_over();
        let over = {
            let mut g = self.s.sessions.lock();
            let over = g.open.take_if(|o| o.id == self.id);
            if let Some(o) = &over {
                let why = o.broken.clone();
                g.ended = Some((self.id, why.unwrap_or_else(|| "it was closed".into())));
            }
            over
        };
        if let Some(o) = over.filter(|o| o.still.is_none()) {
            self.s.event(
                Level::Info,
                format!(
                    "session {} over: {} moves, {} other calls",
                    o.id, o.moves, o.other_calls
                ),
            );
        }
        self.s.queue.lock().session_quiet = false;
    }
}

impl CommandThread {
    /// `session.open`: this thread is the session's until it ends.
    pub(super) fn session(&mut self, m: &Machine, client: ClientId, id: u64) {
        let s = self.s.clone();
        // As before a plugin's command: nothing queued earlier is lost with
        // the session. Every command ends at rest, so this does not wait.
        if let Err(e) = m.wait_idle() {
            let e = ApiError::new(ErrorCode::Refused, format!("session.open: {e}"));
            return s.respond(client, Some(id), Err(e));
        }
        let host = lock(&s.hosts)
            .attached
            .values()
            .find(|a| a.client == client)
            .map(|a| a.out.clone());
        let is_host = host.is_some();
        let now = s.clock.now();
        let begun = s.sessions.lock().begin(now, client, is_host, false, None);
        let mut h = match begun {
            Ok(n) => Held::new(s.clone(), n, host),
            Err(e) => {
                let e = ApiError::new(ErrorCode::Refused, format!("session.open: {e}"));
                return s.respond(client, Some(id), Err(e));
            }
        };
        s.event(
            Level::Info,
            format!("session {} opened by client {}", h.id, client.0),
        );
        s.respond_ok(client, id, &SessionOpenResult { session: h.id });
        if is_host {
            give_back(&s, client);
        }
        // Answered, but it runs on (`heater.off_all`'s idle rule, the
        // extrusion-minimum rule of `heater.set_target`).
        *lock(&s.running_req) = Some((std::thread::current().id(), client, id));
        // Left before the session was open: `disconnect` did not see it.
        if s.sink(client).is_none() {
            client_left(&s, client, LEFT);
        }
        self.it.macro_check = Some(self.stop_check());
        let r = self.it.run_session(m, &mut h);
        self.end_console_abort(m);
        let close = h.with(|o| o.close.take()).flatten();
        drop(h);
        s.refresh(true, Some(client));
        if let Some(close) = close {
            let r = match r {
                Ok(output) => to_value(&OutputResult {
                    output,
                    machine: m.state().to_string(),
                }),
                Err(e) if matches!(m.state(), State::Faulted(_)) => {
                    Err(ApiError::new(ErrorCode::Fault, e))
                }
                Err(e) => Err(ApiError::new(ErrorCode::Refused, e)),
            };
            s.respond(client, Some(close), r);
        }
    }

    /// After a `config.reload`: hosts whose plugin changed or is gone end.
    pub(super) fn reload_plugins(&self, new: &PrinterConfig) {
        *lock(&self.s.plugins) = new.plugins.clone();
        supervise_all(&self.s, &new.plugins);
        for a in lock(&self.s.hosts).attached.values() {
            if !new.plugins.iter().any(|p| p.same(&a.config)) {
                close(&a.out, "its config changed");
            }
        }
    }
}

/// `motion.position`, on the actions thread (it waits for the machine
/// lock).
pub(super) fn position(s: &Shared) -> Result<Value, ApiError> {
    let m = s
        .machine()
        .ok_or_else(|| ApiError::state(s.quick_summary(), "motion.position: no machine"))?;
    let live = m.position();
    let q = m.queued_pose().map_err(|e| {
        let mut e = machine_error(&m, &e);
        e.message = format!("motion.position: {}", e.message);
        e
    })?;
    let at = |i: usize| live.homed[i].then_some(q[i]);
    to_value(&MotionPositionResult {
        queued: QueuedPosition {
            x: at(0),
            y: at(1),
            z: at(2),
            e: q[3],
        },
        live: objects::Axes3Opt {
            x: live.toolhead[0],
            y: live.toolhead[1],
            z: live.toolhead[2],
        },
    })
}

/// A print time: `at` on the daemon's clock, which began at `t0`.
fn seconds(t0: Instant, at: Instant) -> f64 {
    match at.checked_duration_since(t0) {
        Some(d) => d.as_secs_f64(),
        None => -(t0 - at).as_secs_f64(),
    }
}

/// `motion.moves`, on the actions thread.
pub(super) fn moves(s: &Shared, p: &MotionMovesParams) -> Result<Value, ApiError> {
    let refuse = |m: String| ApiError::new(ErrorCode::Refused, format!("motion.moves: {m}"));
    if p.moves.len() > MOVES_MAX {
        return Err(refuse(format!("at most {MOVES_MAX} at once")));
    }
    let m = s
        .machine()
        .ok_or_else(|| ApiError::state(s.quick_summary(), "motion.moves: no machine"))?;
    let t = |at: Instant| seconds(s.t0, at);
    let moves = p.moves.iter().map(|id| {
        let v = m
            .moves_times(*id)
            .ok_or_else(|| refuse(format!("no move {id}, or one long past")))?;
        Ok(v.map(|v| MoveTimes {
            start: v.start.map(t),
            end: v.end.map(t),
            cruise: v.cruise.map(|c| CruiseTimes {
                start: t(c.start),
                end: t(c.end),
                speed: c.speed,
                position: c.pose,
                motors: c
                    .motors
                    .into_iter()
                    .map(|m| {
                        let c = CruiseMotor {
                            usteps: m.usteps,
                            speed: m.speed,
                            reference_epoch: m.reference_epoch,
                        };
                        (m.stepper, c)
                    })
                    .collect(),
            }),
            cut_short: v.cut_short,
        }))
    });
    to_value(&MotionMovesResult {
        moves: moves.collect::<Result<_, ApiError>>()?,
    })
}

/// `motion.history`, on the actions thread.
pub(super) fn history(s: &Shared, p: &MotionHistoryParams) -> Result<Value, ApiError> {
    let refuse = |m: String| ApiError::new(ErrorCode::Refused, format!("motion.history: {m}"));
    if p.times.len() > HISTORY_MAX {
        return Err(refuse(format!("at most {HISTORY_MAX} at once")));
    }
    let m = s
        .machine()
        .ok_or_else(|| ApiError::state(s.quick_summary(), "motion.history: no machine"))?;
    let times = p.times.iter().map(|&t| {
        // Before the daemon's clock began there was no machine either.
        let d = Duration::try_from_secs_f64(t.max(0.0));
        let at = d.ok().and_then(|d| s.t0.checked_add(d));
        at.filter(|_| t.is_finite())
            .ok_or_else(|| refuse(format!("{t} is no time")))
    });
    let times = times.collect::<Result<Vec<_>, _>>()?;
    let positions = m.positions_at(&times).into_iter().map(|p| match p {
        Ok(p) => Past::At(PastPosition {
            position: p.toolhead,
            usteps: p.motors.iter().map(|m| m.usteps).collect(),
            reference_epochs: p.motors.iter().map(|m| m.reference_epoch).collect(),
        }),
        Err(why) => Past::Missing {
            missing: match why {
                kiseki_machine::NoPosition::Old => Missing::Old,
                kiseki_machine::NoPosition::Pending => Missing::Pending,
                kiseki_machine::NoPosition::Gap => Missing::Gap,
            },
        },
    });
    let positions = positions.collect();
    let steppers = m.config().steppers.iter().map(|s| s.name.clone()).collect();
    to_value(&MotionHistoryResult {
        steppers,
        positions,
    })
}

// -------------------------------------------------------------------- hosts

/// The attached hosts ([`Shared::hosts`]).
#[derive(Default)]
pub(super) struct Hosts {
    /// By plugin, after its `ext.hello`.
    attached: BTreeMap<String, Attached>,
    /// Every bridge of [`DaemonHandle::attach_host`].
    bridges: Vec<(Arc<Monitor<Out>>, Joiner<()>)>,
    /// The hosts the daemon runs, by plugin.
    supervised: BTreeMap<String, host::Supervised>,
    /// Supervisors that were told to stop, until they have, by plugin.
    leaving: Vec<(String, Joiner<()>)>,
}

struct Attached {
    client: ClientId,
    config: PluginConfig,
    out: Arc<Monitor<Out>>,
    io: Arc<dyn HostIo>,
}

/// What a bridge is to do, and what it knows of its host.
#[derive(Default)]
struct Out {
    items: VecDeque<HostMessage>,
    /// Batches of a stream: sent only when `items` is empty.
    lane: stream::Lane,
    /// Messages sent so far.
    sent: u64,
    /// The messages it has not yielded after yet: the number of each and
    /// when it was sent. It works for as long as the first one stays.
    unread: VecDeque<(u64, Instant)>,
    /// Wants a tick at this time.
    until: Option<(Instant, f64)>,
    /// `until` changed: the bridge looks at its deadline again.
    changed: bool,
    /// The bridge is to end.
    closed: Option<String>,
    /// It is to end because its host hangs.
    hung: bool,
}

/// How a bridge ended.
struct End {
    why: String,
    /// The host hangs: it is not asked to go.
    hung: bool,
}

fn push(out: &Monitor<Out>, message: HostMessage) {
    {
        let mut g = out.lock();
        if g.items.len() >= HOST_BOUND {
            g.closed
                .get_or_insert_with(|| "it does not read its messages".into());
        } else {
            g.items.push_back(message);
        }
    }
    out.notify_all();
}

fn close(out: &Monitor<Out>, why: &str) {
    out.lock().closed.get_or_insert_with(|| why.into());
    out.notify_all();
}

/// At shutdown, once nothing runs: every bridge ends.
pub(super) fn close_hosts(s: &Shared) {
    let bridges = std::mem::take(&mut lock(&s.hosts).bridges);
    for (out, _) in &bridges {
        close(out, "the daemon is shutting down");
    }
    for (_, j) in bridges {
        let _ = join_within(&s.clock, j, SHUTDOWN_JOIN_MAX);
    }
    host::stop_supervised(s);
}

/// In a virtual world nothing reads a host that has yielded, so the
/// publisher looks whether its process still lives. A host whose work is in
/// step with the daemon exits only before it yields, so what this finds (a
/// process that was killed) is in no run that is to repeat.
pub(super) fn look_for_the_dead(s: &Shared) {
    if s.clock.is_virtual() {
        for a in lock(&s.hosts).attached.values() {
            if a.io.exited() {
                close(&a.out, "it exited");
            }
        }
    }
}

/// The host's messages from the daemon core.
struct HostSink(Arc<Monitor<Out>>);

impl Sink for HostSink {
    fn send(&self, m: &Arc<ServerMessage>) {
        // `ext.hello`'s answer says what a host needs.
        if !matches!(**m, ServerMessage::Hello(_)) {
            push(&self.0, HostMessage::Text(m.to_line()));
        }
    }
}

/// What a plugin may call.
#[derive(Debug, PartialEq)]
enum Access {
    Free,
    Needs(Need),
    Never,
}

/// Words of [`Need`] as [`ACCESS`] writes them.
const FREE: &str = "";
const NEVER: &str = "never";

/// What each method needs, in the order of [`METHODS`]: reads and the
/// emergency stop are free; what sets up the daemon, clears a fault or
/// changes files is no plugin's. A method that is not listed is refused.
const ACCESS: [(&str, &str); METHODS.len()] = [
    ("state.get", FREE),
    ("subscribe", FREE),
    ("unsubscribe", FREE),
    ("files.list", FREE),
    ("gcode.run", "motion"),
    ("machine.home", "motion"),
    ("machine.enable", "motion"),
    ("machine.disable", "motion"),
    ("machine.recover", NEVER),
    ("session.reconnect", NEVER),
    ("job.start", "motion"),
    ("job.pause", "motion"),
    ("job.resume", "motion"),
    ("job.cancel", "motion"),
    ("job.objects", FREE),
    ("job.exclude_object", "motion"),
    ("estop", FREE),
    ("config.reload", NEVER),
    ("machine.abort", "motion"),
    ("machine.skip_dwell", "motion"),
    ("queue.clear", "motion"),
    ("log.get", FREE),
    ("files.delete", NEVER),
    ("eddy.status", "motion"),
    ("eddy.start", "motion"),
    ("eddy.accept", "motion"),
    ("eddy.abort", "motion"),
    ("eddy.sensitivity", "motion"),
    ("eddy.sensitivity_apply", "motion"),
    ("eddy.offset_apply", "motion"),
    ("machine.force_move", "motion"),
    ("gcode.batch", "motion"),
    ("machine.endstops", FREE),
    ("heater.calibrate", "motion"),
    ("heater.last", FREE),
    ("heater.apply", "motion"),
    ("probe.at", "motion"),
    ("mesh.get", FREE),
    ("macros.list", FREE),
    ("gcode_offset.set", "motion"),
    ("gcode_offset.adjust", "motion"),
    ("factors.set", "motion"),
    ("objects.list", FREE),
    ("objects.schema", FREE),
    ("objects.get", FREE),
    ("objects.subscribe", FREE),
    ("objects.unsubscribe", FREE),
    ("resonance.check", FREE),
    ("resonance.measure", "excite"),
    ("resonance.last", FREE),
    ("resonance.data", "stream:accel"),
    ("resonance.apply", "motion"),
    ("machine.jog", "motion"),
    ("heater.set_target", "motion"),
    ("heater.off_all", "motion"),
    ("fan.set", "motion"),
    ("accel.record", "stream:accel"),
    ("accel.data", "stream:accel"),
    ("session.open", "motion"),
    ("session.call", "motion"),
    ("session.close", "motion"),
    ("motion.position", FREE),
    ("ext.restart", NEVER),
    ("driver.reg.read", "driver-registers"),
    ("driver.reg.write", "driver-write"),
    ("stage.configure", "stage"),
    ("stage.clear", "stage"),
    ("stage.set", "stage"),
    ("motion.moves", FREE),
    ("motion.history", FREE),
    ("stream.open", "stream:accel"),
    ("stream.close", "stream:accel"),
    ("ext.data_dir", "files"),
    ("ext.state.set", FREE),
];

fn access(call: &Call) -> Access {
    let method = call.method();
    match ACCESS.iter().find(|(m, _)| *m == method).map(|(_, w)| *w) {
        Some(FREE) => Access::Free,
        Some(w) => Need::parse(w).map_or(Access::Never, Access::Needs),
        None => Access::Never,
    }
}

/// What a line of G-code needs beside `motion` (`Free`: nothing): what a
/// method of its own would need. The command's name decides, not whether
/// the line parses: a macro that overrides the command may take what the
/// command does not. A macro of the printer config is its owner's: not
/// looked into.
fn line_access(renamed: &Macros, line: &str) -> Access {
    match kiseki_gcode::plugin::builtin_name(renamed, line).as_deref() {
        Some("SET_TMC_FIELD") => Access::Needs(Need::DriverWrite),
        Some("STALLGUARD_TUNE") => Access::Needs(Need::DriverRegisters),
        // Saves its result for the printer.
        Some("LOAD_CELL_CALIBRATE_DELAY") => Access::Needs(Need::Overlay),
        // `machine.recover`.
        Some("M999") => Access::Never,
        _ => Access::Free,
    }
}

fn json(v: &PluginValue) -> Value {
    match v {
        PluginValue::Bool(b) => (*b).into(),
        PluginValue::Str(t) => t.as_str().into(),
        PluginValue::Number(n) => {
            let x = n.to_f64();
            // A whole number as one (exact below 2^53).
            if x.fract() == 0.0 && x.abs() < 9e15 {
                (x as i64).into()
            } else {
                x.into()
            }
        }
    }
}

/// The command thread's way to the hosts.
struct ExtHosts(std::sync::Weak<Shared>);

pub(super) fn plugin_host(s: &Arc<Shared>) -> PluginHostRef {
    PluginHostRef(Arc::new(ExtHosts(Arc::downgrade(s))))
}

fn not_running(s: &Shared, plugin: &str) -> String {
    use kiseki_api::ext::HostStatus;
    let states = lock(&s.host_states);
    let why = match states.get(plugin).map(|h| (h.state, &h.last_error)) {
        Some((HostStatus::Starting, _)) => " yet: it is starting".into(),
        Some((HostStatus::Restarting, Some(e))) => format!(" now, it is started again soon: {e}"),
        Some((HostStatus::Failed, Some(e))) => format!(": {e}"),
        _ => String::new(),
    };
    format!("plugin {plugin} is not running{why}")
}

/// Whether `plugin` has a host, as the refusal it would get.
pub(super) fn running(s: &Shared, plugin: &str) -> Result<(), String> {
    match lock(&s.hosts).attached.get(plugin) {
        Some(a) if a.out.lock().closed.is_none() => Ok(()),
        _ => Err(not_running(s, plugin)),
    }
}

/// Whether `plugin` has no host yet but is about to: its supervisor starts
/// one, for the first time, on request or for a changed config.
fn starting(s: &Shared, plugin: &str) -> bool {
    use kiseki_api::ext::HostStatus;
    let hosts = lock(&s.hosts);
    let live = hosts.attached.get(plugin);
    if live.is_some_and(|a| a.out.lock().closed.is_none()) {
        return false;
    }
    let Some(sup) = hosts.supervised.get(plugin) else {
        return false;
    };
    let state = lock(&s.host_states).get(plugin).map(|h| h.state);
    sup.restarting()
        || hosts.leaving.iter().any(|(n, _)| n == plugin)
        || !matches!(state, Some(HostStatus::Restarting | HostStatus::Failed))
}

/// Wait for the host of `plugin` if it is starting, `most` ([`START_WAIT`]):
/// a command right after the daemon's start or a reload finds it. An error:
/// the caller's command was stopped meanwhile. On the command thread,
/// without a lock.
pub(super) fn await_start(s: &Shared, plugin: &str, most: Option<Duration>) -> Result<(), String> {
    let until = s.clock.now() + most.unwrap_or(START_WAIT);
    while starting(s, plugin) && s.clock.now() < until {
        if s.queue.lock().aborted {
            return Err(ABORTED.into());
        }
        let stopped = {
            let l = lock(&s.live);
            l.latched || l.job.as_ref().is_some_and(JobHandle::is_cancelled)
        };
        if stopped || s.stopping.load(Ordering::SeqCst) {
            return Err("stopped while its plugin was starting".into());
        }
        s.clock.sleep(START_LOOK);
    }
    Ok(())
}

impl PluginHost for ExtHosts {
    fn invoke(&self, call: PluginCall) -> Result<Box<dyn PluginSession>, String> {
        let s = self.0.upgrade().ok_or("the daemon has ended")?;
        await_start(&s, &call.plugin, call.still.and_then(|b| b.wait))?;
        // Held over both steps: a host that goes meanwhile ends the session.
        let hosts = lock(&s.hosts);
        let a = hosts
            .attached
            .get(&call.plugin)
            // One that is on its way out takes nothing new.
            .filter(|a| a.out.lock().closed.is_none())
            .ok_or_else(|| not_running(&s, &call.plugin))?;
        // The line came from the host itself, which waits for its answer.
        if s.sessions.lock().open.is_none()
            && lock(&s.running_req).is_some_and(|(_, c, _)| c == a.client)
        {
            return Err(format!(
                "plugin {} waits for this very call and cannot serve it",
                call.plugin
            ));
        }
        let client = a.client;
        let now = s.clock.now();
        let h = {
            let mut g = s.sessions.lock();
            // Outside a job it waits its turn, as any command does.
            let waits = call.still.is_none_or(|b| b.wait.is_none());
            if !waits && let Some(o) = g.owed.get_mut(&client) {
                // It cannot show in a job that it has gone on: a job does not
                // call it, or each call could cost the print a wait.
                let tell = !o.told && now.saturating_duration_since(o.since) >= OWED_LONG;
                o.told |= tell;
                let id = o.id;
                drop(g);
                if tell {
                    s.event(
                        Level::Warn,
                        format!(
                            "plugin {}: it has not answered the command of session {id}, which was broken off, so its commands that run during a print are skipped in this print and the next ones. To end this, call one of its commands while nothing prints, or restart it (ext.restart)",
                            call.plugin
                        ),
                    );
                }
                return Err(format!(
                    "plugin {} still works on a command that was broken off",
                    call.plugin
                ));
            }
            g.begin(now, client, true, true, call.still)?
        };
        let p = ExtInvokeParams {
            command: call.command,
            params: call
                .params
                .iter()
                .map(|(n, v)| (n.clone(), json(v)))
                .collect(),
            session: h,
        };
        // One command per session: its number is the request's id.
        push(&a.out, HostMessage::Text(ToHost::Invoke(h, p).to_line()));
        let out = a.out.clone();
        drop(hosts);
        let held = Held::new(s.clone(), h, Some(out));
        give_back(&s, client);
        Ok(Box::new(held))
    }

    fn warn(&self, text: &str) {
        if let Some(s) = self.0.upgrade() {
            s.event(Level::Warn, text);
        }
    }
}

/// What a message of the host means for the bridge.
enum Got {
    Nothing,
    Yield(ExtYieldParams),
    End(String),
}

struct Bridge {
    s: Arc<Shared>,
    io: Arc<dyn HostIo>,
    limits: HostLimits,
    out: Arc<Monitor<Out>>,
    /// The plugin and its client, after `ext.hello`.
    me: Mutex<Option<(PluginConfig, ClientId)>>,
    /// The plugin whose process this is, if the daemon runs it.
    process_of: Option<String>,
    budget: Mutex<host::LogBudget>,
    /// A `stage.configure` whose bytes are the next message.
    awaits: Mutex<Option<(u64, Call)>>,
}

/// Serve a host's connection on this thread until either side ends; closed
/// when it returns. `process_of`: the plugin whose process it is.
fn run_bridge(
    s: &Arc<Shared>,
    io: Arc<dyn HostIo>,
    limits: HostLimits,
    out: Arc<Monitor<Out>>,
    process_of: Option<String>,
) -> End {
    let now = s.clock.now();
    out.lock().unread.push_back((0, now));
    let b = Bridge {
        s: s.clone(),
        io,
        limits,
        out: out.clone(),
        me: Mutex::new(None),
        process_of,
        budget: Mutex::new(host::LogBudget::new(now)),
        awaits: Mutex::default(),
    };
    let why = Arc::new(b).run();
    let hung = out.lock().hung;
    End { why, hung }
}

impl DaemonHandle {
    /// Take a host's connection: a bridge serves it until either side
    /// ends. The host speaks first (`ext.hello`). In a virtual world the
    /// caller is one of its participants.
    pub fn attach_host(&self, io: Arc<dyn HostIo>, limits: HostLimits) -> std::io::Result<()> {
        let s = &self.shared;
        let out = Arc::new(Monitor::new(&s.clock, Out::default()));
        let mut hosts = lock(&s.hosts);
        hosts.bridges.retain(|(_, j)| !j.is_finished());
        if s.stopping.load(Ordering::SeqCst) {
            io.close();
            return Err(std::io::Error::other("the daemon is shutting down"));
        }
        let (sh, o) = (s.clone(), out.clone());
        let j = s.clock.spawn("daemon-ext", move || {
            run_bridge(&sh, io, limits, o, None);
        })?;
        hosts.bridges.push((out, j));
        Ok(())
    }
}

impl Bridge {
    /// Returns why it ended.
    fn run(self: Arc<Self>) -> String {
        // Also when a panic ends the thread: no session outlives its host.
        struct Gone<'a>(&'a Bridge, String);
        impl Drop for Gone<'_> {
            fn drop(&mut self) {
                self.0.gone(&self.1);
            }
        }
        let mut end = Gone(&self, "its bridge failed".into());
        if self.s.clock.is_virtual() {
            end.1 = self.lockstep();
        } else {
            let me = self.clone();
            let reader = self.s.clock.spawn("daemon-ext-read", move || me.read());
            end.1 = match &reader {
                Ok(_) => self.write(),
                Err(e) => format!("no thread to read it: {e}"),
            };
            let why = end.1.clone();
            drop(end);
            if let Ok(j) = reader {
                let _ = join_within(&self.s.clock, j, SHUTDOWN_JOIN_MAX);
            }
            return why;
        }
        end.1.clone()
    }

    /// The host has gone: nothing finds it any more, its session ends.
    fn gone(&self, why: &str) {
        close(&self.out, why);
        self.io.close();
        let stopping = self.s.stopping.load(Ordering::SeqCst);
        let me = lock(&self.me).take();
        let name = match me {
            Some((p, c)) => {
                lock(&self.s.hosts).attached.remove(&p.name);
                lock(&self.s.plugin_values).remove(&p.name);
                lock(&self.s.clients).remove(&c);
                let why = format!("the host of plugin {} ended: {why}", p.name);
                self.daemon().left(c, why);
                format!("plugin {}: its host", p.name)
            }
            None => "an extension host".into(),
        };
        // The supervisor says it, with what comes next.
        if !stopping && self.process_of.is_none() {
            self.s.event(Level::Error, format!("{name} ended: {why}"));
        }
    }

    /// Virtual time: the module documentation.
    // Real time on purpose: the world stands still while the host works.
    #[allow(clippy::disallowed_methods)]
    fn lockstep(&self) -> String {
        loop {
            let mut t0 = Instant::now();
            let y = loop {
                let left = self.limits.in_session.saturating_sub(t0.elapsed());
                match self.io.recv(left) {
                    Err(e) => return lost(&e),
                    Ok(None) => return self.hung(self.limits.in_session),
                    Ok(Some(t)) => {
                        let began = Instant::now();
                        let got = self.message(t);
                        // The daemon's own work is not the host's: checking
                        // a stage takes a second or two.
                        t0 += began.elapsed();
                        match got {
                            Got::End(why) => return why,
                            Got::Yield(y) if y.seen == self.out.lock().sent => break y,
                            _ if left.is_zero() => return self.hung(self.limits.in_session),
                            _ => {}
                        }
                    }
                }
            };
            {
                let until = self.wake(y.until);
                let mut o = self.out.lock();
                o.unread.clear();
                o.lane.read(y.seen);
                o.until = until;
            }
            // What it printed while it worked: whole, at this instant.
            self.log_output();
            if let Err(why) = self.next().and_then(|v| self.send(v)) {
                return why;
            }
        }
    }

    /// A real clock: what is to be sent.
    fn write(&self) -> String {
        loop {
            if let Err(why) = self.next().and_then(|v| self.send(v)) {
                return why;
            }
        }
    }

    /// A real clock: what the host sends, and the watch on a hung one. It
    /// ends with the connection closed, which frees a bridge stuck in a
    /// send.
    fn read(&self) {
        // The session whose wait has been logged.
        let mut told = None;
        loop {
            let client = lock(&self.me).as_ref().map(|(_, c)| *c);
            let begun = client.and_then(|c| begun(&self.s, c));
            let mut waits = false;
            let (left, limit) = {
                let o = self.out.lock();
                if o.closed.is_some() {
                    break;
                }
                let now = self.s.clock.now();
                o.unread.front().map_or((READ_POLL, READ_POLL), |(_, t)| {
                    waits = begun.is_some_and(|b| *t < b && now >= b + self.limits.in_session);
                    let (at, limit) = self.limits.deadline(*t, begun);
                    (at.saturating_duration_since(now), limit)
                })
            };
            if left.is_zero() {
                let why = self.hung(limit);
                close(&self.out, &why);
                break;
            }
            if waits && told != begun {
                told = begun;
                self.still_busy();
            }
            let got = match self.io.recv(left.min(READ_POLL)) {
                Err(e) => Got::End(lost(&e)),
                Ok(None) => Got::Nothing,
                Ok(Some(t)) => self.message(t),
            };
            self.log_output();
            match got {
                Got::Nothing => {}
                Got::End(why) => close(&self.out, &why),
                Got::Yield(y) => {
                    let until = self.wake(y.until);
                    {
                        let mut o = self.out.lock();
                        while o.unread.pop_front_if(|(n, _)| *n <= y.seen).is_some() {}
                        o.lane.read(y.seen);
                        if o.unread.is_empty() && o.items.is_empty() {
                            o.until = until;
                            o.changed = true;
                        }
                    }
                    self.out.notify_all();
                }
            }
        }
        self.io.close();
    }

    fn log_output(&self) {
        if let Some(name) = &self.process_of {
            let lines = lock(&self.budget).pass(self.s.clock.now(), self.io.output());
            host::log_output(&self.s, name, lines);
        }
    }

    /// Say why nothing moves: the session waits for a host that is at work
    /// on something from before it.
    fn still_busy(&self) {
        let Some(name) = lock(&self.me).as_ref().map(|(p, _)| p.name.clone()) else {
            return;
        };
        let s = self.limits.in_session.as_secs_f64();
        let text = format!(
            "plugin {name} is still busy with something else: its command has waited {s} s (an abort ends the wait)"
        );
        self.s.event(Level::Warn, text);
    }

    fn hung(&self, limit: Duration) -> String {
        self.out.lock().hung = true;
        format!("it did not yield within {} s", limit.as_secs_f64())
    }

    /// A yield's `until` on the clock.
    fn wake(&self, until: Option<f64>) -> Option<(Instant, f64)> {
        let t = until.filter(|t| t.is_finite())?;
        let at = Duration::try_from_secs_f64(t.max(0.0)).ok()?;
        let least = self.s.clock.now() + TICK_MIN;
        Some((self.s.t0.checked_add(at)?.max(least), t))
    }

    /// Wait for messages to send: the core's, or a tick that is due; the
    /// error is why the bridge ends.
    fn next(&self) -> Result<Vec<HostMessage>, String> {
        let tick = self.out.lock().until;
        // A tick that is due goes before samples.
        let due = tick.is_some_and(|t| t.0 <= self.s.clock.now() + TICK_MIN);
        let got = self.out.wait_until(tick.map(|t| t.0), |o| {
            if let Some(why) = &o.closed {
                return Some(Err(why.clone()));
            }
            if std::mem::take(&mut o.changed) || !o.items.is_empty() {
                return Some(Ok(o.items.drain(..).collect()));
            }
            // One at a time: what comes meanwhile goes first.
            if due {
                return None;
            }
            o.lane.next().map(|b| Ok(vec![HostMessage::Binary(b)]))
        });
        match (got, tick) {
            (Some(r), _) => r,
            (None, Some((_, t))) => {
                let now = self.s.t_s().max(t);
                let tick = ToHost::Tick(ExtTickParams { now });
                Ok(vec![HostMessage::Text(tick.to_line())])
            }
            (None, None) => Ok(Vec::new()),
        }
    }

    fn send(&self, messages: Vec<HostMessage>) -> Result<(), String> {
        for m in messages {
            {
                let now = self.s.clock.now();
                let mut o = self.out.lock();
                o.sent += 1;
                o.until = None;
                let n = o.sent;
                o.unread.push_back((n, now));
                if let HostMessage::Binary(b) = &m {
                    o.lane.sent(n, b.len());
                }
            }
            self.io.send(&m).map_err(|e| {
                // Closed by the reader: it knows why.
                let closed = self.out.lock().closed.clone();
                closed.unwrap_or_else(|| lost(&e))
            })?;
        }
        Ok(())
    }

    fn message(&self, message: HostMessage) -> Got {
        if message.len() > MAX_HOST_MESSAGE {
            return Got::End(format!(
                "it sent a message of {} bytes (at most {MAX_HOST_MESSAGE})",
                message.len()
            ));
        }
        let client = lock(&self.me).as_ref().map(|m| m.1);
        let refuse = |id: Option<u64>, e: ApiError| {
            let r = Response {
                id,
                result: None,
                error: Some(e),
                seq: None,
            };
            push(
                &self.out,
                HostMessage::Text(ServerMessage::Response(r).to_line()),
            );
        };
        let bad = |m: String| ApiError::new(ErrorCode::BadRequest, m);
        let awaits = lock(&self.awaits).take();
        let text = match (&message, awaits) {
            (HostMessage::Text(t), None) => t,
            (HostMessage::Text(t), Some((id, call))) => {
                let e = format!("{}: its bytes were not the next message", call.method());
                refuse(Some(id), bad(e));
                t
            }
            (HostMessage::Binary(b), Some((id, call))) => {
                self.stage(id, &call, b);
                return Got::Nothing;
            }
            (HostMessage::Binary(_), None) => {
                refuse(None, bad("bytes that belong to no request".into()));
                return Got::Nothing;
            }
        };
        let Some(client) = client else {
            return match FromHost::parse(text) {
                FromHost::Hello(id, p) => match self.hello(p) {
                    Ok(r) => {
                        let r = Response {
                            id: Some(id),
                            result: serde_json::to_value(r).ok(),
                            error: None,
                            seq: None,
                        };
                        push(
                            &self.out,
                            HostMessage::Text(ServerMessage::Response(r).to_line()),
                        );
                        Got::Nothing
                    }
                    Err(e) => Got::End(format!("ext.hello refused: {e}")),
                },
                _ => Got::End("its first message was not ext.hello".into()),
            };
        };
        match FromHost::parse(text) {
            FromHost::Yield(y) => return Got::Yield(y),
            FromHost::Hello(id, _) => refuse(
                Some(id),
                ApiError::new(ErrorCode::BadRequest, "ext.hello: said already"),
            ),
            FromHost::Bad(id, e) if is_session_call(text) => {
                self.daemon().push(Incoming::ExtRefused(client, id, e));
            }
            FromHost::Bad(id, e) => refuse(id, e),
            FromHost::Log(p) => {
                let name = lock(&self.me).as_ref().map(|m| m.0.name.clone());
                let name = name.unwrap_or_default();
                let now = self.s.clock.now();
                for l in lock(&self.budget).pass(now, vec![p.message]) {
                    let text = format!("plugin {name}: {l}");
                    self.hand(Incoming::Note(p.level, text), LOG_BOUND);
                }
            }
            FromHost::Call(id, Call::ExtDataDir) => self.own(id, |p, _| {
                self.permit(&Call::ExtDataDir)?;
                state::data_dir(&self.s, p)
            }),
            FromHost::Call(id, Call::ExtStateSet(v)) => self.own(id, |p, c| {
                self.permit(&Call::ExtStateSet(v.clone()))?;
                state::set(&self.s, p, c, v)
            }),
            // At most one per command: nothing else bounds it.
            FromHost::Answer(r) if answers(&self.s, client, &r) => {
                self.hand(Incoming::ExtReturned(client, r), usize::MAX);
            }
            FromHost::Answer(_) => {}
            FromHost::Call(id, Call::StageConfigure(p)) if p.params_len > 0 => {
                *lock(&self.awaits) = Some((id, Call::StageConfigure(p)));
            }
            FromHost::Call(
                id,
                call @ (Call::StageConfigure(_) | Call::StageClear(_) | Call::StageSet(_)),
            ) => self.stage(id, &call, &[]),
            FromHost::Call(id, call) => match self.permit(&call) {
                Ok(()) => self.daemon().submit(client, id, call),
                Err(e) if matches!(call, Call::SessionCall(_)) => {
                    self.daemon()
                        .push(Incoming::ExtRefused(client, Some(id), e));
                }
                Err(e) => refuse(Some(id), e),
            },
        }
        Got::Nothing
    }

    /// A call about the plugin's own things, answered here.
    fn own(&self, id: u64, f: impl FnOnce(&PluginConfig, ClientId) -> Result<Value, ApiError>) {
        let Some((config, client)) = lock(&self.me).clone() else {
            return;
        };
        heard(&self.s, client);
        self.s.respond(client, Some(id), f(&config, client));
    }

    /// A `stage.*` call with its bytes, run and answered here (`core_stage`
    /// says why).
    fn stage(&self, id: u64, call: &Call, bytes: &[u8]) {
        let Some((config, client)) = lock(&self.me).clone() else {
            return;
        };
        let began = self.s.clock.now();
        heard(&self.s, client);
        let r = match call {
            Call::StageConfigure(p) if p.params_len as usize != bytes.len() => Err(ApiError::new(
                ErrorCode::BadRequest,
                format!(
                    "stage.configure: {} bytes were announced, {} came",
                    p.params_len,
                    bytes.len()
                ),
            )),
            // The next process is started only after this connection counts
            // as closed: what is allowed here comes before all of its calls.
            _ => self.permit(call).and_then(|()| {
                let sets = matches!(call, Call::StageSet(_));
                // A set of several motors is let through or refused as one.
                let asked = std::cell::Cell::new(!sets);
                let late = std::cell::Cell::new(false);
                let allowed = || {
                    if let Some(why) = &self.out.lock().closed {
                        return Err(format!("the program that asked has ended: {why}"));
                    }
                    match asked.replace(true) {
                        true => Ok(()),
                        false => may_set(&self.s, client).inspect_err(|_| late.set(true)),
                    }
                };
                let r = stage::run(&self.s, &config, client, call, bytes, None, &allowed);
                r.map_err(|mut e| {
                    if late.get() {
                        e.code = ErrorCode::Cancelled;
                    }
                    e
                })
            }),
        };
        heard(&self.s, client);
        // The host waited for the daemon meanwhile, it did not hang.
        let spent = self.s.clock.elapsed(began);
        for (_, t) in &mut self.out.lock().unread {
            *t += spent;
        }
        self.s.respond(client, Some(id), r);
    }

    fn daemon(&self) -> DaemonHandle {
        DaemonHandle {
            shared: self.s.clone(),
        }
    }

    /// To the intake, in the order the host sent it.
    fn hand(&self, i: Incoming, bound: usize) {
        {
            let mut g = self.s.inbox.lock();
            if g.items.len() >= bound {
                return;
            }
            g.items.push_back(i);
        }
        self.s.inbox.notify_all();
    }

    fn permit(&self, call: &Call) -> Result<(), ApiError> {
        // The emergency stop is free, as `M112` too.
        if call.is_estop() {
            return Ok(());
        }
        let client = lock(&self.me).as_ref().map(|m| m.1);
        if let Some(e) = client.and_then(|c| kept_still(&self.s, c, call)) {
            return Err(e);
        }
        let me = lock(&self.me);
        let Some((p, _)) = me.as_ref() else {
            return Err(ApiError::new(ErrorCode::Forbidden, "no plugin"));
        };
        let lines: &[String] = match call {
            Call::SessionCall(p) => p.gcode.as_slice(),
            Call::GcodeRun(p) => std::slice::from_ref(&p.line),
            Call::GcodeBatch(p) => &p.lines,
            _ => &[],
        };
        let whole = (access(call), String::new());
        let renamed = lock(&self.s.renamed).clone();
        let lines = lines
            .iter()
            .map(|l| (line_access(&renamed, l), format!(" `{}`", l.trim())));
        for (a, line) in std::iter::once(whole).chain(lines) {
            let why = match a {
                Access::Free => continue,
                Access::Needs(n) if p.manifest.needs.contains(&n) => continue,
                Access::Needs(n) => {
                    format!("its plugin.kdl does not say needs \"{}\"", n.word())
                }
                Access::Never => "not open to plugins".into(),
            };
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                format!("{}{line}: plugin {}: {why}", call.method(), p.name),
            ));
        }
        Ok(())
    }

    fn hello(&self, p: ExtHelloParams) -> Result<ExtHelloResult, String> {
        let s = &self.s;
        if let Some(own) = self.process_of.as_ref().filter(|o| **o != p.plugin) {
            return Err(format!("it is the host of `{own}`, not `{}`", p.plugin));
        }
        // Held from here to where the host is known: a reload in between
        // would not find it.
        let mut hosts = lock(&s.hosts);
        let config = lock(&s.plugins)
            .iter()
            .find(|c| c.name == p.plugin)
            .cloned()
            .ok_or_else(|| format!("the config names no plugin `{}`", p.plugin))?;
        if config.manifest.extension.is_none() {
            return Err(format!("plugin {} declares no extension", p.plugin));
        }
        let options = config
            .options
            .iter()
            .map(|(n, v)| (n.clone(), json(v)))
            .collect();
        if hosts.attached.contains_key(&config.name) {
            return Err(format!("plugin {} has a host already", config.name));
        }
        let client = self.daemon().connect(Arc::new(HostSink(self.out.clone())));
        hosts.attached.insert(
            config.name.clone(),
            Attached {
                client,
                config: config.clone(),
                out: self.out.clone(),
                io: self.io.clone(),
            },
        );
        *lock(&self.me) = Some((config, client));
        drop(hosts);
        host::set_state(s, &p.plugin, |h| {
            h.state = kiseki_api::ext::HostStatus::Ready;
        });
        let version = match p.version.is_empty() {
            true => String::new(),
            false => format!(" (host version {})", p.version),
        };
        s.event(
            Level::Info,
            format!("plugin {}: running{version}", p.plugin),
        );
        Ok(ExtHelloResult {
            now: s.t_s(),
            lockstep: s.clock.is_virtual(),
            options,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::disallowed_methods)]
mod tests {
    use super::*;

    /// A session gives the shorter limit to work that began in it only.
    #[test]
    fn a_host_at_work_when_its_session_begins_keeps_its_time() {
        let l = HostLimits::default();
        let t = Instant::now();
        let s = Duration::from_secs;
        assert_eq!(l.deadline(t, None), (t + s(60), s(60)));
        assert_eq!(l.deadline(t, Some(t + s(30))), (t + s(60), s(60)));
        // At its very end it still has the time a command gives.
        assert_eq!(l.deadline(t, Some(t + s(59))), (t + s(69), s(10)));
        assert_eq!(l.deadline(t + s(1), Some(t)), (t + s(11), s(10)));
        assert_eq!(l.deadline(t, Some(t)), (t + s(10), s(10)));
    }

    /// A new method must be given its access here, and one that changes
    /// anything is not free by an oversight.
    #[test]
    fn every_method_has_its_access() {
        for ((m, class), (listed, word)) in METHODS.iter().zip(ACCESS) {
            assert_eq!(*m, listed, "ACCESS follows METHODS");
            assert!(
                [FREE, NEVER].contains(&word) || Need::parse(word).is_some(),
                "{m}: no such word `{word}`"
            );
            let free = matches!(
                *m,
                "estop"
                    | "machine.endstops"
                    | "resonance.check"
                    | "motion.position"
                    // What only its own object shows.
                    | "ext.state.set"
            );
            assert!(
                word != FREE || *class == kiseki_api::Class::Read || free,
                "{m} changes something and is free"
            );
        }
    }

    #[test]
    fn a_line_needs_the_word_of_what_it_does() {
        let renamed = Macros {
            renamed: vec![
                ("TMC_BASE".into(), "SET_TMC_FIELD"),
                ("RECOVER_BASE".into(), "M999"),
            ],
            ..Default::default()
        };
        let needs = |l: &str| line_access(&renamed, l);
        for l in ["G1 X1", "M104 S200", "M114", "", "nonsense ("] {
            assert_eq!(needs(l), Access::Free, "{l}");
        }
        assert_eq!(
            needs("SET_TMC_FIELD STEPPER=stepper-x FIELD=toff VALUE=3"),
            Access::Needs(Need::DriverWrite)
        );
        assert_eq!(
            needs("STALLGUARD_TUNE AXIS=x"),
            Access::Needs(Need::DriverRegisters)
        );
        assert_eq!(
            needs("LOAD_CELL_CALIBRATE_DELAY"),
            Access::Needs(Need::Overlay)
        );
        assert_eq!(needs("M999"), Access::Never);
        // Under the new name `rename-previous=` gave the command, too.
        assert_eq!(
            needs("tmc_base STEPPER=stepper-x FIELD=toff VALUE=3"),
            Access::Needs(Need::DriverWrite)
        );
        assert_eq!(needs("RECOVER_BASE"), Access::Never);
        // And when the command itself would refuse the line: a macro over
        // it may not.
        for l in [
            "SET_TMC_FIELD FIELD=toff",
            "TMC_BASE",
            "set_tmc_field \"",
            "N1 SET_TMC_FIELD=1",
        ] {
            assert_eq!(needs(l), Access::Needs(Need::DriverWrite), "{l}");
        }
        assert_eq!(
            needs("LOAD_CELL_CALIBRATE_DELAY FOO=1"),
            Access::Needs(Need::Overlay)
        );
        for l in ["M999 X", "m0999", "M 999", "N2 M+999", "RECOVER_BASE X=1"] {
            assert_eq!(needs(l), Access::Never, "{l}");
        }
    }
}
