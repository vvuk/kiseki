// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The question line (docs/proposals/tui-proposal.md section 6.3; the
//! web page's `ask.svelte.ts` rule): an asking key only arms a question
//! about the target captured then; only `y` acts, and sends to that
//! captured target. `y` is ignored for the first [`GUARD`]; the arming
//! key again changes nothing; any other key withdraws it without acting.
//! It is withdrawn after [`LIFE`], when its target changes or goes, when
//! the session drops and when a stop is sent. One question at a time.
//! Timed by the caller's clock (`kiseki-time`).

use crate::panel::PanelId;
use kiseki_api::Call;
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
    /// The machine (recover, reconnect): valid while the action is.
    Machine,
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
    pub call: Call,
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
    Act(Call, String),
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
            call: Call::JobCancel,
            what: "cancel the job".into(),
            target: Target::Job("j1".into()),
            opened: at,
        }
    }

    /// Section 6.3 on an injected clock: `y` at 499 ms is ignored, at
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
            Answer::Act(Call::JobCancel, "cancel the job".into())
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
            Answer::Act(Call::JobCancel, "cancel the job".into())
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
