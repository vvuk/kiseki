// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The glance layout over its whole range (under 220 px on both sides,
//! from the smallest glance display, 120 x 120, up), at each size and its
//! turned form: in every state (idle, printing, halted, Recover's and
//! Cancel's questions, the presets, the halt's reason read whole; with
//! each warning and red line: the stop's line down, the connection lost,
//! no touch, a refusal, a stop NOT sent, the stop not working), every
//! text it shows is whole (`Fit.seen`), and every control it offers is
//! found by taps, is at least `GLANCE_TOUCH` high, lies wholly above the
//! stop and does what its label says. What the room cannot hold is left
//! out in the documented order: never the stop, never Recover and its
//! question while halted; Pause always while printing, Preheat and Home
//! always while idle; Cancel exactly where its question has room. Below
//! the smallest glance: the stop and one line, with a problem. One size
//! per test (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use kiseki_api::StateDoc;
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::layout;
use kiseki_gui::msg::{Extra, Link, Request, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::session::Requests;
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::ComponentHandle as _;

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

/// A halt with a long reason (the whole of it is read on its page).
const LONG: &str =
    "heater hotend: thermal runaway, 12.3 °C below its target for 20 s while heating";

fn halted_long() -> StateDoc {
    let mut d = fixture("halted");
    if let Some(m) = &mut d.machine {
        m.reason = Some(LONG.into());
    }
    d
}

/// A state of the glance: the document, the lines, what is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doc {
    Idle,
    Printing,
    Halted,
    HaltedLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    None,
    /// The stop's own connection down (amber).
    StopDown,
    /// The session lost (amber).
    Lost,
    /// No touch input (amber).
    NoTouch,
    /// A request refused (amber, closable).
    Refused,
    /// A stop NOT sent (red, closable).
    NotSent,
    /// The touch thread ended: the stop does not work (red).
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Nothing,
    Ask(&'static str),
    Presets,
    Reason,
}

#[derive(Debug, Clone, Copy)]
struct State {
    doc: Doc,
    line: Line,
    open: Open,
}

struct Rig {
    g: Gui,
    clock: kiseki_time::Clock,
    requests: std::sync::Arc<Requests>,
    seen: Rc<RefCell<Vec<(String, bool)>>>,
    w: u32,
    h: u32,
}

fn rig(w: u32, h: u32) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    g.set_shell(Box::new(View::new(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
    )));
    let seen: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let s = seen.clone();
    g.app()
        .global::<ui::Fit>()
        .on_seen(move |t, whole| s.borrow_mut().push((t.to_string(), whole)));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        hotend: Some("hotend".into()),
        ..Default::default()
    }))));
    Rig {
        g,
        clock,
        requests,
        seen,
        w,
        h,
    }
}

impl Rig {
    fn wait(&mut self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
    }

    /// Put the glance in `s`, drawn, the 500 ms waits passed.
    fn set(&mut self, s: State) {
        self.put(s, true);
    }

    /// [`Rig::set`]; `fresh`: through a red line first (it takes the whole
    /// room), so every text of the state appears anew and tells whether
    /// it is whole.
    fn put(&mut self, s: State, fresh: bool) {
        let app = self.g.app().clone_strong();
        app.global::<ui::Ask>().invoke_no();
        app.global::<ui::Sheet>().set_home(0);
        if fresh {
            self.g.message(UiMsg::Stop(StopUi::NotSent {
                why: "the line is down".into(),
            }));
            self.g.render().unwrap();
        }
        self.g.message(UiMsg::Stop(StopUi::Line {
            up: true,
            why: None,
        }));
        self.g.message(UiMsg::Stop(StopUi::Touch(true)));
        self.g.message(UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })));
        // Close a closable line left from before.
        if app.global::<ui::Notice>().get_closable() {
            app.global::<ui::Notice>().invoke_close();
        }
        if app.global::<ui::Notice>().get_closable() {
            app.global::<ui::Notice>().invoke_close();
        }
        let doc = match s.doc {
            Doc::Idle => fixture("idle"),
            Doc::Printing => fixture("printing"),
            Doc::Halted => fixture("halted"),
            Doc::HaltedLong => halted_long(),
        };
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(doc))));
        match s.line {
            Line::None => {}
            Line::StopDown => self.g.message(UiMsg::Stop(StopUi::Line {
                up: false,
                why: Some("connection refused".into()),
            })),
            Line::Lost => self.g.message(UiMsg::Session(SessionUi::Link(Link::Lost {
                why: "closed".into(),
            }))),
            Line::NoTouch => self.g.message(UiMsg::Stop(StopUi::Touch(false))),
            Line::Refused => self.g.message(UiMsg::Session(SessionUi::Refused {
                what: "Home all".into(),
                why: "not homed".into(),
            })),
            Line::NotSent => self.g.message(UiMsg::Stop(StopUi::NotSent {
                why: "the line is down".into(),
            })),
            // Said once, never taken back: this rig's last state.
            Line::Ended => self.g.message(UiMsg::Stop(StopUi::Ended)),
        }
        let app = self.g.app().clone_strong();
        match s.open {
            Open::Nothing => {}
            Open::Ask(k) => app.global::<ui::Ask>().invoke_arm(k.into()),
            Open::Presets => {
                app.global::<ui::Sheet>().set_home(2);
                app.global::<ui::Sheet>().invoke_opened();
            }
            Open::Reason => {
                app.global::<ui::Sheet>().set_home(3);
                app.global::<ui::Sheet>().invoke_opened();
            }
        }
        // Drawn when fresh (the texts tell as they are laid out); a tap
        // needs no drawing (Slint lays out what it needs itself).
        if fresh {
            self.g.render().unwrap();
        }
        self.wait(600);
        if fresh {
            self.g.render().unwrap();
        }
        self.answer_all();
    }

    /// Answer what was asked (refused), so every slot is free.
    fn answer_all(&mut self) -> Vec<Request> {
        let v = self.requests.drain();
        for (token, r) in &v {
            self.g.message(UiMsg::Session(SessionUi::Answered {
                slot: r.slot(),
                token: *token,
                ok: true,
            }));
        }
        v.into_iter()
            .map(|(_, r)| r)
            .filter(|r| !matches!(r, Request::ResonanceLast | Request::HeaterLast))
            .collect()
    }

    /// What the texts told since the last look, each as it last told.
    fn told(&mut self) -> Vec<(String, bool)> {
        let mut last: Vec<(String, bool)> = Vec::new();
        for (t, w) in self.seen.borrow().iter() {
            last.retain(|(x, _)| x != t);
            last.push((t.clone(), *w));
        }
        self.seen.borrow_mut().clear();
        last
    }

    /// What a tap at `(x, y)` in state `s` does, as a word ("" nothing);
    /// the state is put back after.
    fn effect(&mut self, s: State, x: f32, y: f32) -> String {
        let app = self.g.app().clone_strong();
        let (ask, home) = (
            app.global::<ui::Ask>().get_key().to_string(),
            app.global::<ui::Sheet>().get_home(),
        );
        let notice = app.global::<ui::Notice>().get_text().to_string();
        self.g.dispatch(Input::Press { x, y });
        self.g.dispatch(Input::Release { x, y });
        let app = self.g.app().clone_strong();
        let mut e = Vec::new();
        let ask2 = app.global::<ui::Ask>().get_key().to_string();
        if ask2 != ask {
            e.push(if ask2.is_empty() {
                "withdraw".to_string()
            } else {
                format!("ask {ask2}")
            });
        }
        let home2 = app.global::<ui::Sheet>().get_home();
        if home2 != home {
            e.push(format!("sheet {home2}"));
        }
        if app.global::<ui::Notice>().get_text() != notice.as_str() {
            e.push("close".into());
        }
        for r in self.answer_all() {
            e.push(format!("sent {r:?}"));
        }
        let e = e.join(", ");
        if !e.is_empty() {
            self.put(s, false);
        }
        e
    }

    /// The rectangle `(x0, y0, x1, y1)` where a tap does `want` in `s`:
    /// one point on a 12 px grid (a control smaller than that may be
    /// missed, and is then a failure too: not offered), then each edge to
    /// half a pixel.
    fn rect(&mut self, s: State, want: &str) -> Option<(f32, f32, f32, f32)> {
        let bottom = self.g.app().get_stop_y();
        let w = self.w as f32;
        let mut found = None;
        let mut y = 1.0;
        'scan: while y < bottom {
            let mut x = 1.0;
            while x < w {
                let e = self.effect(s, x, y);
                if matches(&e, want) {
                    found = Some((x, y, e));
                    break 'scan;
                }
                x += 12.0;
            }
            y += 12.0;
        }
        // Its edges: where a tap does exactly what it did there (not a
        // control beside it that does the like).
        let (px, py, want) = found?;
        let want = want.as_str();
        let edge =
            |r: &mut Rig, mut inside: f32, mut outside: f32, at: &dyn Fn(f32) -> (f32, f32)| {
                while (inside - outside).abs() > 0.5 {
                    let mid = (inside + outside) / 2.0;
                    let (x, y) = at(mid);
                    if r.effect(s, x, y) == want {
                        inside = mid;
                    } else {
                        outside = mid;
                    }
                }
                inside
            };
        let h = self.h as f32;
        let x0 = edge(self, px, -0.5, &|x| (x, py));
        let x1 = edge(self, px, w + 0.5, &|x| (x, py));
        let cx = (x0 + x1) / 2.0;
        let y0 = edge(self, py, -0.5, &|y| (cx, y));
        let y1 = edge(self, py, h + 0.5, &|y| (cx, y));
        Some((x0, y0, x1, y1))
    }
}

/// A tap's effect is the one wanted (a trailing `*`: it starts so).
fn matches(effect: &str, want: &str) -> bool {
    match want.strip_suffix('*') {
        Some(p) => effect.starts_with(p),
        None => effect == want,
    }
}

/// The glance's room above the stop, inside the padding.
fn inner(w: u32, h: u32) -> (f32, f32) {
    let room = h as f32 - layout::glance_stop_h(h);
    (w as f32 - 8.0, room - 8.0)
}

/// Whether Cancel is offered: its question (a line and its answer) has
/// room above the row (ui/glance.slint `cancel-room`).
fn cancel_room(w: u32, h: u32) -> bool {
    let (_, ih) = inner(w, h);
    ih - layout::GLANCE_TOUCH - 3.0 >= 16.0 + 3.0 + layout::GLANCE_TOUCH
}

fn states() -> Vec<(State, &'static str)> {
    let s = |doc, line, open| State { doc, line, open };
    use Doc::*;
    use Line::*;
    use Open::*;
    vec![
        (s(Idle, None, Nothing), "idle"),
        (s(Idle, StopDown, Nothing), "idle, the stop's line down"),
        (s(Idle, NoTouch, Nothing), "idle, no touch"),
        (s(Idle, Refused, Nothing), "idle, a refusal"),
        (s(Idle, None, Presets), "the presets"),
        (
            s(Idle, StopDown, Presets),
            "the presets, the stop's line down",
        ),
        (s(Printing, None, Nothing), "printing"),
        (
            s(Printing, StopDown, Nothing),
            "printing, the stop's line down",
        ),
        (s(Printing, Lost, Nothing), "printing, the session lost"),
        (s(Printing, None, Ask("cancel")), "printing, Cancel asked"),
        (
            s(Printing, StopDown, Ask("cancel")),
            "printing, Cancel asked, the stop's line down",
        ),
        (s(Halted, None, Nothing), "halted"),
        (s(HaltedLong, None, Nothing), "halted, a long reason"),
        (s(HaltedLong, None, Reason), "halted, the reason read"),
        (s(Halted, StopDown, Nothing), "halted, the stop's line down"),
        (s(Halted, None, Ask("recover")), "halted, Recover asked"),
        (
            s(HaltedLong, StopDown, Ask("recover")),
            "halted, Recover asked, the stop's line down",
        ),
        (
            s(Halted, Refused, Ask("recover")),
            "halted, Recover asked, a refusal",
        ),
        (s(Printing, NotSent, Nothing), "a stop NOT sent"),
        (s(Halted, Ended, Nothing), "the stop not working"),
    ]
}

/// The controls each state must offer at this size: (what a tap does,
/// its label for the message).
fn offered(w: u32, h: u32, s: State) -> Vec<(&'static str, &'static str)> {
    let mut v = Vec::new();
    match s.line {
        Line::NotSent => return vec![("close", "×")],
        Line::Ended => return vec![],
        _ => {}
    }
    let halted = matches!(s.doc, Doc::Halted | Doc::HaltedLong);
    match (s.doc, s.open) {
        (_, Open::Presets) => {
            v.push(("sheet 0", "‹"));
            v.push(("sent SetTarget*", "a preset"));
        }
        (_, Open::Reason) => v.push(("sheet 0", "the reason")),
        (_, Open::Ask("recover")) => {
            v.push(("withdraw, sent Recover", "Clear"));
            v.push(("withdraw", "Keep"));
        }
        (_, Open::Ask(_)) => {
            v.push(("withdraw, sent Cancel", "Cancel print"));
            v.push(("withdraw", "Keep"));
            v.push(("sent Pause", "Pause"));
        }
        _ if halted => {
            v.push(("ask recover", "Recover"));
            // A reason too long for its place is read on its page.
            if s.doc == Doc::HaltedLong && s.line == Line::None {
                v.push(("sheet 3", "the reason"));
            }
        }
        (Doc::Printing, _) => {
            v.push(("sent Pause", "Pause"));
            if cancel_room(w, h) {
                v.push(("ask cancel", "Cancel"));
            }
        }
        _ => {
            v.push(("sheet 2", "Preheat"));
            v.push(("sent Home*", "Home"));
        }
    }
    v
}

/// Every state at `w` x `h`: the texts whole, the controls offered, each
/// at least `GLANCE_TOUCH` high and wholly above the stop.
fn glance(w: u32, h: u32) {
    let mut r = rig(w, h);
    assert_eq!(layout::class(w, h), layout::Class::Glance);
    assert!(!r.g.app().get_glance_bare(), "{w}x{h} is a glance");
    let mut bad = Vec::new();
    let stop_y = r.g.app().get_stop_y();
    assert_eq!(stop_y, h as f32 - layout::glance_stop_h(h));
    for (s, name) in states() {
        if matches!(s.open, Open::Ask("cancel")) && !cancel_room(w, h) {
            continue;
        }
        if s.line == Line::Ended {
            // Never taken back: its own rig, last.
            continue;
        }
        check(&mut r, w, h, s, name, stop_y, &mut bad);
    }
    let (s, name) = *states().last().unwrap();
    check(&mut r, w, h, s, name, stop_y, &mut bad);
    // Cancel only where its question has room; never elsewhere.
    let s = State {
        doc: Doc::Printing,
        line: Line::None,
        open: Open::Nothing,
    };
    if !cancel_room(w, h) {
        r.set(State {
            line: Line::None,
            ..s
        });
        let mut y = 1.0;
        while y < stop_y {
            let mut x = 1.0;
            while x < w as f32 {
                let e = r.effect(s, x, y);
                assert!(!e.contains("ask cancel"), "{w}x{h}: Cancel at ({x}, {y})");
                x += 4.0;
            }
            y += 4.0;
        }
    }
    assert!(bad.is_empty(), "{w}x{h}: {bad:#?}");
}

fn check(r: &mut Rig, w: u32, h: u32, s: State, name: &str, stop_y: f32, bad: &mut Vec<String>) {
    r.seen.borrow_mut().clear();
    r.set(s);
    let told = r.told();
    if told.is_empty() && s.line != Line::Ended {
        bad.push(format!("{name}: nothing told"));
    }
    for (t, whole) in &told {
        if !whole {
            bad.push(format!("{name}: {t:?} cut"));
        }
    }
    // The question is among them, whole.
    if let Open::Ask(_) = s.open {
        let a = r.g.app().global::<ui::Ask>();
        let (full, short) = (a.get_text().to_string(), a.get_short().to_string());
        if !told.iter().any(|(t, w)| *w && (*t == full || *t == short)) {
            bad.push(format!("{name}: the question not shown whole: {told:?}"));
        }
    }
    // The halt's reason read whole on its page.
    if s.open == Open::Reason && !told.iter().any(|(t, w)| *w && t.contains(LONG)) {
        bad.push(format!("{name}: the reason not whole: {told:?}"));
    }
    // Without the session (lost) the controls are offered but not live.
    if matches!(s.line, Line::Ended | Line::Lost) {
        return;
    }
    for (want, label) in offered(w, h, s) {
        match r.rect(s, want) {
            None => bad.push(format!("{name}: {label} ({want}) not offered")),
            Some((x0, y0, x1, y1)) => {
                let (cw, ch) = (x1 - x0 + 0.5, y1 - y0 + 0.5);
                // Found to half a pixel at each edge.
                let least = layout::GLANCE_TOUCH - 1.0;
                if ch < least || cw < least {
                    bad.push(format!(
                        "{name}: {label} is {cw} x {ch} px at ({x0}, {y0}): under the glance's \
                         least ({} px each way)",
                        layout::GLANCE_TOUCH
                    ));
                }
                if y1 > stop_y || x0 < 0.0 || x1 > w as f32 {
                    bad.push(format!(
                        "{name}: {label} ({x0}, {y0})-({x1}, {y1}) is not wholly above the stop \
                         (y {stop_y}) and on the display"
                    ));
                }
            }
        }
    }
}

/// Below the smallest glance display: the stop over the whole width at
/// the bottom (and on the display), one line above it, and a problem.
fn bare(w: u32, h: u32) {
    let mut r = rig(w, h);
    assert!(
        r.g.app().get_glance_bare(),
        "{w}x{h} is under the smallest glance"
    );
    let a = r.g.app();
    let (sx, sy, sw, sh) = (
        a.get_stop_x(),
        a.get_stop_y(),
        a.get_stop_w(),
        a.get_stop_h(),
    );
    assert_eq!((sx, sy, sw, sh), layout::stop_rect(w, h));
    assert!(
        sy >= 0.0 && sy + sh <= h as f32 && sw == w as f32,
        "{w}x{h}: the stop {sy} {sh}"
    );
    assert!(layout::size_problem((w, h)).is_some());
    r.set(State {
        doc: Doc::Halted,
        line: Line::None,
        open: Open::Nothing,
    });
    // No control but the stop: a tap anywhere above it does nothing.
    let s = State {
        doc: Doc::Halted,
        line: Line::None,
        open: Open::Nothing,
    };
    let mut y = 1.0;
    while y < sy {
        let mut x = 1.0;
        while x < w as f32 {
            assert_eq!(r.effect(s, x, y), "", "{w}x{h}: a tap at ({x}, {y})");
            x += 4.0;
        }
        y += 4.0;
    }
}

macro_rules! sizes {
    ($($name:ident: $w:literal x $h:literal;)*) => {
        $(
            #[test]
            fn $name() {
                glance($w, $h);
            }
        )*
    };
}

sizes! {
    glance_120x120: 120 x 120;
    glance_128x128: 128 x 128;
    glance_160x128: 160 x 128;
    glance_128x160: 128 x 160;
    glance_160x160: 160 x 160;
    glance_200x120: 200 x 120;
    glance_120x200: 120 x 200;
    glance_219x219: 219 x 219;
    glance_219x120: 219 x 120;
    glance_120x219: 120 x 219;
}

#[test]
fn bare_128x64() {
    bare(128, 64);
}

#[test]
fn bare_100x100() {
    bare(100, 100);
}

#[test]
fn bare_219x40() {
    bare(219, 40);
}

/// The smallest glance and the stop's height agree between the Rust
/// mirror and the window, at every size under 220 px.
#[test]
fn the_glance_size_problem_is_exactly_under_the_smallest() {
    for w in 16..220 {
        for h in 16..220 {
            assert_eq!(
                layout::size_problem((w, h)).is_some(),
                w < layout::GLANCE_MIN || h < layout::GLANCE_MIN,
                "{w}x{h}"
            );
            let sh = layout::glance_stop_h(h);
            assert!(sh <= h as f32 && sh >= (44.0_f32).min(h as f32));
        }
    }
}

/// The settings file's problems are said from the start where This
/// display cannot be reached (the glance), until closed.
#[test]
fn settings_problems_are_said_on_the_glance() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(160, 160, PixelFormat::Rgb565)),
        Theme::Graphite,
    )
    .unwrap();
    let seen: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let s = seen.clone();
    g.app()
        .global::<ui::Fit>()
        .on_seen(move |t, whole| s.borrow_mut().push((t.to_string(), whole)));
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        kiseki_gui::defaults::Choices::default(),
        vec!["gui.kdl:3: unknown key `thme` (did you mean `theme`?)".into()],
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.render().unwrap();
    let n = g.app().global::<ui::Notice>();
    assert_eq!(n.get_kind(), ui::NoticeKind::Warn);
    assert!(n.get_text().contains("a problem"), "{}", n.get_text());
    assert!(n.get_detail().contains("thme"));
    assert!(n.get_closable());
    assert!(
        seen.borrow()
            .iter()
            .any(|(t, w)| *w && t == "Settings: problems"),
        "{:?}",
        seen.borrow()
    );
    // Its × closes it.
    let (x, y) = (160.0 - 4.0 - 16.0, 4.0 + 16.0);
    clock.sleep(Duration::from_millis(600));
    g.dispatch(Input::Press { x, y });
    g.dispatch(Input::Release { x, y });
    g.render().unwrap();
    assert_eq!(
        g.app().global::<ui::Notice>().get_kind(),
        ui::NoticeKind::None
    );
}
