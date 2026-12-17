// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one gate of every panel request, held keys and the question's
//! checks (the stage 1 review's findings 1 to 9; its experiments
//! `rv_exp.rs` adopted as regression tests): on the app with a scripted
//! inbox and a virtual clock, over the captured fixtures.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::app::{App, Inbox};
use crate::dump::{self, DashFixture};
use crate::input::ToMain;
use crate::panel::{KeyId, PanelId};
use crate::theme::Theme;
use kiseki_api::Call;
use kiseki_cli::console::Input;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct Script(Rc<RefCell<VecDeque<ToMain>>>);

impl Inbox for Script {
    fn next(&mut self) -> Option<ToMain> {
        self.0.borrow_mut().pop_front()
    }
}

impl Script {
    fn push(&self, e: TermEvent, at: Instant) {
        self.0.borrow_mut().push_back(ToMain::Term(e, at));
    }
}

type Tui = App<TestBackend>;

fn app(f: DashFixture, size: (u16, u16)) -> (Tui, Clock, Script) {
    let clock = kiseki_time::World::new(1);
    let now = clock.now();
    let s = dump::dash(f, dump::fixture_dir(), Theme { colour: true }, now).unwrap();
    let inbox = Script::default();
    let mut a = App::with(
        Terminal::new(TestBackend::new(size.0, size.1)).unwrap(),
        Box::new(inbox.clone()),
        s,
        clock.clone(),
    );
    if f != DashFixture::Disconnected {
        a.force_up();
    }
    a.draw();
    (a, clock, inbox)
}

/// A fixture's objects with `edit` applied to the raw JSON.
pub(crate) fn model_with(
    file: &str,
    edit: impl FnOnce(&mut serde_json::Value),
) -> kiseki_api::objects::Model {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let src = dump::fixture_dir().join(file);
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(src).unwrap()).unwrap();
    edit(&mut v["get"]["objects"]);
    let dir = std::env::temp_dir().join(format!("ks-tui-gate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let name = format!("{}-{file}", N.fetch_add(1, Ordering::SeqCst));
    std::fs::write(dir.join(&name), serde_json::to_string(&v).unwrap()).unwrap();
    let m = dump::capture(&dir, &name).unwrap().model;
    let _ = std::fs::remove_file(dir.join(&name));
    m
}

/// The idle fixture with every axis homed: the jog keys are enabled.
pub(crate) fn homed_idle(a: &mut Tui) {
    let m = model_with("dash-idle.json", |o| {
        o["toolhead"]["homed"] = serde_json::json!({"x": true, "y": true, "z": true});
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
}

fn key(c: char) -> TermEvent {
    TermEvent::Key(Key::Char(c))
}

fn is_send(r: &Option<Input>) -> bool {
    matches!(r, Some(Input::Send { .. }))
}

fn tag_of(r: &Option<Input>) -> Option<u64> {
    match r {
        Some(Input::Send { tag, .. }) => Some(*tag),
        _ => None,
    }
}

// --- Finding 3: a `y` after the 10 s ------------------------------------

/// The main thread does not poll for 12 s; a `y` stamped at 11 s is read
/// then: not an answer (review e1).
#[test]
fn a_y_read_after_ten_seconds_does_not_act() {
    let (mut a, clock, inbox) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    assert!(a.handle(key('c'), t0).is_none());
    assert!(a.screen.question.is_some());
    clock.sleep(Duration::from_secs(12));
    inbox.push(key('y'), t0 + Duration::from_secs(11));
    let r = a.poll_input();
    assert!(!is_send(&r), "y read at 11 s acted: {r:?}");
    assert!(a.screen.question.is_none());
    assert!(a.screen.flash.as_deref().unwrap().contains("10 s"));
}

/// The same through `handle` with no poll between: a `y` at the question's
/// end and later sends nothing, the question goes.
#[test]
fn a_y_at_the_end_of_the_life_sends_nothing() {
    for late in [10_000u64, 10_001, 30_000] {
        let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
        a.screen.dash.focus_on(PanelId::Job);
        let t0 = clock.now();
        a.handle(key('c'), t0);
        let r = a.handle(key('y'), t0 + Duration::from_millis(late));
        assert!(!is_send(&r), "{late} ms: {r:?}");
        assert!(a.screen.question.is_none());
    }
    // Inside the life it acts.
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    a.handle(key('c'), t0);
    clock.sleep(Duration::from_millis(9_000));
    let r = a.handle(key('y'), t0 + Duration::from_millis(9_000));
    assert!(
        matches!(
            r,
            Some(Input::Send {
                call: Call::JobCancel,
                ..
            })
        ),
        "{r:?}"
    );
}

// --- Finding 4: the question's target changed --------------------------

/// The job the cancel question named ends and another starts; the state
/// arrives, then the poll that carries `y`: nothing is cancelled (review
/// e2; kills mutation M3).
#[test]
fn a_y_after_the_job_changed_does_not_cancel_the_new_job() {
    let (mut a, clock, inbox) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    a.handle(key('c'), t0);
    assert!(a.screen.question.is_some());
    clock.sleep(Duration::from_secs(2));
    let m = model_with("dash-printing.json", |o| {
        o["job"]["id"] = "another-job-2".into();
        o["job"]["name"] = "other.gcode".into();
    });
    a.screen.objs = Some(m);
    inbox.push(key('y'), clock.now());
    let r = a.poll_input();
    assert!(!is_send(&r), "y cancelled the new job: {r:?}");
    assert!(a.screen.question.is_none());
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("target changed"),
        "{:?}",
        a.screen.flash
    );
}

/// The same through `handle` alone (no poll between the change and `y`),
/// for every question: the job's id, the heaters' names, recover no
/// longer allowed.
#[test]
fn every_question_is_withdrawn_when_its_target_changes() {
    // The job.
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    a.handle(key('c'), t0);
    a.screen.objs = Some(model_with("dash-printing.json", |o| {
        o["job"]["id"] = "another-job-2".into();
    }));
    let r = a.handle(key('y'), t0 + Duration::from_secs(1));
    assert!(!is_send(&r), "{r:?}");
    // The heaters: another heater appears; all off is still allowed, so
    // only the target check can withdraw it.
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    let t0 = clock.now();
    a.handle(key('o'), t0);
    assert!(a.screen.question.is_some());
    a.screen.objs = Some(model_with("dash-idle.json", |o| {
        let mut h = o["heaters.hotend"].clone();
        h["id"] = "heaters.chamber".into();
        h["name"] = "chamber".into();
        o["heaters.chamber"] = h;
    }));
    let r = a.handle(key('y'), t0 + Duration::from_secs(1));
    assert!(!is_send(&r), "{r:?}");
    assert!(a.screen.question.is_none());
    // Recover: a job started meanwhile (nothing to recover).
    let (mut a, clock, _) = app(DashFixture::Halted, (140, 42));
    a.screen.dash.focus_on(PanelId::Machine);
    let t0 = clock.now();
    a.handle(key('r'), t0);
    assert!(a.screen.question.is_some());
    let p = dump::capture(dump::fixture_dir(), "dash-printing.json").unwrap();
    a.screen.model.doc = Some(p.model.state_doc(p.t_s));
    a.screen.objs = Some(p.model);
    let r = a.handle(key('y'), t0 + Duration::from_secs(1));
    assert!(!is_send(&r), "{r:?}");
    assert!(a.screen.question.is_none());
}

// --- Finding 5: a field's Enter when its key is off now -----------------

/// A target field opened while idle; the state goes stale; Enter is
/// refused in the field and sends nothing (review e3).
#[test]
fn a_field_enter_after_its_key_became_disabled_sends_nothing() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    let now = clock.now();
    a.handle(key('t'), now);
    assert!(a.screen.field.is_some());
    for c in "200".chars() {
        a.handle(key(c), now);
    }
    a.screen.state_fresh = false;
    let r = a.handle(TermEvent::Key(Key::Enter), now);
    assert!(!is_send(&r), "Enter sent with `t` disabled: {r:?}");
    let f = a.screen.field.clone().expect("the field stays");
    assert_eq!(f.text, "200");
    assert!(
        f.error.as_deref().unwrap().contains("off now"),
        "{:?}",
        f.error
    );
    // Live again: the refused field is stale, its Enter (a new press, a
    // second later) refused until the text is edited; then it sends.
    a.screen.state_fresh = true;
    let r = a.handle(TermEvent::Key(Key::Enter), now + Duration::from_secs(1));
    assert!(!is_send(&r), "a refused field sent without an edit: {r:?}");
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("edit the value"), "{e}");
    a.handle(TermEvent::Key(Key::Backspace), now);
    a.handle(key('0'), now);
    let r = a.handle(TermEvent::Key(Key::Enter), now);
    assert!(
        matches!(
            r,
            Some(Input::Send {
                call: Call::HeaterSetTarget(_),
                ..
            })
        ),
        "{r:?}"
    );
}

/// The same after an emergency stop: a field opened idle, the machine
/// halts, Enter sends nothing.
#[test]
fn a_field_enter_after_a_halt_sends_nothing() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    let now = clock.now();
    a.handle(key('t'), now);
    for c in "21".chars() {
        a.handle(key(c), now);
    }
    let h = dump::capture(dump::fixture_dir(), "dash-halted.json").unwrap();
    a.screen.model.doc = Some(h.model.state_doc(h.t_s));
    a.screen.objs = Some(h.model);
    let r = a.handle(TermEvent::Key(Key::Enter), now);
    assert!(!is_send(&r), "{r:?}");
    assert!(a.screen.field.as_ref().unwrap().error.is_some());
}

// --- Finding 1: one request per method in flight; held keys -------------

/// Key repeat on a held arrow (30 events 33 ms apart) with no answer:
/// one jog is sent (review e4).
#[test]
fn a_held_arrow_sends_one_jog_while_it_is_unanswered() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let now = clock.now();
    let mut sent = 0;
    for i in 0..30 {
        let r = a.handle(
            TermEvent::Key(Key::Right),
            now + Duration::from_millis(33 * i),
        );
        sent += usize::from(is_send(&r));
    }
    assert_eq!(sent, 1, "{sent} jogs sent with none answered");
    assert_eq!(a.pending_methods(), vec!["machine.jog"]);
}

/// The press, then the terminal's repeat after its delay, with every jog
/// answered at once (a fast daemon): one jog.
#[test]
fn a_held_arrow_answered_at_once_sends_one_jog() {
    for (first, gap) in [(500u64, 33u64), (250, 33), (600, 25)] {
        let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
        homed_idle(&mut a);
        a.screen.dash.focus_on(PanelId::Toolhead);
        let t0 = clock.now();
        let mut sent = 0;
        let mut ats = vec![0];
        ats.extend((0..30).map(|i| first + gap * i));
        for ms in ats {
            let r = a.handle(TermEvent::PageDown, t0 + Duration::from_millis(ms));
            if let Some(t) = tag_of(&r) {
                sent += 1;
                a.answer(t, Ok(serde_json::Value::Null));
            }
        }
        assert_eq!(sent, 1, "{first}/{gap}: {sent} jogs");
    }
}

/// Deliberate taps a second apart all act, each once its jog is answered.
#[test]
fn taps_apart_each_jog() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    for i in 0..10 {
        let r = a.handle(
            TermEvent::Key(Key::Left),
            t0 + Duration::from_millis(1000 * i),
        );
        let t = tag_of(&r).unwrap_or_else(|| panic!("tap {i}: {r:?}"));
        a.answer(t, Ok(serde_json::Value::Null));
    }
}

/// While a jog is unanswered another jog key is refused with the reason in
/// the panel; once answered, it goes.
#[test]
fn a_jog_waits_for_the_last_one_and_says_so() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    let t = tag_of(&a.handle(TermEvent::Key(Key::Right), t0)).unwrap();
    let r = a.handle(TermEvent::Key(Key::Up), t0 + Duration::from_millis(400));
    assert!(!is_send(&r));
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap()
            .contains("waiting for the last jog"),
        "{:?}",
        a.screen.flash
    );
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(
        rows.iter()
            .any(|r| r.contains("╭ Toolhead ") && r.contains("not sent: waiting")),
        "{}",
        rows.join("\n")
    );
    a.answer(t, Ok(serde_json::Value::Null));
    let r = a.handle(TermEvent::Key(Key::Up), t0 + Duration::from_millis(1400));
    assert!(is_send(&r), "{r:?}");
}

/// Other methods are their own: a jog in flight does not hold a target
/// (the busy rule is per method).
#[test]
fn the_busy_rule_is_per_method() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    assert!(is_send(&a.handle(TermEvent::Key(Key::Right), t0)));
    a.screen.dash.focus_on(PanelId::Temps);
    a.handle(key('t'), t0);
    for c in "50".chars() {
        a.handle(key(c), t0);
    }
    assert!(is_send(&a.handle(TermEvent::Key(Key::Enter), t0)));
    // A second target while the first is unanswered: refused in the field.
    a.handle(key('t'), t0);
    for c in "60".chars() {
        a.handle(key(c), t0);
    }
    assert!(!is_send(&a.handle(TermEvent::Key(Key::Enter), t0)));
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("heater.set_target"), "{e}");
}

// --- Finding 2: the Z offset on a held key -------------------------------

/// Printing, the largest Z step (0.25 mm), Left held for 1 s: one step
/// goes, whether the daemon answers at once or not (review e5).
#[test]
fn a_held_left_on_the_z_offset_moves_it_one_step() {
    for answer in [false, true] {
        let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
        a.screen.dash.focus_on(PanelId::Tune);
        let t0 = clock.now();
        for _ in 0..3 {
            a.handle(key(']'), t0);
        }
        let mut total = 0.0;
        let mut ats = vec![0u64];
        ats.extend((0..30).map(|i| 500 + 33 * i));
        for ms in ats {
            let r = a.handle(TermEvent::Key(Key::Left), t0 + Duration::from_millis(ms));
            if let Some(Input::Send {
                call: Call::GcodeOffsetAdjust(p),
                tag,
            }) = r
            {
                total += p.z.unwrap_or(0.0);
                if answer {
                    a.answer(tag, Ok(serde_json::Value::Null));
                }
            }
        }
        assert!(
            (total + 0.25).abs() < 1e-9,
            "answer {answer}: a held key sent {total} mm"
        );
    }
}

/// Speed, flow and the part fan on a held key: one step.
#[test]
fn held_factor_and_fan_keys_act_once() {
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Tune);
    let t0 = clock.now();
    for row in 1..4u64 {
        a.handle(TermEvent::Key(Key::Down), t0);
        let base = t0 + Duration::from_secs(10 * row);
        let mut sent = 0;
        let mut ats = vec![0u64];
        ats.extend((0..30).map(|i| 500 + 33 * i));
        for ms in ats {
            let r = a.handle(TermEvent::Key(Key::Right), base + Duration::from_millis(ms));
            if let Some(t) = tag_of(&r) {
                sent += 1;
                a.answer(t, Ok(serde_json::Value::Null));
            }
        }
        assert_eq!(sent, 1, "row {row}: {sent}");
    }
}

/// The Z steps are 0.01, 0.05, 0.10 and 0.25 mm; the first is the
/// default; `[` and `]` go down and up.
#[test]
fn the_z_offset_steps() {
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Tune);
    let t0 = clock.now();
    let mut got = Vec::new();
    for i in 0..5u64 {
        let at = t0 + Duration::from_secs(i);
        match a.handle(TermEvent::Key(Key::Right), at) {
            Some(Input::Send {
                call: Call::GcodeOffsetAdjust(p),
                tag,
            }) => {
                got.push(p.z.unwrap());
                a.answer(tag, Ok(serde_json::Value::Null));
            }
            r => panic!("{r:?}"),
        }
        a.handle(key(']'), at);
    }
    assert_eq!(got, vec![0.01, 0.05, 0.10, 0.25, 0.25]);
    a.handle(key('['), t0);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("step 0.10"), "{all}");
}

// --- Mutation M7: the session check of the gate --------------------------

/// A key that came before the session was up (read after it came up, the
/// state live, so every rule says yes) is never sent.
#[test]
fn a_key_from_before_the_session_came_up_is_not_sent() {
    let (mut a, clock, _) = app(DashFixture::Paused, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let early = clock.now();
    clock.sleep(Duration::from_secs(1));
    a.up_since_for_test(clock.now());
    let r = a.handle(key('r'), early);
    assert!(!is_send(&r), "{r:?}");
    assert!(a.screen.flash.as_deref().unwrap().contains("not connected"));
    // The same key now goes.
    assert!(is_send(&a.handle(key('r'), clock.now())));
}

// --- Finding 6: a refusal never covers the title --------------------------

/// A long refusal in a panel's title is cut after the title, never over
/// it.
#[test]
fn a_refusal_in_the_title_keeps_the_title() {
    for size in [(140u16, 42u16), (100, 30)] {
        let (mut a, clock, _) = app(DashFixture::Paused, size);
        a.screen.dash.focus_on(PanelId::Job);
        let t = tag_of(&a.handle(key('r'), clock.now())).unwrap();
        a.answer(
            t,
            Err(kiseki_cli::console::AnswerError {
                code: Some(kiseki_api::ErrorCode::State),
                text: "an emergency stop is latched; machine.recover first, and a long tail".into(),
            }),
        );
        a.draw();
        let rows = dump::text(a.terminal().backend().buffer());
        let row = rows.iter().find(|r| r.contains("refused")).unwrap();
        assert!(row.contains("╭ Job "), "{size:?}: {row}");
        assert!(row.contains('…'), "{size:?}: {row}");
    }
}

// --- Findings 8 and 9: many heaters, absurd values ------------------------

/// Ten heaters with long, similar names in a short panel: the rows say how
/// many more there are, the picked heater is always drawn, names stay
/// apart.
#[test]
fn many_heaters_scroll_with_the_pick() {
    let (mut a, _, _) = app(DashFixture::Printing, (100, 30));
    let m = model_with("dash-printing.json", |o| {
        let h = o["heaters.hotend"].clone();
        for i in 0..8 {
            let mut x = h.clone();
            let name = format!("extruder-heater-with-a-long-name-{i}");
            x["id"] = format!("heaters.{name}").into();
            x["name"] = name.clone().into();
            o[format!("heaters.{name}")] = x;
        }
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
    a.screen.dash.focus_on(PanelId::Temps);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("more (↑↓ scrolls)"), "{all}");
    // Down to the last heater: it is drawn, picked.
    let now = a.clock().now();
    for _ in 0..12 {
        a.handle(TermEvent::Key(Key::Down), now);
    }
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    let picked: Vec<&str> = all
        .lines()
        .filter(|l| l.contains('▸') && l.contains("extrude"))
        .collect();
    assert_eq!(picked.len(), 1, "{all}");
    // The cut keeps the end: the last heater's number shows.
    assert!(
        picked[0].contains("-7") || picked[0].contains("name-7"),
        "{}",
        picked[0]
    );
    // Wide enough: the full names.
    let (mut a, _, _) = app(DashFixture::Printing, (300, 60));
    let m = model_with("dash-printing.json", |o| {
        let mut x = o["heaters.hotend"].clone();
        x["id"] = "heaters.extruder-heater-with-a-long-name-0".into();
        x["name"] = "extruder-heater-with-a-long-name-0".into();
        o["heaters.extruder-heater-with-a-long-name-0"] = x;
    });
    a.screen.objs = Some(m);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("extruder-heater-with-a-long-name-0"), "{all}");
}

/// Absurd and huge temperatures and targets (±1e308) draw, in
/// every layout, basic and zoomed (review e9's `huge` case hung).
#[test]
fn absurd_temperatures_draw() {
    for (temp, bed, target) in [
        (1e308, -1e308, 1e308),
        (5000.0, -1e6, 1e6),
        (1e9, 20.0, 0.0),
    ] {
        for size in [(140u16, 42u16), (100, 30), (100, 28)] {
            let (mut a, clock, _) = app(DashFixture::Printing, size);
            let m = model_with("dash-printing.json", |o| {
                o["heaters.hotend"]["temp"] = temp.into();
                o["heaters.bed"]["temp"] = bed.into();
                o["heaters.bed"]["target"] = target.into();
            });
            let doc = m.state_doc(0.0);
            a.screen.objs = Some(m);
            a.screen.model.doc = Some(doc.clone());
            let hs: Vec<(String, Option<f64>, f64)> = doc
                .heaters
                .iter()
                .map(|h| (h.name.clone(), h.temp, h.target))
                .collect();
            for _ in 0..4 {
                a.screen.hist.push(clock.now(), &hs);
                clock.sleep(Duration::from_secs(1));
            }
            a.screen.dash.focus_on(PanelId::Temps);
            // Before the fix the first draw never returned (nextest's
            // timeout catches a hang).
            a.draw();
            a.screen.dash.zoom = true;
            a.draw();
            let all = dump::text(a.terminal().backend().buffer()).join("\n");
            if temp > 1e300 {
                assert!(all.contains("1.0e308"), "{all}");
            }
        }
    }
}

// --- Finding 11: the Job hint and the Toolhead step row at 100 x 28 ------

#[test]
fn the_job_hint_and_the_step_row_fit_at_100_by_28() {
    let (mut a, _, _) = app(DashFixture::Idle, (100, 28));
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("`:print FILE`"), "{all}");
    // Not homed: the reasons take the step row's place; the step is in
    // the title.
    assert!(all.contains("step 1 mm ╮"), "{all}");
    // Homed: the step row is drawn.
    homed_idle(&mut a);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("0.1   1   10   50"), "{all}");
}

// --- Held from the review: typed ahead, resize ---------------------------

/// A question open when the terminal shrinks below 100 columns: its text
/// is not drawn on the Dashboard, but the footer still offers `y` (review
/// e6; recorded in the proposal's as-built text).
#[test]
fn a_question_after_a_resize_below_the_threshold() {
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    a.handle(key('c'), t0);
    a.resize_for_test(99, 30);
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    let footer = all.lines().last().unwrap_or("").to_string();
    assert!(footer.contains(" y ") || all.contains("Cancel"), "{all}");
    let r = a.handle(key('y'), t0 + Duration::from_secs(1));
    assert!(
        matches!(
            r,
            Some(Input::Send {
                call: Call::JobCancel,
                ..
            })
        ),
        "{r:?}"
    );
}

/// `c` then `y` typed together while the main thread was busy: `y` does
/// not act (the guard counts from when the question opened; review e7).
#[test]
fn a_buffered_c_then_y_does_not_cancel() {
    let (mut a, clock, inbox) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let t0 = clock.now();
    clock.sleep(Duration::from_secs(5));
    inbox.push(key('c'), t0);
    inbox.push(key('y'), t0 + Duration::from_millis(600));
    let mut sent = false;
    for _ in 0..3 {
        sent |= is_send(&a.poll_input());
    }
    assert!(!sent, "c,y typed ahead cancelled");
}

/// A jog typed while idle, read after a job started: refused by the state
/// at processing time (review e8).
#[test]
fn a_jog_typed_idle_and_read_printing_is_refused() {
    let (mut a, clock, inbox) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    inbox.push(TermEvent::Key(Key::Right), t0);
    let p = dump::capture(dump::fixture_dir(), "dash-printing.json").unwrap();
    a.screen.objs = Some(p.model.clone());
    a.screen.model.doc = Some(p.model.state_doc(p.t_s));
    clock.sleep(Duration::from_millis(200));
    let r = a.poll_input();
    assert!(!is_send(&r), "{r:?}");
}

/// The jog keys of the homed idle fixture are enabled (the footer
/// property's jog fixture is real).
#[test]
fn the_homed_idle_fixture_enables_jogs() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let cx = a.screen.cx(clock.now());
    let keys = a
        .screen
        .dash
        .focused()
        .unwrap()
        .keys(&cx, crate::panel::View::Basic);
    for k in [KeyId::Left, KeyId::Up, KeyId::PageDown] {
        assert!(
            crate::panel::find(&keys, k).unwrap().enabled.is_ok(),
            "{k:?}"
        );
    }
}

// --- Delta review (final round) -----------------------------------------

/// One held-key run on the app: events of `ev` at `ats` (ms after now),
/// each send answered `answer_ms` later. The calls sent.
fn run(a: &mut Tui, clock: &Clock, ev: &TermEvent, ats: &[u64], answer_ms: u64) -> Vec<Call> {
    let t0 = clock.now();
    let mut out = Vec::new();
    let mut due: Vec<(u64, u64)> = Vec::new();
    for &t in ats {
        due.sort_unstable();
        while due.first().is_some_and(|d| d.0 <= t) {
            let (_, tag) = due.remove(0);
            a.answer(tag, Ok(serde_json::Value::Null));
        }
        if let Some(Input::Send { call, tag }) = a.handle(*ev, t0 + Duration::from_millis(t)) {
            due.push((t + answer_ms, tag));
            out.push(call);
        }
    }
    out
}

/// A held key: the press, repeats from `delay` every `every` ms until
/// `hold`.
fn held(delay: u64, every: u64, hold: u64) -> Vec<u64> {
    let mut v = vec![0];
    let mut t = delay;
    while t < hold {
        v.push(t);
        t += every;
    }
    v
}

fn z_sum(calls: &[Call]) -> f64 {
    calls
        .iter()
        .map(|c| match c {
            Call::GcodeOffsetAdjust(p) => p.z.unwrap_or(0.0),
            _ => 0.0,
        })
        .sum()
}

/// The Tune panel printing, its Z step at 0.25 mm.
fn tune_025() -> (Tui, Clock) {
    let (mut a, clock, _) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Tune);
    for _ in 0..3 {
        a.handle(key(']'), clock.now());
    }
    clock.sleep(Duration::from_secs(2));
    (a, clock)
}

/// Delta finding 1 (d3): a held Left on the Z offset at slow repeat rates
/// (Windows' slowest is 400 ms) and fast ones, the daemon answering in
/// 5 ms: exactly one step for any hold; a held jog likewise one jog.
#[test]
fn a_held_key_at_any_repeat_rate_acts_once() {
    for delay in [250u64, 500, 999] {
        for every in [33u64, 299, 300, 301, 400, 500, 999] {
            for hold in [500u64, 2000, 5000] {
                let (mut a, clock) = tune_025();
                let ats = held(delay, every, hold);
                let sent = run(&mut a, &clock, &TermEvent::Key(Key::Left), &ats, 5);
                assert_eq!(sent.len(), 1, "Z {delay}/{every}/{hold}: {sent:?}");
                assert!((z_sum(&sent) + 0.25).abs() < 1e-9);
            }
        }
    }
    for every in [33u64, 400] {
        let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
        homed_idle(&mut a);
        a.screen.dash.focus_on(PanelId::Toolhead);
        a.handle(key(']'), clock.now());
        clock.sleep(Duration::from_secs(2));
        // A 10 mm jog takes 0.7 s to answer.
        let sent = run(
            &mut a,
            &clock,
            &TermEvent::Key(Key::Right),
            &held(500, every, 5000),
            700,
        );
        assert_eq!(sent.len(), 1, "jog {every}: {sent:?}");
    }
}

/// Delta finding 1 (d4): repeats at 33 ms delivered in bursts every
/// 400 ms for 4.8 s (a link that stalls): one step.
#[test]
fn keys_in_bursts_act_once() {
    let (mut a, clock) = tune_025();
    let mut ats = vec![0u64];
    for burst in 1..=12u64 {
        ats.extend((0..12).map(|i| burst * 400 + i));
    }
    let sent = run(&mut a, &clock, &TermEvent::Key(Key::Left), &ats, 5);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!((z_sum(&sent) + 0.25).abs() < 1e-9);
}

/// The note on a dropped event says what to do, naming the field's key
/// where the panel has one for the same value.
#[test]
fn the_held_key_note_says_what_to_do() {
    let (mut a, clock) = tune_025();
    let t0 = clock.now();
    let t = tag_of(&a.handle(TermEvent::Key(Key::Left), t0)).unwrap();
    a.answer(t, Ok(serde_json::Value::Null));
    a.handle(TermEvent::Key(Key::Left), t0 + Duration::from_millis(400));
    let f = a.screen.flash.clone().unwrap();
    assert!(
        f.contains("one step per press; wait a second between presses, or pick a larger step"),
        "{f}"
    );
    a.handle(TermEvent::Key(Key::Down), t0);
    let t1 = t0 + Duration::from_secs(5);
    let t = tag_of(&a.handle(TermEvent::Key(Key::Right), t1)).unwrap();
    a.answer(t, Ok(serde_json::Value::Null));
    a.handle(TermEvent::Key(Key::Right), t1 + Duration::from_millis(400));
    let f = a.screen.flash.clone().unwrap();
    assert!(f.ends_with("or type the value (e)"), "{f}");
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    let t = tag_of(&a.handle(TermEvent::Key(Key::Right), t0)).unwrap();
    a.answer(t, Ok(serde_json::Value::Null));
    a.handle(TermEvent::Key(Key::Right), t0 + Duration::from_millis(400));
    let f = a.screen.flash.clone().unwrap();
    assert!(f.ends_with("or type a longer step (s)"), "{f}");
}

/// Delta finding 2 (d1): a target typed before the session was lost is
/// not sent after the reconnect, not until it is edited.
#[test]
fn a_field_typed_before_a_lost_session_is_not_sent_after_reconnect() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    let t0 = clock.now();
    a.handle(key('t'), t0);
    for c in "250".chars() {
        a.handle(key(c), t0);
    }
    a.down("connection reset");
    clock.sleep(Duration::from_secs(300));
    a.force_up();
    let r = a.handle(TermEvent::Key(Key::Enter), clock.now());
    assert!(!is_send(&r), "{r:?}");
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("connection was lost"), "{e}");
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("edit the value"), "{all}");
    a.handle(TermEvent::Key(Key::Backspace), clock.now());
    a.handle(key('0'), clock.now());
    assert!(is_send(&a.handle(TermEvent::Key(Key::Enter), clock.now())));
}

/// Delta finding 2 (d2): a target refused at a halt is not sent ten
/// minutes later, the machine idle again; nor one that was only open
/// across the halt, nor across a stop.
#[test]
fn a_field_open_across_a_halt_is_not_sent_later() {
    for enter_while_halted in [true, false] {
        let (mut a, clock, inbox) = app(DashFixture::Idle, (140, 42));
        a.screen.dash.focus_on(PanelId::Temps);
        let t0 = clock.now();
        a.handle(key('t'), t0);
        for c in "250".chars() {
            a.handle(key(c), t0);
        }
        let idle = (a.screen.model.doc.clone(), a.screen.objs.clone());
        let h = dump::capture(dump::fixture_dir(), "dash-halted.json").unwrap();
        a.screen.model.doc = Some(h.model.state_doc(h.t_s));
        a.screen.objs = Some(h.model);
        if enter_while_halted {
            let r = a.handle(TermEvent::Key(Key::Enter), t0);
            assert!(!is_send(&r));
        } else {
            // A poll sees the halt; no key meanwhile.
            assert!(a.poll_input().is_none());
        }
        clock.sleep(Duration::from_secs(600));
        a.screen.model.doc = idle.0;
        a.screen.objs = idle.1;
        inbox.push(TermEvent::Key(Key::Enter), clock.now());
        let r = a.poll_input();
        assert!(!is_send(&r), "{enter_while_halted}: {r:?}");
        let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
        assert!(e.contains("edit the value"), "{e}");
    }
    // A stop sent with the field open.
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    let t0 = clock.now();
    a.handle(key('t'), t0);
    a.handle(key('5'), t0);
    a.stop_sent(t0);
    assert!(!is_send(&a.handle(TermEvent::Key(Key::Enter), t0)));
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("a stop was sent"), "{e}");
}

/// Delta finding 4 (mutation S4): a refused answer clears the busy rule:
/// the next jog, and the next Z step, go.
#[test]
fn a_refused_answer_clears_the_pending_request() {
    let (mut a, clock, _) = app(DashFixture::Idle, (140, 42));
    homed_idle(&mut a);
    a.screen.dash.focus_on(PanelId::Toolhead);
    let t0 = clock.now();
    let t = tag_of(&a.handle(TermEvent::Key(Key::Right), t0)).unwrap();
    a.answer(t, Err("machine faulted".into()));
    assert!(a.pending_methods().is_empty());
    let r = a.handle(TermEvent::Key(Key::Right), t0 + Duration::from_secs(2));
    assert!(is_send(&r), "{r:?}");
    let (mut a, clock) = tune_025();
    let t0 = clock.now();
    let t = tag_of(&a.handle(TermEvent::Key(Key::Left), t0)).unwrap();
    a.answer(t, Err("refused".into()));
    let r = a.handle(TermEvent::Key(Key::Left), t0 + Duration::from_secs(2));
    assert!(
        matches!(
            r,
            Some(Input::Send {
                call: Call::GcodeOffsetAdjust(_),
                ..
            })
        ),
        "{r:?}"
    );
}

/// Delta finding 5 (mutation S2): a field whose opening key is no longer
/// in its panel's table is refused "not offered now".
#[test]
fn a_field_whose_key_left_the_table_is_refused() {
    let (mut a, clock) = tune_025();
    let t0 = clock.now();
    a.handle(TermEvent::Key(Key::Down), t0);
    a.handle(key('e'), t0);
    assert!(a.screen.field.is_some());
    a.handle(key('9'), t0);
    a.handle(key('0'), t0);
    // The panel now lists no `e` (the Z offset row has none).
    let i = a
        .screen
        .dash
        .panels
        .iter()
        .position(|p| p.id() == PanelId::Tune)
        .unwrap();
    a.screen.dash.panels[i] = Box::new(crate::panels::TunePanel { sel: 0, zstep: 0 });
    let r = a.handle(TermEvent::Key(Key::Enter), t0);
    assert!(!is_send(&r), "{r:?}");
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("off now: not offered now"), "{e}");
}
