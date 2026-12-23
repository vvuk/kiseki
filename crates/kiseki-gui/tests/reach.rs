// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! No screen is a dead end: at each size class and with each `rail`
//! setting, every screen, page, sheet, pad and question reachable from
//! Home by taps has a way back to Home by taps. Found by exploring: from
//! Home, a tap on every point of a grid (not on the stop); each tap that
//! changes what is shown is a new place, explored the same way (reached
//! again from Home by its taps). Then each place must reach Home over
//! the taps found. One size and setting per test (one Slint platform per
//! process). On a landscape display "left" is the default rail, on a
//! small portrait one "bottom": each class is tried with its default,
//! the other rail and none.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::layout;
use kiseki_gui::msg::{Extra, Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::ComponentHandle as _;

/// What is shown: the screen, Home's sheet, Move's filament page, More's
/// page, Calibrate's page and step, the pad, the file chosen, the question.
type Place = (i32, i32, bool, i32, i32, bool, bool, String);

fn place(g: &Gui) -> Place {
    let a = g.app();
    let screen = a.get_screen();
    (
        screen,
        a.global::<ui::Sheet>().get_home(),
        a.global::<ui::Sheet>().get_filament(),
        if screen == 5 {
            a.global::<ui::More>().get_page()
        } else {
            0
        },
        if screen == 4 {
            // The heaters' steps are places too.
            let c = a.global::<ui::Calib>();
            c.get_page() + 100 * c.get_heat_step()
        } else {
            0
        },
        a.global::<ui::Pad>().get_open(),
        a.global::<ui::Chosen>().get_shown(),
        a.global::<ui::Ask>().get_key().to_string(),
    )
}

fn home(p: &Place) -> bool {
    p.0 == 0 && p.1 == 0 && !p.5 && !p.6
}

struct Rig {
    g: Gui,
    clock: kiseki_time::Clock,
    points: Vec<(f32, f32)>,
}

impl Rig {
    fn wait(&mut self) {
        self.clock.sleep(Duration::from_millis(600));
        slint::platform::update_timers_and_animations();
        self.g.render().unwrap();
    }

    /// A tap; drawn only when it changed the place (the view's own
    /// work on entering a screen runs after a frame).
    fn tap(&mut self, (x, y): (f32, f32)) {
        let before = place(&self.g);
        self.g.dispatch(Input::Press { x, y });
        self.g.dispatch(Input::Release { x, y });
        self.clock.sleep(Duration::from_millis(600));
        slint::platform::update_timers_and_animations();
        if place(&self.g) != before {
            self.g.render().unwrap();
            // A page entered by that frame waits its 500 ms.
            self.wait();
        }
    }

    /// Back to Home as at the start, then the taps of `path`.
    fn go(&mut self, path: &[(f32, f32)]) -> Place {
        let a = self.g.app();
        // As the rail does (`Leave.all` in ui/model.slint).
        if a.global::<ui::Pad>().get_open() {
            a.global::<ui::Pad>().invoke_close();
        }
        a.global::<ui::Ask>().invoke_no();
        if a.global::<ui::Chosen>().get_shown() {
            a.global::<ui::Chosen>().invoke_close();
        }
        let sh = a.global::<ui::Sheet>();
        sh.set_home(0);
        sh.set_filament(false);
        sh.set_step(1);
        sh.set_e_step(1);
        a.global::<ui::More>().set_page(0);
        // Calibrate opens where it was left, on the step and axis it was:
        // as at the first time.
        let c = a.global::<ui::Calib>();
        c.set_page(4);
        c.invoke_opened();
        if c.get_heat_step() > 1 {
            self.wait();
            self.g.app().global::<ui::Calib>().invoke_go(0);
        }
        let a = self.g.app();
        a.global::<ui::Calib>().invoke_choose_axis(0);
        a.global::<ui::Calib>()
            .set_page(if a.get_medium() { 4 } else { -1 });
        a.set_screen(0);
        self.wait();
        for &p in path {
            self.tap(p);
        }
        place(&self.g)
    }
}

fn rig(w: u32, h: u32, settings: &str) -> Rig {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let (set, diags) = kiseki_gui::settings::parse(Path::new("/x/gui.kdl"), settings);
    assert!(diags.is_empty(), "{settings:?}: {diags:?}");
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        set.choices,
        vec![],
    )));
    let doc = model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../kiseki-tui/tests/fixtures/idle.json"),
    )
    .unwrap();
    for m in [
        UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })),
        UiMsg::Session(SessionUi::Extra(Box::new(Extra {
            limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
            hotend: Some("hotend".into()),
            ..Default::default()
        }))),
        UiMsg::Session(SessionUi::State(Box::new(doc))),
    ] {
        g.message(m);
    }
    g.render().unwrap();
    let (sx, sy, sw, sh) = layout::stop_rect(w, h);
    // A grid of points, none on the stop or within 4 px of it: 32 px
    // apart on the small and glance layouts, 48 on the others (every
    // control that leads anywhere is larger).
    let step = match layout::class(w, h) {
        layout::Class::Small | layout::Class::Glance => 32.0,
        _ => 48.0,
    };
    let mut points = Vec::new();
    let mut y = step / 2.0;
    while y < h as f32 {
        let mut x = step / 2.0;
        while x < w as f32 {
            let near = x > sx - 4.0 && x < sx + sw + 4.0 && y > sy - 4.0 && y < sy + sh + 4.0;
            if !near {
                points.push((x, y));
            }
            x += step;
        }
        y += step;
    }
    Rig { g, clock, points }
}

/// Explore from Home; every place found must lead back to Home.
fn no_dead_end(w: u32, h: u32, settings: &str) {
    let mut r = rig(w, h, settings);
    let start = r.go(&[]);
    assert!(home(&start), "{w}x{h}: does not start on Home: {start:?}");
    let mut paths: HashMap<Place, Vec<(f32, f32)>> = HashMap::from([(start.clone(), vec![])]);
    let mut edges: HashMap<Place, HashSet<Place>> = HashMap::new();
    let mut queue = VecDeque::from([start.clone()]);
    while let Some(from) = queue.pop_front() {
        let path = paths[&from].clone();
        let here = r.go(&path);
        assert_eq!(
            here, from,
            "{w}x{h}: the taps {path:?} do not lead to {from:?} again"
        );
        for i in 0..r.points.len() {
            let p = r.points[i];
            r.tap(p);
            let to = place(&r.g);
            if to != from {
                edges.entry(from.clone()).or_default().insert(to.clone());
                if !paths.contains_key(&to) {
                    let mut np = path.clone();
                    np.push(p);
                    paths.insert(to.clone(), np);
                    queue.push_back(to.clone());
                }
                r.go(&path);
            }
        }
        assert!(paths.len() < 200, "{w}x{h}: more places than expected");
    }
    // Which places reach Home: Home's own, then each with an edge to one.
    let mut back: HashSet<Place> = paths.keys().filter(|p| home(p)).cloned().collect();
    loop {
        let more: Vec<Place> = edges
            .iter()
            .filter(|(f, to)| !back.contains(*f) && to.iter().any(|t| back.contains(t)))
            .map(|(f, _)| f.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        back.extend(more);
    }
    let stuck: Vec<_> = paths
        .iter()
        .filter(|(p, _)| !back.contains(*p))
        .map(|(p, path)| format!("{p:?} (reached by {path:?})"))
        .collect();
    assert!(
        stuck.is_empty(),
        "{w}x{h} {settings:?}: no way back to Home from {stuck:#?}"
    );
    let screens: HashSet<i32> = paths.keys().map(|p| p.0).collect();
    eprintln!(
        "{w}x{h} {settings:?}: {} places, screens {screens:?}, every one leads to Home",
        paths.len()
    );
}

macro_rules! cases {
    ($($name:ident: $w:literal x $h:literal, $class:literal, $rail:literal;)*) => {
        $(
            #[test]
            fn $name() {
                let s = if $rail.is_empty() {
                    String::new()
                } else {
                    format!("layout \"{}\" {{\n rail \"{}\"\n}}\n", $class, $rail)
                };
                no_dead_end($w, $h, &s);
            }
        )*
    };
}

cases! {
    medium_default: 800 x 480, "medium", "";
    medium_bottom: 800 x 480, "medium", "bottom";
    medium_none: 800 x 480, "medium", "none";
    large_default: 1024 x 600, "large", "";
    large_bottom: 1024 x 600, "large", "bottom";
    large_none: 1024 x 600, "large", "none";
    small_default: 480 x 272, "small", "";
    small_bottom: 480 x 272, "small", "bottom";
    small_none: 480 x 272, "small", "none";
    small_320_none: 320 x 240, "small", "none";
    portrait_default: 272 x 480, "small", "";
    portrait_left: 272 x 480, "small", "left";
    portrait_none: 240 x 320, "small", "none";
    strip_default: 1280 x 400, "strip", "";
    strip_bottom: 1280 x 400, "strip", "bottom";
    strip_none: 1280 x 400, "strip", "none";
    glance: 160 x 160, "glance", "";
}
