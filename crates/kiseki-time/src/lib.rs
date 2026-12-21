// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Time and blocking for the Kiseki host.
//!
//! Every host-side timestamp, sleep, timeout and blocking wait goes through
//! a [`Clock`]. A clock is either **real** (`std::time::Instant`, real
//! sleeps, real condition variables: exactly the behaviour without this
//! crate) or **virtual**: a handle to a [`World`], a deterministic
//! discrete-event scheduler shared by everything in one simulated printer.
//!
//! # The virtual world
//!
//! * Host threads stay real OS threads, but only one participant of a
//!   world runs at a time. A thread gives up the run token only when it
//!   blocks through this crate ([`Clock::sleep`], [`Monitor::wait_until`],
//!   [`Joiner::join`]). The next runner is chosen deterministically: the
//!   threads that became runnable, in the order they did (FIFO); when none
//!   is runnable, the earliest pending event in the total order (virtual
//!   time, insertion sequence) runs and virtual time jumps to it.
//! * Events are thread wake-ups (sleep or wait deadlines) and callbacks
//!   ([`World::schedule`]): simulated devices and in-memory link deliveries
//!   are callbacks, not threads. Callbacks run on whichever thread is
//!   dispatching and must not block.
//! * Because only one participant ever runs and every choice of who runs
//!   next depends only on the world's own state, the same inputs give the
//!   same interleaving and the same virtual timestamps on every run,
//!   whatever the OS scheduler does ([`World::set_perturbation`] injects
//!   random real yields and sleeps at every hand-off to show it).
//! * Virtual time never waits for real time: when every thread is blocked
//!   it jumps to the next event.
//!
//! Rules for code running in a world: block only through this crate; never
//! hold a `std` mutex that another participant takes while blocking; spawn
//! threads with [`Clock::spawn`] ([`Clock::spawn_daemon`] for periodic
//! housekeeping, which does not count for liveness).
//!
//! A world fails fast instead of hanging; every participant then panics
//! with a message listing each live thread, its wait and source location:
//! * deadlock: every non-daemon participant blocked without a deadline, at
//!   once when nothing is scheduled, else after the stall limit
//!   ([`STALL_LIMIT`], [`World::set_stall_limit`]) of only callbacks and
//!   daemon wake-ups;
//! * an optional virtual-time budget ([`World::set_time_budget`]);
//! * a panicking scheduled callback (the world is poisoned);
//! * the real-time watchdog: one participant held the run token for
//!   [`WATCHDOG`] of real time ([`World::set_watchdog`]).
//!
//! When the thread that created a world ends, or on [`World::shutdown`],
//! pending events are dropped and the other participants unwind silently.
//! A destructor that runs during such an unwind may wait again, and a
//! panic from a cleanup block cannot unwind: it would abort the process.
//! Its waits therefore end at once, a wait on a condition like a timeout,
//! so the destructor runs to its end and the unwind under it goes on. A
//! timed wait still moves virtual time to its deadline, so that a loop
//! waiting for a time to pass ends.
//!
//! There is no global state: each world is its own value, so tests running
//! in parallel in one process each have their own.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
// This crate is the real-time implementation: the only place allowed to
// read the system clock and sleep.
#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Default virtual time a world may run with every non-daemon participant
/// blocked without a deadline (only callbacks and daemon wake-ups
/// running) before it is declared deadlocked ([`World::set_stall_limit`]).
pub const STALL_LIMIT: Duration = Duration::from_secs(60);

/// Default real time one participant may hold the run token without
/// blocking through this crate before the world fails
/// ([`World::set_watchdog`]).
pub const WATCHDOG: Duration = Duration::from_secs(30);

/// Lock, recovering the data of a poisoned lock.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A time source and blocking context: real time or a virtual [`World`].
/// Cheap to clone; the default is real time.
#[derive(Clone, Default)]
pub struct Clock {
    world: Option<Arc<World>>,
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.world {
            None => f.write_str("Clock::Real"),
            Some(w) => write!(f, "Clock::Virtual({})", w.id),
        }
    }
}

impl Clock {
    /// Real time.
    pub fn real() -> Self {
        Self { world: None }
    }

    /// Whether this is a virtual clock.
    pub fn is_virtual(&self) -> bool {
        self.world.is_some()
    }

    /// The virtual world, if any.
    pub fn world(&self) -> Option<&Arc<World>> {
        self.world.as_ref()
    }

    /// Whether two clocks are the same time source.
    pub fn same(&self, other: &Clock) -> bool {
        match (&self.world, &other.world) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Now.
    pub fn now(&self) -> Instant {
        match &self.world {
            None => Instant::now(),
            Some(w) => w.now(),
        }
    }

    /// Time since `t` (zero if `t` is in the future).
    pub fn elapsed(&self, t: Instant) -> Duration {
        self.now().saturating_duration_since(t)
    }

    /// Whether the calling thread may block on this clock: always for
    /// real time; for a virtual clock, when it is a participant.
    pub fn can_block(&self) -> bool {
        self.world.as_ref().is_none_or(|w| w.joined())
    }

    /// Sleep for `d`.
    #[track_caller]
    pub fn sleep(&self, d: Duration) {
        match &self.world {
            None => std::thread::sleep(d),
            Some(w) => {
                let t = w.now_ns().saturating_add(dur_ns(d));
                w.sleep_ns(t, Location::caller());
            }
        }
    }

    /// Sleep until `t` (returns at once if it passed; a virtual clock still
    /// lets other runnable participants go first).
    #[track_caller]
    pub fn sleep_until(&self, t: Instant) {
        match &self.world {
            None => {
                let now = Instant::now();
                if t > now {
                    std::thread::sleep(t - now);
                }
            }
            Some(w) => w.sleep_ns(w.ns_of(t), Location::caller()),
        }
    }

    /// Spawn a thread that takes part in this clock's world (virtual) or
    /// a plain thread (real).
    pub fn spawn<F, T>(&self, name: impl Into<String>, f: F) -> std::io::Result<Joiner<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.spawn_as(name.into(), false, f)
    }

    /// [`Clock::spawn`] for background housekeeping (periodic service
    /// loops, link pollers): a daemon participant does not count for
    /// liveness, so a world whose other participants are all blocked
    /// without a deadline is deadlocked even while daemons keep ticking.
    pub fn spawn_daemon<F, T>(&self, name: impl Into<String>, f: F) -> std::io::Result<Joiner<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.spawn_as(name.into(), true, f)
    }

    fn spawn_as<F, T>(&self, name: String, daemon: bool, f: F) -> std::io::Result<Joiner<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let b = std::thread::Builder::new().name(name.clone());
        match &self.world {
            None => Ok(Joiner::Real(b.spawn(f)?)),
            Some(w) => {
                let (handle, done) = w.spawn_via(self, name, daemon, f, |body| b.spawn(body))?;
                Ok(Joiner::Virtual { handle, done })
            }
        }
    }

    /// [`Clock::spawn`] inside a `std::thread::scope`. In a virtual world
    /// call [`ScopedJoiner::join`] before the scope ends (the scope's own
    /// implicit join would block the world).
    pub fn spawn_scoped<'scope, 'env, F, T>(
        &self,
        scope: &'scope std::thread::Scope<'scope, 'env>,
        name: impl Into<String>,
        f: F,
    ) -> std::io::Result<ScopedJoiner<'scope, T>>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        let name = name.into();
        let b = std::thread::Builder::new().name(name.clone());
        match &self.world {
            None => Ok(ScopedJoiner {
                handle: b.spawn_scoped(scope, f)?,
                done: None,
            }),
            Some(w) => {
                let (handle, done) =
                    w.spawn_via(self, name, false, f, |body| b.spawn_scoped(scope, body))?;
                Ok(ScopedJoiner {
                    handle,
                    done: Some(done),
                })
            }
        }
    }

    /// Virtual clock only (`None` on a real one): hold the world to at
    /// most `speed` times real time, so a simulation can be watched live
    /// (`speed` 1: real time). A daemon participant wakes every `step` of
    /// virtual time and, when virtual time ran ahead of real time times
    /// `speed`, sleeps in real time while it holds the run token (nothing
    /// else in the world runs meanwhile, so the interleaving and every
    /// virtual timestamp stay exactly those of an unpaced run with the
    /// same daemon). It never speeds a world up. Ends when `stop` is set.
    pub fn pace(
        &self,
        speed: f64,
        step: Duration,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> Option<std::io::Result<Joiner<()>>> {
        self.world.as_ref()?;
        let c = self.clone();
        let speed = if speed.is_finite() && speed > 0.0 {
            speed
        } else {
            1.0
        };
        let step = step.max(Duration::from_micros(100));
        Some(self.spawn_daemon("kiseki-pace", move || {
            let (r0, v0) = (Instant::now(), c.now());
            while !stop.load(Ordering::Relaxed) {
                c.sleep(step);
                let v = c.now().saturating_duration_since(v0).as_secs_f64();
                let target = r0 + Duration::from_secs_f64(v / speed);
                let now = Instant::now();
                if target > now {
                    // Bounded well below the watchdog.
                    std::thread::sleep((target - now).min(Duration::from_secs(5)));
                }
            }
        }))
    }

    /// A 64-bit random number: from the system (real), or from the world's
    /// seeded generator (virtual, deterministic).
    pub fn random_u64(&self) -> u64 {
        match &self.world {
            None => {
                use std::hash::{BuildHasher, Hasher};
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_u128(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_nanos()),
                );
                h.finish()
            }
            Some(w) => {
                let mut st = lock(&w.st);
                splitmix(&mut st.rng)
            }
        }
    }
}

/// The clock of the virtual world the calling thread most recently joined
/// (as its creator or as a thread spawned in it) and that still exists;
/// real time otherwise. A convenience for tests and front ends that do not
/// hold a clock; library code takes its clock from its links. Take it
/// once, on a participant thread, and use that handle explicitly: there
/// are deliberately no ambient `now`/`sleep` functions, whose silent
/// real-time fallback on a stray thread would mix real and virtual time.
pub fn current() -> Clock {
    let w = CURRENT.with(|c| c.borrow().0.iter().rev().find_map(|(_, _, w)| w.upgrade()));
    Clock { world: w }
}

/// A joinable thread started by [`Clock::spawn`].
#[derive(Debug)]
pub enum Joiner<T> {
    /// A plain thread.
    Real(JoinHandle<T>),
    /// A participant of a virtual world.
    Virtual {
        /// The OS thread.
        handle: JoinHandle<T>,
        /// Set when the participant left the world.
        done: Arc<Monitor<bool>>,
    },
}

impl<T> Joiner<T> {
    /// Wait for the thread (a virtual participant lets the world run
    /// meanwhile).
    #[track_caller]
    pub fn join(self) -> std::thread::Result<T> {
        match self {
            Joiner::Real(h) => h.join(),
            Joiner::Virtual { handle, done } => {
                done.wait_as("join", None, |d| d.then_some(()));
                handle.join()
            }
        }
    }

    /// Whether the thread has finished.
    pub fn is_finished(&self) -> bool {
        match self {
            Joiner::Real(h) => h.is_finished(),
            Joiner::Virtual { done, .. } => *done.lock(),
        }
    }
}

/// A joinable scoped thread started by [`Clock::spawn_scoped`].
#[derive(Debug)]
pub struct ScopedJoiner<'scope, T> {
    handle: std::thread::ScopedJoinHandle<'scope, T>,
    done: Option<Arc<Monitor<bool>>>,
}

impl<T> ScopedJoiner<'_, T> {
    /// Wait for the thread (a virtual participant lets the world run
    /// meanwhile).
    #[track_caller]
    pub fn join(self) -> std::thread::Result<T> {
        if let Some(d) = &self.done {
            d.wait_as("join", None, |d| d.then_some(()));
        }
        self.handle.join()
    }
}

/// Data behind a mutex plus a condition to wait on, under a [`Clock`]: the
/// one blocking primitive host code uses between threads.
pub struct Monitor<T> {
    clock: Clock,
    data: Mutex<T>,
    cv: Condvar,
    /// Virtual waiters: (participant, wait generation).
    waiters: Mutex<Vec<(usize, u64)>>,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Monitor<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Monitor").field("data", &self.data).finish()
    }
}

impl<T> Monitor<T> {
    /// New monitor holding `v`.
    pub fn new(clock: &Clock, v: T) -> Self {
        Self {
            clock: clock.clone(),
            data: Mutex::new(v),
            cv: Condvar::new(),
            waiters: Mutex::new(Vec::new()),
        }
    }

    /// The clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Lock the data (a poisoned lock is recovered). Never block on the
    /// clock while holding the guard.
    pub fn lock(&self) -> MutexGuard<'_, T> {
        lock(&self.data)
    }

    /// Wake every waiter (they re-check their condition).
    pub fn notify_all(&self) {
        match &self.clock.world {
            None => self.cv.notify_all(),
            Some(w) => {
                let ws: Vec<(usize, u64)> = std::mem::take(&mut *lock(&self.waiters));
                if !ws.is_empty() {
                    let mut st = lock(&w.st);
                    for (t, g) in ws {
                        st.wake(t, g);
                    }
                }
            }
        }
    }

    /// Wait until `f` returns `Some` (it is called with the lock held,
    /// first at once and again after every wake-up) or until `deadline`
    /// (`None`: no deadline). Returns `None` on timeout.
    #[track_caller]
    pub fn wait_until<R>(
        &self,
        deadline: Option<Instant>,
        f: impl FnMut(&mut T) -> Option<R>,
    ) -> Option<R> {
        self.wait_as("Monitor::wait_until", deadline, f)
    }

    #[track_caller]
    fn wait_as<R>(
        &self,
        what: &'static str,
        deadline: Option<Instant>,
        mut f: impl FnMut(&mut T) -> Option<R>,
    ) -> Option<R> {
        match &self.clock.world {
            None => {
                let mut g = self.lock();
                loop {
                    if let Some(r) = f(&mut g) {
                        return Some(r);
                    }
                    match deadline {
                        None => g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner()),
                        Some(d) => {
                            let now = Instant::now();
                            if now >= d {
                                return None;
                            }
                            g = self
                                .cv
                                .wait_timeout(g, d - now)
                                .unwrap_or_else(|e| e.into_inner())
                                .0;
                        }
                    }
                }
            }
            Some(w) => {
                let dl = deadline.map(|d| w.ns_of(d));
                let site = Location::caller();
                loop {
                    if let Some(r) = f(&mut self.lock()) {
                        return Some(r);
                    }
                    if dl.is_some_and(|d| d <= w.now_ns()) {
                        return None;
                    }
                    let Ok(tid) = w.current() else {
                        // Unwinding in an ended world and out of it: the
                        // wait is over, with its time passed (as in
                        // `World::sleep_ns`).
                        if let Some(d) = dl {
                            w.now.fetch_max(d, Ordering::AcqRel);
                        }
                        return None;
                    };
                    let generation = w.prepare(
                        tid,
                        Wait {
                            what,
                            site,
                            deadline: dl,
                        },
                    );
                    {
                        let mut ws = lock(&self.waiters);
                        if ws.len() > 32 {
                            let st = lock(&w.st);
                            ws.retain(|&(t, g)| st.is_waiting(t, g));
                        }
                        ws.push((tid, generation));
                    }
                    if w.block(tid, generation, dl) == Woke::Ended {
                        // The world ended under a destructor: the wait is
                        // over, like a timeout, and must not loop (nothing
                        // will ever wake it or move virtual time on).
                        return None;
                    }
                }
            }
        }
    }

    /// [`Monitor::wait_until`] with a timeout from now.
    #[track_caller]
    pub fn wait_timeout<R>(
        &self,
        timeout: Duration,
        f: impl FnMut(&mut T) -> Option<R>,
    ) -> Option<R> {
        let d = self.clock.now().checked_add(timeout);
        self.wait_until(d, f)
    }
}

/// A mutex whose waiters block through a [`Clock`]: use it for data a
/// thread keeps locked while it blocks on the clock (a virtual participant
/// blocked on a plain `std` mutex would stall the whole world).
///
/// Not fair among [`Lock::lock`] callers (a thread that releases and locks
/// again at once may win over a waiter), but [`Lock::lock_urgent`] callers
/// go first: while one waits, `lock` and `try_lock` callers hold back, so
/// an urgent waiter gets the lock when the current holder releases it.
///
/// A caller whose world ends while it is already unwinding (a lock taken
/// from a destructor) does not wait for the ordering: it takes the data
/// as soon as the holder releases it. A destructor must therefore not
/// lock what a frame under it on the same thread already holds; such a
/// wait never ends.
pub struct Lock<T> {
    held: Monitor<LockState>,
    data: Mutex<T>,
}

#[derive(Debug, Default)]
struct LockState {
    held: bool,
    /// [`Lock::lock_urgent`] callers waiting.
    urgent: usize,
    /// When the current holder took the lock.
    since: Option<Instant>,
    /// The longest hold so far, and the caller that held it.
    longest: Duration,
    longest_at: Option<&'static std::panic::Location<'static>>,
    /// The caller of the current hold.
    at: Option<&'static std::panic::Location<'static>>,
}

impl<T> Lock<T> {
    /// New lock holding `v`.
    pub fn new(clock: &Clock, v: T) -> Self {
        Self {
            held: Monitor::new(clock, LockState::default()),
            data: Mutex::new(v),
        }
    }

    /// Lock, waiting as long as needed (behind any urgent waiter).
    #[track_caller]
    pub fn lock(&self) -> LockGuard<'_, T> {
        let at = std::panic::Location::caller();
        let now = self.held.clock().clone();
        self.held.wait_as("Lock::lock", None, |h| {
            (!h.held && h.urgent == 0).then(|| {
                h.held = true;
                h.since = Some(now.now());
                h.at = Some(at);
            })
        });
        LockGuard {
            lock: self,
            g: Some(lock(&self.data)),
        }
    }

    /// Lock ahead of every [`Lock::lock`] caller: from this call on, no
    /// other caller takes the lock before this one has had it (urgent
    /// callers among themselves are unordered). For an emergency path that
    /// must not be starved by a thread that keeps re-locking.
    #[track_caller]
    pub fn lock_urgent(&self) -> LockGuard<'_, T> {
        /// Takes the waiter count back down unless the wait took the lock
        /// (and with it the count), so ordinary lockers are not shut out
        /// for good when the wait unwinds or ends in a world that is over.
        /// Only counts; they re-check at the next release.
        struct Waiting<'a>(&'a Monitor<LockState>, bool);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                if !self.1 {
                    self.0.lock().urgent -= 1;
                }
            }
        }
        let at = std::panic::Location::caller();
        let now = self.held.clock().clone();
        self.held.lock().urgent += 1;
        let mut waiting = Waiting(&self.held, false);
        let got = self.held.wait_as("Lock::lock_urgent", None, |h| {
            (!h.held).then(|| {
                h.held = true;
                h.urgent -= 1;
                h.since = Some(now.now());
                h.at = Some(at);
            })
        });
        // Only the closure above takes the count down with the lock; a
        // wait that ended in a world that is over did not run it.
        waiting.1 = got.is_some();
        LockGuard {
            lock: self,
            g: Some(lock(&self.data)),
        }
    }

    /// Lock if free (and no urgent caller waits).
    #[track_caller]
    pub fn try_lock(&self) -> Option<LockGuard<'_, T>> {
        {
            let mut h = self.held.lock();
            if h.held || h.urgent > 0 {
                return None;
            }
            h.held = true;
            h.since = Some(self.held.clock().now());
            h.at = Some(std::panic::Location::caller());
        }
        Some(LockGuard {
            lock: self,
            g: Some(lock(&self.data)),
        })
    }

    /// The longest time any caller has held this lock so far (on its
    /// clock: virtual time in a world), and where it was taken. A
    /// diagnostic: bounds how long an urgent caller may have waited.
    pub fn longest_hold(&self) -> (Duration, Option<&'static std::panic::Location<'static>>) {
        let h = self.held.lock();
        (h.longest, h.longest_at)
    }
}

/// Guard of a [`Lock`].
pub struct LockGuard<'a, T> {
    lock: &'a Lock<T>,
    g: Option<MutexGuard<'a, T>>,
}

impl<T> std::ops::Deref for LockGuard<'_, T> {
    type Target = T;
    #[allow(clippy::unwrap_used)]
    fn deref(&self) -> &T {
        // Always `Some` until drop.
        self.g.as_ref().unwrap()
    }
}

impl<T> std::ops::DerefMut for LockGuard<'_, T> {
    #[allow(clippy::unwrap_used)]
    fn deref_mut(&mut self) -> &mut T {
        self.g.as_mut().unwrap()
    }
}

impl<T> Drop for LockGuard<'_, T> {
    fn drop(&mut self) {
        drop(self.g.take());
        {
            let mut h = self.lock.held.lock();
            h.held = false;
            if let Some(t) = h.since.take() {
                let d = self.lock.held.clock().elapsed(t);
                if d > h.longest {
                    h.longest = d;
                    h.longest_at = h.at;
                }
            }
        }
        self.lock.held.notify_all();
    }
}

fn dur_ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

fn splitmix(s: &mut u64) -> u64 {
    *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

// ------------------------------------------------------------------ world

type Callback = Box<dyn FnOnce() + Send>;

enum Event {
    Wake(usize, u64),
    Call(Callback),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThState {
    Running,
    Runnable,
    Blocked,
    Exited,
}

#[derive(Default)]
struct Park {
    go: Mutex<bool>,
    cv: Condvar,
}

impl Park {
    fn give(&self) {
        *lock(&self.go) = true;
        self.cv.notify_one();
    }
    fn take(&self) {
        let mut g = lock(&self.go);
        while !*g {
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        *g = false;
    }
}

/// What a blocked participant waits on (diagnostics).
#[derive(Clone, Copy)]
struct Wait {
    what: &'static str,
    site: &'static Location<'static>,
    deadline: Option<u64>,
}

struct Thread {
    state: ThState,
    generation: u64,
    park: Arc<Park>,
    name: String,
    /// Background housekeeping: does not count for liveness.
    daemon: bool,
    wait: Option<Wait>,
    /// Key of this thread's pending deadline event, if any.
    wake_key: Option<(u64, u64)>,
}

impl Thread {
    fn new(name: String, state: ThState, daemon: bool) -> Self {
        Self {
            state,
            generation: 0,
            park: Arc::default(),
            name,
            daemon,
            wait: None,
            wake_key: None,
        }
    }
}

struct State {
    seq: u64,
    events: BTreeMap<(u64, u64), Event>,
    threads: Vec<Thread>,
    runnable: VecDeque<usize>,
    live: usize,
    /// Pending deadline events of non-daemon participants.
    timed: usize,
    rng: u64,
    stall_since: Option<u64>,
    stall_limit: u64,
    budget: Option<u64>,
    watchdog: Option<Duration>,
    /// Bumped at every scheduling step (the watchdog's progress signal).
    steps: u64,
    /// Participant holding the run token (`None`: a callback or nobody).
    holder: Option<usize>,
    poisoned: Option<String>,
    /// Shut down: participants unwind silently.
    shutdown: bool,
    perturb: Option<u64>,
}

impl State {
    fn wake(&mut self, t: usize, g: u64) {
        if let Some(th) = self.threads.get_mut(t)
            && th.state == ThState::Blocked
            && th.generation == g
        {
            th.state = ThState::Runnable;
            // The wait is over: its deadline event is dead, drop it.
            if let Some(k) = th.wake_key.take() {
                self.events.remove(&k);
                if !th.daemon {
                    self.timed -= 1;
                }
            }
            self.runnable.push_back(t);
        }
    }

    fn is_waiting(&self, t: usize, g: u64) -> bool {
        self.threads
            .get(t)
            .is_some_and(|th| th.state == ThState::Blocked && th.generation == g)
    }

    fn insert(&mut self, at: u64, ev: Event) -> (u64, u64) {
        self.seq += 1;
        let key = (at, self.seq);
        self.events.insert(key, ev);
        key
    }

    fn insert_wake(&mut self, t: usize, g: u64, at: u64) {
        let key = self.insert(at, Event::Wake(t, g));
        let th = &mut self.threads[t];
        th.wake_key = Some(key);
        if !th.daemon {
            self.timed += 1;
        }
    }

    fn poison(&mut self, msg: String) {
        if self.poisoned.is_none() {
            self.poisoned = Some(msg);
        }
    }

    fn parks(&self) -> Vec<Arc<Park>> {
        self.threads.iter().map(|t| t.park.clone()).collect()
    }

    /// Every live participant and what it is doing.
    fn describe(&self, now: u64) -> String {
        let secs = |ns: u64| ns as f64 * 1e-9;
        let mut out = format!("at {:.6} s virtual; participants:", secs(now));
        for th in self.threads.iter().filter(|t| t.state != ThState::Exited) {
            out.push_str(&format!(
                "\n  `{}`{}: ",
                th.name,
                if th.daemon { " (daemon)" } else { "" }
            ));
            match (th.state, th.wait) {
                (ThState::Blocked, Some(w)) => {
                    out.push_str(&format!("blocked in {} at {}", w.what, w.site));
                    match w.deadline {
                        Some(d) => out.push_str(&format!(" until {:.6} s", secs(d))),
                        None => out.push_str(", no deadline"),
                    }
                }
                (ThState::Blocked, None) => out.push_str("blocked"),
                (ThState::Runnable, _) => out.push_str("runnable"),
                (ThState::Running, _) => out.push_str("running"),
                (ThState::Exited, _) => {}
            }
        }
        out
    }
}

/// The worlds this thread takes part in; leaving the thread (normally or
/// by a panic) while still a participant shuts the world down.
struct Membership(Vec<(u64, usize, Weak<World>)>);

impl Drop for Membership {
    fn drop(&mut self) {
        for (_, tid, w) in self.0.drain(..) {
            if let Some(w) = w.upgrade() {
                w.end(Some(tid));
            }
        }
    }
}

thread_local! {
    /// (world id, participant id) of every world this thread is part of.
    static CURRENT: RefCell<Membership> = const { RefCell::new(Membership(Vec::new())) };
}

static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);

/// The payload a participant unwinds with when its world shuts down.
#[derive(Debug)]
pub struct WorldShutdown;

/// What a participant found when its wait was woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Woke {
    /// Carry on: re-check the condition, or the sleep is over.
    Go,
    /// The world failed or shut down while this thread was already
    /// unwinding (a wait from a destructor): the wait is over and nothing
    /// may panic.
    Ended,
}

/// A virtual-time world: the scheduler behind a virtual [`Clock`]. See the
/// crate documentation.
pub struct World {
    id: u64,
    epoch: Instant,
    now: AtomicU64,
    st: Mutex<State>,
}

impl std::fmt::Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "World({}, {} ns)", self.id, self.now_ns())
    }
}

impl World {
    /// New world at virtual time zero with `seed` for its random numbers;
    /// the calling thread becomes its first participant (it holds the run
    /// token). Returns the world's clock. When the calling thread ends,
    /// the world shuts down (see [`World::shutdown`]).
    #[allow(clippy::new_ret_no_self)]
    pub fn new(seed: u64) -> Clock {
        let w = Arc::new(World {
            id: NEXT_WORLD.fetch_add(1, Ordering::Relaxed),
            epoch: Instant::now(),
            now: AtomicU64::new(0),
            st: Mutex::new(State {
                seq: 0,
                events: BTreeMap::new(),
                threads: vec![Thread::new(
                    std::thread::current().name().unwrap_or("main").to_string(),
                    ThState::Running,
                    false,
                )],
                runnable: VecDeque::new(),
                live: 1,
                timed: 0,
                rng: seed ^ 0x6B69_7365_6B69_0001,
                stall_since: None,
                stall_limit: dur_ns(STALL_LIMIT),
                budget: None,
                watchdog: Some(WATCHDOG),
                steps: 0,
                holder: Some(0),
                poisoned: None,
                shutdown: false,
                perturb: None,
            }),
        });
        CURRENT.with(|c| c.borrow_mut().0.push((w.id, 0, Arc::downgrade(&w))));
        let weak = Arc::downgrade(&w);
        // Without a watchdog thread a stuck world simply is not detected.
        let _ = std::thread::Builder::new()
            .name("kiseki-watchdog".into())
            .spawn(move || watchdog(&weak));
        Clock { world: Some(w) }
    }

    /// Virtual nanoseconds since the world started.
    pub fn now_ns(&self) -> u64 {
        self.now.load(Ordering::Acquire)
    }

    /// Now as an `Instant` (the world's fixed epoch plus virtual time).
    pub fn now(&self) -> Instant {
        self.instant(self.now_ns())
    }

    /// The `Instant` of virtual time `ns`.
    pub fn instant(&self, ns: u64) -> Instant {
        self.epoch + Duration::from_nanos(ns)
    }

    /// Virtual nanoseconds of `t` (0 before the epoch).
    pub fn ns_of(&self, t: Instant) -> u64 {
        dur_ns(t.saturating_duration_since(self.epoch))
    }

    /// Run `f` at virtual time `at_ns` (now, if that passed), after every
    /// event already scheduled for the same time. `f` runs on whichever
    /// participant is dispatching and must not block. A panic in `f`
    /// poisons the world: every participant then panics with its message.
    /// Ignored once the world has shut down.
    pub fn schedule(&self, at_ns: u64, f: impl FnOnce() + Send + 'static) {
        let at = at_ns.max(self.now_ns());
        let mut st = lock(&self.st);
        if !st.shutdown {
            st.insert(at, Event::Call(Box::new(f)));
        }
    }

    /// Test hook: at every hand-off between participants, the thread
    /// giving up the token yields or sleeps a short random real time
    /// (driven by `seed`, independent of the world's own random numbers).
    /// Results must not change.
    pub fn set_perturbation(&self, seed: Option<u64>) {
        lock(&self.st).perturb = seed;
    }

    /// Virtual time the world may run with every non-daemon participant
    /// blocked without a deadline (only callbacks and daemon wake-ups
    /// running) before it is declared deadlocked; default [`STALL_LIMIT`].
    pub fn set_stall_limit(&self, d: Duration) {
        lock(&self.st).stall_limit = dur_ns(d);
    }

    /// Fail (panic every participant) when virtual time would pass `d`;
    /// `None` (the default): no budget.
    pub fn set_time_budget(&self, d: Option<Duration>) {
        lock(&self.st).budget = d.map(dur_ns);
    }

    /// Fail when one participant holds the run token for longer than `d`
    /// of real time (it blocks outside this crate: a real sleep, real I/O,
    /// a `std` lock); `None` disables it. Default [`WATCHDOG`].
    pub fn set_watchdog(&self, d: Option<Duration>) {
        lock(&self.st).watchdog = d;
    }

    /// Names of the world's live participants (diagnostics).
    pub fn participants(&self) -> Vec<String> {
        lock(&self.st)
            .threads
            .iter()
            .filter(|t| t.state != ThState::Exited)
            .map(|t| t.name.clone())
            .collect()
    }

    /// Number of pending events (diagnostics and tests).
    pub fn pending_events(&self) -> usize {
        lock(&self.st).events.len()
    }

    /// Whether the world is poisoned or shut down: its participants are
    /// unwinding (code that catches panics must let these continue).
    pub fn ending(&self) -> bool {
        let st = lock(&self.st);
        st.poisoned.is_some() || st.shutdown
    }

    /// End the world: drop every pending event (breaking reference cycles
    /// through callbacks) and make every other participant unwind
    /// silently with [`WorldShutdown`] when it next runs. Happens by
    /// itself when the thread that created the world ends. The caller
    /// must not block on the world afterwards.
    pub fn shutdown(&self) {
        self.end(None);
    }

    fn end(&self, leaving: Option<usize>) {
        let (events, parks) = {
            let mut st = lock(&self.st);
            if let Some(t) = leaving
                && let Some(th) = st.threads.get_mut(t)
                && th.state != ThState::Exited
            {
                th.state = ThState::Exited;
                st.live -= 1;
            }
            st.shutdown = true;
            st.timed = 0;
            for th in &mut st.threads {
                th.wake_key = None;
            }
            (std::mem::take(&mut st.events), st.parks())
        };
        // Dropped outside the lock: callbacks may own world handles.
        drop(events);
        for p in parks {
            p.give();
        }
    }

    /// Whether the calling thread is a participant.
    fn joined(&self) -> bool {
        self.tid().is_some()
    }

    /// This thread's participant id in this world, if it is one.
    fn tid(&self) -> Option<usize> {
        CURRENT.with(|c| {
            c.borrow()
                .0
                .iter()
                .rev()
                .find(|(w, _, _)| *w == self.id)
                .map(|(_, t, _)| *t)
        })
    }

    /// This thread's participant id, or [`Woke::Ended`] when the world has
    /// ended and this thread is unwinding and not a participant: the wait
    /// comes from a destructor, where a panic cannot unwind, so it ends
    /// instead. A stray thread in a live world still fails: there the
    /// message is the point.
    #[allow(clippy::panic)]
    fn current(&self) -> Result<usize, Woke> {
        match self.tid() {
            Some(t) => Ok(t),
            None if std::thread::panicking() && self.ending() => Err(Woke::Ended),
            None => panic!(
                "thread {:?} blocks on a virtual clock but is not a participant of its world (spawn it with Clock::spawn)",
                std::thread::current().name()
            ),
        }
    }

    fn prepare(&self, tid: usize, wait: Wait) -> u64 {
        let mut st = lock(&self.st);
        let th = &mut st.threads[tid];
        th.state = ThState::Blocked;
        th.generation += 1;
        th.wait = Some(wait);
        th.generation
    }

    fn sleep_ns(&self, at: u64, site: &'static Location<'static>) {
        let Ok(tid) = self.current() else {
            // Unwinding in an ended world and out of it: the sleep is
            // over, and its time has passed (a destructor may wait a time
            // out). Nothing else moves an ended world's clock on.
            self.now.fetch_max(at, Ordering::AcqRel);
            return;
        };
        let generation = self.prepare(
            tid,
            Wait {
                what: "sleep",
                site,
                deadline: Some(at),
            },
        );
        // A sleep that the world ends under is simply over.
        let _ = self.block(tid, generation, Some(at));
    }

    /// Give up the token (state already `Blocked` via `prepare`) and wait
    /// until this thread is chosen again.
    fn block(&self, tid: usize, generation: u64, deadline: Option<u64>) -> Woke {
        let park = {
            let mut st = lock(&self.st);
            if let Some(d) = deadline
                && !st.shutdown
            {
                let d = d.max(self.now_ns());
                st.insert_wake(tid, generation, d);
            }
            st.threads[tid].park.clone()
        };
        self.perturb(tid);
        self.dispatch();
        park.take();
        let woke = self.check_poison();
        if woke == Woke::Ended
            && let Some(d) = deadline
        {
            // Nothing dispatches in an ended world, so nothing else moves
            // its clock on: a destructor waiting out a settle time (`while
            // clock.elapsed(t0) < settle { clock.sleep(..) }`) would spin
            // for ever. Its waits are over, and time with them.
            self.now.fetch_max(d, Ordering::AcqRel);
        }
        woke
    }

    #[allow(clippy::panic)]
    fn check_poison(&self) -> Woke {
        let (p, shutdown) = {
            let st = lock(&self.st);
            (st.poisoned.clone(), st.shutdown)
        };
        if p.is_none() && !shutdown {
            return Woke::Go;
        }
        // A thread already unwinding is in a destructor: a panic from a
        // cleanup block cannot unwind and would abort the process. Its
        // waits end at once instead, so the destructor runs to its end
        // and the first unwind goes on.
        if std::thread::panicking() {
            return Woke::Ended;
        }
        if let Some(p) = p {
            panic!("{p}");
        }
        std::panic::resume_unwind(Box::new(WorldShutdown));
    }

    fn perturb(&self, tid: usize) {
        let Some(seed) = lock(&self.st).perturb else {
            return;
        };
        thread_local! {
            static RNG: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        let r = RNG.with(|c| {
            let mut s = c.get() ^ seed ^ (tid as u64).wrapping_mul(0x1234_5678_9ABC);
            let r = splitmix(&mut s);
            c.set(s);
            r
        });
        match r % 4 {
            0 => {}
            1 => std::thread::yield_now(),
            _ => std::thread::sleep(Duration::from_micros(r % 50)),
        }
    }

    /// Hand the token to the next runner, running due events until there
    /// is one. Called by the thread giving up the token.
    fn dispatch(&self) {
        loop {
            let mut st = lock(&self.st);
            st.steps = st.steps.wrapping_add(1);
            if st.poisoned.is_some() || st.shutdown {
                let parks = st.parks();
                drop(st);
                for p in parks {
                    p.give();
                }
                return;
            }
            if let Some(t) = st.runnable.pop_front() {
                let th = &mut st.threads[t];
                th.state = ThState::Running;
                th.wait = None;
                let (park, daemon) = (th.park.clone(), th.daemon);
                if !daemon {
                    st.stall_since = None;
                }
                st.holder = Some(t);
                drop(st);
                park.give();
                return;
            }
            st.holder = None;
            if st.live == 0 {
                return;
            }
            let now = self.now_ns();
            let Some((&key, _)) = st.events.first_key_value() else {
                let d = st.describe(now);
                st.poison(format!(
                    "virtual world deadlocked: every participant is blocked without a deadline and nothing is scheduled, {d}"
                ));
                continue;
            };
            if let Some(b) = st.budget
                && key.0 > b
            {
                let d = st.describe(now);
                st.poison(format!(
                    "virtual world exceeded its time budget of {:?}, {d}",
                    Duration::from_nanos(b)
                ));
                continue;
            }
            if st.timed == 0 {
                let since = *st.stall_since.get_or_insert(key.0);
                if key.0.saturating_sub(since) > st.stall_limit {
                    let d = st.describe(now);
                    let lim = Duration::from_nanos(st.stall_limit);
                    st.poison(format!(
                        "virtual world deadlocked: every non-daemon participant has been blocked without a deadline for {lim:?} of virtual time (stall limit; only callbacks and daemon wake-ups ran), {d}"
                    ));
                    continue;
                }
            } else {
                st.stall_since = None;
            }
            let Some(ev) = st.events.remove(&key) else {
                continue;
            };
            if key.0 > now {
                self.now.store(key.0, Ordering::Release);
            }
            match ev {
                Event::Wake(t, g) => {
                    if let Some(th) = st.threads.get_mut(t)
                        && th.wake_key == Some(key)
                    {
                        th.wake_key = None;
                        if !th.daemon {
                            st.timed -= 1;
                        }
                    }
                    st.wake(t, g);
                }
                Event::Call(f) => {
                    drop(st);
                    if let Err(p) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
                        let mut st = lock(&self.st);
                        let d = st.describe(self.now_ns());
                        st.poison(format!(
                            "virtual world poisoned: a scheduled callback panicked: {}, {d}",
                            panic_message(p.as_ref())
                        ));
                    }
                }
            }
        }
    }

    /// Register a participant named `name` running `f`, started by
    /// `start` (a plain or scoped spawn).
    fn spawn_via<'a, F, T, H>(
        self: &Arc<Self>,
        clock: &Clock,
        name: String,
        daemon: bool,
        f: F,
        start: impl FnOnce(Box<dyn FnOnce() -> T + Send + 'a>) -> std::io::Result<H>,
    ) -> std::io::Result<(H, Arc<Monitor<bool>>)>
    where
        F: FnOnce() -> T + Send + 'a,
        T: 'a,
    {
        let tid = {
            let mut st = lock(&self.st);
            st.threads
                .push(Thread::new(name, ThState::Runnable, daemon));
            st.live += 1;
            st.threads.len() - 1
        };
        let done = Arc::new(Monitor::new(clock, false));
        let (w, d2) = (self.clone(), done.clone());
        let r = start(Box::new(move || {
            let park = lock(&w.st).threads[tid].park.clone();
            let _g = ExitGuard {
                world: w.clone(),
                tid,
                done: d2,
            };
            CURRENT.with(|c| c.borrow_mut().0.push((w.id, tid, Arc::downgrade(&w))));
            // The body in a local of its own, so that an unwind from the
            // start below drops it (a thread spawned only to drop
            // something drops it there) before the guard leaves the
            // world: the waits of those destructors are then a
            // participant's, in the world they were made for.
            let f = f;
            park.take();
            let _ = w.check_poison();
            f()
        }));
        match r {
            Ok(h) => {
                let mut st = lock(&self.st);
                if st.shutdown || st.poisoned.is_some() {
                    // Let it start, see the state and end.
                    let p = st.threads[tid].park.clone();
                    drop(st);
                    p.give();
                } else {
                    st.runnable.push_back(tid);
                }
                Ok((h, done))
            }
            Err(e) => {
                let mut st = lock(&self.st);
                st.threads[tid].state = ThState::Exited;
                st.live -= 1;
                Err(e)
            }
        }
    }
}

/// The text of a panic payload.
fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "(non-string panic payload)".to_string()
    }
}

/// Real-time watchdog of one world: fails it when no scheduling step
/// happened for its watchdog period (a participant blocked outside this
/// crate while holding the run token).
fn watchdog(weak: &Weak<World>) {
    let mut last = (u64::MAX, Instant::now());
    loop {
        let period = {
            let Some(w) = weak.upgrade() else { return };
            let st = lock(&w.st);
            if st.poisoned.is_some() || st.shutdown {
                return;
            }
            st.watchdog
        };
        let poll = period.map_or(Duration::from_millis(250), |p| {
            (p / 4).clamp(Duration::from_millis(10), Duration::from_millis(250))
        });
        std::thread::sleep(poll);
        let Some(w) = weak.upgrade() else { return };
        let mut st = lock(&w.st);
        if st.steps != last.0 {
            last = (st.steps, Instant::now());
            continue;
        }
        let Some(limit) = st.watchdog else { continue };
        if st.live == 0 || last.1.elapsed() < limit {
            continue;
        }
        let who = match st.holder.and_then(|t| st.threads.get(t)) {
            Some(th) => format!("participant `{}`", th.name),
            None => "a scheduled callback".to_string(),
        };
        let d = st.describe(w.now_ns());
        st.poison(format!(
            "virtual world watchdog: {who} held the run token for more than {limit:?} of real time without blocking through kiseki-time (a real sleep, real I/O, or a std lock that a blocked participant holds?), {d}"
        ));
        let parks = st.parks();
        drop(st);
        for p in parks {
            p.give();
        }
        return;
    }
}

struct ExitGuard {
    world: Arc<World>,
    tid: usize,
    done: Arc<Monitor<bool>>,
}

impl Drop for ExitGuard {
    fn drop(&mut self) {
        *self.done.lock() = true;
        self.done.notify_all();
        {
            let mut st = lock(&self.world.st);
            if st.threads[self.tid].state != ThState::Exited {
                st.threads[self.tid].state = ThState::Exited;
                st.live -= 1;
            }
        }
        let id = self.world.id;
        CURRENT.with(|c| c.borrow_mut().0.retain(|(w, _, _)| *w != id));
        self.world.dispatch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn sleep_jumps_virtual_time() {
        let c = World::new(1);
        let t0 = c.now();
        let r0 = Instant::now();
        c.sleep(Duration::from_secs(3600));
        assert_eq!(c.now() - t0, Duration::from_secs(3600));
        assert!(r0.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn threads_interleave_deterministically() {
        let run = |perturb: Option<u64>| {
            let c = World::new(7);
            if let Some(p) = perturb {
                c.world().unwrap().set_perturbation(Some(p));
            }
            let log = Arc::new(Monitor::new(&c, Vec::new()));
            let mut js = Vec::new();
            for i in 0..4u64 {
                let (c2, l2) = (c.clone(), log.clone());
                js.push(
                    c.spawn(format!("t{i}"), move || {
                        for k in 0..20u64 {
                            c2.sleep(Duration::from_micros(10 * (i + 1) + k % 3));
                            l2.lock().push((i, c2.now()));
                            l2.notify_all();
                        }
                    })
                    .unwrap(),
                );
            }
            // Wait for 80 entries through the monitor.
            log.wait_until(None, |l| (l.len() == 80).then_some(()));
            for j in js {
                j.join().unwrap();
            }
            let t0 = c.world().unwrap().instant(0);
            let v: Vec<(u64, Duration)> = log.lock().iter().map(|(i, t)| (*i, *t - t0)).collect();
            v
        };
        let a = run(None);
        assert_eq!(a, run(None));
        assert_eq!(a, run(Some(3)));
    }

    #[test]
    fn monitor_timeout_and_callbacks() {
        let c = World::new(2);
        let w = c.world().unwrap().clone();
        let m = Arc::new(Monitor::new(&c, 0u32));
        let m2 = m.clone();
        let t0 = c.now();
        w.schedule(5_000, move || {
            *m2.lock() = 5;
            m2.notify_all();
        });
        assert_eq!(
            m.wait_timeout(Duration::from_micros(1), |v| (*v == 5).then_some(())),
            None
        );
        assert_eq!(c.now() - t0, Duration::from_micros(1));
        assert_eq!(
            m.wait_timeout(Duration::from_secs(1), |v| (*v == 5).then_some(*v)),
            Some(5)
        );
        assert_eq!(c.now() - t0, Duration::from_micros(5));
    }

    #[test]
    fn a_lock_records_its_longest_hold_and_where() {
        let c = World::new(3);
        let l = Lock::new(&c, 0u32);
        assert_eq!(l.longest_hold().0, Duration::ZERO);
        {
            let _g = l.lock();
            c.sleep(Duration::from_millis(30));
        }
        let line = line!() - 3;
        {
            let _g = l.try_lock().unwrap();
            c.sleep(Duration::from_millis(5));
        }
        {
            let _g = l.lock_urgent();
            c.sleep(Duration::from_millis(10));
        }
        let (d, at) = l.longest_hold();
        assert_eq!(d, Duration::from_millis(30));
        assert_eq!(at.unwrap().line(), line);
    }

    /// A world that ends under a participant unwinds it, and the
    /// destructors that run then may wait again: a thread spawned to drop
    /// something (a test's `spawn_daemon("drop", move || drop(x))`) finds
    /// the world gone before its body runs, so the drop happens in the
    /// unwind's cleanup. A panic from a cleanup block cannot unwind and
    /// aborts the process, so those waits end at once instead. Were this
    /// to regress, the abort would kill this test's whole process.
    #[test]
    fn a_value_dropped_by_an_unwinding_participant_may_wait() {
        struct WaitsWhenDropped {
            clock: Clock,
            sleeper: Option<Joiner<()>>,
            done: Arc<AtomicUsize>,
        }
        impl Drop for WaitsWhenDropped {
            fn drop(&mut self) {
                // Reached from the cleanup of a `WorldShutdown` unwind.
                assert!(std::thread::panicking());
                // Waits with no deadline first: nothing will ever wake
                // them, and they are the ones `Machine::drop` makes.
                let m = Monitor::new(&self.clock, ());
                assert!(
                    m.wait_until(None, |_| None::<()>).is_none(),
                    "a wait with no deadline in an ended world is over"
                );
                if let Some(j) = self.sleeper.take() {
                    assert!(j.join().is_err(), "the shutdown unwound it");
                }
                self.clock.sleep(Duration::from_millis(5));
                assert!(
                    m.wait_timeout(Duration::from_secs(1), |_| None::<()>)
                        .is_none(),
                    "a wait in an ended world is over at once"
                );
                // Nothing moves an ended world's clock on, so waiting for
                // a time to pass must end by itself.
                let t0 = self.clock.now();
                while self.clock.elapsed(t0) < Duration::from_millis(50) {
                    self.clock.sleep(Duration::from_millis(10));
                }
                self.done.fetch_add(1, Ordering::SeqCst);
            }
        }
        let c = World::new(11);
        let w = c.world().expect("a virtual world").clone();
        let done = Arc::new(AtomicUsize::new(0));
        let c2 = c.clone();
        let sleeper = c
            .spawn("sleeper", move || c2.sleep(Duration::from_secs(3600)))
            .unwrap();
        c.sleep(Duration::from_millis(1)); // let it block
        let v = WaitsWhenDropped {
            clock: c.clone(),
            sleeper: Some(sleeper),
            done: done.clone(),
        };
        let _j = c.spawn_daemon("dropper", move || drop(v)).unwrap();
        // Before its body runs: it unwinds instead, dropping the closure.
        w.shutdown();
        // The world is gone, so wait for the unwind in real time.
        let until = Instant::now() + Duration::from_secs(5);
        while done.load(Ordering::SeqCst) == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            done.load(Ordering::SeqCst),
            1,
            "the destructor ran to its end"
        );
    }

    /// The same for a thread that is no longer, or never was, a
    /// participant: its destructors' waits are over too, rather than the
    /// panic that tells a stray thread to use `Clock::spawn`.
    #[test]
    fn a_destructor_waiting_outside_an_ended_world_ends_too() {
        struct WaitsWhenDropped(Clock, Arc<AtomicUsize>);
        impl Drop for WaitsWhenDropped {
            fn drop(&mut self) {
                let t0 = self.0.now();
                self.0.sleep(Duration::from_millis(10));
                assert!(self.0.elapsed(t0) >= Duration::from_millis(10));
                let m = Monitor::new(&self.0, ());
                let t1 = self.0.now();
                assert!(
                    m.wait_timeout(Duration::from_millis(20), |_| None::<()>)
                        .is_none()
                );
                assert!(self.0.elapsed(t1) >= Duration::from_millis(20));
                self.1.fetch_add(1, Ordering::SeqCst);
            }
        }
        let c = World::new(12);
        c.world().expect("a virtual world").shutdown();
        let done = Arc::new(AtomicUsize::new(0));
        let (c2, d2) = (c.clone(), done.clone());
        // A plain thread: it never joined the world.
        let h = std::thread::spawn(move || {
            let _g = WaitsWhenDropped(c2, d2);
            panic!("something else failed");
        });
        assert!(h.join().is_err());
        assert_eq!(done.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn deadlock_panics() {
        let c = World::new(3);
        let m = Monitor::new(&c, ());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            m.wait_until(None, |_| None::<()>)
        }));
        assert!(r.is_err());
    }

    #[test]
    fn real_clock_works() {
        let c = Clock::real();
        let m = Arc::new(Monitor::new(&c, 0));
        let m2 = m.clone();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let j = c
            .spawn("r", move || {
                *m2.lock() = 1;
                m2.notify_all();
                n2.fetch_add(1, Ordering::Relaxed);
            })
            .unwrap();
        assert_eq!(
            m.wait_timeout(Duration::from_secs(5), |v| (*v == 1).then_some(1)),
            Some(1)
        );
        j.join().unwrap();
        assert_eq!(n.load(Ordering::Relaxed), 1);
    }

    /// Run `f` (which must panic) on its own thread; its panic message, or
    /// a test failure if it neither panics nor returns within `limit` of
    /// real time (so a regression cannot hang the suite).
    fn fails_within(limit: Duration, f: impl FnOnce() + Send + 'static) -> String {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            let _ = tx.send(r.err().map(|p| panic_message(p.as_ref())));
        });
        match rx.recv_timeout(limit) {
            Ok(Some(m)) => m,
            Ok(None) => panic!("expected a panic, it returned"),
            Err(_) => panic!("hung for {limit:?} instead of failing"),
        }
    }

    #[test]
    fn daemon_ticker_does_not_hide_a_deadlock() {
        let m = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            let c2 = c.clone();
            let _j = c
                .spawn_daemon("service", move || {
                    loop {
                        c2.sleep(Duration::from_millis(20));
                    }
                })
                .unwrap();
            let m = Monitor::new(&c, 0);
            m.wait_until(None, |v| (*v == 1).then_some(()));
        });
        assert!(m.contains("virtual world deadlocked"), "{m}");
        assert!(m.contains("`service` (daemon): blocked in sleep at"), "{m}");
        assert!(
            m.contains("blocked in Monitor::wait_until at crates/kiseki-time/src/lib.rs"),
            "{m}"
        );
        assert!(m.contains("no deadline"), "{m}");
    }

    #[test]
    fn time_budget_stops_a_non_daemon_ticker() {
        let m = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            c.world()
                .unwrap()
                .set_time_budget(Some(Duration::from_secs(10)));
            let c2 = c.clone();
            let _j = c
                .spawn("ticker", move || {
                    loop {
                        c2.sleep(Duration::from_millis(20));
                    }
                })
                .unwrap();
            let m = Monitor::new(&c, 0);
            m.wait_until(None, |v| (*v == 1).then_some(()));
        });
        assert!(m.contains("exceeded its time budget of 10s"), "{m}");
        assert!(m.contains("`ticker`: blocked in sleep"), "{m}");
    }

    #[test]
    fn early_wake_cancels_its_deadline() {
        let c = World::new(4);
        let w = c.world().unwrap().clone();
        let m = Arc::new(Monitor::new(&c, false));
        let m2 = m.clone();
        w.schedule(1_000_000, move || {
            *m2.lock() = true;
            m2.notify_all();
        });
        let t0 = c.now();
        assert_eq!(
            m.wait_timeout(Duration::from_secs(3600), |v| v.then_some(())),
            Some(())
        );
        assert_eq!(c.now() - t0, Duration::from_millis(1));
        {
            let st = lock(&w.st);
            assert!(st.events.is_empty());
            assert_eq!(st.timed, 0);
        }
        // An idle world does not jump to the dead deadline.
        c.sleep(Duration::from_millis(1));
        assert_eq!(c.now() - t0, Duration::from_millis(2));
    }

    #[test]
    fn panicking_callback_fails_every_participant() {
        let m = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            let w = c.world().unwrap().clone();
            let c2 = c.clone();
            let _j = c.spawn("exits", move || drop(c2)).unwrap();
            w.schedule(1_000_000, || panic!("callback boom"));
            c.sleep(Duration::from_millis(10));
        });
        assert!(
            m.contains("virtual world poisoned: a scheduled callback panicked: callback boom"),
            "{m}"
        );
    }

    #[test]
    fn panicking_participant_is_joined_with_an_error() {
        let ok = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            let c2 = c.clone();
            let l = Arc::new(Lock::new(&c, 0));
            let l2 = l.clone();
            let j = c
                .spawn("p", move || {
                    let _g = l2.lock();
                    c2.sleep(Duration::from_millis(1));
                    panic!("participant boom");
                })
                .unwrap();
            c.sleep(Duration::from_millis(10));
            // The guard was released by the unwind.
            drop(l.lock());
            assert!(j.join().is_err());
            panic!("done");
        });
        assert_eq!(ok, "done");
    }

    #[test]
    fn an_urgent_locker_is_not_starved_by_a_relocking_thread() {
        let c = World::new(1);
        let l = Arc::new(Lock::new(&c, Vec::<&'static str>::new()));
        let (l2, c2) = (l.clone(), c.clone());
        // Holds the lock 10 ms at a time and locks again at once, 20 times.
        let j = c
            .spawn("relocker", move || {
                for _ in 0..20 {
                    let mut g = l2.lock();
                    c2.sleep(Duration::from_millis(10));
                    g.push("op");
                }
            })
            .unwrap();
        c.sleep(Duration::from_millis(15));
        assert!(l.try_lock().is_none());
        let t0 = c.now();
        l.lock_urgent().push("urgent");
        // Got the lock when the hold in progress ended (at 20 ms).
        assert!(
            c.elapsed(t0) <= Duration::from_millis(5),
            "{:?}",
            c.elapsed(t0)
        );
        j.join().unwrap();
        let v = l.lock().clone();
        assert_eq!(v.iter().position(|s| *s == "urgent"), Some(2), "{v:?}");
        assert_eq!(v.len(), 21);
    }

    #[test]
    fn creator_ending_shuts_the_world_down() {
        struct Flag(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Flag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let g2 = gone.clone();
        let m = fails_within(Duration::from_secs(20), move || {
            let c = World::new(1);
            let c2 = c.clone();
            let f = Flag(g2);
            let _j = c
                .spawn_daemon("service", move || {
                    let _f = f;
                    loop {
                        c2.sleep(Duration::from_millis(20));
                    }
                })
                .unwrap();
            c.sleep(Duration::from_millis(50));
            panic!("creator boom");
        });
        assert_eq!(m, "creator boom");
        let t = Instant::now();
        while !gone.load(Ordering::Acquire) {
            assert!(t.elapsed() < Duration::from_secs(10), "daemon still alive");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn watchdog_catches_a_std_mutex_deadlock() {
        let m = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            c.world()
                .unwrap()
                .set_watchdog(Some(Duration::from_millis(500)));
            let m = Arc::new(Mutex::new(0));
            let (m1, c1) = (m.clone(), c.clone());
            let _j1 = c
                .spawn("holder", move || {
                    let _g = lock(&m1);
                    c1.sleep(Duration::from_millis(5));
                })
                .unwrap();
            let (m2, c2) = (m.clone(), c.clone());
            let _j2 = c
                .spawn("taker", move || {
                    let _g = lock(&m2);
                    c2.sleep(Duration::from_millis(1));
                })
                .unwrap();
            c.sleep(Duration::from_millis(1));
            c.sleep(Duration::from_millis(10));
        });
        assert!(
            m.contains("virtual world watchdog: participant `taker` held the run token"),
            "{m}"
        );
    }

    #[test]
    fn watchdog_catches_a_real_sleep() {
        let m = fails_within(Duration::from_secs(20), || {
            let c = World::new(1);
            c.world()
                .unwrap()
                .set_watchdog(Some(Duration::from_millis(300)));
            let j = c
                .spawn("a", || std::thread::sleep(Duration::from_secs(2)))
                .unwrap();
            c.sleep(Duration::from_millis(10));
            let _ = j.join();
        });
        assert!(
            m.contains("virtual world watchdog: participant `a` held the run token"),
            "{m}"
        );
    }

    #[test]
    fn blocking_needs_a_participant() {
        let c = World::new(1);
        assert!(c.can_block());
        let c2 = c.clone();
        let r = std::thread::spawn(move || c2.can_block()).join().unwrap();
        assert!(!r);
        assert!(Clock::real().can_block());
    }
}
