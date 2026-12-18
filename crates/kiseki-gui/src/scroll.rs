// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A list scrolled by touch, pure over the positions and instants given:
//! a finger that moves more than the slop ([`SLOP`] unless the settings
//! say otherwise) from where it went down, in any direction, drags the
//! list and taps nothing; one that stays within it taps the row it went
//! down on, at its lift, and only if it lifts on that same row, within
//! the slop, the list has not changed meanwhile, and nothing ended the
//! gesture (a cancel, the page changing). The lift itself never scrolls:
//! the list stays where the last move left it, so a lift reported
//! outside the screen (a second finger, the device lost) neither taps
//! nor makes the list jump. The screens hold only the rows in view
//! ([`Scroll::window`]), so a long list costs no more to draw or scroll
//! than a short one.
#![forbid(unsafe_code)]

use std::time::Instant;

/// How far a finger may move from where it went down and still tap, in
/// pixels (units), by default. Past it the gesture is a drag for good,
/// even if the finger comes back.
pub const SLOP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Press {
    /// Where it went down, in the list's coordinates.
    x0: f32,
    y0: f32,
    /// The scroll offset then.
    offset0: f32,
    /// The row it went down on.
    row: Option<usize>,
    /// The list's generation then.
    era: u64,
    /// When.
    at: Instant,
    /// It moved past the slop.
    dragging: bool,
}

/// One scrolled list.
#[derive(Debug, Clone, PartialEq)]
pub struct Scroll {
    /// How far the list is scrolled, pixels (0: the first row at the top).
    offset: f32,
    /// The rows.
    rows: usize,
    /// One row's height.
    row_h: f32,
    /// The view's height.
    view_h: f32,
    /// Counts the changes of the list's content.
    era: u64,
    /// How far a finger may move and still tap.
    slop: f32,
    press: Option<Press>,
}

impl Default for Scroll {
    fn default() -> Scroll {
        Scroll {
            offset: 0.0,
            rows: 0,
            row_h: 0.0,
            view_h: 0.0,
            era: 0,
            slop: SLOP,
            press: None,
        }
    }
}

/// A tap on a row: its index and when its finger went down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tap {
    /// The row.
    pub row: usize,
    /// When the finger went down.
    pub down: Instant,
}

impl Scroll {
    /// An empty list.
    pub fn new() -> Scroll {
        Scroll::default()
    }

    /// How far a finger may move and still tap (a finite distance above
    /// 0; anything else keeps the slop).
    pub fn set_slop(&mut self, slop: f32) {
        if slop.is_finite() && slop > 0.0 {
            self.slop = slop;
        }
    }

    /// The list now has `rows` rows; `changed`: their content changed
    /// (a finger down now taps nothing at its lift).
    pub fn set_rows(&mut self, rows: usize, changed: bool) {
        if changed || rows != self.rows {
            self.era += 1;
        }
        self.rows = rows;
        self.clamp();
    }

    /// The view's geometry, as the screens lay it out.
    pub fn set_view(&mut self, view_h: f32, row_h: f32) {
        if view_h.is_finite() && row_h.is_finite() && row_h > 0.0 && view_h >= 0.0 {
            self.view_h = view_h;
            self.row_h = row_h;
            self.clamp();
        }
    }

    /// One row's height as last laid out (0: not known yet).
    pub fn row_h(&self) -> f32 {
        self.row_h
    }

    /// Back to the top, any gesture ended (the page was left).
    pub fn reset(&mut self) {
        self.offset = 0.0;
        self.press = None;
    }

    /// The scroll offset.
    pub fn offset(&self) -> f32 {
        self.offset
    }

    fn max_offset(&self) -> f32 {
        (self.rows as f32 * self.row_h - self.view_h).max(0.0)
    }

    fn clamp(&mut self) {
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    /// The row under `y` (view coordinates), if any.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        if self.row_h <= 0.0 || !y.is_finite() || y < 0.0 || y >= self.view_h {
            return None;
        }
        let i = ((y + self.offset) / self.row_h).floor();
        (i >= 0.0 && (i as usize) < self.rows).then_some(i as usize)
    }

    /// The rows in view: the first one's index, how many, and where the
    /// first one's top is (0 or above the view's top).
    pub fn window(&self) -> (usize, usize, f32) {
        self.window_for(self.view_h, self.row_h)
    }

    /// The rows a view `view_h` high with rows `row_h` high shows at
    /// this offset (as [`Scroll::window`]; for drawing before the view's
    /// own geometry is known).
    pub fn window_for(&self, view_h: f32, row_h: f32) -> (usize, usize, f32) {
        if row_h.is_nan() || row_h <= 0.0 || !view_h.is_finite() || self.rows == 0 {
            return (0, 0, 0.0);
        }
        let first = ((self.offset / row_h).floor() as usize).min(self.rows - 1);
        let top = first as f32 * row_h - self.offset;
        let n = (((view_h - top) / row_h).ceil().max(0.0) as usize).min(self.rows - first);
        (first, n, top)
    }

    /// A finger went down at (`x`, `y`).
    pub fn down(&mut self, x: f32, y: f32, at: Instant) {
        self.press = Some(Press {
            x0: x,
            y0: y,
            offset0: self.offset,
            row: self.row_at(y),
            era: self.era,
            at,
            dragging: false,
        });
    }

    /// How far (`x`, `y`) is from where the finger went down (infinite
    /// for a position that is not a number).
    fn travel(p: &Press, x: f32, y: f32) -> f32 {
        let d = (x - p.x0).hypot(y - p.y0);
        if d.is_nan() { f32::INFINITY } else { d }
    }

    /// The finger moved to (`x`, `y`): `true` when the list scrolled.
    pub fn moved(&mut self, x: f32, y: f32) -> bool {
        let slop = self.slop;
        let Some(p) = &mut self.press else {
            return false;
        };
        if !p.dragging && Self::travel(p, x, y) > slop {
            p.dragging = true;
        }
        if !p.dragging || !y.is_finite() {
            return false;
        }
        let want = p.offset0 - (y - p.y0);
        let before = self.offset;
        self.offset = want;
        self.clamp();
        self.offset != before
    }

    /// The finger lifted at (`x`, `y`): the row tapped, if this was a
    /// tap. The lift does not scroll the list.
    pub fn up(&mut self, x: f32, y: f32) -> Option<Tap> {
        let p = self.press.take()?;
        if p.dragging || p.era != self.era || Self::travel(&p, x, y) > self.slop {
            return None;
        }
        let row = p.row?;
        (self.row_at(y) == Some(row)).then_some(Tap { row, down: p.at })
    }

    /// The gesture ended without a lift (the screens cancelled it).
    pub fn cancel(&mut self) {
        self.press = None;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn list(rows: usize) -> (Scroll, Instant) {
        let mut s = Scroll::new();
        s.set_view(200.0, 50.0);
        s.set_rows(rows, true);
        (s, kiseki_time::World::new(1).now())
    }

    const X: f32 = 100.0;

    #[test]
    fn a_tap_within_the_slop_taps_its_row() {
        let (mut s, t) = list(10);
        s.down(X, 75.0, t);
        assert!(!s.moved(X, 75.0 + SLOP));
        assert_eq!(s.up(X, 70.0), Some(Tap { row: 1, down: t }));
        // Lifted on another row (within the slop, across a border): no tap.
        s.down(X, 98.0, t);
        assert_eq!(s.up(X, 102.0), None);
        // A little sideways and down, within the slop together: a tap.
        s.down(X, 75.0, t);
        s.moved(X + 6.0, 75.0 + 6.0);
        assert_eq!(s.up(X + 6.0, 81.0).map(|t| t.row), Some(1));
    }

    /// A finger that slides along a row (sideways, or diagonally with
    /// less than the slop up or down) drags: it never taps, wherever it
    /// lifts, even back where it went down.
    #[test]
    fn a_sideways_or_diagonal_swipe_never_taps() {
        for (dx, dy) in [
            (SLOP + 0.5, 0.0),
            (-40.0, 0.0),
            (400.0, 3.0),
            (8.0, 8.0),
            (-9.0, -5.0),
        ] {
            let (mut s, t) = list(10);
            s.down(X, 75.0, t);
            s.moved(X + dx, 75.0 + dy);
            assert_eq!(s.up(X + dx, 75.0 + dy), None, "moved {dx},{dy}");
            s.down(X, 75.0, t);
            s.moved(X + dx, 75.0 + dy);
            s.moved(X, 75.0);
            assert_eq!(s.up(X, 75.0), None, "back from {dx},{dy}");
            // Lifted there without a move reported: no tap either.
            s.down(X, 75.0, t);
            assert_eq!(s.up(X + dx, 75.0 + dy), None, "lifted {dx},{dy} away");
            // Sideways only: the list did not scroll.
            if dy == 0.0 {
                assert_eq!(s.offset(), 0.0);
            }
        }
    }

    #[test]
    fn the_slop_is_a_setting() {
        let (mut s, t) = list(10);
        s.set_slop(15.0);
        s.down(X, 75.0, t);
        s.moved(X + 12.0, 75.0);
        assert_eq!(s.up(X + 12.0, 75.0).map(|t| t.row), Some(1));
        s.set_slop(f32::NAN);
        s.set_slop(-1.0);
        s.set_slop(0.0);
        s.down(X, 75.0, t);
        assert_eq!(s.up(X + 14.0, 75.0).map(|t| t.row), Some(1), "kept 15");
        s.down(X, 75.0, t);
        assert_eq!(s.up(X + 16.0, 75.0), None);
    }

    #[test]
    fn a_drag_never_taps_where_it_started_or_ended() {
        for d in [SLOP + 0.5, 30.0, 120.0, -30.0] {
            let (mut s, t) = list(10);
            s.set_rows(10, false);
            s.down(X, 150.0, t);
            s.moved(X, 150.0 - d);
            // Back to where it went down: still a drag.
            s.moved(X, 150.0);
            assert_eq!(s.up(X, 150.0), None, "{d}");
            s.down(X, 150.0, t);
            assert_eq!(s.up(X, 150.0 - d), None, "lifted {d} away");
        }
    }

    #[test]
    fn dragging_scrolls_within_the_list() {
        let (mut s, t) = list(10);
        s.down(X, 150.0, t);
        assert!(s.moved(X, 100.0));
        assert_eq!(s.offset(), 50.0);
        s.moved(X, -1000.0);
        assert_eq!(s.offset(), 300.0, "10 rows of 50 in 200: at most 300");
        s.up(X, -1000.0);
        assert_eq!(s.window(), (6, 4, 0.0));
        s.down(X, 10.0, t);
        s.moved(X, 10_000.0);
        assert_eq!(s.offset(), 0.0);
        s.up(X, 10_000.0);
        // A short list does not scroll.
        let (mut s, t) = list(3);
        s.down(X, 100.0, t);
        assert!(!s.moved(X, 0.0));
        assert_eq!(s.window(), (0, 3, 0.0));
    }

    /// A lift reported outside the screen (a second finger, the device
    /// lost: the reader lifts at -1, -1) ends the gesture where the last
    /// move left the list: no tap and no jump.
    #[test]
    fn a_lift_outside_neither_taps_nor_scrolls() {
        let (mut s, t) = list(10);
        s.down(X, 150.0, t);
        assert_eq!(s.up(-1.0, -1.0), None);
        assert_eq!(s.offset(), 0.0, "no jump from a press");
        s.down(X, 150.0, t);
        s.moved(X, 120.0);
        assert_eq!(s.offset(), 30.0);
        assert_eq!(s.up(-1.0, -1.0), None);
        assert_eq!(s.offset(), 30.0, "stays where the drag left it");
        s.down(X, 150.0, t);
        assert_eq!(s.up(f32::NAN, f32::NAN), None);
        assert_eq!(s.offset(), 30.0);
    }

    #[test]
    fn a_list_changed_under_the_finger_taps_nothing() {
        let (mut s, t) = list(10);
        s.down(X, 75.0, t);
        s.set_rows(10, true);
        assert_eq!(s.up(X, 75.0), None);
        // A row more or less, too.
        s.down(X, 75.0, t);
        s.set_rows(11, false);
        assert_eq!(s.up(X, 75.0), None);
        // Unchanged: the tap counts.
        s.down(X, 75.0, t);
        s.set_rows(11, false);
        assert_eq!(s.up(X, 75.0).map(|t| t.row), Some(1));
    }

    #[test]
    fn cancel_and_reset_end_the_gesture() {
        let (mut s, t) = list(10);
        s.down(X, 75.0, t);
        s.cancel();
        assert_eq!(s.up(X, 75.0), None);
        s.down(X, 75.0, t);
        s.reset();
        assert_eq!(s.up(X, 75.0), None);
        assert_eq!(s.up(X, 75.0), None, "a lift without a press");
    }

    #[test]
    fn the_window_follows_the_offset() {
        let (mut s, t) = list(10);
        s.down(X, 150.0, t);
        s.moved(X, 150.0 - SLOP - 1.0);
        s.moved(X, 125.0);
        assert_eq!(s.offset(), 25.0);
        assert_eq!(s.window(), (0, 5, -25.0));
        assert_eq!(s.window_for(400.0, 50.0), (0, 9, -25.0));
        assert_eq!(s.window_for(400.0, 0.0), (0, 0, 0.0));
        assert_eq!(s.row_at(30.0), Some(1));
        assert_eq!(s.row_at(-1.0), None);
        assert_eq!(s.row_at(200.0), None);
        assert_eq!(Scroll::new().window(), (0, 0, 0.0));
        // A long list: the window stays the view's size wherever it is.
        let (mut s, t) = list(10_000);
        s.down(X, 150.0, t);
        s.moved(X, -99_875.0);
        assert_eq!(s.offset(), 100_025.0);
        assert_eq!(s.window(), (2_000, 5, -25.0));
    }

    /// Any sequence of gestures over any geometry: no panic, the offset
    /// in range, and a tap only on a row the finger went down and lifted
    /// on, never past the slop from where it went down in any direction,
    /// and never after a move past it.
    #[test]
    fn random_gestures_hold() {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let t = kiseki_time::World::new(1).now();
        for _ in 0..200 {
            let mut s = Scroll::new();
            s.set_view((next() % 400) as f32, (next() % 80) as f32 + 1.0);
            s.set_rows((next() % 30) as usize, true);
            if next() % 2 == 0 {
                s.set_slop((next() % 37) as f32 + 4.0);
            }
            // The farthest the finger has been from where it went down.
            let mut far = 0.0f32;
            for _ in 0..50 {
                // Mostly small moves (taps happen), sometimes large ones.
                let (px, py) = match s.press {
                    Some(p) if next() % 3 != 0 => (
                        p.x0 + (next() % 31) as f32 - 15.0,
                        p.y0 + (next() % 31) as f32 - 15.0,
                    ),
                    _ => ((next() % 900) as f32 - 100.0, (next() % 600) as f32 - 100.0),
                };
                match next() % 5 {
                    0 => {
                        s.down(px, py, t);
                        far = 0.0;
                    }
                    1 | 2 => {
                        if let Some(p) = s.press {
                            far = far.max((px - p.x0).hypot(py - p.y0));
                        }
                        s.moved(px, py);
                    }
                    3 => {
                        let p = s.press;
                        let before = s.offset();
                        if let Some(tap) = s.up(px, py) {
                            let p = p.unwrap();
                            assert!(!p.dragging);
                            assert!((px - p.x0).hypot(py - p.y0) <= s.slop);
                            assert!(far <= s.slop, "moved {far} past {}", s.slop);
                            assert_eq!(Some(tap.row), p.row);
                            assert!(tap.row < s.rows);
                        }
                        assert_eq!(s.offset(), before, "a lift never scrolls");
                    }
                    _ => s.set_rows((next() % 30) as usize, next() % 2 == 0),
                }
                assert!(s.offset() >= 0.0 && s.offset() <= s.max_offset());
            }
        }
    }
}
