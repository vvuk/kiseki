// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The monitor's feed in the daemon: the telemetry sampler's in-process sink feeds the
//! `monitor-feed` thread, which keeps the history (a byte budget) and fans
//! records out to the WebSocket clients of [`kiseki_monitor::feed::WS_PATH`];
//! [`kiseki_monitor::feed::HISTORY_PATH`] answers time ranges. Both paths
//! are routed here by the server after its token, Origin and method checks.
//!
//! **Containment (safety rule, `docs/decisions.md`, decision 1 of
//! 2026-12-11).** The feed is diagnostic code that handles untrusted
//! clients; a panic in it must not end a print. Every piece of feed code
//! runs inside [`contain`]: the feed thread's whole body and the feed calls
//! on a connection thread. [`contain`] sets a thread-local mark
//! ([`contained`]) that the process's panic hook reads
//! ([`crate::panic_hook`]): a contained panic is printed and nothing else
//! (no failed thread, no exit timer); `catch_unwind` stops it there, and
//! the feed is turned off for good ([`Feed::failed`]): its clients are
//! dropped, its thread ends (so the sampler drops its sink and goes back
//! to its slow watch), and both paths answer `503` until the daemon
//! restarts. A panic anywhere else, the sampler included (it holds the
//! machine lock), is outside every [`contain`] and halts the machine as
//! before.
//!
//! Why this is sound: the feed shares no lock with the machine or the
//! daemon core. Its locks (the history, the hub's clients and status) are
//! its own, and after a caught panic nothing reads them again: the state is
//! [`Feed::failed`] first, and every route looks at it before touching the
//! feed. The sampler only ever `try_send`s into the feed's channel. What
//! [`contain`] cannot catch: an abort (allocation failure, stack overflow,
//! a panic while panicking); the byte budget bounds the feed's memory.
// Real threads and real time, like the server: the feed thread reads a
// channel and never sleeps on a clock, so a virtual world stays
// deterministic.
#![allow(clippy::disallowed_methods)]

use kiseki_httpd::{Permit, Query};
use kiseki_machine::telemetry::FeedItem;
use kiseki_monitor::feed::{Hub, MonitorStatus, PING_EVERY};
use kiseki_monitor::history::{History, Pushed};
use kiseki_telemetry::Record;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

pub use kiseki_monitor::feed::{HISTORY_PATH, WS_PATH};

/// The feed thread's name.
pub const THREAD: &str = "monitor-feed";
/// Feed WebSockets at once (the tap's own bound); one more is answered
/// `503`. Each is also one of the server's connection places.
pub const MAX_CLIENTS: usize = 8;
/// `/monitor/history` requests served at once (a zoom-out over hours
/// re-parses thousands of lines); one more is answered `503`.
pub const MAX_RANGES: usize = 2;
/// `--telemetry-history-mb` default, MB (decision 3 of 2026-12-11).
pub const HISTORY_MB_DEFAULT: usize = 32;
/// `--telemetry-history-mb` smallest value, MB.
pub const HISTORY_MB_MIN: usize = 4;
/// `--telemetry-history-mb` largest value, MB.
pub const HISTORY_MB_MAX: usize = 1024;
/// How often the feed thread looks at its stop flag while nothing comes.
const POLL: Duration = Duration::from_millis(200);

// Containment catches an unwind: with `panic = "abort"` every feed panic
// would end the process mid-print, voiding decision 1 of 2026-12-11.
#[cfg(panic = "abort")]
compile_error!("ks-printer needs panic = \"unwind\": the monitor feed's panics are contained");

/// The containment itself (shared with motion stages).
pub use kiseki_machine::contain::{contain, contained};

/// Background priority for a connection thread that serves the feed.
/// Thinning and sending a history keeps a core busy, and the telemetry
/// sampler, a normal thread, holds the machine lock while it copies: taken
/// off the CPU there, it makes the motion thread wait. Best effort: a
/// refusal costs only that protection.
fn yield_to_the_machine() {
    let _ = kiseki_host::relay::request_background();
}

/// Why a feed request is refused before it is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The HTTP status line part (`503 Service Unavailable`).
    pub status: &'static str,
    /// The API error code (`busy`, `io`).
    pub code: kiseki_api::ErrorCode,
    /// For the API error body.
    pub message: String,
}

/// Test hooks: where the next injected panic happens.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inject {
    /// The feed thread, at its next record.
    Thread,
    /// The next WebSocket client's feed loop, before its handshake.
    Client,
}

type Notify = Box<dyn Fn(String) + Send + Sync>;

struct Inner {
    history: Mutex<History>,
    hub: Hub,
    failed: AtomicBool,
    message: OnceLock<String>,
    stop: AtomicBool,
    clients: Arc<kiseki_httpd::Limit>,
    ranges: Arc<kiseki_httpd::Limit>,
    notify: OnceLock<Notify>,
    thread: Mutex<Option<JoinHandle<()>>>,
    ping_every: Duration,
    #[cfg(feature = "test-hooks")]
    inject: Mutex<Option<Inject>>,
}

/// The feed: cheap to clone (the server holds one per port).
#[derive(Clone)]
pub struct Feed(Arc<Inner>);

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed")
            .field("failed", &self.failed())
            .finish_non_exhaustive()
    }
}

impl Feed {
    /// Start the `monitor-feed` thread on the sampler's receiver, with a
    /// history of `budget` bytes (`kiseki_monitor::history::History::with_budget`).
    pub fn start(rx: Receiver<FeedItem>, budget: usize) -> std::io::Result<Feed> {
        Self::start_with(rx, budget, PING_EVERY)
    }

    /// [`Feed::start`] with the WebSocket ping interval given (tests).
    pub fn start_with(
        rx: Receiver<FeedItem>,
        budget: usize,
        ping_every: Duration,
    ) -> std::io::Result<Feed> {
        let feed = Self::detached(budget, ping_every);
        let f = feed.clone();
        let j = std::thread::Builder::new()
            .name(THREAD.into())
            .spawn(move || f.run(&rx))?;
        *lock(&feed.0.thread) = Some(j);
        Ok(feed)
    }

    /// A feed with no thread of its own: whoever holds it calls
    /// [`Feed::push`] (`ks-printer replay`).
    pub fn detached(budget: usize, ping_every: Duration) -> Feed {
        let hub = Hub::default();
        hub.set_status("live", "running", false);
        Feed(Arc::new(Inner {
            history: Mutex::new(History::with_budget(budget)),
            hub,
            failed: AtomicBool::new(false),
            message: OnceLock::new(),
            stop: AtomicBool::new(false),
            clients: kiseki_httpd::Limit::new(MAX_CLIENTS),
            ranges: kiseki_httpd::Limit::new(MAX_RANGES),
            notify: OnceLock::new(),
            thread: Mutex::new(None),
            ping_every,
            #[cfg(feature = "test-hooks")]
            inject: Mutex::new(None),
        }))
    }

    /// Set the monitor state's connection part (`replay`: the mode, what
    /// is playing, whether it ended).
    pub fn set_status(&self, mode: &str, status: &str, ended: bool) {
        self.0.hub.set_status(mode, status, ended);
    }

    /// Who hears of a failure (the daemon's event log): called once, with
    /// the text of a `warn` event.
    pub fn on_failure(&self, f: impl Fn(String) + Send + Sync + 'static) {
        let _ = self.0.notify.set(Box::new(f));
    }

    /// `Some(message)` once a panic in the feed turned it off (until the
    /// daemon restarts).
    pub fn failed(&self) -> Option<String> {
        self.0
            .failed
            .load(Ordering::SeqCst)
            .then(|| self.0.message.get().cloned().unwrap_or_default())
    }

    /// The `monitor` record the clients get.
    pub fn status(&self) -> MonitorStatus {
        self.0.hub.status()
    }

    /// Feed WebSockets connected now.
    pub fn clients(&self) -> usize {
        self.0.clients.live()
    }

    /// Whether the feed thread is still running.
    pub fn running(&self) -> bool {
        lock(&self.0.thread)
            .as_ref()
            .is_some_and(|j| !j.is_finished())
    }

    /// Test hook (feature `test-hooks`, never in a release build): the
    /// next feed code at `at` panics, as a bug in it would.
    #[cfg(feature = "test-hooks")]
    pub fn inject_panic(&self, at: Inject) {
        *lock(&self.0.inject) = Some(at);
    }

    #[cfg(feature = "test-hooks")]
    #[allow(clippy::panic)] // the injected failure itself
    fn injected(&self, at: Inject) {
        let hit = lock(&self.0.inject).take_if(|i| *i == at).is_some();
        if hit {
            panic!("injected ({at:?})");
        }
    }

    /// Stop the feed thread and wait for it (the daemon's shutdown, after
    /// the server's: the clients are closed by then).
    pub fn shutdown(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        let j = lock(&self.0.thread).take();
        if let Some(j) = j {
            let _ = j.join();
        }
    }

    /// A place for a request on `path` (one of the two feed paths), or why
    /// not: the feed has failed, or the bound of that path is reached.
    pub fn admit(&self, path: &str) -> Result<Permit, Refusal> {
        if let Some(m) = self.failed() {
            return Err(Refusal {
                status: "503 Service Unavailable",
                code: kiseki_api::ErrorCode::Io,
                message: format!("the monitor failed ({m}): restart the daemon to get it back"),
            });
        }
        let (limit, what) = if path == WS_PATH {
            (&self.0.clients, "monitor connections")
        } else {
            (&self.0.ranges, "monitor history requests")
        };
        limit.admit().ok_or_else(|| Refusal {
            status: "503 Service Unavailable",
            code: kiseki_api::ErrorCode::Busy,
            message: format!("too many {what} ({})", limit.max()),
        })
    }

    /// Serve the feed's WebSocket on `s` (the request head still unread)
    /// until the client leaves; contained. The calling thread goes to
    /// background priority for good ([`yield_to_the_machine`]).
    pub fn serve_websocket(&self, s: TcpStream, q: &Query) -> std::io::Result<()> {
        yield_to_the_machine();
        let i = &self.0;
        let r = contain(|| {
            #[cfg(feature = "test-hooks")]
            self.injected(Inject::Client);
            kiseki_monitor::feed::serve_websocket(s, q, &i.history, &i.hub, i.ping_every)
        });
        self.settle(r)
    }

    /// Answer a history range on `s` (the request head still unread);
    /// contained. The calling thread goes to background priority for good
    /// ([`yield_to_the_machine`]).
    pub fn serve_range(&self, s: TcpStream, method: &str, q: &Query) -> std::io::Result<()> {
        yield_to_the_machine();
        let r = contain(|| kiseki_monitor::feed::serve_range(s, method, q, &self.0.history));
        self.settle(r)
    }

    fn settle(&self, r: Result<std::io::Result<()>, String>) -> std::io::Result<()> {
        r.unwrap_or_else(|m| {
            self.fail(m);
            Ok(())
        })
    }

    /// The feed thread: every record into the history and out to the
    /// clients, until the sampler is gone, the feed failed or it is
    /// stopped. The receiver drops when this returns.
    fn run(&self, rx: &Receiver<FeedItem>) {
        let r = contain(|| {
            while !self.0.stop.load(Ordering::SeqCst) && !self.0.failed.load(Ordering::SeqCst) {
                match rx.recv_timeout(POLL) {
                    Ok(item) => self.push(item),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        if let Err(m) = r {
            self.fail(m);
        }
    }

    /// One record into the history and out to the clients.
    pub fn push(&self, item: FeedItem) {
        #[cfg(feature = "test-hooks")]
        self.injected(Inject::Thread);
        let i = &self.0;
        let is_snap = matches!(item.record, Record::Snap(_));
        let (pushed, session, dropped, hello) = {
            let mut h = lock(&i.history);
            let p = h.push(item.record, item.line.clone());
            (p, h.session, h.dropped, h.hello_line().cloned())
        };
        // Before the record: a new session reaches the pages ahead of the
        // new stream's hello (no-op when unchanged).
        i.hub.set_stream(session, dropped);
        match pushed {
            Pushed::Repeat => {}
            Pushed::Added => i.hub.broadcast(&item.line),
            Pushed::Reset => {
                // The new stream's hello first: the record itself, or the
                // stored one when a snapshot restarted the stream.
                if let Some(h) = hello {
                    i.hub.broadcast_hello(&h);
                }
                if is_snap {
                    i.hub.broadcast(&item.line);
                }
            }
        }
    }

    /// A caught panic: the feed is off for good. Takes none of the feed's
    /// locks but the hub's client list (recovered if poisoned) to drop the
    /// clients' queues.
    fn fail(&self, message: String) {
        let _ = self.0.message.set(message.clone());
        if self.0.failed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.0.hub.disconnect_all();
        let text = format!(
            "monitor failed: {message}; telemetry off until the daemon restarts; printing is not affected"
        );
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "ks-printer: {text}");
        }
        if let Some(n) = self.0.notify.get() {
            n(text);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contain_marks_the_thread_and_catches() {
        assert!(!contained());
        let r = contain(|| {
            assert!(contained());
            7
        });
        assert_eq!(r, Ok(7));
        assert!(!contained());
        let r: Result<(), String> = contain(|| {
            // Nested: the outer mark survives the inner call.
            let inner = contain(|| ());
            assert!(inner.is_ok() && contained());
            std::panic::panic_any("boom".to_string())
        });
        assert_eq!(r, Err("boom".into()));
        assert!(!contained());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn serving_the_feed_lowers_only_the_serving_thread() {
        use kiseki_host::relay::{BACKGROUND_NICE_STEP, thread_nice};
        let before = thread_nice().unwrap();
        let lowered = (before.max(0) + BACKGROUND_NICE_STEP as i32).min(19);
        for ws in [true, false] {
            let served = std::thread::spawn(move || {
                let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
                let (s, _) = l.accept().unwrap();
                // Gone before its request: serving ends at once.
                drop(c);
                let feed = Feed::detached(4 << 20, PING_EVERY);
                let q = Query("");
                let _ = if ws {
                    feed.serve_websocket(s, &q)
                } else {
                    feed.serve_range(s, "GET", &q)
                };
                thread_nice().unwrap()
            })
            .join()
            .unwrap();
            assert_eq!(served, lowered);
        }
        assert_eq!(thread_nice().unwrap(), before);
    }

    #[test]
    fn a_failed_feed_refuses_both_paths_and_ends_its_thread() {
        let (_sink, rx) = kiseki_machine::telemetry::Sink::channel();
        let f = Feed::start(rx, 4 << 20).unwrap();
        assert!(f.admit(WS_PATH).is_ok());
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = heard.clone();
        f.on_failure(move |t| lock(&h).push(t));
        f.fail("boom".into());
        f.fail("second".into());
        assert_eq!(f.failed().as_deref(), Some("boom"));
        let e = f.admit(HISTORY_PATH).unwrap_err();
        assert_eq!(e.status, "503 Service Unavailable");
        assert!(e.message.contains("restart the daemon"), "{e:?}");
        assert_eq!(lock(&heard).len(), 1);
        assert!(lock(&heard)[0].contains("printing is not affected"));
        f.shutdown();
        assert!(!f.running());
    }

    #[test]
    fn bounds_answer_busy() {
        let (_sink, rx) = kiseki_machine::telemetry::Sink::channel();
        let f = Feed::start(rx, 4 << 20).unwrap();
        let held: Vec<_> = (0..MAX_RANGES)
            .map(|_| f.admit(HISTORY_PATH).unwrap())
            .collect();
        let e = f.admit(HISTORY_PATH).unwrap_err();
        assert_eq!(e.code, kiseki_api::ErrorCode::Busy);
        // The other path has its own bound.
        assert!(f.admit(WS_PATH).is_ok());
        drop(held);
        assert!(f.admit(HISTORY_PATH).is_ok());
        f.shutdown();
    }
}
