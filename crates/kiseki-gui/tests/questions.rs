// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The questions, the number pad and the sheets against double taps, and
//! what withdraws a question, through the view with fixture state
//! documents (no session: the requests the screens make are read from
//! the queue).
//!
//! Geometry, at every size the binary lays out (the small and medium
//! classes, and 160 x 160): the asking button's place is found by tapping
//! the screen; then every point of it (a 2 px grid) is tapped twice 0.6 s
//! apart. The first asks, the second must land on Keep (the question is
//! withdrawn) and nothing is sent. The answer's place is found the same
//! way, and every point of it, tapped on the screen before the question,
//! does nothing: the answer shares no pixel with a control that was live
//! before the question appeared. The halt banner's answer lies outside
//! the stop's near-miss zone and the stop's column. One size per test
//! (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kiseki_api::StateDoc;
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Axis, Extra, Link, PartFan, Request, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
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

/// The idle fixture with the hotend on: All heaters off can be asked.
fn idle_hot() -> StateDoc {
    let mut d = fixture("idle");
    d.heaters[0].target = 200.0;
    d
}

struct Rig {
    g: Gui,
    clock: Clock,
    requests: Arc<Requests>,
    /// The question under test: what `reset` puts back (the file
    /// chosen, More's machine page).
    key: String,
}

/// The files served: the questions are about the first.
fn files() -> Vec<kiseki_api::FileInfo> {
    ["a.gcode", "b.gcode", "c.gcode"]
        .into_iter()
        .map(|n| kiseki_api::FileInfo {
            name: n.into(),
            size: 1000,
        })
        .collect()
}

/// Choose the first file, as a tap on its row does.
fn choose_first(g: &Gui) {
    let l = g.app().global::<ui::Lists>();
    l.invoke_pointer(0, 0, 20.0, 5.0, 200.0, 40.0, false);
    l.invoke_pointer(0, 2, 20.0, 5.0, 200.0, 40.0, false);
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
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        factors: Some((100.0, 100.0)),
        part_fan: Some(PartFan {
            name: "part".into(),
            rule: None,
        }),
        hotend: Some("hotend".into()),
        files: Some(files()),
        ..Default::default()
    }))));
    g.render().unwrap();
    Rig {
        g,
        clock,
        requests,
        key: String::new(),
    }
}

impl Rig {
    fn state(&mut self, doc: StateDoc) {
        self.g
            .message(UiMsg::Session(SessionUi::State(Box::new(doc))));
    }

    /// A tap (not drawn: Slint lays out what the touch needs itself).
    fn tap(&mut self, x: f32, y: f32) {
        self.g.dispatch(Input::Press { x, y });
        self.g.dispatch(Input::Release { x, y });
    }

    /// Let `ms` pass: Slint's timers run (nothing is drawn).
    fn wait(&mut self, ms: u64) {
        self.clock.sleep(Duration::from_millis(ms));
        slint::platform::update_timers_and_animations();
    }

    fn ask(&self) -> String {
        self.g.app().global::<ui::Ask>().get_key().to_string()
    }

    /// What was asked of the session since the last look; each answered
    /// (refused), so its slot is free for the next tap.
    fn sent(&mut self) -> Vec<Request> {
        let v = self.requests.drain();
        for (token, r) in &v {
            self.g.message(UiMsg::Session(SessionUi::Answered {
                slot: r.slot(),
                token: *token,
                ok: false,
            }));
        }
        v.into_iter().map(|(_, r)| r).collect()
    }

    /// Back to `screen` with no question, pad or sheet (only when a tap
    /// changed something).
    fn reset(&mut self, screen: i32) {
        let sent = !self.sent().is_empty();
        let app = self.g.app();
        let file = matches!(self.key.as_str(), "print" | "delete");
        let machine = matches!(self.key.as_str(), "reconnect" | "reload");
        let chosen = app.global::<ui::Chosen>().get_name().to_string();
        let page = app.global::<ui::More>().get_page();
        let changed = sent
            || app.get_screen() != screen
            || !self.ask().is_empty()
            || app.global::<ui::Pad>().get_open()
            || app.global::<ui::Sheet>().get_home() != 0
            || app.global::<ui::Sheet>().get_filament()
            || (file && chosen != "a.gcode")
            || (!file && !chosen.is_empty())
            || page != if machine { 2 } else { 0 };
        if !changed {
            return;
        }
        app.global::<ui::Ask>().invoke_no();
        app.global::<ui::Pad>().invoke_close();
        app.global::<ui::Chosen>().invoke_close();
        app.global::<ui::Sheet>().set_home(0);
        app.global::<ui::Sheet>().set_filament(false);
        app.global::<ui::More>()
            .set_page(if machine { 2 } else { 0 });
        app.set_screen(screen);
        if file {
            choose_first(&self.g);
        }
    }
}

/// The rectangle `(x0, y0, x1, y1)` of the control where `hits` says a
/// tap acts, within `(w, h)` from the top down to `bottom`: one point
/// found on a 20 px grid (every control that asks or answers is larger),
/// then each edge to half a pixel by halving (a control is a rectangle).
fn rect_of(
    r: &mut Rig,
    w: u32,
    bottom: f32,
    what: &str,
    hits: &mut dyn FnMut(&mut Rig, f32, f32) -> bool,
) -> (f32, f32, f32, f32) {
    let mut found = None;
    let mut y = 5.0;
    'scan: while y < bottom {
        let mut x = 5.0;
        while x < w as f32 {
            if hits(r, x, y) {
                found = Some((x, y));
                break 'scan;
            }
            x += 20.0;
        }
        y += 20.0;
    }
    let (px, py) = found.unwrap_or_else(|| panic!("{w}: {what} not found"));
    let mut edge =
        |r: &mut Rig, mut inside: f32, mut outside: f32, at: &dyn Fn(f32) -> (f32, f32)| {
            while (inside - outside).abs() > 0.5 {
                let mid = (inside + outside) / 2.0;
                let (x, y) = at(mid);
                if hits(r, x, y) {
                    inside = mid;
                } else {
                    outside = mid;
                }
            }
            inside
        };
    let x0 = edge(r, px, -0.5, &|x| (x, py));
    let x1 = edge(r, px, w as f32, &|x| (x, py));
    let cx = (x0 + x1) / 2.0;
    let y0 = edge(r, py, -0.5, &|y| (cx, y));
    let y1 = edge(r, py, bottom, &|y| (cx, y));
    (x0, y0, x1, y1)
}

/// The asking button of `key` on `screen`.
fn asking_rect(r: &mut Rig, screen: i32, key: &str, w: u32, h: u32) -> (f32, f32, f32, f32) {
    r.reset(screen);
    rect_of(r, w, h as f32, key, &mut |r, x, y| {
        r.tap(x, y);
        let yes = r.ask() == key;
        r.reset(screen);
        yes
    })
}

/// The points of a rectangle to tap: every 2 px along each edge (on the
/// edge, half a pixel inside), and every 8 px inside (16 px in a
/// rectangle wider than 400 px). The question's own rectangles
/// (Keep, the answer) are rectangles too: if Keep does not take the
/// whole of the asking button's place, what it leaves out reaches one
/// of the button's edges, where the 2 px rows find it.
fn grid((x0, y0, x1, y1): (f32, f32, f32, f32)) -> Vec<(f32, f32)> {
    let steps = |a: f32, b: f32, by: f32| {
        let mut v: Vec<f32> = (0..)
            .map(|i| a + by * i as f32)
            .take_while(|v| *v < b)
            .collect();
        v.push(b);
        v
    };
    let mut v = Vec::new();
    for y in [y0, y1] {
        v.extend(steps(x0, x1, 2.0).into_iter().map(|x| (x, y)));
    }
    for x in [x0, x1] {
        v.extend(steps(y0, y1, 2.0).into_iter().map(|y| (x, y)));
    }
    let inside = if x1 - x0 > 400.0 { 16.0 } else { 8.0 };
    for y in steps(y0, y1, inside) {
        v.extend(steps(x0, x1, inside).into_iter().map(|x| (x, y)));
    }
    v
}

/// What the screens show that a tap can change (the question apart).
#[derive(Debug, Clone, PartialEq)]
struct Looks {
    screen: i32,
    pad: bool,
    home: i32,
    filament: bool,
    step: i32,
    e_step: i32,
    notice: String,
    chosen: String,
    page: i32,
}

fn looks(r: &Rig) -> Looks {
    let app = r.g.app();
    let sheet = app.global::<ui::Sheet>();
    Looks {
        screen: app.get_screen(),
        pad: app.global::<ui::Pad>().get_open(),
        home: sheet.get_home(),
        filament: sheet.get_filament(),
        step: sheet.get_step(),
        e_step: sheet.get_e_step(),
        notice: app.global::<ui::Notice>().get_text().to_string(),
        chosen: app.global::<ui::Chosen>().get_name().to_string(),
        page: app.global::<ui::More>().get_page(),
    }
}

/// What a tap at `(x, y)` did, as a line (empty: nothing): what it
/// changed and what it sent. The question is said only if it was asked.
fn tapped(r: &mut Rig, x: f32, y: f32) -> String {
    let (before, ask) = (looks(r), r.ask());
    r.tap(x, y);
    let after = looks(r);
    let mut s = Vec::new();
    if after != before {
        s.push(format!("{after:?}"));
    }
    if r.ask() != ask && !r.ask().is_empty() {
        s.push(format!("asks {}", r.ask()));
    }
    let sent = r.sent();
    if !sent.is_empty() {
        s.push(format!("sent {sent:?}"));
    }
    s.join(", ")
}

/// What a tap at `(x, y)` does on `screen` with no question.
fn effect(r: &mut Rig, screen: i32, x: f32, y: f32) -> String {
    r.reset(screen);
    let e = tapped(r, x, y);
    r.reset(screen);
    e
}

/// The request the answer of `key` sends.
fn answer_of(key: &str) -> Request {
    match key {
        "cancel" => Request::Cancel,
        "all-off" => Request::AllOff,
        "print" => Request::Print("a.gcode".into()),
        "delete" => Request::Delete("a.gcode".into()),
        "reconnect" => Request::Reconnect,
        "reload" => Request::Reload,
        _ => Request::Recover,
    }
}

/// The fixture and screen where `key` is asked.
fn setup(w: u32, h: u32, key: &str) -> (Rig, i32) {
    let mut r = rig(w, h);
    let (doc, screen) = match key {
        "cancel" => (fixture("printing"), 0),
        "all-off" => (idle_hot(), 3),
        "print" | "delete" => (fixture("idle"), 1),
        "reconnect" | "reload" => (fixture("idle"), 5),
        _ => (fixture("halted"), 0),
    };
    r.key = key.into();
    r.state(doc);
    r.reset(screen);
    (r, screen)
}

/// The answer of `key` asked on `screen`, ready.
fn answer_rect(r: &mut Rig, screen: i32, key: &str, w: u32, h: u32) -> (f32, f32, f32, f32) {
    let want = answer_of(key);
    rect_of(r, w, h as f32, "the answer", &mut |r, x, y| {
        r.reset(screen);
        r.g.app().global::<ui::Ask>().invoke_arm(key.into());
        r.wait(600);
        r.tap(x, y);
        let hit = r.sent().contains(&want);
        r.reset(screen);
        hit
    })
}

/// Every point of the asking button of `key` tapped twice, 0.6 s apart:
/// asked, then withdrawn by Keep, nothing sent. Then every point of the
/// answer, tapped on the screen without the question, does nothing (on
/// each screen the question can be asked from). For the halt banner,
/// also: the answer is outside the near-miss zone and the stop's column.
fn double_taps(w: u32, h: u32, key: &str) {
    let (mut r, screen) = setup(w, h, key);
    let rect = asking_rect(&mut r, screen, key, w, h);
    let points = grid(rect);
    for &(x, y) in &points {
        r.tap(x, y);
        assert_eq!(r.ask(), key, "{w}x{h} {key}: ({x}, {y}) asked before");
        r.wait(600);
        assert!(r.g.app().global::<ui::Ask>().get_ready());
        r.tap(x, y);
        let sent = r.sent();
        assert!(
            sent.is_empty(),
            "{w}x{h} {key}: a second tap at ({x}, {y}) 0.6 s later sent {sent:?}"
        );
        assert_eq!(
            r.ask(),
            "",
            "{w}x{h} {key}: a second tap at ({x}, {y}) did not land on Keep"
        );
        r.reset(screen);
    }
    eprintln!(
        "{w}x{h} {key}: the asking button {rect:?}, {} points tapped twice",
        points.len()
    );
    // The halt banner is on every screen.
    let screens: &[i32] = if key == "recover" {
        &[0, 2, 3]
    } else {
        &[screen]
    };
    for &on in screens {
        r.reset(on);
        let answer = answer_rect(&mut r, on, key, w, h);
        let points = grid(answer);
        for &(x, y) in &points {
            let e = effect(&mut r, on, x, y);
            assert!(
                e.is_empty(),
                "{w}x{h} {key}: the answer {answer:?} covers ({x}, {y}), where a tap \
                 before the question did: {e}"
            );
        }
        eprintln!(
            "{w}x{h} {key}: screen {on}: the answer {answer:?}, {} points: no control there before",
            points.len()
        );
    }
    if key == "recover" {
        answer_away_from_the_stop(&mut r, w, h);
    }
}

/// No tap anywhere on the screen asks `key` (at a size whose layout has
/// no room for its button): there is nothing to answer.
fn never_asked(w: u32, h: u32, key: &str) {
    let (mut r, screen) = setup(w, h, key);
    let mut y = 1.0;
    while y < h as f32 {
        let mut x = 1.0;
        while x < w as f32 {
            r.tap(x, y);
            assert_ne!(r.ask(), key, "{w}x{h}: a tap at ({x}, {y}) asked {key}");
            r.reset(screen);
            x += 5.0;
        }
        y += 5.0;
    }
}

/// The halt banner's answer lies left of the stop's near-miss zone and
/// of the stop's column (`Stop.zone-x`, `stop-x`), or below the zone.
/// Under 220 px of width the whole banner is in the zone: there the
/// answer takes no touch while the stop's guard is on.
fn answer_away_from_the_stop(r: &mut Rig, w: u32, h: u32) {
    let app = r.g.app();
    let (zone_x, zone_y) = (
        app.global::<ui::Stop>().get_zone_x(),
        app.global::<ui::Stop>().get_zone_y(),
    );
    let stop_x = app.get_stop_x();
    r.reset(0);
    let rect = answer_rect(r, 0, "recover", w, (zone_y + 80.0).min(h as f32) as u32);
    eprintln!("{w}x{h}: Recover's answer {rect:?}, the zone from x {zone_x} to y {zone_y}");
    let away = rect.2 < zone_x.min(stop_x) || rect.1 >= zone_y;
    if w >= 220 {
        assert!(
            away,
            "{w}x{h}: the answer {rect:?} reaches the stop's zone (x from {zone_x}, \
             y to {zone_y}) or column (x from {stop_x})"
        );
        return;
    }
    r.g.message(UiMsg::Stop(StopUi::Guard(true)));
    for (x, y) in grid(rect) {
        r.reset(0);
        r.g.app().global::<ui::Ask>().invoke_arm("recover".into());
        r.wait(600);
        r.tap(x, y);
        assert!(
            r.sent().is_empty(),
            "{w}x{h}: the answer in the zone answered at ({x}, {y}) under the guard"
        );
    }
    r.g.message(UiMsg::Stop(StopUi::Guard(false)));
    r.reset(0);
}

/// One test per question and size.
macro_rules! sizes {
    ($($name:ident: $w:literal x $h:literal, $key:literal;)*) => {
        $(
            #[test]
            fn $name() {
                double_taps($w, $h, $key);
            }
        )*
    };
}

sizes! {
    cancel_800x480: 800 x 480, "cancel";
    cancel_1024x600: 1024 x 600, "cancel";
    cancel_640x400: 640 x 400, "cancel";
    cancel_480x272: 480 x 272, "cancel";
    cancel_320x240: 320 x 240, "cancel";
    cancel_480x320: 480 x 320, "cancel";
    cancel_240x320: 240 x 320, "cancel";
    cancel_320x480: 320 x 480, "cancel";
    cancel_1920x360: 1920 x 360, "cancel";
    all_off_800x480: 800 x 480, "all-off";
    all_off_1024x600: 1024 x 600, "all-off";
    all_off_640x400: 640 x 400, "all-off";
    all_off_480x272: 480 x 272, "all-off";
    all_off_320x240: 320 x 240, "all-off";
    all_off_480x320: 480 x 320, "all-off";
    all_off_240x320: 240 x 320, "all-off";
    all_off_320x480: 320 x 480, "all-off";
    all_off_1920x360: 1920 x 360, "all-off";
    recover_800x480: 800 x 480, "recover";
    recover_1024x600: 1024 x 600, "recover";
    recover_640x400: 640 x 400, "recover";
    recover_480x272: 480 x 272, "recover";
    recover_320x240: 320 x 240, "recover";
    recover_480x320: 480 x 320, "recover";
    recover_240x320: 240 x 320, "recover";
    recover_320x480: 320 x 480, "recover";
    recover_1920x360: 1920 x 360, "recover";
    recover_160x160: 160 x 160, "recover";
    print_800x480: 800 x 480, "print";
    print_1024x600: 1024 x 600, "print";
    print_640x400: 640 x 400, "print";
    print_480x272: 480 x 272, "print";
    print_320x240: 320 x 240, "print";
    print_480x320: 480 x 320, "print";
    print_240x320: 240 x 320, "print";
    print_320x480: 320 x 480, "print";
    print_1920x360: 1920 x 360, "print";
    print_160x160: 160 x 160, "print";
    delete_800x480: 800 x 480, "delete";
    delete_640x400: 640 x 400, "delete";
    delete_480x272: 480 x 272, "delete";
    delete_320x240: 320 x 240, "delete";
    delete_240x320: 240 x 320, "delete";
    delete_160x160: 160 x 160, "delete";
    delete_1920x360: 1920 x 360, "delete";
    reconnect_800x480: 800 x 480, "reconnect";
    reconnect_1024x600: 1024 x 600, "reconnect";
    reconnect_480x272: 480 x 272, "reconnect";
    reconnect_320x240: 320 x 240, "reconnect";
    reconnect_240x320: 240 x 320, "reconnect";
    reconnect_160x160: 160 x 160, "reconnect";
    reconnect_1920x360: 1920 x 360, "reconnect";
    reload_800x480: 800 x 480, "reload";
    reload_640x400: 640 x 400, "reload";
    reload_480x272: 480 x 272, "reload";
    reload_320x240: 320 x 240, "reload";
    reload_480x320: 480 x 320, "reload";
    reload_240x320: 240 x 320, "reload";
    reload_320x480: 320 x 480, "reload";
    reload_160x160: 160 x 160, "reload";
}

/// 160 x 160 has no room for the job row or All heaters off (its own
/// layout is still to come): neither question can be asked there.
#[test]
fn cancel_160x160_is_never_asked() {
    never_asked(160, 160, "cancel");
}

#[test]
fn all_off_160x160_is_never_asked() {
    never_asked(160, 160, "all-off");
}

/// A slip, then the tap aimed: a tap that lands on Cancel when it was
/// meant for its neighbour asks; the tap on Pause or Tune 0.8 s later
/// does what it did before the question (Pause pauses, Tune opens the
/// live tune, a disabled Objects nothing) and never cancels.
fn slip_then_aimed(w: u32, h: u32, slip: (f32, f32), aimed: &[(f32, f32, &str)]) {
    let mut r = rig(w, h);
    r.state(fixture("printing"));
    for &(x, y, what) in aimed {
        let before = effect(&mut r, 0, x, y);
        assert!(
            before.contains(what),
            "{w}x{h}: ({x}, {y}) is not {what:?} before the question: {before:?}"
        );
        r.tap(slip.0, slip.1);
        assert_eq!(
            r.ask(),
            "cancel",
            "{w}x{h}: the slip {slip:?} lands on Cancel"
        );
        r.wait(800);
        let with = tapped(&mut r, x, y);
        assert!(
            !with.contains("Cancel"),
            "{w}x{h}: Cancel asked, then a tap on {what:?} at ({x}, {y}): {with}"
        );
        assert_eq!(
            with, before,
            "{w}x{h}: a tap on {what:?} at ({x}, {y}) with the question open"
        );
        r.reset(0);
    }
}

#[test]
fn slip_then_aimed_320x240() {
    slip_then_aimed(
        320,
        240,
        (235.0, 210.0),
        &[(185.0, 210.0, "home: 1"), (97.0, 210.0, "Pause")],
    );
}

#[test]
fn slip_then_aimed_480x272() {
    slip_then_aimed(
        480,
        272,
        (340.0, 243.0),
        &[(250.0, 243.0, "home: 1"), (120.0, 243.0, "Pause")],
    );
}

#[test]
fn slip_then_aimed_240x320() {
    slip_then_aimed(
        240,
        320,
        (165.0, 243.0),
        &[(120.0, 243.0, "home: 1"), (43.0, 243.0, "Pause")],
    );
}

#[test]
fn slip_then_aimed_800x480() {
    slip_then_aimed(
        800,
        480,
        (380.0, 425.0),
        &[
            (330.0, 425.0, ""),
            (262.0, 425.0, "Pause"),
            (200.0, 425.0, "Pause"),
        ],
    );
}

/// The idle fixture homed at a position.
fn homed() -> StateDoc {
    let mut d = idle_hot();
    if let Some(m) = &mut d.machine {
        m.homed = [true; 3];
        m.position = [Some(150.0), Some(150.0), Some(25.0)];
    }
    d
}

/// A double tap (no time between the taps) anywhere on Heat, Home and
/// Move (a 10 px grid): whatever the first tap opens (a heater's pad, the live tune,
/// the presets, the filament page, a question), the second tap sends
/// nothing. The first tap's request (a jog) keeps its slot busy, so a
/// second tap on the same control sends nothing either.
fn double_tap_opens_but_never_sends(w: u32, h: u32, case: usize) {
    let mut r = rig(w, h);
    let cases = [
        (idle_hot(), 3),
        (fixture("printing"), 0),
        (idle_hot(), 0),
        (homed(), 2),
    ];
    for (doc, screen) in cases.into_iter().skip(case).take(1) {
        r.state(doc);
        r.reset(screen);
        let mut y = 2.0;
        while y < h as f32 {
            let mut x = 2.0;
            while x < w as f32 {
                r.tap(x, y);
                let first: Vec<_> = r.requests.drain();
                r.tap(x, y);
                let second: Vec<_> = r.requests.drain();
                assert!(
                    second.is_empty(),
                    "{w}x{h}: screen {screen}: a double tap at ({x}, {y}) sent {second:?} \
                     on its second tap (the first: {first:?})"
                );
                for (token, req) in first {
                    r.g.message(UiMsg::Session(SessionUi::Answered {
                        slot: req.slot(),
                        token,
                        ok: false,
                    }));
                }
                r.reset(screen);
                x += 10.0;
            }
            y += 10.0;
        }
    }
}

// One test per screen and size: Heat, Home printing, Home idle, Move.
macro_rules! double_taps {
    ($($name:ident: $w:expr, $h:expr, $case:expr;)*) => {
        $(
            #[test]
            fn $name() {
                double_tap_opens_but_never_sends($w, $h, $case);
            }
        )*
    };
}

double_taps! {
    double_tap_never_sends_heat_240x320: 240, 320, 0;
    double_tap_never_sends_home_printing_240x320: 240, 320, 1;
    double_tap_never_sends_home_idle_240x320: 240, 320, 2;
    double_tap_never_sends_move_240x320: 240, 320, 3;
    double_tap_never_sends_heat_320x240: 320, 240, 0;
    double_tap_never_sends_home_printing_320x240: 320, 240, 1;
    double_tap_never_sends_home_idle_320x240: 320, 240, 2;
    double_tap_never_sends_move_320x240: 320, 240, 3;
    double_tap_never_sends_heat_480x272: 480, 272, 0;
    double_tap_never_sends_home_printing_480x272: 480, 272, 1;
    double_tap_never_sends_home_idle_480x272: 480, 272, 2;
    double_tap_never_sends_move_480x272: 480, 272, 3;
}

/// The pad's presets, Off and Set take no touch until 500 ms after it
/// appeared, nor a touch that began before it appeared: a press held on
/// a heater's row while the pad opens, released 0.6 s later where a
/// preset now is, sends nothing. A tap there after 500 ms does.
#[test]
fn the_pad_waits_half_a_second_and_ignores_older_touches() {
    let mut r = rig(240, 320);
    r.state(idle_hot());
    r.reset(3);
    // The bed's row at 240 x 320 is where the pad's presets come.
    let (x, y) = (30.0, 104.0);
    r.g.dispatch(Input::Press { x, y });
    r.g.app()
        .global::<ui::Pad>()
        .invoke_open_heater("bed".into());
    r.g.render().unwrap();
    assert!(!r.g.app().global::<ui::Pad>().get_ready());
    // Before 500 ms, even from the callbacks: nothing.
    r.g.app().global::<ui::Pad>().invoke_preset(0);
    r.g.app().global::<ui::Pad>().invoke_zero();
    assert!(r.requests.drain().is_empty());
    r.wait(600);
    assert!(r.g.app().global::<ui::Pad>().get_ready());
    r.g.dispatch(Input::Release { x, y });
    assert!(r.requests.drain().is_empty(), "a touch begun before");
    r.tap(x, y);
    let sent: Vec<Request> = r.requests.drain().into_iter().map(|(_, r)| r).collect();
    assert_eq!(
        sent,
        vec![Request::SetTarget {
            heater: "bed".into(),
            target: 60.0
        }]
    );
}

/// A question is withdrawn by a stop sent or not sent, with nothing else
/// changing (the halt and its reason stay).
#[test]
fn a_stop_withdraws_a_question_by_itself() {
    let mut r = rig(800, 480);
    r.state(fixture("halted"));
    for m in [
        StopUi::Sent,
        StopUi::NotSent {
            why: "no connection".into(),
        },
    ] {
        r.g.app().global::<ui::Ask>().invoke_arm("recover".into());
        r.wait(600);
        assert_eq!(r.ask(), "recover");
        r.g.message(UiMsg::Stop(m.clone()));
        assert_eq!(r.ask(), "", "{m:?}");
        // Its answer does nothing now.
        r.g.app().global::<ui::Ask>().invoke_yes("recover".into());
        assert!(r.requests.drain().is_empty(), "{m:?}");
    }
}

/// Leaving the screen (a tap on the rail) withdraws its question.
#[test]
fn a_screen_change_withdraws_a_question() {
    let mut r = rig(800, 480);
    r.state(idle_hot());
    r.reset(3);
    r.g.app().global::<ui::Ask>().invoke_arm("all-off".into());
    r.wait(600);
    assert_eq!(r.ask(), "all-off");
    // The rail's Move (76 px wide, the third of six entries).
    r.tap(38.0, 64.0 + 4.0 + 2.0 * 70.0 + 30.0);
    assert_eq!(r.g.app().get_screen(), 2, "the tap was on Move");
    assert_eq!(r.ask(), "");
    r.g.app().global::<ui::Ask>().invoke_yes("all-off".into());
    assert!(r.requests.drain().is_empty());
}

/// Cancel is about one job, by its id: another job (even with the same
/// name, seen without the state in between), or no job, withdraws it.
#[test]
fn cancel_is_withdrawn_for_another_job() {
    let mut r = rig(800, 480);
    let job = fixture("printing");
    for next in ["another id", "no job"] {
        r.state(job.clone());
        r.g.app().global::<ui::Ask>().invoke_arm("cancel".into());
        r.wait(600);
        assert_eq!(r.ask(), "cancel");
        // The same job again: kept.
        r.state(job.clone());
        assert_eq!(r.ask(), "cancel");
        let mut d = job.clone();
        if next == "no job" {
            d.job = None;
        } else if let Some(j) = &mut d.job {
            j.id = Some("67bb08fa15084757-2".into());
        }
        r.state(d);
        assert_eq!(r.ask(), "", "{next}");
        r.g.app().global::<ui::Ask>().invoke_yes("cancel".into());
        assert!(r.requests.drain().is_empty(), "{next}");
    }
}

/// Recover is about one halt, by its reason (the daemon serves no
/// identity of a halt): another reason, seen without the state in
/// between, or the halt cleared, withdraws it.
#[test]
fn recover_is_withdrawn_for_another_halt() {
    let mut r = rig(800, 480);
    let halted = fixture("halted");
    for next in ["another reason", "cleared"] {
        r.state(halted.clone());
        r.g.app().global::<ui::Ask>().invoke_arm("recover".into());
        r.wait(600);
        assert_eq!(r.ask(), "recover");
        r.state(halted.clone());
        assert_eq!(r.ask(), "recover", "the same halt: kept");
        let d = if next == "cleared" {
            fixture("idle")
        } else {
            let mut d = halted.clone();
            if let Some(m) = &mut d.machine {
                m.reason = Some("heater hotend: thermal runaway".into());
            }
            d
        };
        r.state(d);
        assert_eq!(r.ask(), "", "{next}");
        r.g.app().global::<ui::Ask>().invoke_yes("recover".into());
        assert!(r.requests.drain().is_empty(), "{next}");
    }
}

/// A lost connection frees every slot (whatever answers were lost on the
/// way), an answer that comes later for a request of the old connection
/// changes nothing, and nothing is asked while the connection is down.
#[test]
fn a_lost_connection_frees_every_slot() {
    let mut r = rig(800, 480);
    r.state(fixture("printing"));
    let busy = |r: &Rig| {
        let b = r.g.app().global::<ui::Busy>();
        (b.get_offset(), b.get_job())
    };
    r.g.app().global::<ui::Actions>().invoke_z_adjust(1);
    r.g.app().global::<ui::Actions>().invoke_pause();
    let old = r.requests.drain();
    assert_eq!(old.len(), 2);
    assert_eq!(busy(&r), (true, true));
    r.g.message(UiMsg::Session(SessionUi::Link(Link::Lost {
        why: "reset".into(),
    })));
    assert_eq!(busy(&r), (false, false));
    // Down: nothing is asked.
    r.g.app().global::<ui::Actions>().invoke_z_adjust(1);
    assert!(r.requests.drain().is_empty(), "asked while down");
    r.g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    // A new request; then the old one's late answer: the new one still
    // holds its slot.
    r.g.app().global::<ui::Actions>().invoke_z_adjust(1);
    let new = r.requests.drain();
    assert_eq!(new.len(), 1);
    for (token, req) in &old {
        r.g.message(UiMsg::Session(SessionUi::Answered {
            slot: req.slot(),
            token: *token,
            ok: true,
        }));
    }
    assert_eq!(busy(&r), (true, false), "a stale answer freed the slot");
    r.g.message(UiMsg::Session(SessionUi::Answered {
        slot: new[0].1.slot(),
        token: new[0].0,
        ok: true,
    }));
    assert_eq!(busy(&r), (false, false));
}

/// The centre of the control on `screen` that sends what `want` accepts,
/// with `open` run before each tap to show its sheet or page (and its
/// 500 ms let pass).
fn centre_of(
    r: &mut Rig,
    w: u32,
    h: u32,
    screen: i32,
    open: &dyn Fn(&Rig),
    want: &dyn Fn(&Request) -> bool,
) -> (f32, f32) {
    let (x0, y0, x1, y1) = rect_of(r, w, h as f32, "the control", &mut |r, x, y| {
        r.reset(screen);
        open(r);
        r.wait(600);
        r.tap(x, y);
        let hit = r.sent().iter().any(want);
        r.reset(screen);
        hit
    });
    ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
}

fn speed_up(q: &Request) -> bool {
    matches!(
        q,
        Request::Factors {
            speed: Some(_),
            flow: None
        }
    )
}

fn extrude(q: &Request) -> bool {
    matches!(q, Request::Jog { axis: Axis::E, mm } if *mm > 0.0)
}

/// A sheet other than the presets waits too: the small live tune and
/// the small filament page take no tap for 500 ms after they appear,
/// then do.
#[test]
fn the_small_tune_and_filament_page_wait_half_a_second() {
    let mut r = rig(320, 240);
    r.state(fixture("printing"));
    let tune = |r: &Rig| {
        let s = r.g.app().global::<ui::Sheet>();
        s.set_home(1);
        s.invoke_opened();
    };
    let (x, y) = centre_of(&mut r, 320, 240, 0, &tune, &speed_up);
    r.reset(0);
    tune(&r);
    r.tap(x, y);
    assert!(r.sent().is_empty(), "the live tune: a tap at once");
    r.wait(600);
    r.tap(x, y);
    assert!(r.sent().iter().any(speed_up), "the live tune after 500 ms");

    r.state(homed());
    let page = |r: &Rig| {
        let s = r.g.app().global::<ui::Sheet>();
        s.set_filament(true);
        s.invoke_opened();
    };
    let (x, y) = centre_of(&mut r, 320, 240, 2, &page, &extrude);
    r.reset(2);
    page(&r);
    r.tap(x, y);
    assert!(r.sent().is_empty(), "the filament page: a tap at once");
    r.wait(600);
    r.tap(x, y);
    assert!(
        r.sent().iter().any(extrude),
        "the filament page after 500 ms"
    );
}

/// The medium layout's Z offset, factors and filament are on no sheet:
/// a sheet that just appeared (the presets) does not mute them, neither
/// in the view nor drawn.
#[test]
fn the_medium_tune_and_filament_do_not_wait_for_a_sheet() {
    let mut r = rig(800, 480);
    r.state(fixture("printing"));
    r.reset(0);
    let opened = |r: &Rig| r.g.app().global::<ui::Sheet>().invoke_opened();
    opened(&r);
    let a = r.g.app().global::<ui::Actions>();
    a.invoke_z_adjust(1);
    a.invoke_tune(0, 1);
    let sent = r.sent();
    assert!(
        sent.iter().any(|q| matches!(q, Request::ZAdjust(_))) && sent.iter().any(speed_up),
        "{sent:?}"
    );

    r.state(homed());
    let (x, y) = centre_of(&mut r, 800, 480, 2, &|_| (), &extrude);
    r.reset(2);
    opened(&r);
    r.tap(x, y);
    assert!(
        r.sent().iter().any(extrude),
        "Extrude at once after a sheet"
    );
}

/// A rig whose macros ask (`confirm macros=#true`, and Home's one
/// button with `ask=#true`), the daemon's macros listed.
fn macro_rig(w: u32, h: u32) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let requests = Requests::new(&clock);
    let mut c = kiseki_gui::defaults::Choices::default();
    c.confirm.macros = true;
    c.home_macros = vec![kiseki_gui::defaults::HomeMacro {
        name: "LOAD_FILAMENT".into(),
        label: "Load".into(),
        ask: true,
    }];
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        Some(requests.clone()),
        None,
        c,
        Vec::new(),
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    let mac = |n: &str| kiseki_api::MacroInfo {
        name: n.into(),
        description: String::new(),
        visible: true,
        group: None,
        params: vec![],
        plugin: None,
    };
    g.message(UiMsg::Session(SessionUi::Macros(vec![
        mac("LOAD_FILAMENT"),
        mac("PURGE"),
    ])));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.render().unwrap();
    Rig {
        g,
        clock,
        requests,
        key: "macro".into(),
    }
}

/// Home (`home`) or More's macro page, with nothing open, 600 ms after
/// it appeared.
fn macro_show(r: &mut Rig, home: bool) {
    r.sent();
    let app = r.g.app();
    app.global::<ui::Ask>().invoke_no();
    app.global::<ui::Pad>().invoke_close();
    app.global::<ui::Chosen>().invoke_close();
    app.global::<ui::Sheet>().set_home(0);
    app.global::<ui::Sheet>().set_filament(false);
    app.set_screen(if home { 0 } else { 5 });
    app.global::<ui::More>().set_page(if home { 0 } else { 1 });
    app.global::<ui::Sheet>().invoke_opened();
    r.g.render().unwrap();
    r.wait(600);
}

/// The macro questions as the others: every point of the macro's row
/// (More) or button (Home) tapped twice 0.6 s apart asks, then lands on
/// Keep, and sends nothing; every point of the answer, tapped before
/// the question, does nothing.
fn macro_double_taps(w: u32, h: u32, home: bool) {
    let mut r = macro_rig(w, h);
    macro_show(&mut r, home);
    let rect = rect_of(&mut r, w, h as f32, "the macro", &mut |r, x, y| {
        r.tap(x, y);
        let yes = r.ask() == "macro" && r.g.app().global::<ui::Ask>().get_text().contains("LOAD");
        macro_show(r, home);
        yes
    });
    let points = grid(rect);
    for &(x, y) in &points {
        r.tap(x, y);
        assert_eq!(r.ask(), "macro", "{w}x{h}: ({x}, {y}) asked before");
        r.wait(600);
        r.tap(x, y);
        let sent = r.sent();
        assert!(
            sent.is_empty(),
            "{w}x{h}: a second tap at ({x}, {y}) sent {sent:?}"
        );
        assert_eq!(
            r.ask(),
            "",
            "{w}x{h}: a second tap at ({x}, {y}) did not land on Keep"
        );
        macro_show(&mut r, home);
    }
    let (cx, cy) = ((rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    let want = Request::Macro("LOAD_FILAMENT".into());
    let answer = rect_of(&mut r, w, h as f32, "the answer", &mut |r, x, y| {
        r.tap(cx, cy);
        r.wait(600);
        r.tap(x, y);
        let hit = r.sent().contains(&want);
        macro_show(r, home);
        hit
    });
    for (x, y) in grid(answer) {
        macro_show(&mut r, home);
        let e = tapped(&mut r, x, y);
        assert!(
            e.is_empty(),
            "{w}x{h}: the answer {answer:?} covers ({x}, {y}), where a tap before the question did: {e}"
        );
    }
    eprintln!("{w}x{h} macro (home: {home}): the asking {rect:?}, the answer {answer:?}");
}

macro_rules! macro_sizes {
    ($($name:ident: $w:literal x $h:literal, $home:literal;)*) => {
        $(
            #[test]
            fn $name() {
                macro_double_taps($w, $h, $home);
            }
        )*
    };
}

macro_sizes! {
    macro_800x480: 800 x 480, false;
    macro_1024x600: 1024 x 600, false;
    macro_640x400: 640 x 400, false;
    macro_480x272: 480 x 272, false;
    macro_320x240: 320 x 240, false;
    macro_480x320: 480 x 320, false;
    macro_240x320: 240 x 320, false;
    macro_320x480: 320 x 480, false;
    macro_1920x360: 1920 x 360, false;
    macro_160x160: 160 x 160, false;
    home_macro_800x480: 800 x 480, true;
    home_macro_1024x600: 1024 x 600, true;
    home_macro_640x400: 640 x 400, true;
}
