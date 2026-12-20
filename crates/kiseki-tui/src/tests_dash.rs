// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Dashboard's key dispatch on the app itself, over the captured
//! fixtures (docs/proposals/tui-proposal.md sections 5.3 and 5.4): a key
//! acts only in the focused panel and only when the footer shows it
//! enabled; a question takes only `y`, after its guard; a number field
//! refuses a bad number and sends nothing. The daemon is not needed: what
//! would be sent is the `Input` the app hands to the session.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::app::{App, Inbox};
use crate::dump::{self, DashFixture};
use crate::input::ToMain;
use crate::panel::{KeyId, PanelId, View};
use crate::shell::{self, Session, Tab};
use crate::theme::Theme;
use kiseki_api::Call;
use kiseki_cli::console::Input;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use kiseki_time::Clock;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::{Duration, Instant};

struct NoInbox;

impl Inbox for NoInbox {
    fn next(&mut self) -> Option<ToMain> {
        None
    }
}

pub(crate) type Tui = App<TestBackend>;

pub(crate) fn app(f: DashFixture, size: (u16, u16)) -> (Tui, Clock) {
    let clock = kiseki_time::World::new(1);
    let now = clock.now();
    let s = dump::dash(f, dump::fixture_dir(), Theme::dark(), now).unwrap();
    let mut a = App::with(
        Terminal::new(TestBackend::new(size.0, size.1)).unwrap(),
        Box::new(NoInbox),
        s,
        clock.clone(),
    );
    if f != DashFixture::Disconnected {
        a.force_up();
    }
    // No upload leaves the test: an upload is refused before it starts.
    a.port.addr = String::new();
    // The Monitor tab holds the recorded stream (no feed thread: none is
    // started without a connector's address), but not when disconnected.
    if f != DashFixture::Disconnected {
        let m = &mut a.screen.extra.mon;
        m.url = Some("ws://127.0.0.1:8780/monitor/ws".into());
        for r in crate::tests_feed::sample().iter().take(3000) {
            m.push(r.clone(), std::sync::Arc::from(r.to_line().as_str()), now);
        }
        m.link = crate::feed::Link::Live { since: now };
    }
    a.draw();
    (a, clock)
}

/// The tabs of panels.
pub(crate) const BOARDS: [Tab; 6] = [
    Tab::Dashboard,
    Tab::Tune,
    Tab::Files,
    Tab::Calibrate,
    Tab::Monitor,
    Tab::Machine,
];

fn ev(k: KeyId) -> TermEvent {
    TermEvent::Key(match k {
        KeyId::Char(c) => Key::Char(c),
        KeyId::Up => Key::Up,
        KeyId::Down => Key::Down,
        KeyId::Left => Key::Left,
        KeyId::Right => Key::Right,
        KeyId::Enter => Key::Enter,
        KeyId::PageUp => return TermEvent::PageUp,
        KeyId::PageDown => return TermEvent::PageDown,
    })
}

/// Every key event the property tries: every panel key, and the keys no
/// panel lists.
fn every_event() -> Vec<TermEvent> {
    let mut v: Vec<TermEvent> = KeyId::every().into_iter().map(ev).collect();
    for k in [
        Key::Tab,
        Key::Esc,
        Key::Backspace,
        Key::Delete,
        Key::Home,
        Key::End,
        Key::CtrlLeft,
        Key::CtrlRight,
    ] {
        v.push(TermEvent::Key(k));
    }
    for c in 'a'..='z' {
        v.push(TermEvent::Key(Key::Ctrl(c)));
        v.push(TermEvent::Key(Key::Alt(c)));
    }
    v.extend([TermEvent::BackTab, TermEvent::ShiftUp, TermEvent::ShiftDown]);
    v
}

/// What a press would send to the daemon, if anything.
pub(crate) fn sends(i: &Option<Input>) -> bool {
    matches!(i, Some(Input::Send { .. } | Input::Line(_)))
}

/// The panel's keys shown enabled now (the footer lists exactly these,
/// checked by [`the_footer_is_the_panel_table`]).
fn enabled(a: &Tui) -> Vec<KeyId> {
    let s = &a.screen;
    let cx = s.cx(a.clock().now());
    let Some(b) = s.board() else {
        return Vec::new();
    };
    b.focused()
        .filter(|p| p.shown(&cx))
        .map(|p| {
            p.keys(&cx, b.view())
                .into_iter()
                .filter(|h| h.enabled.is_ok())
                .flat_map(|h| h.keys)
                .collect()
        })
        .unwrap_or_default()
}

/// Back to tab `tab`, the panel focused and the view, nothing open.
fn reset_on(a: &mut Tui, tab: Tab, focus: usize, view: View) {
    let s = &mut a.screen;
    s.tab = tab;
    s.line_focus = false;
    s.line_open = false;
    s.popup = None;
    s.help = false;
    s.question = None;
    s.field = None;
    s.flash = None;
    if let Some(b) = s.board_mut() {
        b.focus = focus;
        b.zoom = view == View::Zoomed;
    }
    s.ed.set_line("");
    // Every request answered, every held key let go: each press is a
    // fresh one.
    a.settle();
}

/// The fixtures of the property: every captured state, and idle with
/// every axis homed (the jog keys enabled).
pub(crate) fn fixtures() -> Vec<(DashFixture, u8)> {
    let mut v: Vec<(DashFixture, u8)> = DashFixture::ALL.iter().map(|f| (*f, 0)).collect();
    v.push((DashFixture::Idle, 1));
    v.push((DashFixture::Idle, 2));
    // Stage 3: a mesh and a resonance result held (measure, level,
    // clear, check, apply enabled); a heater calibration running (abort
    // enabled); an eddy session open (accept, abort the session).
    v.push((DashFixture::Idle, 3));
    v.push((DashFixture::Idle, 4));
    v.push((DashFixture::Idle, 5));
    v
}

/// The idle fixture with a console command running and two waiting
/// (abort and clear the queue enabled).
pub(crate) fn queue_busy(a: &mut Tui) {
    let m = crate::tests_gate::model_with("dash-idle.json", |o| {
        o["daemon"]["queue_running"] = serde_json::json!("gcode.run");
        o["daemon"]["queue_pending"] = serde_json::json!(2);
    });
    a.screen.model.doc = Some(m.state_doc(0.0));
    a.screen.objs = Some(m);
}

/// The brief's property: for every panel and state, every key not shown
/// in the footer sends nothing. Every key is pressed in every panel,
/// basic and zoomed, in every fixture state (idle homed among them, so
/// jogs are sent), on every row of the panels that have rows (Live tune,
/// Temperatures); a press that would send must be one the panel's table
/// showed enabled (`Ctrl-C` aborts a running console line, which the
/// footer then shows). Sequences after it: the same key again at once
/// sends nothing while the first is unanswered; a question is followed
/// through (every other key withdraws it without sending; only `y` after
/// the guard sends; `y` after its target changed or its 10 s sends
/// nothing); a field is followed through (a bad number is refused; a good
/// one is refused once the state went stale, and sent when live again).
#[test]
fn a_key_not_shown_enabled_in_the_footer_sends_nothing() {
    let evs = every_event();
    let mut asked = 0;
    let mut fields = 0;
    let mut sent = 0;
    let mut jogs = 0;
    let mut seen: std::collections::BTreeSet<String> = Default::default();
    for (f, variant) in fixtures() {
        let (mut a, clock) = app(f, (140, 42));
        match variant {
            1 => crate::tests_gate::homed_idle(&mut a),
            2 => queue_busy(&mut a),
            3 => crate::tests_s3::calibrating(&mut a, false, false),
            4 => crate::tests_s3::calibrating(&mut a, true, false),
            5 => crate::tests_s3::calibrating(&mut a, false, true),
            _ => {}
        }
        // The fixture's long operation (a send that starts one is
        // forgotten before the next press, as its answer would end it).
        let op0 = a.screen.extra.op.clone();
        for tab in BOARDS {
            let n = a.screen.board_of(tab).map_or(0, |b| b.panels.len());
            for focus in 0..n {
                let pid = a.screen.board_of(tab).unwrap().panels[focus].id();
                let rows = match pid {
                    PanelId::Tune => 4,
                    PanelId::Temps => 2,
                    PanelId::Files => 8,
                    PanelId::Macros => 5,
                    PanelId::Objects | PanelId::Fans | PanelId::Shaper => 3,
                    PanelId::Models => 2,
                    _ => 1,
                };
                for row in 0..rows {
                    for view in [View::Basic, View::Zoomed] {
                        for e in &evs {
                            reset_on(&mut a, tab, focus, view);
                            a.screen.extra.op = op0.clone();
                            {
                                let cx = a.screen.cx(clock.now());
                                if !a.screen.board().unwrap().panels[focus].shown(&cx) {
                                    continue;
                                }
                            }
                            // To the row: Up to the first, Down to `row`
                            // (not sends in these panels).
                            if rows > 1 {
                                for _ in 0..10 {
                                    assert!(!sends(
                                        &a.handle(TermEvent::Key(Key::Up), clock.now())
                                    ));
                                }
                                for _ in 0..row {
                                    assert!(!sends(
                                        &a.handle(TermEvent::Key(Key::Down), clock.now())
                                    ));
                                }
                            }
                            let on = enabled(&a);
                            let busy = a.screen.model.busy.is_some();
                            let at = clock.now();
                            let id = a.screen.board().and_then(|b| b.focused()).map(|p| p.id());
                            let got = a.handle(*e, at);
                            let shown = KeyId::of(e).is_some_and(|k| on.contains(&k));
                            // Ctrl-C aborts a running console line, or the
                            // long operation (the footer shows it).
                            let op = a.screen.extra.op.as_ref().is_some_and(|o| o.running());
                            let ctrl_c = (busy || op) && *e == TermEvent::Key(Key::Ctrl('c'));
                            assert!(
                                !sends(&got) || shown || ctrl_c,
                                "{f:?} {tab:?} {id:?} row {row} {view:?}: {e:?} sent {got:?} without being shown enabled"
                            );
                            assert!(
                                !matches!(got, Some(Input::Interrupt)) || ctrl_c,
                                "{f:?} {id:?} {view:?}: {e:?} interrupted"
                            );
                            sent += usize::from(sends(&got));
                            if let Some(Input::Send { call, .. }) = &got {
                                seen.insert(call.method().to_string());
                                jogs += usize::from(matches!(call, Call::MachineJog(_)));
                                // The same key again at once, unanswered:
                                // nothing.
                                let again = a.handle(*e, at + Duration::from_millis(400));
                                assert!(
                                    !sends(&again),
                                    "{f:?} {id:?}: {e:?} twice sent {again:?} with {call:?} unanswered"
                                );
                            }
                            if let Some(q) = a.screen.question.clone() {
                                asked += 1;
                                seen.insert(format!("ask {}", q.what));
                                // Ctrl-C asks before aborting another
                                // client's operation; `q` asks while ours
                                // runs.
                                assert!(
                                    shown || ctrl_c || q.call == crate::panel::Req::Quit,
                                    "{e:?} asked without being shown"
                                );
                                question_sequences(&mut a, &q, &evs, at);
                            }
                            if let Some(fl) = a.screen.field.clone() {
                                fields += 1;
                                seen.insert(format!("field {:?}", fl.what));
                                assert!(shown, "{e:?} opened a field without being shown");
                                field_sequences(&mut a, &fl, at);
                            }
                        }
                    }
                }
            }
        }
    }
    // Every destructive action of stage 2 was enabled somewhere and
    // asked; every new field was opened.
    for want in [
        "ask delete cube.gcode",
        "ask recover",
        "ask release the motors",
        "ask reconnect",
        "ask reload the config",
        "ask abort the running command",
        "ask clear the queue",
        "ask exclude left_cube.stl_id_0_copy_0",
        "ask cancel cube.gcode",
        "files.list",
        "job.start",
        "gcode.run",
        "fan.set",
        "machine.enable",
        "machine.skip_dwell",
        "field Search",
        "field Upload",
        "field Macro(\"PRINT_START\")",
        "ask measure the bed mesh",
        "ask level Z",
        "ask measure X resonances",
        "ask apply MZV to X",
        "ask start the eddy calibration",
        "ask eddy calibration sweep",
        "field Calibrate(\"hotend\")",
        "machine.home",
        "machine.abort",
        "eddy.abort",
        "resonance.check",
    ] {
        assert!(seen.contains(want), "{want} never seen: {seen:#?}");
    }
    // The property was not vacuous.
    assert!(asked >= 10, "{asked} questions");
    assert!(fields >= 10, "{fields} fields");
    assert!(sent >= 15, "{sent} sends");
    assert!(jogs >= 6, "{jogs} jogs");
}

/// A question opened at `at`: every other key withdraws it without
/// sending; `y` inside the guard does nothing, after it sends the call;
/// `y` after its life, or after its target went, sends nothing.
fn question_sequences(a: &mut Tui, q: &crate::ask::Question, evs: &[TermEvent], at: Instant) {
    let zoom = a.screen.board().is_some_and(|b| b.zoom);
    for o in evs {
        if *o == TermEvent::Key(Key::Char('y')) {
            continue;
        }
        a.screen.question = Some(q.clone());
        let op = a.screen.extra.op.as_ref().is_some_and(|o| o.running());
        let r = a.handle(*o, at + Duration::from_secs(1));
        // Ctrl-C aborts a long operation from every mode, a question
        // included (withdrawn).
        let abort = op
            && *o == TermEvent::Key(Key::Ctrl('c'))
            && matches!(
                r,
                Some(Input::Send {
                    call: Call::MachineAbort,
                    ..
                })
            );
        assert!(!sends(&r) || abort, "{o:?} answered {:?}", q.text);
        a.settle();
        // Ctrl-C closed zoom too: back to the view the question was in.
        if let Some(b) = a.screen.board_mut() {
            b.zoom = zoom;
        }
        let again = *o == TermEvent::Key(Key::Char(q.key));
        assert_eq!(a.screen.question.is_some(), again, "{o:?}");
    }
    let y = TermEvent::Key(Key::Char('y'));
    // After its life.
    a.screen.question = Some(q.clone());
    assert!(!sends(&a.handle(y, at + crate::ask::LIFE)), "{:?}", q.text);
    assert!(a.screen.question.is_none());
    // After the session went stale (every target is off then).
    a.screen.question = Some(q.clone());
    a.screen.state_fresh = false;
    assert!(
        !sends(&a.handle(y, at + Duration::from_secs(1))),
        "{:?}",
        q.text
    );
    a.screen.state_fresh = true;
    // Inside the guard: nothing; after it: the call.
    a.screen.question = Some(q.clone());
    assert!(!sends(&a.handle(y, at + Duration::from_millis(499))));
    assert!(a.screen.question.is_some(), "{:?}", q.text);
    let r = a.handle(y, at + Duration::from_millis(500));
    match (r, &q.call) {
        (Some(Input::Send { call, .. }), _) => assert_eq!(crate::panel::Req::Call(call), q.call),
        // An upload goes to its helper thread (refused here: no port).
        (None, crate::panel::Req::Upload { .. }) => {}
        // Quit leaves.
        (Some(Input::Eof), crate::panel::Req::Quit) => {}
        (r, _) => panic!("{:?}: y sent {r:?}", q.text),
    }
    assert!(a.screen.question.is_none());
}

/// A field opened at `at`: nothing is sent while typing, nor for a bad
/// number; a good number is refused while the state is stale and kept in
/// the field; Esc leaves it.
fn field_sequences(a: &mut Tui, fl: &crate::field::Field, at: Instant) {
    use crate::field::{FieldKind, FieldUse};
    match (&fl.kind, &fl.what) {
        (FieldKind::Number, _) => number_sequences(a, fl, at),
        (FieldKind::Text { live: true, .. }, _) => {
            // A search: typing and Enter send nothing; Enter keeps it.
            for c in "cube".chars() {
                assert!(!sends(&a.handle(TermEvent::Key(Key::Char(c)), at)));
            }
            assert!(!sends(&a.handle(TermEvent::Key(Key::Enter), at)));
            assert!(a.screen.field.is_none());
        }
        (FieldKind::Text { .. }, FieldUse::Upload) => {
            // A path that names no file: refused, the field stays.
            for c in "dir/".chars() {
                assert!(!sends(&a.handle(TermEvent::Key(Key::Char(c)), at)));
            }
            assert!(!sends(&a.handle(TermEvent::Key(Key::Enter), at)));
            let f = a.screen.field.as_ref().expect("the field stays");
            assert!(f.error.is_some());
            // A file: no call on the session (the upload goes over the TCP
            // port; refused here, there is none), the field stays.
            a.handle(TermEvent::Key(Key::Ctrl('u')), at);
            for c in "/tmp/x.gcode".chars() {
                a.handle(TermEvent::Key(Key::Char(c)), at);
            }
            assert!(!sends(&a.handle(TermEvent::Key(Key::Enter), at)));
            let _ = a.handle(TermEvent::Key(Key::Esc), at);
            assert!(a.screen.field.is_none());
        }
        (FieldKind::Form { m, .. }, _) => {
            // A number out of range: refused, nothing sent.
            for c in "1e3".chars() {
                assert!(!sends(&a.handle(TermEvent::Key(Key::Char(c)), at)));
            }
            let r = a.handle(TermEvent::Key(Key::Enter), at);
            if m.params.first().is_some_and(|p| p.ty == "number") {
                assert!(!sends(&r), "{}: 1e3 sent {r:?}", m.name);
                assert!(a.screen.field.as_ref().is_some_and(|f| f.error.is_some()));
            }
            // A good value with the state stale: refused, kept.
            a.handle(TermEvent::Key(Key::Ctrl('u')), at);
            a.handle(TermEvent::Key(Key::Char('1')), at);
            a.screen.state_fresh = false;
            let r = a.handle(TermEvent::Key(Key::Enter), at);
            a.screen.state_fresh = true;
            assert!(!sends(&r), "{}: sent while stale {r:?}", m.name);
            if a.screen.field.is_some() {
                assert!(!sends(&a.handle(TermEvent::Key(Key::Esc), at)));
            }
        }
        (FieldKind::Text { .. }, _) => {
            let _ = a.handle(TermEvent::Key(Key::Esc), at);
        }
    }
    assert!(a.screen.field.is_none());
}

/// A number field: a bad number refused, a good one refused while stale.
fn number_sequences(a: &mut Tui, fl: &crate::field::Field, at: Instant) {
    let fl = fl.clone();
    for c in "1e3".chars() {
        assert!(!sends(&a.handle(TermEvent::Key(Key::Char(c)), at)));
    }
    let r = a.handle(TermEvent::Key(Key::Enter), at);
    assert!(!sends(&r), "{:?}: 1e3 sent {r:?}", fl.spec.label);
    let err = a.screen.field.as_ref().and_then(|f| f.error.clone());
    assert!(err.is_some(), "{:?}: 1e3 not refused", fl.spec.label);
    // A good number with the state stale: refused, the field stays.
    a.handle(TermEvent::Key(Key::Ctrl('u')), at);
    a.handle(TermEvent::Key(Key::Char('1')), at);
    a.screen.state_fresh = false;
    let r = a.handle(TermEvent::Key(Key::Enter), at);
    a.screen.state_fresh = true;
    assert!(!sends(&r), "{:?}: sent while stale {r:?}", fl.spec.label);
    assert!(a.screen.field.is_some() || !matches!(fl.what, crate::field::FieldUse::Target(_)));
    if a.screen.field.is_some() {
        assert!(!sends(&a.handle(TermEvent::Key(Key::Esc), at)));
    }
    assert!(a.screen.field.is_none());
}

/// The footer shows the focused panel's table, each key with its label;
/// a disabled one is still there (dimmed, crossed out), never hidden.
#[test]
fn the_footer_is_the_panel_table() {
    for f in DashFixture::ALL {
        let (mut a, clock) = app(f, (300, 60));
        for tab in BOARDS {
            let n = a.screen.board_of(tab).unwrap().panels.len();
            for focus in 0..n {
                for view in [View::Basic, View::Zoomed] {
                    reset_on(&mut a, tab, focus, view);
                    let now = clock.now();
                    let cx = a.screen.cx(now);
                    let b = a.screen.board().unwrap();
                    let p = &b.panels[focus];
                    let ks = shell::keys(&a.screen, now, (300, 60));
                    assert_eq!(ks.last().unwrap().what, "stop");
                    if !p.shown(&cx) {
                        // A hidden panel lists nothing in the footer.
                        assert!(ks.iter().all(|k| {
                            p.keys(&cx, view)
                                .iter()
                                .all(|h| !(k.key == h.shown && k.what == h.label))
                        }));
                        continue;
                    }
                    for h in &p.keys(&cx, b.view()) {
                        let k = ks
                            .iter()
                            .find(|k| k.key == h.shown && k.what == h.label)
                            .unwrap_or_else(|| {
                                panic!("{f:?} {tab:?}: {h:?} not in the footer {ks:?}")
                            });
                        assert_eq!(k.on, h.enabled.is_ok(), "{h:?}");
                    }
                }
            }
        }
    }
}

/// No panel's table takes a global key (1-7, z, :, ?, q): they act the
/// same from every panel.
#[test]
fn no_panel_lists_a_global_key() {
    for f in DashFixture::ALL {
        let (a, clock) = app(f, (140, 42));
        let cx = a.screen.cx(clock.now());
        let all = BOARDS
            .iter()
            .flat_map(|t| &a.screen.board_of(*t).unwrap().panels);
        for p in all {
            for view in [View::Basic, View::Zoomed] {
                for h in p.keys(&cx, view) {
                    for k in &h.keys {
                        assert!(!crate::panel::global(*k), "{:?} lists {k:?}", p.id());
                    }
                }
            }
        }
    }
}

/// A disabled key says why in the footer when pressed, and sends
/// nothing; jogging while printing is one.
#[test]
fn a_disabled_key_flashes_its_reason() {
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Toolhead);
    let r = a.handle(TermEvent::Key(Key::Right), clock.now());
    assert!(r.is_none());
    let flash = a.screen.flash.clone().unwrap();
    assert!(flash.contains("Not during a job"), "{flash}");
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(rows[41].contains("Not during a job"), "{}", rows[41]);
    assert!(rows[41].contains("^\\ ^\\"), "{}", rows[41]);
}

/// Focus and zoom: Tab and Shift-Tab go round, `z` zooms and `Esc` goes
/// back; on Console `z` goes to the Console tab.
#[test]
fn focus_and_zoom() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    let now = clock.now();
    let n = a.screen.dash.panels.len();
    assert_eq!(a.screen.dash.focus, 0);
    a.handle(TermEvent::Key(Key::Tab), now);
    assert_eq!(a.screen.dash.focus, 1);
    a.handle(TermEvent::BackTab, now);
    a.handle(TermEvent::BackTab, now);
    assert_eq!(a.screen.dash.focus, n - 1);
    a.screen.dash.focus_on(PanelId::Temps);
    a.handle(TermEvent::Key(Key::Char('z')), now);
    assert!(a.screen.dash.zoom);
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(rows[2].contains("Temperatures"), "{}", rows[2]);
    assert!(!rows.join("\n").contains("Live tune"));
    a.handle(TermEvent::Key(Key::Esc), now);
    assert!(!a.screen.dash.zoom);
    a.screen.dash.focus_on(PanelId::Console);
    a.handle(TermEvent::Key(Key::Char('z')), now);
    assert_eq!(a.screen.tab, Tab::Console);
}

/// `/` opens the line from the Dashboard; Tab shows the completion popup
/// with each word's help; Esc closes the popup, then the line; Enter
/// runs the line and closes it.
#[test]
fn the_colon_line_and_its_popup() {
    let (mut a, clock) = app(DashFixture::Halted, (140, 42));
    let now = clock.now();
    a.handle(TermEvent::Key(Key::Char('/')), now);
    assert!(a.screen.line_open);
    assert!(a.handle(TermEvent::Key(Key::Char('h')), now).is_none());
    a.handle(TermEvent::Key(Key::Tab), now);
    let p = a.screen.popup.clone().expect("a popup");
    let words: Vec<&str> = p.cands.iter().map(|c| c.0.as_str()).collect();
    assert!(
        words.contains(&"heater") && words.contains(&"home"),
        "{words:?}"
    );
    let home = p.cands.iter().find(|c| c.0 == "home").unwrap();
    assert!(home.2.as_deref().unwrap().contains("faulted"), "{home:?}");
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("completions"), "{all}");
    a.handle(TermEvent::Key(Key::Down), now);
    a.handle(TermEvent::Key(Key::Down), now);
    a.handle(TermEvent::Key(Key::Tab), now);
    assert!(a.screen.popup.is_none());
    assert_eq!(a.screen.ed.line(), format!("{} ", p.cands[2].0));
    a.handle(TermEvent::Key(Key::Esc), now);
    assert!(!a.screen.line_open);
    a.handle(TermEvent::Key(Key::Char('/')), now);
    a.screen.ed.set_line("status");
    let r = a.handle(TermEvent::Key(Key::Enter), now);
    assert_eq!(r, Some(Input::Line("status".into())));
    // The line keeps the keyboard after Enter, in the Console panel's
    // prompt row (not over the content's last row); Esc leaves it.
    assert!(a.screen.line_open);
    assert!(a.screen.flash_log);
    a.handle(TermEvent::Key(Key::Char('g')), now);
    assert_eq!(a.screen.ed.line(), "g");
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    let at = rows
        .iter()
        .position(|r| r.contains("kiseki> g"))
        .expect("the line drawn");
    // Inside the Console frame, above its key rows.
    assert!(rows[at].starts_with("│ kiseki> g"), "{at}: {}", rows[at]);
    assert!(rows[at + 1].starts_with("│"), "{}", rows[at + 1]);
    let console = rows.iter().position(|r| r.contains("╭ Console")).unwrap();
    assert!(at > console);
    a.handle(TermEvent::Key(Key::Esc), now);
    assert!(!a.screen.line_open);
}

/// The question's life on the app: withdrawn after 10 s, by a sent stop,
/// by losing the session; a second `c` does not confirm.
#[test]
fn a_question_goes_on_time_on_a_stop_and_on_session_loss() {
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    let t0 = clock.now();
    let c = TermEvent::Key(Key::Char('c'));
    a.screen.dash.focus_on(PanelId::Job);
    assert!(a.handle(c, t0).is_none());
    assert!(a.screen.question.is_some());
    assert!(a.handle(c, t0 + Duration::from_secs(2)).is_none());
    assert!(a.screen.question.is_some(), "a second c is not a yes");
    clock.sleep(Duration::from_secs(10));
    a.poll_input();
    assert!(a.screen.question.is_none(), "withdrawn after 10 s");
    assert!(a.screen.flash.as_deref().unwrap().contains("10 s"));
    let t1 = clock.now();
    a.handle(c, t1);
    assert!(a.screen.question.is_some());
    a.stop_sent(t1);
    assert!(a.screen.question.is_none(), "a sent stop withdraws it");
    a.handle(c, t1);
    assert!(a.screen.question.is_some());
    a.down("test");
    assert!(a.screen.question.is_none(), "session loss withdraws it");
    assert!(matches!(a.screen.session, Session::Down(_)));
}

/// A request while the session is down is never sent, then or later.
#[test]
fn nothing_is_sent_while_down() {
    let (mut a, clock) = app(DashFixture::Disconnected, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let r = a.handle(TermEvent::Key(Key::Char('p')), clock.now());
    assert!(!sends(&r), "{r:?}");
}

/// The target field: a good number sends the target; a bad one is
/// refused with the message and sends nothing.
#[test]
fn a_target_through_the_field() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    let now = clock.now();
    a.screen.dash.focus_on(PanelId::Temps);
    a.handle(TermEvent::Key(Key::Char('t')), now);
    assert!(a.screen.field.is_some());
    for c in "999".chars() {
        a.handle(TermEvent::Key(Key::Char(c)), now);
    }
    assert!(!sends(&a.handle(TermEvent::Key(Key::Enter), now)));
    let e = a.screen.field.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("0 to 260"), "{e}");
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("refused, nothing sent"), "{all}");
    for _ in 0..3 {
        a.handle(TermEvent::Key(Key::Backspace), now);
    }
    for c in "210".chars() {
        a.handle(TermEvent::Key(Key::Char(c)), now);
    }
    match a.handle(TermEvent::Key(Key::Enter), now) {
        Some(Input::Send {
            call: Call::HeaterSetTarget(p),
            ..
        }) => {
            assert_eq!(p.heater, "hotend");
            assert_eq!(p.target, 210.0);
        }
        r => panic!("{r:?}"),
    }
    assert!(a.screen.field.is_none());
}

/// Every Dashboard fixture at the two layouts: three columns at 140, two
/// at 100, the stage 0 view below.
#[test]
fn layouts_by_width() {
    let (mut a, _) = app(DashFixture::Idle, (140, 42));
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    // The 3 x 3 grid: Job, Toolhead, Temperatures on top; Console the
    // 2 x 2 below, its right edge under Toolhead's; Live tune above
    // Machine on the right.
    assert!(
        rows[2].contains("╭ Job")
            && rows[2].contains("╭ Toolhead")
            && rows[2].contains("╭ Temperatures"),
        "{}",
        rows[2]
    );
    let col = |r: &str, s: &str| r[..r.find(s).unwrap()].chars().count();
    let console = rows.iter().position(|r| r.contains("╭ Console")).unwrap();
    let r = &rows[console];
    assert!(col(r, "╭ Console") < 2 && r.contains("╭ Live tune"), "{r}");
    assert_eq!(col(r, "╭ Live tune"), col(&rows[2], "╭ Temperatures"));
    let machine = rows.iter().position(|r| r.contains("╭ Machine")).unwrap();
    assert!(machine > console);
    assert_eq!(
        col(&rows[machine], "╭ Machine"),
        col(&rows[2], "╭ Temperatures")
    );
    // The smallest three-column size, printing with objects: Objects
    // under the Console, as wide; Live tune keeps its four rows and
    // Machine its summary.
    let (mut a, _) = app(DashFixture::Printing, (140, 32));
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    let all = rows.join("\n");
    let objects = rows
        .iter()
        .position(|r| r.contains("╭ Objects"))
        .expect("Objects");
    assert!(
        rows[objects].starts_with("│╭ Objects") || rows[objects].starts_with("╭ Objects"),
        "{all}"
    );
    assert!(all.contains("part fan") && all.contains("queue"), "{all}");
    let (mut a, _) = app(DashFixture::Idle, (100, 30));
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(
        rows[2].contains("╭ Job") && rows[2].contains("╭ Temperatures"),
        "{}",
        rows[2]
    );
    assert!(!rows[2].contains("╭ Console"));
    // Below 100 x 28: one panel at a time under the strip.
    let (mut a, _) = app(DashFixture::Idle, (99, 30));
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(
        rows[2].contains("[Job]") && rows[2].contains("Toolhead"),
        "{}",
        rows[2]
    );
    assert!(rows[3].contains("╭ Job") && !rows[3].contains("╭ Temperatures"));
    // Below 80 x 24 the compact view says what the tab needs.
    let (mut a, _) = app(DashFixture::Idle, (79, 30));
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(all.contains("needs at least 80 x 24"), "{all}");
    // And the keys there are the global ones: no panel key acts.
    let r = a.handle(TermEvent::Key(Key::Char('t')), a.clock().now());
    assert!(r.is_none() && a.screen.field.is_none());
}

/// An answer: a refusal is logged and named in the panel's title for
/// 10 s.
#[test]
fn a_refused_request_is_named_in_its_panel() {
    let (mut a, clock) = app(DashFixture::Paused, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    let tag = match a.handle(TermEvent::Key(Key::Char('r')), clock.now()) {
        Some(Input::Send {
            call: Call::JobResume,
            tag,
        }) => tag,
        r => panic!("{r:?}"),
    };
    a.answer(
        tag,
        Err(kiseki_cli::console::AnswerError {
            code: Some(kiseki_api::ErrorCode::Busy),
            text: "busy: something".into(),
        }),
    );
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(rows[2].contains("refused: busy: something"), "{}", rows[2]);
    let log: Vec<String> = a.screen.model.log.iter().map(|e| e.text.clone()).collect();
    assert!(
        log.iter().any(|l| l.contains("resume the job: busy")),
        "{log:?}"
    );
    clock.sleep(Duration::from_secs(11));
    a.draw();
    let rows = dump::text(a.terminal().backend().buffer());
    assert!(!rows[2].contains("refused"), "{}", rows[2]);
}

/// The idle fixture with its toolhead renamed `left` and numbered 2, the
/// toolhead's heater `melt` (was `hotend`) and part fan `blower` (was
/// `part`), and a cold heater named `hotend` that no toolhead names.
fn renamed_toolhead(a: &mut Tui) {
    let dir = dump::fixture_dir();
    let cap = dump::capture_edit(dir, "dash-idle.json", |v| {
        let s = serde_json::to_string(&*v)
            .unwrap()
            .replace("\"heaters.hotend\"", "\"heaters.melt\"")
            .replace("\"fans.part\"", "\"fans.blower\"")
            .replace("\"toolheads.t0\"", "\"toolheads.t2\"");
        *v = serde_json::from_str(&s).unwrap();
        for id in ["toolheads.t2", "toolhead"] {
            let t = &mut v["get"]["objects"][id];
            t["name"] = serde_json::json!("left");
            t["tool"] = serde_json::json!(2);
            t["extruder_steppers"] = serde_json::json!(["steppers.feed"]);
        }
        let mut cold = v["get"]["objects"]["heaters.melt"].clone();
        cold["temp"] = serde_json::json!(21.0);
        cold["target"] = serde_json::json!(0.0);
        v["get"]["objects"]["heaters.hotend"] = cold;
        v["get"]["objects"]["fans.blower"]["duty"] = serde_json::json!(0.5);
        let list = v["list"]["objects"].as_array_mut().unwrap();
        list.push(serde_json::json!({"id": "heaters.hotend", "kind": "heater"}));
    })
    .unwrap();
    a.screen.model.doc = Some(cap.model.state_doc(0.0));
    a.screen.model.hotends = crate::panel::tool_heaters(Some(&cap.model));
    a.screen.objs = Some(cap.model);
}

/// The hotend's colour and the Toolhead panel's toolhead line come from
/// the toolhead's relations, not from names: `melt` is the hotend, a
/// heater named `hotend` that no toolhead names is an ordinary heater.
#[test]
fn the_toolhead_is_found_by_its_relations_not_by_names() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    renamed_toolhead(&mut a);
    a.draw();
    let b = a.terminal().backend().buffer().clone();
    let rows = dump::text(&b);
    let (y, top) = (0, &rows[0]);
    let chip = |name: &str| {
        let x = top
            .find(&format!(" {name} "))
            .unwrap_or_else(|| panic!("no {name} chip: {top}"));
        let x = top[..x].chars().count() as u16 + name.chars().count() as u16 + 2;
        b[(x, y)].fg
    };
    assert_eq!(chip("melt"), crate::theme::HOT.color(), "{top}");
    assert_ne!(chip("hotend"), crate::theme::HOT.color(), "{top}");
    // Zoomed, the Toolhead panel names the toolhead and its parts.
    a.screen.dash.focus_on(PanelId::Toolhead);
    a.handle(TermEvent::Key(Key::Char('z')), clock.now());
    a.draw();
    let all = dump::text(a.terminal().backend().buffer()).join("\n");
    assert!(
        all.contains("left (T2) · melt 61/60 · fan blower 50% · extruder feed"),
        "{all}"
    );
}
