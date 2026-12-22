// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The assumption the daemon design left open: may a
//! thread outside a virtual world wake a participant with
//! `Monitor::notify_all`?
//!
//! Outcome (2026-11-30, reading `kiseki-time` and this test):
//!
//! * The wake-up is delivered: the waiter becomes runnable and runs at
//!   the world's next scheduling step. Nothing is corrupted.
//! * It is not deterministic: the waiter resumes at whatever virtual
//!   instant the world has reached when the outside thread happens to
//!   run, so the same seed no longer gives the same timestamps.
//! * It has a bookkeeping hazard: a wake-up that lands between a waiter's
//!   registration and its hand-over of the run token (`prepare` and
//!   `block`, which only an outside thread can do: participants run one
//!   at a time) leaves that wait's deadline event behind, and the world's
//!   count of timed waits one too high until the event fires, which
//!   weakens the stall detector meanwhile.
//!
//! So the daemon does not rely on it: a server thread only pushes
//! (`DaemonHandle::submit_text` notifies only when the caller may block on
//! the clock), and the intake polls every 10 ms. This test pins the first
//! two points; the third is a reading of the code (bean ksk-t6c7).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
// One plain thread on purpose: the thing under test is a thread outside
// the world.
#![allow(clippy::disallowed_methods)]

use kiseki_time::{Monitor, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[test]
fn a_notify_from_outside_the_world_is_delivered_at_an_arbitrary_instant() {
    let clock = World::new(1);
    let m = Arc::new(Monitor::new(&clock, false));
    // Another participant keeps the world scheduling (as the simulated
    // devices and the machine's service thread do in a daemon).
    let stop = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (c, stop) = (clock.clone(), stop.clone());
        clock
            .spawn("ticker", move || {
                while !stop.load(Ordering::SeqCst) {
                    c.sleep(Duration::from_millis(1));
                    // Real time on purpose: gives the outside thread the
                    // processor before the virtual deadline is used up.
                    std::thread::sleep(Duration::from_micros(50));
                }
            })
            .unwrap()
    };
    let outside = {
        let m = m.clone();
        std::thread::spawn(move || {
            *m.lock() = true;
            m.notify_all();
        })
    };
    // Ten virtual minutes are 600,000 steps of the ticker, each with a real
    // pause: over a minute, so the outside thread runs long before the
    // deadline, also on a loaded machine. A lost wake-up still fails here
    // before the test runner's own time limit.
    let t0 = clock.now();
    let woke = m.wait_timeout(Duration::from_secs(600), |v| v.then_some(()));
    let at = clock.elapsed(t0);
    assert_eq!(woke, Some(()), "the wake-up was lost");
    assert!(at < Duration::from_secs(600));
    println!("woken from outside the world after {at:?} of virtual time (varies from run to run)");
    outside.join().unwrap();
    stop.store(true, Ordering::SeqCst);
    ticker.join().unwrap();
}
