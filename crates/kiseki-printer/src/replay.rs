// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-printer replay FILE` (`docs/monitor-in-daemon-proposal.md`
//! decision 5): a recording of the monitor's stream served the way the
//! daemon serves its live feed, with the web app's static files, so the
//! Monitor page (and `kiseki-cli monitor`) work offline. No machine, no
//! config, no token: loopback by default, and a warning otherwise.
//!
//! One thread plays the recording at its recorded pace divided by the
//! speed ([`kiseki_monitor::recording::Pacer`]; 0: as fast as possible)
//! into a [`Feed`] without a thread of its own; the feed's paths are the
//! daemon's. The `monitor` record says `mode: "replay"` and `ended: true`
//! once the recording is over; the server keeps serving until stopped.
// A real-time tool outside any printer: it reads the system clock, sleeps
// and spawns threads directly.
#![allow(clippy::disallowed_methods)]

use crate::monitor::{Feed, HISTORY_PATH, WS_PATH};
use kiseki_httpd::Request;
use kiseki_machine::telemetry::FeedItem;
use kiseki_monitor::history::BUDGET_DEFAULT;
use kiseki_monitor::recording::{Pacer, next_line, open_recording};
use kiseki_telemetry::Record;
use kiseki_time::Clock;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Default listen address (the daemon's own, so the pages and
/// `kiseki-cli monitor` find a replay where they look for the daemon).
pub const DEFAULT_ADDR: &str = "127.0.0.1:8780";

/// What to replay and where to serve it.
#[derive(Debug, Clone)]
pub struct ReplayOptions {
    /// The recording (gzip detected).
    pub file: PathBuf,
    /// Playback speed (0: as fast as possible).
    pub speed: f64,
    /// Skip gaps over `kiseki_monitor::recording::MAX_GAP_S`.
    pub skip_gaps: bool,
    /// Listen address.
    pub addr: String,
    /// The web app's files (`None`: [`kiseki_httpd::default_static_dir`],
    /// else a placeholder page).
    pub static_dir: Option<PathBuf>,
}

impl ReplayOptions {
    /// Options for `file` with the defaults.
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            speed: 1.0,
            skip_gaps: true,
            addr: DEFAULT_ADDR.into(),
            static_dir: None,
        }
    }
}

/// A running replay.
pub struct Replay {
    /// The bound address.
    pub addr: SocketAddr,
    /// The static directory in use.
    pub static_dir: Option<PathBuf>,
    feed: Feed,
    stop: Arc<AtomicBool>,
    player: Option<std::thread::JoinHandle<()>>,
}

impl Replay {
    /// Whether the recording has played to its end.
    pub fn ended(&self) -> bool {
        self.feed.status().ended
    }

    /// Wait for the end of the recording (at most `limit`); `true` when it
    /// ended.
    pub fn wait_ended(&self, limit: Duration) -> bool {
        let t = std::time::Instant::now();
        while t.elapsed() < limit {
            if self.ended() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.ended()
    }

    /// Stop playing (the listener ends with the process).
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(p) = self.player.take() {
            let _ = p.join();
        }
    }
}

/// Open the recording, bind, and start playing. Errors: the file, the
/// address.
pub fn start(o: &ReplayOptions) -> std::io::Result<Replay> {
    let mut r = open_recording(&o.file)
        .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", o.file.display())))?;
    // A file whose first line is no monitor record is not a recording.
    let mut line = String::new();
    let first_ok =
        next_line(&mut r, &mut line).unwrap_or(false) && Record::from_line(line.trim_end()).is_ok();
    if !first_ok {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{}: not a recording (the first line is not a monitor record)",
                o.file.display()
            ),
        ));
    }
    let feed = Feed::detached(BUDGET_DEFAULT, kiseki_monitor::feed::PING_EVERY);
    let what = format!("replaying {} at {}x", o.file.display(), o.speed);
    feed.set_status("replay", &what, false);
    let dir = o
        .static_dir
        .clone()
        .or_else(kiseki_httpd::default_static_dir);
    let served = feed.clone();
    let d = dir.clone();
    let addr = kiseki_httpd::serve(&o.addr, "replay", move |s| handle(s, d.as_deref(), &served))?;

    let stop = Arc::new(AtomicBool::new(false));
    let (f, st) = (feed.clone(), stop.clone());
    let (speed, skip, file) = (o.speed, o.skip_gaps, o.file.clone());
    let clock = Clock::real();
    let player = std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let mut pacer = Pacer::new(speed, skip);
            let mut have = true; // `line` holds the first line already
            while !st.load(Ordering::Relaxed) {
                if !have && !next_line(&mut r, &mut line).unwrap_or(false) {
                    break;
                }
                have = false;
                let l = line.trim_end();
                let Ok(record) = Record::from_line(l) else {
                    continue;
                };
                let (wait, skipped) = pacer.before(&record);
                if let Some((at, len)) = skipped {
                    f.set_status(
                        "replay",
                        &format!(
                            "replay: skipped a {len:.1} s gap at t={at:.1} s (--no-skip plays it)"
                        ),
                        false,
                    );
                }
                sleep_unless_stopped(&clock, wait, &st);
                if st.load(Ordering::Relaxed) {
                    break;
                }
                f.push(FeedItem {
                    record,
                    line: l.into(),
                });
            }
            f.set_status(
                "replay",
                &format!("replayed {}", file.display()),
                !st.load(Ordering::Relaxed),
            );
        })?;
    Ok(Replay {
        addr,
        static_dir: dir,
        feed,
        stop,
        player: Some(player),
    })
}

/// Sleep `d` in slices of at most 100 ms, leaving early once `stop` is set
/// (a recorded gap of minutes must not hold up a SIGINT).
fn sleep_unless_stopped(clock: &Clock, d: Duration, stop: &AtomicBool) {
    let end = clock.now() + d;
    while !stop.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(clock.now());
        if left.is_zero() {
            return;
        }
        clock.sleep(left.min(Duration::from_millis(100)));
    }
}

fn handle(mut s: TcpStream, dir: Option<&Path>, feed: &Feed) -> std::io::Result<()> {
    let req = Request::peek(&s)?;
    let ws = req.path == WS_PATH;
    if ws || req.path == HISTORY_PATH {
        if kiseki_httpd::refuse_non_get(&mut s, &req.method)? {
            return Ok(());
        }
        let place = match feed.admit(&req.path) {
            Ok(p) => p,
            Err(r) => {
                kiseki_httpd::consume_request(&mut s, kiseki_httpd::WRITE_TIMEOUT);
                return kiseki_httpd::reply(
                    &mut s,
                    &req.method,
                    r.status,
                    "text/plain",
                    r.message.as_bytes(),
                );
            }
        };
        let q = req.query();
        let r = if ws {
            feed.serve_websocket(s, &q)
        } else {
            feed.serve_range(s, &req.method, &q)
        };
        drop(place);
        return r;
    }
    kiseki_httpd::static_file(s, &req.method, &req.path, dir, crate::server::PLACEHOLDER)
}
