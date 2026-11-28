// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The web feed: a new client gets hello, a bounded backlog, the
//! `backlog_end` marker and then live records; `/history` answers range
//! requests. Real sockets on loopback.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
#![allow(clippy::disallowed_methods)]

use kiseki_monitor::history::History;
use kiseki_monitor::web::{self, Hub};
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
    Arc::new(Mutex::new(h))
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
    let addr = web::serve("127.0.0.1:0", None, hist.clone(), hub.clone()).unwrap();
    let s = std::net::TcpStream::connect(addr).unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/ws?full_s=10&cap=500"), s).unwrap();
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
            Record::BacklogEnd => {
                kinds.push("end");
                break;
            }
        }
    }
    assert_eq!(kinds[0], "hello");
    assert_eq!(*kinds.last().unwrap(), "end");
    assert_eq!(kinds.iter().filter(|k| **k == "end").count(), 1);
    let snaps = seqs.len();
    // Last 10 s at full rate (200) plus about 190 at 1 Hz, under the cap.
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

    // Range request: NDJSON, one snapshot per second.
    let r = get(addr, "/history?from=10&to=20&step=1");
    let (head, body) = r.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("application/x-ndjson"));
    let n = body.lines().count();
    assert!((10..=12).contains(&n), "{n}");
    assert!(body.lines().all(|l| Record::from_line(l).is_ok()));
    // Without a step the answer is bounded.
    let r = get(addr, "/history?from=0&to=1000");
    let n = r.split_once("\r\n\r\n").unwrap().1.lines().count();
    assert!(n <= web::RANGE_AUTO_MAX + 2, "{n}");
    assert!(get(addr, "/history?from=abc").starts_with("HTTP/1.1 400"));
}

#[test]
fn monitor_status_comes_first_and_on_change() {
    let hist = filled();
    let hub = Hub::default();
    hub.set_status("replay", "replaying x", false);
    let addr = web::serve("127.0.0.1:0", None, hist, hub.clone()).unwrap();
    let s = std::net::TcpStream::connect(addr).unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/ws?cap=10"), s).unwrap();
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
}

#[test]
fn without_a_build_the_page_says_how_to_build() {
    let addr = web::serve("127.0.0.1:0", None, filled(), Hub::default()).unwrap();
    let body = get(addr, "/");
    assert!(body.contains("npm run build"), "{body}");
}
