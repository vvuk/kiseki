// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! TUI stage 3, the Calibrate tab, on the app over the fixtures (no
//! daemon): odd meshes and resonance results draw without panic, the
//! questions are bound to their targets, one long operation at a time,
//! Ctrl-C aborts it from any tab, it ends with a halt, an answer or a lost
//! session, picks by name and by coordinates. The end-to-end tests on the
//! in-process daemon are in `tests_e2e.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::ask::Target;
use crate::calib::{self, MeshCur, MeshPanel, ShaperPanel};
use crate::dump::{self, DashFixture};
use crate::oper::{self, OpEnd};
use crate::panel::{Effect, KeyId, Panel, PanelId, View};
use crate::shell::Tab;
use crate::tests_dash::{Tui, app, sends};
use crate::theme::Theme;
use kiseki_api::Call;
use kiseki_cli::console::Input;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::time::Duration;

/// The idle fixture in the Calibrate state: homed, a 9 x 9 mesh, MZV on
/// X, a resonance result of X; `op`: a heater calibration of ours
/// running (the daemon runs `heater.calibrate`); `session`: an eddy
/// session open.
pub(crate) fn calibrating(a: &mut Tui, op: bool, session: bool) {
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, session);
        if op {
            o["daemon"]["queue_running"] = serde_json::json!("heater.calibrate");
        }
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
    a.screen.extra.resonance = Some(Ok(last_x(dump::fixture_resonance("x", 734.0))));
    a.screen.extra.op = op.then(|| {
        let l = oper::long(&Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None,
        }))
        .unwrap();
        let mut o = oper::start(&l, Some(1_000_000), a.clock().now());
        o.push("heater-calibrate: heating");
        o
    });
    let now = a.clock().now();
    crate::app::sync_for_dump(&mut a.screen, now);
}

fn last_x(r: kiseki_api::ResonanceResult) -> kiseki_api::ResonanceLastResult {
    kiseki_api::ResonanceLastResult {
        x: kiseki_api::ResonanceAxisLast {
            result: Some(r),
            error: None,
            cleared: false,
        },
        ..Default::default()
    }
}

fn key(c: char) -> TermEvent {
    TermEvent::Key(Key::Char(c))
}

fn progress(seq: u64, name: &str, line: &str) -> kiseki_api::Event {
    kiseki_api::Event {
        seq,
        t_s: seq as f64,
        level: kiseki_api::Level::Info,
        message: format!("{name}: {line}"),
        progress: Some(name.into()),
    }
}

fn on_calibrate(a: &mut Tui, id: PanelId) {
    a.screen.tab = Tab::Calibrate;
    if let Some(b) = a.screen.board_mut() {
        b.focus_on(id);
        b.zoom = false;
    }
}

fn mesh(z: Vec<Vec<f64>>, min: [f64; 2], max: [f64; 2]) -> kiseki_api::MeshState {
    let nx = z.first().map_or(0, Vec::len) as u32;
    let ny = z.len() as u32;
    kiseki_api::MeshState {
        min,
        max,
        count: [nx, ny],
        z,
        reference: [0.0, 0.0],
        shift: 0.0,
        fade: [1.0, 10.0],
        stats: kiseki_api::MeshStatsState {
            min: 0.0,
            max: 0.0,
            range: 0.0,
            rms_from_plane: f64::NAN,
            mean: f64::INFINITY,
        },
        active: false,
        text: vec![],
    }
}

/// Meshes of 1 x 1, 2 x 2, 30 x 30, non-square, ragged, with NaN,
/// infinities and 1e308, corners that are not numbers, none at all and
/// one far too large: drawn basic and zoomed, in colour and without, at
/// many sizes (down to zero), never panic and never hang; invalid values
/// are counted and kept out of the range.
#[test]
fn odd_meshes_draw_without_panic() {
    let g = |nx: usize, ny: usize| -> Vec<Vec<f64>> {
        (0..ny)
            .map(|j| (0..nx).map(|i| (i as f64 - j as f64) * 0.01).collect())
            .collect()
    };
    let mut bad = g(5, 4);
    bad[0][0] = f64::NAN;
    bad[1][2] = f64::INFINITY;
    bad[2][3] = -1e308;
    bad[3][1] = 1e308;
    let cases: Vec<kiseki_api::MeshState> = vec![
        mesh(vec![vec![0.02]], [10.0, 10.0], [10.0, 10.0]),
        mesh(g(2, 2), [0.0, 0.0], [200.0, 200.0]),
        mesh(g(30, 30), [0.0, 0.0], [300.0, 300.0]),
        mesh(g(7, 3), [0.0, 0.0], [300.0, 100.0]),
        mesh(g(3, 11), [0.0, 0.0], [100.0, 300.0]),
        mesh(bad, [0.0, 0.0], [100.0, 100.0]),
        mesh(g(4, 4), [f64::NAN, 0.0], [f64::INFINITY, 1e308]),
        mesh(
            vec![vec![0.1], vec![0.1, 0.2, 0.3], vec![]],
            [0.0; 2],
            [9.0; 2],
        ),
        mesh(vec![vec![f64::NAN; 3]; 3], [0.0; 2], [9.0; 2]),
        mesh(vec![], [0.0; 2], [9.0; 2]),
        mesh(vec![vec![0.0; 500]; 400], [0.0; 2], [9.0; 2]),
    ];
    let gr = calib::grid(&cases[5]);
    assert_eq!(gr.bad, 4);
    assert!(gr.lo.unwrap().is_finite() && gr.hi.unwrap().abs() < 1.0);
    let huge = calib::grid(&cases[10]);
    assert_eq!((huge.nx, huge.ny), (calib::GRID_MAX, calib::GRID_MAX));
    assert_eq!(calib::grid(&cases[8]).lo, None);
    for m in &cases {
        let (mut a, clock) = app(DashFixture::Idle, (140, 42));
        // As the daemon sends it: JSON has no NaN or infinity (`null`
        // does not parse as a number), the largest numbers stand in.
        let mut sent = m.clone();
        for v in sent
            .z
            .iter_mut()
            .flatten()
            .chain(sent.min.iter_mut())
            .chain(sent.max.iter_mut())
        {
            if !v.is_finite() {
                *v = if *v < 0.0 { -f64::MAX } else { f64::MAX };
            }
        }
        sent.stats.rms_from_plane = 0.0;
        sent.stats.mean = f64::MAX;
        let v = serde_json::to_value(&sent).unwrap();
        a.screen.objs = Some(crate::tests_gate::model_with("dash-idle.json", |o| {
            o["mesh"]["mesh"] = v.clone();
        }));
        let gr = calib::grid(m);
        for colour in [true, false] {
            a.screen.theme = Theme { colour };
            let cx = a.screen.cx(clock.now());
            let mut p = MeshPanel::default();
            p.sync(&cx, View::Basic);
            for k in [KeyId::Left, KeyId::Up, KeyId::Right, KeyId::Down] {
                p.act(k, &cx, View::Basic);
            }
            for (w, h) in [(0, 0), (1, 1), (3, 2), (20, 6), (60, 20), (138, 38)] {
                for view in [View::Basic, View::Zoomed] {
                    let mut b = Buffer::empty(Rect::new(0, 0, w.max(1), h.max(1)));
                    p.draw(&mut b, Rect::new(0, 0, w, h), &cx, view);
                }
            }
            // The heat map with the values directly (NaN kept).
            let mut b = Buffer::empty(Rect::new(0, 0, 50, 20));
            for cur in [None, Some((0, 0)), Some((gr.nx, gr.ny)), Some((99, 99))] {
                calib::heat(&mut b, Rect::new(0, 0, 50, 20), &gr, cur, &a.screen.theme);
                calib::heat(&mut b, Rect::new(0, 0, 0, 0), &gr, cur, &a.screen.theme);
            }
        }
    }
}

/// A resonance result with no candidates, NaN, infinite and 1e308 values,
/// plot arrays of different lengths, no plot data, a flat plot: drawn
/// without panic; apply is off with its reason when there is nothing to
/// apply.
#[test]
fn odd_resonance_results_draw_without_panic() {
    let mut zero = dump::fixture_resonance("x", 10.0);
    zero.candidates.clear();
    zero.plot.shaped.clear();
    zero.suggested = 5;
    let mut nums = dump::fixture_resonance("x", f64::NAN);
    nums.plot.gain[3] = f64::NAN;
    nums.plot.gain[4] = f64::INFINITY;
    nums.plot.gain[5] = 1e308;
    nums.plot.frequency[6] = f64::NEG_INFINITY;
    nums.plot.shaped[1].truncate(3);
    nums.candidates[0].frequency = f64::NAN;
    nums.candidates[1].remaining = 1e308;
    nums.modes[0].frequency = f64::INFINITY;
    let mut empty = dump::fixture_resonance("x", 1.0);
    empty.plot = kiseki_api::ResonancePlot::default();
    empty.modes.clear();
    let mut flat = dump::fixture_resonance("x", 1.0);
    flat.plot.frequency = vec![50.0; 10];
    flat.plot.gain = vec![0.0; 10];
    for (name, r) in [
        ("zero", zero),
        ("nums", nums),
        ("empty", empty),
        ("flat", flat),
    ] {
        let (mut a, clock) = app(DashFixture::Idle, (140, 42));
        calibrating(&mut a, false, false);
        a.screen.extra.resonance = Some(Ok(last_x(r)));
        let cx = a.screen.cx(clock.now());
        let mut p = ShaperPanel::default();
        p.sync(&cx, View::Basic);
        for (w, h) in [(0, 0), (2, 2), (12, 4), (40, 12), (70, 30), (138, 38)] {
            for view in [View::Basic, View::Zoomed] {
                let mut b = Buffer::empty(Rect::new(0, 0, w.max(1), h.max(1)));
                p.draw(&mut b, Rect::new(0, 0, w, h), &cx, view);
            }
        }
        if name == "zero" {
            let keys = p.keys(&cx, View::Basic);
            let apply = keys.iter().find(|h| h.keys == [KeyId::Char('a')]).unwrap();
            assert!(apply.enabled.is_err(), "{name}: {:?}", apply.enabled);
            assert_eq!(p.act(KeyId::Char('a'), &cx, View::Basic), Effect::None);
        }
    }
}

/// The ramp runs from the first `ramp` token to the last; out of range
/// and not-a-number values are clamped (no panic).
#[test]
fn the_ramp_runs_through_the_tokens() {
    use crate::theme::{RAMP_0, RAMP_4};
    assert_eq!(calib::ramp(0.0), RAMP_0.color());
    assert_eq!(calib::ramp(1.0), RAMP_4.color());
    assert_eq!(calib::ramp(-3.0), RAMP_0.color());
    assert_eq!(calib::ramp(f64::INFINITY), calib::ramp(0.5));
    assert_eq!(calib::ramp(f64::NAN), calib::ramp(0.5));
}

/// Calibrates the hotend at 210 °C through the keys; the request's tag.
fn start_heater(a: &mut Tui, t: std::time::Instant) -> u64 {
    on_calibrate(a, PanelId::Models);
    a.handle(key('h'), t);
    let t1 = t + Duration::from_millis(1100);
    for c in "210".chars() {
        a.handle(key(c), t1);
    }
    a.handle(TermEvent::Key(Key::Enter), t1);
    let q = a.screen.question.clone().expect("the question");
    match a.handle(key('y'), q.opened + Duration::from_millis(600)) {
        Some(Input::Send { tag, .. }) => tag,
        r => panic!("y sent {r:?}"),
    }
}

/// The heater calibration: `h` opens the target field on the picked
/// heater; Enter asks, bound to the heater; `y` sends exactly one
/// `heater.calibrate` to it, which starts the operation; a second long
/// operation is then off, in the footer and at the gate.
#[test]
fn calibrate_a_heater_through_field_and_question() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    on_calibrate(&mut a, PanelId::Models);
    let t = clock.now();
    assert!(!sends(&a.handle(key('h'), t)));
    let f = a.screen.field.clone().expect("the target field");
    assert_eq!(f.what, crate::field::FieldUse::Calibrate("hotend".into()));
    let t1 = t + Duration::from_millis(1100);
    for c in "210".chars() {
        assert!(!sends(&a.handle(key(c), t1)));
    }
    assert!(!sends(&a.handle(TermEvent::Key(Key::Enter), t1)));
    let q = a.screen.question.clone().expect("the question");
    assert_eq!(q.target, Target::Heater("hotend".into()));
    // Inside the guard: nothing.
    assert!(!sends(
        &a.handle(key('y'), q.opened + Duration::from_millis(100))
    ));
    let r = a.handle(key('y'), q.opened + Duration::from_millis(600));
    let Some(Input::Send { call, .. }) = r else {
        panic!("y sent {r:?}");
    };
    assert_eq!(
        call,
        Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None
        })
    );
    let o = a.screen.extra.op.clone().expect("the operation");
    assert!(o.running());
    assert_eq!(o.what, "calibrate hotend at 210 °C");
    // A second long operation: off in the footer with the reason.
    on_calibrate(&mut a, PanelId::Mesh);
    let cx = a.screen.cx(t1);
    let p = a.screen.board().unwrap().focused().unwrap();
    let keys = p.keys(&cx, View::Basic);
    let m = keys.iter().find(|h| h.keys == [KeyId::Char('m')]).unwrap();
    assert!(
        m.enabled
            .as_ref()
            .is_err_and(|e| e.contains("one long operation at a time")),
        "{:?}",
        m.enabled
    );
}

/// A question open when another long operation starts sends nothing on
/// `y` (its key is off now, the question is withdrawn).
#[test]
fn a_question_open_when_an_operation_starts_sends_nothing() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    on_calibrate(&mut a, PanelId::Shaper);
    let t = clock.now();
    a.handle(key('r'), t);
    let q = a.screen.question.clone().expect("the measure question");
    assert_eq!(q.target, Target::Axis("x".into()));
    // Another client's mesh measure starts meanwhile.
    a.op_event(&progress(1, "bed-mesh", "probing point 1 of 25"));
    assert!(
        a.screen
            .extra
            .op
            .as_ref()
            .is_some_and(|o| o.running() && o.tag.is_none())
    );
    let r = a.handle(key('y'), t + Duration::from_millis(700));
    assert!(!sends(&r), "{r:?}");
    assert!(a.screen.question.is_none());
}

/// Questions are bound to their targets: the apply question goes when the
/// result is replaced; the accept question when the session changes; the
/// calibrate question when the heater goes.
#[test]
fn questions_follow_their_targets() {
    // Apply: the result replaced by a newer one.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    on_calibrate(&mut a, PanelId::Shaper);
    let t = clock.now();
    a.handle(key('a'), t);
    let q = a.screen.question.clone().expect("apply asked");
    assert!(matches!(&q.target, Target::Candidate { shaper, .. } if shaper == "mzv"));
    a.screen.extra.resonance = Some(Ok(last_x(dump::fixture_resonance("x", 999.0))));
    assert!(!sends(&a.handle(key('y'), t + Duration::from_millis(700))));
    assert!(a.screen.question.is_none());
    // Accept: the session closed and another opened.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, true);
    on_calibrate(&mut a, PanelId::Probe);
    let t = clock.now();
    a.handle(key('a'), t);
    assert_eq!(a.screen.question.as_ref().unwrap().target, Target::Eddy(7));
    a.screen.objs = Some(crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, true);
        o["calibration.eddy"]["session"]["id"] = serde_json::json!(8);
    }));
    assert!(!sends(&a.handle(key('y'), t + Duration::from_millis(700))));
    assert!(a.screen.question.is_none());
    // Calibrate: the heater went (a config reload).
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    on_calibrate(&mut a, PanelId::Models);
    let t = clock.now();
    a.handle(key('h'), t);
    let t1 = t + Duration::from_millis(1100);
    for c in "200".chars() {
        a.handle(key(c), t1);
    }
    a.handle(TermEvent::Key(Key::Enter), t1);
    assert!(a.screen.question.is_some());
    a.screen.objs = Some(crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        o.as_object_mut().unwrap().remove("heaters.hotend");
    }));
    assert!(!sends(&a.handle(key('y'), t1 + Duration::from_millis(700))));
    assert!(a.screen.question.is_none());
}

/// Ctrl-C aborts the running operation from any tab (one `machine.abort`
/// through the gate; again at once: nothing, the first is unanswered);
/// without an operation it sends nothing; nor when abort is off (a job
/// printing). The footer shows it.
#[test]
fn ctrl_c_aborts_the_operation_from_any_tab() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    a.screen.tab = Tab::Dashboard;
    let t = clock.now();
    let keys = crate::shell::keys(&a.screen, t, (140, 42));
    assert!(
        keys.iter()
            .any(|k| k.key == "Ctrl-C" && k.what.starts_with("abort calibrate") && k.on),
        "{keys:?}"
    );
    let r = a.handle(TermEvent::Key(Key::Ctrl('c')), t);
    assert!(
        matches!(
            r,
            Some(Input::Send {
                call: Call::MachineAbort,
                ..
            })
        ),
        "{r:?}"
    );
    assert!(!sends(&a.handle(TermEvent::Key(Key::Ctrl('c')), t)));
    // No operation: nothing.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    assert!(!sends(
        &a.handle(TermEvent::Key(Key::Ctrl('c')), clock.now())
    ));
    // Printing (the daemon would refuse the abort): nothing sent.
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    let l = oper::long(&Call::ResonanceMeasure(kiseki_api::ResonanceParams {
        axis: "x".into(),
        ..Default::default()
    }))
    .unwrap();
    a.screen.extra.op = Some(oper::start(&l, None, clock.now()));
    assert!(!sends(
        &a.handle(TermEvent::Key(Key::Ctrl('c')), clock.now())
    ));
}

/// The operation ends with the halt (not "running"), with the answer, or
/// when the session goes; another client's ends when the daemon runs
/// nothing any more.
#[test]
fn the_operation_ends_with_a_halt_an_answer_or_a_lost_session() {
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    let halted = crate::tests_gate::model_with("dash-halted.json", |o| dump::stage3(o, false));
    a.screen.model.doc = Some(halted.state_doc(0.0));
    a.screen.objs = Some(halted);
    a.poll_input();
    let o = a.screen.extra.op.clone().unwrap();
    assert!(matches!(o.end, Some((_, OpEnd::Halted(_)))), "{:?}", o.end);
    assert!(!o.running());
    // The answer.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    a.answer(tag, Err("cancelled: aborted (machine.abort)".into()));
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(
        o.end.map(|e| e.1),
        Some(OpEnd::Failed("cancelled: aborted (machine.abort)".into()))
    );
    // The session.
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    a.down("the daemon closed it");
    let o = a.screen.extra.op.clone().unwrap();
    assert!(matches!(o.end, Some((_, OpEnd::Lost(_)))), "{:?}", o.end);
    // Another client's: ends once the daemon runs nothing.
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    a.screen.extra.op = None;
    a.op_event(&progress(1, "resonance", "X: 40 Hz"));
    a.poll_input();
    assert!(a.screen.extra.op.as_ref().unwrap().running());
    let op = a.screen.extra.op.take();
    calibrating(&mut a, false, false);
    a.screen.extra.op = op;
    a.op_event(&progress(2, "resonance", "X: 50 Hz"));
    a.poll_input();
    let o = a.screen.extra.op.clone().unwrap();
    assert!(!o.running());
    assert_eq!(o.lines, ["X: 40 Hz", "X: 50 Hz"]);
}

/// The mesh cursor is kept by the point's coordinates: a new mesh with
/// that point keeps it (at another row and column), one without loses it.
#[test]
fn the_mesh_cursor_follows_the_point() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    let cx = a.screen.cx(t);
    let mut p = MeshPanel::default();
    p.sync(&cx, View::Basic);
    p.act(KeyId::Left, &cx, View::Basic);
    let c: MeshCur = p.cur.unwrap();
    assert_eq!((c.i, c.j, c.x, c.y), (3, 4, 92.5, 120.0));
    let at = |nx, ny| calib::grid(&serde_json::from_value(dump::fixture_mesh(nx, ny)).unwrap());
    assert_eq!(c.find(&at(9, 9)), Some((3, 4)));
    assert_eq!(c.find(&at(17, 17)), Some((6, 8)));
    assert_eq!(c.find(&at(4, 4)), None);
}

/// The shaper picked is kept by name when the candidates change order.
#[test]
fn the_shaper_pick_is_by_name() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    let mut p = ShaperPanel::default();
    p.sync(&a.screen.cx(t), View::Basic);
    assert_eq!(p.sel.name(), Some("mzv"));
    p.act(KeyId::Down, &a.screen.cx(t), View::Basic);
    assert_eq!(p.sel.name(), Some("zvd"));
    let mut r = dump::fixture_resonance("x", 734.0);
    r.candidates.reverse();
    a.screen.extra.resonance = Some(Ok(last_x(r)));
    let cx = a.screen.cx(t);
    let Effect::Ask(q) = p.act(KeyId::Char('a'), &cx, View::Basic) else {
        panic!("apply did not ask");
    };
    assert!(matches!(q.target, Target::Candidate { ref shaper, .. } if shaper == "zvd"));
}

/// The daemon's text in progress lines is scrubbed when drawn, on the
/// Calibrate tab and in the shell's line.
#[test]
fn progress_text_is_scrubbed() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    if let Some(o) = &mut a.screen.extra.op {
        o.push("heater-calibrate: \u{1b}[2J evil \u{202e}text");
    }
    for tab in [Tab::Dashboard, Tab::Calibrate] {
        a.screen.tab = tab;
        let b = dump::render(&a.screen, 140, 42, clock.now());
        let all: String = b.content().iter().map(|c| c.symbol()).collect();
        assert!(all.contains("evil"), "{tab:?}: the line is not shown");
        assert!(
            !all.chars().any(|c| c.is_control() || c == '\u{202e}'),
            "{tab:?}"
        );
    }
}
