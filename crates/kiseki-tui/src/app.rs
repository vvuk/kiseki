// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The main thread's side of `ks-tui`: the [`App`] is the console
//! runner's front end ([`Front`]). It takes the terminal events and the
//! stop's notes from the input thread, keeps the [`Screen`] and draws it.

use crate::ask::{Answer, Target};
use crate::console_tab::log_height;
use crate::dashboard::{self, Press};
use crate::field::FieldStep;
use crate::held::Held;
use crate::input::ToMain;
use crate::panel::{Effect, KeyId, PanelId, View};
use crate::panels::job_key;
use crate::rules;
use crate::shell::{self, NOTE_FOR, Note, Popup, Screen, Session, Tab};
use crate::stop::StopNote;
use kiseki_api::{Call, Event, Hello, StateDoc, text};
use kiseki_cli::console::{Front, Input, Kind};
use kiseki_cli::editor::{self, Action, ConsoleCompleter, Key};
use kiseki_cli::term::{self, TermEvent};
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::Backend;
use std::cell::RefCell;
use std::collections::HashMap;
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
    /// The panels' requests waiting for their answer: tag -> (panel,
    /// what, method).
    pending: HashMap<u64, (PanelId, String, &'static str)>,
    /// The next request's tag.
    next_tag: u64,
    /// The last event of each key that moves or adjusts.
    held: Held,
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
            pending: HashMap::new(),
            next_tag: 1,
            held: Held::default(),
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
        if self.instance.is_some() {
            self.stale_field("the session was renewed");
        }
        self.instance = Some(h.instance.clone());
        self.screen.model.printer = h.printer.clone();
        self.screen.daemon = Some(h.daemon.clone());
        self.screen.session = Session::Up;
        self.screen.state_fresh = false;
        self.screen.state_bad = false;
        self.up_since = Some(self.clock.now());
    }

    /// Tests: the session is up from now (no hello needed).
    #[cfg(test)]
    pub(crate) fn force_up(&mut self) {
        self.screen.session = Session::Up;
        self.up_since = Some(self.clock.now());
    }

    /// Tests: every request answered and every held key let go (a fresh
    /// start for the next press).
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        self.pending.clear();
        self.held.clear();
    }

    /// Tests: the requests waiting for their answer, by method.
    #[cfg(test)]
    pub(crate) fn pending_methods(&self) -> Vec<&'static str> {
        self.pending.values().map(|p| p.2).collect()
    }

    /// Tests: the session came up at `at`.
    #[cfg(test)]
    pub(crate) fn up_since_for_test(&mut self, at: Instant) {
        self.up_since = Some(at);
    }

    /// Tests: the terminal's size.
    #[cfg(test)]
    pub(crate) fn resize_for_test(&mut self, w: u16, h: u16) {
        let _ = self.term.resize(ratatui::layout::Rect::new(0, 0, w, h));
    }

    /// Tests: the stop line says a stop was sent at `at`.
    #[cfg(test)]
    pub(crate) fn stop_sent(&mut self, at: Instant) {
        self.stop_note(StopNote::Sent { at });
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
        self.withdraw("the connection to the daemon is gone");
        self.stale_field("the connection was lost");
    }

    /// Trying to connect again.
    pub fn connecting(&mut self) {
        if self.screen.session == Session::Up {
            self.screen.session = Session::Connecting;
            self.up_since = None;
            self.withdraw("the connection to the daemon is gone");
            self.stale_field("the connection was lost");
        }
    }

    /// The open field (if any) was typed for a state that is gone
    /// (`what` happened since): its Enter is refused until an edit.
    fn stale_field(&mut self, what: &str) {
        if let Some(f) = &mut self.screen.field {
            f.mark_stale(format!(
                "{what} since it was typed: edit the value to send it"
            ));
        }
    }

    /// A field open while the machine is halted is stale.
    fn check_field(&mut self) {
        if self.screen.field.is_some()
            && self
                .screen
                .live_doc()
                .is_some_and(crate::console_tab::halted)
        {
            self.stale_field("the machine halted");
        }
    }

    /// Withdraw the open question (if any), saying why in the footer.
    fn withdraw(&mut self, why: &str) {
        if self.screen.question.take().is_some() {
            self.screen.flash = Some(format!("question withdrawn: {why}"));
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
                // A sent stop withdraws every open question and makes the
                // open field stale.
                if self.screen.question.take().is_some() {
                    self.screen.flash = Some("question withdrawn: a stop was sent".into());
                }
                self.stale_field("a stop was sent");
                let s = &mut self.screen.stop;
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
        if self.screen.question.take().is_some() {
            self.screen.flash = Some("question withdrawn: a paste is not an answer".into());
            return;
        }
        if !(self.screen.tab == Tab::Console && self.screen.line_focus || self.screen.line_open) {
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
        self.screen.line_open = false;
        self.screen.popup = None;
    }

    fn term_size(&self) -> (u16, u16) {
        self.term.size().map_or((80, 24), |s| (s.width, s.height))
    }

    /// A terminal event read at `at` (tests drive it directly).
    pub(crate) fn handle(&mut self, e: TermEvent, at: Instant) -> Option<Input> {
        if e == TermEvent::Resize {
            let _ = self.term.autoresize();
            return None;
        }
        if !matches!(e, TermEvent::Key(_)) {
            // A key that is not an answer: the question goes, nothing
            // acts; a field and the key reference take it as nothing.
            if self.screen.question.take().is_some() {
                self.screen.flash = Some("question withdrawn".into());
                return None;
            }
            self.screen.flash = None;
            self.screen.flash_log = false;
            if self.screen.field.is_some() {
                return None;
            }
            if self.screen.help {
                self.screen.help = false;
                return None;
            }
        }
        if dashboard_keys(&self.screen, self.term_size()) {
            match e {
                TermEvent::BackTab => self.screen.dash.step(-1),
                TermEvent::PageUp | TermEvent::PageDown => {
                    if let Some(k) = KeyId::of(&e) {
                        return self.panel_key(k, at);
                    }
                }
                TermEvent::Key(k) => return self.key(k, at),
                _ => {}
            }
            return None;
        }
        let page = self.view_h.saturating_sub(1).max(1);
        let m = &mut self.screen.model;
        match e {
            TermEvent::PageUp => m.scroll += page,
            TermEvent::PageDown => m.scroll = m.scroll.saturating_sub(page),
            TermEvent::ShiftUp => m.scroll += 1,
            TermEvent::ShiftDown => m.scroll = m.scroll.saturating_sub(1),
            TermEvent::Key(k) => return self.key(k, at),
            TermEvent::Resize | TermEvent::BackTab => {}
        }
        None
    }

    fn key(&mut self, k: Key, at: Instant) -> Option<Input> {
        // An open question owns the keyboard: only `y` acts (after the
        // guard); any other key withdraws it without acting.
        // Its life and its target are checked before the key is given to
        // it: a key read after the 10 s, or after the target changed, is
        // not an answer (it withdraws the question and does nothing else).
        if self.screen.question.is_some()
            && let Some(why) = self.question_gone(at)
        {
            self.withdraw(why);
            return None;
        }
        if let Some(q) = &self.screen.question {
            let panel = q.panel;
            let origin = KeyId::Char(q.key);
            match q.key(k, at) {
                Answer::Stay => {}
                Answer::Withdraw => {
                    self.screen.question = None;
                    self.screen.flash = Some("question withdrawn: nothing sent".into());
                }
                Answer::Act(call, what) => {
                    self.screen.question = None;
                    return self.send(panel, origin, call, what, at).ok();
                }
            }
            return None;
        }
        // A late `y` (its question just withdrawn) does nothing and keeps
        // the reason in view.
        if k == Key::Char('y')
            && self
                .screen
                .flash
                .as_deref()
                .is_some_and(|f| f.starts_with("question withdrawn"))
        {
            return None;
        }
        self.screen.flash = None;
        self.screen.flash_log = false;
        // A number field owns the keyboard.
        self.check_field();
        if let Some(f) = &mut self.screen.field {
            match f.key(k) {
                FieldStep::Edit => {}
                FieldStep::Cancel => self.screen.field = None,
                FieldStep::Done(v) => {
                    let f = self.screen.field.take()?;
                    let now = self.clock.now();
                    let e = {
                        let s = &mut self.screen;
                        let cx = shell::cx_parts(
                            s.blocked(),
                            s.live_doc().map(|d| d.summary),
                            s.stale(),
                            s.objs.as_ref(),
                            &s.theme,
                            now,
                            &s.hist,
                            &s.model,
                        );
                        match s.dash.panels.iter_mut().find(|p| p.id() == f.panel) {
                            Some(p) => p.field(&f.what, v, &cx),
                            None => Effect::None,
                        }
                    };
                    // A field always has its opening key (set in
                    // `effect`); without one nothing is sent.
                    let origin = f.origin;
                    if let Effect::Send { call, what } = e {
                        let r = match origin {
                            Some(o) => self.send(f.panel, o, call, what, at),
                            None => Err("the key that opened it is not known".into()),
                        };
                        return match r {
                            Ok(i) => Some(i),
                            Err(why) => {
                                // The field stays, with why, stale: Esc
                                // leaves it, an edit takes Enter again.
                                let mut f = f;
                                f.mark_stale(format!("{why}: edit the value to send it"));
                                f.error = Some(why);
                                self.screen.field = Some(f);
                                None
                            }
                        };
                    }
                    return self.effect(f.panel, origin.unwrap_or(KeyId::Enter), e, at);
                }
            }
            return None;
        }
        if self.screen.help {
            self.screen.help = false;
            return None;
        }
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
        if self.screen.popup.is_some() {
            return self.popup_key(k);
        }
        let on_line = self.screen.tab == Tab::Console && self.screen.line_focus;
        if self.screen.line_open && !on_line {
            if k == Key::Esc && self.screen.ed.search_prompt().is_none() {
                self.screen.line_open = false;
                return None;
            }
            let r = self.line_key(k, at);
            if matches!(r, Some(Input::Line(_))) {
                self.screen.line_open = false;
                self.screen.flash_log = true;
            }
            return r;
        }
        if k == Key::End && !dashboard_keys(&self.screen, self.term_size()) {
            self.screen.model.scroll = 0;
        }
        if on_line {
            // Esc leaves the line (its text stays), unless it ends a search.
            if k == Key::Esc && self.screen.ed.search_prompt().is_none() {
                self.screen.line_focus = false;
                return None;
            }
            return self.line_key(k, at);
        }
        if dashboard_keys(&self.screen, self.term_size()) {
            // The focused panel's table first: the only dispatch of a
            // panel's keys.
            if let Some(id) = KeyId::of(&TermEvent::Key(k))
                && !crate::panel::global(id)
            {
                let listed = self.screen.dash.focused().is_some_and(|p| {
                    let cx = self.screen.cx(self.clock.now());
                    crate::panel::find(&p.keys(&cx, self.screen.dash.view()), id).is_some()
                });
                if listed {
                    return self.panel_key(id, at);
                }
            }
            match k {
                Key::Tab => self.screen.dash.step(1),
                Key::Char('z') => {
                    let console = self
                        .screen
                        .dash
                        .focused()
                        .is_some_and(|p| p.id() == PanelId::Console);
                    if console && !self.screen.dash.zoom {
                        self.set_tab(Tab::Console);
                    } else {
                        self.screen.dash.zoom = !self.screen.dash.zoom;
                    }
                }
                Key::Esc => self.screen.dash.zoom = false,
                _ => return self.global_key(k),
            }
            return None;
        }
        self.global_key(k)
    }

    /// The keys of every tab when nothing else takes them.
    fn global_key(&mut self, k: Key) -> Option<Input> {
        match k {
            Key::Char(c) if Tab::of_key(c).is_some() => {
                self.set_tab(Tab::of_key(c).unwrap_or(Tab::Console));
            }
            Key::Char(':') if self.screen.tab != Tab::Console => {
                self.screen.line_open = true;
            }
            Key::Char(':') | Key::Enter if self.screen.tab == Tab::Console => {
                self.screen.line_focus = true;
            }
            Key::Char('?') => self.screen.help = true,
            Key::Char('q') => return Some(Input::Eof),
            Key::Ctrl('l') => {
                let _ = self.term.clear();
            }
            _ => {}
        }
        None
    }

    /// A key on the console line (the Console tab's or the `:` line).
    fn line_key(&mut self, k: Key, at: Instant) -> Option<Input> {
        let busy = self.screen.model.busy.is_some();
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
            Action::Candidates(c) => self.open_popup(c),
        }
        None
    }

    /// Completion candidates as a popup, each with its help and, where an
    /// enable rule maps to the word, why it would be refused now.
    fn open_popup(&mut self, c: Vec<String>) {
        let now = self.clock.now();
        let cx = self.screen.cx(now);
        let first = self.screen.ed.line().split_whitespace().count() <= 1;
        let cands = c
            .into_iter()
            .map(|w| {
                let about = if first { about(&w) } else { String::new() };
                let why = if first { word_why(&w, &cx) } else { None };
                (w, about, why)
            })
            .collect();
        self.screen.popup = Some(Popup { cands, sel: 0 });
    }

    fn popup_key(&mut self, k: Key) -> Option<Input> {
        let Some(p) = &mut self.screen.popup else {
            return None;
        };
        let n = p.cands.len();
        match k {
            Key::Up => p.sel = p.sel.checked_sub(1).unwrap_or(n.saturating_sub(1)),
            Key::Down => p.sel = if p.sel + 1 >= n { 0 } else { p.sel + 1 },
            Key::Tab | Key::Enter => {
                let w = p.cands.get(p.sel).map(|c| c.0.clone());
                self.screen.popup = None;
                if let Some(w) = w {
                    let line = self.screen.ed.line();
                    let cur = self.screen.ed.cursor();
                    let before: String = line.chars().take(cur).collect();
                    let after: String = line.chars().skip(cur).collect();
                    let (start, _) = kiseki_cli::editor::Completer::complete(&self.comp, &before);
                    let mut new = before[..start.min(before.len())].to_string() + &w;
                    if !w.ends_with('/') {
                        new.push(' ');
                    }
                    self.screen.ed.set_line(&(new + after.trim_start()));
                }
            }
            Key::Esc => self.screen.popup = None,
            _ => {
                // Any other key closes the popup and goes to the line.
                self.screen.popup = None;
                return self.key(k, self.clock.now());
            }
        }
        None
    }

    /// A key the focused Dashboard panel lists.
    fn panel_key(&mut self, k: KeyId, at: Instant) -> Option<Input> {
        let now = self.clock.now();
        // A key that moves or adjusts: every event of it is timed, taken
        // or not (one act per run of its events, so once while held).
        let held = self
            .screen
            .dash
            .focused()
            .filter(|p| p.held(k))
            .map(|p| (self.held.pass((p.id(), k), at), p.held_alt(k)));
        let (id, r) = {
            let s = &mut self.screen;
            let cx = shell::cx_parts(
                s.blocked(),
                s.live_doc().map(|d| d.summary),
                s.stale(),
                s.objs.as_ref(),
                &s.theme,
                now,
                &s.hist,
                &s.model,
            );
            let id = s.dash.focused().map(|p| p.id());
            (id, dashboard::press(&mut s.dash, k, &cx))
        };
        let id = id?;
        match r {
            Press::NotListed => None,
            Press::Disabled(why) => {
                self.screen.flash = Some(format!("off: {why}"));
                None
            }
            Press::Acted(e)
                if matches!(held, Some((false, _))) && matches!(*e, Effect::Send { .. }) =>
            {
                let alt = held.map_or("", |h| h.1);
                self.screen.flash = Some(format!(
                    "held key: one step per press; wait a second between presses, or {alt}"
                ));
                None
            }
            Press::Acted(e) => self.effect(id, k, *e, at),
        }
    }

    /// What a panel's key `origin` (or its field) does.
    fn effect(&mut self, panel: PanelId, origin: KeyId, e: Effect, at: Instant) -> Option<Input> {
        match e {
            Effect::None => None,
            Effect::Send { call, what } => self.send(panel, origin, call, what, at).ok(),
            Effect::Ask(q) => {
                self.screen.question = Some(q);
                None
            }
            Effect::Field(mut f) => {
                f.origin = Some(origin);
                self.screen.field = Some(f);
                None
            }
            Effect::Goto(t) => {
                self.set_tab(t);
                None
            }
            Effect::OpenLine => {
                self.screen.line_open = true;
                None
            }
            Effect::Scroll(n) => {
                let m = &mut self.screen.model;
                m.scroll = match n {
                    0 => 0,
                    n if n > 0 => m.scroll + n as usize,
                    n => m.scroll.saturating_sub(n.unsigned_abs() as usize),
                };
                None
            }
        }
    }

    /// The one gate of every machine request from a panel (its key, a
    /// question's `y`, a field's Enter): at the moment of sending,
    /// 1. the session was up when the key came (never sent later);
    /// 2. the action's key `origin` is still listed enabled in the
    ///    panel's table against the state now (what the footer would
    ///    show), so a field or a question cannot send what is now off;
    /// 3. no request of the same method is unanswered (the web's `isBusy`:
    ///    one `machine.jog` in flight, so a held key leaves no queue of
    ///    moves behind it).
    ///
    /// A refusal says why in the panel's title, the footer and the log,
    /// and is returned; nothing is sent. The answer comes to
    /// [`App::answer`].
    fn send(
        &mut self,
        panel: PanelId,
        origin: KeyId,
        call: Call,
        what: String,
        at: Instant,
    ) -> Result<Input, String> {
        let method = call.method();
        let why = if !self.up_at(at) {
            Some("not connected".to_string())
        } else if let Some(w) = self.enable_why(panel, origin) {
            Some(format!("off now: {w}"))
        } else if self.pending.values().any(|p| p.2 == method) {
            Some(busy_why(method))
        } else {
            None
        };
        if let Some(why) = why {
            self.say(Kind::Error, None, &format!("{why}: not sent: {what}"));
            self.screen.flash = Some(format!("not sent: {why}"));
            let until = self.clock.now() + NOTE_FOR;
            self.screen
                .notes
                .insert(panel, (format!("not sent: {why}"), until));
            return Err(why);
        }
        let tag = self.next_tag;
        self.next_tag += 1;
        self.say(Kind::Info, None, &format!("→ {what}"));
        self.pending.insert(tag, (panel, what, method));
        Ok(Input::Send { call, tag })
    }

    /// Why the key `origin` of `panel` is not enabled now (`None`: it is),
    /// from the panel's own table against the state now.
    fn enable_why(&self, panel: PanelId, origin: KeyId) -> Option<String> {
        let s = &self.screen;
        let Some(p) = s.dash.panels.iter().find(|p| p.id() == panel) else {
            return Some("no such panel".into());
        };
        let view = if s.dash.focused().is_some_and(|f| f.id() == panel) {
            s.dash.view()
        } else {
            View::Basic
        };
        let cx = s.cx(self.clock.now());
        match crate::panel::find(&p.keys(&cx, view), origin) {
            None => Some("not offered now".into()),
            Some(h) => h.enabled.clone().err(),
        }
    }

    /// The answer to a panel's request: a refusal goes to the log and to
    /// the panel's title for [`NOTE_FOR`].
    pub fn answer(&mut self, tag: u64, r: Result<serde_json::Value, String>) {
        let Some((panel, what, _)) = self.pending.remove(&tag) else {
            return;
        };
        match r {
            Ok(_) => self.say(Kind::Out, None, &format!("{what}: done")),
            Err(e) => {
                self.say(Kind::Error, None, &format!("{what}: {e}"));
                let until = self.clock.now() + NOTE_FOR;
                self.screen
                    .notes
                    .insert(panel, (format!("refused: {e}"), until));
            }
        }
    }

    /// Withdraw the question when its time is up or its target changed or
    /// went.
    fn check_question(&mut self) {
        let now = self.clock.now();
        if let Some(why) = self.question_gone(now) {
            self.withdraw(why);
        }
    }

    /// Why the open question is no longer valid at `at` (its 10 s are up,
    /// its target changed or went), against the state now; `None`: it
    /// stands (or there is none).
    fn question_gone(&self, at: Instant) -> Option<&'static str> {
        let q = self.screen.question.as_ref()?;
        if q.expired(at) || q.expired(self.clock.now()) {
            return Some("10 s passed");
        }
        let cx = self.screen.cx(self.clock.now());
        let gone = match &q.target {
            Target::Job(k) => {
                let r = rules::reasons(
                    cx.blocked.as_deref(),
                    cx.summary,
                    cx.job().map(|j| j.state.as_str()),
                );
                job_key(&cx).as_ref() != Some(k) || r.cancel.is_some()
            }
            Target::Heaters(names) => {
                let now: Vec<String> = cx.heaters().iter().map(|(n, _)| n.to_string()).collect();
                now != *names || rules::all_off_blocked(cx.summary, cx.busy, false).is_some()
            }
            Target::Machine => {
                let r = rules::machine_reasons(cx.blocked.as_deref(), cx.summary);
                match q.call {
                    Call::MachineRecover => r.recover.is_some(),
                    _ => r.reconnect.is_some(),
                }
            }
        };
        gone.then_some("its target changed")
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
        // The state the runner applied since the last poll (objects,
        // state document) counts before this poll's keys: a question whose
        // target changed is withdrawn before any key reaches it.
        self.check_question();
        self.check_field();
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
        self.check_question();
        self.draw();
        got
    }
}

/// Why a request of `method` is not sent while one is unanswered (the
/// web's words where it has them).
fn busy_why(method: &str) -> String {
    match method {
        "machine.jog" => "waiting for the last jog".into(),
        "gcode_offset.adjust" => "waiting for the last step".into(),
        m => format!("waiting for the answer to the last {m}"),
    }
}

/// The Dashboard's panels take keys now.
fn dashboard_keys(s: &Screen, term: (u16, u16)) -> bool {
    shell::dash_live(s, term) && s.popup.is_none()
}

/// A command word's one-line help (clap's `about`).
pub fn about(word: &str) -> String {
    use clap::CommandFactory as _;
    let c = kiseki_cli::cli::Line::command();
    c.find_subcommand(word)
        .and_then(|s| s.get_about())
        .map_or_else(String::new, |a| a.to_string())
}

/// Why a command word would be refused now, where an enable rule maps to
/// it (`None`: no rule says no).
pub fn word_why(word: &str, cx: &crate::panel::Cx) -> Option<String> {
    let r = rules::reasons(
        cx.blocked.as_deref(),
        cx.summary,
        cx.job().map(|j| j.state.as_str()),
    );
    let m = rules::machine_reasons(cx.blocked.as_deref(), cx.summary);
    match word {
        "heater" | "fan" | "speed" | "flow" => r.heat,
        "home" | "jog" | "enable" | "disable" | "endstops" | "probe-at" => r.moves,
        "pause" => r.pause,
        "resume" => r.resume,
        "cancel" => r.cancel,
        "recover" => m.recover,
        "reconnect" => m.reconnect,
        _ => None,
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

    fn objects(&mut self, m: &kiseki_api::objects::Model, _t_s: f64) {
        self.0.borrow_mut().screen.objs = Some(m.clone());
    }

    fn answer(&mut self, tag: u64, r: Result<serde_json::Value, String>) {
        self.0.borrow_mut().answer(tag, r);
    }

    fn state(&mut self, d: &StateDoc) {
        let mut a = self.0.borrow_mut();
        let now = a.clock.now();
        let hs: Vec<(String, Option<f64>, f64)> = d
            .heaters
            .iter()
            .map(|h| (h.name.clone(), h.temp, h.target))
            .collect();
        a.screen.hist.push(now, &hs);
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
