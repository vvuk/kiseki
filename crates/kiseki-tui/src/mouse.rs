// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The mouse (docs/proposals/tui-proposal.md sections 4.3, 5 and 6.2):
//! a click on a tab shows it, on a panel or its name in the strip
//! focuses it (twice zooms it), on a footer key that changes only the
//! view (Tab, `z`, Esc, `/`, `?`, ...) presses that key; the wheel
//! scrolls the Console's log; two clicks on the STOP chip (each a press
//! and release on it) within the stop's window send the stop, decided on
//! the input thread ([`StopClick`], [`crate::input::InputCore`]): the
//! first only arms, so a click that only brings the window to the front
//! never stops the machine.
//!
//! A click never presses a panel's machine key and never answers a
//! question (section 6.2): a click anywhere withdraws an open question.
//! Every click is resolved against the frame the user saw (the [`Hits`]
//! of the last drawn frame) and is dropped when the target at that cell
//! is no longer the same.

use crate::panel::PanelId;
use crate::shell::Tab;
use kiseki_cli::term::TermEvent;
use ratatui::layout::{Position, Rect};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What a cell of the last frame was.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    /// The STOP chip (the input thread acts on it).
    Stop,
    /// A tab's name in the tab strip.
    Tab(Tab),
    /// A panel (frame and inside) on a tab.
    Panel(Tab, PanelId),
    /// A panel's name in the strip of the one-panel layout.
    Strip(Tab, PanelId),
    /// A footer key that a click presses: the key's event (only keys
    /// that change the view, never a machine key or an answer).
    Key(String, TermEvent),
    /// A control drawn disabled: a click on it does nothing.
    Off(String),
    /// The Console's log (the wheel scrolls it).
    Log,
    /// An overlay (the key reference, the completion popup): a click
    /// closes it, as a key does.
    Overlay,
}

/// The targets of one frame, in drawing order (a later one is on top).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hits(pub Vec<(Rect, Hit)>);

impl Hits {
    /// Note `h` over `r` (nothing for an empty rectangle).
    pub fn add(&mut self, r: Rect, h: Hit) {
        if r.width > 0 && r.height > 0 {
            self.0.push((r, h));
        }
    }

    /// The target at a cell (the one drawn last there).
    pub fn at(&self, x: u16, y: u16) -> Option<&Hit> {
        self.0
            .iter()
            .rev()
            .find(|(r, _)| r.contains(Position::new(x, y)))
            .map(|(_, h)| h)
    }

    /// The STOP chip's cells.
    pub fn stop(&self) -> Option<Rect> {
        self.0
            .iter()
            .rev()
            .find(|(_, h)| *h == Hit::Stop)
            .map(|(r, _)| *r)
    }
}

/// A mouse event as the TUI uses it (the left button and the wheel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    /// What happened.
    pub kind: MouseKind,
    /// The cell's column.
    pub x: u16,
    /// The cell's row.
    pub y: u16,
}

/// The mouse events the TUI uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    /// The left button went down.
    Down,
    /// The left button came up.
    Up,
    /// Moved with the left button down.
    Drag,
    /// The wheel, away from the user.
    WheelUp,
    /// The wheel, towards the user.
    WheelDown,
}

/// Two clicks on the same panel within this make a double click (zoom).
pub const DOUBLE: Duration = Duration::from_millis(400);

/// Lines the wheel scrolls the log per notch.
pub const WHEEL_LINES: usize = 3;

/// The STOP chip's cells in the last drawn frame, shared by the main
/// thread (which draws) and the input thread (which decides a click on
/// it): one atomic word, so neither waits for the other.
#[derive(Debug, Default)]
pub struct ChipSpot(AtomicU64);

impl ChipSpot {
    /// A new, empty spot (no chip drawn).
    pub fn new() -> Arc<ChipSpot> {
        Arc::new(ChipSpot::default())
    }

    /// The chip was drawn over `r` (`None`: not drawn).
    pub fn set(&self, r: Option<Rect>) {
        let v = r.filter(|r| r.width > 0 && r.height > 0).map_or(0, |r| {
            1 << 63 | u64::from(r.x) | u64::from(r.y) << 16 | u64::from(r.width) << 32
        });
        self.0.store(v, Ordering::Release);
    }

    /// The chip's cells as one word (0: not drawn); two words are equal
    /// iff the chip is on the same cells.
    pub fn raw(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    /// Whether the cell is on the chip.
    pub fn contains(&self, x: u16, y: u16) -> bool {
        let v = self.0.load(Ordering::Acquire);
        if v >> 63 == 0 {
            return false;
        }
        let cx = (v & 0xffff) as u16;
        let cy = ((v >> 16) & 0xffff) as u16;
        let w = ((v >> 32) & 0xffff) as u16;
        y == cy && x >= cx && x - cx < w
    }
}

/// The STOP chip's click, on the input thread: the left button pressed on
/// the chip and released on it is one click on it (the first of two arms,
/// the second sends the stop); moved or released off it, no click.
#[derive(Debug, Default)]
pub struct StopClick {
    /// Pressed on the chip, not yet released.
    down: bool,
}

impl StopClick {
    /// One mouse event against the chip's cells: `true` when it completes
    /// a click on the chip.
    pub fn step(&mut self, m: Mouse, spot: &ChipSpot) -> bool {
        let on = spot.contains(m.x, m.y);
        match m.kind {
            MouseKind::Down => {
                self.down = on;
                false
            }
            MouseKind::Drag => {
                self.down &= on;
                false
            }
            MouseKind::Up => {
                let fire = self.down && on;
                self.down = false;
                fire
            }
            MouseKind::WheelUp | MouseKind::WheelDown => false,
        }
    }
}

/// The main thread's memory of the last click (double click).
#[derive(Debug, Clone, Default)]
pub struct LastClick {
    /// What and when.
    pub at: Option<(Hit, Instant)>,
}

impl LastClick {
    /// A click on `h` at `t`: whether it is the second of a double click
    /// on the same panel.
    pub fn double(&mut self, h: &Hit, t: Instant) -> bool {
        let d = matches!(h, Hit::Panel(..))
            && self
                .at
                .as_ref()
                .is_some_and(|(p, at)| p == h && t.saturating_duration_since(*at) <= DOUBLE);
        self.at = if d { None } else { Some((h.clone(), t)) };
        d
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn m(kind: MouseKind, x: u16, y: u16) -> Mouse {
        Mouse { kind, x, y }
    }

    #[test]
    fn the_chip_spot_holds_one_row() {
        let s = ChipSpot::default();
        assert!(!s.contains(0, 0));
        s.set(Some(Rect::new(69, 0, 11, 1)));
        assert!(s.contains(69, 0));
        assert!(s.contains(79, 0));
        assert!(!s.contains(80, 0));
        assert!(!s.contains(68, 0));
        assert!(!s.contains(70, 1));
        s.set(None);
        assert!(!s.contains(70, 0));
        s.set(Some(Rect::new(3, 0, 0, 1)));
        assert!(!s.contains(3, 0));
    }

    #[test]
    fn a_stop_click_is_press_and_release_on_the_chip() {
        let s = ChipSpot::default();
        s.set(Some(Rect::new(10, 0, 5, 1)));
        let mut c = StopClick::default();
        assert!(!c.step(m(MouseKind::Down, 11, 0), &s));
        assert!(c.step(m(MouseKind::Up, 12, 0), &s));
        // Once per click.
        assert!(!c.step(m(MouseKind::Up, 12, 0), &s));
        // Dragged off before the release: taken back.
        c.step(m(MouseKind::Down, 11, 0), &s);
        c.step(m(MouseKind::Drag, 30, 4), &s);
        assert!(!c.step(m(MouseKind::Up, 11, 0), &s));
        // Pressed elsewhere, released on the chip: nothing.
        c.step(m(MouseKind::Down, 2, 0), &s);
        assert!(!c.step(m(MouseKind::Up, 11, 0), &s));
        // Released off the chip: nothing.
        c.step(m(MouseKind::Down, 11, 0), &s);
        assert!(!c.step(m(MouseKind::Up, 9, 0), &s));
        // Pressed on the chip, then pressed again elsewhere (another
        // press is a new click), released on the chip: nothing.
        c.step(m(MouseKind::Down, 11, 0), &s);
        c.step(m(MouseKind::Down, 2, 0), &s);
        assert!(!c.step(m(MouseKind::Up, 11, 0), &s));
        // No chip drawn: nothing.
        s.set(None);
        c.step(m(MouseKind::Down, 11, 0), &s);
        assert!(!c.step(m(MouseKind::Up, 11, 0), &s));
    }

    #[test]
    fn hits_take_the_one_on_top() {
        let mut h = Hits::default();
        h.add(Rect::new(0, 0, 10, 10), Hit::Log);
        h.add(Rect::new(2, 2, 2, 2), Hit::Overlay);
        h.add(Rect::new(5, 5, 0, 3), Hit::Stop);
        assert_eq!(h.at(2, 2), Some(&Hit::Overlay));
        assert_eq!(h.at(1, 1), Some(&Hit::Log));
        assert_eq!(h.at(10, 1), None);
        assert_eq!(h.stop(), None);
    }
}
