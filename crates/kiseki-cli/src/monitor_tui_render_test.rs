// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The TUI rendered from the recorded sample stream (a simulated Trident
//! print) on ratatui's test backend, at 80x24 and 160x50, against the
//! snapshots in `tests/monitor-snapshots/` (text only; colours are not compared).
//! `KISEKI_UPDATE_SNAPSHOTS=1` rewrites them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::monitor_tui::{App, Key, draw};
use kiseki_monitor::recording::read_recording;
use kiseki_telemetry::Record;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sample() -> Vec<Record> {
    read_recording(&dir().join("../kiseki-monitor/testdata/trident-sim-print.jsonl.gz")).unwrap()
}

/// The app after the stream up to stream time `t`.
fn app_at(t: f64) -> App {
    let mut app = App::default();
    for r in sample() {
        let at = match &r {
            Record::Snap(s) => s.t_s,
            Record::Event(e) => e.t_s,
            Record::Hello(_) | Record::BacklogEnd => 0.0,
        };
        if at > t {
            break;
        }
        app.hist.push_record(r);
    }
    app.status = "replaying sample".into();
    app
}

fn render(app: &App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw(f, app)).unwrap();
    let b = t.backend().buffer().clone();
    let mut s = String::new();
    for y in 0..h {
        for x in 0..w {
            s += b[(x, y)].symbol();
        }
        s = s.trim_end().to_string();
        s.push('\n');
    }
    s
}

fn check(name: &str, got: &str) {
    let p = dir().join("tests/monitor-snapshots").join(name);
    if std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&p, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&p).unwrap_or_else(|_| {
        panic!(
            "{} missing: run with KISEKI_UPDATE_SNAPSHOTS=1",
            p.display()
        )
    });
    assert!(
        want == got,
        "{name} differs from the snapshot:\n{got}\n(KISEKI_UPDATE_SNAPSHOTS=1 to accept)"
    );
}

#[test]
fn sample_stream_is_a_print() {
    let recs = sample();
    let Some(Record::Hello(h)) = recs.first() else {
        panic!("no hello");
    };
    assert_eq!(h.format, kiseki_telemetry::FORMAT);
    assert_eq!(h.printer, "trident-octopus-ebb36");
    let snaps = recs.iter().filter(|r| matches!(r, Record::Snap(_))).count();
    assert!(snaps > 1000, "{snaps}");
    assert!(
        recs.iter()
            .any(|r| matches!(r, Record::Snap(s) if s.motion.speed_mm_s.unwrap_or(0.0) > 50.0))
    );
}

#[test]
fn printing_large_and_small() {
    // Mid-print: the toolhead moves, the queues are full.
    let app = app_at(210.0);
    let big = render(&app, 160, 50);
    for want in [
        "trident-octopus-ebb36",
        "queued ms",
        "queue fill per motor",
        "toolhead",
        "segments",
        "links, 1 s mean",
        "events",
    ] {
        assert!(big.contains(want), "160x50 lacks `{want}`:\n{big}");
    }
    check("printing-160x50.txt", &big);
    let small = render(&app, 80, 24);
    for want in ["queued ms", "speed", "thermal", "events"] {
        assert!(small.contains(want), "80x24 lacks `{want}`:\n{small}");
    }
    check("printing-80x24.txt", &small);
}

#[test]
fn keys_change_the_view() {
    let mut app = app_at(210.0);
    let before = render(&app, 160, 50);
    assert!(!app.key(Key::NextDevice));
    let tool = render(&app, 160, 50);
    assert!(tool.contains("tool queue fill"), "{tool}");
    assert_ne!(before, tool);
    app.key(Key::Pause);
    assert!(render(&app, 160, 50).contains("PAUSED"));
    app.key(Key::Wider);
    assert!(render(&app, 160, 50).contains("window 120s"));
    assert!(app.key(Key::Quit));
}

#[test]
fn tiny_terminal_does_not_panic() {
    let app = app_at(210.0);
    for (w, h) in [(20, 5), (40, 10), (1, 1), (100, 30)] {
        render(&app, w, h);
    }
    render(&App::default(), 80, 24);
}
