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
        let call = Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Model,
        });
        let mut o = oper::ours(&call, 1_000_000, a.clock().now()).unwrap();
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
            response: None,
            samples: 0,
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
        motors: None,
        nozzle_on_bed: false,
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
            a.screen.theme = Theme::with_colour(colour);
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

/// The latest run gave no result but a response: the reason in full and the
/// measured gain are drawn, at any size, not an earlier run's result.
#[test]
fn a_run_without_a_result_shows_why_and_its_response() {
    let old = dump::fixture_resonance("x", 10.0);
    let response = kiseki_api::ResonanceResponse {
        band: [5.0, 130.0],
        plot: kiseki_api::ResonancePlot {
            shaped: Vec::new(),
            ..old.plot.clone()
        },
        output: Vec::new(),
    };
    let mut l = last_x(old);
    l.x.error = Some(format!(
        "no resonance found between 5 and 130 Hz: {} the end of it",
        "a long reason ".repeat(8)
    ));
    l.x.response = Some(response);
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    a.screen.extra.resonance = Some(Ok(l));
    let cx = a.screen.cx(clock.now());
    let mut p = ShaperPanel::default();
    p.sync(&cx, View::Basic);
    let hint = p
        .keys(&cx, View::Basic)
        .into_iter()
        .find(|k| k.label == "apply…");
    assert!(
        hint.unwrap()
            .enabled
            .unwrap_err()
            .contains("latest run gave no result")
    );
    for (w, h) in [(0, 0), (2, 2), (12, 4), (40, 12), (70, 30), (138, 38)] {
        for view in [View::Basic, View::Zoomed] {
            let mut b = Buffer::empty(Rect::new(0, 0, w.max(1), h.max(1)));
            p.draw(&mut b, Rect::new(0, 0, w, h), &cx, view);
            let text: String = b.content().iter().map(|c| c.symbol()).collect();
            if h >= 30 {
                assert!(text.contains("the end of it"), "{text}");
                assert!(text.contains("134 Hz") && !text.contains("with the picked shaper"));
                assert!(text.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));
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
    a.handle(key('t'), t);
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
    assert!(!sends(&a.handle(key('t'), t)));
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
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Model,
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
    a.handle(key('s'), t);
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
    a.handle(key('t'), t);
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

/// Our operation ends by its own request's answer only: a halt the state
/// shows is noted beside it ("halted, waiting for its answer"), and the
/// answer's reason is kept; an abort reads "aborted" by its code; a lost
/// session ends it with no answer, never "failed". Another client's ends
/// on a newer state that runs nothing, as "ended", never "done" (review
/// findings 1, 4, 5 and note 16).
#[test]
fn the_operation_ends_by_its_answer_a_lost_session_or_the_state() {
    use kiseki_api::ErrorCode;
    use kiseki_cli::console::AnswerError;
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    let halted = crate::tests_gate::model_with("dash-halted.json", |o| dump::stage3(o, false));
    a.screen.model.doc = Some(halted.state_doc(0.0));
    a.screen.objs = Some(halted);
    a.poll_input();
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.running(), "{o:?}");
    assert!(o.halted.is_some(), "{o:?}");
    assert_eq!(o.phase(), "halted, waiting for its answer");
    // Its answer ends it, the reason kept beside the halt.
    let why = "fault: heater calibration stopped by an emergency stop";
    a.answer(
        tag,
        Err(AnswerError {
            code: Some(ErrorCode::Fault),
            text: why.into(),
        }),
    );
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(o.phase(), "failed: the machine faulted · machine halted");
    assert_eq!(o.last().as_deref(), Some(why));
    // An abort: by the code only.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    let why = "cancelled: heater.calibrate: aborted (machine.abort) before it started";
    a.answer(
        tag,
        Err(AnswerError {
            code: Some(ErrorCode::Cancelled),
            text: why.into(),
        }),
    );
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(
        o.end.map(|e| e.1),
        Some(OpEnd::Failed {
            code: ErrorCode::Cancelled,
            why: why.into()
        })
    );
    // A refusal (finding 5, E4): a halt after it does not relabel it.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    let why = "refused: no accelerometer";
    a.answer(
        tag,
        Err(AnswerError {
            code: Some(ErrorCode::Refused),
            text: why.into(),
        }),
    );
    let halted = crate::tests_gate::model_with("dash-halted.json", |o| dump::stage3(o, false));
    a.screen.model.doc = Some(halted.state_doc(0.0));
    a.screen.objs = Some(halted);
    a.poll_input();
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(o.phase(), "failed");
    assert_eq!(o.last().as_deref(), Some(why));
    // The session lost: not ended, not failed; it may still run.
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    a.down("the daemon closed it");
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.running() && o.dropped && !o.ours(), "{o:?}");
    assert_eq!(o.phase(), "connection lost");
    // No answer (the session ended by a quit): the same, never a failure.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    a.answer(tag, Err("no answer: the session ended".into()));
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.running() && o.dropped, "{o:?}");
    assert_eq!(
        o.last().as_deref(),
        Some(
            "connection lost during calibrate hotend at 210 °C: it may still be running on the printer"
        )
    );
    // Another client's: runs while the state runs a command; on a newer
    // state that runs none it is "ended", its result not known.
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    a.screen.extra.op = None;
    a.op_event(&progress(1, "resonance", "X: 40 Hz"));
    a.poll_input();
    assert!(a.screen.extra.op.as_ref().unwrap().running());
    let op = a.screen.extra.op.take();
    // The same state (not newer) running nothing: still running.
    calibrating(&mut a, false, false);
    let seq = a.screen.objs.as_ref().unwrap().seq;
    a.screen.extra.op = op;
    a.screen.extra.op.as_mut().unwrap().seq_at = seq;
    a.op_event(&progress(2, "resonance", "X: 50 Hz"));
    a.poll_input();
    assert!(a.screen.extra.op.as_ref().unwrap().running());
    a.screen.objs.as_mut().unwrap().seq = seq + 1;
    a.poll_input();
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(o.end.as_ref().map(|e| &e.1), Some(&OpEnd::Ended));
    assert_eq!(
        o.phase(),
        "ended (started by another client; result not known here)"
    );
    assert_eq!(o.lines, ["X: 40 Hz", "X: 50 Hz"]);
    // Drawn without the success mark, its last line kept.
    a.screen.tab = Tab::Calibrate;
    let b = dump::render(&a.screen, 140, 42, a.clock().now());
    let all = dump::text(&b).join("\n");
    assert!(
        all.contains("■ resonance · ended (started by another client"),
        "{all}"
    );
    assert!(!all.contains("✓"), "{all}");
}

/// Review finding 2 (E7): a line after our answer is never ours; a run of
/// another client's that starts at once behind ours is followed as its own
/// from its first line, and Ctrl-C then asks (it is not ours).
#[test]
fn a_line_after_our_answer_is_another_clients() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    a.op_event(&progress(1, "heater-calibrate", "heating hotend to 210 °C"));
    // A line of another name while ours runs is not ours (another
    // client's run, ours waiting behind it): ours keeps its lines.
    a.op_event(&progress(2, "resonance", "X: 40 Hz"));
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.ours() && o.running(), "{o:?}");
    assert_eq!(o.lines, ["heating hotend to 210 °C"]);
    a.answer(tag, Ok(serde_json::json!({"output": []})));
    let ours = a.screen.extra.op.clone().unwrap();
    assert!(!ours.running());
    // The queued run of another client starts at once.
    calibrating(&mut a, false, false);
    a.screen.extra.op = Some(ours);
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        o["daemon"]["queue_running"] = serde_json::json!("heater.calibrate");
    });
    a.screen.objs = Some(m);
    a.op_event(&progress(
        2,
        "heater-calibrate",
        "measuring the starting temperature (5 s)",
    ));
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.running() && !o.ours(), "{o:?}");
    assert_eq!(o.lines, ["measuring the starting temperature (5 s)"]);
    // Ctrl-C asks, naming it as another client's; nothing sent.
    let t = clock.now() + Duration::from_secs(3);
    let r = a.handle(TermEvent::Key(Key::Ctrl('c')), t);
    assert!(!sends(&r), "{r:?}");
    let q = a.screen.question.clone().expect("Ctrl-C asks");
    assert!(q.yes.contains("another client's"), "{q:?}");
    assert_eq!(q.target, Target::Running("heater.calibrate".into()));
    let r = a.handle(key('y'), t + Duration::from_millis(600));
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
}

/// Opens a mode on the app at a time.
type Opener = fn(&mut Tui, std::time::Instant);

/// Review finding 3 (E5): Ctrl-C aborts our operation from every mode
/// (help, a number field, a question, zoom, the search, the `/` line),
/// closing that mode; a second Ctrl-C at once is held back by the first's
/// pending answer, and goes out a second later (the first may be lost).
#[test]
fn ctrl_c_aborts_from_every_mode() {
    let modes: [(&str, Opener); 6] = [
        ("help", |a, t| {
            a.handle(key('?'), t);
            assert!(a.screen.help);
        }),
        ("field", |a, t| {
            a.screen.tab = Tab::Dashboard;
            if let Some(b) = a.screen.board_mut() {
                b.focus_on(PanelId::Temps);
            }
            a.handle(key('t'), t);
            assert!(a.screen.field.is_some(), "the target field");
        }),
        ("question", |a, t| {
            a.screen.question = Some(crate::ask::Question {
                panel: PanelId::Machine,
                key: 'm',
                text: "Release the motors?".into(),
                yes: "release".into(),
                no: "keep".into(),
                call: crate::panel::Req::Call(Call::MachineDisable),
                what: "release the motors".into(),
                target: Target::Machine,
                opened: t,
            });
        }),
        ("zoom", |a, t| {
            // The Calibrate tab has no zoom: another tab's.
            a.screen.tab = Tab::Tune;
            a.handle(key('z'), t);
            assert!(a.screen.board().unwrap().zoom);
        }),
        ("search", |a, t| {
            a.screen.tab = Tab::Files;
            if let Some(b) = a.screen.board_mut() {
                b.focus_on(PanelId::Files);
            }
            a.handle(key('f'), t);
            a.handle(key('c'), t + Duration::from_millis(1200));
            assert!(a.screen.field.is_some(), "the search");
        }),
        ("line", |a, t| {
            a.screen.tab = Tab::Dashboard;
            a.handle(key('/'), t);
            assert!(a.screen.line_open);
        }),
    ];
    for (name, open) in modes {
        let (mut a, clock) = app(DashFixture::Idle, (140, 42));
        calibrating(&mut a, true, false);
        let op = a.screen.extra.op.clone();
        let t = clock.now();
        open(&mut a, t);
        a.screen.extra.op = op.clone();
        let r = a.handle(TermEvent::Key(Key::Ctrl('c')), t + Duration::from_secs(2));
        assert!(
            matches!(
                r,
                Some(Input::Send {
                    call: Call::MachineAbort,
                    ..
                })
            ),
            "{name}: {r:?}"
        );
        assert!(
            !a.screen.help
                && a.screen.field.is_none()
                && a.screen.question.is_none()
                && !a.screen.line_open
                && a.screen.board().is_none_or(|b| !b.zoom),
            "{name}: a mode stayed open"
        );
        // At once again: held back (the first is unanswered); a second
        // later: sent again.
        let r = a.handle(
            TermEvent::Key(Key::Ctrl('c')),
            t + Duration::from_millis(2_300),
        );
        assert!(!sends(&r), "{name}: {r:?}");
        let r = a.handle(
            TermEvent::Key(Key::Ctrl('c')),
            t + Duration::from_millis(4_500),
        );
        assert!(
            matches!(
                r,
                Some(Input::Send {
                    call: Call::MachineAbort,
                    ..
                })
            ),
            "{name}: again {r:?}"
        );
    }
}

/// Ctrl-C right after `y`, before the state shows our command running
/// (note 14): the abort goes out (ours may be on its way); while another
/// client's command runs ahead of ours, it asks, naming that command.
#[test]
fn ctrl_c_for_ours_not_yet_running() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    start_heater(&mut a, t);
    a.screen.tab = Tab::Dashboard;
    let keys = crate::shell::keys(&a.screen, t + Duration::from_secs(2), (140, 42));
    assert!(keys.iter().any(|k| k.key == "Ctrl-C" && k.on), "{keys:?}");
    let r = a.handle(TermEvent::Key(Key::Ctrl('c')), t + Duration::from_secs(2));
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
    // Behind another command.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    start_heater(&mut a, t);
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        o["daemon"]["queue_running"] = serde_json::json!("gcode.run");
    });
    a.screen.objs = Some(m);
    let r = a.handle(TermEvent::Key(Key::Ctrl('c')), t + Duration::from_secs(2));
    assert!(!sends(&r), "{r:?}");
    let q = a.screen.question.clone().expect("asks");
    assert_eq!(q.target, Target::Running("gcode.run".into()));
    assert!(q.text.contains("has not started"), "{}", q.text);
}

/// Review finding 6: an abort that halts the machine says so where it is
/// offered (the panel's `x`, the footer's Ctrl-C, the shell's line), for
/// a mesh measure and Z levelling; not for a heater calibration.
#[test]
fn an_abort_that_halts_says_so() {
    for (line, halts) in [
        (oper::MESH_LINE, true),
        (oper::TILT_LINE, true),
        ("heater", false),
    ] {
        let (mut a, clock) = app(DashFixture::Idle, (140, 42));
        calibrating(&mut a, true, false);
        if line != "heater" {
            let call = Call::GcodeRun(kiseki_api::GcodeRunParams { line: line.into() });
            a.screen.extra.op = oper::ours(&call, 1_000_000, clock.now());
            let m = crate::tests_gate::model_with("dash-idle.json", |o| {
                dump::stage3(o, false);
                o["daemon"]["queue_running"] = serde_json::json!("gcode.run");
            });
            a.screen.objs = Some(m);
        }
        let t = clock.now();
        let o = a.screen.extra.op.clone().unwrap();
        on_calibrate(&mut a, o.panel);
        let keys = crate::shell::keys(&a.screen, t, (140, 42));
        let says = |w: &str| w.contains("halts the machine: recover and home after");
        let c = keys.iter().find(|k| k.key == "Ctrl-C").unwrap();
        assert_eq!(says(&c.what), halts, "{line}: {c:?}");
        let x = keys.iter().find(|k| k.key == "x").unwrap();
        assert_eq!(says(&x.what), halts, "{line}: {x:?}");
        a.screen.tab = Tab::Dashboard;
        let b = dump::render(&a.screen, 140, 42, t);
        let all = dump::text(&b).join("\n");
        assert_eq!(all.contains("(halts the machine"), halts, "{line}: {all}");
        // Another client's: the footer says it too (note 7).
        let name = match line {
            oper::MESH_LINE => "bed-mesh",
            oper::TILT_LINE => "z-tilt",
            _ => "heater-calibrate",
        };
        let seq = a.screen.objs.as_ref().unwrap().seq;
        a.screen.extra.op = Some(oper::foreign(name, "a line", seq, t));
        let keys = crate::shell::keys(&a.screen, t, (140, 42));
        let c = keys.iter().find(|k| k.key == "Ctrl-C").unwrap();
        assert!(c.what.contains("(another client's)"), "{line}: {c:?}");
        assert_eq!(says(&c.what), halts, "{line}: {c:?}");
    }
}

/// Note 16: `q` while our operation runs asks; any other key stays; `y`
/// quits. Without an operation of ours `q` quits at once.
#[test]
fn q_asks_while_our_operation_runs() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    let t = clock.now();
    a.screen.tab = Tab::Dashboard;
    assert!(a.handle(key('q'), t).is_none());
    let q = a.screen.question.clone().expect("q asks");
    assert!(q.yes.contains("keeps running on the printer"), "{q:?}");
    let keys = crate::shell::keys(&a.screen, t, (140, 42));
    assert!(
        keys.iter().any(|k| k.what.contains("keeps running")),
        "{keys:?}"
    );
    assert!(a.handle(key('n'), t + Duration::from_secs(1)).is_none());
    assert!(a.screen.question.is_none());
    a.handle(key('q'), t + Duration::from_secs(3));
    let r = a.handle(key('y'), t + Duration::from_millis(3_600));
    assert_eq!(r, Some(Input::Eof));
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    a.screen.tab = Tab::Dashboard;
    assert_eq!(a.handle(key('q'), clock.now()), Some(Input::Eof));
}

/// Mutation M2: the gate refuses a second long operation while one runs,
/// whatever the panel's keys say.
#[test]
fn the_gate_refuses_a_second_long_operation() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    // Sent from a key that is on while the operation runs (`x`, its
    // abort), so no panel rule stands in front: the gate alone holds the
    // one-at-a-time rule for a long request.
    let m = crate::tests_gate::model_with("dash-idle.json", |o| dump::stage3(o, false));
    a.screen.objs = Some(m);
    assert_eq!(a.enable_why(PanelId::Models, KeyId::Char('x')), None);
    let call = Call::GcodeRun(kiseki_api::GcodeRunParams {
        line: oper::MESH_LINE.into(),
    });
    let r = a.send_for_test(PanelId::Models, KeyId::Char('x'), call, clock.now());
    assert!(
        r.as_ref()
            .is_err_and(|e| e.contains("one long operation at a time")),
        "{r:?}"
    );
}

/// Mutation M6: the calibrate question is bound to its heater: a question
/// whose heater is not listed sends nothing even while the panel's pick
/// (another heater) keeps its key on.
#[test]
fn the_calibrate_question_is_bound_to_its_heater() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    on_calibrate(&mut a, PanelId::Models);
    let t = clock.now();
    let mut q = crate::ask::Question {
        panel: PanelId::Models,
        key: 't',
        text: "Calibrate gone?".into(),
        yes: "calibrate".into(),
        no: "keep".into(),
        call: crate::panel::Req::Call(Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
            heater: "gone".into(),
            target: 200.0,
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Model,
        })),
        what: "calibrate gone at 200 °C".into(),
        target: Target::Heater("gone".into()),
        opened: t,
    };
    a.screen.question = Some(q.clone());
    assert!(!sends(&a.handle(key('y'), t + Duration::from_millis(700))));
    assert!(a.screen.question.is_none());
    // The same question bound to a listed heater sends.
    q.target = Target::Heater("hotend".into());
    a.screen.question = Some(q);
    assert!(sends(&a.handle(key('y'), t + Duration::from_millis(800))));
}

/// Note 10: while it calibrates, Heater models shows the calibration's
/// target (the heater's own target is 0 then).
#[test]
fn heater_models_shows_the_calibration_target() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, true, false);
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        o["daemon"]["queue_running"] = serde_json::json!("heater.calibrate");
        o["heaters.hotend"]["control"] = serde_json::json!("calibration");
        o["heaters.hotend"]["target"] = serde_json::json!(0.0);
    });
    a.screen.objs = Some(m);
    on_calibrate(&mut a, PanelId::Models);
    let b = dump::render(&a.screen, 140, 42, clock.now());
    let all = dump::text(&b).join("\n");
    let row = all
        .lines()
        .find(|l| l.contains("calibrating"))
        .unwrap_or_else(|| panic!("{all}"));
    assert!(row.contains("/ 210 °C"), "{row}");
}

/// Review note 12 and the coordinator's ruling D: within one tab no
/// letter means two different machine actions in different panels. Every
/// tab's panels, basic and zoomed, in every fixture state: each letter's
/// actions (the method it sends or asks for, the field it opens) are
/// collected per panel, and two panels of one tab never differ.
#[test]
fn no_letter_means_two_actions_in_one_tab() {
    use crate::panel::Req;
    use std::collections::{BTreeMap, BTreeSet};
    let mut acts: BTreeMap<(String, char), BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    for (f, variant) in crate::tests_dash::fixtures() {
        let (mut a, clock) = app(f, (140, 42));
        match variant {
            1 => crate::tests_gate::homed_idle(&mut a),
            2 => crate::tests_dash::queue_busy(&mut a),
            3 => calibrating(&mut a, false, false),
            4 => calibrating(&mut a, true, false),
            5 => calibrating(&mut a, false, true),
            _ => {}
        }
        let now = clock.now();
        for tab in crate::tests_dash::BOARDS {
            let n = a.screen.board_of(tab).map_or(0, |b| b.panels.len());
            for focus in 0..n {
                for zoom in [false, true] {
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
                    let b = crate::shell::board_in(&mut s.dash, &mut s.others, tab).unwrap();
                    b.focus = focus;
                    b.zoom = zoom;
                    let view = b.view();
                    let p = &mut b.panels[focus];
                    if !p.shown(&cx) {
                        continue;
                    }
                    let id = p.id();
                    for h in p.keys(&cx, view) {
                        if h.enabled.is_err() {
                            continue;
                        }
                        for k in h.keys {
                            let KeyId::Char(c) = k else { continue };
                            // Reads (list again, read again) act on nothing.
                            let read = |c: &Call| {
                                kiseki_api::METHODS
                                    .iter()
                                    .any(|(m, k)| *m == c.method() && *k == kiseki_api::Class::Read)
                            };
                            let what = match p.act(k, &cx, view) {
                                Effect::Send { call, .. } if read(&call) => continue,
                                Effect::Send { call, .. } => call.method().to_string(),
                                Effect::Ask(q) => match q.call {
                                    Req::Call(c) => c.method().to_string(),
                                    r => r.method().to_string(),
                                },
                                Effect::Field(f) => {
                                    let d = format!("{:?}", f.what);
                                    format!("field {}", d.split('(').next().unwrap_or(""))
                                }
                                Effect::Upload { .. } => "upload".into(),
                                Effect::StopUpload => "stop the upload".into(),
                                _ => continue,
                            };
                            acts.entry((format!("{tab:?}"), c))
                                .or_default()
                                .entry(format!("{id:?}"))
                                .or_default()
                                .insert(what);
                        }
                    }
                }
            }
        }
    }
    // Stage 1 and 2 letters that break the rule, left as they are until
    // their own change (K-946): the Dashboard's Job and Machine panels
    // (`r` resume / recover, `c` cancel / clear the queue) and the Machine
    // tab's Machine and Fans panels (`e` motors on / type a duty).
    // Each with its panels and their actions, exactly: a new clash, a
    // third panel under one of these letters, or one of them fixed (drop
    // it here then) fails.
    let known: BTreeSet<String> = [
        "Dashboard 'c': {\"Job\": {\"job.cancel\"}, \"Machine\": {\"queue.clear\"}}",
        "Dashboard 'r': {\"Job\": {\"job.resume\"}, \"Machine\": {\"machine.recover\"}}",
        "Machine 'e': {\"Fans\": {\"field Fan\"}, \"Machine\": {\"machine.enable\"}}",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let mut clashes = BTreeSet::new();
    for ((tab, c), panels) in &acts {
        let all: BTreeSet<&String> = panels.values().flatten().collect();
        if panels.len() > 1 && all.len() > 1 {
            clashes.insert(format!("{tab} '{c}': {panels:?}"));
        }
    }
    assert_eq!(
        clashes, known,
        "the letters that mean two actions in one tab"
    );
    // Not vacuous: the Calibrate tab's letters were seen.
    for c in ['m', 'h', 't', 'a', 's', 'x', 'e', 'd'] {
        assert!(
            acts.contains_key(&("Calibrate".to_string(), c)),
            "'{c}' never acted"
        );
    }
}

/// Review finding 7 (U1): the heat map's cursor stays inside the map,
/// whatever the map's size against the mesh's (sampled across or down),
/// in colour and without, at every corner and the middle.
#[test]
fn the_cursor_stays_inside_the_map() {
    let z: Vec<Vec<f64>> = (0..20)
        .map(|j| (0..20).map(|i| (i + 20 * j) as f64 * 0.001).collect())
        .collect();
    for (nx, ny) in [(20usize, 20usize), (5, 5), (20, 3), (3, 20)] {
        let zz: Vec<Vec<f64>> = z.iter().take(ny).map(|r| r[..nx].to_vec()).collect();
        let g = calib::grid(&mesh(zz, [0.0, 0.0], [200.0, 200.0]));
        for colour in [false, true] {
            for (w, h) in [
                (40u16, 8u16),
                (40, 5),
                (12, 8),
                (10, 30),
                (19, 9),
                (3, 2),
                (1, 1),
            ] {
                for cur in [
                    (0, 0),
                    (nx - 1, 0),
                    (0, ny - 1),
                    (nx - 1, ny - 1),
                    (nx / 2, ny / 2),
                ] {
                    let area = Rect::new(2, 1, w, h);
                    let mut buf = Buffer::empty(Rect::new(0, 0, 80, 40));
                    let mw =
                        calib::heat(&mut buf, area, &g, Some(cur), &Theme::with_colour(colour));
                    let mut at = None;
                    for y in 0..40u16 {
                        for x in 0..80u16 {
                            if buf[(x, y)].symbol() == "◆" {
                                at = Some((x, y));
                            }
                        }
                    }
                    let (x, y) =
                        at.unwrap_or_else(|| panic!("no cursor {nx}x{ny} {w}x{h} {cur:?}"));
                    assert!(
                        x >= area.x && x < area.x + mw && y >= area.y && y < area.bottom(),
                        "{nx}x{ny} colour={colour} area={w}x{h} cur={cur:?}: ◆ at {:?}",
                        (x, y)
                    );
                }
            }
        }
    }
}

/// Review note 9 (U2): a mesh over 100 points a side is cropped to its
/// first 100, each at its own coordinates.
#[test]
fn a_large_mesh_is_cropped_at_its_own_coordinates() {
    let z: Vec<Vec<f64>> = (0..150)
        .map(|_| (0..301).map(|i| i as f64 * 0.001).collect())
        .collect();
    let g = calib::grid(&mesh(z, [0.0, 0.0], [300.0, 149.0]));
    assert_eq!((g.nx, g.ny), (calib::GRID_MAX, calib::GRID_MAX));
    assert_eq!(g.xs[g.nx - 1], 99.0);
    assert_eq!(g.at(g.nx - 1, 0), Some(0.099));
    assert_eq!(g.ys[g.ny - 1], 99.0);
}

/// Review finding 8: without colour every value is a visible shade (the
/// lowest included: no blank cell inside the map), and the legend is drawn
/// from the same shades.
#[test]
fn without_colour_the_lowest_value_shows() {
    for k in 0..=20 {
        assert!("░▒▓█".contains(calib::shade(k as f64 / 20.0)), "{k}");
    }
    assert_eq!(calib::shade(0.0), "░");
    assert_eq!(calib::shade(1.0), "█");
    let z: Vec<Vec<f64>> = (0..5)
        .map(|j| (0..5).map(|i| (i + j) as f64 * 0.01).collect())
        .collect();
    let g = calib::grid(&mesh(z, [0.0, 0.0], [100.0, 100.0]));
    let area = Rect::new(0, 0, 20, 5);
    let mut buf = Buffer::empty(area);
    let mw = calib::heat(&mut buf, area, &g, None, &Theme::plain());
    for y in 0..5 {
        for x in 0..mw {
            assert!(
                "░▒▓█".contains(buf[(x, y)].symbol()),
                "({x}, {y}): {:?}",
                buf[(x, y)].symbol()
            );
        }
    }
    // The legend's row runs from the lowest shade to the highest.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    a.screen.theme = Theme::plain();
    on_calibrate(&mut a, PanelId::Mesh);
    let b = dump::render(&a.screen, 140, 42, clock.now());
    let all = dump::text(&b).join("\n");
    assert!(all.contains("-0.056 ░░▒▒▒▓▓▓██ +0.150"), "{all}");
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

/// A clear frequency with a shape that is not ideal can be applied: the
/// warning is shown with the result and in the question, and the figures are
/// marked as estimates. One that is not clear is not, and says so.
#[test]
fn a_shaper_from_an_estimate_is_applied_with_its_warning() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    let said = "Resonance frequency is clear, but shape is not ideal";
    let mut r = dump::fixture_resonance("x", 734.0);
    r.warning = Some(format!("{said}: remaining vibration is an estimate."));
    a.screen.extra.resonance = Some(Ok(last_x(r.clone())));
    let p = |a: &Tui| {
        let mut p = ShaperPanel::default();
        p.sync(&a.screen.cx(t), View::Basic);
        p
    };
    let table = |a: &Tui, r: &kiseki_api::ResonanceResult| {
        let lines = p(a).table(&a.screen.cx(t), r, 120);
        lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = table(&a, &r);
    // Only the worst case, as a bound: the nominal figure is the ideal one.
    let c = &r.candidates[r.suggested];
    let bound = format!("<{:.0}%", (c.worst * 100.0 - 1e-9).ceil().max(1.0));
    let row = text
        .lines()
        .find(|l| l.contains('★') && l.contains(" ms "))
        .unwrap();
    let cells: Vec<&str> = row.split_whitespace().collect();
    assert!(
        text.contains(said) && cells.contains(&"-") && cells.contains(&bound.as_str()),
        "{text}"
    );
    assert!(!text.contains('~'), "{text}");
    let Effect::Ask(q) = p(&a).act(KeyId::Char('a'), &a.screen.cx(t), View::Basic) else {
        panic!("apply did not ask");
    };
    assert!(q.text.contains(said), "{}", q.text);
    r.warning = None;
    r.unresolved = true;
    let text = table(&a, &r);
    assert!(
        text.contains("the resonance frequency is not clear") && !text.contains('~'),
        "{text}"
    );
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

/// The state now: the idle Calibrate fixture whose daemon runs `method`
/// (none: no command), at objects sequence `seq`.
fn runs(a: &mut Tui, method: Option<&str>, seq: u64) {
    let mut m = crate::tests_gate::model_with("dash-idle.json", |o| {
        dump::stage3(o, false);
        if let Some(r) = method {
            o["daemon"]["queue_running"] = serde_json::json!(r);
        }
    });
    m.seq = seq;
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
    a.poll_input();
}

/// Delta review finding 1 (D1 and its live runs): a held Ctrl-C or `x`
/// (key repeat at 8 ms and 33 ms) across the end of our heater
/// calibration, with another client's calibration queued behind it, sends
/// exactly one `machine.abort`. Once the abort is answered no further one
/// goes out for ours (D1: the next repeat used to send at once); after
/// ours ends, the same run of the key never acts on theirs (no abort, no
/// question). A fresh press, a second after the key is let go, asks.
#[test]
fn a_held_abort_key_sends_one_abort() {
    use kiseki_api::ErrorCode;
    use kiseki_cli::console::AnswerError;
    for every in [8u64, 33] {
        for k in [Key::Ctrl('c'), Key::Char('x')] {
            let (mut a, clock) = app(DashFixture::Idle, (140, 42));
            calibrating(&mut a, false, false);
            let t0 = clock.now();
            let tag = start_heater(&mut a, t0);
            runs(&mut a, Some("heater.calibrate"), 10);
            a.op_event(&progress(1, "heater-calibrate", "heating hotend to 210 °C"));
            on_calibrate(&mut a, PanelId::Models);
            let t = t0 + Duration::from_secs(10);
            let mut aborts = Vec::new();
            let mut ours_ended = false;
            let mut ms = 0;
            while ms < 2_000 {
                // Ours ends 40 ms after the first press (the daemon's
                // calibration thread at its next check); another client's,
                // queued behind it, starts at once.
                if !ours_ended && ms >= 40 {
                    ours_ended = true;
                    a.answer(
                        tag,
                        Err(AnswerError {
                            code: Some(ErrorCode::Refused),
                            text: "refused: heater calibration aborted; the heater is off".into(),
                        }),
                    );
                    runs(&mut a, Some("heater.calibrate"), 11);
                    a.op_event(&progress(
                        2,
                        "heater-calibrate",
                        "measuring the starting temperature (5 s)",
                    ));
                }
                if let Some(Input::Send {
                    call: Call::MachineAbort,
                    tag: abort,
                }) = a.handle(TermEvent::Key(k), t + Duration::from_millis(ms))
                {
                    aborts.push(ms);
                    // The daemon answers at once.
                    a.answer(
                        abort,
                        Ok(serde_json::json!({"running": "heater.calibrate", "effect": "signalled"})),
                    );
                }
                assert!(a.screen.question.is_none(), "{every} {k:?} at {ms}: asked");
                ms += every;
            }
            assert_eq!(aborts, [0], "{every} ms, {k:?}");
            let o = a.screen.extra.op.clone().unwrap();
            assert!(o.running() && !o.ours(), "theirs runs on: {o:?}");
            // A fresh press asks about theirs.
            let r = a.handle(TermEvent::Key(k), t + Duration::from_millis(3_100));
            assert!(!sends(&r), "{r:?}");
            let q = a.screen.question.clone().expect("a fresh press asks");
            assert!(q.yes.contains("another client's"), "{q:?}");
        }
    }
    // D1 alone: ours still running, its abort answered: the repeats send
    // nothing, the footer shows the abort off, and says why.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t0 = clock.now();
    start_heater(&mut a, t0);
    runs(&mut a, Some("heater.calibrate"), 10);
    let t = t0 + Duration::from_secs(10);
    let mut sent = 0;
    for i in 0..60u64 {
        if let Some(Input::Send { tag, .. }) = a.handle(
            TermEvent::Key(Key::Ctrl('c')),
            t + Duration::from_millis(33 * i),
        ) {
            sent += 1;
            a.answer(
                tag,
                Ok(serde_json::json!({"running": "heater.calibrate", "effect": "signalled"})),
            );
        }
    }
    assert_eq!(sent, 1);
    assert!(a.screen.extra.op.as_ref().unwrap().running());
    // Let go, then a fresh press: still none (one abort per operation).
    let at = t + Duration::from_secs(5);
    assert!(!sends(&a.handle(TermEvent::Key(Key::Ctrl('c')), at)));
    let keys = crate::shell::keys(&a.screen, at, (140, 42));
    let c = keys.iter().find(|k| k.key == "Ctrl-C").unwrap();
    assert!(!c.on, "{c:?}");
    assert!(
        a.screen
            .flash
            .as_deref()
            .is_some_and(|f| f.contains("abort sent and answered")),
        "{:?}",
        a.screen.flash
    );
}

/// Delta review finding 3 (mutation N4): the footer shows Ctrl-C off when
/// the abort cannot act (another client's operation while the daemon runs
/// no command; ours during a paused job), and the key then refuses with
/// that same reason.
#[test]
fn the_footer_shows_ctrl_c_off_when_it_cannot_act() {
    // Another client's, no command running.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t = clock.now();
    let seq = a.screen.objs.as_ref().unwrap().seq;
    a.screen.extra.op = Some(oper::foreign("resonance", "resonance: X: 40 Hz", seq, t));
    // Paused job, ours running.
    let (mut b, clock_b) = app(DashFixture::Paused, (140, 42));
    let call = Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
        heater: "hotend".into(),
        target: 210.0,
        fan: None,
        method: kiseki_api::HeaterCalibrateMethod::Model,
    });
    b.screen.extra.op = oper::ours(&call, 1_000_000, clock_b.now());
    for (name, x, at) in [
        ("another client's", &mut a, t),
        ("paused", &mut b, clock_b.now()),
    ] {
        x.screen.tab = Tab::Dashboard;
        let o = x.screen.extra.op.clone().unwrap();
        let why = calib::abort_why(&x.screen.cx(at), &o).expect("off");
        let keys = crate::shell::keys(&x.screen, at, (140, 42));
        let c = keys.iter().find(|k| k.key == "Ctrl-C").unwrap();
        assert!(!c.on, "{name}: {c:?}");
        let r = x.handle(TermEvent::Key(Key::Ctrl('c')), at);
        assert!(!sends(&r), "{name}: {r:?}");
        assert!(x.screen.question.is_none(), "{name}");
        assert_eq!(
            x.screen.flash.as_deref(),
            Some(format!("not sent: {why}").as_str()),
            "{name}"
        );
    }
}

/// Delta review finding 2: the session lost while ours is unanswered. It
/// is not drawn ended: "connection lost during WHAT: it may still be
/// running on the printer". The abort is offered as a question ("may be
/// another client's") as soon as the state runs a command; the state or a
/// progress line showing it running reads "running (started here before
/// the connection dropped; …)", never "another client". It ends ("ended",
/// result not known here) on a newer state that runs nothing, or when its
/// abort is answered.
#[test]
fn a_lost_session_keeps_ours_as_maybe_running() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let t0 = clock.now();
    let tag = start_heater(&mut a, t0);
    runs(&mut a, Some("heater.calibrate"), 10);
    a.answer(tag, Err("no answer: the session ended".into()));
    let lost = "connection lost during calibrate hotend at 210 °C: it may still be running on \
                the printer";
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.running() && o.dropped && !o.ours(), "{o:?}");
    on_calibrate(&mut a, PanelId::Models);
    let all = dump::text(&dump::render(&a.screen, 140, 42, t0)).join("\n");
    assert!(
        all.contains("▶ calibrate hotend at 210 °C · connection lost"),
        "{all}"
    );
    assert!(
        all.contains("connection lost during calibrate hotend at 210 °C: it may still"),
        "{all}"
    );
    assert!(!all.contains("■ calibrate"), "{all}");
    assert!(!all.contains("refused: no answer"), "{all}");
    assert_eq!(o.last().as_deref(), Some(lost));
    // The state (newer) runs its method: running, started here.
    runs(&mut a, Some("heater.calibrate"), 11);
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(
        o.phase(),
        "running (started here before the connection dropped; result not known here)"
    );
    let at = t0 + Duration::from_secs(3);
    let keys = crate::shell::keys(&a.screen, at, (140, 42));
    let c = keys.iter().find(|k| k.key == "Ctrl-C").unwrap();
    assert!(
        c.on && c.what.contains("(may be another client's)"),
        "{c:?}"
    );
    // Ctrl-C asks; `y` aborts; the abort's answer ends it.
    assert!(!sends(&a.handle(TermEvent::Key(Key::Ctrl('c')), at)));
    let q = a.screen.question.clone().expect("asks");
    assert!(
        q.text
            .starts_with("Abort whatever calibration is running? It may be another client's"),
        "{}",
        q.text
    );
    let r = a.handle(key('y'), at + Duration::from_millis(600));
    let Some(Input::Send {
        call: Call::MachineAbort,
        tag,
    }) = r
    else {
        panic!("{r:?}");
    };
    a.answer(
        tag,
        Ok(serde_json::json!({"running": "heater.calibrate", "effect": "signalled"})),
    );
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(
        o.phase(),
        "abort sent (started here before the connection dropped)"
    );
    // One abort: a further Ctrl-C sends nothing; the state running nothing
    // ends it.
    assert!(!sends(&a.handle(
        TermEvent::Key(Key::Ctrl('c')),
        at + Duration::from_secs(3)
    )));
    assert!(a.screen.question.is_none());
    runs(&mut a, None, 12);
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(
        o.phase(),
        "ended (started here before the connection dropped; result not known here)"
    );
    // Another: a progress line of its name shows it running; a newer state
    // that runs nothing ends it; the same state does not.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    calibrating(&mut a, false, false);
    let tag = start_heater(&mut a, clock.now());
    runs(&mut a, None, 10);
    a.answer(tag, Err("no answer: the session ended".into()));
    a.poll_input();
    assert_eq!(
        a.screen.extra.op.as_ref().unwrap().phase(),
        "connection lost"
    );
    a.op_event(&progress(3, "heater-calibrate", "holding 210 °C"));
    let o = a.screen.extra.op.clone().unwrap();
    assert!(o.phase().starts_with("running (started here"), "{o:?}");
    assert!(!o.phase().contains("another client"), "{o:?}");
    runs(&mut a, None, 11);
    let o = a.screen.extra.op.clone().unwrap();
    assert_eq!(o.end.map(|e| e.1), Some(OpEnd::Ended));
}

/// Note 4: the quit question says what goes on without this screen and
/// how to end it first, per operation.
#[test]
fn the_quit_question_says_what_keeps_running() {
    for (call, says) in [
        (
            Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
                heater: "hotend".into(),
                target: 210.0,
                fan: None,
                method: kiseki_api::HeaterCalibrateMethod::Model,
            }),
            "Quit? The heater calibration keeps running on the printer and the heater stays on; abort it first with Ctrl-C.",
        ),
        (
            Call::GcodeRun(kiseki_api::GcodeRunParams {
                line: oper::MESH_LINE.into(),
            }),
            "Quit? The bed mesh measure keeps running on the printer and the toolhead keeps moving; abort it first with Ctrl-C.",
        ),
        (
            Call::ResonanceMeasure(kiseki_api::ResonanceParams {
                axis: "x".into(),
                ..Default::default()
            }),
            "Quit? The resonance measure keeps running on the printer and the toolhead keeps shaking; abort it first with Ctrl-C.",
        ),
    ] {
        let (mut a, clock) = app(DashFixture::Idle, (140, 42));
        calibrating(&mut a, false, false);
        a.screen.extra.op = oper::ours(&call, 1_000_000, clock.now());
        a.screen.tab = Tab::Dashboard;
        assert!(a.handle(key('q'), clock.now()).is_none());
        let q = a.screen.question.clone().expect("q asks");
        assert_eq!(q.text, says);
    }
}
