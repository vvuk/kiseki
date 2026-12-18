// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The performance levels (`performance`, `--performance`; proposal
//! section 6.4), and how `auto` chooses one, pure.
//!
//! | level | what it changes |
//! |---|---|
//! | `full` | a sheet (the number pad) slides in over 120 ms |
//! | `normal` | no slide |
//! | `lite` | no slide; the daemon's values at most once a second |
//!
//! No level changes the stop: its taps are counted on the touch thread,
//! which knows nothing of levels, and its button is drawn the same at
//! every level. No level changes what a value shown says, only how often
//! it is renewed. There is no temperature chart yet, so the chart's pace
//! of the proposal's table has nothing to act on.
//!
//! `auto` starts at `normal` and times the frames the loop draws, each
//! whole: drawing it, turning it (`rotate`) and writing it to the
//! display. A *full redraw* is a frame that drew at least nine tenths of
//! the display's pixels; the first frame is not counted (it also
//! rasterises every glyph it shows). When [`AUTO_OF`] of the last
//! [`AUTO_WINDOW`] counted full redraws took over [`AUTO_SLOW`], `auto`
//! steps down to `lite`, for the rest of the run. One slow frame (a
//! screen's first visit drawing new glyphs, a page fault, the daemon busy
//! for a moment) does nothing; `auto` never steps up again, so a level
//! does not flap with the load.
#![forbid(unsafe_code)]

use std::time::Duration;

/// A performance level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// The slide when a sheet opens.
    Full,
    /// No slide.
    Normal,
    /// No slide, values once a second.
    Lite,
    /// `normal`, stepping down to `lite` on a slow full redraw.
    #[default]
    Auto,
}

impl Level {
    /// The settings file's words.
    pub const WORDS: [(&'static str, Level); 4] = [
        ("full", Level::Full),
        ("normal", Level::Normal),
        ("lite", Level::Lite),
        ("auto", Level::Auto),
    ];

    /// Its word.
    pub fn word(self) -> &'static str {
        match self {
            Level::Full => "full",
            Level::Normal => "normal",
            Level::Lite => "lite",
            Level::Auto => "auto",
        }
    }

    /// The level in force at start (`auto` starts at `normal`).
    pub fn start(self) -> Level {
        match self {
            Level::Auto => Level::Normal,
            l => l,
        }
    }

    /// Whether a sheet slides in.
    pub fn slides(self) -> bool {
        self == Level::Full
    }

    /// Whether the daemon's values come at most once a second.
    pub fn slow_values(self) -> bool {
        self == Level::Lite
    }
}

/// A full redraw slower than this is slow.
pub const AUTO_SLOW: Duration = Duration::from_millis(50);
/// How many of the last full redraws `auto` looks at.
pub const AUTO_WINDOW: usize = 5;
/// How many of them must be slow to step `auto` down.
pub const AUTO_OF: usize = 3;

/// `auto`'s choice from the frames' times.
#[derive(Debug, Clone)]
pub struct Auto {
    on: bool,
    frames: u64,
    level: Level,
    /// The last counted full redraws: whether each was slow (newest
    /// last, at most [`AUTO_WINDOW`]).
    recent: std::collections::VecDeque<bool>,
}

impl Auto {
    /// For the level `set` (only `auto` ever changes).
    pub fn new(set: Level) -> Auto {
        Auto {
            on: set == Level::Auto,
            frames: 0,
            level: set.start(),
            recent: std::collections::VecDeque::with_capacity(AUTO_WINDOW),
        }
    }

    /// The level in force.
    pub fn level(&self) -> Level {
        self.level
    }

    /// A frame drew `pixels` of the display's `total` in `took`: the new
    /// level when this frame changes it.
    pub fn frame(&mut self, pixels: u64, total: u64, took: Duration) -> Option<Level> {
        self.frames += 1;
        if !self.on || self.frames == 1 || self.level == Level::Lite {
            return None;
        }
        let full = total > 0 && pixels.saturating_mul(10) >= total.saturating_mul(9);
        if !full {
            return None;
        }
        if self.recent.len() == AUTO_WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(took > AUTO_SLOW);
        if self.recent.iter().filter(|s| **s).count() >= AUTO_OF {
            self.level = Level::Lite;
            return Some(Level::Lite);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 800 * 480;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn auto_starts_normal_and_steps_down_on_slow_full_redraws() {
        let mut a = Auto::new(Level::Auto);
        assert_eq!(a.level(), Level::Normal);
        // The first frame does not count, however slow.
        assert_eq!(a.frame(T, T, ms(400)), None);
        // Partial redraws never count, however slow.
        for _ in 0..10 {
            assert_eq!(a.frame(T / 2, T, ms(400)), None);
            assert_eq!(a.frame(T * 9 / 10 - 1, T, ms(400)), None);
        }
        // Full and fast: stays.
        assert_eq!(a.frame(T, T, ms(50)), None);
        assert_eq!(a.level(), Level::Normal);
        // One slow full redraw does nothing; nor does a second.
        let slow = ms(50) + Duration::from_micros(1);
        assert_eq!(a.frame(T * 9 / 10, T, slow), None);
        assert_eq!(a.frame(T, T, ms(10)), None);
        assert_eq!(a.frame(T, T, slow), None);
        assert_eq!(a.level(), Level::Normal);
        // The third of the last five: lite.
        assert_eq!(a.frame(T, T, slow), Some(Level::Lite));
        assert_eq!(a.level(), Level::Lite);
        // Never back up, never again.
        assert_eq!(a.frame(T, T, ms(1)), None);
        assert_eq!(a.frame(T, T, ms(900)), None);
        assert_eq!(a.level(), Level::Lite);
    }

    /// Slow frames spread out (two in any five) never step down: the
    /// oldest leaves the window before a third comes.
    #[test]
    fn slow_frames_spread_out_do_nothing() {
        let mut a = Auto::new(Level::Auto);
        a.frame(T, T, ms(1));
        for i in 0..100 {
            let took = if i % 3 == 0 { ms(80) } else { ms(5) };
            assert_eq!(a.frame(T, T, took), None, "frame {i}");
        }
        assert_eq!(a.level(), Level::Normal);
        // Five fast ones, then three slow in a row: lite at the third.
        for _ in 0..5 {
            a.frame(T, T, ms(5));
        }
        assert_eq!(a.frame(T, T, ms(80)), None);
        assert_eq!(a.frame(T, T, ms(80)), None);
        assert_eq!(a.frame(T, T, ms(80)), Some(Level::Lite));
    }

    #[test]
    fn a_set_level_never_changes() {
        for l in [Level::Full, Level::Normal, Level::Lite] {
            let mut a = Auto::new(l);
            for _ in 0..5 {
                assert_eq!(a.frame(T, T, ms(500)), None);
            }
            assert_eq!(a.level(), l);
        }
    }

    #[test]
    fn what_each_level_changes() {
        assert!(Level::Full.slides());
        assert!(!Level::Normal.slides() && !Level::Lite.slides() && !Level::Auto.start().slides());
        assert!(Level::Lite.slow_values());
        assert!(!Level::Full.slow_values() && !Level::Normal.slow_values());
        // A display of no pixels never divides by zero or steps down.
        let mut a = Auto::new(Level::Auto);
        a.frame(0, 0, ms(1));
        assert_eq!(a.frame(0, 0, ms(500)), None);
    }
}
