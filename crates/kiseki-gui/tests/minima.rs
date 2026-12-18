// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The least cell of each panel a `layout` block can place
//! ([`layout::min_size`]) is measured from the panel itself: drawn alone
//! in a cell of a given size, in each of its states, a panel fits when
//! its layout's least size is within the cell (`Fit.panel`), every text
//! it checks and every button's label, value and heater's name is whole
//! (`Fit.seen`, with `Fit.all`), and nothing of it is drawn outside its
//! cell. The least width is found at a tall cell, then the
//! least height at that width; the table must be what is measured (not
//! under it, and at most 2 px over). With the fixtures' two heaters; the
//! machine panel with four macro buttons. One panel per test (one Slint
//! platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use kiseki_api::StateDoc;
use kiseki_gui::backend::Memory;
use kiseki_gui::defaults::{Choices, HomeMacro};
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::layout::{self, Panel};
use kiseki_gui::msg::{Extra, Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::Gui;
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::{ComponentHandle as _, ModelRc, VecModel};

/// The display: large, the rail at the left; the grid's area starts at
/// (76, 64) and the cell 8 px in.
const W: u32 = 1024;
const H: u32 = 600;
const X0: usize = 76 + 8;
const Y0: usize = 64 + 8;
const MAX_W: u32 = 1024 - 76 - 16;
const MAX_H: u32 = 600 - 64 - 16;

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

fn homed() -> StateDoc {
    let mut d = fixture("idle");
    if let Some(m) = &mut d.machine {
        m.homed = [true; 3];
        m.position = [Some(150.0), Some(150.0), Some(25.0)];
    }
    d
}

/// A state of a panel: the document and the question open.
struct State {
    name: &'static str,
    doc: StateDoc,
    ask: &'static str,
}

fn states(p: Panel) -> Vec<State> {
    let s = |name, doc, ask| State { name, doc, ask };
    match p {
        Panel::Job => vec![
            s("idle", fixture("idle"), ""),
            s("printing", fixture("printing"), ""),
            s("Cancel asked", fixture("printing"), "cancel"),
            s("halted", fixture("halted"), ""),
        ],
        _ => vec![
            s("idle", fixture("idle"), ""),
            s("homed", homed(), ""),
            s("printing", fixture("printing"), ""),
            s("halted", fixture("halted"), ""),
        ],
    }
}

struct Rig {
    g: Gui,
    clock: kiseki_time::Clock,
    seen: Rc<RefCell<Vec<(String, bool)>>>,
    /// The least size the panel's layout takes, as it last told.
    least: Rc<RefCell<(f32, f32)>>,
    heat: bool,
    blank: Vec<u8>,
}

fn rig(p: Panel, macros: usize) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(W, H, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let seen: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let least: Rc<RefCell<(f32, f32)>> = Rc::default();
    let s = seen.clone();
    let fit = g.app().global::<ui::Fit>();
    fit.on_seen(move |t, whole| s.borrow_mut().push((t.to_string(), whole)));
    // Every button's label counts, not only the questions'.
    fit.set_all(true);
    let l = least.clone();
    fit.on_panel(move |w, h| *l.borrow_mut() = (w, h));
    let choices = Choices {
        home_macros: (0..macros)
            .map(|i| HomeMacro {
                name: format!("MACRO_{i}"),
                label: format!("Macro {i}"),
                ask: false,
            })
            .collect(),
        ..Choices::default()
    };
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        choices,
        vec![],
    )));
    for m in [
        UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })),
        UiMsg::Session(SessionUi::Extra(Box::new(Extra {
            limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
            factors: Some((100.0, 98.0)),
            hotend: Some("hotend".into()),
            ..Default::default()
        }))),
    ] {
        g.message(m);
    }
    let heat = matches!(p, Panel::HeatList | Panel::Target);
    g.app().set_screen(if heat { 3 } else { 0 });
    let mut r = Rig {
        g,
        clock,
        seen,
        least,
        heat,
        blank: vec![],
    };
    r.put(None, 0, 0);
    r.blank = r.g.frame().to_rgb8();
    r
}

impl Rig {
    /// The grid: `p` alone in a cell of `w` x `h` (`None`: an empty one).
    fn put(&mut self, p: Option<Panel>, w: u32, h: u32) {
        let a = self.g.app().global::<ui::Arrange>();
        let cells = |p: Option<Panel>| {
            ModelRc::new(VecModel::from(
                p.map(|p| ui::Cell {
                    panel: p.index(),
                    col: 0,
                    row: 0,
                    rows: 1,
                    w: w as f32,
                    h: h as f32,
                })
                .into_iter()
                .collect::<Vec<_>>(),
            ))
        };
        if self.heat {
            a.set_heat_grid(true);
            a.set_heat_cols(1);
            a.set_heat_rows(1);
            a.set_heat(cells(p));
        } else {
            a.set_home_grid(true);
            a.set_home_cols(1);
            a.set_home_rows(1);
            a.set_home(cells(p));
        }
        self.clock.sleep(Duration::from_millis(600));
        slint::platform::update_timers_and_animations();
        self.g.render().unwrap();
    }

    fn state(&mut self, s: &State) {
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(s.doc.clone()))));
        // The halt banner left out: the panel's own halted state is what
        // is measured (the grid for a banner is another, smaller one).
        self.g.app().global::<ui::Halt>().set_shown(false);
        let ask = self.g.app().global::<ui::Ask>();
        ask.invoke_no();
        if !s.ask.is_empty() {
            ask.invoke_arm(s.ask.into());
        }
        // Heat's target: the pad of a heater chosen.
        if self.heat {
            self.g
                .app()
                .global::<ui::Pad>()
                .invoke_open_heater("hotend".into());
        }
    }

    /// Whether `p` fits a cell of `w` x `h`: its texts whole, nothing
    /// drawn outside the cell. What does not, when not.
    fn fits(&mut self, p: Panel, s: &State, w: u32, h: u32) -> Result<(), String> {
        self.put(None, 0, 0);
        self.state(s);
        self.seen.borrow_mut().clear();
        self.put(Some(p), w, h);
        let cut: Vec<String> = self
            .seen
            .borrow()
            .iter()
            .filter(|(_, whole)| !whole)
            .map(|(t, _)| t.clone())
            .collect();
        if !cut.is_empty() {
            return Err(format!("cut: {cut:?}"));
        }
        let (lw, lh) = *self.least.borrow();
        if lw > w as f32 + 0.5 || lh > h as f32 + 0.5 {
            return Err(format!("its layout takes {lw} x {lh}"));
        }
        let got = self.g.frame().to_rgb8();
        let (cx0, cy0, cx1, cy1) = (X0, Y0, X0 + w as usize, Y0 + h as usize);
        for y in (Y0 - 8)..(H as usize) {
            for x in (X0 - 8)..(W as usize) {
                if x >= cx0 && x < cx1 && y >= cy0 && y < cy1 {
                    continue;
                }
                let i = (y * W as usize + x) * 3;
                if got[i..i + 3] != self.blank[i..i + 3] {
                    return Err(format!("drawn outside the cell at ({x}, {y})"));
                }
            }
        }
        Ok(())
    }
}

/// The least `n` in `lo..=hi` with `ok(n)` (`ok(hi)` must hold).
fn least(mut lo: u32, mut hi: u32, mut ok: impl FnMut(u32) -> bool) -> u32 {
    while lo < hi {
        let mid = (lo + hi) / 2;
        if ok(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    hi
}

/// Measure `p` (with `macros` Home macro buttons): its least cell.
fn measure(p: Panel, macros: usize) -> (u32, u32) {
    let mut r = rig(p, macros);
    let states = states(p);
    for s in &states {
        if let Err(e) = r.fits(p, s, MAX_W, MAX_H) {
            panic!("{p:?} {}: does not fit the largest cell: {e}", s.name);
        }
    }
    let mut w = 0;
    for s in &states {
        w = w.max(least(40, MAX_W, |x| r.fits(p, s, x, MAX_H).is_ok()));
    }
    let mut h = 0;
    for s in &states {
        h = h.max(least(40, MAX_H, |y| r.fits(p, s, w, y).is_ok()));
    }
    // It fits every cell at least as large (a panel that changes its
    // form at a size must fit on both sides of it): every 16 px wider at
    // its least height, every 16 px higher at its least width.
    for s in &states {
        for x in (w..=MAX_W).step_by(16).chain([MAX_W]) {
            if let Err(e) = r.fits(p, s, x, h) {
                panic!("{p:?} {}: fits {w} x {h} but not {x} x {h}: {e}", s.name);
            }
        }
        for y in (h..=MAX_H).step_by(16).chain([MAX_H]) {
            if let Err(e) = r.fits(p, s, w, y) {
                panic!("{p:?} {}: fits {w} x {h} but not {w} x {y}: {e}", s.name);
            }
        }
    }
    (w, h)
}

fn check(p: Panel, macros: usize) {
    let (w, h) = measure(p, macros);
    let (tw, th) = layout::min_size(p, macros);
    eprintln!("{p:?} with {macros} macros: measured {w} x {h}, the table {tw} x {th}");
    assert!(
        tw >= w as f32 && tw <= w as f32 + 2.0 && th >= h as f32 && th <= h as f32 + 2.0,
        "{p:?} with {macros} macros: measured {w} x {h}, but min_size says {tw} x {th}"
    );
}

#[test]
fn job() {
    check(Panel::Job, 0);
}

#[test]
fn heaters() {
    check(Panel::Heaters, 0);
}

#[test]
fn live_tune() {
    check(Panel::LiveTune, 0);
}

#[test]
fn machine() {
    check(Panel::Machine, 0);
}

#[test]
fn machine_with_macros() {
    check(Panel::Machine, 4);
}

#[test]
fn tune_or_machine() {
    check(Panel::TuneOrMachine, 0);
}

#[test]
fn tune_or_machine_with_macros() {
    check(Panel::TuneOrMachine, 4);
}

#[test]
fn heat_list() {
    check(Panel::HeatList, 0);
}

#[test]
fn target() {
    check(Panel::Target, 0);
}
