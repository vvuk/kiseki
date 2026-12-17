// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When a USB CDC-ACM link ends the host session (the RP2040 image's
//! `usb_link.rs`, `docs/rp2040.md` "Host loss").
//!
//! The session ends (the caller runs fw-core's host-loss path) when:
//! * the host configures the device ([`UsbSession::configured`]: a new
//!   session starts; nothing of an older one survives);
//! * DTR changes (the host opens or closes the port);
//! * the bus was suspended since the session started (a pulled cable on a
//!   board powered from elsewhere: the idle bus reads as a suspend, there is
//!   no VBUS sensing), or the host suspended it;
//! * an endpoint read fails (a bus reset disabled the endpoints:
//!   [`UsbSession::disconnected`]).
//!
//! A resume does nothing: the session ended at the suspend and stays
//! ended; the host starts again (its next requests meet a device whose
//! motion is halted and heaters are off).
//!
//! The USB stack reports a suspend in its own callback, away from the
//! receive loop, so the callback only counts suspends ([`SuspendCount`])
//! and wakes the loop; the loop compares the count with the one it last
//! saw. A suspend seen before the device is configured, or already
//! counted when a new session starts, belongs to the old state and does
//! not end the new session.

use core::sync::atomic::{AtomicU32, Ordering};

/// Suspends seen since boot, written by the USB stack's callback (one
/// writer, so a load and a store, no read-modify-write: the M0+ has no
/// atomic add).
pub struct SuspendCount(AtomicU32);

impl SuspendCount {
    /// Zero.
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    /// One more suspend (the only writer).
    pub fn bump(&self) {
        let n = self.0.load(Ordering::Relaxed);
        self.0.store(n.wrapping_add(1), Ordering::Relaxed);
    }

    /// Suspends so far.
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }
}

impl Default for SuspendCount {
    fn default() -> Self {
        Self::new()
    }
}

/// The receive loop's view of the host session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbSession {
    /// DTR as last seen.
    dtr: bool,
    /// The suspend count the current session started with.
    suspends: u32,
}

impl UsbSession {
    /// Before the first configuration: DTR low, no suspend seen.
    pub const fn new() -> Self {
        Self {
            dtr: false,
            suspends: 0,
        }
    }

    /// The host configured the device: a new session starts (the caller
    /// ends the old one). Suspends counted so far belong to before it.
    pub fn configured(&mut self, suspends: u32) {
        self.suspends = suspends;
    }

    /// The line changed or a suspend was reported: whether the session
    /// ended (DTR changed, or a suspend came since the session started).
    /// Either way the new values are taken in, so one event ends the
    /// session once.
    pub fn changed(&mut self, dtr: bool, suspends: u32) -> bool {
        let ended = dtr != self.dtr || suspends != self.suspends;
        self.dtr = dtr;
        self.suspends = suspends;
        ended
    }

    /// An endpoint read failed (bus reset or unplug seen at the
    /// endpoint): the session ends and the port counts as closed.
    pub fn disconnected(&mut self) {
        self.dtr = false;
    }

    /// Whether the host has the port open (DTR up).
    pub fn dtr(&self) -> bool {
        self.dtr
    }
}

impl Default for UsbSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session as the link runs it: configured, DTR up.
    fn open(count: &SuspendCount) -> UsbSession {
        let mut s = UsbSession::new();
        s.configured(count.get());
        assert!(s.changed(true, count.get()), "DTR up starts the session");
        s
    }

    #[test]
    fn suspend_ends_an_open_session_once() {
        let count = SuspendCount::new();
        let mut s = open(&count);
        count.bump();
        assert!(s.changed(s.dtr(), count.get()));
        // The same suspend seen again (a second wake, a line change
        // event with DTR unchanged) does not end it twice.
        assert!(!s.changed(true, count.get()));
        assert!(s.dtr(), "a suspend does not close the port");
    }

    #[test]
    fn repeated_suspends_before_the_loop_runs_end_it_once() {
        let count = SuspendCount::new();
        let mut s = open(&count);
        count.bump();
        count.bump();
        count.bump();
        assert!(s.changed(true, count.get()));
        assert!(!s.changed(true, count.get()));
    }

    #[test]
    fn resume_does_not_restart_or_end_anything() {
        // A resume is no event of its own: the count stays, DTR stays.
        let count = SuspendCount::new();
        let mut s = open(&count);
        count.bump();
        assert!(s.changed(true, count.get()), "ended at the suspend");
        // Resume: the host goes on with DTR up; no further session end.
        assert!(!s.changed(true, count.get()));
        // A second suspend later in the same (host-side) port session
        // ends it again.
        count.bump();
        assert!(s.changed(true, count.get()));
    }

    #[test]
    fn suspend_before_configuration_does_not_end_the_new_session() {
        let count = SuspendCount::new();
        let mut s = UsbSession::new();
        // Idle bus before enumeration, and again between enumerations.
        count.bump();
        count.bump();
        s.configured(count.get());
        assert!(
            !s.changed(false, count.get()),
            "stale suspends belong to before the session"
        );
        assert!(s.changed(true, count.get()), "DTR up still counts");
    }

    #[test]
    fn suspend_with_the_port_closed_is_harmless() {
        // Configured, DTR never raised: a suspend still reports a change
        // (the caller's host-loss path is idempotent), and the next DTR
        // rise is seen.
        let count = SuspendCount::new();
        let mut s = UsbSession::new();
        s.configured(count.get());
        count.bump();
        assert!(s.changed(false, count.get()));
        assert!(!s.dtr());
        assert!(s.changed(true, count.get()));
    }

    #[test]
    fn unplug_then_replug_suspend_and_reset() {
        // Unplug: the idle bus is a suspend. Re-plug: a bus reset fails the
        // endpoint read, then a configuration starts the next session.
        let count = SuspendCount::new();
        let mut s = open(&count);
        count.bump();
        assert!(
            s.changed(true, count.get()),
            "unplug ends it at the suspend"
        );
        s.disconnected();
        assert!(!s.dtr());
        // The host may suspend the bus again during enumeration.
        count.bump();
        s.configured(count.get());
        assert!(!s.changed(false, count.get()));
        assert!(s.changed(true, count.get()), "the new host opens the port");
    }

    #[test]
    fn dtr_changes_still_end_the_session() {
        let count = SuspendCount::new();
        let mut s = open(&count);
        assert!(s.changed(false, count.get()), "port closed");
        assert!(!s.changed(false, count.get()));
        assert!(s.changed(true, count.get()), "port opened again");
    }

    #[test]
    fn dtr_change_and_suspend_together_end_it_once() {
        let count = SuspendCount::new();
        let mut s = open(&count);
        count.bump();
        assert!(s.changed(false, count.get()));
        assert!(!s.changed(false, count.get()));
    }

    #[test]
    fn suspend_count_wraps() {
        let count = SuspendCount(AtomicU32::new(u32::MAX));
        let mut s = UsbSession::new();
        s.configured(count.get());
        count.bump();
        assert_eq!(count.get(), 0);
        assert!(s.changed(false, count.get()));
    }
}
