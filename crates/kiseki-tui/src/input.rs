// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The input thread (docs/proposals/tui-proposal.md section 3.3 and
//! 4.3): it reads the terminal, recognises the stop key itself and sends
//! the stop on its own line ([`crate::stop`]); every other event goes to
//! the main thread over a channel, together with what the stop did. The
//! stop key never reaches the main thread, so no field, line or
//! question sees it, and nothing the main thread does can delay a stop.

use crate::mouse::{ChipSpot, Mouse, MouseKind, StopClick};
use crate::stop::{StopKeys, StopLine, StopNote, StopStep};
use kiseki_cli::editor::Key;
use kiseki_cli::term::{TermEvent, convert};
use kiseki_time::Clock;
use ratatui::crossterm::event::{Event, KeyEventKind, MouseButton, MouseEventKind};
use std::sync::Arc;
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
    /// The left button or the wheel: a press, release or drag disarms as
    /// a click; the STOP chip's click is decided here; the main thread
    /// gets it. Nothing at all while the mouse is off.
    Mouse(Mouse),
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
                // A key with modifiers the TUI has no binding for does
                // nothing: never the unmodified key's action (Ctrl-Up is
                // not Up, a jog).
                _ if !bound_mods(k) => InEvent::Disarm(None),
                other => InEvent::Disarm(other),
            }
        }
        Event::Paste(p) => InEvent::Paste(p.clone()),
        Event::Mouse(m) => {
            let at = |kind| {
                InEvent::Mouse(Mouse {
                    kind,
                    x: m.column,
                    y: m.row,
                })
            };
            match m.kind {
                MouseEventKind::Down(MouseButton::Left) => at(MouseKind::Down),
                MouseEventKind::Up(MouseButton::Left) => at(MouseKind::Up),
                MouseEventKind::Drag(MouseButton::Left) => at(MouseKind::Drag),
                MouseEventKind::ScrollUp => at(MouseKind::WheelUp),
                MouseEventKind::ScrollDown => at(MouseKind::WheelDown),
                MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => {
                    InEvent::Disarm(None)
                }
                _ => InEvent::Pass(None),
            }
        }
        Event::Resize(..) => InEvent::Pass(Some(TermEvent::Resize)),
        Event::FocusGained | Event::FocusLost => InEvent::Pass(None),
    })
}

/// The key's modifiers are ones the TUI reads with it: Shift, Ctrl or
/// Alt with a character, Shift with Up and Down (scroll), Ctrl or Alt
/// with Left and Right (a word), Shift with Back-Tab; any other key only
/// alone. Super, Hyper and Meta never.
fn bound_mods(k: &ratatui::crossterm::event::KeyEvent) -> bool {
    use ratatui::crossterm::event::{KeyCode, KeyModifiers as M};
    let m = k.modifiers;
    let allowed = match k.code {
        KeyCode::Char(_) => M::SHIFT | M::CONTROL | M::ALT,
        KeyCode::Up | KeyCode::Down => M::SHIFT,
        KeyCode::Left | KeyCode::Right => M::CONTROL | M::ALT,
        KeyCode::BackTab => M::SHIFT,
        _ => M::NONE,
    };
    allowed.contains(m)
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
    /// A mouse event (the mouse is on), with when it was read.
    Mouse(Mouse, Instant),
    /// What the terminal's decoder found beside the events (an ignored
    /// paste, answers to queries): never a key, never seen by the stop.
    Tty(crate::tty::Side),
    /// What the STOP chip's clicks did: armed by a first click, disarmed,
    /// or a stop sent (or NOT sent) by a second click within the window.
    /// The note carries its cause: a stop's answer comes as
    /// [`ToMain::Stop`] like the keys'.
    Chip(StopNote),
}

/// The input thread's logic, one step at a time (the thread's loop calls
/// [`InputCore::step`] with each event, or none, and the time).
pub struct InputCore {
    keys: StopKeys,
    line: StopLine,
    /// The mouse is on (`--no-mouse`: no mouse event does anything).
    mouse: bool,
    /// The STOP chip's cells in the last frame.
    spot: Arc<ChipSpot>,
    /// The chip's click under way.
    click: StopClick,
    /// The window shown as armed ends then.
    armed: Option<Instant>,
    /// The chip's two-click rule: the keys' rule over chip clicks (a
    /// chain of its own: a Ctrl-\ and a click never make a stop).
    chip: StopKeys,
    /// The chip's window shown as armed ends then.
    chip_armed: Option<Instant>,
    /// The chip's cells when its chain was armed ([`ChipSpot::raw`]): a
    /// chip that moved since (a resize) disarms it.
    chip_at: u64,
    /// The line's state as last reported.
    link_up: bool,
}

impl InputCore {
    /// Over a stop line, the mouse on, no chip drawn yet.
    pub fn new(line: StopLine) -> InputCore {
        InputCore::with_mouse(line, true, ChipSpot::new())
    }

    /// Over a stop line; the mouse on or off; the chip's cells as the
    /// main thread publishes them.
    pub fn with_mouse(line: StopLine, mouse: bool, spot: Arc<ChipSpot>) -> InputCore {
        InputCore {
            keys: StopKeys::new(),
            line,
            mouse,
            spot,
            click: StopClick::default(),
            armed: None,
            chip: StopKeys::new(),
            chip_armed: None,
            chip_at: 0,
            link_up: false,
        }
    }

    /// Anything but a stop-key press: the keys' chain ends.
    fn keys_other(&mut self, out: &mut Vec<ToMain>) {
        self.keys.other();
        if self.armed.take().is_some() {
            out.push(ToMain::Stop(StopNote::Disarmed));
        }
    }

    /// Anything but a click on the chip: the chip's chain ends.
    fn chip_other(&mut self, out: &mut Vec<ToMain>) {
        self.chip.other();
        if self.chip_armed.take().is_some() {
            out.push(ToMain::Chip(StopNote::Disarmed));
        }
    }

    /// A completed click on the chip: the first arms, a second within the
    /// window sends the stop at once on the keys' line (and every further
    /// one within the window of the one before sends again).
    fn chip_click(&mut self, now: Instant, out: &mut Vec<ToMain>) {
        self.chip_at = self.spot.raw();
        match self.chip.press(now) {
            StopStep::Armed => {
                let until = now + StopKeys::WINDOW;
                self.chip_armed = Some(until);
                out.push(ToMain::Chip(StopNote::Armed { until }));
            }
            StopStep::Fire => {
                let n = self.line.send(now);
                self.chip_armed = self.chip.armed_until(now);
                out.push(ToMain::Chip(n));
            }
        }
    }

    /// One event (or none) at `now`: what the main thread is to get.
    pub fn step(&mut self, ev: Option<InEvent>, now: Instant) -> Vec<ToMain> {
        let mut out = Vec::new();
        match ev {
            Some(InEvent::StopKey) => {
                // A key: the chip's chain ends (one Ctrl-\ and one click
                // never make a stop).
                self.chip_other(&mut out);
                match self.keys.press(now) {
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
                }
            }
            Some(InEvent::Disarm(e)) => {
                self.keys_other(&mut out);
                self.chip_other(&mut out);
                out.extend(e.map(|e| ToMain::Term(e, now)));
            }
            Some(InEvent::Paste(p)) => {
                self.keys_other(&mut out);
                self.chip_other(&mut out);
                out.push(ToMain::Paste(p, now));
            }
            Some(InEvent::Pass(e)) => out.extend(e.map(|e| ToMain::Term(e, now))),
            Some(InEvent::Mouse(m)) if self.mouse => {
                let wheel = matches!(m.kind, MouseKind::WheelUp | MouseKind::WheelDown);
                if !wheel {
                    // A click disarms the keys' chain (section 4.1), as
                    // before the mouse was on.
                    self.keys_other(&mut out);
                }
                // The chip: a press and release on it is a click on it
                // (decided against the last drawn frame); two within the
                // window stop. Any other press, drag or release ends its
                // chain; the wheel does not.
                let on = self.spot.contains(m.x, m.y);
                let clicked = self.click.step(m, &self.spot);
                match m.kind {
                    MouseKind::Up if clicked => self.chip_click(now, &mut out),
                    MouseKind::Up => self.chip_other(&mut out),
                    MouseKind::Down | MouseKind::Drag if !on => self.chip_other(&mut out),
                    _ => {}
                }
                out.push(ToMain::Mouse(m, now));
            }
            // The mouse is off: a mouse sequence (pasted, replayed) does
            // nothing at all.
            Some(InEvent::Mouse(_)) | None => {}
        }
        if self.armed.is_some() && !self.keys.armed(now) {
            self.armed = None;
            out.push(ToMain::Stop(StopNote::Disarmed));
        }
        // The chip's window passed, or the chip moved (a resize): the
        // second click would not be on the chip the first one was.
        if self.chip_armed.is_some() && (!self.chip.armed(now) || self.spot.raw() != self.chip_at) {
            self.chip.other();
            self.chip_armed = None;
            out.push(ToMain::Chip(StopNote::Disarmed));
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

/// The input thread's name.
pub const THREAD: &str = "ks-tui-input";

/// Start the input thread: events from `src`, the stop on `line`, the
/// rest to `tx`. It ends when the main thread's receiver is gone. Should
/// it panic, its last message is [`ToMain::Ended`] with the panic's text
/// (and the channel closes, which the main thread takes the same way).
pub fn spawn(
    clock: &Clock,
    src: Box<dyn EventSource>,
    line: StopLine,
    tx: Sender<ToMain>,
) -> std::io::Result<()> {
    spawn_with(clock, src, InputCore::new(line), tx)
}

/// [`spawn`] over a core made by the caller (the mouse and the chip's
/// cells).
pub fn spawn_with(
    clock: &Clock,
    mut src: Box<dyn EventSource>,
    core: InputCore,
    tx: Sender<ToMain>,
) -> std::io::Result<()> {
    let c = clock.clone();
    clock.spawn_daemon(THREAD, move || {
        let tx2 = tx.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut core = core;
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
            Some(InEvent::Mouse(Mouse {
                kind: MouseKind::Down,
                x: 1,
                y: 1
            }))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::Down(MouseButton::Right))),
            Some(InEvent::Disarm(None))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::Moved)),
            Some(InEvent::Pass(None))
        );
        assert_eq!(
            classify(&mouse(MouseEventKind::ScrollUp)),
            Some(InEvent::Mouse(Mouse {
                kind: MouseKind::WheelUp,
                x: 1,
                y: 1
            }))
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

    fn chips(v: &[ToMain]) -> Vec<StopNote> {
        v.iter()
            .filter_map(|m| match m {
                ToMain::Chip(n) => Some(n.clone()),
                _ => None,
            })
            .collect()
    }

    fn at(kind: MouseKind, x: u16, y: u16) -> Option<InEvent> {
        Some(InEvent::Mouse(Mouse { kind, x, y }))
    }

    /// A core with the chip drawn over columns 60 to 70 of row 0.
    fn chip_core(t: Instant) -> (InputCore, Arc<ChipSpot>) {
        let spot = ChipSpot::new();
        spot.set(Some(ratatui::layout::Rect::new(60, 0, 11, 1)));
        (
            InputCore::with_mouse(down_line(t), true, spot.clone()),
            spot,
        )
    }

    /// One press and release on the chip, `ms` from the start.
    fn click(c: &mut InputCore, t: Instant, ms: u64, x: u16, y: u16) -> Vec<ToMain> {
        let mut out = c.step(at(MouseKind::Down, x, y), t + Duration::from_millis(ms));
        out.extend(c.step(at(MouseKind::Up, x, y), t + Duration::from_millis(ms + 50)));
        out
    }

    /// The STOP chip takes two clicks: the first arms (nothing sent), a
    /// second within the window sends at once (here NOT sent: the line is
    /// down), each further click in the window sends again, and the window
    /// passing disarms.
    #[test]
    fn the_chip_arms_on_one_click_and_stops_on_the_second() {
        let t = kiseki_time::World::new(1).now();
        let ms = |n| t + Duration::from_millis(n);
        let (mut c, _spot) = chip_core(t);
        let a = click(&mut c, t, 0, 62, 0);
        assert_eq!(chips(&a), vec![StopNote::Armed { until: ms(1550) }]);
        assert!(stops(&a).is_empty(), "{a:?}");
        let f = click(&mut c, t, 1000, 70, 0);
        assert_eq!(
            chips(&f),
            vec![StopNote::NotSent {
                why: NO_LINK.into()
            }]
        );
        // A further click within the window of the one before stops again.
        let g = click(&mut c, t, 2400, 60, 0);
        assert!(matches!(chips(&g)[..], [StopNote::NotSent { .. }]), "{g:?}");
        // The window passes: disarmed once; the next click only arms.
        assert_eq!(chips(&c.step(None, ms(2450 + 1500))), vec![]);
        assert_eq!(
            chips(&c.step(None, ms(2450 + 1501))),
            vec![StopNote::Disarmed]
        );
        let h = click(&mut c, t, 5000, 65, 0);
        assert!(matches!(chips(&h)[..], [StopNote::Armed { .. }]), "{h:?}");
        // One click, nothing after: disarmed after 1.5 s, nothing sent.
        let (mut c, _spot) = chip_core(t);
        click(&mut c, t, 0, 62, 0);
        let mut notes = Vec::new();
        for i in 1..=80 {
            notes.extend(chips(&c.step(None, ms(25 * i))));
        }
        assert_eq!(notes, vec![StopNote::Disarmed]);
    }

    /// Between the two clicks a key, a paste, a click elsewhere, another
    /// button, a press taken off the chip and a resize that moves the chip
    /// each disarm the chip; the wheel, motion and a resize that leaves the
    /// chip where it was do not. One Ctrl-\ and one click never stop, in
    /// either order.
    #[test]
    fn what_disarms_the_chip() {
        let t = kiseki_time::World::new(1).now();
        let key = Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('a')))));
        let between: Vec<(&str, Vec<Option<InEvent>>, bool)> = vec![
            ("a key", vec![key.clone()], true),
            ("a paste", vec![Some(InEvent::Paste("x".into()))], true),
            (
                "a click elsewhere",
                vec![at(MouseKind::Down, 5, 5), at(MouseKind::Up, 5, 5)],
                true,
            ),
            ("another button", vec![Some(InEvent::Disarm(None))], true),
            (
                "a press dragged off the chip",
                vec![
                    at(MouseKind::Down, 62, 0),
                    at(MouseKind::Drag, 40, 3),
                    at(MouseKind::Up, 40, 3),
                ],
                true,
            ),
            ("the stop key", vec![Some(InEvent::StopKey)], true),
            (
                "the wheel",
                vec![
                    at(MouseKind::WheelUp, 62, 0),
                    at(MouseKind::WheelDown, 3, 3),
                ],
                false,
            ),
            ("motion", vec![Some(InEvent::Pass(None))], false),
            (
                "a resize, chip unmoved",
                vec![Some(InEvent::Pass(Some(TermEvent::Resize)))],
                false,
            ),
        ];
        for (what, evs, disarms) in between {
            let (mut c, _spot) = chip_core(t);
            click(&mut c, t, 0, 62, 0);
            let mut notes = Vec::new();
            for (i, e) in evs.into_iter().enumerate() {
                notes.extend(chips(&c.step(e, t + Duration::from_millis(200 + i as u64))));
            }
            let f = click(&mut c, t, 400, 62, 0);
            if disarms {
                assert_eq!(notes, vec![StopNote::Disarmed], "{what}");
                assert!(
                    matches!(chips(&f)[..], [StopNote::Armed { .. }]),
                    "{what}: {f:?}"
                );
            } else {
                assert_eq!(notes, vec![], "{what}");
                assert!(
                    matches!(chips(&f)[..], [StopNote::NotSent { .. }]),
                    "{what}: {f:?}"
                );
            }
        }
        // A resize that moves the chip (the main thread draws it elsewhere).
        let (mut c, spot) = chip_core(t);
        click(&mut c, t, 0, 62, 0);
        c.step(
            Some(InEvent::Pass(Some(TermEvent::Resize))),
            t + Duration::from_millis(100),
        );
        spot.set(Some(ratatui::layout::Rect::new(40, 0, 11, 1)));
        assert_eq!(
            chips(&c.step(None, t + Duration::from_millis(125))),
            vec![StopNote::Disarmed]
        );
        let f = click(&mut c, t, 300, 42, 0);
        assert!(matches!(chips(&f)[..], [StopNote::Armed { .. }]), "{f:?}");
        // One Ctrl-\ then one click: the click disarms the keys and arms
        // the chip; one click then one Ctrl-\: the key disarms the chip
        // and arms the keys. Nothing is sent either way.
        let (mut c, _spot) = chip_core(t);
        let mut all = c.step(Some(InEvent::StopKey), t);
        all.extend(click(&mut c, t, 100, 62, 0));
        all.extend(c.step(Some(InEvent::StopKey), t + Duration::from_millis(300)));
        all.extend(click(&mut c, t, 400, 62, 0));
        let sent = all
            .iter()
            .filter(|m| {
                matches!(
                    m,
                    ToMain::Stop(StopNote::NotSent { .. } | StopNote::Sent { .. })
                        | ToMain::Chip(StopNote::NotSent { .. } | StopNote::Sent { .. })
                )
            })
            .count();
        assert_eq!(sent, 0, "{all:?}");
    }

    /// The mouse off: two clicks on the chip do nothing, not even arm.
    #[test]
    fn with_the_mouse_off_the_chip_never_arms() {
        let t = kiseki_time::World::new(1).now();
        let spot = ChipSpot::new();
        spot.set(Some(ratatui::layout::Rect::new(60, 0, 11, 1)));
        let mut c = InputCore::with_mouse(down_line(t), false, spot);
        let mut out = click(&mut c, t, 0, 62, 0);
        out.extend(click(&mut c, t, 300, 62, 0));
        assert!(chips(&out).is_empty() && stops(&out).is_empty(), "{out:?}");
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

    /// A key with modifiers the TUI has no binding for does nothing (it
    /// disarms as any key): never the unmodified key's action. Shift-Up
    /// scrolls, Ctrl-Up is not Up (a jog on the Toolhead panel). The
    /// bytes terminals send for them decode so (delta review item 5).
    #[test]
    fn a_modified_key_never_falls_back_to_the_bare_key() {
        use crate::tty::Decoder;
        let s = KeyModifiers::SHIFT;
        let c = KeyModifiers::CONTROL;
        let a = KeyModifiers::ALT;
        for (code, m) in [
            (KeyCode::Up, c),
            (KeyCode::Up, a),
            (KeyCode::Down, c | s),
            (KeyCode::Left, s),
            (KeyCode::Home, s),
            (KeyCode::End, c),
            (KeyCode::Enter, s),
            (KeyCode::Enter, a),
            (KeyCode::Backspace, a),
            (KeyCode::Delete, c),
            (KeyCode::PageUp, s),
            (KeyCode::Tab, c),
            (KeyCode::Esc, a),
            (KeyCode::F(1), s),
            (KeyCode::Char('h'), KeyModifiers::SUPER),
            (KeyCode::Char('h'), KeyModifiers::HYPER),
            (KeyCode::Char('p'), KeyModifiers::META),
        ] {
            assert_eq!(
                classify(&key(code, m)),
                Some(InEvent::Disarm(None)),
                "{code:?} {m:?}"
            );
        }
        assert_eq!(
            classify(&key(KeyCode::Up, s)),
            Some(InEvent::Disarm(Some(TermEvent::ShiftUp)))
        );
        assert_eq!(
            classify(&key(KeyCode::Left, c)),
            Some(InEvent::Disarm(Some(TermEvent::Key(Key::CtrlLeft))))
        );
        assert_eq!(
            classify(&key(KeyCode::Char('H'), s)),
            Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('H')))))
        );
        assert_eq!(
            classify(&key(KeyCode::Char('x'), a)),
            Some(InEvent::Disarm(Some(TermEvent::Key(Key::Alt('x')))))
        );
        // Through the decoder: the bytes of modified arrows and keys.
        let t = kiseki_time::World::new(1).now();
        let dec = |b: &[u8]| {
            let e = Decoder::new().feed(b, false, t);
            assert_eq!(e.len(), 1, "{b:?}: {e:?}");
            classify(&e[0])
        };
        for b in [
            &b"\x1b[5A"[..],
            b"\x1b[1;5A",
            b"\x1b[3A",
            b"\x1bO5A",
            b"\x1bO5B",
            b"\x1b[1;2H",
            b"\x1b[3;5~",
            b"\x1b[13;2u",
            b"\x1b\r",
        ] {
            assert_eq!(dec(b), Some(InEvent::Disarm(None)), "{b:?}");
        }
        for b in [&b"\x1b[2A"[..], b"\x1b[1;2A", b"\x1bO2A"] {
            assert_eq!(
                dec(b),
                Some(InEvent::Disarm(Some(TermEvent::ShiftUp))),
                "{b:?}"
            );
        }
        assert_eq!(
            dec(b"\x1b[A"),
            Some(InEvent::Disarm(Some(TermEvent::Key(Key::Up))))
        );
        assert_eq!(dec(b"\x1b[27;5;92~"), Some(InEvent::StopKey));
        assert_eq!(dec(b"\x1b[27;7;52~"), Some(InEvent::StopKey));
    }

    /// A press on the chip, a press elsewhere, a release on the chip: no
    /// click on the chip, so nothing armed (the second press began a new
    /// click).
    #[test]
    fn a_second_press_elsewhere_is_no_chip_click() {
        use crate::stop::StopLine;
        let spot = ChipSpot::new();
        spot.set(Some(ratatui::layout::Rect::new(10, 0, 5, 1)));
        let t = kiseki_time::World::new(1).now();
        let line = StopLine::new(Box::new(|| Err(Fail::no_daemon("refused (test)"))), t);
        let mut c = InputCore::with_mouse(line, true, spot);
        let at = |kind, x| Some(InEvent::Mouse(Mouse { kind, x, y: 0 }));
        let mut out = c.step(at(MouseKind::Down, 11), t);
        out.extend(c.step(at(MouseKind::Down, 2), t));
        out.extend(c.step(at(MouseKind::Up, 11), t));
        assert!(
            !out.iter()
                .any(|m| matches!(m, ToMain::Chip(StopNote::Armed { .. }))),
            "{out:?}"
        );
    }
}
