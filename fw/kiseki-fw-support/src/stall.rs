// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Liveness cross-checks that need no watchdog (thermal safety, layer 2).
//!
//! The motion interrupt (SysTick) runs fw-core: heater PWM, deadlines and
//! every device-side thermal check. The supervisor task (thread mode)
//! feeds the IWDG. Each one watches the other through a counter the other
//! increments:
//!
//! * the **supervisor** watches the motion-tick counter: no advance for
//!   [`MOTION_STALL_MS`] -> it forces every heater, PWM output and driver pin to
//!   its safe level by register writes, on every period from then on
//!   (the motion code may be wedged with a heater phase on);
//! * the **motion interrupt** watches the supervisor's beat counter: no
//!   advance for [`SUPERVISOR_STALL_MS`] -> fw-core turns every heater off
//!   and latches a fault (the executor is stuck: no host messages, no
//!   IWDG feeds).
//!
//! The decision logic is here (host-testable); the firmware wires it.

/// Motion ticks may stall this long before the supervisor forces the safe
/// levels. PROPOSED.
pub const MOTION_STALL_MS: u32 = 100;
/// The supervisor may stall this long before the motion interrupt turns
/// the heaters off. Its period is 50 ms. PROPOSED.
pub const SUPERVISOR_STALL_MS: u32 = 300;

/// Watches a counter another context increments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallWatch {
    last: u32,
    stalled_ms: u32,
    limit_ms: u32,
}

impl StallWatch {
    /// A watch that trips after `limit_ms` without an advance.
    pub const fn new(start: u32, limit_ms: u32) -> Self {
        Self {
            last: start,
            stalled_ms: 0,
            limit_ms,
        }
    }

    /// Called every `elapsed_ms` with the counter's value: `true` while
    /// the counter has not advanced for at least the limit (stays `true`
    /// until it advances again).
    pub fn check(&mut self, now: u32, elapsed_ms: u32) -> bool {
        if now != self.last {
            self.last = now;
            self.stalled_ms = 0;
            return false;
        }
        self.stalled_ms = self.stalled_ms.saturating_add(elapsed_ms);
        self.stalled_ms >= self.limit_ms
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    #[test]
    fn trips_after_the_limit_and_recovers() {
        let mut w = StallWatch::new(0, MOTION_STALL_MS);
        let mut c = 0u32;
        // Advancing: never trips.
        for _ in 0..100 {
            c += 1000;
            assert!(!w.check(c, 50));
        }
        // Stalled: false at 50 ms, true from 100 ms on, and keeps true.
        assert!(!w.check(c, 50));
        assert!(w.check(c, 50));
        assert!(w.check(c, 50));
        // Wrapping counter still counts as an advance.
        assert!(!w.check(c.wrapping_add(1), 50));
        let mut w = StallWatch::new(u32::MAX, SUPERVISOR_STALL_MS);
        assert!(!w.check(0, 1));
        let mut n = 0;
        while !w.check(0, 1) {
            n += 1;
        }
        assert_eq!(n + 1, SUPERVISOR_STALL_MS);
    }
}
