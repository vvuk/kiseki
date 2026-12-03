// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli console`: an interactive session with a running
//! `kiseki-printer` (`docs/binaries-proposal.md` section 6; replaces the
//! standalone `machine` REPL).
//!
//! A line whose first word is a `kiseki-cli` command runs that command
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

use crate::client::{
    self, COMMANDS, Conn, EXIT_FAILED, EXIT_OK, Fail, IMMEDIATE, Res, Transport, Watcher,
};
use kiseki_api::{Call, Notification, ServerMessage, Topic, TopicsParams, text};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// One input of the console.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// A typed line.
    Line(String),
    /// Ctrl-C.
    Interrupt,
    /// End of input (Ctrl-D, end of a script).
    Eof,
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

/// The output, shared by the commands and the watcher.
pub type Out = Rc<RefCell<dyn Write>>;

struct SharedOut(Out);

impl Write for SharedOut {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

struct State {
    inputs: Box<dyn Inputs>,
    out: Out,
    interactive: bool,
    /// Lines waiting to run.
    queue: VecDeque<String>,
    eof: bool,
    /// A line is running (inputs are looked at by the watcher).
    busy: bool,
    /// Running a `sleep`; a Ctrl-C ends it.
    sleeping: bool,
    interrupted: bool,
    /// Events up to this `seq` are old.
    after: u64,
    /// Requests sent by the watcher: id -> word.
    side: HashMap<u64, String>,
    /// Something was printed since the prompt.
    printed: bool,
}

impl State {
    fn say(&mut self, l: &str) {
        let _ = writeln!(self.out.borrow_mut(), "{l}");
        self.printed = true;
    }
}

struct Watch(Rc<RefCell<State>>);

impl Watcher for Watch {
    fn tick(&mut self, t: &mut dyn Transport) -> Res {
        let mut st = self.0.borrow_mut();
        if !st.busy {
            return Ok(());
        }
        while let Some(i) = st.inputs.poll() {
            match i {
                Input::Line(l) => {
                    let w = l.split_whitespace().next().unwrap_or("").to_string();
                    if st.interactive
                        && IMMEDIATE.contains(&w.as_str())
                        && let Some(call) = client::immediate_call(&w)
                    {
                        let id = t.send(&call)?;
                        st.side.insert(id, w);
                    } else {
                        st.queue.push_back(l);
                    }
                }
                Input::Interrupt => {
                    if st.sleeping {
                        st.interrupted = true;
                    } else {
                        let id = t.send(&Call::MachineAbort)?;
                        st.side.insert(id, "abort".into());
                    }
                }
                Input::Eof => st.eof = true,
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
                    st.say(&text::event_line(e));
                }
                true
            }
            ServerMessage::Response(r) => {
                let Some(id) = r.id else { return false };
                let Some(w) = st.side.remove(&id) else {
                    return false;
                };
                let lines = match r.clone().into_result() {
                    Ok(v) => client::immediate_text(&w, v).unwrap_or_else(|e| vec![e.msg]),
                    Err(e) => vec![format!("{w}: {e}")],
                };
                for l in lines {
                    st.say(&l);
                }
                true
            }
            _ => false,
        }
    }
}

/// The console's help.
pub const HELP: &str = "console: a kiseki-cli command per line (status, temps, endstops, mesh, home, \
probe-at, heater calibrate, eddy, files, print, ...; `help` lists them), `sleep S`, `quit`; any \
other line is G-code. While a line runs: Ctrl-C aborts it; estop, abort, skip-dwell, clear-queue, \
pause, resume, cancel are sent at once.";

/// Words of the standalone `machine` REPL that are G-code here.
fn repl_hint(w: &str) -> Option<&'static str> {
    Some(match w {
        "position" => "M114",
        "move" => "G1 X.. Y.. Z.. F..",
        "heat" => "M104 S.. (extruder), M140 S.. (bed)",
        "wait" => "M109 / M190",
        "fan" => "SET_FAN FAN=NAME SPEED=0..1",
        "led" => "SET_LED LED=NAME ...",
        "z-tilt" => "Z_TILT_ADJUST",
        "shutdown" => "estop",
        "calibrate" => "heater calibrate H T [FAN]",
        "eddy-probe" => "eddy status",
        "eddy-probe-calibrate" => "eddy start | accept | abort",
        _ => return None,
    })
}

enum Outcome {
    Done,
    Quit,
}

/// `kiseki-cli console` on the terminal (or a pipe): the exit code.
pub fn main(sock: &Path) -> Res<u8> {
    let c = Conn::open(sock)?;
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
pub fn run(mut c: Conn, inputs: Box<dyn Inputs>, out: Out, interactive: bool) -> Res<u8> {
    let after = client::last_event_seq(&mut c)?;
    let _: kiseki_api::TopicsResult = c.call(
        &Call::Subscribe(TopicsParams {
            topics: vec![Topic::Event],
        }),
        |_| {},
    )?;
    let st = Rc::new(RefCell::new(State {
        inputs,
        out: out.clone(),
        interactive,
        queue: VecDeque::new(),
        eof: false,
        busy: false,
        sleeping: false,
        interrupted: false,
        after,
        side: HashMap::new(),
        printed: true,
    }));
    c.watcher = Some(Box::new(Watch(st.clone())));
    c.events_shown = true;
    if interactive {
        let d: kiseki_api::StateDoc = c.call(&Call::StateGet, |_| {})?;
        st.borrow_mut().say(&format!(
            "connected to {} ({}); `help` for commands, `quit` to leave",
            c.hello.printer, d.summary
        ));
    }
    let mut w = SharedOut(out.clone());
    loop {
        let next = st.borrow_mut().queue.pop_front();
        match next {
            Some(line) => {
                st.borrow_mut().busy = true;
                let r = run_line(&mut c, &st, &line, &mut w);
                {
                    let mut s = st.borrow_mut();
                    s.busy = false;
                    s.printed = true;
                }
                match r {
                    Ok(Outcome::Quit) => break,
                    Ok(Outcome::Done) => {}
                    // The connection is gone: nothing more to do.
                    Err(e) if e.code == client::EXIT_NO_DAEMON => return Err(e),
                    Err(e) => {
                        st.borrow_mut().say(&format!("error: {e}"));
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
                        let _ = write!(s.out.borrow_mut(), "kiseki> ");
                        let _ = s.out.borrow_mut().flush();
                        s.printed = false;
                    }
                    s.inputs.poll()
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
                                "(nothing is running: `quit` to leave, `estop` to stop the printer)",
                            );
                        }
                    }
                    Some(Input::Eof) => st.borrow_mut().eof = true,
                    // Idle: show events as they come.
                    None => {
                        c.pump(&mut |_| {})?;
                    }
                }
            }
        }
    }
    if interactive {
        let _ = writeln!(out.borrow_mut());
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
        "help" => {
            writeln!(w, "{HELP}\n{}", client::USAGE)?;
        }
        "console" => return Err(Fail::usage("already in the console")),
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
        x if COMMANDS.contains(&x) => {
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
