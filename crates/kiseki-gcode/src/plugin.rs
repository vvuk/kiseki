// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sessions on the command thread: a series of operations that arrive one
//! at a time from outside (a plugin's command served by its extension
//! host, or a client's `session.open`), run through the caller's
//! [`Interpreter`] with accepted semantics: a move is answered once it is
//! in the motion queue, so a series of moves is one lookahead run
//! (`docs/dev/09-host.md`, "Sessions and extension hosts").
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
use kiseki_config::macros::{Arg, Macros, Named, Value, line};
use kiseki_machine::{Machine, MachineError, QueueHealth, State};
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
    /// The command runs beside the motion (`during-job` in the manifest);
    /// `None`: it has the machine to itself.
    pub still: Option<Still>,
}

/// How a command that promised not to move runs. Its session takes no
/// operation, and its plugin nothing else that changes the machine but the
/// controls of its stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Still {
    /// The controls that it sets hold from the first move queued after it.
    /// Else from the next move handed to the motors.
    pub in_order: bool,
    /// The longest wait for a plugin that is starting; `None`: as for any
    /// command.
    pub wait: Option<Duration>,
}

/// The longest that a job waits for a command beside its motion.
const STILL_MAX: Duration = Duration::from_secs(1);
/// The same with nothing in motion, where the wait stops nothing.
const STILL_IDLE_MAX: Duration = Duration::from_secs(5);
/// Left of the time to the next move that is due.
const STILL_SPARE: Duration = Duration::from_millis(100);
/// What all commands together may hold up the start of a run of motion.
const STILL_RESERVE: Duration = Duration::from_millis(100);
/// After a command that ran out of time the queue has recovered with this much time to the next move that is due.
const RECOVERED: Duration = Duration::from_millis(500);
/// What a job with such commands has in hand when its motion begins, or one
/// right after the start would find no time.
const STILL_START: Duration = Duration::from_millis(200);
/// No command is begun with less time than this: its plugin could hardly
/// answer.
const STILL_LEAST: Duration = Duration::from_millis(20);
/// Why one is not begun.
const NO_TIME: &str = "too little motion is queued to wait for its plugin";

/// Before a job (`begins`) and after it: what its motion begins with, if the
/// config has commands that run beside it.
pub(crate) fn job_starts_with(m: &Machine, begins: bool) {
    let cfg = m.config();
    let mut all = cfg.plugins.iter().flat_map(|p| &p.manifest.commands);
    if all.any(|c| c.during_job) {
        m.begin_motion_with(if begins { STILL_START } else { Duration::ZERO });
    }
}

/// How long a job may still wait for commands beside its motion, so that they
/// never stop it, however many there are.
#[derive(Debug)]
pub(crate) struct Patience {
    /// What is left of [`STILL_RESERVE`] for holding up the start of the
    /// motion.
    reserve: Duration,
    /// The runs of motion before the one whose start that is.
    run: Option<u64>,
    /// The last command ran out of time: none is begun before the queue has
    /// recovered.
    late: bool,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            reserve: STILL_RESERVE,
            run: None,
            late: false,
        }
    }
}

impl Patience {
    /// How long the job may wait for a command now, and how much of that is not
    /// taken from the reserve; `None`: not at all. `runs`: how many runs of
    /// motion have begun.
    fn now(&mut self, q: &QueueHealth, runs: u64) -> Option<(Duration, Duration)> {
        if q.idle || (q.gathering && self.run != Some(runs)) {
            // The next run, also after a command that was late in the last.
            *self = Self {
                run: q.gathering.then_some(runs),
                ..Self::default()
            };
        }
        if q.idle {
            return Some((STILL_IDLE_MAX, STILL_IDLE_MAX));
        }
        self.late &= q.spare < RECOVERED;
        if self.late {
            return None;
        }
        // Measured anew for each command, so that all of them together take no
        // more than there is.
        let free = q.spare.saturating_sub(STILL_SPARE).min(STILL_MAX);
        // What has not begun to move can wait and is not stopped.
        let most = match q.gathering {
            true => free.max(self.reserve),
            false => free,
        };
        (most >= STILL_LEAST).then_some((most, free))
    }

    /// A command took `t` of what [`Self::now`] had said.
    fn waited(&mut self, t: Duration, (most, free): (Duration, Duration)) {
        self.reserve = self.reserve.saturating_sub(t.saturating_sub(free));
        self.late |= t >= most;
    }
}

/// Why a command beside a job's motion did not come to its end.
pub(crate) enum NotRun {
    /// Its parameters are wrong.
    Bad(String),
    /// Its plugin does not run, or did not answer in time.
    NoAnswer(Unanswered),
}

/// Why there is no answer, and whether the command had set a control before:
/// that holds.
pub(crate) struct Unanswered {
    why: String,
    acted: bool,
}

impl From<String> for Unanswered {
    fn from(why: String) -> Self {
        Self { why, acted: false }
    }
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)?;
        match self.acted {
            true => f.write_str(", after it had set a control, which holds"),
            false => Ok(()),
        }
    }
}

/// The commands beside its motion that a job went on without. The log gets the
/// first one and a number now and then, in a print of any length a few lines.
#[derive(Debug)]
pub(crate) struct Skipped {
    /// How many of each command, and how many of these had set a control.
    count: BTreeMap<String, (u64, u64)>,
    /// Those that the log does not have yet.
    untold: u64,
    /// The next entry comes no sooner, and the one after that when `pause` has
    /// passed: it doubles.
    next: Option<Instant>,
    pause: Duration,
}

impl Default for Skipped {
    fn default() -> Self {
        Self {
            count: BTreeMap::new(),
            untold: 0,
            next: None,
            pause: Duration::from_secs(60),
        }
    }
}

impl Skipped {
    /// The job goes on without a line of `command`, for the reason `why`: what
    /// to log, if it is time for it.
    pub(crate) fn note(&mut self, now: Instant, command: &str, why: &Unanswered) -> Option<String> {
        let n = self.count.entry(command.into()).or_default();
        *n = (n.0 + 1, n.1 + u64::from(why.acted));
        if self.next.is_some_and(|t| now < t) {
            self.untold += 1;
            return None;
        }
        self.next = Some(now + self.pause);
        self.pause *= 2;
        let more = match std::mem::take(&mut self.untold) {
            0 => String::new(),
            n => format!(" ({n} more since the last such entry)"),
        };
        Some(format!(
            "{command}: {why}; the print goes on without it{more}"
        ))
    }

    /// For the end of the job: how many lines of which command.
    pub(crate) fn summary(&self) -> Option<String> {
        let one = |(command, (n, acted)): (&String, &(u64, u64))| match acted {
            0 => format!("{command} {n}"),
            a => format!("{command} {n} ({a} after it had set a control, which holds)"),
        };
        let each: Vec<_> = self.count.iter().map(one).collect();
        (!each.is_empty()).then(|| {
            format!(
                "plugin commands skipped, the print went on without them: {}",
                each.join(", ")
            )
        })
    }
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
    /// Whether a command beside the motion has set a control.
    fn acted(&self) -> bool;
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
    /// A warning for the event log.
    fn warn(&self, text: &str);
}

/// A shared [`PluginHost`] (an [`Interpreter`] field).
#[derive(Clone)]
pub struct PluginHostRef(pub Arc<dyn PluginHost>);

impl std::fmt::Debug for PluginHostRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PluginHostRef")
    }
}

/// [`parse_line`] with the plugin commands of `cfg` (a line that calls one
/// is a [`Command::Plugin`]) and the new names of its overridden built-in
/// commands.
pub fn parse_line_with(cfg: &PrinterConfig, text: &str) -> Result<Option<Command>, String> {
    if !cfg.plugins.is_empty()
        && let line::TextLine::Macro(name, args) =
            line::text_line(text, &|n| cfg.plugin_command(n).map(|_| Named::Macro))
    {
        let args = args.map_err(|e| format!("{name}: {e}"))?;
        return Ok(Some(plugin_call(cfg, name, args)));
    }
    parse_renamed(&cfg.macros, text)
}

/// [`parse_line`] with the new names of the overridden built-in commands
/// (`rename-previous=`).
pub fn parse_renamed(macros: &Macros, text: &str) -> Result<Option<Command>, String> {
    if !macros.renamed.is_empty() {
        match line::text_line(text, &|n| macros.named(n)) {
            line::TextLine::Extended(n, args) => {
                if let Some(b) = macros.builtin(&n) {
                    let args = args.map_err(|e| format!("{n}: {e}"))?;
                    return crate::parse_call(b, &args).map(Some);
                }
            }
            line::TextLine::Classic(t) => {
                if let Some(own) = macros.own_name(&t) {
                    return parse_line(&own);
                }
            }
            _ => {}
        }
    }
    parse_line(text)
}

/// The built-in command a line names, whatever its arguments, also by the
/// new name `rename-previous=` gave it, and also when a macro overrides it.
pub fn builtin_name(macros: &Macros, text: &str) -> Option<String> {
    let names = |n: &str| macros.builtin(n).map(Named::Renamed);
    match line::text_line(text, &names) {
        line::TextLine::Extended(n, _) => Some(macros.builtin(&n).map_or(n, str::to_string)),
        line::TextLine::Classic(t) => {
            let t = macros.own_name(&t).unwrap_or(t);
            line::classic_name(&t).map(|(n, _)| n)
        }
        _ => None,
    }
}

/// A call of the plugin command `name` of `cfg`.
pub(crate) fn plugin_call(cfg: &PrinterConfig, name: String, args: Vec<Arg>) -> Command {
    let still = cfg.plugin_command(&name).is_some_and(|(_, c)| c.during_job);
    Command::Plugin { name, args, still }
}

/// Bind a call of the plugin command `name` (`job`: the job's state word).
pub fn bind(
    m: &Machine,
    it: &Interpreter,
    name: &str,
    args: &[Arg],
    job: &str,
) -> Result<PluginCall, String> {
    let cfg = m.config();
    let (p, c) = cfg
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
        still: None,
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
        self.invoke(call)
            .map_err(|e| MachineError::Refused(format!("{name}: {e}")))
    }

    /// A warning about a command beside the motion, for the event log.
    pub(crate) fn warn_beside(&self, text: &str) {
        if let Some(p) = &self.plugins {
            p.0.warn(text);
        }
    }

    fn invoke(&self, call: PluginCall) -> Result<Box<dyn PluginSession>, String> {
        match &self.plugins {
            Some(h) => h.0.invoke(call),
            None => Err(format!("plugin {} is not running", call.plugin)),
        }
    }

    /// Run the plugin command `name` beside the motion of the job in the
    /// state `job`, which feeds the queue no more until this returns: as long
    /// as `patience` has at most, the start of its plugin included.
    /// `in_order`: see [`Still`]. `stop`: why the job has to go on at once. The
    /// inner result is the command's own.
    pub(crate) fn run_still(
        &self,
        m: &Machine,
        (name, args): (&str, &[Arg]),
        job: &str,
        in_order: bool,
        patience: &mut Patience,
        stop: &dyn Fn() -> Option<String>,
    ) -> Result<Result<Vec<String>, String>, NotRun> {
        let mut call = bind(m, self, name, args, job).map_err(NotRun::Bad)?;
        let q = m.queue_health();
        let Some((most, free)) = patience.now(&q, m.motion_stats().runs) else {
            return Err(NotRun::NoAnswer(NO_TIME.to_string().into()));
        };
        call.still = Some(Still {
            in_order,
            wait: Some(most),
        });
        let from = m.clock().now();
        if q.gathering {
            m.motion_follows(most);
        }
        let r = self.invoke(call).map_err(|e| NotRun::NoAnswer(e.into()));
        let r = r.and_then(|mut s| still_end(m, &mut *s, (from, most), stop));
        patience.waited(m.clock().elapsed(from), (most, free));
        r
    }

    /// Run a plugin command to its end (outside a job).
    pub(crate) fn run_plugin(
        &mut self,
        m: &Machine,
        name: &str,
        args: &[Arg],
        still: bool,
    ) -> Result<Option<String>, MachineError> {
        let refused = |e: String| MachineError::Refused(format!("{name}: {e}"));
        let text = |out: Vec<String>| (!out.is_empty()).then(|| out.join("\n"));
        if still {
            let mut call = bind(m, self, name, args, "none").map_err(MachineError::Refused)?;
            call.still = Some(Still {
                in_order: true,
                wait: None,
            });
            let mut s = self.invoke(call).map_err(refused)?;
            loop {
                if let Err(why) = self.session_stop(m, &*s) {
                    s.end(&why);
                    return Err(refused(why));
                }
                if let Some(r) = still_next(m, &mut *s, POLL) {
                    return r.map(text).map_err(refused);
                }
            }
        }
        // What was queued before the command is not the session's: it runs
        // out first, so that the session's end cannot drop any of it.
        m.wait_idle()?;
        let mut s = self.open_plugin(m, name, args, "none")?;
        self.run_session(m, &mut *s).map(text).map_err(refused)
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
        let run = match parse_line_with(&m.config(), l)? {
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
            || matches!(parse_line_with(&m.config(), l), Ok(Some(c))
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

/// The end of a command beside a job's motion, `most` after `from` at the
/// latest: then, and when `stop` says so, it is broken off.
fn still_end(
    m: &Machine,
    s: &mut dyn PluginSession,
    (from, most): (Instant, Duration),
    stop: &dyn Fn() -> Option<String>,
) -> Result<Result<Vec<String>, String>, NotRun> {
    let not_run = |s: &dyn PluginSession, why: String| {
        let acted = s.acted();
        NotRun::NoAnswer(Unanswered { why, acted })
    };
    loop {
        let left = most.saturating_sub(m.clock().elapsed(from));
        let why = if left.is_zero() {
            Some(format!("no answer within {:.2} s", most.as_secs_f64()))
        } else {
            stop()
        };
        if let Some(why) = why {
            s.end(&why);
            return Err(not_run(s, why));
        }
        s.alive().map_err(|why| not_run(s, why))?;
        if let Some(r) = still_next(m, s, left.min(POLL)) {
            return Ok(r);
        }
    }
}

/// The end of a command beside the motion, waiting at most `wait` for it.
fn still_next(
    m: &Machine,
    s: &mut dyn PluginSession,
    wait: Duration,
) -> Option<Result<Vec<String>, String>> {
    match s.next(wait)? {
        SessionNext::Done(r) => Some(r),
        // The host has refused it before.
        SessionNext::Op(_) => {
            s.answer(m, Err("the command said that it does not move".into()));
            None
        }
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
