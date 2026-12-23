// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Held keys: a terminal cannot tell key repeat from presses, so a key
//! that moves or adjusts (jog, Z offset, speed, flow, part fan) is taken
//! by runs. The
//! first event of a run acts; every further event of the same key closer
//! than [`RUN`] to the previous event of that key (acted or dropped)
//! belongs to the run and is dropped; a run ends after [`RUN`] without
//! that key. So a held key acts exactly once whatever its repeat rate (up
//! to one repeat a second), also when its events arrive in bursts, and
//! deliberate presses act when they are [`RUN`] apart. A repeat delay of
//! [`RUN`] or more lets its first repeat act as a second press. Timed by
//! the key's arrival on the input thread.
//!
//! A key that moves by a step of at most [`FINE`] is not bound to one act
//! a run, so that it can be tapped: within a run it acts again
//! [`FINE_GAP`] after the last press of it that moved, as long as the run
//! moves no more than [`RUN_MAX_UM`] in all. That sum, not the gap, is
//! what bounds a held key, whatever its repeat rate.

use crate::panel::{KeyId, PanelId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Events of one key closer together than this are one run (a held
/// key, or taps too quick to tell from one).
pub const RUN: Duration = Duration::from_secs(1);

/// The largest step, mm, of which a run may make more than one.
pub const FINE: f64 = 0.05;

/// The least time between two such steps of a run.
pub const FINE_GAP: Duration = Duration::from_millis(300);

/// The most a run moves by such steps in all, micrometres (whole, so that
/// a sum of steps is exact).
pub const RUN_MAX_UM: u32 = 250;

/// What an event of a key may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// It acts.
    Act,
    /// Dropped: the key is held, or pressed again too soon.
    Drop,
    /// Dropped: a fine step sooner than [`FINE_GAP`] after the last.
    Soon,
    /// Dropped: the run has moved all it may; [`RUN`] without the key ends
    /// it.
    Spent,
}

#[derive(Debug)]
struct Run {
    /// Its last event, taken or dropped.
    last: Instant,
    /// Its start, or its last press that moved.
    moved_at: Instant,
    /// What it moved so far, micrometres.
    moved: u32,
}

/// The runs of each key that moves or adjusts.
#[derive(Debug, Default)]
pub struct Held {
    runs: HashMap<(PanelId, KeyId), Run>,
}

/// A step in whole micrometres, rounded up.
fn um(mm: f64) -> u32 {
    // The small part taken off: 0.05 mm is 50, not 51.
    (mm.abs() * 1000.0 - 1e-6).ceil() as u32
}

impl Held {
    /// An event of `key` at `at`: whether it may act (it starts a run).
    /// Every event, taken or dropped, continues the run.
    /// `step`: the mm it moves the nozzle by, for a key that can be tapped
    /// at fine steps; what it moved is told by [`Held::moved`].
    pub fn pass(&mut self, key: (PanelId, KeyId), at: Instant, step: Option<f64>) -> Pass {
        let r = match self.runs.get_mut(&key) {
            Some(r) if at.saturating_duration_since(r.last) < RUN => r,
            _ => {
                let new = Run {
                    last: at,
                    moved_at: at,
                    moved: 0,
                };
                self.runs.insert(key, new);
                return Pass::Act;
            }
        };
        r.last = at;
        match step {
            Some(mm) if mm.abs() <= FINE => {
                if r.moved.saturating_add(um(mm)) > RUN_MAX_UM {
                    Pass::Spent
                } else if at.saturating_duration_since(r.moved_at) < FINE_GAP {
                    Pass::Soon
                } else {
                    Pass::Act
                }
            }
            _ => Pass::Drop,
        }
    }

    /// The event of `key` at `at` was sent and moves by `mm`: only this
    /// counts towards the run's sum, and the next gap starts here.
    pub fn moved(&mut self, key: (PanelId, KeyId), at: Instant, mm: f64) {
        if let Some(r) = self.runs.get_mut(&key) {
            r.moved_at = at;
            r.moved = r.moved.saturating_add(um(mm));
        }
    }

    /// Forget every key (tests: a fresh press).
    pub fn clear(&mut self) {
        self.runs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: (PanelId, KeyId) = (PanelId::Toolhead, KeyId::Right);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Events at `ats` (ms): how many act.
    fn acted(ats: &[u64]) -> usize {
        let t = kiseki_time::World::new(1).now();
        let mut h = Held::default();
        ats.iter()
            .filter(|a| h.pass(K, t + ms(**a), None) == Pass::Act)
            .count()
    }

    /// A held key: the press, then repeats from `delay` every `every` ms
    /// until `hold`.
    fn held(delay: u64, every: u64, hold: u64) -> Vec<u64> {
        let mut v = vec![0];
        let mut t = delay;
        while t < hold {
            v.push(t);
            t += every;
        }
        v
    }

    /// A held key acts once at any repeat rate up to one a second and any
    /// repeat delay under a second, for any hold (the delta review's d3).
    #[test]
    fn a_held_key_acts_once() {
        for delay in [250, 500, 600, 999] {
            for every in [33, 100, 250, 299, 300, 301, 350, 400, 500, 999] {
                for hold in [500, 2000, 5000, 10_000] {
                    assert_eq!(
                        acted(&held(delay, every, hold)),
                        1,
                        "{delay} {every} {hold}"
                    );
                }
            }
        }
        // 400 ms repeat (Windows' slowest) for 5 s: exactly one.
        assert_eq!(acted(&held(400, 400, 5000)), 1);
        // A repeat delay of a second or more: its first repeat is a
        // second press, the rest are dropped.
        assert_eq!(acted(&held(1000, 33, 5000)), 2);
    }

    /// Repeats delivered in bursts (a link that stalls): one run, one act
    /// (the delta review's d4); stalls of a second or more are presses.
    #[test]
    fn bursts_act_once() {
        let mut ats = vec![0];
        for burst in 1..=12 {
            ats.extend((0..12).map(|i| burst * 400 + i));
        }
        assert_eq!(acted(&ats), 1);
        let mut ats = vec![0];
        for burst in 1..=12 {
            ats.extend((0..12).map(|i| burst * 990 + i));
        }
        assert_eq!(acted(&ats), 1);
        let mut ats = vec![0];
        for burst in 1..=3 {
            ats.extend((0..12).map(|i| burst * 1100 + i));
        }
        assert_eq!(acted(&ats), 4);
    }

    /// Deliberate taps a second apart all act; quicker ones are one run;
    /// another key is its own.
    #[test]
    fn taps_apart_all_act() {
        let t = kiseki_time::World::new(1).now();
        let mut h = Held::default();
        for i in 0..20 {
            assert_eq!(h.pass(K, t + ms(1000 * i), None), Pass::Act, "tap {i}");
        }
        assert_eq!(acted(&[0, 350, 700, 1050, 1400]), 1);
        let mut h = Held::default();
        assert_eq!(h.pass(K, t, None), Pass::Act);
        assert_eq!(
            h.pass((PanelId::Toolhead, KeyId::Left), t + ms(10), None),
            Pass::Act
        );
        assert_eq!(
            h.pass((PanelId::Tune, KeyId::Right), t + ms(20), None),
            Pass::Act
        );
        assert_eq!(h.pass(K, t + ms(999), None), Pass::Drop);
        // The drop continued the run: a second after the drop, not the
        // press.
        assert_eq!(h.pass(K, t + ms(1500), None), Pass::Drop);
        assert_eq!(h.pass(K, t + ms(2500), None), Pass::Act);
    }

    /// The micrometres moved by events at `ats` (ms) of a key that moves
    /// by `step`; the daemon takes the next move only `busy` ms after one.
    fn moved(ats: &[u64], step: impl Fn(usize) -> f64, busy: u64) -> u32 {
        let t = kiseki_time::World::new(1).now();
        let (mut h, mut sum, mut free) = (Held::default(), 0, 0);
        for (i, a) in ats.iter().enumerate() {
            let mm = step(i);
            if h.pass(K, t + ms(*a), Some(mm)) == Pass::Act && *a >= free {
                h.moved(K, t + ms(*a), mm);
                sum += um(mm);
                free = a + busy;
            }
        }
        sum
    }

    /// A key held down for a minute never moves more than 0.25 mm at the
    /// fine steps, at any usual repeat delay (250 to 660 ms) and rate (10
    /// to 40 a second, and slow ones of 2 to 4), nor when the step is
    /// changed meanwhile; a larger step moves once.
    #[test]
    fn a_held_key_moves_a_quarter_mm_at_most() {
        for delay in (250..=660).step_by(10).chain([999]) {
            for every in [
                25, 28, 33, 40, 50, 67, 100, 250, 299, 300, 333, 400, 500, 999,
            ] {
                let ats = held(delay, every, 60_000);
                for busy in [0, 100, 350, 400] {
                    let at = format!("{delay} {every} {busy}");
                    for step in [0.01, 0.05] {
                        let um = moved(&ats, |_| step, busy);
                        assert!((10..=RUN_MAX_UM).contains(&um), "{at} {step}: {um}");
                    }
                    let mixed = moved(&ats, |i| if i % 3 == 0 { 0.05 } else { 0.01 }, busy);
                    assert!(mixed <= RUN_MAX_UM, "{at}: {mixed}");
                    for step in [0.1, 0.25, 1.0] {
                        assert_eq!(moved(&ats, |_| step, busy), um(step), "{at} {step}");
                    }
                    // Started at a large step, then a fine one.
                    let down = moved(&ats, |i| if i == 0 { 0.25 } else { 0.05 }, busy);
                    assert_eq!(down, 250, "{at}");
                }
            }
        }
    }

    /// Steady taps of a fine step: each acts at 300 ms or more apart, some
    /// at quicker ones (a dropped one does not start the wait again), up to
    /// the run's sum; after a second without the key they act again.
    #[test]
    fn fine_steps_can_be_tapped() {
        let tap = |gap: u64, n: u64| (0..n).map(|i| gap * i).collect::<Vec<_>>();
        for gap in [300, 400, 500, 900] {
            for n in 1..=5 {
                assert_eq!(moved(&tap(gap, n), |_| 0.05, 0), 50 * n as u32, "{gap} {n}");
            }
        }
        for gap in [100, 150, 200, 299] {
            assert_eq!(moved(&tap(gap, 40), |_| 0.05, 0), 250, "{gap}");
        }
        let t = kiseki_time::World::new(1).now();
        let mut h = Held::default();
        for i in 0..5 {
            assert_eq!(h.pass(K, t + ms(400 * i), Some(0.05)), Pass::Act);
            h.moved(K, t + ms(400 * i), 0.05);
        }
        assert_eq!(h.pass(K, t + ms(1_700), Some(0.05)), Pass::Spent);
        assert_eq!(h.pass(K, t + ms(2_600), Some(0.05)), Pass::Spent);
        assert_eq!(h.pass(K, t + ms(3_600), Some(0.05)), Pass::Act);
        h.moved(K, t + ms(3_600), 0.05);
        assert_eq!(h.pass(K, t + ms(3_700), Some(0.05)), Pass::Soon);
        // A press that was not sent moved nothing and is not counted.
        assert_eq!(h.pass(K, t + ms(3_900), Some(0.05)), Pass::Act);
        assert_eq!(h.pass(K, t + ms(3_950), Some(0.05)), Pass::Act);
    }
}
