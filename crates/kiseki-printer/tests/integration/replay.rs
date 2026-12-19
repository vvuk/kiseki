// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-printer replay`:
//! a recording served with the daemon's feed code and the web app's files:
//! the `monitor` record says `replay`, then hello, backlog, `backlog_end`;
//! `ended` comes when the recording is over; `/monitor/history` answers
//! ranges; `/` is the static directory's page. Real sockets on loopback.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]
#![allow(clippy::disallowed_methods)]

use kiseki_httpd::tungstenite::{self, Message};
use kiseki_printer::replay::{self, ReplayOptions};
use kiseki_telemetry::{Event, Hello, Record, Snapshot};
use std::io::{Read, Write};
use std::path::PathBuf;

/// A recording: hello, 100 snapshots 50 ms apart, an event, and (when
/// `gap`) a 60 s hole before 10 more.
fn write_recording(dir: &std::path::Path, gap: bool) -> PathBuf {
    let mut lines = vec![
        Record::Hello(Hello {
            printer: "rec".into(),
            interval_s: 0.05,
            ..Hello::default()
        })
        .to_line(),
    ];
    for i in 0..100u64 {
        lines.push(
            Record::Snap(Snapshot {
                seq: i + 1,
                t_s: i as f64 * 0.05,
                ..Snapshot::default()
            })
            .to_line(),
        );
        if i == 30 {
            lines.push(
                Record::LoadCell(kiseki_telemetry::LoadCellRec {
                    t_s: 1.52,
                    name: "cell".into(),
                    sample_t_s: vec![1.5, 1.5125],
                    ticks: vec![10, 11],
                    counts: vec![Some(-5), Some(-7)],
                    ..Default::default()
                })
                .to_line(),
            );
        }
    }
    lines.push(
        Record::Event(Event {
            t_s: 4.0,
            level: "warn".into(),
            source: "queue".into(),
            message: "late".into(),
        })
        .to_line(),
    );
    if gap {
        for i in 100..110u64 {
            lines.push(
                Record::Snap(Snapshot {
                    seq: i + 1,
                    t_s: 70.0 + (i - 100) as f64 * 0.05,
                    ..Snapshot::default()
                })
                .to_line(),
            );
        }
    }
    let p = dir.join("rec.jsonl");
    std::fs::write(&p, lines.join("\n") + "\n").unwrap();
    p
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiseki-replay-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn get(addr: std::net::SocketAddr, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn start(file: PathBuf, speed: f64, static_dir: Option<PathBuf>) -> replay::Replay {
    let mut o = ReplayOptions::new(file);
    o.speed = speed;
    o.addr = "127.0.0.1:0".into();
    o.static_dir = static_dir;
    replay::start(&o).unwrap()
}

/// Every text up to `backlog_end`.
fn backlog(addr: std::net::SocketAddr, query: &str) -> Vec<String> {
    let s = std::net::TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/monitor/ws{query}"), s).unwrap();
    let mut texts = Vec::new();
    loop {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        let end = t.contains("\"backlog_end\"");
        texts.push(t.to_string());
        if end {
            return texts;
        }
    }
}

#[test]
fn a_recording_is_served_with_hello_backlog_ended_and_ranges() {
    let d = dir("basic");
    let page = d.join("web");
    std::fs::create_dir_all(&page).unwrap();
    std::fs::write(page.join("index.html"), "<p>the app</p>").unwrap();
    let r = start(write_recording(&d, false), 0.0, Some(page));
    assert!(r.wait_ended(std::time::Duration::from_secs(10)), "ended");
    let texts = backlog(r.addr, "?cap=1000");
    let m: serde_json::Value = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(m["type"], "monitor");
    assert_eq!(m["mode"], "replay");
    assert_eq!(m["ended"], true);
    assert!(texts[1].contains("\"hello\""), "{}", texts[1]);
    assert!(texts.iter().filter(|t| t.contains("\"snap\"")).count() >= 90);
    assert!(texts.iter().any(|t| t.contains("\"late\"")));
    // The load-cell record of the recording, in the backlog (not in a
    // range: the page's scroll-back does not use them).
    let lc = texts.iter().filter(|t| t.contains("\"load_cell\"")).count();
    assert_eq!(lc, 1);
    // The daemon's range path.
    let body = get(r.addr, "/monitor/history?from=1&to=2&step=1");
    assert!(body.starts_with("HTTP/1.1 200"), "{body}");
    assert!(body.contains("\"snap\""), "{body}");
    assert!(!body.contains("\"load_cell\""), "{body}");
    assert!(
        body.split_once("\r\n\r\n")
            .unwrap()
            .1
            .lines()
            .all(|l| Record::from_line(l).is_ok())
    );
    // The web app's files.
    assert!(get(r.addr, "/").contains("<p>the app</p>"));
    // A POST to the feed is refused.
    let mut s = std::net::TcpStream::connect(r.addr).unwrap();
    write!(
        s,
        "POST /monitor/history HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out); // the unread body may reset it
    assert!(out.starts_with("HTTP/1.1 405"), "{out}");
    r.stop();
    let _ = std::fs::remove_dir_all(&d);
}

/// Paced: not ended at once, and a client connected meanwhile gets the
/// live records and then `ended`.
#[test]
fn a_paced_replay_streams_live_and_then_ends() {
    let d = dir("paced");
    // 5 s of data at 20x: about a quarter of a second.
    let r = start(write_recording(&d, false), 20.0, None);
    let s = std::net::TcpStream::connect(r.addr).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let (mut ws, _) = tungstenite::client(format!("ws://{}/monitor/ws?cap=0", r.addr), s).unwrap();
    let (mut snaps, mut ended) = (0, false);
    for _ in 0..400 {
        let Message::Text(t) = ws.read().unwrap() else {
            continue;
        };
        if t.contains("\"snap\"") {
            snaps += 1;
        }
        if t.contains("\"type\":\"monitor\"") && t.contains("\"ended\":true") {
            ended = true;
            break;
        }
    }
    assert!(ended, "the end came after {snaps} snapshots");
    assert!(snaps > 20, "{snaps}");
    r.stop();
    let _ = std::fs::remove_dir_all(&d);
}

/// A gap in the recording is skipped by default (a 60 s hole does not
/// take a minute) and the status says so.
#[test]
fn a_gap_is_skipped() {
    let d = dir("gap");
    let r = start(write_recording(&d, true), 10.0, None);
    // 5 s of data and a 60 s gap at 10x: waited, it would take over 6 s.
    assert!(r.wait_ended(std::time::Duration::from_secs(4)), "ended");
    r.stop();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_missing_recording_and_a_taken_address_are_errors() {
    let o = ReplayOptions::new(PathBuf::from("/nonexistent/rec.gz"));
    let e = replay::start(&o).err().unwrap();
    assert!(e.to_string().contains("/nonexistent/rec.gz"), "{e}");
    let d = dir("taken");
    let r = start(write_recording(&d, false), 0.0, None);
    let mut o = ReplayOptions::new(write_recording(&d, false));
    o.addr = r.addr.to_string();
    assert!(replay::start(&o).is_err());
    r.stop();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_that_is_not_a_recording_is_refused() {
    let d = dir("junk");
    for (name, body) in [("junk.txt", "hello\n"), ("empty.txt", "")] {
        let p = d.join(name);
        std::fs::write(&p, body).unwrap();
        let mut o = ReplayOptions::new(p);
        o.addr = "127.0.0.1:0".into();
        let e = replay::start(&o).err().unwrap();
        assert!(e.to_string().contains("not a recording"), "{name}: {e}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A slow replay (or `--no-skip` over a long gap) stops at once when asked
/// to, not after the wait it sleeps in.
#[test]
fn a_replay_waiting_on_a_long_gap_stops_promptly() {
    let d = dir("stop");
    let mut o = ReplayOptions::new(write_recording(&d, true));
    o.addr = "127.0.0.1:0".into();
    o.speed = 0.001; // 50 ms of recording = 50 s of waiting
    o.skip_gaps = false;
    let r = replay::start(&o).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t = std::time::Instant::now();
    r.stop();
    assert!(
        t.elapsed() < std::time::Duration::from_secs(3),
        "stop took {:?}",
        t.elapsed()
    );
    let _ = std::fs::remove_dir_all(&d);
}
