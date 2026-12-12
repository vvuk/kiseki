// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Status LED patterns, in steps of [`STEP_MS`] (user decision
//! 2026-12-06). The plain slow blink (1 s on / 1 s off) means normal
//! operation; every other pattern, the fast blink included, means an
//! irregular state. A board whose status LED is a light (`led` with
//! `normal="steady"`) shows [`Pattern::Steady`] in normal operation
//! instead; the irregular patterns are unchanged. Every flash pattern is followed by the same 1 s dark
//! pause, so its frame length varies.

/// Length of one pattern step: the caller's period.
pub const STEP_MS: u64 = 50;

/// Steps from one flash to the next (100 ms on, 100 ms off).
const FLASH: u32 = 4;
/// Steps a flash is lit.
const LIT: u32 = 2;
/// Dark steps after the last flash of a frame (1 s).
const PAUSE: u32 = 20;

/// What the LED shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pattern {
    /// Host connected: 1 s on, 1 s off.
    Normal,
    /// Host connected, on a board whose LED is a light: steady on.
    Steady,
    /// Fault latched: 100 ms on, 100 ms off.
    Fault,
    /// This many 100 ms flashes, then the pause.
    Flashes(u8),
    /// Bench image, host connected: a 300 ms flash, a 100 ms flash 200 ms
    /// later, then the pause.
    Bench,
}

impl Pattern {
    /// No host: two flashes.
    pub const NO_HOST: Self = Self::Flashes(2);
    /// Motion tick overrun guard tripped: three flashes.
    pub const OVERRUN: Self = Self::Flashes(3);
    /// Interrupt priorities wrong: four flashes.
    pub const PRIORITIES: Self = Self::Flashes(4);
    /// A boot check failed: five flashes.
    pub const BOOT_CHECK: Self = Self::Flashes(5);

    /// Frame length in steps.
    fn frame(self) -> u32 {
        match self {
            Self::Normal => 40,
            Self::Steady => 1,
            Self::Fault => FLASH,
            // Up to the end of the last flash, then the pause.
            Self::Flashes(n) => u32::from(n)
                .saturating_mul(FLASH)
                .saturating_sub(FLASH - LIT)
                .saturating_add(PAUSE),
            Self::Bench => 12 + PAUSE,
        }
    }

    /// LED state at `step` of a frame.
    fn on(self, step: u32) -> bool {
        match self {
            Self::Normal => step < 20,
            Self::Steady => true,
            Self::Fault => step < LIT,
            Self::Flashes(n) => step < u32::from(n).saturating_mul(FLASH) && step % FLASH < LIT,
            Self::Bench => matches!(step, 0..=5 | 10 | 11),
        }
    }
}

/// The position in the current pattern.
#[derive(Default)]
pub struct Blinker {
    pattern: Option<Pattern>,
    step: u32,
}

impl Blinker {
    /// LED state for this step of `pattern`; a pattern other than the
    /// previous call's starts at the beginning of its frame.
    pub fn next(&mut self, pattern: Pattern) -> bool {
        if self.pattern != Some(pattern) {
            self.pattern = Some(pattern);
            self.step = 0;
        }
        let on = pattern.on(self.step);
        self.step = self.step.saturating_add(1);
        if self.step >= pattern.frame() {
            self.step = 0;
        }
        on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One character per 50 ms step.
    fn draw(b: &mut Blinker, p: Pattern, steps: usize) -> String {
        (0..steps)
            .map(|_| if b.next(p) { '#' } else { '.' })
            .collect()
    }

    #[test]
    fn frames() {
        let pause = ".".repeat(20);
        let flashes = |n| vec!["##"; n].join("..") + &pause;
        for (p, frame) in [
            (Pattern::Normal, "#".repeat(20) + &pause),
            (Pattern::Steady, "#".into()),
            (Pattern::Fault, "##..".into()),
            (Pattern::NO_HOST, flashes(2)),
            (Pattern::OVERRUN, flashes(3)),
            (Pattern::PRIORITIES, flashes(4)),
            (Pattern::BOOT_CHECK, flashes(5)),
            (Pattern::Bench, "######....##".to_owned() + &pause),
        ] {
            let got = draw(&mut Blinker::default(), p, frame.len() * 2);
            assert_eq!(got, frame.repeat(2), "{p:?}");
        }
    }

    #[test]
    fn steady_is_always_on_and_others_start_fresh() {
        let mut b = Blinker::default();
        assert_eq!(draw(&mut b, Pattern::Steady, 50), "#".repeat(50));
        assert_eq!(draw(&mut b, Pattern::NO_HOST, 4), "##..");
    }

    #[test]
    fn a_new_pattern_starts_its_frame() {
        let mut b = Blinker::default();
        draw(&mut b, Pattern::Normal, 27);
        assert_eq!(draw(&mut b, Pattern::NO_HOST, 8), "##..##..");
        assert_eq!(draw(&mut b, Pattern::Normal, 3), "###");
    }
}
