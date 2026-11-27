// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Health of the machine's supervising threads (`docs/thermal.md`,
//! "Host thread health"): heater duty is only sent while the motion and
//! service threads are alive, and panics in host code become machine
//! faults instead of silent thread deaths.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kiseki_time::Clock;

/// The service thread's heartbeat may be at most this old while a heater
/// is driven (it beats every 20 ms; the device deadline is 2 s). PROPOSED.
pub const SERVICE_BEAT_LIMIT: Duration = Duration::from_secs(1);

/// Liveness of the motion and service threads, shared with them.
pub(crate) struct Health {
    clock: Clock,
    base: Instant,
    /// Service thread: last loop pass, ns since `base`.
    service_beat: AtomicU64,
    /// The thread was started (`false`: tests and tools without threads,
    /// nothing to watch).
    pub service_started: AtomicBool,
    pub service_dead: AtomicBool,
    pub motion_dead: AtomicBool,
}

impl Health {
    pub(crate) fn new(clock: &Clock) -> Self {
        Self {
            clock: clock.clone(),
            base: clock.now(),
            service_beat: AtomicU64::new(0),
            service_started: AtomicBool::new(false),
            service_dead: AtomicBool::new(false),
            motion_dead: AtomicBool::new(false),
        }
    }

    pub(crate) fn clock(&self) -> &Clock {
        &self.clock
    }

    fn ns(&self) -> u64 {
        u64::try_from(
            self.clock
                .now()
                .saturating_duration_since(self.base)
                .as_nanos(),
        )
        .unwrap_or(u64::MAX)
    }

    /// The service thread is alive and looping.
    pub(crate) fn service_beat(&self) {
        self.service_beat.store(self.ns(), Ordering::Relaxed);
    }

    /// `Err(reason)` when a supervising thread died or the service thread's
    /// heartbeat is stale. The motion thread is either parked on its queue,
    /// waiting for the machine lock or holding it: only its death matters
    /// (a motion thread stuck while holding the lock blocks every other
    /// sender, and the device deadline turns the heaters off).
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.motion_dead.load(Ordering::Relaxed) {
            return Err("host motion thread stopped".into());
        }
        if self.service_started.load(Ordering::Relaxed) {
            if self.service_dead.load(Ordering::Relaxed) {
                return Err("host service thread stopped".into());
            }
            let age = self
                .ns()
                .saturating_sub(self.service_beat.load(Ordering::Relaxed));
            if age > SERVICE_BEAT_LIMIT.as_nanos() as u64 {
                return Err(format!(
                    "host service thread not responding ({:.1} s)",
                    age as f64 / 1e9
                ));
            }
        }
        Ok(())
    }
}

/// Sets a thread's dead flag when the thread ends (normally or by
/// unwinding).
pub(crate) struct ExitFlag<'a>(pub &'a AtomicBool);

impl Drop for ExitFlag<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Run `f`; a panic becomes `Err(message)`. The unwinding of a virtual
/// world that ends (shutdown, poisoned) continues.
pub(crate) fn catch<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Ok(r),
        Err(p) => {
            let clock = kiseki_time::current();
            if p.is::<kiseki_time::WorldShutdown>() || clock.world().is_some_and(|w| w.ending()) {
                resume_unwind(p);
            }
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            Err(format!("panicked: {msg}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_or_dead_threads_stop_heat() {
        let clock = kiseki_time::World::new(1);
        let h = Health::new(&clock);
        // Nothing started: nothing to watch.
        assert!(h.check().is_ok());
        h.service_started.store(true, Ordering::Relaxed);
        h.service_beat();
        clock.sleep(Duration::from_millis(900));
        assert!(h.check().is_ok());
        clock.sleep(Duration::from_millis(200));
        assert!(h.check().unwrap_err().contains("not responding"));
        h.service_beat();
        assert!(h.check().is_ok());
        {
            let _f = ExitFlag(&h.service_dead);
        }
        assert!(h.check().unwrap_err().contains("service thread stopped"));
        h.service_dead.store(false, Ordering::Relaxed);
        h.motion_dead.store(true, Ordering::Relaxed);
        assert!(h.check().unwrap_err().contains("motion thread stopped"));
    }

    #[test]
    fn panics_become_errors() {
        let r: Result<(), String> = catch(|| panic!("boom"));
        assert_eq!(r.unwrap_err(), "panicked: boom");
        assert_eq!(catch(|| 3).unwrap(), 3);
    }
}
