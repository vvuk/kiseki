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
            _ => self.show(fixture("halted"), 0, 0),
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
    ] {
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

macro_rules! sizes {
    ($($name:ident: $w:literal x $h:literal, [$($never:literal),*];)*) => {
        $(
            #[test]
            fn $name() {
                every_question_fits($w, $h, &[$($never),*]);
            }
        )*
    };
}

sizes! {
    fits_800x480: 800 x 480, [];
    fits_1024x600: 1024 x 600, [];
    fits_640x400: 640 x 400, [];
    fits_480x272: 480 x 272, [];
    fits_320x240: 320 x 240, [];
    fits_480x320: 480 x 320, [];
    fits_240x320: 240 x 320, [];
    fits_320x480: 320 x 480, [];
    fits_1920x360: 1920 x 360, [];
    fits_160x160: 160 x 160, ["cancel", "all-off"];
}
