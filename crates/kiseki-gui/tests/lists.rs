// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files, the macros and the settings' choices through the view, with
//! scripted touches at 800 x 480 (no session: the requests the screens
//! make are read from the queue): a tap chooses a file or runs a macro;
//! a drag never does, wherever it starts and ends; a list that changes
//! under a finger takes no tap; a macro list taps nothing for 500 ms
//! after its page appeared, nor from a press that began before; a file
//! question is about the file chosen in the list as it was; the guard
//! and the machine's state hold the macros.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kiseki_api::{FileInfo, MacroInfo, MacroParamInfo, StateDoc};
use kiseki_gui::backend::Memory;
use kiseki_gui::defaults::{Choices, HomeMacro};
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Extra, Link, Request, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::session::Requests;
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use kiseki_time::Clock;
use slint::{ComponentHandle as _, Model as _};

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kiseki-tui/tests/fixtures")
            .join(format!("{name}.json")),
    )
    .unwrap()
}

struct Rig {
    g: Gui,
    clock: Clock,
    requests: Arc<Requests>,
}

fn files(names: &[&str]) -> Vec<FileInfo> {
    names
        .iter()
        .map(|n| FileInfo {
            name: (*n).into(),
            size: 100,
        })
        .collect()
}

fn many() -> Vec<FileInfo> {
    let names: Vec<String> = (0..12).map(|i| format!("f{i:02}.gcode")).collect();
    files(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

fn rig_with(choices: Choices) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
        choices,
        Vec::new(),
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    let mut r = Rig { g, clock, requests };
    r.state(fixture("idle"));
    r.files(many());
    r.g.message(UiMsg::Session(SessionUi::Macros(vec![
        mac("LOAD", false),
        mac("NEEDS", true),
        mac("PURGE", false),
    ])));
    r.g.render().unwrap();
    r
}

fn rig() -> Rig {
    rig_with(Choices::default())
}

fn mac(name: &str, needs: bool) -> MacroInfo {
    MacroInfo {
        name: name.into(),
        description: String::new(),
        visible: true,
        group: None,
        params: if needs {
            vec![MacroParamInfo {
                name: "N".into(),
                ty: "number".into(),
                default: None,
                min: None,
                max: None,
                required: true,
                description: None,
            }]
        } else {
            vec![]
        },
        plugin: None,
        during_job: false,
    }
}

/// The file list's rows on Files (800 x 480): 54 px from y 112.
fn file_row(i: usize) -> (f32, f32) {
    (250.0, 112.0 + 54.0 * i as f32 + 27.0)
}

/// The macro list's rows on More (800 x 480): 54 px from y 193.
fn macro_row(i: usize) -> (f32, f32) {
    (300.0, 193.0 + 54.0 * i as f32 + 27.0)
}

impl Rig {
    fn state(&mut self, doc: StateDoc) {
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(doc))));
    }

    fn files(&mut self, f: Vec<FileInfo>) {
        self.g
            .message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
                files: Some(f),
                ..Default::default()
            }))));
    }

    fn wait(&mut self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
    }

    fn tap(&mut self, (x, y): (f32, f32)) {
        self.g.dispatch(Input::Press { x, y });
        self.g.dispatch(Input::Release { x, y });
    }

    /// A finger down at `from`, moved in steps to `to`, lifted there.
    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.g.dispatch(Input::Press {
            x: from.0,
            y: from.1,
        });
        for i in 1..=8 {
            let f = i as f32 / 8.0;
            self.g.dispatch(Input::Move {
                x: from.0 + (to.0 - from.0) * f,
                y: from.1 + (to.1 - from.1) * f,
            });
        }
        self.g.dispatch(Input::Release { x: to.0, y: to.1 });
    }

    fn chosen(&self) -> String {
        self.g.app().global::<ui::Chosen>().get_name().to_string()
    }

    fn ask(&self) -> String {
        self.g.app().global::<ui::Ask>().get_key().to_string()
    }

    /// The requests made since the last look, each answered `ok`.
    fn sent(&mut self, ok: bool) -> Vec<Request> {
        let v = self.requests.drain();
        for (token, r) in &v {
            self.g.message(UiMsg::Session(SessionUi::Answered {
                slot: r.slot(),
                token: *token,
                ok,
            }));
        }
        v.into_iter().map(|(_, r)| r).collect()
    }

    /// Show `screen` (and More's `page`), drawn, its reads answered.
    fn show(&mut self, screen: i32, page: i32) {
        self.g.app().set_screen(screen);
        self.g.app().global::<ui::More>().set_page(page);
        self.g.app().global::<ui::Sheet>().invoke_opened();
        self.g.render().unwrap();
        self.sent(true);
    }
}

/// A tap chooses the file under it; a drag (started or ended on a row,
/// back where it started or not) chooses nothing, and scrolls the list.
#[test]
fn a_tap_chooses_a_drag_does_not() {
    let mut r = rig();
    r.show(1, 0);
    r.tap(file_row(2));
    assert_eq!(r.chosen(), "f02.gcode");
    r.g.app().global::<ui::Chosen>().invoke_close();
    let (x, y) = file_row(1);
    for (dy, back) in [(11.0, false), (40.0, false), (120.0, false), (-40.0, true)] {
        let to = if back { (x, y) } else { (x, y - dy) };
        r.g.dispatch(Input::Press { x, y });
        r.g.dispatch(Input::Move { x, y: y - dy });
        r.g.dispatch(Input::Release { x: to.0, y: to.1 });
        assert_eq!(r.chosen(), "", "a drag of {dy} px (back: {back}) chose");
    }
    // The drags scrolled: the top row now is not f00.
    let off = r.g.app().global::<ui::Lists>().get_files_offset();
    assert!(off > 0.0, "{off}");
    // Within the slop (sideways and up, on the same row) a tap still
    // counts.
    r.g.dispatch(Input::Press { x, y });
    r.g.dispatch(Input::Move {
        x: x + 5.0,
        y: y - 6.0,
    });
    r.g.dispatch(Input::Release {
        x: x + 5.0,
        y: y - 6.0,
    });
    assert!(!r.chosen().is_empty());
    assert!(r.sent(true).is_empty(), "choosing sends nothing");
}

/// A drag over the macro list runs nothing, from any row to any row.
#[test]
fn a_drag_over_the_macros_runs_nothing() {
    let mut r = rig();
    r.show(5, 1);
    r.wait(600);
    for (a, b) in [(0, 2), (2, 0), (0, 0)] {
        let (from, to) = (macro_row(a), macro_row(b));
        let to = if a == b { (to.0, to.1 + 20.0) } else { to };
        r.drag(from, to);
        assert!(r.sent(true).is_empty(), "a drag from row {a} to {b} ran");
    }
    r.tap(macro_row(0));
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
}

/// A list that changes while a finger is down taps nothing at its lift.
#[test]
fn a_list_changed_under_the_finger_taps_nothing() {
    let mut r = rig();
    r.show(1, 0);
    let (x, y) = file_row(1);
    r.g.dispatch(Input::Press { x, y });
    let mut f = many();
    f.insert(0, files(&["aa.gcode"]).remove(0));
    r.files(f);
    r.g.dispatch(Input::Release { x, y });
    assert_eq!(
        r.chosen(),
        "",
        "the row under the finger is another file now"
    );
    // The macros the same.
    r.show(5, 1);
    r.wait(600);
    let (x, y) = macro_row(0);
    r.g.dispatch(Input::Press { x, y });
    r.g.message(UiMsg::Session(SessionUi::Macros(vec![
        mac("ALPHA", false),
        mac("LOAD", false),
    ])));
    r.g.dispatch(Input::Release { x, y });
    assert!(r.sent(true).is_empty());
}

/// The macros wait 500 ms after their page appeared, and a press that
/// began before it never runs one; a macro that needs a parameter and a
/// request of a macro in flight run nothing either.
#[test]
fn the_macros_wait_and_hold() {
    let mut r = rig();
    r.show(5, 1);
    r.wait(400);
    r.tap(macro_row(0));
    assert!(r.sent(true).is_empty(), "before 500 ms");
    r.wait(200);
    // A press that began before the page appeared again.
    let (x, y) = macro_row(0);
    r.g.dispatch(Input::Press { x, y });
    r.g.app().global::<ui::Sheet>().invoke_opened();
    r.wait(600);
    r.g.dispatch(Input::Release { x, y });
    assert!(r.sent(true).is_empty(), "a press older than the page");
    r.tap(macro_row(1));
    assert!(r.sent(true).is_empty(), "NEEDS has a required parameter");
    r.tap(macro_row(2));
    assert_eq!(r.requests.drain().len(), 1, "PURGE");
    r.tap(macro_row(0));
    assert!(r.requests.drain().is_empty(), "a macro in flight");
}

#[test]
fn no_macro_while_printing() {
    let mut r = rig();
    r.show(5, 1);
    r.wait(600);
    r.state(fixture("printing"));
    r.tap(macro_row(0));
    assert!(r.sent(true).is_empty(), "while printing");
}

/// The guard: the list is not in the zone at 800 x 480, so the view's
/// own check is driven directly: a tap reported near the stop under the
/// guard runs nothing, the same tap not near does.
#[test]
fn no_macro_near_the_stop_under_the_guard() {
    let mut r = rig();
    r.show(5, 1);
    r.wait(600);
    r.g.message(UiMsg::Stop(StopUi::Guard(true)));
    let ptr = |r: &Rig, kind, near| {
        r.g.app()
            .global::<ui::Lists>()
            .invoke_pointer(1, kind, 20.0, 5.0, 200.0, 54.0, near)
    };
    ptr(&r, 0, true);
    ptr(&r, 2, true);
    assert!(r.sent(true).is_empty(), "under the guard, near the stop");
    ptr(&r, 0, false);
    ptr(&r, 2, false);
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
}

/// The Print question prints exactly the file chosen; a list that
/// changes under it (even with the file still there) or the file gone
/// withdraws it.
#[test]
fn print_is_about_the_file_and_the_list() {
    let mut r = rig();
    r.show(1, 0);
    r.tap(file_row(3));
    r.g.app().global::<ui::Ask>().invoke_arm("print".into());
    assert_eq!(r.ask(), "print");
    // Another file comes: withdrawn, the file still chosen.
    let mut f = many();
    f.push(files(&["new.gcode"]).remove(0));
    r.files(f.clone());
    assert_eq!(r.ask(), "");
    assert_eq!(r.chosen(), "f03.gcode");
    // Asked again, answered: exactly that file.
    r.g.app().global::<ui::Ask>().invoke_arm("print".into());
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("print".into());
    assert_eq!(r.sent(true), vec![Request::Print("f03.gcode".into())]);
    // Delete asked, the file gone: withdrawn and no longer chosen.
    r.g.app().global::<ui::Ask>().invoke_arm("delete".into());
    assert_eq!(r.ask(), "delete");
    f.retain(|x| x.name != "f03.gcode");
    r.files(f);
    assert_eq!(r.ask(), "");
    assert_eq!(r.chosen(), "");
    // Nothing chosen: nothing to ask.
    r.g.app().global::<ui::Ask>().invoke_arm("delete".into());
    assert_eq!(r.ask(), "");
}

/// The settings' choices: Print without a question, the macro buttons on
/// Home, the rail's screens in their order.
#[test]
fn the_settings_choices_apply() {
    let mut c = Choices::default();
    c.confirm.print = false;
    c.home_macros = vec![HomeMacro {
        name: "LOAD".into(),
        label: "Load".into(),
        ask: false,
    }];
    c.screens = vec![
        kiseki_gui::defaults::Screen::Home,
        kiseki_gui::defaults::Screen::Heat,
        kiseki_gui::defaults::Screen::More,
    ];
    let mut r = rig_with(c);
    let p = r.g.app().global::<ui::Printer>();
    let rail: Vec<i32> = (0..p.get_rail().row_count())
        .filter_map(|i| p.get_rail().row_data(i))
        .collect();
    assert_eq!(rail, vec![0, 3, 5]);
    assert_eq!(p.get_home_macros().row_count(), 1);
    // Home asked for the macro list as the link came up.
    assert_eq!(r.sent(true), vec![Request::ListMacros]);
    r.wait(600);
    r.g.app().global::<ui::Lists>().invoke_home_macro(0);
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
    r.show(1, 0);
    r.tap(file_row(0));
    r.g.app().global::<ui::Ask>().invoke_arm("print".into());
    assert_eq!(r.ask(), "");
    assert_eq!(r.sent(true), vec![Request::Print("f00.gcode".into())]);
}

/// Entering Files asks for the list; More's macro and event pages ask
/// for theirs; a refusal of a macro is the amber line with the reason.
#[test]
fn screens_ask_for_their_lists_and_refusals_show() {
    let mut r = rig();
    r.g.app().set_screen(1);
    r.g.render().unwrap();
    assert_eq!(r.sent(true), vec![Request::ListFiles]);
    r.g.app().set_screen(5);
    r.g.render().unwrap();
    assert_eq!(r.sent(true), vec![Request::ListMacros]);
    r.g.app().global::<ui::More>().set_page(3);
    r.g.render().unwrap();
    assert_eq!(r.sent(true), vec![Request::Events(None)]);
    r.g.app().global::<ui::More>().set_page(1);
    r.g.app().global::<ui::Sheet>().invoke_opened();
    r.g.render().unwrap();
    r.sent(true);
    r.wait(600);
    r.tap(macro_row(0));
    let v = r.requests.drain();
    assert_eq!(v.len(), 1);
    assert!(r.g.app().global::<ui::Busy>().get_macro());
    r.g.message(UiMsg::Session(SessionUi::Refused {
        what: "LOAD".into(),
        why: "unknown command".into(),
    }));
    r.g.message(UiMsg::Session(SessionUi::Answered {
        slot: v[0].1.slot(),
        token: v[0].0,
        ok: false,
    }));
    assert!(!r.g.app().global::<ui::Busy>().get_macro());
    let n = r.g.app().global::<ui::Notice>();
    assert_eq!(n.get_text().as_str(), "LOAD: not done.");
    assert_eq!(n.get_detail().as_str(), "unknown command");
}

/// The view's own checks, under the list's (a tap the list reports as
/// one: the screens' `enabled` is not the only hold): before 500 ms, and
/// while printing, no macro runs.
#[test]
fn the_view_holds_macros_itself() {
    let mut r = rig();
    r.show(5, 1);
    let ptr = |r: &Rig| {
        let l = r.g.app().global::<ui::Lists>();
        l.invoke_pointer(1, 0, 20.0, 5.0, 200.0, 54.0, false);
        l.invoke_pointer(1, 2, 20.0, 5.0, 200.0, 54.0, false);
    };
    r.wait(100);
    ptr(&r);
    assert!(r.sent(true).is_empty(), "before 500 ms");
    r.wait(500);
    r.state(fixture("printing"));
    ptr(&r);
    assert!(r.sent(true).is_empty(), "while printing");
    r.state(fixture("idle"));
    ptr(&r);
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
}

/// A finger that slides along a row (sideways, a little up or down)
/// moves past the slop: it never taps, on Files or on the macros,
/// wherever it lifts (the reviewer's sideways swipe).
#[test]
fn a_sideways_swipe_along_a_row_never_taps() {
    let mut r = rig();
    r.show(1, 0);
    let (_, y) = file_row(2);
    for (dx, dy) in [(300.0, 0.0), (11.0, 0.0), (8.0, 8.0), (-40.0, 3.0)] {
        let x = 400.0;
        r.g.dispatch(Input::Press { x, y });
        for i in 1..=10 {
            let f = i as f32 / 10.0;
            r.g.dispatch(Input::Move {
                x: x + dx * f,
                y: y + dy * f,
            });
        }
        r.g.dispatch(Input::Release {
            x: x + dx,
            y: y + dy,
        });
        assert_eq!(r.chosen(), "", "a swipe of ({dx}, {dy}) chose a file");
    }
    r.show(5, 1);
    r.wait(600);
    let (_, y) = macro_row(0);
    for (dx, dy) in [(400.0, 3.0), (11.0, 0.0), (-8.0, -8.0)] {
        let x = 300.0;
        r.g.dispatch(Input::Press { x, y });
        for i in 1..=10 {
            let f = i as f32 / 10.0;
            r.g.dispatch(Input::Move {
                x: x + dx * f,
                y: y + dy * f,
            });
        }
        r.g.dispatch(Input::Release {
            x: x + dx,
            y: y + dy,
        });
        assert!(
            r.sent(true).is_empty(),
            "a swipe of ({dx}, {dy}) ran a macro"
        );
    }
    // A tap still runs one.
    r.tap(macro_row(0));
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
}

/// The slop is a setting (`touch drag-px=`): a 15 px slide taps with
/// 20 px, not with the default 10.
fn slide_15(px: f32) -> bool {
    let c = Choices {
        drag_px: px,
        ..Default::default()
    };
    let mut r = rig_with(c);
    r.show(1, 0);
    let (x, y) = file_row(1);
    r.g.dispatch(Input::Press { x, y });
    r.g.dispatch(Input::Move { x: x + 15.0, y });
    r.g.dispatch(Input::Release { x: x + 15.0, y });
    !r.chosen().is_empty()
}

#[test]
fn the_slop_is_the_settings_20() {
    assert!(slide_15(20.0));
}

#[test]
fn the_slop_is_the_settings_default() {
    assert!(!slide_15(Choices::default().drag_px));
}

/// A lift the reader reports outside the display (a second finger, the
/// device lost: it lifts at (-1, -1)) neither taps nor moves the list:
/// the list stays where the finger left it, with no jump.
#[test]
fn a_lift_outside_neither_taps_nor_jumps() {
    let mut r = rig();
    r.show(1, 0);
    let l = || r.g.app().global::<ui::Lists>().get_files_offset();
    let before = l();
    let (x, y) = file_row(2);
    // Pressed, no move: lifted outside.
    r.g.dispatch(Input::Press { x, y });
    r.g.dispatch(Input::Release { x: -1.0, y: -1.0 });
    assert_eq!(r.chosen(), "");
    assert_eq!(r.g.app().global::<ui::Lists>().get_files_offset(), before);
    // Dragged 40 px up, then lifted outside: the list stays at 40.
    r.g.dispatch(Input::Press { x, y });
    for i in 1..=4 {
        r.g.dispatch(Input::Move {
            x,
            y: y - 10.0 * i as f32,
        });
    }
    let dragged = r.g.app().global::<ui::Lists>().get_files_offset();
    assert_eq!(dragged, before + 40.0);
    r.g.dispatch(Input::Release { x: -1.0, y: -1.0 });
    assert_eq!(r.chosen(), "");
    assert_eq!(
        r.g.app().global::<ui::Lists>().get_files_offset(),
        dragged,
        "the lift outside moved the list"
    );
}

/// Each list has its own request slot: Files asked and not answered,
/// More's macros are still asked for, and the events too.
#[test]
fn each_list_has_its_own_slot() {
    let mut r = rig();
    r.sent(true);
    r.g.app().set_screen(1);
    r.g.render().unwrap();
    let files: Vec<Request> = r.requests.drain().into_iter().map(|x| x.1).collect();
    assert_eq!(files, vec![Request::ListFiles]);
    r.g.app().set_screen(5);
    r.g.app().global::<ui::More>().set_page(1);
    r.g.render().unwrap();
    let macros: Vec<Request> = r.requests.drain().into_iter().map(|x| x.1).collect();
    assert_eq!(macros, vec![Request::ListMacros], "files.list unanswered");
    r.g.app().global::<ui::More>().set_page(3);
    r.g.render().unwrap();
    let events: Vec<Request> = r.requests.drain().into_iter().map(|x| x.1).collect();
    assert_eq!(events, vec![Request::Events(None)], "both unanswered");
}

/// "No macros." only when the daemon said so: before its answer the
/// list says it is not listed yet; a failed read says so.
#[test]
fn no_macros_only_when_the_daemon_said_so() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
        Choices::default(),
        Vec::new(),
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.app().set_screen(5);
    g.app().global::<ui::More>().set_page(1);
    g.render().unwrap();
    let l = g.app().global::<ui::Lists>();
    assert_eq!(l.get_macros_empty().as_str(), "");
    assert_eq!(l.get_macros_note().as_str(), "Not listed yet.");
    let v = requests.drain();
    assert_eq!(v.len(), 1);
    g.message(UiMsg::Session(SessionUi::Answered {
        slot: v[0].1.slot(),
        token: v[0].0,
        ok: false,
    }));
    let l = g.app().global::<ui::Lists>();
    assert_eq!(l.get_macros_empty().as_str(), "");
    assert_eq!(
        l.get_macros_note().as_str(),
        "The macros could not be listed."
    );
    g.message(UiMsg::Session(SessionUi::Macros(Vec::new())));
    let l = g.app().global::<ui::Lists>();
    assert_eq!(l.get_macros_empty().as_str(), "No macros.");
    assert_eq!(l.get_macros_note().as_str(), "");
}

/// The events follow the daemon's pages: a page with `more` asks for
/// the next after its last, and the list shows the newest.
#[test]
fn the_events_follow_the_pages() {
    let ev = |seq: u64| kiseki_api::Event {
        seq,
        t_s: seq as f64,
        level: kiseki_api::Level::Info,
        message: format!("e{seq}"),
        progress: None,
        motors: None,
        nozzle_on_bed: false,
    };
    let mut r = rig();
    r.sent(true);
    r.g.app().set_screen(5);
    r.g.app().global::<ui::More>().set_page(3);
    r.g.render().unwrap();
    let v = r.requests.drain();
    assert_eq!(
        v.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
        vec![Request::Events(None)]
    );
    r.g.message(UiMsg::Session(SessionUi::Events {
        events: (1..=3).map(ev).collect(),
        more: true,
    }));
    r.g.message(UiMsg::Session(SessionUi::Answered {
        slot: v[0].1.slot(),
        token: v[0].0,
        ok: true,
    }));
    let v = r.requests.drain();
    assert_eq!(
        v.iter().map(|x| x.1.clone()).collect::<Vec<_>>(),
        vec![Request::Events(Some(3))]
    );
    r.g.message(UiMsg::Session(SessionUi::Events {
        events: (4..=5).map(ev).collect(),
        more: false,
    }));
    r.g.message(UiMsg::Session(SessionUi::Answered {
        slot: v[0].1.slot(),
        token: v[0].0,
        ok: true,
    }));
    r.g.render().unwrap();
    let rows = r.g.app().global::<ui::Lists>().get_events();
    assert!(
        rows.row_data(0).unwrap().name.as_str().contains("e5"),
        "newest first"
    );
    assert!(r.requests.drain().is_empty());
}

/// Reconnect while halted asks, whatever `confirm reconnect=` says, and
/// says it may clear the halt; not halted it follows the setting.
/// The question goes when the halt does.
#[test]
fn reconnect_asks_while_halted() {
    let mut c = Choices::default();
    c.confirm.reconnect = false;
    let mut r = rig_with(c);
    r.sent(true);
    r.state(fixture("halted"));
    r.show(5, 2);
    r.g.app().global::<ui::Ask>().invoke_arm("reconnect".into());
    assert_eq!(r.ask(), "reconnect");
    assert!(r.sent(true).is_empty());
    let a = r.g.app().global::<ui::Ask>();
    assert!(
        a.get_text().contains("may clear the halt"),
        "{}",
        a.get_text()
    );
    assert!(a.get_short().contains("halt"), "{}", a.get_short());
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("reconnect".into());
    assert_eq!(r.sent(true), vec![Request::Reconnect], "answered");
    r.g.app().global::<ui::Ask>().invoke_arm("reconnect".into());
    assert_eq!(r.ask(), "reconnect");
    // The halt cleared: withdrawn.
    r.state(fixture("idle"));
    assert_eq!(r.ask(), "");
    // Not halted: one tap reconnects (the setting).
    r.g.app().global::<ui::Ask>().invoke_arm("reconnect".into());
    assert_eq!(r.sent(true), vec![Request::Reconnect]);
}

/// Reload's question says the heaters may go off.
#[test]
fn reload_says_the_heaters_go_off() {
    let mut r = rig();
    r.show(5, 2);
    r.g.app().global::<ui::Ask>().invoke_arm("reload".into());
    let a = r.g.app().global::<ui::Ask>();
    assert_eq!(r.ask(), "reload");
    assert!(a.get_text().contains("heaters off"), "{}", a.get_text());
    assert!(a.get_short().contains("Heaters"), "{}", a.get_short());
}

fn home_rig(macros: Vec<HomeMacro>) -> Rig {
    let c = Choices {
        home_macros: macros,
        ..Default::default()
    };
    let mut r = rig_with(c);
    r.sent(true);
    r.wait(600);
    r
}

fn home_why(r: &Rig) -> Vec<String> {
    let m = r.g.app().global::<ui::Printer>().get_home_macros();
    (0..m.row_count())
        .map(|i| m.row_data(i).unwrap().why.to_string())
        .collect()
}

fn hm(name: &str, ask: bool) -> HomeMacro {
    HomeMacro {
        name: name.into(),
        label: name.into(),
        ask,
    }
}

/// Home's macro buttons follow the macro list's rules: one the daemon
/// does not list, or one that needs a parameter, is shown disabled with
/// its reason (and the first reason in the line above), and runs
/// nothing; none runs during a job (printing or paused); one that
/// runs by name runs at one tap.
#[test]
fn home_macros_follow_the_lists_rules() {
    let mut r = home_rig(vec![
        hm("LOAD", false),
        hm("NEEDS", false),
        hm("GONE", false),
    ]);
    let why = home_why(&r);
    assert_eq!(why[0], "");
    assert!(why[1].contains("NEEDS needs N"), "{why:?}");
    assert!(why[2].contains("not a macro"), "{why:?}");
    let note = r.g.app().global::<ui::Lists>().get_home_macros_note();
    assert!(note.contains("NEEDS needs N"), "{note}");
    let l = r.g.app().global::<ui::Lists>();
    l.invoke_home_macro(1);
    l.invoke_home_macro(2);
    assert!(r.sent(true).is_empty(), "a disabled button ran");
    for (doc, paused) in [("printing", false), ("printing", true)] {
        let mut d = fixture(doc);
        if paused {
            d.summary = kiseki_api::Summary::Paused;
        }
        r.state(d);
        r.g.app().global::<ui::Lists>().invoke_home_macro(0);
        assert!(
            r.sent(true).is_empty(),
            "ran during a job (paused: {paused})"
        );
        assert_eq!(
            r.g.app()
                .global::<ui::Lists>()
                .get_home_macros_note()
                .as_str(),
            "Not during a job."
        );
    }
    r.state(fixture("idle"));
    r.g.app().global::<ui::Lists>().invoke_home_macro(0);
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
}

/// Before the daemon listed its macros no Home button runs.
#[test]
fn home_macros_wait_for_the_list() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
        Choices {
            home_macros: vec![hm("LOAD", false)],
            ..Default::default()
        },
        Vec::new(),
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.render().unwrap();
    clock.sleep(Duration::from_millis(600));
    assert_eq!(
        requests
            .drain()
            .into_iter()
            .map(|x| x.1)
            .collect::<Vec<_>>(),
        vec![Request::ListMacros]
    );
    g.app().global::<ui::Lists>().invoke_home_macro(0);
    assert!(requests.drain().is_empty());
    let m = g.app().global::<ui::Printer>().get_home_macros();
    assert!(m.row_data(0).unwrap().why.contains("not listed yet"));
}

/// Macros run at one tap by default; `confirm macros=#true` asks first
/// (the list is then its Keep: a second tap withdraws it), and a Home
/// button with `ask=#true` asks too.
#[test]
fn macros_ask_when_the_settings_say_so() {
    let mut c = Choices::default();
    c.confirm.macros = true;
    let mut r = rig_with(c);
    r.show(5, 1);
    r.wait(600);
    r.tap(macro_row(0));
    assert_eq!(r.ask(), "macro");
    assert!(r.sent(true).is_empty());
    let a = r.g.app().global::<ui::Ask>();
    assert_eq!(a.get_text().as_str(), "Run LOAD?");
    // The second tap where the macro was: Keep.
    r.wait(600);
    r.tap(macro_row(0));
    assert_eq!(r.ask(), "");
    assert!(r.sent(true).is_empty());
    // Asked and answered.
    r.tap(macro_row(2));
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("macro".into());
    assert_eq!(r.sent(true), vec![Request::Macro("PURGE".into())]);
}

/// A Home button with `ask=#true` asks (the confirm setting off); one
/// without runs at one tap.
#[test]
fn a_home_macro_asks_when_its_setting_says_so() {
    let mut r = home_rig(vec![hm("LOAD", true), hm("PURGE", false)]);
    r.g.app().global::<ui::Lists>().invoke_home_macro(0);
    assert_eq!(r.ask(), "macro");
    assert_eq!(r.g.app().global::<ui::Lists>().get_home_asking(), 0);
    assert!(r.sent(true).is_empty());
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("macro".into());
    assert_eq!(r.sent(true), vec![Request::Macro("LOAD".into())]);
    r.g.app().global::<ui::Lists>().invoke_home_macro(1);
    assert_eq!(
        r.sent(true),
        vec![Request::Macro("PURGE".into())],
        "one tap"
    );
}

/// A macro's question is withdrawn when the macro is gone from the list
/// or a job starts; its answer then runs nothing.
#[test]
fn a_macro_question_is_withdrawn() {
    let mut c = Choices::default();
    c.confirm.macros = true;
    let mut r = rig_with(c);
    r.show(5, 1);
    r.wait(600);
    r.tap(macro_row(0));
    assert_eq!(r.ask(), "macro");
    r.g.message(UiMsg::Session(SessionUi::Macros(vec![mac("PURGE", false)])));
    assert_eq!(r.ask(), "", "LOAD gone");
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("macro".into());
    assert!(r.sent(true).is_empty());
    r.tap(macro_row(0));
    assert_eq!(r.ask(), "macro");
    r.state(fixture("printing"));
    assert_eq!(r.ask(), "", "a job started");
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("macro".into());
    assert!(r.sent(true).is_empty());
}

/// The two withdrawals of a file question: another file chosen, a job
/// started elsewhere. The panel and the answer never name two files.
#[test]
fn a_file_question_is_withdrawn() {
    let mut r = rig();
    r.show(1, 0);
    r.tap(file_row(0));
    r.g.app().global::<ui::Ask>().invoke_arm("print".into());
    assert_eq!(r.ask(), "print");
    assert!(
        r.g.app()
            .global::<ui::Ask>()
            .get_text()
            .contains("f00.gcode")
    );
    r.tap(file_row(1));
    assert_eq!(r.chosen(), "f01.gcode");
    assert_eq!(r.ask(), "", "another file chosen");
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("print".into());
    assert!(r.sent(true).is_empty());
    // Asked about f01, then a job starts elsewhere.
    r.g.app().global::<ui::Ask>().invoke_arm("print".into());
    assert!(
        r.g.app()
            .global::<ui::Ask>()
            .get_text()
            .contains("f01.gcode")
    );
    r.state(fixture("printing"));
    assert_eq!(r.ask(), "", "a job started");
    r.wait(600);
    r.g.app().global::<ui::Ask>().invoke_yes("print".into());
    assert!(r.sent(true).is_empty());
}

/// A file name with a zero-width or a direction mark shows it as a
/// visible marker, in the list, the panel and the question.
#[test]
fn hidden_characters_in_names_are_shown() {
    let mut r = rig();
    r.files(files(&["a\u{202e}edoc.gcode", "b\u{200b}.gcode"]));
    r.show(1, 0);
    let rows = r.g.app().global::<ui::Lists>().get_files();
    assert_eq!(
        rows.row_data(0).unwrap().name.as_str(),
        "a<U+202E>edoc.gcode"
    );
    assert_eq!(rows.row_data(1).unwrap().name.as_str(), "b<U+200B>.gcode");
    r.tap(file_row(0));
    assert_eq!(r.chosen(), "a<U+202E>edoc.gcode");
    r.g.app().global::<ui::Ask>().invoke_arm("delete".into());
    assert_eq!(
        r.g.app().global::<ui::Ask>().get_text().as_str(),
        "Delete a<U+202E>edoc.gcode?"
    );
}

/// A long list hands the screens only the rows in view (before a touch
/// too: the rows' height the view assumes is the layout's), and a
/// scroll step costs about the same with 100, 2,000 or 10,000 files.
/// The costs are printed (debug build, this machine's load).
#[test]
fn a_long_list_draws_only_its_view() {
    let mut r = rig();
    r.show(1, 0);
    // The cost in real time (the rig's clock is virtual).
    let wall = Clock::real();
    let mut costs = Vec::new();
    for n in [100usize, 2_000, 10_000] {
        let names: Vec<String> = (0..n)
            .map(|i| format!("{i:06}xxxxxxxxxxxx.gcode"))
            .collect();
        let t = wall.now();
        r.files(files(&names.iter().map(String::as_str).collect::<Vec<_>>()));
        r.g.render().unwrap();
        let first = wall.elapsed(t);
        let rows = r.g.app().global::<ui::Lists>().get_files().row_count();
        // 480 px of window, 54 px rows: at most 10 in view.
        assert!(rows <= 10, "{n} files: {rows} rows handed to the screens");
        let (x, y) = (250.0, 300.0);
        r.g.dispatch(Input::Press { x, y });
        r.g.render().unwrap();
        let mut steps = Vec::new();
        for i in 1..=10 {
            let t = wall.now();
            r.g.dispatch(Input::Move {
                x,
                y: y - 20.0 * i as f32,
            });
            r.g.render().unwrap();
            steps.push(wall.elapsed(t));
        }
        // The rows' height the view assumed before the touch is the
        // layout's: the window did not change size at the first move.
        let after = r.g.app().global::<ui::Lists>().get_files().row_count();
        assert!(
            after <= 10 && after.abs_diff(rows) <= 1,
            "{rows} then {after}"
        );
        r.g.dispatch(Input::Release { x, y: y - 200.0 });
        steps.sort();
        costs.push((n, first, steps[steps.len() / 2], steps[steps.len() - 1]));
    }
    for (n, first, median, worst) in &costs {
        eprintln!(
            "{n} files: list and first frame {first:?}; a scroll step: median {median:?}, worst {worst:?}"
        );
    }
}
