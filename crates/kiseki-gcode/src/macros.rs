// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Running extended G-code macros (`docs/extensions-proposal.md` section
//! 4): a layer in front of the interpreter that yields ordinary G-code
//! lines, one step at a time.
//!
//! A macro is compiled when the config loads (`kiseki_config::macros`).
//! [`MacroRun`] walks its steps lazily: each [`MacroRun::next`] does one
//! step and evaluates that step's expressions then, against live state, so
//! an `IF {printer.toolhead.homed.z}` after a `G28` sees the homing. A classic
//! G-code line comes out as text ([`Yield::Line`]) that the caller parses
//! and executes as any line of a file. A line with `KEY=VALUE` parameters
//! was compiled to structure: its values are evaluated to typed arguments
//! and handed over directly, to another macro (entered here, depth-capped)
//! or to a built-in extended command ([`Yield::Command`], parsed by
//! [`crate::parse_call`]), never written out and lexed again.
//!
//! Each `next` does exactly one step, and every loop that runs a macro
//! looks at its stop events before each `next`, control steps included:
//! the job runner (`job.rs` `run_macro`: cancel, pause, console lines,
//! machine fault), a console macro during a job (`job.rs`
//! `console_macro`: the job's cancel, machine fault) and the interpreter
//! (`Interpreter::run_macro`: the caller's check, in the daemon
//! `machine.abort` and shutdown, and machine fault). The `WHILE` passes of
//! a run share one budget ([`MAX_WHILE_PASSES`]), so a spin in nested
//! loops ends after a bounded number of steps even if nobody stops it.
//!
//! Modal state: when a macro ends (normally, by `ABORT`, or by a failed
//! line) `G90`/`G91` and `M82`/`M83` are set back to what they were when
//! it started, unless its node says `restore-modes=#false`
//! ([`kiseki_config::macros::RESTORE_MODES_DEFAULT`], ASSUMED).

use crate::Interpreter;
use kiseki_config::macros::{
    Arg, Env, MAX_CALL_DEPTH, MAX_WHILE_PASSES, MacroDef, Macros, Num, StateRef, StepKind, Value,
    WordT, line,
};
use kiseki_machine::Machine;
use std::sync::Arc;

/// What a step gives the caller.
#[derive(Debug, Clone, PartialEq)]
pub enum Yield {
    /// An ordinary (classic) G-code line to execute.
    Line(String),
    /// A built-in extended command (or a harmless unknown word) from
    /// evaluated arguments: the call's text form (for messages) and the
    /// command, or why its arguments are refused.
    Command(String, Result<crate::Command, String>),
    /// `ECHO` text.
    Echo(String),
    /// `PROGRESS`: fraction 0..1 and text.
    Progress(f64, String),
    /// A control step ran; nothing to do (a point to look at pause and
    /// cancel).
    Step,
}

impl Yield {
    /// A [`Yield::Line`] or [`Yield::Command`]: its text and its command
    /// ([`crate::parse_line`] of the line).
    pub fn parsed(&self) -> Option<(&str, Result<Option<crate::Command>, String>)> {
        match self {
            Yield::Line(t) => Some((t, crate::parse_line(t))),
            Yield::Command(t, c) => Some((t, c.clone().map(Some))),
            _ => None,
        }
    }
}

struct Frame {
    def: Arc<MacroDef>,
    params: Vec<Value>,
    locals: Vec<Option<Value>>,
    pc: usize,
    /// The line of the step running now.
    line: usize,
    /// `absolute`, `relative_e` at entry.
    modes: (bool, bool),
}

/// The state a macro's expressions read.
pub struct StateView<'a> {
    /// The machine.
    pub m: &'a Machine,
    /// The interpreter the macro runs through (G-code coordinates, E).
    pub it: &'a Interpreter,
    /// `printer.job.state`: the job's state in the object model's words
    /// ([`crate::job::JobState::word`]), `none` outside a job.
    pub job: &'a str,
}

impl StateView<'_> {
    fn read(&self, r: &StateRef) -> Result<Value, String> {
        const AX: [&str; 4] = ["x", "y", "z", "e"];
        // Machine values are f64: the shortest decimal that round-trips.
        let num = |x: f64| Num::from_f64(x).map(Value::Number);
        match r {
            StateRef::Position(3) => num(self.it.e),
            StateRef::Position(i) => {
                let i = (*i).min(2);
                if !self.m.homed()[i] {
                    return Err(format!(
                        "printer.toolhead.position.{}: the axis is not homed",
                        AX[i]
                    ));
                }
                let q = self.m.queued_pose().map_err(|e| e.to_string())?;
                num(self.it.logical(&q, i))
            }
            StateRef::LivePosition(i) => {
                let i = (*i).min(2);
                self.m.position().toolhead[i]
                    .ok_or_else(|| {
                        format!(
                            "printer.toolhead.live_position.{}: the axis is not homed",
                            AX[i]
                        )
                    })
                    .and_then(num)
            }
            StateRef::Homed(i) => Ok(Value::Bool(self.m.homed()[(*i).min(2)])),
            StateRef::Extruder(i) => {
                let f = if *i == 0 {
                    "filament_diameter"
                } else {
                    "nozzle_diameter"
                };
                let x =
                    self.m.config().extruder.as_ref().ok_or_else(|| {
                        format!("printer.toolhead.{f}: this config has no extruder")
                    })?;
                num(if *i == 0 {
                    x.filament_diameter
                } else {
                    x.nozzle_diameter
                })
            }
            StateRef::MachineState => Ok(Value::Str(state_name(&self.m.state()))),
            StateRef::JobState => Ok(Value::Str(self.job.to_string())),
            StateRef::GcodeOffset(i) => num(self.it.gcode_offset.get()[(*i).min(2)]),
            StateRef::HeaterTemp(n) | StateRef::HeaterTarget(n) => {
                let h = self
                    .m
                    .temperatures()
                    .into_iter()
                    .find(|h| &h.name == n)
                    .ok_or_else(|| format!("no heater `{n}`"))?;
                if matches!(r, StateRef::HeaterTarget(_)) {
                    num(h.target)
                } else {
                    h.temp
                        .ok_or_else(|| {
                            format!("printer.heaters.{n}.temp: heater `{n}` has no reading")
                        })
                        .and_then(num)
                }
            }
            StateRef::FanDuty(n) => self
                .m
                .fans()
                .into_iter()
                .find(|f| &f.name == n)
                .ok_or_else(|| format!("no fan `{n}`"))
                .and_then(|f| num(f.duty)),
            StateRef::SensorTemp(n) => self
                .m
                .sensors()
                .into_iter()
                .find(|s| &s.name == n)
                .and_then(|s| s.temp)
                .ok_or_else(|| format!("printer.sensors.{n}.temp: sensor `{n}` has no reading"))
                .and_then(num),
            StateRef::Motion(i) => {
                let l = self.m.toolhead_limits();
                num(match i {
                    0 => l.velocity,
                    1 => l.accel,
                    _ => l.square_corner_velocity,
                })
            }
            StateRef::LastMoveCruise => {
                let (n, cruise) = self.m.last_queued_move();
                let fresh = !self.it.in_job || n > self.it.moves_before_job;
                match cruise {
                    Some(v) if fresh => num(v),
                    _ if self.it.in_job => Err(
                        "printer.motion.last_move.cruise: no move queued in this job yet".into(),
                    ),
                    _ => Err("printer.motion.last_move.cruise: no move queued".into()),
                }
            }
            StateRef::ShaperType(i) | StateRef::ShaperFrequency(i) | StateRef::ShaperDamping(i) => {
                let sh = self.m.shapers();
                let ax = if *i == 0 { "x" } else { "y" };
                let s = if *i == 0 { sh.x } else { sh.y };
                match (r, s) {
                    (StateRef::ShaperType(_), None) => Ok(Value::Str("none".into())),
                    (StateRef::ShaperType(_), Some(s)) => Ok(Value::Str(s.kind.name().into())),
                    (_, None) => Err(format!(
                        "printer.shaper.{ax}.{}: no input shaper on {}",
                        if matches!(r, StateRef::ShaperFrequency(_)) {
                            "frequency"
                        } else {
                            "damping"
                        },
                        ax.to_ascii_uppercase()
                    )),
                    (StateRef::ShaperFrequency(_), Some(s)) => num(s.frequency),
                    (_, Some(s)) => num(s.damping),
                }
            }
        }
    }
}

/// `ready`, `faulted`, ... (the first word of the state's text).
fn state_name(s: &kiseki_machine::State) -> String {
    let t = s.to_string();
    t.split([' ', ':', '('])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

struct FrameEnv<'a> {
    f: &'a Frame,
    view: &'a StateView<'a>,
}

impl Env for FrameEnv<'_> {
    fn param(&self, i: usize) -> Value {
        self.f
            .params
            .get(i)
            .cloned()
            .unwrap_or(Value::Number(Num::ZERO))
    }
    fn local(&self, slot: usize) -> Option<Value> {
        self.f.locals.get(slot).cloned().flatten()
    }
    fn state(&self, r: &StateRef) -> Result<Value, String> {
        self.view.read(r)
    }
}

struct DefaultEnv<'a>(&'a StateView<'a>);

impl Env for DefaultEnv<'_> {
    fn param(&self, _: usize) -> Value {
        Value::Number(Num::ZERO)
    }
    fn local(&self, _: usize) -> Option<Value> {
        None
    }
    fn state(&self, r: &StateRef) -> Result<Value, String> {
        self.0.read(r)
    }
}

/// A running macro (and the macros it called).
pub struct MacroRun {
    frames: Vec<Frame>,
    /// `WHILE` passes of this run so far, every loop of every level.
    passes: u32,
    /// Steps done (each [`MacroRun::next`] does at most one).
    steps: u64,
}

impl MacroRun {
    /// Start `def` with the call's arguments; parameters are bound (and
    /// defaults evaluated) now. Errors name the macro.
    pub fn start(
        def: Arc<MacroDef>,
        args: &[Arg],
        m: &Machine,
        it: &Interpreter,
        job: &str,
    ) -> Result<Self, String> {
        let mut r = MacroRun {
            frames: Vec::new(),
            passes: 0,
            steps: 0,
        };
        r.enter(def, args, &StateView { m, it, job })?;
        Ok(r)
    }

    fn enter(
        &mut self,
        def: Arc<MacroDef>,
        args: &[Arg],
        view: &StateView<'_>,
    ) -> Result<(), String> {
        if self.frames.len() >= MAX_CALL_DEPTH {
            return Err(format!(
                "{}: macros nested deeper than {MAX_CALL_DEPTH}",
                def.name
            ));
        }
        let params = def
            .bind(args, |e| e.eval(&DefaultEnv(view)))
            .map_err(|e| format!("{}: {e}", def.name))?;
        self.frames.push(Frame {
            locals: vec![None; def.locals.len()],
            line: def.origin.line,
            def,
            params,
            pc: 0,
            modes: (view.it.absolute, view.it.relative_e),
        });
        Ok(())
    }

    /// Steps done so far (each [`Self::next`] does at most one, so a
    /// caller that looks at its stop events before every `next` looks at
    /// them before every step).
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Macros running, innermost last.
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Where the macro is: `NAME (file:line)`, then one `called from` per
    /// level.
    pub fn location(&self) -> String {
        let mut s = String::new();
        for (i, f) in self.frames.iter().rev().enumerate() {
            let at = format!("{} ({}:{})", f.def.name, f.def.file.display(), f.line);
            if i == 0 {
                s = at;
            } else {
                s += &format!(", called from {at}");
            }
        }
        s
    }

    /// The macro ended early (an error, `ABORT`, a cancel): every running
    /// level sets its modes back, innermost first.
    pub fn unwind(&mut self, it: &mut Interpreter) {
        while let Some(f) = self.frames.pop() {
            if f.def.restore_modes {
                (it.absolute, it.relative_e) = f.modes;
            }
        }
    }

    /// One step. `Ok(None)`: the macro has ended (modes set back). An
    /// error (a run error, `ABORT`) leaves the run to [`Self::unwind`]; its
    /// text is the message without the location.
    pub fn next(
        &mut self,
        m: &Machine,
        it: &mut Interpreter,
        job: &str,
    ) -> Result<Option<Yield>, String> {
        loop {
            let Some(f) = self.frames.last_mut() else {
                return Ok(None);
            };
            let Some(step) = f.def.steps.get(f.pc).cloned() else {
                let f = self.frames.pop();
                if let Some(f) = f
                    && f.def.restore_modes
                {
                    (it.absolute, it.relative_e) = f.modes;
                }
                if self.frames.is_empty() {
                    return Ok(None);
                }
                continue;
            };
            f.line = step.line;
            f.pc += 1;
            self.steps += 1;
            let f = self.frames.last_mut().ok_or("internal: no frame")?;
            let view = StateView { m, it, job };
            let env = FrameEnv { f, view: &view };
            let y = match &step.kind {
                StepKind::Command(t) => Yield::Line(t.render(&env)?),
                StepKind::Call(c) => {
                    let macros = &m.config().macros;
                    let (word, text) = match &c.word {
                        WordT::Named(n) => (n.clone(), None),
                        WordT::Computed { word, text } => {
                            let w = word.render(&env)?;
                            if w.is_empty()
                                || !w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            {
                                return Err(format!(
                                    "the computed command word `{w}` is not one word (letters, digits, `_`)"
                                ));
                            }
                            (w, Some(text))
                        }
                    };
                    // The rest of the line as text (`ECHO`, `ABORT`,
                    // `PROGRESS`, a classic command): only a computed word
                    // can turn out to be one.
                    let text = || text.map_or(Ok(String::new()), |t| t.render(&env));
                    match line::classify(&word, line::Next::End, &|n| macros.get(n).is_some()) {
                        line::Class::Control(w) => {
                            return Err(format!(
                                "a computed command word cannot be `{w}`; control lines must be written out"
                            ));
                        }
                        line::Class::Directive(d) => directive(&d, text()?)?,
                        line::Class::Macro(n) => {
                            let def = macros
                                .get(&n)
                                .cloned()
                                .ok_or_else(|| format!("no macro `{n}`"))?;
                            // A call through a computed word is not seen by
                            // the load-time recursion check: the depth
                            // limit stops a self-call.
                            let args = c.args(&env)?;
                            self.enter(def, &args, &view)?;
                            Yield::Step
                        }
                        line::Class::Extended(n) => {
                            let args = c.args(&env)?;
                            Yield::Command(call_text(&n, &args), crate::parse_call(&n, &args))
                        }
                        line::Class::Unknown(n) => {
                            let args = c.args(&env)?;
                            Yield::Command(call_text(&n, &args), Ok(crate::Command::Unknown(n)))
                        }
                        // A classic word (`G4`): the line as written, for
                        // the classic parser.
                        line::Class::Classic | line::Class::Computed => {
                            let t = text()?;
                            Yield::Line(if t.is_empty() {
                                word
                            } else {
                                format!("{word} {t}")
                            })
                        }
                    }
                }
                StepKind::Echo(t) => Yield::Echo(t.render(&env)?),
                StepKind::Abort(t) => return Err(format!("ABORT: {}", t.render(&env)?)),
                StepKind::Progress(e, t) => {
                    let x = match e.eval(&env)? {
                        Value::Number(x) => x.to_f64(),
                        _ => 0.0,
                    };
                    progress(x, t.render(&env)?)
                }
                StepKind::Let(sets) => {
                    // In order: each value sees the assignments before it
                    // on the same line.
                    for (s, e) in sets {
                        let v = {
                            let f = self.frames.last().ok_or("internal: no frame")?;
                            e.eval(&FrameEnv { f, view: &view })?
                        };
                        let f = self.frames.last_mut().ok_or("internal: no frame")?;
                        if let Some(l) = f.locals.get_mut(*s) {
                            *l = Some(v);
                        }
                    }
                    Yield::Step
                }
                StepKind::If { cond, else_to } => {
                    let go = matches!(cond.eval(&env)?, Value::Bool(true));
                    if !go {
                        self.top()?.pc = *else_to;
                    }
                    Yield::Step
                }
                StepKind::Jump(to) => {
                    self.top()?.pc = *to;
                    Yield::Step
                }
                StepKind::While { cond, end } => {
                    let go = matches!(cond.eval(&env)?, Value::Bool(true));
                    if go {
                        // One budget for the whole run (nested loops and
                        // called macros included): an empty spin ends in
                        // a bounded number of steps whatever the nesting.
                        self.passes += 1;
                        if self.passes > MAX_WHILE_PASSES {
                            return Err(format!(
                                "the WHILE on line {} would run pass {}: a macro run (with the macros it calls) may make {MAX_WHILE_PASSES} WHILE passes in all",
                                step.line, self.passes
                            ));
                        }
                    } else {
                        self.top()?.pc = *end;
                    }
                    Yield::Step
                }
                StepKind::Loop(head) => {
                    self.top()?.pc = *head;
                    Yield::Step
                }
            };
            return Ok(Some(y));
        }
    }

    fn top(&mut self) -> Result<&mut Frame, String> {
        self.frames
            .last_mut()
            .ok_or_else(|| "internal: no frame".to_string())
    }
}

/// Why a macro run must end now because of the machine (`None`: it may go
/// on): the machine faulted (an emergency stop, a device fault, a failed
/// move) or shut down since the run started (`was_stopped`: it already
/// was then, and a macro that only reads or echoes may still run).
pub fn machine_stop(m: &Machine, was_stopped: bool) -> Option<String> {
    if was_stopped {
        return None;
    }
    match m.state() {
        kiseki_machine::State::Faulted(r) => Some(format!("machine faulted: {r}")),
        kiseki_machine::State::Shutdown => Some("machine shut down".into()),
        _ => None,
    }
}

/// Whether the machine is faulted or shut down now (the `was_stopped` of
/// [`machine_stop`] at a run's start).
pub fn is_stopped(m: &Machine) -> bool {
    matches!(
        m.state(),
        kiseki_machine::State::Faulted(_) | kiseki_machine::State::Shutdown
    )
}

/// `PROGRESS`: the fraction clamped to 0..1.
fn progress(x: f64, text: String) -> Yield {
    Yield::Progress(x.clamp(0.0, 1.0), text)
}

/// `ECHO`, `ABORT` or `PROGRESS` reached through a computed command word:
/// the rest of the line is the text; `PROGRESS` takes its first word as
/// the fraction.
fn directive(d: &str, text: String) -> Result<Yield, String> {
    match d {
        "ECHO" => Ok(Yield::Echo(text)),
        "ABORT" => Err(format!("ABORT: {text}")),
        _ => {
            let (f, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
            let x = f
                .parse::<f64>()
                .map_err(|_| format!("PROGRESS: `{f}` is not a fraction"))?;
            Ok(progress(x, rest.trim_start().to_string()))
        }
    }
}

/// A call written out for messages: the word and [`line::args_text`].
fn call_text(word: &str, args: &[Arg]) -> String {
    if args.is_empty() {
        word.to_string()
    } else {
        format!("{word} {}", line::args_text(args))
    }
}

/// A macro call read from a line: the macro and its arguments, or why
/// they do not lex.
pub type Called = (Arc<MacroDef>, Result<Vec<Arg>, String>);

/// The macro of the machine's config a line calls, if any: the macro and
/// its arguments, or why they do not lex (an unterminated quote, a bad
/// escape): the call is refused before any line runs.
pub fn called(macros: &Macros, line: &str) -> Option<Called> {
    if macros.0.is_empty() {
        return None;
    }
    match line::text_line(line, &|n| macros.get(n).is_some()) {
        line::TextLine::Macro(n, args) => {
            let d = macros.get(&n)?.clone();
            let args = args.map_err(|e| format!("{}: {e}", d.name));
            Some((d, args))
        }
        _ => None,
    }
}
