// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sessions on the command thread: a series of operations that arrive one
//! at a time from outside (a plugin's command served by its extension
//! host, or a client's `session.open`), run through the caller's
//! [`Interpreter`] with accepted semantics: a move is answered once it is
//! in the motion queue, so a series of moves is one lookahead run
//! (`docs/proposals/extensions-proposal.md` section 2).
//!
//! Who runs one: [`Interpreter::run_session`] outside a job, the job
//! runner's own loop (`job.rs`) inside one, which serves pause, cancel and
//! console lines between operations. Both look at their stop events at
//! least every [`POLL`], wait for queue room before an operation and drain
//! in polled steps, so a stop is never held back by a full queue and the
//! motion queued ends in a planned stop ([`Machine::stop_motion`]). Both
//! break a session off that nobody drives any more ([`SILENT_MAX`]), and
//! give the caller its `G90`/`G91` and `M82`/`M83` back on every end.

use crate::macros::StateView;
use crate::outputs::{Beside, Outputs};
use crate::{ArcRun, Command, GcodeError, Interpreter, Linear, parse_line};
use kiseki_api::ext::{SessionMove, SessionOp};
use kiseki_config::PrinterConfig;
use kiseki_config::macros::{Arg, Value, line};
use kiseki_machine::{Machine, MachineError, State};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a session looks at its stop events while nothing arrives.
pub const POLL: Duration = Duration::from_millis(100);
/// A session is broken off when for this long no operation ran or waited,
/// no motion was queued, and its driver neither sent anything nor had a
/// timer running ([`PluginSession::heard`]). PROPOSED.
pub const SILENT_MAX: Duration = Duration::from_secs(300);
/// A move that feeds filament is queued in pieces of about this length, so
/// that a session can stop between them (the machine cuts it at the same
/// length for its cold-extrusion check).
const PIECE_S: f64 = 1.0;
/// How often a drain in a session looks whether it has ended.
const DRAIN_POLL: Duration = Duration::from_millis(20);

/// A plugin's command with its parameters bound.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginCall {
    /// The plugin.
    pub plugin: String,
    /// The command (upper case).
    pub command: String,
    /// Every parameter of the manifest, in its order.
    pub params: Vec<(String, Value)>,
}

/// What a session wants next.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionNext {
    /// Run this and [`PluginSession::answer`] it.
    Op(SessionOp),
    /// The session has ended by itself: the command's output, or why it
    /// failed.
    Done(Result<Vec<String>, String>),
}

/// An open session, as the thread that runs it sees it.
pub trait PluginSession {
    /// The next operation, waiting at most `wait` for it.
    fn next(&mut self, wait: Duration) -> Option<SessionNext>;
    /// Whether its driver has a timer running or has sent anything since
    /// the last look.
    fn heard(&mut self) -> bool;
    /// The answer to the last [`SessionNext::Op`]. After an error the calls
    /// received before it went out are answered `cancelled`, not run.
    fn answer(&mut self, m: &Machine, r: Result<Vec<String>, String>);
    /// An error once whoever drives the session is gone.
    fn alive(&self) -> Result<(), String>;
    /// The operation that starts now does (`on`) or does not wait on the
    /// machine: only while it does may an abort raise the machine's abort
    /// flag, which faults a machine in motion. An error (with `on`): the
    /// command was aborted before now, the operation must not start.
    fn blocking(&mut self, on: bool) -> Result<(), String>;
    /// End the session: every call in it is answered `cancelled`, later
    /// ones are refused.
    fn end(&mut self, why: &str);
    /// The heater targets its driver set last beside the session's
    /// operations (`heater.set_target`).
    fn beside(&self) -> BTreeMap<String, Beside>;
    /// The heaters somebody else has set since the session began, and when
    /// last.
    fn others(&self) -> BTreeMap<String, Instant>;
    /// For the event log: what the end of the session did.
    fn note(&self, text: &str);
}

/// Serves plugin commands (the daemon's extension hosts).
pub trait PluginHost: Send + Sync {
    /// Start `call` in a new session, or why it cannot run.
    fn invoke(&self, call: PluginCall) -> Result<Box<dyn PluginSession>, String>;
}

/// A shared [`PluginHost`] (an [`Interpreter`] field).
#[derive(Clone)]
pub struct PluginHostRef(pub Arc<dyn PluginHost>);

impl std::fmt::Debug for PluginHostRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PluginHostRef")
    }
}

/// [`parse_line`] with the plugin commands of `cfg`: a line that calls one
/// is a [`Command::Plugin`].
pub fn parse_line_with(cfg: &PrinterConfig, text: &str) -> Result<Option<Command>, String> {
    if !cfg.plugins.is_empty()
        && let line::TextLine::Macro(name, args) =
            line::text_line(text, &|n| cfg.plugin_command(n).is_some())
    {
        let args = args.map_err(|e| format!("{name}: {e}"))?;
        return Ok(Some(Command::Plugin { name, args }));
    }
    parse_line(text)
}

/// Bind a call of the plugin command `name` (`job`: the job's state word).
pub fn bind(
    m: &Machine,
    it: &Interpreter,
    name: &str,
    args: &[Arg],
    job: &str,
) -> Result<PluginCall, String> {
    let (p, c) = m
        .config()
        .plugin_command(name)
        .ok_or_else(|| format!("{name}: no such plugin command"))?;
    let params = c
        .bind(args, |e| {
            e.eval(&crate::macros::DefaultEnv(&StateView { m, it, job }))
        })
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(PluginCall {
        plugin: p.name.clone(),
        command: name.to_string(),
        params,
    })
}

/// A G-code error of a session's line, without the line number it has not.
fn line_error(e: GcodeError) -> String {
    match e {
        GcodeError::Machine { source, .. } => source.to_string(),
        GcodeError::Parse { msg, .. } | GcodeError::Macro { msg, .. } => msg,
        e => e.to_string(),
    }
}

/// A `session.call {gcode}` is one line.
pub(crate) fn one_line(l: &str) -> Result<(), String> {
    if l.contains(['\n', '\r']) {
        return Err("one G-code line per call".into());
    }
    Ok(())
}

/// The next operation, waiting at most [`POLL`]; an error (the session has
/// been ended) once its driver has been silent for [`SILENT_MAX`].
/// `silent`: for how long it has been so far.
pub(crate) fn next_op(
    m: &Machine,
    s: &mut dyn PluginSession,
    silent: &mut Duration,
) -> Result<Option<SessionNext>, String> {
    let t0 = m.clock().now();
    let next = s.next(POLL);
    // Only the time waited here counts: not an operation's, not a pause's.
    if s.heard() || next.is_some() || !m.queue_health().idle {
        *silent = Duration::ZERO;
        return Ok(next);
    }
    *silent += m.clock().elapsed(t0);
    if *silent < SILENT_MAX {
        return Ok(None);
    }
    let why = format!("sent nothing for {} s", SILENT_MAX.as_secs());
    s.end(&why);
    Err(why)
}

/// A straight move in the machine's coordinates, queued piece by piece.
pub(crate) struct Pieces {
    from: [f64; 4],
    to: [Option<f64>; 3],
    e: Option<f64>,
    feed: f64,
    n: u32,
    next: u32,
}

impl Pieces {
    /// Cut the move; everything the machine checks on its end is checked
    /// here if there are pieces that do not reach it.
    fn cut(
        m: &Machine,
        to: [Option<f64>; 3],
        e: Option<f64>,
        feed: f64,
    ) -> Result<Self, MachineError> {
        let from = m.queued_pose()?;
        let cfg = m.config();
        let de = e.map_or(0.0, |e| e - from[3]);
        let mut n = 1;
        if de > 1e-12 && feed.is_finite() && feed > 0.0 {
            let d: [f64; 3] = std::array::from_fn(|i| to[i].map_or(0.0, |t| (t - from[i]).abs()));
            let path = d.iter().map(|v| v * v).sum::<f64>().sqrt();
            // The feed, or what an axis or the extruder allows of it.
            let mut secs = if path > 1e-9 { path } else { de } / feed;
            for (d, a) in d.iter().zip(&cfg.axes) {
                secs = secs.max(d / a.max_velocity);
            }
            // The limits in force: SET_VELOCITY_LIMIT, and what shaping
            // allows. A low acceleration may never let it reach the feed.
            let l = m.toolhead_limits();
            secs = secs
                .max(path / l.velocity)
                .max(2.0 * (path / l.accel).sqrt());
            for (d, v) in d.iter().zip(m.shaped_limits().axis_velocity) {
                secs = secs.max(d / v);
            }
            if let Some(x) = m.active_toolhead().and_then(|t| t.extruder.as_ref()) {
                let v = if path > 1e-9 {
                    x.max_velocity
                } else {
                    x.max_only_velocity
                };
                secs = secs.max(de / v);
            }
            n = (secs / PIECE_S).ceil().clamp(1.0, 1e6) as u32;
        }
        if n > 1 {
            for a in kiseki_config::Axis::ALL {
                let ac = cfg.axis(a);
                if let Some(v) = to[a.index()]
                    && !(v >= ac.min && v <= ac.max)
                {
                    return Err(MachineError::OutOfLimits {
                        axis: a,
                        value: v,
                        min: ac.min,
                        max: ac.max,
                    });
                }
            }
        }
        Ok(Self {
            from,
            to,
            e,
            feed,
            n,
            next: 1,
        })
    }

    /// Queue the next piece; `true` while more follow.
    pub(crate) fn step(&mut self, m: &Machine) -> Result<bool, MachineError> {
        let (k, n) = (self.next, self.n);
        let at = |from: f64, to: f64| {
            if k == n {
                to
            } else {
                from + (to - from) * f64::from(k) / f64::from(n)
            }
        };
        let to = std::array::from_fn(|i| self.to[i].map(|t| at(self.from[i], t)));
        m.queue_move(to, self.e.map(|e| at(self.from[3], e)), self.feed)?;
        self.next += 1;
        Ok(k < n)
    }
}

/// An operation queued in steps, with the session's stops looked at
/// between them.
enum Steps {
    Arc(ArcRun),
    /// With what the G-code state takes over once its first piece is
    /// queued.
    Line(Pieces, Option<Linear>),
}

impl Interpreter {
    /// Start the plugin command `name` in a session.
    pub(crate) fn open_plugin(
        &self,
        m: &Machine,
        name: &str,
        args: &[Arg],
        job: &str,
    ) -> Result<Box<dyn PluginSession>, MachineError> {
        let call = bind(m, self, name, args, job).map_err(MachineError::Refused)?;
        let host = self
            .plugins
            .as_ref()
            .ok_or_else(|| format!("plugin {} is not running", call.plugin));
        host.and_then(|h| h.0.invoke(call))
            .map_err(|e| MachineError::Refused(format!("{name}: {e}")))
    }

    /// Run a plugin command to its end (outside a job).
    pub(crate) fn run_plugin(
        &mut self,
        m: &Machine,
        name: &str,
        args: &[Arg],
    ) -> Result<Option<String>, MachineError> {
        // What was queued before the command is not the session's: it runs
        // out first, so that the session's end cannot drop any of it.
        m.wait_idle()?;
        let mut s = self.open_plugin(m, name, args, "none")?;
        let out = self
            .run_session(m, &mut *s)
            .map_err(|e| MachineError::Refused(format!("{name}: {e}")))?;
        Ok((!out.is_empty()).then(|| out.join("\n")))
    }

    /// Run a session to its end on this (the command) thread, outside a
    /// job; the toolhead is at rest when it returns. An error is why it did
    /// not end well: broken off ([`Self::macro_check`], its driver gone or
    /// silent), with a planned stop, or its command failed, with the motion
    /// queued run out. The machine keeps its state. So do the heaters, but
    /// for what was accepted and dropped with the motion, and for those the
    /// session raised when its driver is gone ([`crate::outputs`]).
    pub fn run_session(
        &mut self,
        m: &Machine,
        s: &mut dyn PluginSession,
    ) -> Result<Vec<String>, String> {
        let modes = (self.absolute, self.relative_e);
        self.outputs = Some(Outputs::default());
        let r = self.session_loop(m, s);
        // Asked before the end marks the session itself.
        let gone = r.is_err() && s.alive().is_err();
        let r = match r {
            Ok(r) => r,
            Err(why) => Err(broken(m, s, why)),
        };
        if let Some(o) = self.outputs.take() {
            for l in o.finish(m, gone, &s.beside(), &s.others()) {
                s.note(&l);
            }
        }
        (self.absolute, self.relative_e) = modes;
        r
    }

    /// The outer error: the session must be broken off.
    fn session_loop(
        &mut self,
        m: &Machine,
        s: &mut dyn PluginSession,
    ) -> Result<Result<Vec<String>, String>, String> {
        let mut silent = Duration::ZERO;
        loop {
            self.session_stop(m, s)?;
            let op = match next_op(m, s, &mut silent)? {
                None => continue,
                Some(SessionNext::Done(r)) => {
                    let drained = self.session_drain(m, s)?;
                    return Ok(r.and_then(|out| drained.map(|()| out)));
                }
                Some(SessionNext::Op(op)) => op,
            };
            self.session_room(m, s)?;
            let _busy = m.hold_busy();
            match self.session_steps(m, &op) {
                Ok(None) => {}
                Ok(Some(mut run)) => {
                    let r = loop {
                        match self.session_step(m, &mut run) {
                            Ok(true) => self.session_room(m, s)?,
                            Ok(false) => break Ok(Vec::new()),
                            Err(e) => break Err(e.to_string()),
                        }
                    };
                    s.answer(m, r);
                    continue;
                }
                Err(e) => {
                    s.answer(m, Err(e));
                    continue;
                }
            }
            // An operation that waits for the queue: here first, so that
            // the machine's abort flag is raised only with the toolhead at
            // rest or in the operation's own motion.
            let waits = match &op {
                SessionOp::Idle | SessionOp::Home(_) => true,
                SessionOp::Gcode(l) => self.line_waits(m, l),
                SessionOp::Move(_) | SessionOp::Pa(_) => false,
            };
            if waits && let Err(e) = self.session_drain(m, s)? {
                s.answer(m, Err(e));
                continue;
            }
            if waits {
                s.blocking(true)?;
            }
            let r = self.session_op(m, op);
            s.blocking(false)?;
            s.answer(m, r);
        }
    }

    /// Wait until the queue takes one more item, with the stops looked at:
    /// a move then does not wait inside the queue.
    fn session_room(&self, m: &Machine, s: &dyn PluginSession) -> Result<(), String> {
        while !m.wait_queue_room(POLL) {
            self.session_stop(m, s)?;
        }
        self.session_stop(m, s)
    }

    /// `op` as steps, if it is an arc or a straight move.
    fn session_steps(&mut self, m: &Machine, op: &SessionOp) -> Result<Option<Steps>, String> {
        let l = match op {
            SessionOp::Move(p) => {
                return self.move_pieces(m, p).map(|p| Some(Steps::Line(p, None)));
            }
            SessionOp::Gcode(l) => l,
            _ => return Ok(None),
        };
        one_line(l)?;
        if crate::macros::called(&m.config().macros, l).is_some() {
            return Ok(None);
        }
        let run = match parse_line_with(m.config(), l)? {
            Some(Command::Arc {
                xyz,
                e,
                feed,
                centre,
                clockwise,
            }) => self
                .arc_begin(m, xyz, e, feed, centre, clockwise)
                .map(Steps::Arc),
            Some(Command::Move { xyz, e, feed }) => {
                self.forget_dropped_retraction(m);
                self.feed = feed.unwrap_or(self.feed);
                let (absolute, relative_e) = (self.absolute, self.relative_e || !self.absolute);
                let u = self.gcode_offset.get();
                match self.plan_linear(m, xyz, e, absolute, relative_e, u) {
                    // Only an F: run as any line.
                    Ok(l) if !l.moves() => return Ok(None),
                    Ok(l) => Pieces::cut(m, l.target, l.e, l.speed)
                        .map(|p| Steps::Line(p, Some(l)))
                        .map_err(|e| self.name_the_hop(e)),
                    Err(e) => Err(e),
                }
            }
            _ => return Ok(None),
        };
        self.lines += 1;
        run.map(Some).map_err(|e| e.to_string())
    }

    fn session_step(&mut self, m: &Machine, run: &mut Steps) -> Result<bool, MachineError> {
        match run {
            Steps::Arc(a) => self.arc_step(m, a),
            Steps::Line(p, l) => {
                let more = p.step(m).map_err(|e| self.name_the_hop(e))?;
                if let Some(l) = l.take() {
                    self.linear_queued(&l);
                }
                self.forget_dropped_retraction(m);
                Ok(more)
            }
        }
    }

    /// Whether a line may wait on the machine (a macro may hold any line).
    fn line_waits(&self, m: &Machine, l: &str) -> bool {
        crate::macros::called(&m.config().macros, l).is_some()
            || matches!(parse_line_with(m.config(), l), Ok(Some(c))
                if crate::job::flushes(&c) || matches!(c, Command::TemperatureWait { .. }))
    }

    /// Why the session must end now.
    fn session_stop(&self, m: &Machine, s: &dyn PluginSession) -> Result<(), String> {
        if let Some(why) = crate::macros::machine_stop(m, false) {
            return Err(why);
        }
        if let Some(c) = &self.macro_check {
            (c.0)()?;
        }
        s.alive()
    }

    /// `idle`: the outer error is a stop of the session, the inner one the
    /// call's.
    fn session_drain(
        &mut self,
        m: &Machine,
        s: &dyn PluginSession,
    ) -> Result<Result<(), String>, String> {
        let t = match m.begin_drain() {
            Ok(t) => t,
            Err(e) => return Ok(Err(e.to_string())),
        };
        loop {
            self.session_stop(m, s)?;
            match m.poll_drain(&t) {
                Ok(true) => return Ok(Ok(())),
                Ok(false) => m.clock().sleep(DRAIN_POLL),
                Err(e) => return Ok(Err(e.to_string())),
            }
        }
    }

    /// Run one operation to where it is accepted.
    pub(crate) fn session_op(&mut self, m: &Machine, op: SessionOp) -> Result<Vec<String>, String> {
        let c = match op {
            SessionOp::Move(p) => {
                let mut p = self.move_pieces(m, &p)?;
                while p.step(m).map_err(|e| e.to_string())? {}
                return Ok(Vec::new());
            }
            SessionOp::Pa(p) => Command::PressureAdvance {
                advance: p.advance,
                smooth_time: p.smooth_time,
            },
            SessionOp::Home(p) => home_command(&p.axes)?,
            SessionOp::Idle => Command::WaitIdle,
            SessionOp::Gcode(l) => {
                one_line(&l)?;
                return self
                    .run_line(m, &l, 1)
                    .map(|o| o.into_iter().collect())
                    .map_err(line_error);
            }
        };
        self.execute(m, c)
            .map(|o| o.into_iter().collect())
            .map_err(|e| e.to_string())
    }

    /// `session.call {move}` checked and cut.
    pub(crate) fn move_pieces(&self, m: &Machine, p: &SessionMove) -> Result<Pieces, String> {
        let to = [p.x, p.y, p.z, p.e];
        if to.iter().all(Option::is_none) {
            return Err("move: no target given (x, y, z, e in mm)".into());
        }
        if to.iter().flatten().any(|v| !v.is_finite()) {
            return Err("move: targets must be finite numbers (mm)".into());
        }
        if !(p.feed.is_finite() && p.feed > 0.0) {
            return Err("move: feed must be finite and above 0 (mm/s)".into());
        }
        if self.stretch.is_some() {
            return Err("move: the job is inside an excluded object".into());
        }
        Pieces::cut(m, [p.x, p.y, p.z], p.e, p.feed).map_err(|e| e.to_string())
    }
}

/// `home` as the command.
pub(crate) fn home_command(axes: &[String]) -> Result<Command, String> {
    axes.iter()
        .map(|a| {
            kiseki_config::Axis::parse(a)
                .ok_or_else(|| format!("home: unknown axis `{a}` (x, y, z)"))
        })
        .collect::<Result<_, _>>()
        .map(Command::Home)
}

/// Break a session off: closed first (its script hears of it), then the
/// queued motion ends in a planned stop. A fault has ended it already.
fn broken(m: &Machine, s: &mut dyn PluginSession, why: String) -> String {
    s.end(&why);
    if m.state() == State::Ready
        && let Err(e) = m.stop_motion("session ended")
    {
        return format!("{why} (stopping: {e})");
    }
    why
}
