// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A blocking open (a Unix-socket connect) run on a helper thread, so the
//! thread that asks for it never blocks on the daemon: `connect()` waits
//! for good on a listener that never accepts (a full backlog: a daemon
//! stopped with SIGSTOP, or wedged). The input thread (the stop line) and
//! the main thread (the session) each poll one of these.
//!
//! One attempt runs at a time; a new one starts only once the last has
//! given its result. An attempt that never ends keeps its thread (a
//! daemon thread: it does not hold up the exit).

use kiseki_cli::client::{Fail, Res};
use kiseki_time::Clock;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// A job run off the asking thread, polled for its result.
pub struct Background<T> {
    clock: Clock,
    name: &'static str,
    job: Arc<dyn Fn() -> Res<T> + Send + Sync>,
    running: Option<Receiver<Res<T>>>,
}

impl<T: Send + 'static> Background<T> {
    /// `job` on threads named `name`, timed on `clock`.
    pub fn new(
        clock: &Clock,
        name: &'static str,
        job: impl Fn() -> Res<T> + Send + Sync + 'static,
    ) -> Background<T> {
        Background {
            clock: clock.clone(),
            name,
            job: Arc::new(job),
            running: None,
        }
    }

    /// Start an attempt when none runs; never blocks. `Ok(None)`: it still
    /// runs (ask again later); otherwise its result, and the next call
    /// starts a new attempt.
    pub fn poll(&mut self) -> Res<Option<T>> {
        if self.running.is_none() {
            let (tx, rx) = channel();
            let job = self.job.clone();
            self.clock
                .spawn_daemon(self.name, move || {
                    let _ = tx.send(job());
                })
                .map_err(|e| Fail::failed(format!("{}: {e}", self.name)))?;
            self.running = Some(rx);
        }
        let r = match self.running.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) => return Ok(None),
            Some(Ok(r)) => r.map(Some),
            // Not "no daemon": the stop line says this reason (a
            // daemon that is not there it leaves to the session's line).
            Some(Err(TryRecvError::Disconnected)) | None => Err(Fail::failed(format!(
                "{}: the attempt ended without a result",
                self.name
            ))),
        };
        self.running = None;
        r
    }

    /// An attempt is running.
    pub fn running(&self) -> bool {
        self.running.is_some()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    /// A job that blocks (a `connect()` to a listener that never accepts)
    /// does not block the poller; one attempt runs at a time, and its
    /// result comes once it ends.
    #[test]
    fn a_blocked_job_never_blocks_the_poller() {
        let clock = Clock::real();
        let release = Arc::new(AtomicBool::new(false));
        let starts = Arc::new(AtomicU32::new(0));
        let (r2, s2, c2) = (release.clone(), starts.clone(), clock.clone());
        let mut b = Background::new(&clock, "test-connect", move || {
            s2.fetch_add(1, Ordering::SeqCst);
            for _ in 0..2000 {
                if r2.load(Ordering::SeqCst) {
                    return Ok(7);
                }
                c2.sleep(Duration::from_millis(5));
            }
            Err(Fail::no_daemon("never released"))
        });
        let t0 = clock.now();
        for _ in 0..20 {
            assert_eq!(b.poll().unwrap(), None);
            assert!(b.running());
        }
        assert!(clock.elapsed(t0) < Duration::from_millis(500));
        for _ in 0..400 {
            if starts.load(Ordering::SeqCst) > 0 {
                break;
            }
            clock.sleep(Duration::from_millis(5));
        }
        for _ in 0..20 {
            assert_eq!(b.poll().unwrap(), None);
        }
        assert_eq!(starts.load(Ordering::SeqCst), 1, "one attempt at a time");
        release.store(true, Ordering::SeqCst);
        let mut got = None;
        for _ in 0..400 {
            if let Some(v) = b.poll().unwrap() {
                got = Some(v);
                break;
            }
            clock.sleep(Duration::from_millis(5));
        }
        assert_eq!(got, Some(7));
        assert!(!b.running());
    }

    /// Delta review D3: a job that ended without a result (it panicked)
    /// is returned as an error once, not taken as still running, and the
    /// next poll starts a new attempt.
    #[test]
    fn a_panicked_attempt_is_an_error_and_the_next_poll_tries_again() {
        let clock = Clock::real();
        let starts = Arc::new(AtomicU32::new(0));
        let s2 = starts.clone();
        let mut b: Background<u8> = Background::new(&clock, "test-panic", move || {
            s2.fetch_add(1, Ordering::SeqCst);
            panic!("the helper panicked")
        });
        let mut errs = Vec::new();
        for _ in 0..400 {
            match b.poll() {
                Ok(None) => clock.sleep(Duration::from_millis(5)),
                Ok(Some(v)) => panic!("a panicking job gave {v}"),
                Err(e) => {
                    assert_ne!(e.code, kiseki_cli::client::EXIT_NO_DAEMON);
                    errs.push(e.msg);
                    if errs.len() == 2 {
                        break;
                    }
                }
            }
        }
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(
            errs.iter()
                .all(|e| e == "test-panic: the attempt ended without a result"),
            "{errs:?}"
        );
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failed_attempt_is_returned_and_the_next_poll_tries_again() {
        let clock = Clock::real();
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let mut b: Background<u8> = Background::new(&clock, "test-connect", move || {
            *n2.lock().unwrap() += 1;
            Err(Fail::no_daemon("refused"))
        });
        let mut errs = 0;
        for _ in 0..400 {
            match b.poll() {
                Ok(None) => clock.sleep(Duration::from_millis(5)),
                Ok(Some(v)) => panic!("a failing job gave {v}"),
                Err(e) => {
                    assert_eq!(e.msg, "refused");
                    errs += 1;
                    if errs == 2 {
                        break;
                    }
                }
            }
        }
        assert_eq!(errs, 2);
        assert!(*n.lock().unwrap() >= 2);
    }
}
