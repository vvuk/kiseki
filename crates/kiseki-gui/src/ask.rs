// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The questions, pure over the instants given:
//! an asking action's button only arms its question; the question's own
//! answer button sends. The answer is ignored for [`IGNORE`] after the
//! question appears (a double tap does not answer it), and the question
//! is withdrawn after [`ASK_FOR`], or by the screens when its subject
//! changes, the connection drops or a stop is sent. One question at a
//! time: arming another withdraws the first.
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

/// The answer is ignored this long after the question appears.
pub const IGNORE: Duration = Duration::from_millis(500);
/// A question left unanswered is withdrawn after this long.
pub const ASK_FOR: Duration = Duration::from_secs(10);

/// What a question asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    /// Cancel the job.
    Cancel,
    /// All heaters off.
    AllOff,
    /// Recover from a halt.
    Recover,
    /// Print a file.
    Print,
    /// Delete a file.
    Delete,
    /// Reconnect the devices.
    Reconnect,
    /// Reload the config.
    Reload,
    /// Run a macro (only when the settings ask for it).
    Macro,
    /// Measure the bed mesh.
    Mesh,
    /// Clear the bed mesh.
    ClearMesh,
    /// Level Z.
    Level,
    /// Measure the resonances along X.
    ShaperX,
    /// Measure the resonances along Y.
    ShaperY,
    /// Apply the X shaper found.
    ApplyX,
    /// Apply the Y shaper found.
    ApplyY,
    /// Calibrate the heater chosen.
    Fit,
    /// Use the other set of gains of a PID calibration.
    Gains,
    /// Home every axis (a calibration's first step).
    HomeAll,
    /// Home X and Y (the input shaper's first step).
    HomeXy,
    /// Home Z again (after the load cell's delay changed).
    HomeZ,
    /// Measure the load cell's delay.
    CellDelay,
    /// Lift Z off the bed, after a refusal that says the nozzle may rest
    /// on it.
    LiftZ,
    /// The eddy session: home X and Y.
    EddyHome,
    /// The eddy session: start it.
    EddyStart,
    /// The eddy session: accept the height, sweep and save.
    EddyAccept,
    /// The eddy session: home Z with the new calibration.
    EddyHomeZ,
    /// The tap: home Z by touching the bed.
    TapHome,
    /// The tap: measure its sensitivity.
    TapMeasure,
    /// The tap: use the sensitivity recommended.
    TapApply,
    /// The tap: save the live Z offset in its adjust.
    TapOffset,
}

impl Topic {
    /// A start or step of the Calibrate screen: it always asks.
    pub fn calibrates(self) -> bool {
        matches!(
            self,
            Topic::Mesh
                | Topic::ClearMesh
                | Topic::Level
                | Topic::ShaperX
                | Topic::ShaperY
                | Topic::ApplyX
                | Topic::ApplyY
                | Topic::Fit
                | Topic::Gains
                | Topic::HomeAll
                | Topic::HomeXy
                | Topic::HomeZ
                | Topic::CellDelay
                | Topic::LiftZ
                | Topic::EddyHome
                | Topic::EddyStart
                | Topic::EddyAccept
                | Topic::EddyHomeZ
                | Topic::TapHome
                | Topic::TapMeasure
                | Topic::TapApply
                | Topic::TapOffset
        )
    }

    /// Its key in the screens (`Ask.key`).
    pub fn key(self) -> &'static str {
        match self {
            Topic::Cancel => "cancel",
            Topic::AllOff => "all-off",
            Topic::Recover => "recover",
            Topic::Print => "print",
            Topic::Delete => "delete",
            Topic::Reconnect => "reconnect",
            Topic::Reload => "reload",
            Topic::Macro => "macro",
            Topic::Mesh => "mesh",
            Topic::ClearMesh => "clear-mesh",
            Topic::Level => "level",
            Topic::ShaperX => "shaper-x",
            Topic::ShaperY => "shaper-y",
            Topic::ApplyX => "apply-x",
            Topic::ApplyY => "apply-y",
            Topic::Fit => "fit",
            Topic::Gains => "gains",
            Topic::HomeAll => "home-all",
            Topic::HomeXy => "home-xy",
            Topic::HomeZ => "home-z",
            Topic::CellDelay => "cell-delay",
            Topic::LiftZ => "lift-z",
            Topic::EddyHome => "eddy-home",
            Topic::EddyStart => "eddy-start",
            Topic::EddyAccept => "eddy-accept",
            Topic::EddyHomeZ => "eddy-home-z",
            Topic::TapHome => "tap-home",
            Topic::TapMeasure => "tap-measure",
            Topic::TapApply => "tap-apply",
            Topic::TapOffset => "tap-offset",
        }
    }

    /// The topic of a key.
    pub fn of(key: &str) -> Option<Topic> {
        [
            Topic::Cancel,
            Topic::AllOff,
            Topic::Recover,
            Topic::Print,
            Topic::Delete,
            Topic::Reconnect,
            Topic::Reload,
            Topic::Macro,
            Topic::Mesh,
            Topic::ClearMesh,
            Topic::Level,
            Topic::ShaperX,
            Topic::ShaperY,
            Topic::ApplyX,
            Topic::ApplyY,
            Topic::Fit,
            Topic::Gains,
            Topic::HomeAll,
            Topic::HomeXy,
            Topic::HomeZ,
            Topic::CellDelay,
            Topic::LiftZ,
            Topic::EddyHome,
            Topic::EddyStart,
            Topic::EddyAccept,
            Topic::EddyHomeZ,
            Topic::TapHome,
            Topic::TapMeasure,
            Topic::TapApply,
            Topic::TapOffset,
        ]
        .into_iter()
        .find(|t| t.key() == key)
    }
}

/// The question open, if any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Asks {
    open: Option<(Topic, String, Instant)>,
}

impl Asks {
    /// No question.
    pub fn new() -> Asks {
        Asks::default()
    }

    /// Ask about `topic` and `subject` (the job's name, ...) from `now`.
    /// The same question already open keeps its time.
    pub fn arm(&mut self, topic: Topic, subject: &str, now: Instant) {
        if matches!(&self.open, Some((t, s, _)) if *t == topic && s == subject) {
            return;
        }
        self.open = Some((topic, subject.into(), now));
    }

    /// The question open, and its subject.
    pub fn open(&self) -> Option<(Topic, &str)> {
        self.open.as_ref().map(|(t, s, _)| (*t, s.as_str()))
    }

    /// When the question open appeared.
    pub fn since(&self) -> Option<Instant> {
        self.open.as_ref().map(|(_, _, at)| *at)
    }

    /// The answer counts at `now` (past the ignore time, before the
    /// end).
    pub fn ready(&self, now: Instant) -> bool {
        self.open
            .as_ref()
            .is_some_and(|(_, _, at)| now >= *at + IGNORE && now < *at + ASK_FOR)
    }

    /// Withdraw the question when its time is up; `true`: withdrawn now.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self
            .open
            .as_ref()
            .is_some_and(|(_, _, at)| now >= *at + ASK_FOR)
        {
            self.open = None;
            return true;
        }
        false
    }

    /// The answer to `topic` at `now`: its subject when it counts (the
    /// question is then closed), else `None` (too early: nothing
    /// happens, the question stays; too late or another question:
    /// nothing).
    pub fn answer(&mut self, topic: Topic, now: Instant) -> Option<String> {
        self.tick(now);
        if !self.ready(now) {
            return None;
        }
        match self.open.take() {
            Some((t, s, _)) if t == topic => Some(s),
            other => {
                self.open = other;
                None
            }
        }
    }

    /// Withdraw the question about `topic` (any, with `None`); `true`:
    /// one was open.
    pub fn withdraw(&mut self, topic: Option<Topic>) -> bool {
        if self
            .open
            .as_ref()
            .is_some_and(|(t, _, _)| topic.is_none_or(|w| w == *t))
        {
            self.open = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_answer_counts_from_half_a_second_to_ten() {
        let t = kiseki_time::World::new(1).now();
        for (at, counts) in [
            (0, false),
            (499, false),
            (500, true),
            (9_999, true),
            (10_000, false),
        ] {
            let mut a = Asks::new();
            a.arm(Topic::Cancel, "a.gcode", t);
            let got = a.answer(Topic::Cancel, t + ms(at));
            assert_eq!(got.is_some(), counts, "at {at} ms");
            if counts {
                assert_eq!(got.as_deref(), Some("a.gcode"));
                assert_eq!(a.open(), None, "answered: closed");
            } else if at < 500 {
                assert!(a.open().is_some(), "too early: the question stays");
            } else {
                assert_eq!(a.open(), None, "too late: withdrawn");
            }
        }
    }

    #[test]
    fn a_double_tap_does_not_answer() {
        let t = kiseki_time::World::new(1).now();
        let mut a = Asks::new();
        a.arm(Topic::Recover, "", t);
        // The second tap of a double tap, on the answer: ignored.
        assert_eq!(a.answer(Topic::Recover, t + ms(150)), None);
        // Pressing the arming button again keeps the question's time.
        a.arm(Topic::Recover, "", t + ms(300));
        assert_eq!(a.answer(Topic::Recover, t + ms(600)), Some(String::new()));
        // Answered once: a second answer does nothing.
        assert_eq!(a.answer(Topic::Recover, t + ms(700)), None);
    }

    #[test]
    fn withdrawn_by_time_by_topic_and_by_another_question() {
        let t = kiseki_time::World::new(1).now();
        let mut a = Asks::new();
        a.arm(Topic::AllOff, "", t);
        assert!(!a.tick(t + ms(9_999)));
        assert!(a.tick(t + ms(10_000)));
        a.arm(Topic::AllOff, "", t);
        assert!(!a.withdraw(Some(Topic::Cancel)));
        assert!(a.withdraw(Some(Topic::AllOff)));
        a.arm(Topic::AllOff, "", t);
        a.arm(Topic::Cancel, "b", t + ms(100));
        assert_eq!(a.answer(Topic::AllOff, t + ms(1500)), None, "replaced");
        a.arm(Topic::Cancel, "b", t + ms(100));
        assert_eq!(a.answer(Topic::Cancel, t + ms(500)), None, "its own 500 ms");
        assert_eq!(a.answer(Topic::Cancel, t + ms(600)), Some("b".into()));
        a.arm(Topic::Cancel, "b", t);
        assert!(a.withdraw(None));
        assert_eq!(Topic::of("all-off"), Some(Topic::AllOff));
        assert_eq!(Topic::of("x"), None);
    }
}
