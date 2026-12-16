// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The input thread (docs/proposals/tui-proposal.md section 3.3 and
//! 4.3): it reads the terminal, recognises the stop key itself and sends
//! the stop on its own line ([`crate::stop`]); every other event goes to
//! the main thread over a channel, together with what the stop did. The
//! stop key never reaches the main thread, so no field, line or
//! question sees it, and nothing the main thread does can delay a stop.

use crate::stop::{StopKeys, StopLine, StopNote, StopStep};
use kiseki_cli::editor::Key;
use kiseki_cli::term::{TermEvent, convert};
use kiseki_time::Clock;
use ratatui::crossterm::event::{Event, KeyEventKind, MouseEventKind};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How long one wait for a terminal event lasts at most: the stop line's
/// tick (answers, reconnects, the no-answer note) runs at least this
/// often.
pub const POLL: Duration = Duration::from_millis(25);

/// A terminal event as the stop rule sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InEvent {
    /// Ctrl-\ (or what the terminal sends for it).
    StopKey,
    /// A key or a mouse click: disarms. The main thread gets the event
    /// when it is one it uses.
    Disarm(Option<TermEvent>),
    /// A bracketed paste: disarms, and never presses the stop key, what
    /// ever it holds (0x1C bytes too). The main thread gets its text.
    Paste(String),
    /// Mouse motion, the wheel, a resize, focus: does not disarm. The main
    /// thread gets the event when it is one it uses.
    Pass(Option<TermEvent>),
}

/// A crossterm event as an [`InEvent`]; `None`: nothing at all (a key
/// release, which must not disarm the press it ends).
pub fn classify(e: &Event) -> Option<InEvent> {
    Some(match e {
        Event::Key(k) => {
            if !matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                return None;
            }
            match convert(*k) {
                // Raw mode makes Ctrl-\ the byte 0x1C, which crossterm
                // reports as Ctrl-4 (section 4.2); a terminal with the kitty
                // keyboard protocol would report Ctrl-\ itself.
                Some(TermEvent::Key(Key::Ctrl('4' | '\\'))) => InEvent::StopKey,
                other => InEvent::Disarm(other),
            }
        }
        Event::Paste(p) => InEvent::Paste(p.clone()),
        Event::Mouse(m) => match m.kind {
            MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => {
                InEvent::Disarm(None)
            }
            _ => InEvent::Pass(None),
        },
        Event::Resize(..) => InEvent::Pass(Some(TermEvent::Resize)),
        Event::FocusGained | Event::FocusLost => InEvent::Pass(None),
    })
}

/// What the input thread hands the main thread.
#[derive(Debug, Clone, PartialEq)]
pub enum ToMain {
    /// A terminal event that is not the stop key, with when it was read
    /// (a line is sent only if its Enter came while the session was up).
    Term(TermEvent, Instant),
    /// What the stop did.
    Stop(StopNote),
    /// A paste (bracketed), with when it was read.
    Paste(String, Instant),
    /// The input thread ended (it panicked): no key, and no stop, works
    /// any more. The main thread leaves.
    Ended(String),
}

/// The input thread's logic, one step at a time (the thread's loop calls
/// [`InputCore::step`] with each event, or none, and the time).
pub struct InputCore {
    keys: StopKeys,
    line: StopLine,
    /// The window shown as armed ends then.
    armed: Option<Instant>,
    /// The line's state as last reported.
    link_up: bool,
}

impl InputCore {
    /// Over a stop line.
    pub fn new(line: StopLine) -> InputCore {
        InputCore {
            keys: StopKeys::new(),
            line,
            armed: None,
            link_up: false,
        }
    }

    /// One event (or none) at `now`: what the main thread is to get.
    pub fn step(&mut self, ev: Option<InEvent>, now: Instant) -> Vec<ToMain> {
        let mut out = Vec::new();
        match ev {
            Some(InEvent::StopKey) => match self.keys.press(now) {
                StopStep::Armed => {
                    let until = now + StopKeys::WINDOW;
                    self.armed = Some(until);
                    out.push(ToMain::Stop(StopNote::Armed { until }));
                }
                StopStep::Fire => {
                    let n = self.line.send(now);
                    self.armed = self.keys.armed_until(now);
                    out.push(ToMain::Stop(n));
                }
            },
            Some(InEvent::Disarm(e)) => {
                self.keys.other();
                if self.armed.take().is_some() {
                    out.push(ToMain::Stop(StopNote::Disarmed));
                }
                out.extend(e.map(|e| ToMain::Term(e, now)));
            }
            Some(InEvent::Paste(p)) => {
                self.keys.other();
                if self.armed.take().is_some() {
                    out.push(ToMain::Stop(StopNote::Disarmed));
                }
                out.push(ToMain::Paste(p, now));
            }
            Some(InEvent::Pass(e)) => out.extend(e.map(|e| ToMain::Term(e, now))),
            None => {}
        }
        if self.armed.is_some() && !self.keys.armed(now) {
            self.armed = None;
            out.push(ToMain::Stop(StopNote::Disarmed));
        }
        for n in self.line.tick(now) {
            match &n {
                StopNote::LineUp => self.link_up = true,
                StopNote::LineDown(_) => self.link_up = false,
                _ => {}
            }
            out.push(ToMain::Stop(n));
        }
        // A failed write takes the line down inside `send`.
        if self.link_up && !self.line.up() {
            self.link_up = false;
            let why = self.line.why_down().unwrap_or("down").to_string();
            out.push(ToMain::Stop(StopNote::LineDown(why)));
        }
        out
    }
}

/// Where terminal events come from (the terminal; a script in tests).
pub trait EventSource: Send {
    /// The next event, waiting at most `wait`.
    fn next(&mut self, wait: Duration) -> Option<Event>;
}

/// The process's terminal.
pub struct Crossterm;

impl EventSource for Crossterm {
    fn next(&mut self, wait: Duration) -> Option<Event> {
        // The only real-time wait of the TUI: crossterm's own poll on the
        // terminal (section 3.3).
        match ratatui::crossterm::event::poll(wait) {
            Ok(true) => ratatui::crossterm::event::read().ok(),
            _ => None,
        }
    }
}

/// The input thread's name.
pub const THREAD: &str = "ks-tui-input";

/// Start the input thread: events from `src`, the stop on `line`, the
/// rest to `tx`. It ends when the main thread's receiver is gone. Should
/// it panic, its last message is [`ToMain::Ended`] with the panic's text
/// (and the channel closes, which the main thread takes the same way).
pub fn spawn(
    clock: &Clock,
    mut src: Box<dyn EventSource>,
    line: StopLine,
    tx: Sender<ToMain>,
) -> std::io::Result<()> {
    let c = clock.clone();
    clock.spawn_daemon(THREAD, move || {
        let tx2 = tx.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut core = InputCore::new(line);
            loop {
                let ev = src.next(POLL).as_ref().and_then(classify);
                for m in core.step(ev, c.now()) {
                    if tx2.send(m).is_err() {
                        return;
                    }
                }
            }
        }));
        if let Err(p) = r {
            let why = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic".into());
            let _ = tx.send(ToMain::Ended(why));
        }
    })?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::stop::{Connector, NO_LINK};
    use kiseki_cli::client::Fail;
    use ratatui::crossterm::event::{
        KeyCode, KeyEvent, KeyEventState, KeyModifiers, MouseButton, MouseEvent,
    };

    fn key(c: KeyCode, m: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(c, m))
    }

    fn ctrl_backslash() -> Event {
        key(KeyCode::Char('4'), KeyModifiers::CONTROL)
    }

    fn mouse(kind: MouseEventKind) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column: 1,
            row: 1,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn the_stop_key_and_what_disarms() {
        assert_eq!(classify(&ctrl_backslash()), Some(InEvent::StopKey));
        assert_eq!(
            classify(&key(KeyCode::Char('\\'), KeyModifiers::CONTROL)),
            Some(InEvent::StopKey)
        );
        // A repeat is a press.
        let mut rep = KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL);
        rep.kind = KeyEventKind::Repeat;
        assert_eq!(classify(&Event::Key(rep)), Some(InEvent::StopKey));
        // A release is nothing (it must not disarm its own press).
        let mut rel = KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL);
        rel.kind = KeyEventKind::Release;
        rel.state = KeyEventState::NONE;
        assert_eq!(classify(&Event::Key(rel)), None);
        assert_eq!(
            classify(&key(KeyCode::Char('a'), KeyModifiers::NONE)),
            Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('a')))))
        );
        assert_eq!(
            classify(&key(KeyCode::F(1), KeyModifiers::NONE)),
            Some(InEvent::Disarm(None))
        );
        assert_eq!(
            classify(&Event::Paste("x".into())),
            Some(InEvent::Paste("x".into()))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::Down(MouseButton::Left))),
            Some(InEvent::Disarm(None))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::Moved)),
            Some(InEvent::Pass(None))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::ScrollUp)),
            Some(InEvent::Pass(None))
        );
        assert_eq!(
            classify(&Event::Resize(80, 24)),
            Some(InEvent::Pass(Some(TermEvent::Resize)))
        );
    }

    fn down_line(now: Instant) -> StopLine {
        let c: Connector = Box::new(|| Err(Fail::no_daemon("refused")));
        StopLine::new(c, now)
    }

    fn stops(v: &[ToMain]) -> Vec<StopNote> {
        v.iter()
            .filter_map(|m| match m {
                ToMain::Stop(n) => Some(n.clone()),
                _ => None,
            })
            .collect()
    }

    /// The stop key never reaches the main thread; another key does, and
    /// disarms first.
    #[test]
    fn the_stop_key_is_never_forwarded() {
        let t = kiseki_time::World::new(1).now();
        let mut c = InputCore::new(down_line(t));
        let a = c.step(classify(&ctrl_backslash()), t);
        assert!(a.iter().all(|m| !matches!(m, ToMain::Term(..))), "{a:?}");
        assert_eq!(
            stops(&a),
            vec![StopNote::Armed {
                until: t + StopKeys::WINDOW
            }]
        );
        let b = c.step(
            classify(&key(KeyCode::Char('x'), KeyModifiers::NONE)),
            t + Duration::from_millis(100),
        );
        assert_eq!(
            b,
            vec![
                ToMain::Stop(StopNote::Disarmed),
                ToMain::Term(
                    TermEvent::Key(Key::Char('x')),
                    t + Duration::from_millis(100)
                )
            ]
        );
        // Press, other key, press: armed again, nothing sent.
        let d = c.step(Some(InEvent::StopKey), t + Duration::from_millis(200));
        assert!(matches!(stops(&d)[..], [StopNote::Armed { .. }]), "{d:?}");
    }

    /// Press, motion, press fires (here: NOT sent, the line is down);
    /// press, click, press arms.
    #[test]
    fn motion_keeps_the_chain_and_a_click_ends_it() {
        let t = kiseki_time::World::new(1).now();
        let ms = |n| t + Duration::from_millis(n);
        let mut c = InputCore::new(down_line(t));
        c.step(Some(InEvent::StopKey), ms(0));
        c.step(classify(&mouse(MouseEventKind::Moved)), ms(100));
        c.step(classify(&Event::Resize(100, 30)), ms(150));
        let f = c.step(Some(InEvent::StopKey), ms(200));
        assert_eq!(
            stops(&f),
            vec![StopNote::NotSent {
                why: NO_LINK.into()
            }]
        );
        let mut c = InputCore::new(down_line(t));
        c.step(Some(InEvent::StopKey), ms(0));
        c.step(
            classify(&mouse(MouseEventKind::Down(MouseButton::Left))),
            ms(100),
        );
        let f = c.step(Some(InEvent::StopKey), ms(200));
        assert!(matches!(stops(&f)[..], [StopNote::Armed { .. }]), "{f:?}");
    }

    #[test]
    fn the_window_passing_disarms_once() {
        let t = kiseki_time::World::new(1).now();
        let ms = |n| t + Duration::from_millis(n);
        let mut c = InputCore::new(down_line(t));
        c.step(Some(InEvent::StopKey), ms(0));
        assert_eq!(stops(&c.step(None, ms(1500))), vec![]);
        assert_eq!(stops(&c.step(None, ms(1501))), vec![StopNote::Disarmed]);
        assert_eq!(stops(&c.step(None, ms(1600))), vec![]);
        // A press after the window arms, it does not fire.
        let a = c.step(Some(InEvent::StopKey), ms(1700));
        assert!(matches!(stops(&a)[..], [StopNote::Armed { .. }]), "{a:?}");
    }
    /// Review finding 4: a paste never presses the stop key, whatever it
    /// holds; it disarms like a key, and its text goes to the main thread.
    #[test]
    fn a_paste_never_fires_and_disarms() {
        let t = kiseki_time::World::new(1).now();
        let ms = |n| t + Duration::from_millis(n);
        let mut c = InputCore::new(down_line(t));
        for (i, p) in ["\x1c\x1c", "\x1c", "ab\x1c\x1ccd", "\x1c\x1c\x1c\x1c"]
            .into_iter()
            .enumerate()
        {
            let out = c.step(classify(&Event::Paste(p.into())), ms(10 * i as u64));
            assert!(stops(&out).is_empty(), "{p:?}: {out:?}");
            assert_eq!(out, vec![ToMain::Paste(p.into(), ms(10 * i as u64))]);
        }
        // Press, paste, press: armed again, nothing sent.
        c.step(Some(InEvent::StopKey), ms(100));
        let p = c.step(classify(&Event::Paste("\x1c".into())), ms(200));
        assert_eq!(stops(&p), vec![StopNote::Disarmed]);
        let f = c.step(Some(InEvent::StopKey), ms(300));
        assert!(matches!(stops(&f)[..], [StopNote::Armed { .. }]), "{f:?}");
    }

    struct Panics;
    impl EventSource for Panics {
        fn next(&mut self, _wait: Duration) -> Option<Event> {
            panic!("the input thread panics (test)");
        }
    }

    /// Review finding 3 (rv-2): the input thread's panic reaches the
    /// main thread as its last message, with the panic's text.
    #[test]
    fn a_panic_of_the_input_thread_is_its_last_message() {
        let clock = Clock::real();
        let (tx, rx) = std::sync::mpsc::channel::<ToMain>();
        spawn(&clock, Box::new(Panics), down_line(clock.now()), tx).unwrap();
        let mut got = Vec::new();
        for _ in 0..400 {
            match rx.try_recv() {
                Ok(m) => got.push(m),
                Err(std::sync::mpsc::TryRecvError::Empty) => clock.sleep(Duration::from_millis(5)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            }
        }
        assert_eq!(
            got.last(),
            Some(&ToMain::Ended("the input thread panics (test)".into())),
            "{got:?}"
        );
    }
}
