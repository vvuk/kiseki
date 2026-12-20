// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Monitor tab's feed against fake monitor servers in virtual time:
//! an in-memory byte pipe stands in for TCP (its reads wait through the
//! clock), and each fake server is a participant thread speaking
//! WebSocket (tungstenite's server) or raw bytes. Well-behaved, slow,
//! flooding, garbage, closing mid-message, wrong token, redirecting: no
//! hang, nothing past the caps, no panic, and the credential in no text.
//! Then the tab itself on the app: live, stale, refused, not configured,
//! its keys, and the real recorded stream drawn.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::feed::{self, Connector, Feed, FeedConfig, Link, Stream, Timing};
use kiseki_cli::monitor_cmd::Target;
use kiseki_telemetry::Record;
use kiseki_time::{Clock, Monitor};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tungstenite::Message;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// ---------------------------------------------------------------------
// The pipe.

#[derive(Default)]
struct Wire {
    to_client: VecDeque<u8>,
    to_server: VecDeque<u8>,
    client_gone: bool,
    server_gone: bool,
}

/// Bytes a direction holds before its writer waits (a socket's buffer).
const PIPE_CAP: usize = 256 * 1024;

/// One end of the pipe. The client's reads wait at most `poll` (then
/// `WouldBlock`, as a TCP read timeout); the server's wait for data.
pub(crate) struct End {
    m: Arc<Monitor<Wire>>,
    server: bool,
    poll: Option<Duration>,
}

impl Drop for End {
    fn drop(&mut self) {
        {
            let mut w = self.m.lock();
            if self.server {
                w.server_gone = true;
            } else {
                w.client_gone = true;
            }
        }
        self.m.notify_all();
    }
}

impl Read for End {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let server = self.server;
        let deadline = self.poll.map(|p| self.m.clock().now() + p);
        let got = self.m.wait_until(deadline, |w| {
            let (q, gone) = if server {
                (&mut w.to_server, w.client_gone)
            } else {
                (&mut w.to_client, w.server_gone)
            };
            if q.is_empty() && !gone {
                return None;
            }
            let n = buf.len().min(q.len());
            for (i, b) in q.drain(..n).enumerate() {
                buf[i] = b;
            }
            Some(n)
        });
        self.m.notify_all();
        got.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::WouldBlock))
    }
}

impl Write for End {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let server = self.server;
        let n = self.m.wait_until(None, |w| {
            let gone = if server { w.client_gone } else { w.server_gone };
            if gone {
                return Some(None);
            }
            let q = if server {
                &mut w.to_client
            } else {
                &mut w.to_server
            };
            let room = PIPE_CAP.saturating_sub(q.len());
            if room == 0 {
                return None;
            }
            let n = room.min(buf.len());
            q.extend(&buf[..n]);
            Some(Some(n))
        });
        self.m.notify_all();
        n.flatten()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Stream for End {}

/// What a fake server is given: its end of a new connection.
type Serve = Arc<dyn Fn(End) + Send + Sync>;

/// The fake servers' side: connections made, the request heads seen.
#[derive(Default)]
pub(crate) struct Seen {
    pub(crate) conns: AtomicUsize,
    pub heads: Mutex<Vec<String>>,
    pub addrs: Mutex<Vec<String>>,
}

/// A connector whose every connection is served by `serve` on its own
/// participant thread.
pub(crate) fn mem(clock: &Clock, serve: Serve, seen: Arc<Seen>) -> Connector {
    let clock = clock.clone();
    Arc::new(move |addr, _connect, poll| {
        seen.conns.fetch_add(1, Ordering::SeqCst);
        seen.addrs.lock().unwrap().push(addr.to_string());
        let m = Arc::new(Monitor::new(&clock, Wire::default()));
        let srv = End {
            m: m.clone(),
            server: true,
            poll: None,
        };
        let f = serve.clone();
        clock.spawn("fake-monitor", move || f(srv))?;
        Ok(Box::new(End {
            m,
            server: false,
            poll: Some(poll),
        }) as Box<dyn Stream>)
    })
}

// ---------------------------------------------------------------------
// The stream.

/// The recorded stream (`kiseki-monitor`'s sample of a simulated print).
pub(crate) fn sample() -> &'static Vec<Record> {
    static S: OnceLock<Vec<Record>> = OnceLock::new();
    S.get_or_init(|| {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kiseki-monitor/testdata/trident-sim-print.jsonl.gz");
        kiseki_monitor::recording::read_recording(&p).unwrap()
    })
}

fn hello_line() -> String {
    sample()
        .iter()
        .find(|r| matches!(r, Record::Hello(_)))
        .unwrap()
        .to_line()
}

/// The `i`-th snapshot of the sample with its number and time made `i`
/// and `i` / 20 s, so any count of them is one ordered stream.
fn snap_line(i: u64) -> String {
    let snaps: Vec<&Record> = sample()
        .iter()
        .filter(|r| matches!(r, Record::Snap(_)))
        .collect();
    let Record::Snap(s) = snaps[(i as usize) % snaps.len()] else {
        unreachable!()
    };
    let mut s = s.clone();
    s.seq = i + 1;
    s.t_s = i as f64 / 20.0;
    Record::Snap(s).to_line()
}

const BACKLOG_END: &str = r#"{"type":"backlog_end"}"#;

/// Accepts the handshake, noting the request's head; `Err` with this
/// status when the bearer is not `want` (when `want` is given).
struct Check {
    want: Option<String>,
    seen: Arc<Seen>,
}

impl tungstenite::handshake::server::Callback for Check {
    fn on_request(
        self,
        req: &tungstenite::handshake::server::Request,
        r: tungstenite::handshake::server::Response,
    ) -> Result<
        tungstenite::handshake::server::Response,
        tungstenite::handshake::server::ErrorResponse,
    > {
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        self.seen
            .heads
            .lock()
            .unwrap()
            .push(format!("{} {auth}", req.uri()));
        match &self.want {
            Some(w) if auth != format!("Bearer {w}") => Err(tungstenite::http::Response::builder()
                .status(401)
                .body(None)
                .unwrap()),
            _ => Ok(r),
        }
    }
}

/// A well-behaved feed: the hello, the newest `backlog` snapshots, the
/// backlog's end, then one new snapshot every 50 ms (`live` of them per
/// connection; then it stays open and silent). One stream across
/// connections, as a daemon's: a reconnect's backlog ends at the newest.
fn good(clock: &Clock, seen: &Arc<Seen>, want: Option<&str>, backlog: u64, live: u64) -> Serve {
    let clock = clock.clone();
    let seen = seen.clone();
    let want = want.map(str::to_string);
    let pos = Arc::new(std::sync::atomic::AtomicU64::new(backlog));
    Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: want.clone(),
                seen: seen.clone(),
            },
        ) else {
            return;
        };
        let mut send = |l: String| ws.send(Message::text(l)).is_ok();
        if !send(hello_line()) {
            return;
        }
        let end = pos.load(Ordering::SeqCst);
        for i in end.saturating_sub(backlog)..end {
            if !send(snap_line(i)) {
                return;
            }
        }
        if !send(BACKLOG_END.into()) {
            return;
        }
        for _ in 0..live {
            clock.sleep(ms(50));
            if !send(snap_line(pos.fetch_add(1, Ordering::SeqCst))) {
                return;
            }
        }
        // Silent and open until the client leaves.
        let _ = ws.read();
    })
}

fn cfg(credential: Option<&str>) -> FeedConfig {
    FeedConfig {
        target: Target::parse("printer.local:8780").unwrap(),
        credential: credential.map(str::to_string),
    }
}

fn start(clock: &Clock, serve: Serve, seen: &Arc<Seen>, credential: Option<&str>) -> Feed {
    feed::spawn_with(
        clock,
        cfg(credential),
        Timing::default(),
        mem(clock, serve, seen.clone()),
    )
    .unwrap()
}

fn drain(f: &Feed) -> Vec<Record> {
    let mut v = Vec::new();
    while let Some((r, _)) = f.next() {
        v.push(r);
    }
    v
}

fn why(l: &Link) -> String {
    match l {
        Link::Retrying { why, .. } | Link::Refused { why, .. } => why.clone(),
        l => format!("{l:?}"),
    }
}

// ---------------------------------------------------------------------
// The feed thread.

/// A well-behaved feed: every record handed over in order, the link
/// live, the credential sent only in the `Authorization` header with the
/// backlog's query, nothing dropped.
#[test]
fn a_good_feed_hands_over_every_record() {
    let clock = kiseki_time::World::new(1);
    let seen = Arc::new(Seen::default());
    let f = start(
        &clock,
        good(&clock, &seen, Some("tok"), 300, 40),
        &seen,
        Some("tok"),
    );
    clock.sleep(Duration::from_secs(3));
    assert!(matches!(f.link(), Link::Live { .. }), "{:?}", f.link());
    let got = drain(&f);
    assert_eq!(got.len(), 1 + 300 + 1 + 40, "{}", got.len());
    assert!(matches!(got[0], Record::Hello(_)));
    assert!(matches!(got[301], Record::BacklogEnd));
    assert_eq!(f.counters.dropped.load(Ordering::Relaxed), 0);
    assert_eq!(f.counters.garbage.load(Ordering::Relaxed), 0);
    let heads = seen.heads.lock().unwrap().clone();
    assert_eq!(
        heads,
        vec![format!("/monitor/ws{} Bearer tok", feed::QUERY)]
    );
    assert_eq!(
        seen.addrs.lock().unwrap().clone(),
        vec!["printer.local:8780"]
    );
    assert_eq!(seen.conns.load(Ordering::SeqCst), 1);
}

/// No credential: no header at all.
#[test]
fn no_credential_sends_no_header() {
    let clock = kiseki_time::World::new(2);
    let seen = Arc::new(Seen::default());
    let f = start(&clock, good(&clock, &seen, None, 5, 0), &seen, None);
    clock.sleep(Duration::from_secs(1));
    assert!(matches!(f.link(), Link::Live { .. }));
    assert_eq!(
        seen.heads.lock().unwrap().clone(),
        vec![format!("/monitor/ws{} ", feed::QUERY)]
    );
}

/// A wrong token is refused: said without the token, asked again only
/// after the refusal's wait (each refusal takes a turn of the daemon's
/// login throttle). The default password's refusal says what to pass.
#[test]
fn a_wrong_token_is_refused_and_asked_again_only_after_the_wait() {
    let clock = kiseki_time::World::new(3);
    let seen = Arc::new(Seen::default());
    let secret = "s3cret-wrong-token";
    let f = start(
        &clock,
        good(&clock, &seen, Some("right"), 5, 0),
        &seen,
        Some(secret),
    );
    clock.sleep(Duration::from_secs(1));
    let l = f.link();
    assert!(matches!(l, Link::Refused { .. }), "{l:?}");
    let w = why(&l);
    assert!(w.contains("401") && w.contains("--token-file"), "{w}");
    assert!(!w.contains(secret), "{w}");
    assert!(!format!("{l:?}").contains(secret));
    clock.sleep(Duration::from_secs(25));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 1);
    clock.sleep(Duration::from_secs(6));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 2);
    assert!(drain(&f).is_empty());
    drop(f);

    let seen = Arc::new(Seen::default());
    let dflt = kiseki_api::password_credential(kiseki_api::DEFAULT_PASSWORD);
    let f = start(
        &clock,
        good(&clock, &seen, Some("right"), 5, 0),
        &seen,
        Some(&dflt),
    );
    clock.sleep(Duration::from_secs(1));
    let w = why(&f.link());
    assert!(w.starts_with(kiseki_api::DEFAULT_REFUSED), "{w}");
    assert!(!w.contains(&dflt));
}

/// The credential is in no `Debug` and no state text.
#[test]
fn the_credential_is_in_no_debug_text() {
    let c = cfg(Some("s3cret-in-config"));
    let d = format!("{c:?}");
    assert!(!d.contains("s3cret"), "{d}");
    assert!(
        d.contains("(set)") && d.contains("ws://printer.local:8780/monitor/ws"),
        "{d}"
    );
}

/// A raw server: reads the request's head, then runs `then` on the
/// stream.
fn raw(seen: &Arc<Seen>, then: impl Fn(&mut End) + Send + Sync + 'static) -> Serve {
    let seen = seen.clone();
    Arc::new(move |mut e: End| {
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            match e.read(&mut b) {
                Ok(1) => head.push(b[0]),
                _ => return,
            }
        }
        seen.heads
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(&head).into_owned());
        then(&mut e);
    })
}

/// A redirect is said with where it points, and not followed: no other
/// address is asked.
#[test]
fn a_redirect_is_said_not_followed() {
    let clock = kiseki_time::World::new(4);
    let seen = Arc::new(Seen::default());
    let serve = raw(&seen, |e| {
        let _ = e.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: http://elsewhere:1/x\r\nContent-Length: 0\r\n\r\n",
        );
    });
    let f = start(&clock, serve, &seen, Some("tok"));
    clock.sleep(Duration::from_secs(40));
    let w = why(&f.link());
    assert!(matches!(f.link(), Link::Refused { .. }), "{w}");
    // Review finding 9: said, not advised (the credential would go there).
    assert!(
        w.contains("redirected to http://elsewhere:1/x") && w.contains("not followed"),
        "{w}"
    );
    assert!(!w.contains("--monitor-url"), "{w}");
    assert!(
        seen.addrs
            .lock()
            .unwrap()
            .iter()
            .all(|a| a == "printer.local:8780")
    );
    // Asked again after 30 s, not before.
    assert_eq!(seen.conns.load(Ordering::SeqCst), 2);
}

/// 404 (telemetry off) and 503 (busy) are said.
#[test]
fn not_found_and_busy_are_said() {
    let clock = kiseki_time::World::new(5);
    for (code, want, refused) in [
        ("404 Not Found", "no monitor feed here", true),
        ("503 Service Unavailable", "busy", false),
    ] {
        let seen = Arc::new(Seen::default());
        let head = format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\n\r\n");
        let serve = raw(&seen, move |e| {
            let _ = e.write_all(head.as_bytes());
        });
        let f = start(&clock, serve, &seen, None);
        clock.sleep(Duration::from_millis(500));
        let l = f.link();
        assert_eq!(matches!(l, Link::Refused { .. }), refused, "{l:?}");
        assert!(why(&l).contains(want), "{l:?}");
    }
}

/// A server that answers the handshake slowly (a byte a second) or
/// without end is given up at the connect wait or the size limit, and
/// asked again with a growing back-off.
#[test]
fn a_slow_or_endless_handshake_is_given_up() {
    let clock = kiseki_time::World::new(6);
    let seen = Arc::new(Seen::default());
    let c2 = clock.clone();
    let serve = raw(&seen, move |e| {
        for b in b"HTTP/1.1 101 Switching Protocols\r\n".iter().cycle() {
            if e.write_all(&[*b]).is_err() {
                return;
            }
            c2.sleep(Duration::from_secs(1));
        }
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_millis(2500));
    let w = why(&f.link());
    assert!(w.contains("took too long"), "{w}");
    // Attempts at 0, 3 (2 s + 1 s), 7 (+2 s), 13 (+4 s): four by 14 s.
    clock.sleep(Duration::from_secs(12));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 4);
    drop(f);

    let seen = Arc::new(Seen::default());
    let serve = raw(&seen, |e| {
        let _ = e.write_all(b"HTTP/1.1 101 Switching Protocols\r\n");
        let line = [b'x'; 1000];
        loop {
            if e.write_all(b"X-Pad: ").is_err()
                || e.write_all(&line).is_err()
                || e.write_all(b"\r\n").is_err()
            {
                return;
            }
        }
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_millis(500));
    let w = why(&f.link());
    assert!(w.contains("too long"), "{w}");
}

/// Connected, then silent, or a message that never completes (a byte
/// every second): after 10 s without a complete message the connection
/// is made again.
#[test]
fn a_silent_or_trickling_feed_is_connected_again() {
    let clock = kiseki_time::World::new(7);
    for trickle in [false, true] {
        let seen = Arc::new(Seen::default());
        let c2 = clock.clone();
        let s2 = seen.clone();
        let serve: Serve = Arc::new(move |e: End| {
            let Ok(mut ws) = tungstenite::accept_hdr(
                e,
                Check {
                    want: None,
                    seen: s2.clone(),
                },
            ) else {
                return;
            };
            let _ = ws.send(Message::text(hello_line()));
            if !trickle {
                let _ = ws.read();
                return;
            }
            // A text frame of 100 bytes, sent a byte a second.
            let mut frame = vec![0x81u8, 100];
            frame.extend([b'{'; 100]);
            let s = ws.get_mut();
            for b in frame {
                if s.write_all(&[b]).is_err() {
                    return;
                }
                c2.sleep(Duration::from_secs(1));
            }
        });
        let f = start(&clock, serve, &seen, None);
        clock.sleep(Duration::from_secs(5));
        assert!(matches!(f.link(), Link::Live { .. }), "{:?}", f.link());
        assert_eq!(drain(&f).len(), 1);
        clock.sleep(Duration::from_secs(6));
        let w = why(&f.link());
        assert!(w.contains("no complete message for 10 s"), "{trickle}: {w}");
        clock.sleep(Duration::from_secs(2));
        assert_eq!(seen.conns.load(Ordering::SeqCst), 2, "{trickle}");
    }
}

/// A flood: a backlog past its cap, then live records far past the rate.
/// What is taken stays within the caps (backlog, rate, channel), the
/// rest is counted dropped, and the thread keeps up.
#[test]
fn a_flood_is_capped_and_counted() {
    let clock = kiseki_time::World::new(8);
    let seen = Arc::new(Seen::default());
    let c2 = clock.clone();
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        // One snapshot over and over (the feed thread does not look at
        // the numbers).
        let snap = snap_line(1);
        for _ in 0..6000 {
            if ws.send(Message::text(snap.clone())).is_err() {
                return;
            }
        }
        let _ = ws.send(Message::text(BACKLOG_END));
        // 20 records a millisecond: 20,000 a second.
        loop {
            for _ in 0..20 {
                if ws.send(Message::text(snap.clone())).is_err() {
                    return;
                }
            }
            c2.sleep(ms(1));
        }
    });
    let f = start(&clock, serve, &seen, None);
    // Nobody drains for 5 s: the channel holds at most its caps (the
    // thread stops reading meanwhile).
    clock.sleep(Duration::from_secs(5));
    let first = drain(&f);
    assert!(first.len() <= feed::CHANNEL, "{}", first.len());
    let max = f.counters.queued_max.load(Ordering::SeqCst);
    assert!(max <= feed::CHANNEL_BYTES, "{max}");
    // Drained every 100 ms (as the app's polls) for 10 s.
    let mut taken = first.len();
    let t0 = clock.now();
    while clock.elapsed(t0) < Duration::from_secs(10) {
        clock.sleep(ms(100));
        taken += drain(&f).len();
    }
    // The backlog's cap and its end, then 200 a second over 15 s.
    let most = feed::MAX_BACKLOG as usize + 2 + 200 * 16;
    assert!(taken <= most, "{taken} > {most}");
    // The backlog past its cap, then the live records past the rate.
    assert!(f.counters.dropped.load(Ordering::Relaxed) > 50_000);
    assert!(f.counters.queued_max.load(Ordering::SeqCst) <= feed::CHANNEL_BYTES);
    assert_eq!(f.counters.taken.load(Ordering::Relaxed) as usize, taken);
    assert!(matches!(f.link(), Link::Live { .. }), "{:?}", f.link());
    assert_eq!(seen.conns.load(Ordering::SeqCst), 1);
}

/// Garbage: text that is no record, binary, then a record; a message
/// over the size cap ends the connection, which is made again.
#[test]
fn garbage_is_counted_and_an_oversized_message_reconnects() {
    let clock = kiseki_time::World::new(9);
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(
            kiseki_monitor::feed::MonitorStatus::default().to_line(),
        ));
        let _ = ws.send(Message::text("not json"));
        let _ = ws.send(Message::text(r#"{"type":"nope"}"#));
        let _ = ws.send(Message::binary(vec![0u8, 1, 2]));
        let _ = ws.send(Message::text(hello_line()));
        let _ = ws.send(Message::text("x".repeat(feed::MAX_MESSAGE + 10)));
        let _ = ws.read();
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_millis(500));
    let got = drain(&f);
    assert_eq!(got.len(), 1);
    assert!(matches!(got[0], Record::Hello(_)));
    assert_eq!(f.counters.garbage.load(Ordering::Relaxed), 3);
    let w = why(&f.link());
    assert!(w.contains("a message over"), "{w}");
    // Asked again after 1 s, then 2 s (a connection that fails at once
    // keeps backing off): two by 2.5 s.
    clock.sleep(Duration::from_secs(2));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 2);
}

/// Not a WebSocket server at all (garbage for an answer), and a server
/// that closes mid-message: retried with back-off, never a panic.
#[test]
fn garbage_answers_and_a_close_mid_message_are_retried() {
    let clock = kiseki_time::World::new(10);
    let seen = Arc::new(Seen::default());
    let serve = raw(&seen, |e| {
        let _ = e.write_all(b"\x00\xffSSH-2.0-nope\r\n\r\n");
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_millis(500));
    assert!(matches!(f.link(), Link::Retrying { .. }), "{:?}", f.link());
    drop(f);

    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        // Half a frame, then gone.
        let _ = ws.get_mut().write_all(&[0x81, 100, b'{', b'"']);
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_millis(500));
    let w = why(&f.link());
    assert!(matches!(f.link(), Link::Retrying { .. }), "{w}");
    assert!(w.contains("closed") || w.contains("bad data"), "{w}");
    assert_eq!(drain(&f).len(), 1);
    // Back-off 1, 2, 4 s: four attempts by 8 s.
    clock.sleep(Duration::from_secs(8));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 4);
}

/// Dropping the feed (the TUI leaves) ends its thread, even with the
/// server stalled mid-handshake.
#[test]
fn dropping_the_feed_ends_its_thread() {
    let clock = kiseki_time::World::new(11);
    let seen = Arc::new(Seen::default());
    let serve = raw(&seen, |e| {
        let mut b = [0u8; 1];
        let _ = e.read(&mut b);
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(ms(300));
    let world = clock.world().unwrap().clone();
    assert!(
        world
            .participants()
            .iter()
            .any(|p| p.contains("ks-tui-monitor"))
    );
    drop(f);
    clock.sleep(Duration::from_secs(1));
    assert!(
        !world
            .participants()
            .iter()
            .any(|p| p.contains("ks-tui-monitor")),
        "{:?}",
        world.participants()
    );
}

// ---------------------------------------------------------------------
// The tab on the app.

use crate::panel::{KeyId, PanelId, View};
use crate::shell::Tab;
use crate::tests_dash::Tui;
use kiseki_cli::term::TermEvent;

fn on_monitor(a: &mut Tui, focus: usize, view: View) {
    a.screen.tab = Tab::Monitor;
    let b = a.screen.board_mut().unwrap();
    b.focus = focus;
    b.zoom = view == View::Zoomed;
}

/// An app on the Monitor tab whose feed is `serve`.
fn monitor_app(
    serve: impl FnOnce(&Clock, &Arc<Seen>) -> Serve,
    cred: Option<&str>,
) -> (Tui, Clock, Arc<Seen>) {
    let (mut a, clock) = crate::tests_dash::app(crate::dump::DashFixture::Idle, (140, 42));
    let seen = Arc::new(Seen::default());
    a.feed_connector = mem(&clock, serve(&clock, &seen), seen.clone());
    a.set_monitor(Some(cfg(cred)));
    on_monitor(&mut a, 0, View::Basic);
    (a, clock, seen)
}

fn screen(a: &Tui) -> String {
    crate::dump::text(a.terminal().backend().buffer()).join("\n")
}

fn run(a: &mut Tui, clock: &Clock, d: Duration) {
    let t0 = clock.now();
    while clock.elapsed(t0) < d {
        clock.sleep(ms(100));
        let _ = a.poll_input();
    }
}

/// The feed starts only once the tab is shown; then live, then stale
/// (dimmed, labelled) when the feed stops, and live again on the same
/// stream without the display saying the daemon restarted.
#[test]
fn the_tab_goes_live_then_stale_then_live() {
    let (mut a, clock, seen) = monitor_app(|c, s| good(c, s, None, 200, 100), None);
    a.screen.tab = Tab::Dashboard;
    run(&mut a, &clock, Duration::from_secs(2));
    assert_eq!(
        seen.conns.load(Ordering::SeqCst),
        0,
        "connected before the tab was shown"
    );
    a.screen.tab = Tab::Monitor;
    run(&mut a, &clock, Duration::from_secs(3));
    let s = screen(&a);
    assert!(s.contains("Queue health") && s.contains("1m · live"), "{s}");
    let hello = a.screen.extra.mon.hello();
    assert!(s.contains(&hello.devices[0].name), "{s}");
    assert!(!s.contains("STALE"), "{s}");
    // The server sends its 100 live records over 5 s, then is silent.
    run(&mut a, &clock, Duration::from_secs(5));
    let s = screen(&a);
    assert!(s.contains("STALE: no data for"), "{s}");
    // Paused, then the feed reconnects (10 s silent) to the same stream.
    a.handle(
        TermEvent::Key(kiseki_cli::editor::Key::Char(' ')),
        clock.now(),
    );
    assert!(a.screen.extra.mon.paused_at.is_some());
    run(&mut a, &clock, Duration::from_secs(10));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 2);
    assert!(a.screen.extra.mon.reset_note.is_none());
    assert!(
        a.screen.extra.mon.paused_at.is_some(),
        "the pause was cleared"
    );
    let s = screen(&a);
    assert!(!s.contains("restarted"), "{s}");
    assert!(s.contains("paused"), "{s}");
}

/// Refused: the tab says so and what to pass, never the token.
#[test]
fn a_refused_feed_is_said_without_the_token() {
    let secret = "s3cret-screen-token";
    let (mut a, clock, _seen) = monitor_app(|c, s| good(c, s, Some("right"), 5, 0), Some(secret));
    run(&mut a, &clock, Duration::from_secs(1));
    for focus in 0..6 {
        for view in [View::Basic, View::Zoomed] {
            on_monitor(&mut a, focus, view);
            a.draw();
            let s = screen(&a);
            assert!(s.contains("refused"), "{s}");
            assert!(!s.contains(secret), "{s}");
        }
    }
    assert!(screen(&a).contains("--token-file"));
}

/// No monitor: the tab says what to pass.
#[test]
fn no_monitor_configured_says_what_to_pass() {
    let (mut a, _clock) = crate::tests_dash::app(crate::dump::DashFixture::Idle, (140, 42));
    a.set_monitor(None);
    on_monitor(&mut a, 0, View::Basic);
    a.draw();
    let s = screen(&a);
    assert!(
        s.contains("No monitor configured") && s.contains("--monitor-url"),
        "{s}"
    );
}

/// Every key on the Monitor tab, in every panel, basic and zoomed, with
/// data: no panel key sends, asks or opens a field (each is `None` or a
/// display change), and no press hands the session anything to send.
#[test]
fn no_key_on_the_monitor_tab_sends_anything() {
    let (mut a, clock, _seen) = monitor_app(|c, s| good(c, s, None, 400, 40), None);
    run(&mut a, &clock, Duration::from_secs(2));
    assert!(a.screen.extra.mon.hist.latest().is_some());
    let n = a.screen.board_of(Tab::Monitor).unwrap().panels.len();
    assert_eq!(n, 6);
    let mut evs: Vec<TermEvent> = KeyId::every()
        .into_iter()
        .map(|k| match k {
            KeyId::Char(c) => TermEvent::Key(kiseki_cli::editor::Key::Char(c)),
            KeyId::Up => TermEvent::Key(kiseki_cli::editor::Key::Up),
            KeyId::Down => TermEvent::Key(kiseki_cli::editor::Key::Down),
            KeyId::Left => TermEvent::Key(kiseki_cli::editor::Key::Left),
            KeyId::Right => TermEvent::Key(kiseki_cli::editor::Key::Right),
            KeyId::Enter => TermEvent::Key(kiseki_cli::editor::Key::Enter),
            KeyId::PageUp => TermEvent::PageUp,
            KeyId::PageDown => TermEvent::PageDown,
        })
        .collect();
    evs.push(TermEvent::Key(kiseki_cli::editor::Key::Tab));
    for focus in 0..n {
        for view in [View::Basic, View::Zoomed] {
            for k in KeyId::every() {
                on_monitor(&mut a, focus, view);
                let now = clock.now();
                let s = &mut a.screen;
                let cx = crate::shell::cx_parts(
                    s.blocked(),
                    s.live_doc().map(|d| d.summary),
                    s.stale(),
                    s.objs.as_ref(),
                    &s.theme,
                    now,
                    &s.hist,
                    &s.model,
                    &s.extra,
                );
                let b = crate::shell::board_in(&mut s.dash, &mut s.others, Tab::Monitor).unwrap();
                let p = &mut b.panels[focus];
                assert!(p.id().monitor());
                let e = p.act(k, &cx, view);
                assert!(
                    matches!(
                        e,
                        crate::panel::Effect::None | crate::panel::Effect::Monitor(_)
                    ),
                    "{:?} {view:?} {k:?}: {e:?}",
                    p.id()
                );
            }
            for e in &evs {
                on_monitor(&mut a, focus, view);
                a.screen.question = None;
                a.screen.field = None;
                a.screen.line_open = false;
                a.screen.line_focus = false;
                let got = a.handle(*e, clock.now());
                assert!(
                    !crate::tests_dash::sends(&got),
                    "{focus} {view:?} {e:?} sent {got:?}"
                );
            }
        }
    }
}

/// The display keys: pause, window, cursor (moving it pauses), device,
/// events scroll; the cursor's read-out shows.
#[test]
fn the_display_keys_change_only_the_display() {
    use kiseki_cli::editor::Key;
    let (mut a, clock, _seen) = monitor_app(|c, s| good(c, s, None, 1200, 0), None);
    run(&mut a, &clock, Duration::from_secs(1));
    let m = &a.screen.extra.mon;
    assert!(m.paused_at.is_none() && m.cursor.is_none());
    assert_eq!(m.span_s(), 60.0);
    a.handle(TermEvent::Key(Key::Char(']')), clock.now());
    assert_eq!(a.screen.extra.mon.span_s(), 120.0);
    a.handle(TermEvent::Key(Key::Char('[')), clock.now());
    a.handle(TermEvent::Key(Key::Char('[')), clock.now());
    a.handle(TermEvent::Key(Key::Char('[')), clock.now());
    assert_eq!(a.screen.extra.mon.span_s(), 10.0);
    a.handle(TermEvent::Key(Key::Left), clock.now());
    let m = &a.screen.extra.mon;
    assert!(m.paused_at.is_some() && m.cursor.is_some());
    a.draw();
    assert!(screen(&a).contains("at -0.2 s"), "{}", screen(&a));
    a.handle(TermEvent::Key(Key::Right), clock.now());
    assert!(a.screen.extra.mon.cursor.is_none());
    a.handle(TermEvent::Key(Key::Char(' ')), clock.now());
    assert!(a.screen.extra.mon.paused_at.is_none());
}

/// The recorded stream of a simulated print, drawn at every size and in
/// every panel, basic and zoomed, without a panic; the values the stream
/// carries are shown.
#[test]
fn the_recorded_stream_is_drawn_at_every_size() {
    let (mut a, clock) = crate::tests_dash::app(crate::dump::DashFixture::Idle, (140, 42));
    a.set_monitor(Some(cfg(None)));
    let now = clock.now();
    for r in sample() {
        let l: Arc<str> = Arc::from(r.to_line().as_str());
        a.screen.extra.mon.push(r.clone(), l, now);
    }
    a.screen.extra.mon.link = Link::Live { since: now };
    for (w, h) in [(200, 60), (140, 42), (100, 30), (80, 24), (40, 12), (12, 5)] {
        a.terminal_mut().backend_mut().resize(w, h);
        for focus in 0..6 {
            for view in [View::Basic, View::Zoomed] {
                on_monitor(&mut a, focus, view);
                a.draw();
            }
        }
    }
    a.terminal_mut().backend_mut().resize(140, 42);
    on_monitor(&mut a, 0, View::Basic);
    a.draw();
    let s = screen(&a);
    for t in [
        "Queue health",
        "Toolhead speed",
        "Segment queues",
        "Heaters",
        "Links and clocks",
        "Events",
    ] {
        assert!(s.contains(t), "{t}: {s}");
    }
    let _ = PanelId::MonQueue;
}

/// A different hello (the daemon restarted) is a new stream: the
/// history starts again and a pause is cleared, said in Events.
#[test]
fn a_new_hello_starts_again_and_clears_the_pause() {
    let clock = kiseki_time::World::new(12);
    let now = clock.now();
    let mut m = crate::monitor::Mon {
        url: Some("ws://h:1/monitor/ws".into()),
        ..Default::default()
    };
    let push = |m: &mut crate::monitor::Mon, l: String| {
        m.push(Record::from_line(&l).unwrap(), Arc::from(l.as_str()), now);
    };
    push(&mut m, hello_line());
    for i in 0..100 {
        push(&mut m, snap_line(i));
    }
    m.act(crate::monitor::MonAct::Pause);
    // The same hello again (a reconnect) and its backlog: kept.
    push(&mut m, hello_line());
    for i in 50..100 {
        push(&mut m, snap_line(i));
    }
    push(&mut m, BACKLOG_END.into());
    assert!(m.paused_at.is_some() && m.reset_note.is_none());
    assert_eq!(m.hist.latest().unwrap().seq, 100);
    // Another hello: a new stream.
    let Record::Hello(mut h) = Record::from_line(&hello_line()).unwrap() else {
        unreachable!()
    };
    h.printer += "-restarted";
    push(&mut m, Record::Hello(h).to_line());
    assert!(m.paused_at.is_none() && m.reset_note.is_some());
    assert!(m.hist.latest().is_none());
}

/// The TCP connector against `ks-printer replay` serving the recorded
/// stream (real time, bounded at 20 s): the hello, the backlog's end and
/// snapshots arrive, and the link is live.
#[test]
fn the_tcp_feed_reads_a_replay() {
    let mut o = kiseki_printer::replay::ReplayOptions::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kiseki-monitor/testdata/trident-sim-print.jsonl.gz"),
    );
    o.speed = 20.0;
    o.addr = "127.0.0.1:0".into();
    let r = kiseki_printer::replay::start(&o).unwrap();
    let clock = Clock::real();
    let f = feed::spawn(
        &clock,
        FeedConfig {
            target: Target::parse(&r.addr.to_string()).unwrap(),
            credential: None,
        },
        Timing::default(),
    )
    .unwrap();
    let (mut hello, mut end, mut snaps) = (false, false, 0);
    let t0 = clock.now();
    while clock.elapsed(t0) < Duration::from_secs(20) && !(hello && end && snaps > 20) {
        match f.next() {
            Some((Record::Hello(_), _)) => hello = true,
            Some((Record::BacklogEnd, _)) => end = true,
            Some((Record::Snap(_), _)) => snaps += 1,
            Some(_) => {}
            None => clock.sleep(ms(20)),
        }
    }
    let live = matches!(f.link(), Link::Live { .. });
    drop(f);
    r.stop();
    assert!(
        hello && end && snaps > 20 && live,
        "{hello} {end} {snaps} {live}"
    );
}

// ---------------------------------------------------------------------
// Fix round of the stage 4 review (`tui-shots/stage4/REVIEW.md`). The
// `rv_` tests are the reviewer's experiments, kept as they failed on the
// reviewed branch.

/// A server that sends the hello, then a text frame of 1,000 bytes a byte
/// every 100 ms (faster than the 250 ms read poll, so no read times out).
fn fast_trickle(clock: &Clock, seen: &Arc<Seen>) -> Serve {
    let c2 = clock.clone();
    let s2 = seen.clone();
    Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        let mut frame = vec![0x81u8, 126, 0x03, 0xe8];
        frame.extend([b'{'; 1000]);
        let s = ws.get_mut();
        for b in frame {
            if s.write_all(&[b]).is_err() {
                return;
            }
            c2.sleep(ms(100));
        }
    })
}

/// Review finding 2: a message trickled faster than the read poll: the
/// connection is given up 10 s after the last complete message.
#[test]
fn rv_fast_trickle_is_connected_again() {
    let clock = kiseki_time::World::new(70);
    let seen = Arc::new(Seen::default());
    let f = start(&clock, fast_trickle(&clock, &seen), &seen, None);
    clock.sleep(Duration::from_secs(5));
    assert!(matches!(f.link(), Link::Live { .. }), "{:?}", f.link());
    let mut given_up = None;
    for s in 6..=40u64 {
        clock.sleep(Duration::from_secs(1));
        if !matches!(f.link(), Link::Live { .. }) || seen.conns.load(Ordering::SeqCst) > 1 {
            given_up = Some(s);
            break;
        }
    }
    assert!(
        given_up.is_some_and(|s| s <= 12),
        "still live at 40 s with no complete message since 0 s: given_up={given_up:?}, conns={}",
        seen.conns.load(Ordering::SeqCst)
    );
    assert!(why(&f.link()).contains("no complete message for 10 s"));
}

/// Review finding 2: the same trickle; dropping the feed ends the thread
/// within a read poll.
#[test]
fn rv_fast_trickle_drop_ends_the_thread() {
    let clock = kiseki_time::World::new(71);
    let seen = Arc::new(Seen::default());
    let f = start(&clock, fast_trickle(&clock, &seen), &seen, None);
    clock.sleep(Duration::from_secs(2));
    let world = clock.world().unwrap().clone();
    drop(f);
    clock.sleep(feed::Timing::default().poll + ms(50));
    assert!(
        !world
            .participants()
            .iter()
            .any(|p| p.contains("ks-tui-monitor")),
        "feed thread alive a poll after the drop: {:?}",
        world.participants()
    );
}

fn rv_snap(seq: u64, t_s: f64, temp: f64) -> String {
    let Record::Snap(mut s) = Record::from_line(&snap_line(seq)).unwrap() else {
        unreachable!()
    };
    s.seq = seq;
    s.t_s = t_s;
    if let Some(h) = s.heaters.get_mut(0) {
        h.temp_c = Some(temp);
    }
    Record::Snap(s).to_line()
}

fn push_to(m: &mut crate::monitor::Mon, l: String, now: std::time::Instant) {
    m.push(Record::from_line(&l).unwrap(), Arc::from(l.as_str()), now);
}

/// Review finding 3: a restarted daemon (same config, so the same hello)
/// that ran longer than the first session before the reconnect: the two
/// runs are not merged; the pause is released and the reason said without
/// claiming a restart.
#[test]
fn rv_a_restart_with_the_same_hello_is_not_merged() {
    let clock = kiseki_time::World::new(72);
    let now = clock.now();
    let mut m = crate::monitor::Mon {
        url: Some("ws://h:1/monitor/ws".into()),
        ..Default::default()
    };
    push_to(&mut m, hello_line(), now);
    for i in 1..=1000u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 200.0), now);
    }
    m.act(crate::monitor::MonAct::Pause);
    push_to(&mut m, hello_line(), now);
    for i in 1201..=2400u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 25.0), now);
    }
    push_to(&mut m, BACKLOG_END.into(), now);
    for i in 2401..=2420u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 25.0), now);
    }
    let temps: Vec<f64> = m
        .hist
        .window(m.hist.latest().unwrap().t_s, 1800.0)
        .iter()
        .filter_map(|s| s.heaters.first().and_then(|h| h.temp_c))
        .collect();
    let hot = temps.iter().filter(|t| **t > 100.0).count();
    let cold = temps.len() - hot;
    assert!(
        hot == 0 || cold == 0,
        "one history holds both daemon runs: {hot} snapshots of the first run, {cold} of \
         the second; reset_note={:?}, paused_at={:?}",
        m.reset_note,
        m.paused_at
    );
    assert_eq!(hot, 0);
    let note = m.reset_note.clone().unwrap();
    assert!(
        note.starts_with("feed reconnected") && note.contains("pause was cleared"),
        "{note}"
    );
    assert!(!note.contains("restarted"), "{note}");
    assert!(m.paused_at.is_none());
}

/// Review finding 3: the daemon restarted and the reconnect came sooner
/// (new seq below the held one): its backlog is not skipped, and the old
/// run's data is never shown as live meanwhile.
#[test]
fn rv_a_quick_restart_backlog_is_skipped_and_shown_live() {
    let clock = kiseki_time::World::new(73);
    let now = clock.now();
    let mut m = crate::monitor::Mon {
        url: Some("ws://h:1/monitor/ws".into()),
        link: Link::Live { since: now },
        ..Default::default()
    };
    push_to(&mut m, hello_line(), now);
    push_to(&mut m, BACKLOG_END.into(), now);
    for i in 1..=2000u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 200.0), now);
    }
    assert_eq!(m.state(now), crate::monitor::FeedState::Live);
    // New daemon, 30 s old: backlog seq 1..=600.
    push_to(&mut m, hello_line(), now);
    for i in 1..=600u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 25.0), now);
    }
    let latest = m.hist.latest().unwrap();
    let st = m.state(now);
    assert!(
        !(st == crate::monitor::FeedState::Live && latest.seq == 2000),
        "the new daemon's 30 s backlog was skipped and the old run's data is shown as {st:?} \
         (latest seq {}, heater {:?})",
        latest.seq,
        latest.heaters.first().and_then(|h| h.temp_c)
    );
    // The backlog ends: the new run's backlog is the history.
    push_to(&mut m, BACKLOG_END.into(), now);
    let latest = m.hist.latest().unwrap();
    assert_eq!(latest.seq, 600);
    assert_eq!(latest.heaters[0].temp_c, Some(25.0));
    let note = m.reset_note.clone().unwrap();
    assert!(note.contains("the feed's sequence went back"), "{note}");
    // Nothing live until a live record adds data.
    assert_ne!(m.state(now), crate::monitor::FeedState::Live);
    push_to(&mut m, rv_snap(601, 30.05, 25.0), now);
    assert_eq!(m.state(now), crate::monitor::FeedState::Live);
}

/// Review finding 6: the whole backlog asked for (1,800 records) is taken
/// through the app: the feed waits for room rather than drop it.
#[test]
fn rv_a_full_backlog_is_taken_whole() {
    let (mut a, clock, _seen) = monitor_app(|c, s| good(c, s, None, 1800, 20), None);
    run(&mut a, &clock, Duration::from_secs(3));
    let m = &a.screen.extra.mon;
    assert_eq!(
        m.dropped,
        0,
        "dropped {} of a 1,800-record backlog; history holds {} (hist dropped {})",
        m.dropped,
        m.hist.window(m.hist.latest().unwrap().t_s, 1800.0).len(),
        m.hist.dropped
    );
    assert_eq!(m.hist.latest().unwrap().seq, 1820);
}

/// Review finding 3: a reconnect continues the history only on a record
/// in common (same `seq`, same line); a backlog that differs at the held
/// `seq`, or passes it without one in common, is a new stream.
#[test]
fn a_reconnect_continues_only_on_a_record_in_common() {
    let clock = kiseki_time::World::new(74);
    let now = clock.now();
    let fresh = || {
        let mut m = crate::monitor::Mon {
            url: Some("ws://h:1/monitor/ws".into()),
            ..Default::default()
        };
        push_to(&mut m, hello_line(), now);
        for i in 1..=100u64 {
            push_to(&mut m, rv_snap(i, i as f64 / 20.0, 200.0), now);
        }
        push_to(&mut m, BACKLOG_END.into(), now);
        m
    };
    // In common at seq 80: kept; 81..=100 skipped, 101.. appended.
    let mut m = fresh();
    push_to(&mut m, hello_line(), now);
    for i in 80..=110u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 200.0), now);
    }
    push_to(&mut m, BACKLOG_END.into(), now);
    assert!(m.reset_note.is_none(), "{:?}", m.reset_note);
    assert_eq!(m.hist.window(1e9, 1e9).len(), 110);
    assert_eq!(m.hist.latest().unwrap().seq, 110);
    // The held seq again with other content: a new stream.
    let mut m = fresh();
    push_to(&mut m, hello_line(), now);
    for i in 90..=100u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 25.0), now);
    }
    assert!(m.reset_note.is_some());
    assert_eq!(m.hist.window(1e9, 1e9).len(), 11);
    // Past the held seq with nothing in common: a new stream.
    let mut m = fresh();
    push_to(&mut m, hello_line(), now);
    push_to(&mut m, rv_snap(150, 7.5, 25.0), now);
    let note = m.reset_note.clone().unwrap();
    assert!(note.contains("do not continue"), "{note}");
    // A sequence that goes back within a stream: said as that.
    let mut m = fresh();
    push_to(&mut m, rv_snap(5, 0.25, 25.0), now);
    let note = m.reset_note.clone().unwrap();
    assert!(
        note.contains("sequence went back") && !note.contains("restarted"),
        "{note}"
    );
}

/// Review finding 7: "live" only when a record that adds data arrived
/// within 2 s after the backlog; a connected feed with no snapshot says
/// so rather than "Connecting".
#[test]
fn only_new_data_reads_live() {
    let clock = kiseki_time::World::new(75);
    let now = clock.now();
    let mut m = crate::monitor::Mon {
        url: Some("ws://h:1/monitor/ws".into()),
        link: Link::Live { since: now },
        ..Default::default()
    };
    push_to(&mut m, hello_line(), now);
    assert_eq!(m.state(now), crate::monitor::FeedState::Waiting);
    for i in 1..=50u64 {
        push_to(&mut m, rv_snap(i, i as f64 / 20.0, 25.0), now);
    }
    assert!(matches!(
        m.state(now),
        crate::monitor::FeedState::Stale { age: None, .. }
    ));
    push_to(&mut m, BACKLOG_END.into(), now);
    push_to(&mut m, rv_snap(51, 2.55, 25.0), now);
    assert_eq!(m.state(now), crate::monitor::FeedState::Live);
    // The link lost: not live, however fresh the data (review M3).
    let live = m.link.clone();
    for down in [
        Link::Retrying {
            why: "the connection closed".into(),
            next: now,
        },
        Link::Refused {
            why: "401".into(),
            next: now,
        },
        Link::Connecting,
    ] {
        m.link = down;
        assert!(
            matches!(m.state(now), crate::monitor::FeedState::Stale { .. }),
            "{:?}",
            m.state(now)
        );
    }
    m.link = live;
    // 3 s later an event repeated (already held): not new data.
    let later = now + Duration::from_secs(3);
    let ev = r#"{"type":"event","t_s":1.0,"level":"info","source":"machine","message":"x"}"#;
    push_to(&mut m, ev.into(), now);
    push_to(&mut m, ev.into(), later);
    assert!(matches!(
        m.state(later),
        crate::monitor::FeedState::Stale { .. }
    ));
}

/// Review finding 1: a flood of records as large as the feed lets
/// through (fat snapshots: rejected before they are parsed; padded
/// snapshots; events with long text), through the app for 8 s: the
/// channel, and what the tab holds, stay within their parts of
/// [`crate::monitor::FEED_BUDGET`].
#[test]
fn a_fat_flood_stays_within_the_budget() {
    let serve = |clock: &Clock, seen: &Arc<Seen>| -> Serve {
        let c2 = clock.clone();
        let s2 = seen.clone();
        Arc::new(move |e: End| {
            let Ok(mut ws) = tungstenite::accept_hdr(
                e,
                Check {
                    want: None,
                    seen: s2.clone(),
                },
            ) else {
                return;
            };
            let _ = ws.send(Message::text(hello_line()));
            let _ = ws.send(Message::text(BACKLOG_END));
            let room = feed::MAX_MESSAGE - 200;
            // Devices of `{}` and of `[]` (parsed as a default device):
            // over the container count.
            let mut fat = snap_line(1);
            let at = fat.find("\"devices\":[").unwrap() + 11;
            fat.insert_str(at, &"{},".repeat(room / 3 - fat.len() / 3));
            let mut arr = snap_line(2);
            let at = arr.find("\"devices\":[").unwrap() + 11;
            arr.insert_str(at, &"[],".repeat(room / 3 - arr.len() / 3));
            let pad_text = "p".repeat(room - 4000);
            let (lw, mw) = ("w".repeat(1000), "m".repeat(room - 1200));
            let mut seq = 3u64;
            loop {
                // A valid snapshot padded with a field the stream does not
                // have, and an event with long text.
                let mut pad = snap_line(seq);
                pad.insert_str(1, &format!("\"pad\":\"{pad_text}\","));
                let ev = format!(
                    r#"{{"type":"event","t_s":{seq},"level":"{lw}","source":"s{seq}","message":"{mw}"}}"#
                );
                for l in [fat.clone(), arr.clone(), pad, ev] {
                    if ws.send(Message::text(l)).is_err() {
                        return;
                    }
                }
                seq += 1;
                c2.sleep(ms(10));
            }
        })
    };
    let (mut a, clock, _seen) = monitor_app(serve, None);
    let mut most = 0;
    let t0 = clock.now();
    while clock.elapsed(t0) < Duration::from_secs(8) {
        run(&mut a, &clock, ms(500));
        most = most.max(a.screen.extra.mon.held());
    }
    let m = &a.screen.extra.mon;
    assert!(m.garbage > 500, "fat snapshots refused: {}", m.garbage);
    assert!(m.hist.latest().is_some());
    assert!(m.hist.events.len() > 100);
    let cut = m.hist.events.back().unwrap();
    assert!(cut.message.len() <= feed::EVENT_TEXT && cut.level.len() <= feed::EVENT_WORD);
    let limit = crate::monitor::BUDGET + crate::monitor::EVENTS_BYTES;
    assert!(most <= limit, "held {most} > {limit}");
    assert!(
        most > crate::monitor::BUDGET / 2,
        "the flood filled it: {most}"
    );
    let f = a.feed_counters().unwrap();
    let q = f.queued_max.load(Ordering::SeqCst);
    assert!(q <= feed::CHANNEL_BYTES, "channel {q}");
}

/// The budget's parts hold for the largest records the feed lets
/// through, and add up to the figure the docs give (42 MiB).
#[test]
fn the_budget_parts_hold() {
    use crate::monitor::{EVENT_MAX, EVENTS_BYTES, FEED_BUDGET, IN_FLIGHT};
    assert_eq!(FEED_BUDGET, 42 << 20);
    const { assert!(2 * kiseki_monitor::history::EVENTS_CAP * EVENT_MAX <= EVENTS_BYTES) };
    // The largest real snapshot, 16 times, fits a message: the recorded
    // one with every optional field of a live daemon set (the relay's
    // five maxima and the device side of the link, at 17 digits each).
    let mut live = sample()
        .iter()
        .filter_map(|r| match r {
            Record::Snap(s) => Some(s.clone()),
            _ => None,
        })
        .max_by_key(|s| Record::Snap(s.clone()).to_line().len())
        .unwrap();
    let f = 1_234_567.891_234_567_8;
    for d in &mut live.devices {
        d.link.rx_gap_max_us = Some(f);
        d.link.prio_write_max_us = Some(f);
        d.link.alive_in_gap_max_us = Some(f);
        d.link.alive_write_gap_max_us = Some(f);
        d.link.alive_latency_max_us = Some(f);
        d.device_link = Some(kiseki_telemetry::DeviceLinkSnap {
            age_s: f,
            line_overrun: u64::from(u32::MAX),
            line_framing: u64::from(u32::MAX),
            line_noise: u64::from(u32::MAX),
            line_parity: u64::from(u32::MAX),
            rx_overruns: u64::from(u32::MAX),
            frames_dropped: u64::from(u32::MAX),
            rx_bad: u64::from(u32::MAX),
            alive_unmatched: u64::from(u32::MAX),
            rx_gap_max_ms: f,
        });
    }
    let big = Record::Snap(live).to_line().len();
    assert!(big * 16 <= feed::MAX_MESSAGE, "{big}");
    // The worst event: every field at its cut, every byte escaped.
    let ctl = |n| "\u{1}".repeat(n);
    let e = kiseki_telemetry::Event {
        t_s: -1.234_567_890_123e300,
        level: ctl(feed::EVENT_WORD),
        source: ctl(feed::EVENT_WORD),
        message: ctl(feed::EVENT_TEXT),
    };
    let r = Record::Event(e);
    let held = feed::held_bytes(&r, r.to_line().len());
    assert!(held <= EVENT_MAX, "{held}");
    // The message in flight: tungstenite's read buffer, the frame, the
    // message and its text, and its parse: every container a device of
    // the largest kind, every string byte held again.
    let largest = [
        std::mem::size_of::<kiseki_telemetry::DeviceSnap>(),
        std::mem::size_of::<kiseki_telemetry::DeviceInfo>(),
        std::mem::size_of::<kiseki_telemetry::MotorSnap>(),
        std::mem::size_of::<kiseki_telemetry::Snapshot>(),
    ]
    .into_iter()
    .max()
    .unwrap();
    let read_buffer = 128 << 10;
    let flight = read_buffer + 4 * feed::MAX_MESSAGE + feed::MAX_CONTAINERS * (largest + 16);
    assert!(flight <= IN_FLIGHT, "{flight}");
}

/// The container count: objects and arrays outside strings.
#[test]
fn containers_are_counted_outside_strings() {
    assert_eq!(feed::containers(r#"{"a":[{},[]],"b":"{[{["}"#, 100), 4);
    assert_eq!(feed::containers(r#"{"b":"\"{"}"#, 100), 1);
    assert_eq!(feed::containers(&"{}".repeat(5000), 10), 11);
}

/// A snapshot with more devices than its hello names, or over the fixed
/// counts, is not a record (counted as garbage, not handed over).
#[test]
fn a_snapshot_past_its_hello_is_refused() {
    let clock = kiseki_time::World::new(76);
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        let Record::Snap(mut s) = Record::from_line(&snap_line(1)).unwrap() else {
            unreachable!()
        };
        let _ = ws.send(Message::text(Record::Snap(s.clone()).to_line()));
        s.devices.push(Default::default());
        let _ = ws.send(Message::text(Record::Snap(s.clone()).to_line()));
        s.devices.truncate(1);
        s.devices[0].motors = vec![Default::default(); feed::MAX_MOTORS + 1];
        let _ = ws.send(Message::text(Record::Snap(s).to_line()));
        let _ = ws.read();
    });
    let f = start(&clock, serve, &seen, None);
    clock.sleep(Duration::from_secs(1));
    let got = drain(&f);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(f.counters.garbage.load(Ordering::Relaxed), 2);
}

/// Review finding 10 (M2): the backlog cap holds with a channel the main
/// thread drains: no more than [`feed::MAX_BACKLOG`] backlog records are
/// taken however many come.
#[test]
fn the_backlog_cap_holds_with_a_drained_channel() {
    let clock = kiseki_time::World::new(77);
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        for i in 0..6000 {
            if ws.send(Message::text(snap_line(i))).is_err() {
                return;
            }
        }
        let _ = ws.read();
    });
    let f = start(&clock, serve, &seen, None);
    let mut taken = 0;
    let t0 = clock.now();
    while clock.elapsed(t0) < Duration::from_secs(8) {
        clock.sleep(ms(100));
        taken += drain(&f).len();
    }
    assert_eq!(taken, feed::MAX_BACKLOG as usize, "{taken}");
    assert_eq!(
        f.counters.dropped.load(Ordering::Relaxed),
        6001 - feed::MAX_BACKLOG
    );
}

/// Review finding 10 (M1): every way an attempt fails is said without the
/// credential (nor the password it was hashed from): connect refused, a
/// handshake that never ends, 401, 403, 404, a redirect, 503, garbage, a
/// close mid-message, a message too large.
#[test]
fn no_failure_text_holds_the_credential() {
    let clock = kiseki_time::World::new(78);
    let password = "pa55word-in-no-text";
    let cred = kiseki_api::password_credential(password);
    type Server = Box<dyn Fn(&Clock, &Arc<Seen>) -> Serve>;
    let raw_answer = |head: &'static [u8]| -> Server {
        Box::new(move |_c, s| {
            raw(s, move |e| {
                let _ = e.write_all(head);
            })
        })
    };
    let mut cases: Vec<(&str, Server)> = vec![
        (
            "401",
            raw_answer(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"),
        ),
        (
            "403",
            raw_answer(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"),
        ),
        (
            "404",
            raw_answer(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"),
        ),
        (
            "302",
            raw_answer(b"HTTP/1.1 302 Found\r\nLocation: ws://x:1/y\r\nContent-Length: 0\r\n\r\n"),
        ),
        (
            "503",
            raw_answer(b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n"),
        ),
        ("garbage", raw_answer(b"\x00\xffSSH-2.0-nope\r\n\r\n")),
        (
            "endless",
            Box::new(|_c, s| {
                raw(s, |e| {
                    let mut b = [0u8; 1];
                    let _ = e.read(&mut b);
                })
            }),
        ),
        (
            "mid-message",
            Box::new(|_c, s| {
                let s2 = s.clone();
                Arc::new(move |e: End| {
                    let Ok(mut ws) = tungstenite::accept_hdr(
                        e,
                        Check {
                            want: None,
                            seen: s2.clone(),
                        },
                    ) else {
                        return;
                    };
                    let _ = ws.get_mut().write_all(&[0x81, 100, b'{']);
                })
            }),
        ),
        (
            "too large",
            Box::new(|_c, s| {
                let s2 = s.clone();
                Arc::new(move |e: End| {
                    let Ok(mut ws) = tungstenite::accept_hdr(
                        e,
                        Check {
                            want: None,
                            seen: s2.clone(),
                        },
                    ) else {
                        return;
                    };
                    let _ = ws.send(Message::text("x".repeat(feed::MAX_MESSAGE + 1)));
                    let _ = ws.read();
                })
            }),
        ),
    ];
    let mut texts = Vec::new();
    for (name, serve) in cases.drain(..) {
        let seen = Arc::new(Seen::default());
        let f = start(&clock, serve(&clock, &seen), &seen, Some(&cred));
        for _ in 0..30 {
            clock.sleep(ms(100));
            texts.push((name, format!("{:?}", f.link())));
        }
    }
    // Connect refused: the connector's own error.
    let refused: Connector = Arc::new(|_a, _c, _p| {
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "Connection refused (os error 111)",
        ))
    });
    let f = feed::spawn_with(&clock, cfg(Some(&cred)), Timing::default(), refused).unwrap();
    clock.sleep(ms(500));
    texts.push(("refused", format!("{:?}", f.link())));
    let kinds: std::collections::BTreeSet<&str> = texts
        .iter()
        .filter(|(_, t)| t.contains("Retrying") || t.contains("Refused"))
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(kinds.len(), 10, "every case failed: {kinds:?}");
    for (name, t) in &texts {
        assert!(!t.contains(&cred) && !t.contains(password), "{name}: {t}");
    }
}

/// Review note 13: a server that accepts and stays silent is backed off
/// (1, 2, 4, 8 s after each 10 s); one that gave snapshots for 10 s is
/// asked again after the first wait.
#[test]
fn a_silent_server_is_backed_off() {
    let clock = kiseki_time::World::new(79);
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        let _ = ws.read();
    });
    let f = start(&clock, serve, &seen, None);
    // Attempts at 0, 11, 23, 37, 55 s.
    clock.sleep(Duration::from_secs(60));
    assert_eq!(seen.conns.load(Ordering::SeqCst), 5);
    drop(f);

    // Snapshots for 10.5 s, then closed: asked again 1 s later, each time.
    let seen = Arc::new(Seen::default());
    let s2 = seen.clone();
    let c2 = clock.clone();
    let serve: Serve = Arc::new(move |e: End| {
        let Ok(mut ws) = tungstenite::accept_hdr(
            e,
            Check {
                want: None,
                seen: s2.clone(),
            },
        ) else {
            return;
        };
        let _ = ws.send(Message::text(hello_line()));
        let _ = ws.send(Message::text(BACKLOG_END));
        for i in 0..210 {
            c2.sleep(ms(50));
            if ws.send(Message::text(snap_line(i))).is_err() {
                return;
            }
        }
    });
    let f = start(&clock, serve, &seen, None);
    // Attempts at 0, 11.5, 23, 34.5, 46 s (drained as the app does).
    for _ in 0..470 {
        clock.sleep(ms(100));
        drain(&f);
    }
    assert_eq!(seen.conns.load(Ordering::SeqCst), 5);
    drop(f);
}

/// Dropping a TCP feed shuts its socket down at once: a read waiting on
/// a silent server (a read poll of 5 s here) ends, and the server sees
/// the connection end, well within the poll (real time, bounded at 10 s).
#[test]
fn dropping_a_tcp_feed_shuts_its_socket() {
    use std::net::TcpListener;
    let clock = Clock::real();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let ended = Arc::new(Mutex::new(None::<std::time::Instant>));
    let e2 = ended.clone();
    let c2 = clock.clone();
    clock
        .spawn("tcp-silent", move || {
            let Ok((s, _)) = l.accept() else { return };
            let Ok(mut ws) = tungstenite::accept(s) else {
                return;
            };
            let _ = ws.send(Message::text(hello_line()));
            let s = ws.get_mut();
            let _ = s.set_read_timeout(Some(ms(20)));
            let t0 = c2.now();
            // Silent; the client's shutdown reads as an end here.
            while c2.elapsed(t0) < Duration::from_secs(10) {
                let mut x = [0u8; 16];
                match s.read(&mut x) {
                    Ok(0) => break,
                    Err(e)
                        if !matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
            *e2.lock().unwrap() = Some(c2.now());
        })
        .unwrap();
    let t = Timing {
        poll: Duration::from_secs(5),
        silent: Duration::from_secs(30),
        ..Timing::default()
    };
    let f = feed::spawn(
        &clock,
        FeedConfig {
            target: Target::parse(&addr.to_string()).unwrap(),
            credential: None,
        },
        t,
    )
    .unwrap();
    let t0 = clock.now();
    while f.next().is_none() && clock.elapsed(t0) < Duration::from_secs(5) {
        clock.sleep(ms(20));
    }
    // The thread now waits in a read of up to 5 s.
    clock.sleep(ms(200));
    let dropped = clock.now();
    drop(f);
    let t0 = clock.now();
    while ended.lock().unwrap().is_none() && clock.elapsed(t0) < Duration::from_secs(10) {
        clock.sleep(ms(20));
    }
    let end = ended.lock().unwrap().expect("the server never saw the end");
    let took = end.saturating_duration_since(dropped);
    assert!(took < Duration::from_secs(2), "{took:?}");
}

/// Review finding 4 and 8: a feed of another printer, at another address
/// than the session's, or a recording is said on every Monitor panel with
/// what the stop acts on; the tab strip names the feed's address and, for
/// another computer, that the credential goes there in clear; a recording
/// never reads "live".
#[test]
fn a_feed_of_another_printer_or_a_recording_is_said() {
    // `want`: the row's text (`None`: no row), drawn whole on every panel
    // (wrapped: its first words on each).
    let check = |a: &mut Tui, want: Option<&str>, not: &[&str]| {
        let now = a.clock().now();
        let row = crate::monitor::feed_row(&a.screen.cx(now));
        assert_eq!(row.as_deref(), want);
        for focus in 0..6 {
            for view in [View::Basic, View::Zoomed] {
                on_monitor(a, focus, view);
                a.draw();
                let s = screen(a);
                let n = s.matches("│ feed: ").count();
                let panels = if view == View::Zoomed { 1 } else { 6 };
                assert_eq!(n, if want.is_some() { panels } else { 0 }, "{s}");
                if let Some(w) = want {
                    let words: Vec<&str> = w.split(' ').collect();
                    let tail = words[words.len() - 4..].join(" ");
                    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
                    assert!(
                        view == View::Basic || joined.contains(&tail),
                        "{focus} {view:?}: {s}"
                    );
                }
                for n in not {
                    assert!(!s.contains(n), "{focus} {view:?} {n}: {s}");
                }
            }
        }
    };
    // Another address than `--http`.
    let (mut a, clock) = crate::tests_dash::app(crate::dump::DashFixture::Idle, (160, 42));
    let seen = Arc::new(Seen::default());
    a.feed_connector = mem(&clock, good(&clock, &seen, None, 100, 400), seen.clone());
    a.port.addr = "127.0.0.1:7125".into();
    a.set_monitor(Some(cfg(Some("tok"))));
    on_monitor(&mut a, 0, View::Basic);
    run(&mut a, &clock, Duration::from_secs(2));
    let printer = a.screen.model.printer.clone();
    check(
        &mut a,
        Some(&format!(
            "feed: ws://printer.local:8780/monitor/ws: not the printer in the top bar; the stop \
             acts on {printer}"
        )),
        &[],
    );
    let s = screen(&a);
    assert!(
        s.contains("feed ws://printer.local:8780/monitor/ws · token sent in clear"),
        "{s}"
    );
    // The same address, but the hello names another printer.
    a.port.addr = "printer.local:8780".into();
    a.set_monitor(Some(cfg(None)));
    a.screen.model.printer = "another-printer".into();
    run(&mut a, &clock, Duration::from_secs(2));
    check(
        &mut a,
        Some(
            "feed: ws://printer.local:8780/monitor/ws: not the printer in the top bar; the stop \
             acts on another-printer",
        ),
        &[],
    );
    let s = screen(&a);
    assert!(
        s.contains("feed ws://printer.local:8780/monitor/ws "),
        "{s}"
    );
    assert!(!s.contains("in clear"), "{s}");
    // The same printer at the same address: nothing said.
    let feed_printer = a.screen.extra.mon.hello().printer;
    a.screen.model.printer = feed_printer.clone();
    check(&mut a, None, &[]);
    assert!(screen(&a).contains("· live"));
    // A recording.
    a.screen.extra.mon.status = Some(kiseki_monitor::feed::MonitorStatus {
        mode: "replay".into(),
        ..Default::default()
    });
    check(
        &mut a,
        Some(&format!(
            "feed: ws://printer.local:8780/monitor/ws: a recording, not live; the stop acts on \
             {feed_printer}"
        )),
        &["· live"],
    );
}

/// Review note 12: no issue number on the screen.
#[test]
fn no_issue_number_on_the_monitor_screens() {
    let (mut a, clock, _seen) = monitor_app(|c, s| good(c, s, None, 200, 100), None);
    run(&mut a, &clock, Duration::from_secs(2));
    for focus in 0..6 {
        for view in [View::Basic, View::Zoomed] {
            on_monitor(&mut a, focus, view);
            a.draw();
            let s = screen(&a);
            assert!(!s.contains("K-9"), "{s}");
        }
    }
}

/// The Heaters panel's load-cell line: the newest reading at the time
/// asked, the tare of its approach, the readings in the window, losses.
#[test]
fn the_load_cell_line_reads_the_records_held() {
    use crate::monitor::{Mon, load_cell_text};
    use kiseki_telemetry::{Hello, LoadCellInfo, LoadCellMark, LoadCellRec};
    let mut m = Mon::default();
    m.hist.push_record(Record::Hello(Hello {
        interval_s: 0.05,
        load_cells: vec![LoadCellInfo {
            name: "nozzle".into(),
            ..LoadCellInfo::default()
        }],
        ..Hello::default()
    }));
    assert!(load_cell_text(&m, "nozzle", 10.0, 30.0).contains("no readings"));
    m.hist.push_record(Record::LoadCell(LoadCellRec {
        t_s: 5.0,
        name: "nozzle".into(),
        sample_t_s: vec![4.9, 4.95, 4.99],
        ticks: vec![1, 2, 3],
        counts: vec![Some(-1000), Some(-1300), None],
        dropped: 2,
        marks_dropped: 0,
        marks: vec![
            LoadCellMark {
                t_s: 4.8,
                kind: "tare".into(),
                counts: Some(-1010),
            },
            LoadCellMark {
                t_s: 4.995,
                kind: "end".into(),
                counts: None,
            },
        ],
    }));
    assert_eq!(
        load_cell_text(&m, "nozzle", 6.0, 30.0),
        "load cell nozzle -1300 counts, tare -1010, -290, 1.0 s ago; 3 in the window, 2 lost"
    );
    // At a cursor before the second reading.
    assert_eq!(
        load_cell_text(&m, "nozzle", 4.92, 30.0),
        "load cell nozzle -1000 counts, tare -1010, +10, 0.0 s ago; 1 in the window"
    );
    // A LOAD_CELL_READ after the approach ended: raw counts only, the
    // old tare does not apply; lost marks are said.
    m.hist.push_record(Record::LoadCell(LoadCellRec {
        t_s: 300.0,
        name: "nozzle".into(),
        sample_t_s: vec![299.9],
        ticks: vec![9],
        counts: vec![Some(5000)],
        marks_dropped: 1,
        ..LoadCellRec::default()
    }));
    assert_eq!(
        load_cell_text(&m, "nozzle", 300.0, 30.0),
        "load cell nozzle 5000 counts, 0.1 s ago; 1 in the window, 1 marks lost"
    );
}

/// The reader refuses a load-cell record past its bounds, or one for a
/// cell the hello does not name.
#[test]
fn the_reader_bounds_load_cell_records() {
    use kiseki_telemetry::{Hello, LoadCellInfo, LoadCellRec};
    let h = Hello {
        load_cells: vec![LoadCellInfo {
            name: "a".into(),
            ..LoadCellInfo::default()
        }],
        ..Hello::default()
    };
    let rec = |name: &str, n: usize| {
        Record::LoadCell(LoadCellRec {
            name: name.into(),
            sample_t_s: vec![0.0; n],
            ticks: vec![0; n],
            counts: vec![None; n],
            ..LoadCellRec::default()
        })
    };
    assert!(feed::within(&rec("a", 10), Some(&h)));
    assert!(!feed::within(&rec("b", 10), Some(&h)));
    assert!(!feed::within(
        &rec("a", feed::MAX_LOAD_CELL_READINGS + 1),
        Some(&h)
    ));
    let Record::LoadCell(mut r) = rec("a", 3) else {
        unreachable!()
    };
    r.counts.pop();
    assert!(!feed::within(&Record::LoadCell(r), Some(&h)));
}
