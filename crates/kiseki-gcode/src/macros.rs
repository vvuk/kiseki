// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Running extended G-code macros (`docs/config.md` "Macros"): a layer in
//! front of the interpreter that yields ordinary G-code lines, one step at a
//! time.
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
use kiseki_api::objects::Kind;
use kiseki_config::macros::{
    Arg, Env, MAX_CALL_DEPTH, MAX_WHILE_PASSES, MacroDef, Macros, Num, StateRef, StepKind, Type,
    Value, WordT, line,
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
    /// What `{args}` holds.
    args: Vec<Arg>,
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

/// The objects a macro reads that this crate does not read itself
/// (`docs/dev/09-host.md`, "The object model"): the daemon
/// (`ks-printer`) supplies them, built by the same functions as its
/// published model. Machine-sourced objects are built from a live look at
/// the machine; the daemon builds `daemon` and `job` freshly at
/// evaluation, the rest (`config`, `last_job`, `files`, `calibration.eddy`,
/// ...) from its state as last published.
pub trait ObjectSource: Send + Sync {
    /// The object `id` now (`ext.<name>` for an extension's), as
    /// `objects.get` gives it; `None`: no such object.
    fn object(&self, m: &Machine, id: &str) -> Option<kiseki_api::objects::Object>;
}

/// A shared [`ObjectSource`] (an [`Interpreter`] field).
#[derive(Clone)]
pub struct ObjectSourceRef(pub Arc<dyn ObjectSource>);

impl std::fmt::Debug for ObjectSourceRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ObjectSourceRef")
    }
}

/// A JSON leaf as a macro value; `null` is an error naming `name`.
fn json_value(name: &str, v: &serde_json::Value) -> Result<Value, String> {
    match v {
        serde_json::Value::Null => Err(format!("{name}: no value now (null)")),
        serde_json::Value::Bool(b) => Ok(Value::Bool(*b)),
        serde_json::Value::Number(n) => Num::from_f64(n.as_f64().unwrap_or(f64::NAN))
            .map(Value::Number)
            .map_err(|e| format!("{name}: {e}")),
        serde_json::Value::String(s) => Ok(Value::Str(s.clone())),
        _ => Err(format!("{name}: not a value (a structure)")),
    }
}

impl StateView<'_> {
    fn read(&self, r: &StateRef) -> Result<Value, String> {
        let (id, kind, path) = match r {
            StateRef::Field { id, kind, path } => (id.as_str(), *kind, path.as_str()),
            StateRef::Ext { name, key, ty } => return self.ext(name, key, *ty),
        };
        let name = r.name();
        // Machine values are f64: the shortest decimal that round-trips.
        let num = |x: f64| Num::from_f64(x).map(Value::Number);
        let axis = |a: &str| ["x", "y", "z", "e"].iter().position(|x| *x == a);
        let named = |coll: &str| id.strip_prefix(coll).unwrap_or(id).to_string();
        let segs: Vec<&str> = path.split('.').collect();
        // The active toolhead: the view `toolhead`, or its id
        // (`toolheads.t<n>`, `n` its tool number; toolhead 0 without a
        // configured one). The machine's position and homed flags are
        // its own.
        let cfg = self.m.config();
        let active_tool = self.m.active_toolhead().map_or(0, |t| t.tool);
        let toolhead0 = id == "toolhead" || id == format!("toolheads.t{active_tool}");
        let th = if id == "toolhead" {
            self.m.active_toolhead()
        } else {
            cfg.toolhead_of_id(id)
        };
        match (kind, segs.as_slice()) {
            (Kind::Toolhead, ["position", a]) if toolhead0 => {
                let i = axis(a).unwrap_or(0);
                if i == 3 {
                    return num(self.it.e);
                }
                if !self.m.homed()[i] {
                    return Err(format!("{name}: the axis is not homed"));
                }
                let q = self.m.queued_pose().map_err(|e| e.to_string())?;
                num(self.it.logical(&q, i))
            }
            (Kind::Toolhead, ["live_position", a]) if toolhead0 => {
                let i = axis(a).unwrap_or(0).min(2);
                self.m.position().toolhead[i]
                    .ok_or_else(|| format!("{name}: the axis is not homed"))
                    .and_then(num)
            }
            (Kind::Toolhead, ["homed", a]) if toolhead0 => {
                Ok(Value::Bool(homed_flag(self.m.homed(), a)))
            }
            (Kind::Toolhead, [a @ ("x" | "y" | "z" | "all" | "xy" | "xz" | "yz")])
                if id == "homed" =>
            {
                Ok(Value::Bool(homed_flag(self.m.homed(), a)))
            }
            (Kind::Toolhead, ["name"]) => th
                .map(|t| Value::Str(t.name.clone()))
                .ok_or_else(|| format!("{name}: this config declares no such toolhead")),
            (Kind::Toolhead, [f @ ("filament_diameter" | "nozzle_diameter")]) => {
                let x = th
                    .and_then(|t| t.extruder.as_ref())
                    .ok_or_else(|| format!("{name}: this config has no extruder"))?;
                num(if *f == "filament_diameter" {
                    x.filament_diameter
                } else {
                    x.nozzle_diameter
                })
            }
            (Kind::Machine, ["state"]) => Ok(Value::Str(state_name(&self.m.state()))),
            (Kind::Job, ["state"]) => Ok(Value::Str(self.job.to_string())),
            (Kind::Job, ["objects", rest @ ..]) => self.job_object_value(rest, &name),
            (Kind::GcodeOffset, [a @ ("x" | "y" | "z")]) => {
                num(self.it.gcode_offset.get()[axis(a).unwrap_or(0)])
            }
            // The cell itself: an `M220` earlier in the macro is seen.
            (Kind::Factors, [f @ ("speed" | "flow")]) => {
                let x = self.it.factors.get();
                num(if *f == "speed" { x.speed } else { x.flow })
            }
            (Kind::Heater, [f @ ("temp" | "target")]) => {
                let n = named("heaters.");
                let h = self
                    .m
                    .temperatures()
                    .into_iter()
                    .find(|h| h.name == n)
                    .ok_or_else(|| format!("no heater `{n}`"))?;
                if *f == "target" {
                    num(h.target)
                } else {
                    h.temp
                        .ok_or_else(|| format!("{name}: heater `{n}` has no reading"))
                        .and_then(num)
                }
            }
            (Kind::Fan, ["duty"]) => {
                let n = named("fans.");
                self.m
                    .fans()
                    .into_iter()
                    .find(|f| f.name == n)
                    .ok_or_else(|| format!("no fan `{n}`"))
                    .and_then(|f| num(f.actual_duty()))
            }
            (Kind::Sensor, ["temp"]) => {
                let n = named("sensors.");
                self.m
                    .sensors()
                    .into_iter()
                    .find(|s| s.name == n)
                    .and_then(|s| s.temp)
                    .ok_or_else(|| format!("{name}: sensor `{n}` has no reading"))
                    .and_then(num)
            }
            (Kind::Motion, [f @ ("velocity" | "accel" | "square_corner_velocity")]) => {
                let l = self.m.toolhead_limits();
                num(match *f {
                    "velocity" => l.velocity,
                    "accel" => l.accel,
                    _ => l.square_corner_velocity,
                })
            }
            (Kind::Motion, ["last_move", "cruise"]) => {
                let (n, cruise) = self.m.last_queued_move();
                let fresh = !self.it.in_job || n > self.it.moves_before_job;
                match cruise {
                    Some(v) if fresh => num(v),
                    _ if self.it.in_job => Err(format!("{name}: no move queued in this job yet")),
                    _ => Err(format!("{name}: no move queued")),
                }
            }
            (Kind::Shaper, [a @ ("x" | "y"), f @ ("type" | "frequency" | "damping")]) => {
                let sh = self.m.shapers();
                let s = if *a == "x" { sh.x } else { sh.y };
                match (*f, s) {
                    ("type", None) => Ok(Value::Str("none".into())),
                    ("type", Some(s)) => Ok(Value::Str(s.kind.name().into())),
                    (_, None) => Err(format!(
                        "{name}: no input shaper on {}",
                        a.to_ascii_uppercase()
                    )),
                    ("frequency", Some(s)) => num(s.frequency),
                    (_, Some(s)) => num(s.damping),
                }
            }
            _ => self.sourced(id, &segs, &name),
        }
    }

    /// `printer.job.objects.*`: the labelled objects of the running job
    /// and their bounds, read from its file before the first line.
    fn job_object_value(&self, rest: &[&str], name: &str) -> Result<Value, String> {
        let num = |x: f64| Num::from_f64(x).map(Value::Number);
        let axis = |a: &str| {
            ["x", "y", "z"]
                .iter()
                .position(|x| *x == a)
                .ok_or_else(|| format!("{name}: no axis `{a}` (x, y, z)"))
        };
        let end = |lo: Option<f64>, hi: Option<f64>, e: &str| match e {
            "min" => lo,
            "max" => hi,
            "center" => Some((lo? + hi?) / 2.0),
            _ => None,
        };
        let empty = || {
            if self.it.in_job {
                format!("{name}: {}", crate::objects::NO_LABELS)
            } else {
                format!("{name}: no job")
            }
        };
        // A job whose file was not read ahead (a stream, a macro job) does
        // not know its objects: an error, as for the adaptive mesh area.
        let objs: &[crate::objects::ObjectBounds] = match &self.it.job_objects {
            Some(o) => o,
            None if self.it.in_job => {
                return Err(format!(
                    "{name}: this job's file was not read ahead, so its objects are not known (a streamed or macro job)"
                ));
            }
            None => &[],
        };
        match rest {
            ["count"] => num(objs.len() as f64),
            ["all", a, e] => {
                let i = axis(a)?;
                if objs.is_empty() {
                    return Err(empty());
                }
                let (mut lo, mut hi) = (None, None);
                for o in objs {
                    if let Some(v) = o.lo[i] {
                        lo = Some(lo.map_or(v, |x: f64| x.min(v)));
                    }
                    if let Some(v) = o.hi[i] {
                        hi = Some(hi.map_or(v, |x: f64| x.max(v)));
                    }
                }
                let v =
                    end(lo, hi, e).ok_or_else(|| format!("{name}: no object has a {a} bound"))?;
                num(v)
            }
            [idx, a, e] => {
                let i = axis(a)?;
                let k = idx
                    .parse::<usize>()
                    .map_err(|_| format!("{name}: `{idx}` is not an object index"))?;
                if objs.is_empty() {
                    return Err(empty());
                }
                let o = objs
                    .get(k)
                    .ok_or_else(|| format!("{name}: the job has {} object(s)", objs.len()))?;
                let v = end(o.lo[i], o.hi[i], e)
                    .ok_or_else(|| format!("{name}: object {k} (`{}`) has no {a} bound", o.name))?;
                num(v)
            }
            _ => Err(format!(
                "{name}: read count, all.<x|y|z>.<min|max|center> or <index>.<x|y|z>.<min|max|center>"
            )),
        }
    }

    /// Any other field: from the daemon's [`ObjectSource`].
    fn sourced(&self, id: &str, segs: &[&str], name: &str) -> Result<Value, String> {
        let Some(src) = &self.it.object_source else {
            return Err(format!(
                "{name}: this field is read through the daemon's object model, which this program does not run"
            ));
        };
        let o = src
            .0
            .object(self.m, id)
            .ok_or_else(|| format!("{name}: no object `{id}` now"))?;
        let mut v = &o.to_value();
        for s in segs {
            v = v.get(*s).unwrap_or(&serde_json::Value::Null);
        }
        json_value(name, v)
    }

    /// `printer.ext.<ext>.<key>`: resolved now, of the
    /// manifest's type `ty`; a string field (or one no manifest types)
    /// takes a number or boolean as its text. An unknown extension or
    /// key, `null`, a structure or a value of another type is an error.
    fn ext(&self, ext: &str, key: &str, ty: Type) -> Result<Value, String> {
        let name = format!("printer.ext.{ext}.{key}");
        let o = self
            .it
            .object_source
            .as_ref()
            .and_then(|s| s.0.object(self.m, &format!("ext.{ext}")))
            .ok_or_else(|| format!("{name}: no extension `{ext}` is running"))?;
        let v = o.to_value();
        let v = v
            .get(key)
            .ok_or_else(|| format!("{name}: extension `{ext}` has no `{key}`"))?;
        match json_value(&name, v)? {
            Value::Str(s) if ty == Type::Str => Ok(Value::Str(s)),
            other if ty == Type::Str => Ok(Value::Str(other.render())),
            other if other.ty() == ty => Ok(other),
            other => Err(format!(
                "{name}: the plugin's manifest makes it a {}, the extension gave a {}",
                ty.name(),
                other.ty().name()
            )),
        }
    }
}

/// A homed flag: one axis, a pair (`xy`), or `all`.
fn homed_flag(h: [bool; 3], a: &str) -> bool {
    match a {
        "all" => h.iter().all(|x| *x),
        "xy" => h[0] && h[1],
        "xz" => h[0] && h[2],
        "yz" => h[1] && h[2],
        _ => {
            h[match a {
                "y" => 1,
                "z" => 2,
                _ => 0,
            }]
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
    fn args(&self) -> &[Arg] {
        &self.f.args
    }
}

pub(crate) struct DefaultEnv<'a>(pub(crate) &'a StateView<'a>);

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
            args: def.rest_args(args),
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
            let config = m.config();
            let macros = &config.macros;
            let y = match &step.kind {
                StepKind::Command(t) => {
                    let text = t.render(&env)?;
                    self.classic(macros, text, &view)?
                }
                StepKind::Call(c) => {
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
                    match line::classify(&word, line::Next::End, &|n| macros.named(n)) {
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
                            let own = macros.builtin(&n).unwrap_or(&n);
                            Yield::Command(call_text(&n, &args), crate::parse_call(own, &args))
                        }
                        line::Class::Unknown(n) => {
                            let args = c.args(&env)?;
                            let text = call_text(&n, &args);
                            let c = if m.config().plugin_command(&n).is_some() {
                                crate::plugin::plugin_call(&m.config(), n, args)
                            } else {
                                crate::Command::Unknown(n)
                            };
                            Yield::Command(text, Ok(c))
                        }
                        // A classic word (`G4`): the line as written, for
                        // the classic parser.
                        line::Class::Classic | line::Class::Computed => {
                            let t = text()?;
                            let text = if t.is_empty() {
                                word
                            } else {
                                format!("{word} {t}")
                            };
                            self.classic(macros, text, &view)?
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

    /// A classic line of a body: the macro that overrides its numbered
    /// command is entered; else the line, an overridden command's new name
    /// written as its own.
    fn classic(
        &mut self,
        macros: &Macros,
        text: String,
        view: &StateView<'_>,
    ) -> Result<Yield, String> {
        if macros.list.is_empty() {
            return Ok(Yield::Line(text));
        }
        let line::TextLine::Classic(t) = line::text_line(&text, &|n| macros.named(n)) else {
            return Ok(Yield::Line(text));
        };
        if let Some((def, args)) = numbered(macros, &t) {
            self.enter(def, &args?, view)?;
            return Ok(Yield::Step);
        }
        Ok(Yield::Line(macros.own_name(&t).unwrap_or(text)))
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
    if macros.list.is_empty() {
        return None;
    }
    match line::text_line(line, &|n| macros.named(n)) {
        line::TextLine::Macro(n, args) => {
            let d = macros.get(&n)?.clone();
            let args = args.map_err(|e| format!("{}: {e}", d.name));
            Some((d, args))
        }
        line::TextLine::Classic(t) => numbered(macros, &t),
        _ => None,
    }
}

/// The macro that overrides the numbered command of a classic line
/// (`G28 X`, from its command word on), and the line's arguments.
fn numbered(macros: &Macros, text: &str) -> Option<Called> {
    let (name, rest) = line::classic_name(text)?;
    let d = macros.get(&name)?.clone();
    Some((
        d,
        line::classic_args(rest).map_err(|e| format!("{name}: {e}")),
    ))
}
