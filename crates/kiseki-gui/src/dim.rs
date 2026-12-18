// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Dimming (proposal section 6.2): after a time without a touch the
//! backlight dims, and later it goes off. Pure: the touch thread gives
//! every touch and the instant, and sets the backlight to what comes
//! back.
//!
//! - While dimmed the screen is drawn as usual and every touch acts (the
//!   stop included); the first one brightens it again.
//! - With the backlight off the first finger only turns it on: that
//!   whole gesture, down to its lift, is taken here and reaches neither
//!   the stop nor the screens. Only when the backlight is known to be
//!   off: the writer said its last write, of off, worked
//!   ([`LightReport`]). A backlight that cannot be written is taken as
//!   always lit, and its dimming ends (the touch thread drops it).
//! - While the machine is busy (a job running or paused, or a heater
//!   with a target) the backlight dims but does not go off (unless the
//!   settings say it may); the machine becoming busy while it is off
//!   turns it back on, dimmed.
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::platform::Input;

/// How bright the backlight is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    /// The full brightness.
    Full,
    /// Dimmed.
    Dim,
    /// Off.
    Off,
}

/// What the backlight's writer reports back to the touch thread.
#[derive(Debug, Default)]
pub struct LightReport {
    off: AtomicBool,
    failed: AtomicBool,
}

impl LightReport {
    /// The last write was of off, and it worked: the screen is dark.
    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::SeqCst)
    }

    /// A write failed: the backlight cannot be controlled.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// Say whether the screen is dark now (after a write that worked).
    pub fn set_off(&self, off: bool) {
        self.off.store(off, Ordering::SeqCst);
    }

    /// Say that a write failed (for good: no dimming from then on).
    pub fn set_failed(&self) {
        self.off.store(false, Ordering::SeqCst);
        self.failed.store(true, Ordering::SeqCst);
    }
}

/// When to dim and to turn off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimTimes {
    /// Dim after this long without a touch (`None`: never).
    pub dim_after: Option<Duration>,
    /// Off after this long without a touch (`None`: never).
    pub off_after: Option<Duration>,
    /// Off also while the machine is busy (a job, a heater with a
    /// target).
    pub off_while_busy: bool,
}

impl Default for DimTimes {
    /// Dim after 2 minutes, off after 30, not off while busy (the
    /// proposal's example settings).
    fn default() -> Self {
        DimTimes {
            dim_after: Some(Duration::from_secs(120)),
            off_after: Some(Duration::from_secs(1800)),
            off_while_busy: false,
        }
    }
}

/// The dimming state.
#[derive(Debug, Clone, PartialEq)]
pub struct Dimmer {
    times: DimTimes,
    light: Light,
    last_touch: Instant,
    busy: bool,
    /// The finger now down turned the backlight on: its gesture is
    /// taken here.
    waking: bool,
}

impl Dimmer {
    /// Full brightness, the last touch at `now`.
    pub fn new(times: DimTimes, now: Instant) -> Dimmer {
        Dimmer {
            times,
            light: Light::Full,
            last_touch: now,
            busy: false,
            waking: false,
        }
    }

    /// The light now.
    pub fn light(&self) -> Light {
        self.light
    }

    /// A touch at `now`: `(taken, new light)`. A taken touch belongs to
    /// the wake-up and must reach neither the stop nor the screens; only
    /// a press while the backlight is off and `dark` (known to be off:
    /// [`LightReport::is_off`]) is taken.
    pub fn touch(&mut self, i: Input, now: Instant, dark: bool) -> (bool, Option<Light>) {
        self.last_touch = now;
        match i {
            Input::Press { .. } => {
                let was = self.light;
                self.light = Light::Full;
                self.waking = was == Light::Off && dark;
                (self.waking, (was != Light::Full).then_some(Light::Full))
            }
            Input::Move { .. } => (self.waking, None),
            Input::Release { .. } => (std::mem::take(&mut self.waking), None),
        }
    }

    /// The machine became busy or idle: `Some` when the light changes (it
    /// becoming busy while the backlight is off turns it on, dimmed).
    pub fn set_busy(&mut self, busy: bool, now: Instant) -> Option<Light> {
        self.busy = busy;
        if busy && self.light == Light::Off && !self.times.off_while_busy {
            self.light = Light::Dim;
            return Some(Light::Dim);
        }
        self.tick(now)
    }

    /// What the light should be at `now` without a touch.
    fn due(&self, now: Instant) -> Light {
        let idle = now.saturating_duration_since(self.last_touch);
        let may_go_off = !self.busy || self.times.off_while_busy;
        if may_go_off && self.times.off_after.is_some_and(|d| idle >= d) {
            Light::Off
        } else if self.times.dim_after.is_some_and(|d| idle >= d) {
            Light::Dim
        } else {
            Light::Full
        }
    }

    /// The time passing: `Some` when the light goes down a step. It only
    /// ever goes up on a touch or a job starting.
    pub fn tick(&mut self, now: Instant) -> Option<Light> {
        let due = self.due(now);
        let rank = |l: Light| match l {
            Light::Full => 0,
            Light::Dim => 1,
            Light::Off => 2,
        };
        if rank(due) > rank(self.light) {
            self.light = due;
            Some(due)
        } else {
            None
        }
    }

    /// The next instant [`Dimmer::tick`] may change the light.
    pub fn deadline(&self) -> Option<Instant> {
        let may_go_off = !self.busy || self.times.off_while_busy;
        let next = match self.light {
            Light::Full => self.times.dim_after.or(if may_go_off {
                self.times.off_after
            } else {
                None
            }),
            Light::Dim if may_go_off => self.times.off_after,
            Light::Dim | Light::Off => None,
        }?;
        Some(self.last_touch + next)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        kiseki_time::World::new(1).now()
    }

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    const P: Input = Input::Press { x: 1.0, y: 1.0 };
    const M: Input = Input::Move { x: 2.0, y: 1.0 };
    const R: Input = Input::Release { x: 2.0, y: 1.0 };

    #[test]
    fn dims_then_goes_off() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        assert_eq!(d.deadline(), Some(t + s(120)));
        assert_eq!(d.tick(t + s(119)), None);
        assert_eq!(d.tick(t + s(120)), Some(Light::Dim));
        assert_eq!(d.tick(t + s(121)), None);
        assert_eq!(d.deadline(), Some(t + s(1800)));
        assert_eq!(d.tick(t + s(1800)), Some(Light::Off));
        assert_eq!(d.deadline(), None);
    }

    /// Dimmed, a touch acts and brightens.
    #[test]
    fn a_touch_while_dimmed_acts() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        d.tick(t + s(200));
        assert_eq!(d.touch(P, t + s(201), true), (false, Some(Light::Full)));
        assert_eq!(d.touch(M, t + s(201), true), (false, None));
        assert_eq!(d.touch(R, t + s(201), true), (false, None));
        assert_eq!(d.deadline(), Some(t + s(321)));
    }

    /// Off, the first finger only wakes: its whole gesture is taken, the
    /// next one is not.
    #[test]
    fn the_first_touch_while_off_only_wakes() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        d.tick(t + s(1800));
        assert_eq!(d.light(), Light::Off);
        assert_eq!(d.touch(P, t + s(1900), true), (true, Some(Light::Full)));
        assert_eq!(d.touch(M, t + s(1900), true), (true, None));
        assert_eq!(d.touch(R, t + s(1900), true), (true, None));
        assert_eq!(d.touch(P, t + s(1901), true), (false, None));
        assert_eq!(d.touch(R, t + s(1901), true), (false, None));
    }

    #[test]
    fn never_off_while_busy_by_default() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        d.set_busy(true, t);
        assert_eq!(d.tick(t + s(120)), Some(Light::Dim));
        assert_eq!(d.deadline(), None);
        assert_eq!(d.tick(t + s(100_000)), None);
        assert_eq!(d.light(), Light::Dim);
        // The job ends: off once the time has passed.
        assert_eq!(d.set_busy(false, t + s(100_001)), Some(Light::Off));
    }

    #[test]
    fn busy_while_off_turns_it_on_dimmed() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        d.tick(t + s(2000));
        assert_eq!(d.set_busy(true, t + s(2001)), Some(Light::Dim));
        // Dimmed but on: a touch acts.
        assert_eq!(d.touch(P, t + s(2002), true), (false, Some(Light::Full)));
    }

    #[test]
    fn off_while_busy_when_allowed() {
        let t = t0();
        let mut d = Dimmer::new(
            DimTimes {
                off_while_busy: true,
                ..DimTimes::default()
            },
            t,
        );
        d.set_busy(true, t);
        assert_eq!(d.tick(t + s(1800)), Some(Light::Off));
        assert_eq!(d.set_busy(true, t + s(1801)), None);
    }

    #[test]
    fn never_dimming() {
        let t = t0();
        let mut d = Dimmer::new(
            DimTimes {
                dim_after: None,
                off_after: None,
                off_while_busy: false,
            },
            t,
        );
        assert_eq!(d.deadline(), None);
        assert_eq!(d.tick(t + s(1_000_000)), None);
        // Off only: straight from full to off.
        let mut d = Dimmer::new(
            DimTimes {
                dim_after: None,
                off_after: Some(s(60)),
                off_while_busy: false,
            },
            t,
        );
        assert_eq!(d.deadline(), Some(t + s(60)));
        assert_eq!(d.tick(t + s(60)), Some(Light::Off));
    }

    /// Off, but not known to be dark (the write of off failed or has not
    /// been made yet): the touch acts.
    #[test]
    fn off_but_not_dark_takes_nothing() {
        let t = t0();
        let mut d = Dimmer::new(DimTimes::default(), t);
        d.tick(t + s(1800));
        assert_eq!(d.light(), Light::Off);
        assert_eq!(d.touch(P, t + s(1900), false), (false, Some(Light::Full)));
        assert_eq!(d.touch(R, t + s(1900), false), (false, None));
    }
}
