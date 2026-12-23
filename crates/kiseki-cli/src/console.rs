// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks console`: an interactive session with a running
//! `ks-printer` (replaces the
//! standalone `machine` REPL).
//!
//! A line whose first word is a `ks` command runs that command
//! (`status`, `endstops`, `home`, `temps`, `probe-at`, `mesh`, ...), plus
//! `sleep S`, `help` and `quit`; any other line is console G-code
//! (`gcode.run`). Events (topic `event`, progress lines included) are
//! printed as they arrive.
//!
//! While a line waits for its answer:
//! - Ctrl-C sends `machine.abort` (at the prompt it does nothing to the
//!   printer); during `sleep` it ends the sleep.
//! - On a terminal, a typed immediate word (`estop`, `abort`,
//!   `skip-dwell`, `clear-queue`, `pause`, `resume`, `cancel`) is sent at
//!   once on the same connection; any other line is kept and runs after.
//! - From a pipe or file (not a terminal) every line runs in order: the
//!   script is a sequence, and it stops at the first failing line (exit
//!   1).
//!
//! Leaving the console changes nothing on the printer.

use crate::client::{self, COMMANDS, Conn, EXIT_FAILED, EXIT_OK, Fail, Res, Transport, Watcher};
use kiseki_api::objects::{
    Mirror, Model, ObjectsGetParams, ObjectsGetResult, ObjectsListResult, ObjectsSubscribeParams,
};
use kiseki_api::{
    Call, Event, Level, Notification, ServerMessage, StateDoc, Topic, TopicsParams, text,
};
use kiseki_time::Clock;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

/// One input of the console.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// A typed line.
    Line(String),
    /// Ctrl-C.
    Interrupt,
    /// End of input (Ctrl-D, end of a script).
    Eof,
    /// SIGTERM or SIGHUP to a terminal front end: leave now (the running
    /// line is not waited for; nothing is sent to the printer).
    Terminate,
    /// A front end's own request (a TUI panel's action): sent at once,
    /// whether a line runs or not, never queued behind one; its answer
    /// goes to [`Front::answer`] with `tag`.
    Send {
        /// The request.
        call: Call,
        /// The front end's tag for the answer.
        tag: u64,
    },
}

/// Where inputs come from; never blocks.
pub trait Inputs {
    /// The next input, if one is there.
    fn poll(&mut self) -> Option<Input>;
}

impl Inputs for std::sync::mpsc::Receiver<Input> {
    fn poll(&mut self) -> Option<Input> {
        match self.try_recv() {
            Ok(i) => Some(i),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Input::Eof),
        }
    }
}

/// What a line of output is (front ends colour and place it by kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A command's answer.
    Out,
    /// A note of the console itself (connected, hints, candidates).
    Info,
    /// A failed line.
    Error,
    /// An event of this level.
    Event(Level),
    /// A progress event of a long operation.
    Progress,
    /// A typed line, as the TUI echoes it into its log.
    Echo,
}

/// A front end of the console: where inputs come from and output goes.
/// The plain front end (a pipe, or a terminal without the editor), the
/// line editor (`term.rs`) and the TUI (`tui.rs`) share one runner.
pub trait Front {
    /// The next input, if one is there (never blocks; front ends that
    /// draw do it here, about every [`client::TICK`]).
    fn poll(&mut self) -> Option<Input>;
    /// One line of output.
    fn line(&mut self, kind: Kind, text: &str);
    /// An event.
    fn event(&mut self, e: &Event) {
        let k = match e.progress {
            Some(_) => Kind::Progress,
            None => Kind::Event(e.level),
        };
        self.line(k, &text::event_line(e));
    }
    /// The runner waits for a line, and something was printed since the
    /// last prompt.
    fn prompt(&mut self) {}
    /// A line started running (`Some`) or ended (`None`).
    fn busy(&mut self, _running: Option<&str>) {}
    /// The state document, as a view of the objects the console follows
    /// (only when [`Front::wants_state`]).
    fn state(&mut self, _d: &StateDoc) {}
    /// The typed object model the state document is built from, with the
    /// daemon's clock then (s); called just before [`Front::state`].
    fn objects(&mut self, _m: &Model, _t_s: f64) {}
    /// The objects no longer make a state (one does not parse; why): the
    /// last [`Front::state`] is no longer current. Called on every change
    /// while it lasts; the error line is said once.
    fn state_failed(&mut self, _why: &str) {}
    /// Follow the object model (`objects.subscribe`) for [`Front::state`].
    fn wants_state(&self) -> bool {
        false
    }
    /// The answer to an [`Input::Send`]: the result, or the daemon's
    /// error (or why there will be none: the session ended).
    fn answer(&mut self, _tag: u64, _r: Result<serde_json::Value, AnswerError>) {}
}

/// Why an [`Input::Send`] has no result: the daemon's error with its code,
/// or why no answer comes (not sent, the session ended: no code).
#[derive(Debug, Clone, PartialEq)]
pub struct AnswerError {
    /// The daemon's error code; `None`: the daemon did not answer.
    pub code: Option<kiseki_api::ErrorCode>,
    /// For people: the daemon's error as `code: message`, or why there is
    /// no answer.
    pub text: String,
}

impl AnswerError {
    /// The daemon's error.
    pub fn daemon(e: &kiseki_api::ApiError) -> AnswerError {
        AnswerError {
            code: Some(e.code),
            text: e.to_string(),
        }
    }
}

impl From<String> for AnswerError {
    /// No answer from the daemon: why.
    fn from(text: String) -> AnswerError {
        AnswerError { code: None, text }
    }
}

impl From<&str> for AnswerError {
    fn from(text: &str) -> AnswerError {
        AnswerError::from(text.to_string())
    }
}

impl std::fmt::Display for AnswerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// The output, shared by the commands and the watcher.
pub type Out = Rc<RefCell<dyn Write>>;

/// The plain front end: inputs from a source, output lines written as
/// they are, `kiseki> ` as the prompt when interactive (exactly the
/// console before the line editor).
pub struct PlainFront {
    inputs: Box<dyn Inputs>,
    out: Out,
    interactive: bool,
}

impl Front for PlainFront {
    fn poll(&mut self) -> Option<Input> {
        self.inputs.poll()
    }
    fn line(&mut self, _kind: Kind, text: &str) {
        let _ = writeln!(self.out.borrow_mut(), "{text}");
    }
    fn prompt(&mut self) {
        if self.interactive {
            let _ = write!(self.out.borrow_mut(), "kiseki> ");
            let _ = self.out.borrow_mut().flush();
        }
    }
}

/// A command's output, handed to the front end line by line.
struct LineOut {
    st: Rc<RefCell<State>>,
    part: Vec<u8>,
}

impl LineOut {
    fn flush_part(&mut self) {
        if !self.part.is_empty() {
            let l = String::from_utf8_lossy(&self.part).into_owned();
            self.part.clear();
            self.st.borrow_mut().say(Kind::Out, &l);
        }
    }
}

impl Write for LineOut {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        for &c in b {
            if c == b'\n' {
                let l = String::from_utf8_lossy(&self.part).into_owned();
                self.part.clear();
                self.st.borrow_mut().say(Kind::Out, &l);
            } else {
                self.part.push(c);
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct State {
    front: Box<dyn Front>,
    interactive: bool,
    /// Lines waiting to run.
    queue: VecDeque<String>,
    eof: bool,
    /// A line is running (inputs are looked at by the watcher).
    busy: bool,
    /// Running a `sleep`; a Ctrl-C ends it.
    sleeping: bool,
    interrupted: bool,
    /// A signal asked a terminal front end to leave.
    terminated: bool,
    /// Events up to this `seq` are old.
    after: u64,
    /// Requests sent by the watcher: id -> word.
    side: HashMap<u64, String>,
    /// The front end's own requests ([`Input::Send`]): id -> its tag.
    sends: HashMap<u64, u64>,
    /// Something was printed since the prompt.
    printed: bool,
    /// The objects followed (only when the front end wants the state).
    objects: Option<Mirror>,
    /// The daemon's clock as last learnt, with the client's instant then
    /// (from the state document at connect, refreshed by live events).
    daemon_t: Option<(f64, Option<Instant>)>,
    /// The last "object did not parse" error, shown once.
    object_error: Option<String>,
    clock: Clock,
}

impl State {
    /// Every console line goes out here (events through [`Front::event`],
    /// whose text is escaped by `text::event_line`): daemon text is escaped,
    /// no control character reaches the terminal (audit finding 18).
    fn say(&mut self, k: Kind, l: &str) {
        self.front.line(k, &text::escape_controls(l));
        self.printed = true;
    }

    /// The daemon's clock now, as well as the console knows it (the
    /// state document's `t_s`; 0 before anything is known).
    fn daemon_now(&self) -> f64 {
        match self.daemon_t {
            Some((t, Some(at))) => t + self.clock.elapsed(at).as_secs_f64(),
            Some((t, None)) => t,
            None => 0.0,
        }
    }

    /// Hand the front end the state document built from the objects.
    fn show_state(&mut self) {
        let t = self.daemon_now();
        let Some(m) = &self.objects else { return };
        match m.model() {
            Ok(model) => {
                self.object_error = None;
                self.front.objects(&model, t);
                self.front.state(&model.state_doc(t));
            }
            Err(e) => {
                self.front.state_failed(&e);
                // Said once, not on every delta (the document keeps the
                // last good state under it).
                if self.object_error.as_deref() != Some(e.as_str()) {
                    let line = format!("objects: {e}");
                    self.front.line(Kind::Error, &line);
                    self.object_error = Some(e);
                }
            }
        }
    }
}

const TERMINATED: &str = "terminated by a signal";

struct Watch(Rc<RefCell<State>>);

impl Watcher for Watch {
    fn tick(&mut self, t: &mut dyn Transport) -> Res {
        let mut st = self.0.borrow_mut();
        if !st.busy {
            return Ok(());
        }
        while let Some(i) = st.front.poll() {
            match i {
                Input::Line(l) => match client::immediate_line(&l).filter(|_| st.interactive) {
                    Some(Ok((w, call))) => {
                        let id = t.send(&call)?;
                        st.side.insert(id, w);
                    }
                    Some(Err(e)) => st.say(Kind::Error, &e),
                    None => st.queue.push_back(l),
                },
                Input::Interrupt => {
                    if st.sleeping {
                        st.interrupted = true;
                    } else {
                        let id = t.send(&Call::MachineAbort)?;
                        st.side.insert(id, "abort".into());
                    }
                }
                Input::Eof => st.eof = true,
                Input::Terminate => {
                    st.terminated = true;
                    return Err(Fail::signalled(TERMINATED));
                }
                Input::Send { call, tag } => match t.send(&call) {
                    Ok(id) => {
                        st.sends.insert(id, tag);
                    }
                    // Not written: answered now (the session ends with
                    // the error), so that nothing waits for an answer.
                    Err(e) => {
                        st.front.answer(tag, Err(format!("not sent: {e}").into()));
                        return Err(e);
                    }
                },
            }
        }
        Ok(())
    }

    fn message(&mut self, m: &ServerMessage) -> bool {
        let mut st = self.0.borrow_mut();
        match m {
            ServerMessage::Notification(Notification::Event(e)) => {
                if e.seq > st.after {
                    st.after = e.seq;
                    st.daemon_t = Some((e.t_s, Some(st.clock.now())));
                    st.front.event(e);
                    st.printed = true;
                }
                true
            }
            ServerMessage::Notification(Notification::Objects(d)) => {
                let applied = st.objects.as_mut().is_some_and(|m| m.apply(d));
                if applied {
                    st.show_state();
                }
                true
            }
            ServerMessage::Response(r) => {
                let Some(id) = r.id else { return false };
                if let Some(tag) = st.sends.remove(&id) {
                    let res = r.clone().into_result().map_err(|e| AnswerError::daemon(&e));
                    st.front.answer(tag, res);
                    return true;
                }
                let Some(w) = st.side.remove(&id) else {
                    return false;
                };
                let (k, lines) = match r.clone().into_result() {
                    Ok(v) => match client::immediate_text(&w, v) {
                        Ok(l) => (Kind::Out, l),
                        Err(e) => (Kind::Error, vec![e.msg]),
                    },
                    Err(e) => (Kind::Error, vec![format!("{w}: {e}")]),
                };
                for l in lines {
                    st.say(k, &l);
                }
                true
            }
            _ => false,
        }
    }
}

/// The console's help.
pub const HELP: &str = "console: a ks command per line (status, temps, endstops, mesh, home, \
probe-at, heater calibrate, eddy, files, print, ...; `help` lists them), `sleep S`, `quit`; any \
other line is G-code. While a line runs: Ctrl-C aborts it; estop, M112, abort, skip-dwell, clear-queue, \
pause, resume, cancel, heater set|off, fan set, speed and flow are sent at once.";

/// Words of the standalone `machine` REPL that are G-code here.
fn repl_hint(w: &str) -> Option<&'static str> {
    Some(match w {
        "position" => "M114",
        "move" => "G1 X.. Y.. Z.. F..",
        "heat" => "M104 S.. (extruder), M140 S.. (bed)",
        "wait" => "M109 / M190",
        "fan" => "SET_FAN_SPEED FAN=NAME SPEED=0..1",
        "led" => "SET_LED LED=NAME ...",
        "z-tilt" => "Z_TILT_ADJUST",
        "shutdown" => "estop",
        "calibrate" => "heater calibrate H T [FAN | --pid]",
        "resonances" | "shaper" | "input-shaper" => {
            "resonance check|measure X|Y, resonance last, resonance apply X|Y"
        }
        "eddy-probe" => "eddy status",
        "eddy-probe-calibrate" => "eddy start | accept | abort",
        _ => return None,
    })
}

enum Outcome {
    Done,
    Quit,
}

/// The line front end to use for this process's terminal: the editor
/// when stdin and stdout are terminals (and `TERM` is not `dumb`).
pub fn editor_terminal() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

/// `ks console` on the terminal (or a pipe): the exit code.
pub fn main(sock: &Path) -> Res<u8> {
    let c = Conn::open(sock)?;
    if editor_terminal() {
        let front = crate::term::LineFront::new()?;
        return run_front(c, Box::new(front), true);
    }
    let interactive = std::io::stdin().is_terminal();
    let (tx, rx) = std::sync::mpsc::channel();
    let tx2 = tx.clone();
    // Ctrl-C: an input, not the end of the process.
    let _ = ctrlc::set_handler(move || {
        let _ = tx2.send(Input::Interrupt);
    });
    let clock = c.clock();
    let _reader = clock
        .spawn_daemon("console-stdin", move || {
            let mut l = String::new();
            loop {
                l.clear();
                match std::io::stdin().read_line(&mut l) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(Input::Eof);
                        return;
                    }
                    Ok(_) => {
                        if tx
                            .send(Input::Line(l.trim_end_matches(['\n', '\r']).into()))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        })
        .map_err(|e| Fail::failed(format!("console: {e}")))?;
    let out: Out = Rc::new(RefCell::new(std::io::stdout()));
    run(c, Box::new(rx), out, interactive)
}

/// The console over a connection: inputs from `inputs`, output to `out`;
/// `interactive`: a person at a terminal (prompt, immediate words sent at
/// once, a failed line does not end the session).
pub fn run(c: Conn, inputs: Box<dyn Inputs>, out: Out, interactive: bool) -> Res<u8> {
    let front = PlainFront {
        inputs,
        out: out.clone(),
        interactive,
    };
    let r = run_front(c, Box::new(front), interactive);
    if interactive && r.is_ok() {
        let _ = writeln!(out.borrow_mut());
    }
    r
}

/// The console over a connection with any front end.
pub fn run_front(c: Conn, front: Box<dyn Front>, interactive: bool) -> Res<u8> {
    run_session(c, front, interactive).1
}

/// The console over a connection with any front end; the front is handed
/// back with the result, so a caller that reconnects keeps it (its log and
/// state survive a lost connection). Lines still waiting to run when the
/// session ends with an error (the connection lost, or any other) are
/// dropped, each said as not sent: nothing typed during one session is
/// sent in a later one.
pub fn run_session(c: Conn, front: Box<dyn Front>, interactive: bool) -> (Box<dyn Front>, Res<u8>) {
    let st = Rc::new(RefCell::new(new_state(front, interactive, c.clock())));
    let r = session(c, &st, interactive);
    // The front end's requests still unanswered get no answer now: said,
    // so that nothing waits for one.
    let open: Vec<u64> = st.borrow_mut().sends.drain().map(|(_, t)| t).collect();
    for tag in open {
        let why = match &r {
            Err(e) => format!("no answer: the session ended ({e})"),
            Ok(_) => "no answer: the session ended".to_string(),
        };
        st.borrow_mut().front.answer(tag, Err(why.into()));
    }
    if let Err(e) = &r {
        let lost: Vec<String> = st.borrow_mut().queue.drain(..).collect();
        for l in lost {
            let m = if e.code == client::EXIT_NO_DAEMON {
                format!("not connected: not sent: {l}")
            } else {
                format!("the session ended ({e}): not sent: {l}")
            };
            st.borrow_mut().say(Kind::Error, &m);
        }
    }
    // `session` dropped the connection (and with it the watcher's clone).
    let front = match Rc::try_unwrap(st) {
        Ok(s) => s.into_inner().front,
        // Not reached: the connection (whose watcher holds the other
        // reference) is gone when `session` returns.
        Err(_) => Box::new(Closed),
    };
    (front, r)
}

/// A front end that has ended: every poll is the end of input.
struct Closed;

impl Front for Closed {
    fn poll(&mut self) -> Option<Input> {
        Some(Input::Eof)
    }
    fn line(&mut self, _kind: Kind, _text: &str) {}
}

fn new_state(front: Box<dyn Front>, interactive: bool, clock: Clock) -> State {
    State {
        front,
        interactive,
        queue: VecDeque::new(),
        eof: false,
        busy: false,
        sleeping: false,
        interrupted: false,
        terminated: false,
        after: 0,
        side: HashMap::new(),
        sends: HashMap::new(),
        printed: true,
        objects: None,
        daemon_t: None,
        object_error: None,
        clock,
    }
}

fn session(mut c: Conn, st: &Rc<RefCell<State>>, interactive: bool) -> Res<u8> {
    let wants = st.borrow().front.wants_state();
    let clock = c.clock();
    // The high-water mark of the event log, read before the event
    // subscription below (which replays every event newer than it).
    let (after, _) = client::last_event(&mut c)?;
    st.borrow_mut().after = after;
    // The watcher goes in before the subscriptions, so the replayed events
    // and any live one during the object calls below are not discarded.
    c.watcher = Some(Box::new(Watch(st.clone())));
    c.events_shown = true;
    let topics = vec![Topic::Event];
    let _: kiseki_api::TopicsResult = c.call(&Call::Subscribe(TopicsParams { topics }), |_| {})?;
    // The state panel follows every object; the document it draws is a
    // view of them (`Model::state_doc`).
    if wants {
        // The daemon's clock now, taken once from the state document (its
        // `t_s`) and advanced on the client's clock here; a live event
        // refreshes it. The event log's last event can be hours old.
        let state: StateDoc = c.call(&Call::StateGet, |_| {})?;
        let now = clock.now();
        let list: ObjectsListResult = c.call(&Call::ObjectsList, |_| {})?;
        let r: ObjectsGetResult = c.call(
            &Call::ObjectsSubscribe(ObjectsSubscribeParams {
                select: client::every_object(),
                min_interval_s: None,
            }),
            |_| {},
        )?;
        let mut m = Mirror::new(&list);
        m.snapshot(r);
        st.borrow_mut().daemon_t = Some((state.t_s, Some(now)));
        st.borrow_mut().objects = Some(m);
    }
    st.borrow_mut().show_state();
    if interactive {
        let r: ObjectsGetResult = c.call(
            &Call::ObjectsGet(ObjectsGetParams {
                select: [("daemon".to_string(), Some(vec!["summary".to_string()]))].into(),
            }),
            |_| {},
        )?;
        let summary = r
            .objects
            .get("daemon")
            .and_then(|d| d.get("summary"))
            .and_then(|s| s.as_str())
            .unwrap_or("?")
            .to_string();
        st.borrow_mut().say(
            Kind::Info,
            &format!(
                "connected to {} ({summary}); `help` for commands, `quit` to leave",
                c.hello.printer
            ),
        );
    }
    let mut w = LineOut {
        st: st.clone(),
        part: Vec::new(),
    };
    loop {
        let next = st.borrow_mut().queue.pop_front();
        match next {
            Some(line) => {
                {
                    let mut s = st.borrow_mut();
                    s.busy = true;
                    s.front.busy(Some(line.trim()));
                }
                let r = run_line(&mut c, st, &line, &mut w);
                w.flush_part();
                {
                    let mut s = st.borrow_mut();
                    s.busy = false;
                    s.printed = true;
                    s.front.busy(None);
                }
                match r {
                    Ok(Outcome::Quit) => break,
                    Ok(Outcome::Done) => {}
                    Err(e) if st.borrow().terminated => return Err(e),
                    // The connection is gone: nothing more to do.
                    Err(e) if e.code == client::EXIT_NO_DAEMON => return Err(e),
                    Err(e) => {
                        st.borrow_mut().say(Kind::Error, &format!("error: {e}"));
                        if !interactive {
                            return Ok(EXIT_FAILED);
                        }
                    }
                }
            }
            None => {
                let input = {
                    let mut s = st.borrow_mut();
                    if s.eof {
                        break;
                    }
                    if interactive && s.printed {
                        s.front.prompt();
                        s.printed = false;
                    }
                    s.front.poll()
                };
                match input {
                    Some(Input::Line(l)) => {
                        let mut s = st.borrow_mut();
                        s.queue.push_back(l);
                        s.printed = true;
                    }
                    Some(Input::Interrupt) => {
                        if interactive {
                            st.borrow_mut().say(
                                Kind::Info,
                                "(nothing is running: `quit` to leave, `estop` to stop the printer)",
                            );
                        }
                    }
                    Some(Input::Eof) => st.borrow_mut().eof = true,
                    Some(Input::Terminate) => return Err(Fail::signalled(TERMINATED)),
                    Some(Input::Send { call, tag }) => match c.send(&call) {
                        Ok(id) => {
                            st.borrow_mut().sends.insert(id, tag);
                        }
                        // Not written: answered now, as above.
                        Err(e) => {
                            st.borrow_mut()
                                .front
                                .answer(tag, Err(format!("not sent: {e}").into()));
                            return Err(e);
                        }
                    },
                    // Idle: show events as they come.
                    None => {
                        c.pump(&mut |_| {})?;
                    }
                }
            }
        }
    }
    Ok(EXIT_OK)
}

fn run_line(c: &mut Conn, st: &Rc<RefCell<State>>, line: &str, w: &mut dyn Write) -> Res<Outcome> {
    let line = line.trim();
    if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
        return Ok(Outcome::Done);
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    match words[0] {
        "quit" | "exit" => return Ok(Outcome::Quit),
        "help" if words.len() == 1 => {
            writeln!(w, "{HELP}\n\n{}", client::console_help())?;
        }
        "console" | "tui" | "monitor" => return Err(Fail::usage("already in the console")),
        "sleep" => {
            let secs: f64 = words
                .get(1)
                .and_then(|s| s.parse().ok())
                .filter(|s: &f64| s.is_finite() && *s >= 0.0)
                .ok_or_else(|| Fail::usage("sleep SECONDS"))?;
            {
                let mut s = st.borrow_mut();
                s.sleeping = true;
                s.interrupted = false;
            }
            let st2 = st.clone();
            let r = c.sleep(Duration::from_secs_f64(secs.min(1e6)), &move || {
                st2.borrow().interrupted
            });
            st.borrow_mut().sleeping = false;
            r?;
        }
        x if COMMANDS.contains(&x) || x == "help" => {
            client::command(c, &words, w, true)?;
        }
        x if repl_hint(x).is_some() => {
            return Err(Fail::usage(format!(
                "`{x}` is not a console word; use {}",
                repl_hint(x).unwrap_or("")
            )));
        }
        _ => client::gcode(c, line, w)?,
    }
    Ok(Outcome::Done)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Records what reaches the front end.
    struct Rec(Rc<RefCell<Vec<(Kind, String)>>>);
    impl Front for Rec {
        fn poll(&mut self) -> Option<Input> {
            None
        }
        fn line(&mut self, kind: Kind, text: &str) {
            self.0.borrow_mut().push((kind, text.into()));
        }
    }

    fn event(seq: u64, level: Level, m: &str) -> ServerMessage {
        ServerMessage::Notification(Notification::Event(Event {
            seq,
            t_s: 1.0,
            level,
            message: m.into(),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        }))
    }

    #[test]
    fn an_uploads_event_is_always_shown_and_kinds_are_kept() {
        let got = Rc::new(RefCell::new(Vec::new()));
        let st = Rc::new(RefCell::new(new_state(
            Box::new(Rec(got.clone())),
            true,
            Clock::real(),
        )));
        st.borrow_mut().printed = false;
        let mut w = Watch(st.clone());
        assert!(w.message(&event(1, Level::Warn, "something")));
        assert!(w.message(&event(2, Level::Info, "file a.gcode uploaded (3 bytes)")));
        // The console cannot tell which daemon `--http` names, so it never
        // hides an upload event: another client's upload shows too.
        assert!(w.message(&event(3, Level::Info, "file a.gcode uploaded (3 bytes)")));
        // Old events are not repeated.
        assert!(w.message(&event(2, Level::Info, "again")));
        let mut out = LineOut {
            st: st.clone(),
            part: Vec::new(),
        };
        write!(out, "two\nlines\npart").unwrap();
        out.flush_part();
        assert_eq!(
            *got.borrow(),
            [
                (Kind::Event(Level::Warn), "[warn] something".to_string()),
                (
                    Kind::Event(Level::Info),
                    "[info] file a.gcode uploaded (3 bytes)".to_string()
                ),
                (
                    Kind::Event(Level::Info),
                    "[info] file a.gcode uploaded (3 bytes)".to_string()
                ),
                (Kind::Out, "two".into()),
                (Kind::Out, "lines".into()),
                (Kind::Out, "part".into()),
            ]
        );
        assert!(st.borrow().printed);
    }
}
