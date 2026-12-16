// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The main thread's side of `ks-tui`: the [`App`] is the console
//! runner's front end ([`Front`]). It takes the terminal events and the
//! stop's notes from the input thread, keeps the [`Screen`] and draws it.

use crate::console_tab::log_height;
use crate::input::ToMain;
use crate::shell::{self, NOTE_FOR, Note, Screen, Session, Tab};
use crate::stop::StopNote;
use kiseki_api::{Event, Hello, StateDoc, text};
use kiseki_cli::console::{Front, Input, Kind};
use kiseki_cli::editor::{self, Action, ConsoleCompleter, Key};
use kiseki_cli::term::{self, TermEvent};
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::Backend;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;

/// Where the main thread's events come from: the input thread's channel
/// (a script in tests).
pub trait Inbox {
    /// The next message, if one is there (never blocks).
    fn next(&mut self) -> Option<ToMain>;
}

impl Inbox for Receiver<ToMain> {
    fn next(&mut self) -> Option<ToMain> {
        match self.try_recv() {
            Ok(m) => Some(m),
            Err(TryRecvError::Empty) => None,
            // The input thread is gone (it says why first when it can).
            Err(TryRecvError::Disconnected) => Some(ToMain::Ended("it stopped".into())),
        }
    }
}

/// The TUI's main-thread state over a ratatui back end.
pub struct App<B: Backend> {
    term: Terminal<B>,
    /// What is shown.
    pub screen: Screen,
    comp: ConsoleCompleter,
    inbox: Box<dyn Inbox>,
    sig: Option<Arc<AtomicBool>>,
    hist: Option<PathBuf>,
    clock: Clock,
    /// The log view's height at the last draw.
    view_h: usize,
    /// The daemon's instance last connected to.
    instance: Option<String>,
    /// The session is up since then.
    up_since: Option<Instant>,
    /// Put the real terminal back on drop.
    real: bool,
    /// The input thread ended: why.
    ended: Option<String>,
    /// The last log line is this "STOP NOT SENT" line, said this many
    /// times (a repeat counts there instead of adding a line).
    not_sent: Option<(String, usize)>,
}

impl<B: Backend> App<B> {
    /// Over a terminal and an inbox (tests: a `TestBackend`).
    pub fn with(term: Terminal<B>, inbox: Box<dyn Inbox>, screen: Screen, clock: Clock) -> App<B> {
        App {
            term,
            screen,
            comp: term::completer(),
            inbox,
            sig: None,
            hist: None,
            clock,
            view_h: 1,
            instance: None,
            up_since: None,
            real: false,
            ended: None,
            not_sent: None,
        }
    }

    /// The terminal (tests read its buffer).
    pub fn terminal(&self) -> &Terminal<B> {
        &self.term
    }

    /// The clock the app is timed on.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    fn width(&self) -> usize {
        self.term.size().map_or(80, |s| s.width as usize)
    }

    /// Draw now.
    pub fn draw(&mut self) {
        let now = self.clock.now();
        let s = &self.screen;
        let mut d = shell::Drawn::default();
        let _ = self.term.draw(|f| {
            d = shell::draw(f.buffer_mut(), s, now);
            if let Some(p) = d.cursor {
                f.set_cursor_position(p);
            }
        });
        self.view_h = d.log_rows.max(1);
        let total = log_height(&self.screen.model, self.width());
        self.screen.model.scroll = self
            .screen
            .model
            .scroll
            .min(total.saturating_sub(self.view_h));
    }

    /// A line in the Console log.
    pub fn say(&mut self, kind: Kind, t_s: Option<f64>, text: &str) {
        let w = self.width();
        self.not_sent = None;
        self.screen.model.push(kind, t_s, text, w);
    }

    /// A "STOP NOT SENT" line: a repeat of the last log line counts there
    /// ("(x N)") instead of adding one per press (a key held at a daemon
    /// that does not read).
    fn say_not_sent(&mut self, t: String) {
        if let Some((last, n)) = &mut self.not_sent
            && *last == t
            && let Some(e) = self.screen.model.log.back_mut()
        {
            *n += 1;
            e.text = format!("{t} (x {n})");
            return;
        }
        self.say(Kind::Error, None, &t);
        self.not_sent = Some((t, 1));
    }

    /// The input thread ended (the TUI then leaves): why.
    pub fn input_ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }

    /// The session is up with this hello. The state shown stays marked
    /// stale until this session's first state document.
    pub fn connected(&mut self, h: &Hello) {
        if self.instance.as_ref().is_some_and(|i| *i != h.instance) {
            self.say(Kind::Info, None, "the daemon restarted");
        }
        self.instance = Some(h.instance.clone());
        self.screen.model.printer = h.printer.clone();
        self.screen.daemon = Some(h.daemon.clone());
        self.screen.session = Session::Up;
        self.screen.state_fresh = false;
        self.screen.state_bad = false;
        self.up_since = Some(self.clock.now());
    }

    /// The session was up at `at` (and still is).
    fn up_at(&self, at: Instant) -> bool {
        self.screen.session == Session::Up && self.up_since.is_some_and(|u| at >= u)
    }

    /// The session is down (lost, or no daemon); why.
    pub fn down(&mut self, why: &str) {
        if self.screen.session != Session::Down(why.to_string()) {
            let was_up = self.screen.session == Session::Up;
            self.say(
                Kind::Error,
                None,
                &if was_up {
                    format!("connection lost: {why}; reconnecting every second")
                } else {
                    format!("no connection: {why}; trying every second")
                },
            );
        }
        self.screen.session = Session::Down(why.to_string());
        self.up_since = None;
        self.screen.model.busy = None;
    }

    /// Trying to connect again.
    pub fn connecting(&mut self) {
        if self.screen.session == Session::Up {
            self.screen.session = Session::Connecting;
            self.up_since = None;
        }
    }

    /// What the stop did. One outcome is shown at a time, the newest:
    /// a note (sent, answered, no answer) takes the place of an alarm (NOT
    /// sent, refused) and the other way round.
    fn stop_note(&mut self, n: StopNote) {
        let now = self.clock.now();
        let s = &mut self.screen.stop;
        let until = Some(now + NOTE_FOR);
        match n {
            StopNote::Armed { until } => {
                s.armed_until = Some(until);
                s.note = None;
            }
            StopNote::Disarmed => s.armed_until = None,
            StopNote::Sent { at } => {
                // The hint is for the first press; a further press in the
                // chain stops again, which the note says.
                s.armed_until = None;
                s.alarm = None;
                let stamp = shell::stamp(&self.screen, at);
                self.screen.stop.note = Some(Note {
                    text: format!("STOP sent {stamp}").trim_end().to_string(),
                    alarm: false,
                    until: None,
                });
                self.say(
                    Kind::Event(kiseki_api::Level::Error),
                    None,
                    "STOP sent (Ctrl-\\ twice)",
                );
            }
            StopNote::Answered(r) => {
                let t = if r.halted {
                    "STOP sent: halted"
                } else if r.pending {
                    "STOP sent: halts when bring-up ends"
                } else {
                    "STOP sent: no machine to halt"
                };
                s.alarm = None;
                s.note = Some(Note {
                    text: t.into(),
                    alarm: false,
                    until,
                });
                self.say(Kind::Out, None, t);
            }
            StopNote::Refused(e) => {
                s.note = None;
                s.alarm = Some(Note {
                    text: format!("STOP refused: {e}"),
                    alarm: true,
                    until,
                });
                self.say(Kind::Error, None, &format!("STOP refused: {e}"));
            }
            StopNote::NoAnswer { lost } => {
                let (t, log) = if lost {
                    (
                        "STOP sent, no answer, connection gone",
                        "STOP sent, not answered, and the connection to the daemon is gone: \
                         it will not act later; it is not sent again",
                    )
                } else {
                    (
                        "STOP sent, no answer in 2 s",
                        "STOP sent, no answer in 2 s: it waits in the daemon's socket and acts \
                         if the daemon reads it later; it is not sent again",
                    )
                };
                s.alarm = None;
                s.note = Some(Note {
                    text: t.into(),
                    alarm: true,
                    until,
                });
                self.say(Kind::Error, None, log);
            }
            StopNote::NotSent { why } => {
                s.armed_until = None;
                let t = format!("STOP NOT SENT: {why}");
                s.note = None;
                s.alarm = Some(Note {
                    text: t.clone(),
                    alarm: true,
                    until,
                });
                self.say_not_sent(t);
            }
            StopNote::LineUp => s.link = true,
            // Said by the stop line when it was up, and once per new reason
            // while it cannot come up (an API version that does not match,
            // a connect helper that failed).
            StopNote::LineDown(why) => {
                s.link = false;
                self.say(
                    Kind::Error,
                    None,
                    &format!("stop line down: {why} (the stop cannot be sent until it is back)"),
                );
            }
        }
    }

    /// A bracketed paste: one line goes into the console line (control
    /// characters left out: a pasted 0x1C is not a stop and not text);
    /// several lines are refused whole and nothing is inserted.
    fn paste(&mut self, text: &str) {
        let t = text.replace("\r\n", "\n").replace('\r', "\n");
        let t = t.strip_suffix('\n').unwrap_or(&t);
        if t.contains('\n') {
            let n = t.split('\n').count();
            self.say(
                Kind::Error,
                None,
                &format!(
                    "paste of {n} lines refused, nothing inserted: paste one line at a time, \
                     or put the lines in a file and run `batch FILE`"
                ),
            );
            return;
        }
        if !(self.screen.tab == Tab::Console && self.screen.line_focus) {
            self.say(
                Kind::Info,
                None,
                "paste ignored: the console line does not have the keyboard (Enter or `:` gives it)",
            );
            return;
        }
        for c in t.chars() {
            let c = if c == '\t' { ' ' } else { c };
            if c.is_control() {
                continue;
            }
            let _ = self.screen.ed.key(Key::Char(c), &self.comp);
        }
    }

    fn set_tab(&mut self, t: Tab) {
        self.screen.tab = t;
        self.screen.line_focus = t == Tab::Console;
    }

    fn handle(&mut self, e: TermEvent, at: Instant) -> Option<Input> {
        let page = self.view_h.saturating_sub(1).max(1);
        let m = &mut self.screen.model;
        match e {
            TermEvent::PageUp => m.scroll += page,
            TermEvent::PageDown => m.scroll = m.scroll.saturating_sub(page),
            TermEvent::ShiftUp => m.scroll += 1,
            TermEvent::ShiftDown => m.scroll = m.scroll.saturating_sub(1),
            TermEvent::Resize => {
                let _ = self.term.autoresize();
            }
            TermEvent::Key(k) => return self.key(k, at),
        }
        None
    }

    fn key(&mut self, k: Key, at: Instant) -> Option<Input> {
        let busy = self.screen.model.busy.is_some();
        // Alt-1..7: a tab from anywhere, the console line included.
        if let Key::Alt(c) = k
            && let Some(t) = Tab::of_key(c)
        {
            self.set_tab(t);
            return None;
        }
        if busy && k == Key::Ctrl('c') {
            return Some(Input::Interrupt);
        }
        if k == Key::End {
            self.screen.model.scroll = 0;
        }
        let in_line = self.screen.tab == Tab::Console && self.screen.line_focus;
        if !in_line {
            match k {
                Key::Char(c) if Tab::of_key(c).is_some() => {
                    self.set_tab(Tab::of_key(c).unwrap_or(Tab::Console));
                }
                Key::Char(':') | Key::Enter => self.set_tab(Tab::Console),
                Key::Char('q') => return Some(Input::Eof),
                Key::Ctrl('l') => {
                    let _ = self.term.clear();
                }
                _ => {}
            }
            return None;
        }
        // Esc leaves the line (its text stays), unless it ends a search.
        if k == Key::Esc && self.screen.ed.search_prompt().is_none() {
            self.screen.line_focus = false;
            return None;
        }
        match self.screen.ed.key(k, &self.comp) {
            Action::None => {}
            Action::Submit(l) => {
                self.screen.model.scroll = 0;
                editor::append_history(self.hist.as_deref(), &l);
                // Typed while the session was not up (down, or still
                // connecting): never sent, then or later. Leaving works
                // whatever the connection.
                let leave = matches!(l.split_whitespace().next(), Some("quit" | "exit"));
                if !leave && !self.up_at(at) {
                    if !l.trim().is_empty() {
                        self.say(Kind::Error, None, &format!("not connected: not sent: {l}"));
                    }
                    return None;
                }
                // Echoed when it runs (`busy`), so that a line typed ahead
                // appears after the answer before it; an immediate word
                // goes at once, and so its echo.
                if busy {
                    if kiseki_cli::client::is_immediate(&l) {
                        self.say(Kind::Echo, None, &l);
                    } else if !l.trim().is_empty() {
                        self.say(Kind::Info, None, &format!("queued: {l}"));
                    }
                }
                return Some(Input::Line(l));
            }
            Action::Eof => return Some(Input::Eof),
            Action::Interrupt => return Some(Input::Interrupt),
            Action::Redraw => {
                let _ = self.term.clear();
            }
            Action::Candidates(c) => self.say(Kind::Info, None, &c.join("  ")),
        }
        None
    }

    /// Take what the input thread sent (stop notes are applied, the first
    /// input found is returned), then draw.
    pub fn poll_input(&mut self) -> Option<Input> {
        if self
            .sig
            .as_ref()
            .is_some_and(|s| s.swap(false, Ordering::SeqCst))
        {
            return Some(Input::Terminate);
        }
        let mut got = None;
        while got.is_none()
            && let Some(m) = self.inbox.next()
        {
            match m {
                ToMain::Stop(n) => self.stop_note(n),
                ToMain::Term(e, at) => got = self.handle(e, at),
                ToMain::Paste(p, _) => self.paste(&p),
                ToMain::Ended(why) => {
                    // No key and no stop works any more: leave (the
                    // caller restores the terminal and says why).
                    self.ended = Some(why);
                    got = Some(Input::Terminate);
                }
            }
        }
        self.draw();
        got
    }
}

/// The TUI on the process's terminal.
pub type RealApp = App<ratatui::backend::CrosstermBackend<std::io::Stdout>>;

impl RealApp {
    /// The alternate screen, raw mode and bracketed paste on, the history
    /// loaded.
    pub fn open(inbox: Box<dyn Inbox>, screen: Screen) -> kiseki_cli::client::Res<RealApp> {
        use ratatui::crossterm::{event::EnableBracketedPaste, execute, terminal};
        panic_hook();
        let sig = term::signal_flag();
        let hist = editor::history_path();
        let fail = |e: std::io::Error| kiseki_cli::client::Fail::failed(format!("terminal: {e}"));
        // Not `ratatui::try_init`: its panic hook puts the terminal back on
        // a panic of any thread, which would leave raw mode off (Ctrl-\ a
        // SIGQUIT) while the main thread still runs. [`panic_hook`] does
        // it for the main thread only.
        terminal::enable_raw_mode().map_err(fail)?;
        let mut out = std::io::stdout();
        if let Err(e) = execute!(out, terminal::EnterAlternateScreen, EnableBracketedPaste) {
            restore();
            return Err(fail(e));
        }
        let t = match Terminal::new(ratatui::backend::CrosstermBackend::new(out)) {
            Ok(t) => t,
            Err(e) => {
                restore();
                return Err(fail(e));
            }
        };
        let mut a = App::with(t, inbox, screen, Clock::real());
        a.screen.ed = editor::Editor::new(editor::load_history(hist.as_deref()));
        a.hist = hist;
        a.sig = Some(sig);
        a.real = true;
        Ok(a)
    }
}

/// Put the terminal back: bracketed paste off, raw mode off, the main
/// screen, the cursor shown.
pub fn restore() {
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        ratatui::crossterm::event::DisableBracketedPaste
    );
    term::restore_terminal();
}

/// A panic's report while the terminal is the TUI's, kept to be printed
/// once it is restored: the first [`LATE_KEPT`], then only their count (a
/// helper retried every second would otherwise pile them up for hours).
static LATE: std::sync::Mutex<(Vec<String>, usize)> = std::sync::Mutex::new((Vec::new(), 0));

/// How many panic reports of other threads are kept for [`late_panics`].
pub const LATE_KEPT: usize = 4;

/// The panic reports of threads other than the main one, taken (to print
/// after the terminal is restored); past [`LATE_KEPT`], one line counts
/// the rest.
pub fn late_panics() -> Vec<String> {
    LATE.lock()
        .map(|mut l| {
            let (mut v, more) = std::mem::take(&mut *l);
            if more > 0 {
                v.push(format!("... and {more} more panic reports like these"));
            }
            v
        })
        .unwrap_or_default()
}

/// A panic puts the terminal back only when it is the main thread's (the
/// process then ends). Another thread's panic leaves raw mode on, so
/// Ctrl-\ stays a key and never a SIGQUIT while the main thread still
/// runs; its report is kept for [`late_panics`]. The input thread's panic
/// also reaches the main thread ([`ToMain::Ended`]), which leaves.
pub fn panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            if restores_on_panic(std::thread::current().name()) {
                restore();
                prev(i);
            } else if let Ok(mut l) = LATE.lock() {
                if l.0.len() < LATE_KEPT {
                    let name = std::thread::current().name().unwrap_or("?").to_string();
                    l.0.push(format!("thread `{name}` panicked: {i}"));
                } else {
                    l.1 += 1;
                }
            }
        }));
    });
}

/// Whether a panic on the thread named `name` restores the terminal: the
/// main thread's only.
pub fn restores_on_panic(name: Option<&str>) -> bool {
    name == Some("main")
}

impl<B: Backend> Drop for App<B> {
    fn drop(&mut self) {
        if self.real {
            restore();
        }
    }
}

/// The app shared between the reconnect loop and the console runner (the
/// runner owns its front for one session at a time).
pub struct AppFront<B: Backend>(pub Rc<RefCell<App<B>>>);

impl<B: Backend> Front for AppFront<B> {
    fn poll(&mut self) -> Option<Input> {
        self.0.borrow_mut().poll_input()
    }

    fn line(&mut self, kind: Kind, text: &str) {
        self.0.borrow_mut().say(kind, None, text);
    }

    fn event(&mut self, e: &Event) {
        let k = match e.progress {
            Some(_) => Kind::Progress,
            None => Kind::Event(e.level),
        };
        self.0
            .borrow_mut()
            .say(k, Some(e.t_s), &text::event_line(e));
    }

    fn busy(&mut self, running: Option<&str>) {
        let mut a = self.0.borrow_mut();
        if let Some(l) = running.filter(|l| !l.is_empty()) {
            a.say(Kind::Echo, None, l);
        }
        a.screen.model.busy = running.map(String::from);
    }

    fn state(&mut self, d: &StateDoc) {
        let mut a = self.0.borrow_mut();
        let now = a.clock.now();
        a.screen.daemon_at = Some((d.t_s, now));
        a.screen.model.doc = Some(d.clone());
        a.screen.state_fresh = true;
        a.screen.state_bad = false;
    }

    /// The objects stopped parsing (the runner logs why, once): the last
    /// good state stays drawn, marked stale, until one parses again.
    fn state_failed(&mut self, _why: &str) {
        let mut a = self.0.borrow_mut();
        a.screen.state_fresh = false;
        a.screen.state_bad = true;
    }

    fn wants_state(&self) -> bool {
        true
    }
}

/// The time now on the app's clock.
pub fn now<B: Backend>(a: &Rc<RefCell<App<B>>>) -> Instant {
    a.borrow().clock.now()
}
