// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The feed: a new client gets hello, a bounded backlog, the
//! `backlog_end` marker and then live records; `/monitor/history` answers
//! range requests. Real sockets on loopback, a bare server that only
//! routes the two paths (the daemon's own routing is tested in
//! `ks-printer`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
#![allow(clippy::disallowed_methods)]

use kiseki_httpd::Request;
use kiseki_monitor::feed::{self, Hub};
use kiseki_monitor::history::History;
use kiseki_telemetry::{Event, Hello, Record, Snapshot};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use tungstenite::Message;

fn filled() -> Arc<Mutex<History>> {
    let mut h = History::default();
    h.push_record(Record::Hello(Hello {
        printer: "t".into(),
        interval_s: 0.05,
        ..Hello::default()
    }));
    // 200 s at 20 Hz.
    for i in 0..4000u64 {
        h.push_record(Record::Snap(Snapshot {
            seq: i + 1,
            t_s: i as f64 * 0.05,
            ..Snapshot::default()
        }));
    }
    h.push_record(Record::Event(Event {
        t_s: 190.0,
        level: "warn".into(),
        source: "queue".into(),
        message: "late".into(),
    }));
    h.push_record(Record::LoadCell(kiseki_telemetry::LoadCellRec {
        t_s: 195.0,
        name: "cell".into(),
        sample_t_s: vec![194.99],
        ticks: vec![1],
        counts: vec![Some(5)],
        ..Default::default()
    }));
    Arc::new(Mutex::new(h))
}

/// The two feed paths on an ephemeral loopback port.
mod web {
    use super::*;
    pub use kiseki_monitor::feed::{MonitorStatus, RANGE_AUTO_MAX};

    pub fn serve(addr: &str, history: Arc<Mutex<History>>, hub: Hub) -> std::net::SocketAddr {
        serve_with(addr, history, hub, feed::PING_EVERY)
    }

    pub fn serve_with(
        addr: &str,
        history: Arc<Mutex<History>>,
        hub: Hub,
        ping_every: std::time::Duration,
    ) -> std::net::SocketAddr {
        kiseki_httpd::serve(addr, "feed-test", move |s| {
            let req = Request::peek(&s)?;
            let q = req.query();
            if req.path == feed::WS_PATH {
                feed::serve_websocket(s, &q, &history, &hub, ping_every)
            } else if req.path == feed::HISTORY_PATH {
                feed::serve_range(s, &req.method, &q, &history)
            } else {
                Ok(())
            }
        })
        .unwrap()
    }
}

fn get(addr: std::net::SocketAddr, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn backlog_marker_then_live_and_history_range() {
    let hist = filled();
    let hub = Hub::default();
    let addr = web::serve("127.0.0.1:0", hist.clone(), hub.clone());
    let s = std::net::TcpStream::connect(addr).unwrap();
    let (mut ws, _) =
        tungstenite::client(format!("ws://{addr}/monitor/ws?full_s=10&cap=500"), s).unwrap();
    let mut kinds = Vec::new();
    let mut seqs = Vec::new();
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        let r = Record::from_line(&t).unwrap();
        match &r {
            Record::Hello(_) => kinds.push("hello"),
            Record::Snap(s) => {
                kinds.push("snap");
                seqs.push(s.seq);
            }
            Record::Event(_) => kinds.push("event"),
            Record::LoadCell(_) => kinds.push("load_cell"),
            Record::BacklogEnd => {
                kinds.push("end");
                break;
            }
        }
    }
    assert_eq!(kinds[0], "hello");
    // The load-cell records last, after the snapshots and the events (a
    // reader that caps the backlog keeps the events).
    let at = |k: &str| kinds.iter().position(|x| *x == k).unwrap();
    let last = |k: &str| kinds.iter().rposition(|x| *x == k).unwrap();
    assert!(last("snap") < at("event"));
    assert!(last("event") < at("load_cell"));
    assert_eq!(*kinds.last().unwrap(), "end");
    assert_eq!(kinds.iter().filter(|k| **k == "end").count(), 1);
    let snaps = seqs.len();
    // Last 10 s at full rate (200) plus two per second before, under the cap.
    assert!((200..=500).contains(&snaps), "{snaps}");
    assert!(seqs.windows(2).all(|w| w[1] > w[0]), "oldest first");
    assert_eq!(*seqs.last().unwrap(), 4000);
    assert!(kinds.contains(&"event"));
    // Live data follows the marker.
    let live: Arc<str> = Record::Snap(Snapshot {
        seq: 4001,
        t_s: 200.0,
        ..Snapshot::default()
    })
    .to_line()
    .into();
    hub.broadcast(&live);
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        if matches!(Record::from_line(&t).unwrap(), Record::Snap(s) if s.seq == 4001) {
            break;
        }
    }
    let _ = ws.close(None);

    // Range request: NDJSON, two snapshots (minima, maxima) per second.
    let r = get(addr, "/monitor/history?from=10&to=20&step=1");
    let (head, body) = r.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("application/x-ndjson"));
    let n = body.lines().count();
    assert!((20..=24).contains(&n), "{n}");
    assert!(body.lines().all(|l| Record::from_line(l).is_ok()));
    // Without a step the answer is bounded.
    let r = get(addr, "/monitor/history?from=0&to=1000");
    let n = r.split_once("\r\n\r\n").unwrap().1.lines().count();
    assert!(n <= web::RANGE_AUTO_MAX + 2, "{n}");
    assert!(get(addr, "/monitor/history?from=abc").starts_with("HTTP/1.1 400"));
}

#[test]
fn monitor_status_comes_first_and_on_change() {
    let hist = filled();
    let hub = Hub::default();
    hub.set_status("replay", "replaying x", false);
    let addr = web::serve("127.0.0.1:0", hist, hub.clone());
    let s = std::net::TcpStream::connect(addr).unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/monitor/ws?cap=10"), s).unwrap();
    let mut texts = Vec::new();
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        let end = t.contains("\"backlog_end\"");
        texts.push(t.to_string());
        if end {
            break;
        }
    }
    let v: serde_json::Value = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(v["type"], "monitor");
    assert_eq!(v["mode"], "replay");
    assert_eq!(v["ended"], false);
    assert!(texts[1].contains("\"hello\""));
    hub.set_status("replay", "replaying x", true);
    let t = loop {
        if let Message::Text(t) = ws.read().unwrap() {
            break t;
        }
    };
    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["ended"], true);
    // A close is answered, not the connection dropped.
    ws.close(None).unwrap();
    let r = loop {
        match ws.read() {
            Ok(Message::Close(_)) => break Ok(()),
            Ok(_) => {}
            Err(e) => break Err(e),
        }
    };
    assert!(r.is_ok(), "{r:?}");
}

/// The blocker of the first review: a second print with an identical
/// hello. The monitor's `monitor` record carries a new session before the
/// new stream reaches a page, and a client connecting afterwards gets only
/// the new session's data.
#[test]
fn a_new_stream_is_a_new_session_before_its_data() {
    let mut h = History::default();
    let hub = Hub::default();
    let hello = Hello {
        printer: "t".into(),
        interval_s: 0.05,
        ..Hello::default()
    };
    let push = |h: &mut History, r: Record| {
        let line: Arc<str> = r.to_line().into();
        h.push(r, line);
        hub.set_stream(h.session, h.dropped);
    };
    push(&mut h, Record::Hello(hello.clone()));
    for i in 0..100u64 {
        push(
            &mut h,
            Record::Snap(Snapshot {
                seq: i + 1,
                t_s: i as f64 * 0.05,
                ..Snapshot::default()
            }),
        );
    }
    let first = hub.status().session;
    // The second print: the same hello again, then seq restarts at 1.
    push(&mut h, Record::Hello(hello));
    assert_eq!(
        hub.status().session,
        first,
        "a reconnect is the same session"
    );
    push(
        &mut h,
        Record::Snap(Snapshot {
            seq: 1,
            t_s: 0.0,
            ..Snapshot::default()
        }),
    );
    assert_eq!(hub.status().session, first + 1);
    assert_eq!(hub.status().dropped, 0);
    let hist = Arc::new(Mutex::new(h));
    let addr = web::serve("127.0.0.1:0", hist, hub.clone());
    let s = std::net::TcpStream::connect(addr).unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/monitor/ws"), s).unwrap();
    let mut texts = Vec::new();
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        let end = t.contains("\"backlog_end\"");
        texts.push(t.to_string());
        if end {
            break;
        }
    }
    let m: web::MonitorStatus = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(m.session, first + 1);
    assert!(texts[0].contains("\"type\":\"monitor\""));
    let snaps = texts.iter().filter(|t| t.contains("\"snap\"")).count();
    assert_eq!(snaps, 1, "only the new session's data");
}

/// A WebSocket client with nothing to receive is pinged every
/// `ping_every` (a client gone without a FIN is found by a write that blocks), and
/// not before.
#[test]
fn a_quiet_client_is_pinged() {
    let every = std::time::Duration::from_millis(300);
    let addr = web::serve_with("127.0.0.1:0", filled(), Hub::default(), every);
    let s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/monitor/ws?cap=10"), s).unwrap();
    loop {
        if let Message::Text(t) = ws.read().unwrap()
            && t.contains("\"backlog_end\"")
        {
            break;
        }
    }
    let t0 = std::time::Instant::now();
    let mut pings = 0;
    while pings < 2 {
        match ws.read().unwrap() {
            Message::Ping(_) => pings += 1,
            m => panic!("only pings on a quiet feed, got {m:?}"),
        }
    }
    let took = t0.elapsed();
    assert!(
        took >= every && took < std::time::Duration::from_secs(5),
        "{took:?}"
    );
}
