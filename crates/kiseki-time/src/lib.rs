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
//! threads with [`Clock::spawn`]. A world whose threads are all blocked
//! with nothing scheduled, or with only callbacks for [`STALL_LIMIT`] of
//! virtual time, is deadlocked: every participant then panics with a
//! message instead of hanging.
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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Virtual time a world may run only device/link callbacks, with no thread
/// waiting on a deadline, before it is declared deadlocked.
pub const STALL_LIMIT: Duration = Duration::from_secs(600);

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

    /// Sleep for `d`.
    pub fn sleep(&self, d: Duration) {
        match &self.world {
            None => std::thread::sleep(d),
            Some(w) => {
                let t = w.now_ns().saturating_add(dur_ns(d));
                w.sleep_ns(t);
            }
        }
    }

    /// Sleep until `t` (returns at once if it passed; a virtual clock still
    /// lets other runnable participants go first).
    pub fn sleep_until(&self, t: Instant) {
        match &self.world {
            None => {
                let now = Instant::now();
                if t > now {
                    std::thread::sleep(t - now);
                }
            }
            Some(w) => w.sleep_ns(w.ns_of(t)),
        }
    }

    /// Spawn a thread that takes part in this clock's world (virtual) or
    /// a plain thread (real).
    pub fn spawn<F, T>(&self, name: impl Into<String>, f: F) -> std::io::Result<Joiner<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let name = name.into();
        let b = std::thread::Builder::new().name(name.clone());
        match &self.world {
            None => Ok(Joiner::Real(b.spawn(f)?)),
            Some(w) => {
                let (handle, done) = w.spawn_via(self, name, f, |body| b.spawn(body))?;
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
                    w.spawn_via(self, name, f, |body| b.spawn_scoped(scope, body))?;
                Ok(ScopedJoiner {
                    handle,
                    done: Some(done),
                })
            }
        }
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
/// hold a clock; library code takes its clock from its links.
pub fn current() -> Clock {
    let w = CURRENT.with(|c| c.borrow().iter().rev().find_map(|(_, _, w)| w.upgrade()));
    Clock { world: w }
}

/// [`Clock::now`] of [`current`].
pub fn now() -> Instant {
    current().now()
}

/// [`Clock::elapsed`] of [`current`].
pub fn elapsed(t: Instant) -> Duration {
    current().elapsed(t)
}

/// [`Clock::sleep`] of [`current`].
pub fn sleep(d: Duration) {
    current().sleep(d)
}

/// [`Clock::spawn_scoped`] of [`current`] (panics if the thread cannot be
/// created, like `std::thread::Scope::spawn`).
#[allow(clippy::panic)]
pub fn spawn_scoped<'scope, 'env, F, T>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    f: F,
) -> ScopedJoiner<'scope, T>
where
    F: FnOnce() -> T + Send + 'scope,
    T: Send + 'scope,
{
    current()
        .spawn_scoped(scope, "scoped", f)
        .unwrap_or_else(|e| panic!("cannot spawn a thread: {e}"))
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
    pub fn join(self) -> std::thread::Result<T> {
        match self {
            Joiner::Real(h) => h.join(),
            Joiner::Virtual { handle, done } => {
                done.wait_until(None, |d| d.then_some(()));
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
    pub fn join(self) -> std::thread::Result<T> {
        if let Some(d) = &self.done {
            d.wait_until(None, |d| d.then_some(()));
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
    pub fn wait_until<R>(
        &self,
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
                loop {
                    if let Some(r) = f(&mut self.lock()) {
                        return Some(r);
                    }
                    if dl.is_some_and(|d| d <= w.now_ns()) {
                        return None;
                    }
                    let tid = w.current();
                    let generation = w.prepare(tid);
                    {
                        let mut ws = lock(&self.waiters);
                        if ws.len() > 32 {
                            let st = lock(&w.st);
                            ws.retain(|&(t, g)| st.is_waiting(t, g));
                        }
                        ws.push((tid, generation));
                    }
                    w.block(tid, generation, dl);
                }
            }
        }
    }

    /// [`Monitor::wait_until`] with a timeout from now.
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
pub struct Lock<T> {
    held: Monitor<bool>,
    data: Mutex<T>,
}

impl<T> Lock<T> {
    /// New lock holding `v`.
    pub fn new(clock: &Clock, v: T) -> Self {
        Self {
            held: Monitor::new(clock, false),
            data: Mutex::new(v),
        }
    }

    /// Lock, waiting as long as needed.
    pub fn lock(&self) -> LockGuard<'_, T> {
        self.held.wait_until(None, |h| (!*h).then(|| *h = true));
        LockGuard {
            lock: self,
            g: Some(lock(&self.data)),
        }
    }

    /// Lock if free.
    pub fn try_lock(&self) -> Option<LockGuard<'_, T>> {
        {
            let mut h = self.held.lock();
            if *h {
                return None;
            }
            *h = true;
        }
        Some(LockGuard {
            lock: self,
            g: Some(lock(&self.data)),
        })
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
        *self.lock.held.lock() = false;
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

struct Thread {
    state: ThState,
    generation: u64,
    park: Arc<Park>,
    name: String,
}

struct State {
    seq: u64,
    events: BTreeMap<(u64, u64), Event>,
    threads: Vec<Thread>,
    runnable: VecDeque<usize>,
    live: usize,
    /// Pending thread wake-up events (deadlines).
    timed: usize,
    rng: u64,
    stall_since: Option<u64>,
    poisoned: Option<String>,
    perturb: Option<u64>,
}

impl State {
    fn wake(&mut self, t: usize, g: u64) {
        if let Some(th) = self.threads.get_mut(t)
            && th.state == ThState::Blocked
            && th.generation == g
        {
            th.state = ThState::Runnable;
            self.runnable.push_back(t);
        }
    }

    fn is_waiting(&self, t: usize, g: u64) -> bool {
        self.threads
            .get(t)
            .is_some_and(|th| th.state == ThState::Blocked && th.generation == g)
    }

    fn insert(&mut self, at: u64, ev: Event) {
        self.seq += 1;
        if matches!(ev, Event::Wake(..)) {
            self.timed += 1;
        }
        self.events.insert((at, self.seq), ev);
    }
}

thread_local! {
    /// (world id, participant id) of every world this thread is part of.
    static CURRENT: RefCell<Vec<(u64, usize, std::sync::Weak<World>)>> = const { RefCell::new(Vec::new()) };
}

static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);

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
    /// token). Returns the world's clock.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(seed: u64) -> Clock {
        let w = Arc::new(World {
            id: NEXT_WORLD.fetch_add(1, Ordering::Relaxed),
            epoch: Instant::now(),
            now: AtomicU64::new(0),
            st: Mutex::new(State {
                seq: 0,
                events: BTreeMap::new(),
                threads: vec![Thread {
                    state: ThState::Running,
                    generation: 0,
                    park: Arc::default(),
                    name: std::thread::current().name().unwrap_or("main").to_string(),
                }],
                runnable: VecDeque::new(),
                live: 1,
                timed: 0,
                rng: seed ^ 0x6B69_7365_6B69_0001,
                stall_since: None,
                poisoned: None,
                perturb: None,
            }),
        });
        CURRENT.with(|c| c.borrow_mut().push((w.id, 0, Arc::downgrade(&w))));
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
    /// participant is dispatching and must not block.
    pub fn schedule(&self, at_ns: u64, f: impl FnOnce() + Send + 'static) {
        let at = at_ns.max(self.now_ns());
        lock(&self.st).insert(at, Event::Call(Box::new(f)));
    }

    /// Test hook: at every hand-off between participants, the thread
    /// giving up the token yields or sleeps a short random real time
    /// (driven by `seed`, independent of the world's own random numbers).
    /// Results must not change.
    pub fn set_perturbation(&self, seed: Option<u64>) {
        lock(&self.st).perturb = seed;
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

    #[allow(clippy::panic)]
    fn current(&self) -> usize {
        let t = CURRENT.with(|c| {
            c.borrow()
                .iter()
                .rev()
                .find(|(w, _, _)| *w == self.id)
                .map(|(_, t, _)| *t)
        });
        match t {
            Some(t) => t,
            None => panic!(
                "thread {:?} blocks on a virtual clock but is not a participant of its world (spawn it with Clock::spawn)",
                std::thread::current().name()
            ),
        }
    }

    fn prepare(&self, tid: usize) -> u64 {
        let mut st = lock(&self.st);
        let th = &mut st.threads[tid];
        th.state = ThState::Blocked;
        th.generation += 1;
        th.generation
    }

    fn sleep_ns(&self, at: u64) {
        let tid = self.current();
        let generation = self.prepare(tid);
        self.block(tid, generation, Some(at));
    }

    /// Give up the token (state already `Blocked` via `prepare`) and wait
    /// until this thread is chosen again.
    fn block(&self, tid: usize, generation: u64, deadline: Option<u64>) {
        let park = {
            let mut st = lock(&self.st);
            if let Some(d) = deadline {
                let d = d.max(self.now_ns());
                st.insert(d, Event::Wake(tid, generation));
            }
            st.threads[tid].park.clone()
        };
        self.perturb(tid);
        self.dispatch();
        park.take();
        self.check_poison();
    }

    #[allow(clippy::panic)]
    fn check_poison(&self) {
        let p = lock(&self.st).poisoned.clone();
        if let Some(p) = p {
            panic!("virtual world deadlocked: {p}");
        }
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
            if st.poisoned.is_some() {
                let parks: Vec<_> = st.threads.iter().map(|t| t.park.clone()).collect();
                drop(st);
                for p in parks {
                    p.give();
                }
                return;
            }
            if let Some(t) = st.runnable.pop_front() {
                st.stall_since = None;
                let th = &mut st.threads[t];
                th.state = ThState::Running;
                let park = th.park.clone();
                drop(st);
                park.give();
                return;
            }
            if st.live == 0 {
                return;
            }
            let Some((&key, _)) = st.events.first_key_value() else {
                st.poisoned = Some(format!(
                    "every participant is blocked without a deadline and nothing is scheduled (at {} ns; participants {:?})",
                    self.now_ns(),
                    st.threads
                        .iter()
                        .filter(|t| t.state != ThState::Exited)
                        .map(|t| t.name.as_str())
                        .collect::<Vec<_>>()
                ));
                continue;
            };
            let Some(ev) = st.events.remove(&key) else {
                continue;
            };
            if key.0 > self.now_ns() {
                self.now.store(key.0, Ordering::Release);
            }
            match ev {
                Event::Wake(t, g) => {
                    st.timed -= 1;
                    st.wake(t, g);
                }
                Event::Call(f) => {
                    if st.timed == 0 {
                        let since = *st.stall_since.get_or_insert(key.0);
                        if key.0.saturating_sub(since) > dur_ns(STALL_LIMIT) {
                            st.poisoned = Some(format!(
                                "no participant ran or waited on a deadline for {STALL_LIMIT:?} of virtual time"
                            ));
                            continue;
                        }
                    }
                    drop(st);
                    f();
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
        f: F,
        start: impl FnOnce(Box<dyn FnOnce() -> T + Send + 'a>) -> std::io::Result<H>,
    ) -> std::io::Result<(H, Arc<Monitor<bool>>)>
    where
        F: FnOnce() -> T + Send + 'a,
        T: 'a,
    {
        let tid = {
            let mut st = lock(&self.st);
            st.threads.push(Thread {
                state: ThState::Runnable,
                generation: 0,
                park: Arc::default(),
                name,
            });
            st.live += 1;
            st.threads.len() - 1
        };
        let done = Arc::new(Monitor::new(clock, false));
        let (w, d2) = (self.clone(), done.clone());
        let r = start(Box::new(move || {
            CURRENT.with(|c| c.borrow_mut().push((w.id, tid, Arc::downgrade(&w))));
            let park = lock(&w.st).threads[tid].park.clone();
            park.take();
            w.check_poison();
            let _g = ExitGuard {
                world: w,
                tid,
                done: d2,
            };
            f()
        }));
        match r {
            Ok(h) => {
                lock(&self.st).runnable.push_back(tid);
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
            st.threads[self.tid].state = ThState::Exited;
            st.live -= 1;
        }
        let id = self.world.id;
        CURRENT.with(|c| c.borrow_mut().retain(|(w, _, _)| *w != id));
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
}
