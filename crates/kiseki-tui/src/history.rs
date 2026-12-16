// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The temperature history the Temperatures chart draws: what the TUI has
//! seen since it started, one sample a second per heater, the last 30
//! minutes. The daemon serves no history (K-892), so the chart starts
//! when the TUI does; a gap while the session was down stays a gap.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// One sample a second at most.
pub const EVERY: Duration = Duration::from_secs(1);

/// Samples older than this are dropped.
pub const KEEP: Duration = Duration::from_secs(30 * 60);

/// One heater's reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// When it was taken (the TUI's clock).
    pub at: Instant,
    /// Temperature, °C (`None`: no reading).
    pub temp: Option<f64>,
    /// Target, °C.
    pub target: f64,
}

/// Every heater's samples.
#[derive(Debug, Clone, Default)]
pub struct History {
    /// By heater name, oldest first.
    pub series: BTreeMap<String, VecDeque<Sample>>,
    last: Option<Instant>,
    /// The first sample's time.
    pub since: Option<Instant>,
}

impl History {
    /// Take a sample of `heaters` (name, temperature, target) at `now`,
    /// unless one was taken less than [`EVERY`] ago.
    pub fn push(&mut self, now: Instant, heaters: &[(String, Option<f64>, f64)]) {
        if self.last.is_some_and(|l| now < l + EVERY) {
            return;
        }
        self.last = Some(now);
        self.since.get_or_insert(now);
        for (name, temp, target) in heaters {
            let s = self.series.entry(name.clone()).or_default();
            s.push_back(Sample {
                at: now,
                temp: *temp,
                target: *target,
            });
            while s
                .front()
                .is_some_and(|f| now.saturating_duration_since(f.at) > KEEP)
            {
                s.pop_front();
            }
        }
    }

    /// How long the history reaches back from `now`.
    pub fn span(&self, now: Instant) -> Duration {
        self.since.map_or(Duration::ZERO, |s| {
            now.saturating_duration_since(s).min(KEEP)
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn one_sample_a_second_and_thirty_minutes_kept() {
        let t = kiseki_time::World::new(1).now();
        let mut h = History::default();
        let hs = |v: f64| vec![("hotend".to_string(), Some(v), 200.0)];
        for i in 0..(40 * 60 * 4) {
            h.push(t + Duration::from_millis(250 * i), &hs(i as f64));
        }
        let s = &h.series["hotend"];
        // One a second, 30 minutes (and the one at the edge).
        assert!((1800..=1801).contains(&s.len()), "{}", s.len());
        let last = s.back().unwrap().at;
        assert!(last.saturating_duration_since(s.front().unwrap().at) <= KEEP);
        assert_eq!(h.span(last), KEEP);
    }
}
