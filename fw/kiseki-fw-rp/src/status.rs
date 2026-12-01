// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supervisor: hardware watchdog feed, status LED, reset cause.
//!
//! The watchdog (`board::WATCHDOG`, default on; embassy-rp's driver of the
//! RP2040 watchdog, datasheet section 4.7) is fed every [`PERIOD_MS`] by
//! this task only while the motion interrupt keeps ticking, so a stuck
//! executor or a stopped motion tick resets the chip within
//! [`WATCHDOG_TIMEOUT_MS`]. There is no power output to make safe on a
//! probe-only device; a reset ends the session and the host sees the
//! device vanish (its triggered stops then fault by keepalive on the
//! device that owns the motors, `docs/triggered-stops.md`).
//!
//! LED: off before USB is configured, slow blink (1 Hz) with no host
//! session, on with a session, fast blink (5 Hz) with a fault latched.

use crate::motion::MOTION_TICKS;
use core::sync::atomic::Ordering;
use embassy_rp::watchdog::{ResetReason, Watchdog};
use embassy_time::{Duration, Timer};
use kiseki_proto::ResetCause;

/// Supervisor period.
pub const PERIOD_MS: u64 = 50;

/// Watchdog timeout (the STM32 IWDG's). PROPOSED.
pub const WATCHDOG_TIMEOUT_MS: u32 = 500;

/// The reset cause of this boot, from the watchdog's reason register: a
/// watchdog reset, a forced (software) reset, or otherwise power-on or
/// the RUN pin (the RP2040 does not tell those apart here).
pub fn reset_cause(wd: &Watchdog) -> ResetCause {
    let mut c = ResetCause::default();
    match wd.reset_reason() {
        Some(ResetReason::TimedOut) => c.independent_watchdog = true,
        Some(ResetReason::Forced) => c.software = true,
        None => c.power = true,
    }
    c
}

/// The supervisor loop (never returns).
pub async fn run(mut wd: Watchdog, watchdog: bool, mut led: Option<crate::Led>) -> ! {
    let timeout = Duration::from_millis(u64::from(WATCHDOG_TIMEOUT_MS));
    if watchdog {
        wd.pause_on_debug(true);
        wd.start(timeout);
    }
    let mut last = MOTION_TICKS.load(Ordering::Relaxed);
    let mut n: u32 = 0;
    loop {
        Timer::after_millis(PERIOD_MS).await;
        n = n.wrapping_add(1);
        let ticks = MOTION_TICKS.load(Ordering::Relaxed);
        if watchdog && ticks != last {
            wd.feed(timeout);
        }
        last = ticks;
        if let Some(led) = led.as_mut() {
            let faulted = crate::motion::with_link(|l| l.ctx.fault().is_some()).unwrap_or(false);
            let on = if faulted {
                n.is_multiple_of(2)
            } else if crate::usb_link::session_open() {
                true
            } else {
                (n / 10).is_multiple_of(2)
            };
            led.set(on);
        }
    }
}
