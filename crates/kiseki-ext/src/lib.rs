// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A Kiseki plugin's extension, written in Rust.
//!
//! The daemon starts the program that a plugin's `plugin.kdl` names with
//! `extension exec="..."` and talks to it over a socket. This crate is the
//! program's side: [`Printer::connect`], then [`Printer::serve`] with a
//! function that runs the plugin's commands.
//!
//! ```no_run
//! use kiseki_ext::{Error, Printer};
//!
//! fn main() -> Result<(), Error> {
//!     Printer::connect("tune", env!("CARGO_PKG_VERSION"))?.serve(|p, command| {
//!         let x: f64 = command.param("X")?;
//!         p.move_to(kiseki_ext::Move { x: Some(x), feed: 100.0, ..Default::default() })?;
//!         p.idle()?;
//!         Ok(vec![format!("at {x}")])
//!     })
//! }
//! ```
//!
//! **One thread, plain calls.** Every method sends its request and waits
//! for the answer. A command runs in a *session*: the machine is this
//! command's until it returns. A move is answered when it is accepted into
//! the motion queue, not when it has been made, so a loop of moves runs on
//! as one; [`Printer::idle`] waits until everything queued has run.
//!
//! **During a print** the machine stands still for a command, unless the
//! manifest declares it with `during-job=#true`. Such a command may only read,
//! write to the log, and set controls ([`Printer::set_stage`]) and the
//! program's own values ([`Printer::set_state`]); any other call fails with
//! [`ErrorCode::Forbidden`] or [`ErrorCode::Busy`]. It should answer at once:
//! the print goes on without it when it takes longer than the moves that are
//! queued, 1 s at most. Nothing that it still asks for is done then, and the
//! call fails with [`Error::Cancelled`]: put back what the program had noted
//! as set.
//!
//! **Cancelling.** When the session is ended from outside (an abort, a
//! cancelled job, an emergency stop), the call under way and every later
//! one in the session fails with [`Error::Cancelled`]. Pass errors up with
//! `?` and the command ends. A long computation asks with
//! [`Printer::check`].
//!
//! **Time** is the daemon's: [`Printer::now`] and [`Printer::sleep`], never
//! `std::time` or `std::thread::sleep`. In a simulated printer the daemon
//! holds time still while the plugin works, so a test with a plugin gives
//! the same result every time, provided that the plugin does not use other
//! clocks or threads.
//!
//! **Measuring.** [`Printer::with_stream`] records a sensor while the
//! session moves, and [`Printer::move_times`] says when a move ran, on the
//! same clock:
//!
//! ```no_run
//! # use kiseki_ext::{Error, Move, Printer, StreamOpenParams};
//! # fn sweep(p: &mut Printer, x: f64) -> Result<(), Error> {
//! let source = "accelerometers.toolhead".to_string();
//! let of = StreamOpenParams { source, ..Default::default() };
//! let (samples, lost) = p.with_stream(of, |p, s| {
//!     let h = p.move_to(Move { x: Some(x), feed: 60.0, ..Default::default() })?;
//!     let t = p.move_times(h)?;
//!     // The part of the move at constant speed: time, x, y, z.
//!     p.cruise_samples(s, &t)
//! })?;
//! # Ok(())
//! # }
//! ```
//!
//! **Outside a command** a program may move the machine too, in a session
//! of its own ([`Printer::session`]), and follow the printer's state
//! ([`Printer::subscribe`]). [`Printer::next_command_until`] waits for a
//! command, a change of that state or a time, whichever comes first.
//!
//! **Hanging.** The daemon takes a program for hung, ends its session and
//! kills it when it computes for too long between two calls: 10 s in a
//! session, 60 s outside one. Work that was under way when a command
//! arrived keeps its 60 s. In a simulated printer it is always 10 s.
//! [`Printer::check`] between the steps of a long computation starts the
//! time again.
//!
//! **Ending.** The program ends when the daemon closes the connection:
//! [`Printer::serve`] returns. One that has not ended 2 s later is ended by
//! this crate. The programs it started are killed with it, also when it
//! ends by itself after the daemon was killed, as long as they stay in its
//! process group and the [`Printer`] is dropped (`std::process::exit` does
//! not).
//!
//! What the program prints on standard output and standard error goes to the
//! daemon's log. Standard input is the connection: a program that the
//! plugin starts must be given another (`Stdio::null()`).

mod stream;
mod wire;

pub use stream::{Row, Stream};

pub use kiseki_api;
pub use kiseki_api::driver::DriverRegResult;
pub use kiseki_api::ext::{
    CruiseMotor, CruiseTimes, MoveTimes, StreamCloseResult, StreamOpenParams, StreamOpenResult,
};
pub use kiseki_api::ext::{Missing, MotionHistoryResult, Past, PastPosition};
pub use kiseki_api::ext::{MotionPositionResult as Position, SessionMove as Move};
pub use kiseki_api::ext::{StageGone, StageGoneBy, StageMotorState, StageState};
pub use kiseki_api::{ApiError, Call, ErrorCode, Level};
pub use serde_json::Value;

use kiseki_api::driver::{DriverRegReadParams, DriverRegWriteParams};
use kiseki_api::ext::{
    ExtDataDirResult, ExtHelloResult, ExtInvokeParams, ExtInvokeResult, ExtStateSetParams,
    FrameKind, HISTORY_MAX, MAX_MESSAGE, MotionHistoryParams, MotionMovesParams, MotionMovesResult,
    SessionCallParams, SessionCallResult, SessionCloseParams, SessionOpenResult, SessionPa,
    StageClearParams, StageConfigureParams, StageSetParams, ToHost,
};
use kiseki_api::objects::{
    Mirror, ObjectsDelta, ObjectsGetParams, ObjectsGetResult, ObjectsSubscribeParams, PluginObj,
    Selection,
};
use kiseki_api::{Ack, HomeParams, Response};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// Requests sent whose answers were not taken yet, at most
/// ([`Printer::send`]).
pub const UNANSWERED_MAX: usize = 1024;

/// Why a call, or a command, failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The session has ended: why. Clean up and return.
    Cancelled(String),
    /// The daemon refused the call, or it failed.
    Api(ApiError),
    /// The daemon has closed the connection: the program is to end.
    Closed,
    /// Anything else, a command's own failure included.
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled(why) => write!(f, "cancelled: {why}"),
            Self::Api(e) => f.write_str(&e.message),
            Self::Closed => f.write_str("the daemon closed the connection"),
            Self::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(m: String) -> Self {
        Self::Other(m)
    }
}

impl From<&str> for Error {
    fn from(m: &str) -> Self {
        Self::Other(m.into())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

/// A command to run.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    id: u64,
    /// Its name.
    pub name: String,
    /// Every parameter that the manifest declares: a number, bool or string.
    pub params: BTreeMap<String, Value>,
    /// Its session.
    pub session: u64,
}

impl Command {
    /// The parameter `name` as a number (`f64`, or an integer type for a
    /// whole one), a `bool` or a `String`.
    pub fn param<T: DeserializeOwned>(&self, name: &str) -> Result<T, Error> {
        value(&self.params, name, "parameter")
    }
}

fn value<T: DeserializeOwned>(
    of: &BTreeMap<String, Value>,
    name: &str,
    what: &str,
) -> Result<T, Error> {
    let v = of
        .get(name)
        .ok_or_else(|| format!("the manifest declares no {what} `{name}`"))?;
    T::deserialize(v).map_err(|e| format!("{what} `{name}`: {e}").into())
}

/// What ended a [`Printer::next_command_until`].
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// A command to run, then to [`Printer::finish`].
    Command(Command),
    /// The state followed ([`Printer::subscribe`]) has changed since this
    /// was last returned, also when it did so during another call.
    Changed,
    /// The time has come.
    Time,
    /// The daemon has closed the connection: the program is to end.
    Closed,
}

/// A request that was sent ([`Printer::send`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "its answer waits until `Printer::answer` takes it"]
pub struct Pending(
    /// The request's id.
    pub u64,
);

/// A value for [`Printer::set_state`]: a number, a text, true or false, or
/// `None` for none.
#[derive(Debug, Clone, PartialEq)]
pub struct StateValue(Option<Value>);

impl From<f64> for StateValue {
    /// JSON has no infinity and no NaN: they would arrive as no value.
    fn from(v: f64) -> Self {
        Self(serde_json::Number::from_f64(v).map(Value::Number))
    }
}

impl<T: Into<StateValue>> From<Option<T>> for StateValue {
    fn from(v: Option<T>) -> Self {
        v.map_or(Self(Some(Value::Null)), Into::into)
    }
}

macro_rules! state_value {
    ($($t:ty),*) => {$(
        impl From<$t> for StateValue {
            fn from(v: $t) -> Self {
                Self(Some(v.into()))
            }
        }
    )*};
}
state_value!(Value, bool, i32, u32, i64, u64, usize, &str, String);

/// A move that was queued ([`Printer::move_to`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveHandle(
    /// Its number for `motion.moves`; `None`: nothing had to move.
    pub Option<u64>,
);

/// The connection to the daemon.
pub struct Printer {
    wire: wire::Wire,
    plugin: String,
    /// Messages read, as `ext.yield` counts them.
    seen: u64,
    next: u64,
    /// The daemon's time at its last tick, or at the hello.
    now: f64,
    /// Ticks read.
    ticks: u64,
    hello: ExtHelloResult,
    commands: VecDeque<Command>,
    /// Requests sent and not answered yet.
    waiting: BTreeSet<u64>,
    /// Answers that nobody has taken yet.
    answers: BTreeMap<u64, Response>,
    /// The session that calls go to: the command's, or `own` in
    /// [`Printer::session`].
    session: Option<u64>,
    /// `session.open` requests not answered yet.
    opening: BTreeSet<u64>,
    /// The session this program opened and has not closed.
    own: Option<u64>,
    /// Sessions ended from outside, with the reason.
    cancelled: BTreeMap<u64, String>,
    /// The stream that is open here.
    stream: Option<stream::Incoming>,
    objects: Mirror,
    /// `objects` changed since [`Next::Changed`].
    changed: bool,
}

impl std::fmt::Debug for Printer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Printer")
            .field("session", &self.session)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

impl Printer {
    /// Take the connection that the daemon gave this process and introduce
    /// it as the extension of `plugin` (the name in `plugin.kdl`).
    /// `version` is for the log.
    pub fn connect(plugin: &str, version: &str) -> Result<Self, Error> {
        let stream = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        // Anything but a socket (a terminal, a pipe) has no address.
        stream.local_addr().map_err(|_| {
            format!(
                "this program is the extension of the Kiseki plugin {plugin}: \
                 the daemon starts it (standard input is not its connection)"
            )
        })?;
        Self::start(stream, true, plugin, version)
    }

    /// [`Self::connect`] over another connection, for a test that plays the
    /// daemon.
    pub fn over(stream: UnixStream, plugin: &str, version: &str) -> Result<Self, Error> {
        Self::start(stream, false, plugin, version)
    }

    fn start(
        stream: UnixStream,
        own_process: bool,
        plugin: &str,
        version: &str,
    ) -> Result<Self, Error> {
        let mut p = Self {
            wire: wire::Wire::new(stream, own_process)?,
            plugin: plugin.into(),
            seen: 0,
            next: 1,
            now: 0.0,
            ticks: 0,
            hello: ExtHelloResult {
                now: 0.0,
                lockstep: false,
                options: BTreeMap::new(),
            },
            commands: VecDeque::new(),
            waiting: BTreeSet::new(),
            answers: BTreeMap::new(),
            session: None,
            opening: BTreeSet::new(),
            own: None,
            cancelled: BTreeMap::new(),
            stream: None,
            objects: Mirror::default(),
            changed: false,
        };
        let id = p.request("ext.hello", &json!({"plugin": plugin, "version": version}))?;
        p.hello = parsed("ext.hello", p.answer(id)?)?;
        p.now = p.hello.now;
        Ok(p)
    }

    /// The value of the plugin's option `name`: the printer config's, or the
    /// manifest's default.
    pub fn option<T: DeserializeOwned>(&self, name: &str) -> Result<T, Error> {
        value(&self.hello.options, name, "option")
    }

    /// Every option.
    pub fn options(&self) -> &BTreeMap<String, Value> {
        &self.hello.options
    }

    /// Whether the printer is simulated in virtual time: the daemon holds
    /// time still while this program works.
    pub fn lockstep(&self) -> bool {
        self.hello.lockstep
    }

    // ------------------------------------------------------------ commands

    /// Run commands with `run` until the daemon closes the connection. What
    /// `run` returns is the command's output, or its error.
    pub fn serve(
        mut self,
        mut run: impl FnMut(&mut Printer, &Command) -> Result<Vec<String>, Error>,
    ) -> Result<(), Error> {
        while let Some(c) = self.next_command() {
            let r = run(&mut self, &c);
            self.finish(&c, r)?;
        }
        Ok(())
    }

    /// Wait for a command; `None`: the daemon has closed the connection. Its
    /// session is the open one until [`Self::finish`].
    pub fn next_command(&mut self) -> Option<Command> {
        loop {
            match self.next_command_until(None) {
                Next::Command(c) => return Some(c),
                Next::Closed => return None,
                Next::Changed | Next::Time => {}
            }
        }
    }

    /// Wait for a command as [`Self::next_command`] does, but return also
    /// when the state followed has changed, and at the daemon time `until`.
    /// For a program that serves commands and does something of its own
    /// besides:
    ///
    /// ```no_run
    /// # use kiseki_ext::{Command, Error, Next, Printer};
    /// # fn homed(p: &Printer) -> bool { false }
    /// # fn install(p: &mut Printer) -> Result<(), Error> { Ok(()) }
    /// # fn run(p: &mut Printer, c: &Command) -> Result<Vec<String>, Error> { Ok(vec![]) }
    /// # fn main_loop(mut p: Printer) -> Result<(), Error> {
    /// p.subscribe([("toolhead".to_string(), None)].into())?;
    /// let mut installed = false;
    /// loop {
    ///     installed &= homed(&p);
    ///     // A command that came first makes it fail: tried again after it.
    ///     if homed(&p) && !installed {
    ///         installed = p.session(install).is_ok();
    ///     }
    ///     match p.next_command_until(None) {
    ///         Next::Command(c) => {
    ///             let r = run(&mut p, &c);
    ///             p.finish(&c, r)?;
    ///         }
    ///         Next::Changed | Next::Time => {}
    ///         Next::Closed => return Ok(()),
    ///     }
    /// }
    /// # }
    /// ```
    ///
    /// A command goes before a change, and a change before the time. A
    /// session of this program that is still open is closed first, with a
    /// line in the log: it would keep everybody else waiting.
    pub fn next_command_until(&mut self, until: Option<f64>) -> Next {
        // A time already past still takes in what the daemon has sent: the
        // tick comes behind it.
        let before = self.ticks;
        loop {
            self.close_left_open();
            while let Some(c) = self.commands.pop_front() {
                let Some(why) = self.cancelled.remove(&c.session) else {
                    self.session = Some(c.session);
                    return Next::Command(c);
                };
                // Ended before it began: nobody waits for it, but the daemon
                // wants to know that it is over.
                let e = ApiError::new(ErrorCode::Cancelled, why);
                let _ = self.write(&json!({"id": c.id, "error": e}));
            }
            if std::mem::take(&mut self.changed) {
                return Next::Changed;
            }
            if self.ticks > before && until.is_some_and(|t| self.now >= t) {
                return Next::Time;
            }
            if !self.read(until) {
                return Next::Closed;
            }
        }
    }

    /// End a command: its output lines, or why it failed.
    pub fn finish(&mut self, c: &Command, r: Result<Vec<String>, Error>) -> Result<(), Error> {
        let answer = match r {
            Ok(output) => json!({"id": c.id, "result": ExtInvokeResult { output }}),
            Err(Error::Api(e)) => json!({"id": c.id, "error": e}),
            Err(e) => json!({
                "id": c.id,
                "error": ApiError::new(ErrorCode::Refused, e.to_string()),
            }),
        };
        self.left(c.session);
        match self.write(&answer) {
            // The daemon has gone, and with it the command.
            Err(Error::Closed) => Ok(()),
            // Too large: the command still has to end.
            Err(e) => self.write(&json!({
                "id": c.id,
                "error": ApiError::new(ErrorCode::Refused, format!("its output: {e}")),
            })),
            Ok(()) => Ok(()),
        }
    }

    fn left(&mut self, session: u64) {
        self.session = None;
        self.stream = None;
        self.cancelled.retain(|s, _| *s > session);
    }

    // ------------------------------------------------------------- session

    /// Run `run` in a session of this program's own, outside a command. It
    /// waits until the machine is free, and returns when the motion queued
    /// in it has finished. The session is closed however `run` ends. Needs
    /// `motion`.
    ///
    /// **It can fail with [`ErrorCode::Busy`]**: a command of this plugin
    /// was called first, and waiting for the session would keep the command
    /// waiting. Serve the command, then try again
    /// ([`Self::next_command_until`] has an example). It is refused while a
    /// print runs.
    pub fn session<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if let Some(s) = self.session {
            return Err(format!("session {s} is open already").into());
        }
        let r: SessionOpenResult = self.call(&Call::SessionOpen)?;
        self.session = Some(r.session);
        let r = run(self);
        let closed = self.close_own();
        let v = r?;
        closed.map(|()| v)
    }

    /// Close the session of this program, if one is open. However it goes,
    /// it is over for this side.
    fn close_own(&mut self) -> Result<(), Error> {
        let Some(session) = self.own.take() else {
            return Ok(());
        };
        let r = match self.cancelled.get(&session) {
            Some(why) => Err(Error::Cancelled(why.clone())),
            None => self
                .call::<Value>(&Call::SessionClose(SessionCloseParams { session }))
                .map(|_| ())
                // It was ended from outside just before.
                .map_err(|e| match self.cancelled.get(&session) {
                    Some(why) => Error::Cancelled(why.clone()),
                    None => e,
                }),
        };
        self.left(session);
        r
    }

    /// A session left open (`session.open` called by hand, a panic that was
    /// caught) would hold the machine until the daemon ends it.
    fn close_left_open(&mut self) {
        let Some(s) = self.own else { return };
        if !self.cancelled.contains_key(&s) {
            let what = format!("session {s} was left open; it is closed now");
            let _ = self.log(Level::Warn, &what);
        }
        // Closed, or ended by the daemon: nothing is left to do.
        let _ = self.close_own();
    }

    fn in_session(&self) -> Result<u64, Error> {
        let s = self.session.ok_or("no session is open")?;
        match self.cancelled.get(&s) {
            Some(why) => Err(Error::Cancelled(why.clone())),
            None => Ok(s),
        }
    }

    /// Run one operation in the open session: `p` with exactly one of them
    /// set; its session is filled in. Returns the output of a line of
    /// G-code.
    pub fn operation(&mut self, p: SessionCallParams) -> Result<Vec<String>, Error> {
        self.run(p).map(|r| r.output)
    }

    /// [`Self::operation`] with its whole answer.
    fn run(&mut self, p: SessionCallParams) -> Result<SessionCallResult, Error> {
        let session = self.in_session()?;
        self.in_order(&Call::SessionCall(SessionCallParams { session, ..p }))
    }

    /// A call that the open session runs in its turn.
    fn in_order<T: DeserializeOwned>(&mut self, call: &Call) -> Result<T, Error> {
        let session = self.in_session()?;
        self.close_dropped();
        match self.call(call) {
            Err(Error::Api(e)) => Err(match self.cancelled.get(&session) {
                Some(why) => Error::Cancelled(why.clone()),
                None => Error::Api(e),
            }),
            r => r,
        }
    }

    /// Run a line of G-code or a macro. Answered when it is accepted, or
    /// finished for a line that waits (`M400`, `M109`).
    pub fn gcode(&mut self, line: &str) -> Result<Vec<String>, Error> {
        self.operation(SessionCallParams {
            gcode: Some(line.into()),
            ..Default::default()
        })
    }

    /// [`Self::gcode`] with a handle for all moves of the line, for
    /// [`Self::move_times`].
    pub fn gcode_moves(&mut self, line: &str) -> Result<(Vec<String>, MoveHandle), Error> {
        self.run(SessionCallParams {
            gcode: Some(line.into()),
            ..Default::default()
        })
        .map(|r| (r.output, MoveHandle(r.moves)))
    }

    /// Queue a straight move: mm, absolute, in machine coordinates, at
    /// `feed` mm/s. Axes not given stay. The handle tells when it runs
    /// ([`Self::move_times`]).
    pub fn move_to(&mut self, to: Move) -> Result<MoveHandle, Error> {
        self.run(SessionCallParams {
            move_to: Some(to),
            ..Default::default()
        })
        .map(|r| MoveHandle(r.moves))
    }

    /// When a move runs: its start and end, and the part of it at constant
    /// speed, as [`Self::now`] and the rows of a [`Stream`] count time.
    /// Waits until that is known: when the motion queue has settled the
    /// move's speeds, about a second before it runs at the latest, or a stop
    /// has dropped it ([`MoveTimes::cut_short`]).
    pub fn move_times(&mut self, h: MoveHandle) -> Result<MoveTimes, Error> {
        // A move to where the toolhead is.
        let Some(id) = h.0 else {
            return Ok(MoveTimes {
                start: None,
                end: None,
                cruise: None,
                cut_short: false,
            });
        };
        let call = Call::MotionMoves(MotionMovesParams { moves: vec![id] });
        loop {
            let r: MotionMovesResult = self.call(&call)?;
            if let Some(Some(t)) = r.moves.first() {
                return Ok(t.clone());
            }
            self.sleep(Duration::from_millis(50))?;
        }
    }

    /// Where the toolhead and the motors were at each of `times`, as
    /// [`Self::now`] and the rows of a [`Stream`] count them: in any move, for
    /// the last two minutes. Waits for those not known yet, so for a time in
    /// the future until then. [`Past::Missing`]: too long ago, or around a
    /// fault.
    pub fn positions_at(&mut self, times: &[f64]) -> Result<MotionHistoryResult, Error> {
        let mut out = MotionHistoryResult::default();
        for part in times.chunks(HISTORY_MAX) {
            let call = Call::MotionHistory(MotionHistoryParams {
                times: part.to_vec(),
            });
            let r = loop {
                let r: MotionHistoryResult = self.call(&call)?;
                let missing = Missing::Pending;
                if !r.positions.contains(&Past::Missing { missing }) {
                    break r;
                }
                self.sleep(Duration::from_millis(50))?;
            };
            out.steppers = r.steppers;
            out.positions.extend(r.positions);
        }
        Ok(out)
    }

    /// Home the axes named (`x`, `y`, `z`), or all of them; returns when
    /// done.
    pub fn home(&mut self, axes: &[&str]) -> Result<(), Error> {
        self.operation(SessionCallParams {
            home: Some(HomeParams {
                axes: axes.iter().map(|a| (*a).to_string()).collect(),
            }),
            ..Default::default()
        })
        .map(|_| ())
    }

    /// Wait until everything queued has run.
    pub fn idle(&mut self) -> Result<(), Error> {
        self.operation(SessionCallParams {
            idle: Some(Ack {}),
            ..Default::default()
        })
        .map(|_| ())
    }

    /// Set pressure advance (s) and, if given, its smooth time (s).
    pub fn pressure_advance(
        &mut self,
        advance: f64,
        smooth_time: Option<f64>,
    ) -> Result<(), Error> {
        self.operation(SessionCallParams {
            pa: Some(SessionPa {
                advance: Some(advance),
                smooth_time,
            }),
            ..Default::default()
        })
        .map(|_| ())
    }

    /// Why the open session was ended from outside, as far as the messages
    /// read so far say; [`Self::check`] looks now.
    pub fn cancelled(&self) -> Option<&str> {
        self.cancelled.get(&self.session?).map(String::as_str)
    }

    /// Whether the open session still runs ([`Error::Cancelled`]: it does
    /// not). Tells the daemon as well that this program is not stuck.
    pub fn check(&mut self) -> Result<(), Error> {
        self.now()?;
        self.in_session().map(|_| ())
    }

    // --------------------------------------------------------------- calls

    /// Where the queued motion ends and where the toolhead is.
    pub fn position(&mut self) -> Result<Position, Error> {
        self.call(&Call::MotionPosition)
    }

    /// Read register `reg` of stepper `motor`'s driver (`needs
    /// "driver-registers"`), with nothing moving: in a session after
    /// [`Self::idle`]. The result has the motor's position and reference
    /// epoch from the same moment.
    pub fn read_driver_register(&mut self, motor: &str, reg: u8) -> Result<DriverRegResult, Error> {
        let motor = motor.into();
        self.call(&Call::DriverRegRead(DriverRegReadParams { motor, reg }))
    }

    /// Write the register `reg` of stepper `motor`'s driver (`needs
    /// "driver-write"`, which does not include reading), with the motors
    /// released: only the microstep table of a TMC5160 (0x60 to 0x69) is
    /// open to writes. A table can heat a motor more than the sine wave of
    /// its `run-current` does, and stays in the driver until the motor
    /// supply is off.
    pub fn write_driver_register(
        &mut self,
        motor: &str,
        reg: u8,
        value: u32,
    ) -> Result<DriverRegResult, Error> {
        let motor = motor.into();
        self.call(&Call::DriverRegWrite(DriverRegWriteParams {
            motor,
            reg,
            value,
        }))
    }

    /// Any request of the daemon API, within the manifest's `needs`, with
    /// its result as `T` (`serde_json::Value` for the JSON itself).
    /// [`Error::Cancelled`]: not done, because the command that calls it was
    /// broken off.
    pub fn call<T: DeserializeOwned>(&mut self, call: &Call) -> Result<T, Error> {
        let id = self.send(call)?;
        match self.answer(id) {
            Ok(v) => parsed(call.method(), v),
            // The reason follows the answers it ended, or came before them.
            Err(Error::Api(e)) if e.code == ErrorCode::Cancelled && self.session.is_some() => Err(
                Error::Cancelled(self.cancelled().map_or(e.message, String::from)),
            ),
            Err(e) => Err(e),
        }
    }

    /// Send a request without waiting for its answer, which must be taken
    /// with [`Self::answer`]: at most [`UNANSWERED_MAX`] may be outstanding.
    /// A refused operation of a session cancels the ones already sent behind
    /// it.
    ///
    /// The daemon refuses a call that waits in its command queue
    /// (`gcode.run`, `machine.home`, `session.open`, ...) with
    /// [`ErrorCode::Busy`] while this plugin has a session, as the session
    /// would have to end first: use [`Self::gcode`] and the like.
    pub fn send(&mut self, call: &Call) -> Result<Pending, Error> {
        let p = self.request(call.method(), &call.params())?;
        match call {
            Call::SessionOpen => {
                self.opening.insert(p.0);
            }
            Call::SessionClose(c) if self.own == Some(c.session) => self.own = None,
            _ => {}
        }
        Ok(p)
    }

    /// Wait for the answer to [`Self::send`].
    pub fn answer(&mut self, p: Pending) -> Result<Value, Error> {
        loop {
            if let Some(r) = self.answers.remove(&p.0) {
                return r.into_result().map_err(Error::Api);
            }
            if !self.waiting.contains(&p.0) {
                return Err("no such request, or its answer was taken".into());
            }
            if !self.read(None) {
                return Err(Error::Closed);
            }
        }
    }

    /// An entry of the daemon's event log, under the plugin's name.
    pub fn log(&mut self, level: Level, message: &str) -> Result<(), Error> {
        self.write(&json!({
            "method": "ext.log",
            "params": {"level": level, "message": message},
        }))
    }

    // -------------------------------------------------------------- stages

    /// Put the plugin's motion stage `stage` on the motor `motor` (a
    /// stepper's name), in place of what it has there, and wait until it is
    /// checked and in force: a second or two. The stage's `from_params` gets
    /// `params`, at most 1 MiB. A control that is not in `controls` keeps
    /// its value, or starts at the manifest's default. Needs `stage`.
    ///
    /// Refused while anything moves, is queued, measured or recorded, with
    /// [`ErrorCode::Busy`]: call [`Self::idle`] first, or try again later.
    /// [`ErrorCode::State`] and [`ErrorCode::Fault`] mean that the machine
    /// is not up, or its motors are released: try again when its state is
    /// another one. Any other refusal comes again. The motors must be
    /// enabled, but for a stage that does not use the position.
    /// It works in a command, also one that a print's start calls, and
    /// outside any session. The refusal of a stage that asks too much says
    /// what it needs and what there is.
    ///
    /// `epoch`: for `params` that depend on where the motor stands, the
    /// `reference_epoch` they were measured with, from the object
    /// `steppers.<motor>` or [`Self::read_driver_register`]. Refused when the
    /// motor was enabled, released or homed since; measure again then.
    ///
    /// `tag`: what the instance is, in your words, at most 64 bytes, or `""`:
    /// a value it is made with or a hash of `params`. [`Self::stages`] gives
    /// it back, also to a later start of this program, which can so tell
    /// whether the stage it finds is the one it would configure.
    ///
    /// The stage stays when this program ends. It is off (`muted`) once the
    /// motor's position reference is another one (enabled, homed), until it
    /// is configured again. A stage that does not use the position
    /// (`MotorOffset::uses_position`) stays on, and needs no `epoch`.
    pub fn configure_stage(
        &mut self,
        stage: &str,
        motor: &str,
        params: &[u8],
        controls: &[(&str, f64)],
        epoch: Option<u64>,
        tag: &str,
    ) -> Result<(), Error> {
        let len = params.len();
        if len > MAX_MESSAGE {
            return Err(format!("{len} bytes of parameters, at most {MAX_MESSAGE}").into());
        }
        let call = Call::StageConfigure(StageConfigureParams {
            stage: stage.into(),
            motor: motor.into(),
            params_len: len as u32,
            controls: named(controls),
            reference_epoch: epoch,
            tag: tag.into(),
        });
        let id = self.send(&call)?;
        if len > 0 {
            self.wire
                .send(FrameKind::Binary, params)
                .map_err(|_| Error::Closed)?;
        }
        self.answer(id).map(|_| ())
    }

    /// Take the stage off the motor, if it is on it. Refused while anything
    /// moves or is queued ([`ErrorCode::Busy`]).
    pub fn clear_stage(&mut self, stage: &str, motor: &str) -> Result<(), Error> {
        self.call::<Ack>(&Call::StageClear(StageClearParams {
            stage: stage.into(),
            motor: motor.into(),
            plugin: None,
        }))
        .map(|_| ())
    }

    /// Set live controls of an installed stage, on one motor or (`None`) on
    /// all it is on. At any time; it holds from the next move that the
    /// daemon hands to the motors, or, in a command with `during-job`, from
    /// the first move after the line that called it. A control that is not
    /// named stays as it is. [`Self::stages`] has the new values at once.
    pub fn set_stage(
        &mut self,
        stage: &str,
        motor: Option<&str>,
        controls: &[(&str, f64)],
    ) -> Result<(), Error> {
        self.call::<Ack>(&Call::StageSet(StageSetParams {
            stage: stage.into(),
            motor: motor.map(String::from),
            controls: named(controls),
        }))
        .map(|_| ())
    }

    /// The plugin's stages: whether each is loaded, and the motors it is on.
    /// It has what [`Self::configure_stage`] and [`Self::clear_stage`] did at
    /// once, what [`Self::set_stage`] did soon. To follow it, subscribe to
    /// the object `ext.<plugin>`.
    pub fn stages(&mut self) -> Result<Vec<StageState>, Error> {
        let id = format!("ext.{}", self.plugin);
        let mut r: ObjectsGetResult = self.call(&Call::ObjectsGet(ObjectsGetParams {
            select: [(id.clone(), None)].into(),
        }))?;
        let v = r.objects.remove(&id).unwrap_or_default();
        parsed::<PluginObj>("objects.get", v).map(|p| p.stages)
    }

    // --------------------------------------------------------- its own things

    /// The plugin's own directory, for what is to outlast the program
    /// (profiles, results): `plugins/<name>` in the printer's data
    /// directory. It exists. Needs `files`.
    pub fn data_dir(&mut self) -> Result<PathBuf, Error> {
        self.call::<ExtDataDirResult>(&Call::ExtDataDir)
            .map(|r| r.dir.into())
    }

    /// Set fields of the plugin's object, which the manifest's `object`
    /// declares with their types: `printer.ext.<plugin>.<field>` in a macro,
    /// the object `ext.<plugin>` for a front end. The others stay; a `null`
    /// (`None`) takes a value away. They last as long as this program runs:
    /// set them again when it starts. At most 16 KiB, and 20 times a second.
    /// A number that is not finite is refused.
    pub fn set_state(&mut self, values: &[(&str, StateValue)]) -> Result<(), Error> {
        let values = values
            .iter()
            .map(|(n, v)| match &v.0 {
                Some(v) => Ok(((*n).to_string(), v.clone())),
                None => Err(format!("field `{n}`: not a finite number")),
            })
            .collect::<Result<_, _>>()?;
        self.call::<Ack>(&Call::ExtStateSet(ExtStateSetParams { values }))
            .map(|_| ())
    }

    // ---------------------------------------------------------------- time

    /// The daemon's time, s since it started.
    pub fn now(&mut self) -> Result<f64, Error> {
        let before = self.ticks;
        // A tick asked for at once: behind everything sent so far. Its time
        // may be the same as before: a simulated printer's stands still.
        while self.ticks == before {
            if !self.read(Some(self.now)) {
                return Err(Error::Closed);
            }
        }
        Ok(self.now)
    }

    /// Sleep on the daemon's clock. Ends early with [`Error::Cancelled`]
    /// when the open session is ended.
    pub fn sleep(&mut self, d: Duration) -> Result<(), Error> {
        let until = self.now()? + d.as_secs_f64();
        self.wait_until(Some(until), |_| false).map(|_| ())
    }

    /// Read messages until `done`, or `until`; whether it was `done`.
    fn wait_until(
        &mut self,
        until: Option<f64>,
        done: impl Fn(&BTreeMap<String, Value>) -> bool,
    ) -> Result<bool, Error> {
        loop {
            if self.session.is_some() {
                self.in_session()?;
            }
            if done(self.objects.values()) {
                return Ok(true);
            }
            if until.is_some_and(|t| self.now >= t) {
                return Ok(false);
            }
            if !self.read(until) {
                return Err(Error::Closed);
            }
        }
    }

    // --------------------------------------------------------------- state

    /// Follow the printer's state: the objects of `select` (`heaters.bed`,
    /// or `*` for all) with the fields named, or every field. Replaces the
    /// selection before. The values are in [`Self::objects`] at once and
    /// change as messages are read, that is during any call that waits.
    pub fn subscribe(&mut self, select: Selection) -> Result<(), Error> {
        let r: ObjectsGetResult = self.call(&Call::ObjectsSubscribe(ObjectsSubscribeParams {
            select,
            min_interval_s: None,
        }))?;
        self.objects.snapshot(r);
        Ok(())
    }

    /// The objects followed, by id, as last sent.
    pub fn objects(&self) -> &BTreeMap<String, Value> {
        self.objects.values()
    }

    /// Wait until `done` says so of the objects followed; `false`: not
    /// within `max`. Ends early as [`Self::sleep`] does.
    pub fn wait_for(
        &mut self,
        max: Duration,
        done: impl Fn(&BTreeMap<String, Value>) -> bool,
    ) -> Result<bool, Error> {
        let until = self.now()? + max.as_secs_f64();
        self.wait_until(Some(until), done)
    }

    // ------------------------------------------------------------ messages

    /// Whether the daemon has closed the connection, also when messages
    /// from before are still to be read.
    pub fn is_closed(&self) -> bool {
        self.wire.is_closed()
    }

    /// Wait for one message from the daemon and take it in, `until` that
    /// daemon time at most (`None`: for ever); `false`: the daemon has
    /// closed the connection. For a program with its own loop.
    pub fn wait(&mut self, until: Option<f64>) -> bool {
        self.read(until)
    }

    /// The daemon's time when it last told it (the hello, [`Self::now`],
    /// the end of a [`Self::sleep`]), without asking.
    pub fn last_now(&self) -> f64 {
        self.now
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Pending, Error> {
        // The end of a session always goes out: everybody else waits for it.
        if method != "session.close" && self.waiting.len() + self.answers.len() >= UNANSWERED_MAX {
            return Err(format!(
                "{method}: {UNANSWERED_MAX} requests are waiting for `Printer::answer`"
            )
            .into());
        }
        let id = self.next;
        self.next += 1;
        self.write(&json!({"id": id, "method": method, "params": params}))?;
        self.waiting.insert(id);
        Ok(Pending(id))
    }

    fn write(&self, message: &Value) -> Result<(), Error> {
        let text = message.to_string();
        self.wire
            .send(FrameKind::Text, text.as_bytes())
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::InvalidInput {
                    Error::Other(e.to_string())
                } else {
                    Error::Closed
                }
            })
    }

    /// Take in one message. If none is there, nothing is ready: say so
    /// (`ext.yield`), with the time `until` which to wait at most, and
    /// wait. `false`: the daemon has closed.
    fn read(&mut self, until: Option<f64>) -> bool {
        let message = match self.wire.ready() {
            Some(t) => t,
            None => {
                let y = json!({
                    "method": "ext.yield",
                    "params": {"seen": self.seen, "until": until},
                });
                // Closed: what was sent before that is still to be read.
                let _ = self.write(&y);
                match self.wire.wait() {
                    Some(t) => t,
                    None => return false,
                }
            }
        };
        self.seen += 1;
        let text = match message {
            wire::Message::Text(t) => t,
            wire::Message::Binary(b) => {
                if let Some(s) = &mut self.stream {
                    s.take(&b);
                }
                return true;
            }
        };
        match ToHost::parse(&text) {
            Some(ToHost::Invoke(id, p)) => {
                let ExtInvokeParams {
                    command,
                    params,
                    session,
                } = p;
                self.commands.push_back(Command {
                    id,
                    name: command,
                    params,
                    session,
                });
            }
            Some(ToHost::Cancel(p)) => {
                self.cancelled.insert(p.session, p.reason);
            }
            Some(ToHost::Tick(p)) => {
                self.ticks += 1;
                self.now = self.now.max(p.now);
            }
            None => self.other(&text),
        }
        true
    }

    /// An answer, or a notification.
    fn other(&mut self, text: &str) {
        let Ok(mut v) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if v.get("topic").and_then(Value::as_str) == Some("objects") {
            let d = v.get_mut("data").map(Value::take).unwrap_or_default();
            if let Ok(d) = serde_json::from_value::<ObjectsDelta>(d) {
                self.changed |= self.objects.apply(&d);
            }
        } else if v.get("id").is_some_and(|i| !i.is_null())
            && v.get("method").is_none()
            && let Ok(r) = serde_json::from_value::<Response>(v)
            && let Some(id) = r.id.filter(|id| self.waiting.remove(id))
        {
            if self.opening.remove(&id)
                && let Some(v) = &r.result
                && let Ok(o) = SessionOpenResult::deserialize(v)
            {
                self.own = Some(o.session);
            }
            self.answers.insert(id, r);
        }
    }
}

fn named(controls: &[(&str, f64)]) -> BTreeMap<String, f64> {
    controls
        .iter()
        .map(|(n, v)| ((*n).to_string(), *v))
        .collect()
}

fn parsed<T: DeserializeOwned>(method: &str, v: Value) -> Result<T, Error> {
    serde_json::from_value(v)
        .map_err(|e| format!("{method}: the answer is not understood: {e}").into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::disallowed_methods)]
mod tests {
    use super::*;
    use kiseki_api::ext::{FRAME_HEADER, FrameKind, frame_header, parse_frame_header};
    use std::io::{Read as _, Write as _};

    /// The daemon's side of a connection, by hand.
    struct Daemon(UnixStream);

    impl Daemon {
        fn send(&mut self, m: &Value) {
            let t = m.to_string();
            let h = frame_header(FrameKind::Text, t.len()).unwrap();
            self.0.write_all(&h).unwrap();
            self.0.write_all(t.as_bytes()).unwrap();
        }
        fn read(&mut self) -> Value {
            let mut h = [0; FRAME_HEADER];
            self.0.read_exact(&mut h).unwrap();
            let mut b = vec![0; parse_frame_header(h).unwrap().1];
            self.0.read_exact(&mut b).unwrap();
            serde_json::from_slice(&b).unwrap()
        }
        fn tick(&mut self, now: f64) {
            self.send(&json!({"method": "ext.tick", "params": {"now": now}}));
        }
        fn change(&mut self, x: f64) {
            let d = ObjectsDelta {
                seq: x as u64,
                generation: 1,
                changed: [("toolhead".to_string(), json!({"x": x}))]
                    .into_iter()
                    .collect(),
                added: Vec::new(),
                removed: Vec::new(),
            };
            self.send(&json!({"topic": "objects", "data": d}));
        }
        fn invoke(&mut self, session: u64) {
            self.send(&json!({
                "id": session,
                "method": "ext.invoke",
                "params": {"command": "TUNE", "params": {}, "session": session},
            }));
        }
    }

    fn pair() -> (Printer, Daemon) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let mut d = Daemon(theirs);
        // Ahead of the question: the client reads it once it has asked.
        d.send(&json!({"id": 1, "result": {"now": 1.0, "lockstep": false, "options": {}}}));
        let p = Printer::over(ours, "tune", "1").unwrap();
        assert_eq!(d.read()["method"], "ext.hello");
        (p, d)
    }

    /// The bytes go right behind their request; none, no frame.
    #[test]
    fn stage_calls_and_their_bytes() {
        let next = |d: &mut Daemon| loop {
            let m = d.read();
            if m["method"] != "ext.yield" {
                return m;
            }
        };
        let (mut p, mut d) = pair();
        for id in 2..=5 {
            d.send(&json!({"id": id, "result": {}}));
        }
        p.configure_stage(
            "lead",
            "stepper-x",
            b"\x00\xff\n",
            &[("gain", 0.5)],
            Some(7),
            "half",
        )
        .unwrap();
        p.configure_stage("lead", "stepper-x", b"", &[], None, "")
            .unwrap();
        p.set_stage("lead", None, &[("gain", 1.0)]).unwrap();
        p.clear_stage("lead", "stepper-x").unwrap();
        let m = next(&mut d);
        assert_eq!(m["method"], "stage.configure");
        assert_eq!(m["params"]["params_len"], 3);
        assert_eq!(m["params"]["reference_epoch"], 7);
        assert_eq!(m["params"]["tag"], "half");
        assert_eq!(m["params"]["controls"], json!({"gain": 0.5}));
        let mut b = [0; FRAME_HEADER + 3];
        d.0.read_exact(&mut b).unwrap();
        assert_eq!(
            b[..FRAME_HEADER],
            frame_header(FrameKind::Binary, 3).unwrap()
        );
        assert_eq!(b[FRAME_HEADER..], *b"\x00\xff\n");
        assert_eq!(next(&mut d)["method"], "stage.configure");
        let m = next(&mut d);
        assert_eq!(
            (&m["method"], &m["params"]["controls"]["gain"]),
            (&json!("stage.set"), &json!(1.0))
        );
        assert_eq!(next(&mut d)["method"], "stage.clear");
        // Too many are refused here, before anything is sent.
        let e = p.configure_stage(
            "lead",
            "stepper-x",
            &vec![0; MAX_MESSAGE + 1],
            &[],
            None,
            "",
        );
        assert!(
            matches!(e, Err(ref e) if e.to_string().contains("at most")),
            "{e:?}"
        );

        let state = json!({"stages": [{"name": "lead", "kind": "motor-offset", "error": null, "motors": [], "gone": []}]});
        d.send(&json!({"id": 6, "result": {"seq": 1, "generation": 1, "objects": {"ext.tune": state}}}));
        assert_eq!(p.stages().unwrap()[0].name, "lead");
        assert!(next(&mut d)["params"]["select"].get("ext.tune").is_some());
    }

    #[test]
    fn a_command_goes_before_a_change_and_a_change_before_the_time() {
        let (mut p, mut d) = pair();
        d.change(1.0);
        d.change(2.0);
        d.tick(3.0);
        // The changes read during another call count as one.
        assert_eq!(p.now(), Ok(3.0));
        assert_eq!(p.next_command_until(Some(9.0)), Next::Changed);
        d.tick(9.0);
        assert_eq!(p.next_command_until(Some(9.0)), Next::Time);
        // A time long past still takes in what came before its tick.
        d.invoke(4);
        d.tick(9.5);
        let Next::Command(c) = p.next_command_until(Some(0.0)) else {
            panic!("no command");
        };
        assert_eq!((c.name.as_str(), p.cancelled()), ("TUNE", None));
        p.finish(&c, Ok(Vec::new())).unwrap();
        assert_eq!(p.next_command_until(Some(0.0)), Next::Time);
        drop(d);
        assert_eq!(p.next_command_until(None), Next::Closed);
    }

    /// The daemon learns that a command it broke off before it began is over.
    #[test]
    fn a_command_cancelled_before_it_began_is_answered() {
        let (mut p, mut d) = pair();
        d.invoke(4);
        d.send(&json!({"method": "ext.cancel", "params": {"session": 4, "reason": "late"}}));
        d.tick(2.0);
        assert_eq!(p.now(), Ok(2.0));
        d.tick(3.0);
        assert_eq!(p.next_command_until(Some(3.0)), Next::Time);
        let m = loop {
            let m = d.read();
            if m["method"] != "ext.yield" {
                break m;
            }
        };
        assert_eq!(
            (&m["id"], &m["error"]["code"]),
            (&json!(4), &json!("cancelled"))
        );
    }

    /// However many answers are outstanding, the session is closed.
    #[test]
    fn a_session_is_closed_at_the_limit_of_requests() {
        let (mut p, mut d) = pair();
        let daemon = std::thread::spawn(move || {
            loop {
                let m = d.read();
                if m["method"] == "session.open" {
                    d.send(&json!({"id": m["id"], "result": {"session": 7}}));
                }
                if m["method"] == "session.close" {
                    d.send(&json!({"id": m["id"], "result": {}}));
                    return m["params"]["session"].clone();
                }
            }
        });
        let r = p.session(|p| {
            for _ in 0..UNANSWERED_MAX {
                let _ = p.send(&Call::StateGet)?;
            }
            assert!(p.send(&Call::StateGet).is_err());
            Ok(())
        });
        // Ends the daemon's thread if the request never went out.
        drop(p);
        assert_eq!(r, Ok(()));
        assert_eq!(daemon.join().unwrap(), 7);
    }

    /// Requests whose answers nobody takes, and messages that nobody reads,
    /// do not pile up.
    #[test]
    fn what_waits_is_bounded() {
        let (mut p, mut d) = pair();
        let mut from = d.0.try_clone().unwrap();
        let reader = std::thread::spawn(move || std::io::copy(&mut from, &mut std::io::sink()));
        let first = p.send(&Call::StateGet).unwrap();
        for _ in 1..UNANSWERED_MAX {
            let _ = p.send(&Call::StateGet).unwrap();
        }
        let e = p.send(&Call::StateGet).unwrap_err();
        assert!(e.to_string().contains("1024 requests"), "{e}");
        d.send(&json!({"id": first.0, "result": 7}));
        assert_eq!(p.answer(first), Ok(json!(7)));
        // Taken once.
        assert!(matches!(p.answer(first), Err(Error::Other(_))));
        let _ = p.send(&Call::StateGet).unwrap();

        let writer = std::thread::spawn(move || {
            let t = json!({"method": "ext.tick", "params": {"now": 5.0}}).to_string();
            let h = frame_header(FrameKind::Text, t.len()).unwrap();
            // Until the client has disconnected.
            (0..100_000).any(|_| {
                d.0.write_all(&h)
                    .and_then(|()| d.0.write_all(t.as_bytes()))
                    .is_err()
            })
        });
        assert!(writer.join().unwrap(), "the client read on");
        assert!(p.is_closed());
        let _ = reader.join().unwrap();
    }
}
