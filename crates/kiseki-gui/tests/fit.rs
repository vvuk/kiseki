// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every question, and its answer and Keep, shown whole at every size
//! the questions are asked at: none elided or cut. The texts tell it
//! themselves (`Fit.seen`, from Slint's own measure of the text against
//! the room it has, as laid out); each question is armed on its screen,
//! drawn, and every text that told is checked as it last told. One size
//! per test (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::cell::RefCell;
#[path = "common/cal.rs"]
mod cal;

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use kiseki_api::{FileInfo, MacroInfo, StateDoc};
use kiseki_gui::backend::Memory;
use kiseki_gui::defaults::{Choices, HomeMacro};
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Extra, Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::Gui;
use kiseki_gui::session::Requests;
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use kiseki_time::Clock;
use slint::ComponentHandle as _;

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

fn idle_hot() -> StateDoc {
    let mut d = fixture("idle");
    d.heaters[0].target = 200.0;
    d
}

struct Rig {
    g: Gui,
    clock: Clock,
    seen: Rc<RefCell<Vec<(String, bool)>>>,
}

/// A long file name: the questions that name it must still fit (the
/// short form where the whole one has no room).
const FILE: &str = "spool-holder_v3_PETG_0.2mm_final_final.gcode";

fn rig(w: u32, h: u32) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let mut c = Choices::default();
    c.confirm.reconnect = true;
    c.confirm.macros = true;
    c.home_macros = vec![HomeMacro {
        name: "LOAD_FILAMENT".into(),
        label: "Load".into(),
        ask: true,
    }];
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(Requests::new(&clock)),
        None,
        c,
        Vec::new(),
    )));
    let seen: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let s = seen.clone();
    g.app()
        .global::<ui::Fit>()
        .on_seen(move |t, whole| s.borrow_mut().push((t.to_string(), whole)));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        hotend: Some("hotend".into()),
        files: Some(vec![FileInfo {
            name: FILE.into(),
            size: 1000,
        }]),
        ..Default::default()
    }))));
    g.message(UiMsg::Session(SessionUi::Macros(vec![MacroInfo {
        name: "LOAD_FILAMENT".into(),
        description: "Heat and load the filament".into(),
        visible: true,
        group: None,
        params: vec![],
        plugin: None,
        during_job: false,
    }])));
    g.render().unwrap();
    Rig { g, clock, seen }
}

impl Rig {
    fn wait(&mut self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
    }

    /// `screen` (and More's `page`) shown with `doc`, no question.
    fn show(&mut self, doc: StateDoc, screen: i32, page: i32) {
        self.g.app().global::<ui::Ask>().invoke_no();
        self.g.app().global::<ui::Chosen>().invoke_close();
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(doc))));
        let app = self.g.app();
        app.set_screen(screen);
        app.global::<ui::More>().set_page(page);
        app.global::<ui::Sheet>().invoke_opened();
        self.g.render().unwrap();
        self.wait(600);
        self.g.render().unwrap();
    }

    /// Ask `key` (as its button does), drawn: what told it is not shown
    /// whole, or `None` when it was not asked (no room for its button).
    fn ask(&mut self, key: &str) -> Option<Vec<String>> {
        match key {
            "cancel" => self.show(fixture("printing"), 0, 0),
            "all-off" => self.show(idle_hot(), 3, 0),
            "print" | "delete" => {
                self.show(fixture("idle"), 1, 0);
                let l = self.g.app().global::<ui::Lists>();
                l.invoke_pointer(0, 0, 20.0, 5.0, 200.0, 40.0, false);
                l.invoke_pointer(0, 2, 20.0, 5.0, 200.0, 40.0, false);
            }
            "reconnect" | "reload" => self.show(fixture("idle"), 5, 2),
            "reconnect-halted" => self.show(fixture("halted"), 5, 2),
            "macro" => self.show(fixture("idle"), 5, 1),
            "home-macro" => self.show(fixture("idle"), 0, 0),
            "recover" => self.show(fixture("halted"), 0, 0),
            k => {
                let e = kiseki_gui::msg::Extra {
                    hotend: Some("hotend".into()),
                    mesh: Some(cal::mesh()),
                    shaper: Some(cal::shaper()),
                    load_cell: true,
                    ..Default::default()
                };
                self.g
                    .message(UiMsg::Session(SessionUi::Extra(Box::new(e))));
                self.g.message(UiMsg::Session(SessionUi::Resonance(Box::new(
                    cal::resonance_both(100.0),
                ))));
                self.g
                    .message(UiMsg::Session(SessionUi::HeaterLast(Box::new(
                        cal::heaters_pid(),
                    ))));
                self.g.message(UiMsg::Session(cal::bed(k)));
                self.show(cal::doc_for(k, fixture("idle")), 4, 0);
                for _ in 0..6 {
                    if !cal::toward(self.g.app(), k) {
                        break;
                    }
                    self.g.render().unwrap();
                    self.wait(600);
                }
            }
        }
        self.g.render().unwrap();
        self.seen.borrow_mut().clear();
        let app = self.g.app();
        match key {
            "macro" => {
                let l = app.global::<ui::Lists>();
                l.invoke_pointer(1, 0, 20.0, 5.0, 200.0, 40.0, false);
                l.invoke_pointer(1, 2, 20.0, 5.0, 200.0, 40.0, false);
            }
            "home-macro" => app.global::<ui::Lists>().invoke_home_macro(0),
            "reconnect-halted" => app.global::<ui::Ask>().invoke_arm("reconnect".into()),
            k => app.global::<ui::Ask>().invoke_arm(k.into()),
        }
        let want = match key {
            "home-macro" => "macro",
            "reconnect-halted" => "reconnect",
            k => k,
        };
        if app.global::<ui::Ask>().get_key() != want {
            return None;
        }
        let q = app.global::<ui::Ask>();
        let (full, short) = (q.get_text().to_string(), q.get_short().to_string());
        self.g.render().unwrap();
        self.wait(600);
        self.g.render().unwrap();
        let seen = self.seen.borrow();
        if seen.is_empty() {
            return None;
        }
        // Each text as it last told.
        let mut last: Vec<(String, bool)> = Vec::new();
        for (t, w) in seen.iter() {
            last.retain(|(x, _)| x != t);
            last.push((t.clone(), *w));
        }
        // The question is among them, in one form or the other.
        assert!(
            last.iter().any(|(t, _)| *t == full || *t == short),
            "{key}: the question ({full:?} / {short:?}) did not tell: {last:?}"
        );
        Some(
            last.into_iter()
                .filter(|(_, w)| !w)
                .map(|(t, _)| t)
                .collect(),
        )
    }
}

/// Every question at `w` x `h`: those asked are shown whole; `never`:
/// the ones with no button at this size (asked by nothing).
fn every_question_fits(w: u32, h: u32, never: &[&str]) {
    let mut r = rig(w, h);
    let medium = r.g.app().get_medium();
    let mut bad = Vec::new();
    for key in [
        "cancel",
        "all-off",
        "recover",
        "print",
        "delete",
        "reconnect",
        "reconnect-halted",
        "reload",
        "macro",
        "home-macro",
    ]
    .into_iter()
    .chain(cal::KEYS)
    {
        if never.contains(&key) || (key == "home-macro" && !medium) {
            continue;
        }
        match r.ask(key) {
            None => bad.push(format!("{key}: not asked, or nothing told")),
            Some(cut) if !cut.is_empty() => bad.push(format!("{key}: not whole: {cut:?}")),
            Some(_) => {}
        }
    }
    assert!(bad.is_empty(), "{w}x{h}: {bad:#?}");
}

/// Calibrate's lines that must show whole at `w` x `h`: Abort's label
/// for each run it is offered for, on each page and the small layout's
/// menu (its safety word, `(halts)`, is never cut).
fn calibrate_lines_fit(w: u32, h: u32) {
    let mut r = rig(w, h);
    let mut bad = Vec::new();
    let runs: [(&str, Option<&str>, &str); 7] = [
        ("gcode.run", Some("bed-mesh"), "Abort (halts)"),
        ("gcode.run", Some("z-tilt"), "Abort (halts)"),
        ("gcode.run", Some("quad-gantry-level"), "Abort (halts)"),
        ("machine.home", None, "Abort (halts)"),
        ("resonance.measure", Some("resonance"), "Abort"),
        (
            "eddy.sensitivity",
            Some("eddy-sensitivity"),
            "Abort (halts)",
        ),
        ("heater.calibrate", Some("heater-fit"), "Abort"),
    ];
    let menu = if r.g.app().get_medium() { 0 } else { -1 };
    for page in menu..6 {
        for (method, op, label) in runs {
            // Idle between runs: Abort goes, and tells again as it comes.
            r.show(fixture("idle"), 4, 0);
            r.seen.borrow_mut().clear();
            let mut d = cal::with(fixture("idle"), [true; 3], Some(cal::eddy(None, None)));
            d.queue.running = Some(method.into());
            r.show(d, 4, 0);
            if let Some(op) = op {
                r.g.message(UiMsg::Session(SessionUi::Progress {
                    op: op.into(),
                    line: format!("{op}: a step"),
                }));
            }
            let c = r.g.app().global::<ui::Calib>();
            c.set_page(page);
            c.invoke_opened();
            r.g.render().unwrap();
            r.wait(600);
            r.g.render().unwrap();
            let c = r.g.app().global::<ui::Calib>();
            assert_eq!(c.get_abort_text().as_str(), label, "{method} {op:?}");
            let seen = r.seen.borrow();
            match seen.iter().rev().find(|(t, _)| t == label) {
                None => bad.push(format!("page {page}, {method} {op:?}: {label:?} not shown")),
                Some((_, false)) => {
                    bad.push(format!("page {page}, {method} {op:?}: {label:?} cut"));
                }
                Some(_) => {}
            }
        }
    }
    // The eddy probe session's End session.
    r.show(fixture("idle"), 4, 0);
    let d = cal::with(
        fixture("idle"),
        [true, true, false],
        Some(cal::eddy(Some("open"), None)),
    );
    r.seen.borrow_mut().clear();
    r.show(d, 4, 0);
    let c = r.g.app().global::<ui::Calib>();
    c.set_page(2);
    c.invoke_opened();
    r.g.render().unwrap();
    r.wait(600);
    r.g.render().unwrap();
    if !r
        .seen
        .borrow()
        .iter()
        .any(|(t, whole)| t == "End session" && *whole)
    {
        bad.push(format!("End session: {:?}", r.seen.borrow()));
    }
    assert!(bad.is_empty(), "{w}x{h}: {bad:#?}");
}

/// Every step of the heater, load cell, input shaper and tap pages at `w` x
/// `h`: its text (in full or in short) and its buttons are whole.
fn steps_fit(w: u32, h: u32) {
    let mut r = rig(w, h);
    r.g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        hotend: Some("hotend".into()),
        shaper: Some(cal::shaper()),
        load_cell: true,
        ..Default::default()
    }))));
    let idle = |homed: [bool; 3]| cal::with(fixture("idle"), homed, None);
    r.show(idle([false; 3]), 4, 0);
    let mut bad = Vec::new();
    let mut n = 0;
    // The step as it is now: every text that tells, drawn new.
    let mut look = |r: &mut Rig, what: &str| {
        r.seen.borrow_mut().clear();
        r.g.app().set_screen(0);
        r.g.render().unwrap();
        r.g.app().set_screen(4);
        r.g.render().unwrap();
        r.wait(600);
        r.g.render().unwrap();
        let mut last: Vec<(String, bool)> = Vec::new();
        for (t, whole) in r.seen.borrow().iter() {
            last.retain(|(x, _)| x != t);
            last.push((t.clone(), *whole));
        }
        let c = r.g.app().global::<ui::Calib>();
        let (full, short) = (c.get_body().to_string(), c.get_body_short().to_string());
        assert!(
            last.iter().any(|(t, _)| *t == full || *t == short),
            "{what}: the text did not tell: {last:?}"
        );
        for (t, whole) in last {
            if !whole {
                bad.push(format!("{what}: {t:?} cut"));
            }
        }
        n += 1;
    };
    let go = |r: &mut Rig, i: i32| {
        r.wait(600);
        r.g.app().global::<ui::Calib>().invoke_go(i);
        r.g.render().unwrap();
        r.wait(600);
    };
    let page = |r: &mut Rig, p: i32| {
        let c = r.g.app().global::<ui::Calib>();
        c.set_page(p);
        c.invoke_opened();
        r.g.render().unwrap();
        r.wait(600);
    };
    page(&mut r, 4);
    for m in [0, 1] {
        r.g.app().global::<ui::Calib>().invoke_method(m);
        look(&mut r, &format!("heaters 1, method {m}"));
        go(&mut r, 1);
        look(&mut r, &format!("heaters 2, method {m}"));
        go(&mut r, 0);
    }
    for (what, l) in [
        ("pid", cal::heaters_pid()),
        ("model", cal::heaters_model(true)),
        ("not saved", cal::heaters_model(false)),
    ] {
        r.g.message(UiMsg::Session(SessionUi::HeaterLast(Box::new(l))));
        look(&mut r, &format!("heaters 1 after {what}"));
        go(&mut r, 0);
        look(&mut r, &format!("heaters 4, {what}"));
        if what == "not saved" {
            go(&mut r, 1);
            look(&mut r, "heaters 4, the config text");
        }
        go(&mut r, 0);
    }
    let mut d = idle([false; 3]);
    d.queue.running = Some("heater.calibrate".into());
    r.show(d, 4, 0);
    r.g.message(UiMsg::Session(SessionUi::Progress {
        op: "heater-calibrate".into(),
        line: "heater-calibrate: heating to 215.0 °C, then switching around it until the swing \
               is even"
            .into(),
    }));
    look(&mut r, "heaters 3");
    // The load cell.
    r.show(idle([false; 3]), 4, 0);
    page(&mut r, 5);
    look(&mut r, "load cell 1");
    let output = |what: &str, lines: Vec<String>| {
        UiMsg::Session(SessionUi::Output {
            what: what.into(),
            lines,
        })
    };
    r.g.message(output("Read the load cell", cal::cell_read(-200025.3)));
    look(&mut r, "load cell 2");
    r.g.message(output("Read the load cell", cal::cell_read(-198025.3)));
    r.show(idle([true; 3]), 4, 0);
    look(&mut r, "load cell 3");
    r.g.message(output("Measure the delay", cal::cell_delay()));
    r.show(idle([true, true, false]), 4, 0);
    look(&mut r, "load cell 4");
    r.show(idle([true; 3]), 4, 0);
    look(&mut r, "load cell done");
    // A second one asked and lost; a dead cell; the lift off the bed.
    r.g.message(output("Read the load cell", cal::cell_dead()));
    look(&mut r, "load cell, every reading failed");
    r.g.message(UiMsg::Session(SessionUi::NozzleOnBed));
    r.show(idle([false; 3]), 4, 0);
    look(&mut r, "load cell, lift Z");
    page(&mut r, 3);
    look(&mut r, "shaper, lift Z");
    r.g.message(UiMsg::Session(SessionUi::OffBed));
    // The input shaper.
    r.show(idle([false; 3]), 4, 0);
    page(&mut r, 3);
    look(&mut r, "shaper 1");
    r.show(idle([true; 3]), 4, 0);
    look(&mut r, "shaper 2");
    r.g.message(UiMsg::Session(SessionUi::Resonance(Box::new(
        cal::resonance(),
    ))));
    look(&mut r, "shaper 4, X");
    let mut l = cal::resonance();
    if let Some(x) = &mut l.x.result {
        x.warning = Some("Resonance frequency is clear, but shape is not ideal: remaining vibration is an estimate.".into());
    }
    r.g.message(UiMsg::Session(SessionUi::Resonance(Box::new(l))));
    look(&mut r, "shaper 4, X, an estimate");
    r.g.app().global::<ui::Calib>().invoke_choose_axis(1);
    look(&mut r, "shaper, Y failed");
    let mut d = idle([true; 3]);
    d.queue.running = Some("resonance.measure".into());
    r.show(d, 4, 0);
    look(&mut r, "shaper 3");
    // The tap, with long numbers.
    let mut e = cal::tapped();
    let t = e.tap.as_mut().unwrap();
    t.adjust_mm = -0.123;
    t.homed.as_mut().unwrap().z = -0.412;
    let f = t.measured.as_mut().unwrap();
    (f.lowest_hz, f.highest_hz, f.recommended_hz) = (1210.0, 11500.0, 10890.0);
    r.g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        eddy_last: serde_json::from_value(serde_json::json!({
            "x": 60.0, "y": 60.0, "z": -0.131, "spread": 0.014, "samples": 10, "method": "scan"
        }))
        .unwrap(),
        ..Default::default()
    }))));
    let tapped = |homed: [bool; 3], e: &kiseki_api::EddyState| {
        let mut d = cal::with(fixture("idle"), homed, Some(e.clone()));
        d.gcode_offset.z = -0.125;
        d
    };
    let mut unmeasured = e.clone();
    unmeasured.tap.as_mut().unwrap().measured = None;
    for (homed, e) in [([true; 3], &e), ([false; 3], &e), ([true; 3], &unmeasured)] {
        r.show(tapped(homed, e), 4, 0);
        page(&mut r, 2);
        for i in 1..=3 {
            go(&mut r, 1);
            look(&mut r, &format!("tap {i}, homed {homed:?}"));
        }
        for _ in 0..3 {
            go(&mut r, 0);
        }
    }
    let mut d = tapped([true; 3], &e);
    d.queue.running = Some("eddy.sensitivity".into());
    r.show(d, 4, 0);
    look(&mut r, "tap measuring");
    assert!(n > 15, "{n} steps looked at");
    assert!(bad.is_empty(), "{w}x{h}: {bad:#?}");
}

/// Every key but Recover: the glance layout asks nothing else.
const GLANCE_NEVER: &[&str] = &[
    "cancel",
    "all-off",
    "print",
    "delete",
    "reconnect",
    "reconnect-halted",
    "reload",
    "macro",
    "home-macro",
];

#[test]
fn fits_160x160() {
    let never: Vec<&str> = GLANCE_NEVER.iter().copied().chain(cal::KEYS).collect();
    every_question_fits(160, 160, &never);
}

/// Every text the glance layout shows is whole, in each of its states:
/// idle, printing, halted, the presets, and each kind of notice.
#[test]
fn glance_texts_whole() {
    let mut r = rig(160, 160);
    let mut bad = Vec::new();
    let mut look = |r: &mut Rig, what: &str| {
        r.g.render().unwrap();
        r.wait(600);
        r.g.render().unwrap();
        let mut last: Vec<(String, bool)> = Vec::new();
        for (t, w) in r.seen.borrow().iter() {
            last.retain(|(x, _)| x != t);
            last.push((t.clone(), *w));
        }
        assert!(!last.is_empty(), "{what}: nothing told");
        for (t, w) in last {
            if !w {
                bad.push(format!("{what}: {t:?} cut"));
            }
        }
        r.seen.borrow_mut().clear();
    };
    for (name, doc) in [
        ("idle", fixture("idle")),
        ("printing", fixture("printing")),
        ("halted", fixture("halted")),
    ] {
        r.seen.borrow_mut().clear();
        r.show(doc, 0, 0);
        look(&mut r, name);
    }
    r.show(fixture("idle"), 0, 0);
    r.seen.borrow_mut().clear();
    r.g.app().global::<ui::Sheet>().set_home(2);
    r.g.app().global::<ui::Sheet>().invoke_opened();
    look(&mut r, "presets");
    r.g.app().global::<ui::Sheet>().set_home(0);
    // The notices: the line down, the link lost, a refusal, a stop not
    // sent.
    r.show(fixture("printing"), 0, 0);
    for (what, m) in [
        (
            "line down",
            UiMsg::Stop(kiseki_gui::msg::StopUi::Line {
                up: false,
                why: Some("refused".into()),
            }),
        ),
        (
            "lost",
            UiMsg::Session(SessionUi::Link(Link::Lost {
                why: "closed".into(),
            })),
        ),
        (
            "not sent",
            UiMsg::Stop(kiseki_gui::msg::StopUi::NotSent {
                why: "the line is down".into(),
            }),
        ),
    ] {
        r.seen.borrow_mut().clear();
        r.g.message(m);
        look(&mut r, what);
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

macro_rules! sizes {
    ($($name:ident, $cal:ident, $steps:ident: $w:literal x $h:literal, [$($never:literal),*];)*) => {
        $(
            #[test]
            fn $name() {
                every_question_fits($w, $h, &[$($never),*]);
            }

            #[test]
            fn $cal() {
                calibrate_lines_fit($w, $h);
            }

            #[test]
            fn $steps() {
                steps_fit($w, $h);
            }
        )*
    };
}

sizes! {
    fits_800x480, calibrate_fits_800x480, steps_fit_800x480: 800 x 480, [];
    fits_1024x600, calibrate_fits_1024x600, steps_fit_1024x600: 1024 x 600, [];
    fits_640x400, calibrate_fits_640x400, steps_fit_640x400: 640 x 400, [];
    fits_480x272, calibrate_fits_480x272, steps_fit_480x272: 480 x 272, [];
    fits_320x240, calibrate_fits_320x240, steps_fit_320x240: 320 x 240, [];
    fits_480x320, calibrate_fits_480x320, steps_fit_480x320: 480 x 320, [];
    fits_240x320, calibrate_fits_240x320, steps_fit_240x320: 240 x 320, [];
    fits_320x480, calibrate_fits_320x480, steps_fit_320x480: 320 x 480, [];
    fits_1920x360, calibrate_fits_1920x360, steps_fit_1920x360: 1920 x 360, [];
    fits_600x1024, calibrate_fits_600x1024, steps_fit_600x1024: 600 x 1024, [];
    fits_360x1920, calibrate_fits_360x1920, steps_fit_360x1920: 360 x 1920, [];
    fits_272x480, calibrate_fits_272x480, steps_fit_272x480: 272 x 480, [];
}
