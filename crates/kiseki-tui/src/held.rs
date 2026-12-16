// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Held keys (docs/proposals/tui-proposal.md section 6.3, "Held keys"):
//! a terminal cannot tell key repeat from presses, so a key that moves or
//! adjusts (jog, Z offset, speed, flow, part fan) is taken by runs. The
//! first event of a run acts; every further event of the same key closer
//! than [`RUN`] to the previous event of that key (acted or dropped)
//! belongs to the run and is dropped; a run ends after [`RUN`] without
//! that key. So a held key acts exactly once whatever its repeat rate (up
//! to one repeat a second), also when its events arrive in bursts, and
//! deliberate presses act when they are [`RUN`] apart. A repeat delay of
//! [`RUN`] or more lets its first repeat act as a second press. Timed by
//! the key's arrival on the input thread.

use crate::panel::{KeyId, PanelId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Events of one key closer together than this are one run (a held
/// key, or taps too quick to tell from one).
pub const RUN: Duration = Duration::from_secs(1);

/// The last event of each key that moves or adjusts.
#[derive(Debug, Default)]
pub struct Held {
    last: HashMap<(PanelId, KeyId), Instant>,
}

impl Held {
    /// An event of `key` at `at`: whether it may act (it starts a run).
    /// Every event, taken or dropped, continues the run.
    pub fn pass(&mut self, key: (PanelId, KeyId), at: Instant) -> bool {
        match self.last.insert(key, at) {
            Some(prev) => at.saturating_duration_since(prev) >= RUN,
            None => true,
        }
    }

    /// Forget every key (tests: a fresh press).
    pub fn clear(&mut self) {
        self.last.clear();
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
        ats.iter().filter(|a| h.pass(K, t + ms(**a))).count()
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
            assert!(h.pass(K, t + ms(1000 * i)), "tap {i}");
        }
        assert_eq!(acted(&[0, 350, 700, 1050, 1400]), 1);
        let mut h = Held::default();
        assert!(h.pass(K, t));
        assert!(h.pass((PanelId::Toolhead, KeyId::Left), t + ms(10)));
        assert!(h.pass((PanelId::Tune, KeyId::Right), t + ms(20)));
        assert!(!h.pass(K, t + ms(999)));
        // The drop continued the run: a second after the drop, not the
        // press.
        assert!(!h.pass(K, t + ms(1500)));
        assert!(h.pass(K, t + ms(2500)));
    }
}
