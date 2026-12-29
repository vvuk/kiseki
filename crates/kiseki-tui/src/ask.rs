// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The question line (the
//! web page's `ask.svelte.ts` rule): an asking key only arms a question
//! about the target captured then; only `y` acts, and sends to that
//! captured target. `y` is ignored for the first [`GUARD`]; the arming
//! key again changes nothing; any other key withdraws it without acting.
//! It is withdrawn after [`LIFE`], when its target changes or goes, when
//! the session drops and when a stop is sent. One question at a time.
//! Timed by the caller's clock (`kiseki-time`).

use crate::panel::{PanelId, Req};
#[cfg(test)]
use kiseki_api::Call;
use kiseki_api::objects::LevelBy;
use kiseki_cli::editor::Key;
use std::time::{Duration, Instant};

/// `y` is ignored this long after the question opens.
pub const GUARD: Duration = Duration::from_millis(500);

/// The question is withdrawn this long after it opens.
pub const LIFE: Duration = Duration::from_secs(10);

/// What the question is about, captured when it was armed: it is
/// withdrawn when this no longer holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// The job with this id (or name, when it has no id).
    Job(String),
    /// Every heater, by these names.
    Heaters(Vec<String>),
    /// The machine (recover, reconnect, reload, abort, clear the queue,
    /// release the motors): valid while the action is.
    Machine,
    /// A file of the daemon's G-code directory, by name and size: valid
    /// while one of that name and size is listed.
    File {
        /// Its name, exactly as listed.
        name: String,
        /// Its size, bytes.
        size: u64,
    },
    /// The command running (the daemon's `queue_running` line) when
    /// abort was asked: valid while that command runs (review finding 7
    /// of TUI stage 2). Two runs of the same line one after the other
    /// with no state between them cannot be told apart.
    Running(String),
    /// A labelled object of a job: valid while that job runs and the
    /// object is listed and not excluded.
    Object {
        /// The job (its id, else its name).
        job: String,
        /// The object's name, exactly as listed.
        name: String,
    },
    /// What Level Z runs: valid while the config levels by it.
    Level(LevelBy),
    /// A heater by name (a calibration): valid while it is listed.
    Heater(String),
    /// An axis (`x`, `y`) of a resonance measurement: valid while the
    /// action is.
    Axis(String),
    /// A shaper of an axis's last resonance result, by the result's time:
    /// valid while that result is the axis's last and lists the shaper.
    Candidate {
        /// `x` or `y`.
        axis: String,
        /// `zv`, `mzv`, `zvd`.
        shaper: String,
        /// The result's `t_s` (bits, so that a NaN compares equal).
        result: u64,
    },
    /// The eddy calibration session by its id: valid while it is open
    /// (not sweeping).
    Eddy(u64),
    /// The recommended sensitivity of the tap (its bits): valid while the
    /// last measurement recommends it.
    Sensitivity(u64),
    /// The live Z offset (its bits): valid while it is this.
    ZOffset(u64),
}

/// An open question.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The panel it belongs to (drawn on its last rows).
    pub panel: PanelId,
    /// The key that armed it (pressed again: nothing).
    pub key: char,
    /// The question.
    pub text: String,
    /// What `y` does (`cancel the job`).
    pub yes: String,
    /// What any other key does (`keep`).
    pub no: String,
    /// The request `y` sends.
    pub call: Req,
    /// How the request is named in the log.
    pub what: String,
    /// The target captured.
    pub target: Target,
    /// When it opened.
    pub opened: Instant,
}

/// What a key does to an open question.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Nothing: the question stays (the arming key again, or `y` inside
    /// the guard).
    Stay,
    /// `y`: withdrawn, and this is sent.
    Act(Req, String),
    /// Withdrawn, nothing sent.
    Withdraw,
}

impl Question {
    /// A key at `now`. After its life no key is an answer: the
    /// question is withdrawn and nothing acts.
    pub fn key(&self, k: Key, now: Instant) -> Answer {
        if self.expired(now) {
            return Answer::Withdraw;
        }
        match k {
            Key::Char('y') if now < self.opened + GUARD => Answer::Stay,
            Key::Char('y') => Answer::Act(self.call.clone(), self.what.clone()),
            Key::Char(c) if c == self.key => Answer::Stay,
            _ => Answer::Withdraw,
        }
    }

    /// Its time is up at `now`.
    pub fn expired(&self, now: Instant) -> bool {
        now >= self.opened + LIFE
    }

    /// Whole seconds left at `now` (rounded up).
    pub fn left_s(&self, now: Instant) -> u64 {
        let left = (self.opened + LIFE).saturating_duration_since(now);
        left.as_millis().div_ceil(1000) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(at: Instant) -> Question {
        Question {
            panel: PanelId::Job,
            key: 'c',
            text: "Cancel the job cube.gcode?".into(),
            yes: "cancel the job".into(),
            no: "keep".into(),
            call: Req::Call(Call::JobCancel),
            what: "cancel the job".into(),
            target: Target::Job("j1".into()),
            opened: at,
        }
    }

    /// The question line on an injected clock: `y` at 499 ms is ignored, at
    /// 500 ms acts; the arming key again does nothing; any other key
    /// withdraws without acting; the question goes after 10 s.
    #[test]
    fn the_guard_the_life_and_the_keys() {
        let t = kiseki_time::World::new(1).now();
        let ms = |n| t + Duration::from_millis(n);
        let a = q(t);
        assert_eq!(a.key(Key::Char('y'), ms(0)), Answer::Stay);
        assert_eq!(a.key(Key::Char('y'), ms(499)), Answer::Stay);
        assert_eq!(
            a.key(Key::Char('y'), ms(500)),
            Answer::Act(Req::Call(Call::JobCancel), "cancel the job".into())
        );
        assert_eq!(a.key(Key::Char('c'), ms(100)), Answer::Stay);
        assert_eq!(a.key(Key::Char('c'), ms(5000)), Answer::Stay);
        for k in [
            Key::Char('n'),
            Key::Esc,
            Key::Char('x'),
            Key::Char('Y'),
            Key::Enter,
            Key::Tab,
            Key::Char('1'),
            Key::Up,
            Key::Ctrl('c'),
        ] {
            assert_eq!(a.key(k, ms(600)), Answer::Withdraw, "{k:?}");
            assert_eq!(a.key(k, ms(100)), Answer::Withdraw, "{k:?}");
        }
        // After its life no key acts, `y` and the arming key included.
        assert_eq!(
            a.key(Key::Char('y'), ms(9_999)),
            Answer::Act(Req::Call(Call::JobCancel), "cancel the job".into())
        );
        assert_eq!(a.key(Key::Char('y'), ms(10_000)), Answer::Withdraw);
        assert_eq!(a.key(Key::Char('y'), ms(11_000)), Answer::Withdraw);
        assert_eq!(a.key(Key::Char('c'), ms(10_000)), Answer::Withdraw);
        assert!(!a.expired(ms(9_999)));
        assert!(a.expired(ms(10_000)));
        assert_eq!(a.left_s(ms(0)), 10);
        assert_eq!(a.left_s(ms(1_500)), 9);
        assert_eq!(a.left_s(ms(9_999)), 1);
        assert_eq!(a.left_s(ms(12_000)), 0);
    }
}
