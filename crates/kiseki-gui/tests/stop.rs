// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The stop is never covered (proposal section 8): at every size of the
//! medium and small classes, on every screen, with the halt banner and
//! every kind of line under the top bar, armed or not, the stop's
//! rectangle is drawn the same. The rectangle the touch thread is handed
//! (by the screens, before the first frame) is checked against the drawn
//! pixels: the stop's colour fills it to its edges and stops there, and
//! a touch at the corners of the red found in the frame arms the stop
//! while one just outside that red is handed on. Also: what arming
//! redraws. One size per test (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;

use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::taps::{Area, StopTaps, Tap};
use kiseki_gui::touch::{ToTouch, Touches};
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::ComponentHandle as _;

fn gui(w: u32, h: u32) -> Gui {
    let clock = kiseki_time::World::new(1);
    let g = Gui::new(
        clock,
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    printing(&g);
    g
}

fn printing(g: &Gui) {
    g.app().global::<ui::Session>().set_link(ui::LinkState::Up);
    let doc = model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../kiseki-tui/tests/fixtures/printing.json"),
    )
    .unwrap();
    model::apply(&doc, &g.app().global::<ui::Printer>());
}

fn area(g: &Gui) -> Area {
    let a = g.app();
    Area {
        x: a.get_stop_x(),
        y: a.get_stop_y(),
        w: a.get_stop_w(),
        h: a.get_stop_h(),
    }
}

/// The pixels of `a` in the frame.
fn pixels(g: &mut Gui, a: Area) -> Vec<(u8, u8, u8)> {
    let _ = g.render().unwrap();
    let f = g.frame();
    let mut v = Vec::new();
    for y in a.y as u32..(a.y + a.h) as u32 {
        for x in a.x as u32..(a.x + a.w) as u32 {
            v.push(f.rgb(x, y));
        }
    }
    v
}

const ESTOP: (u8, u8, u8) = (0xd1, 0x34, 0x38);

fn overlays(g: &Gui, n: usize) {
    let app = g.app();
    let h = app.global::<ui::Halt>();
    let l = app.global::<ui::Notice>();
    h.set_shown(n & 1 != 0);
    h.set_title("Halted: emergency stop".into());
    h.set_detail("Heaters and motors are off.".into());
    l.set_kind(match (n >> 1) & 3 {
        0 => ui::NoticeKind::None,
        1 => ui::NoticeKind::Fault,
        _ => ui::NoticeKind::Warn,
    });
    l.set_text("Emergency stop NOT sent. The printer was NOT stopped.".into());
    l.set_detail("no connection to the daemon".into());
    l.set_closable((n >> 1) & 3 != 3);
    app.global::<ui::Ink>().set_stale(n & 8 != 0);
}

/// The rectangle the touch thread is handed by the screens: at once
/// when they are made, before any frame is drawn.
fn handed(g: &mut Gui) -> Area {
    let touches = Touches::new(&kiseki_time::World::new(3));
    g.set_shell(Box::new(View::new(g.app(), None, Some(touches.clone()))));
    let areas: Vec<Area> = touches
        .drain()
        .into_iter()
        .filter_map(|e| match e {
            ToTouch::Area(a) => Some(a),
            _ => None,
        })
        .collect();
    assert_eq!(areas.len(), 1, "handed once, before the first frame");
    // The view starts by waiting for the daemon; draw the job again.
    printing(g);
    areas[0]
}

/// The box of the stop's colour in the frame drawn, scanning outwards
/// along a row and a column 8 pixels in from the top left of `a` (past
/// the rounded corner, clear of the label): `(x0, y0, x1, y1)` and the
/// row and column scanned.
fn red_box(g: &Gui, a: Area) -> (u32, u32, u32, u32, u32, u32) {
    let f = g.frame();
    let (cx, cy) = (a.x as u32 + 8, a.y as u32 + 8);
    let red = |x: u32, y: u32| f.rgb(x, y) == ESTOP;
    let mut x0 = cx;
    while x0 > 0 && red(x0 - 1, cy) {
        x0 -= 1;
    }
    let mut x1 = cx;
    while x1 + 1 < f.width() && red(x1 + 1, cy) {
        x1 += 1;
    }
    let mut y0 = cy;
    while y0 > 0 && red(cx, y0 - 1) {
        y0 -= 1;
    }
    let mut y1 = cy;
    while y1 + 1 < f.height() && red(cx, y1 + 1) {
        y1 += 1;
    }
    (x0, y0, x1, y1, cx, cy)
}

fn never_covered(w: u32, h: u32) {
    let mut g = gui(w, h);
    let a = handed(&mut g);
    assert_eq!(a, area(&g), "the touch thread's rectangle is the window's");
    assert!(a.w >= 80.0 && a.h >= 40.0, "{a:?}");
    assert!(a.x + a.w <= w as f32 && a.y >= 0.0, "{a:?}");
    for armed in [false, true] {
        g.app().global::<ui::Stop>().set_armed(armed);
        g.app().set_screen(0);
        overlays(&g, 0);
        let want = pixels(&mut g, a);
        if !armed {
            // The stop's fill reaches every edge of the rectangle (all
            // but its rounded corners): the two outer rows and columns.
            let (aw, ah) = (a.w as usize, a.h as usize);
            let at = |x: usize, y: usize| want[y * aw + x];
            for x in 8..aw - 8 {
                for y in [0, 1, ah - 2, ah - 1] {
                    assert_eq!(at(x, y), ESTOP, "{w}x{h}: ({x}, {y}) of the stop");
                }
            }
            for y in 8..ah - 8 {
                for x in [0, 1, aw - 2, aw - 1] {
                    assert_eq!(at(x, y), ESTOP, "{w}x{h}: ({x}, {y}) of the stop");
                }
            }
            // Just outside the rectangle is not the stop's colour.
            let f = g.frame();
            assert_ne!(f.rgb(a.x as u32 - 1, (a.y + a.h / 2.0) as u32), ESTOP);
            assert_ne!(f.rgb(a.x as u32 + 4, (a.y + a.h) as u32), ESTOP);
        }
        for screen in 0..6 {
            for n in 0..16 {
                g.app().set_screen(screen);
                overlays(&g, n);
                assert_eq!(area(&g), a, "the stop moved");
                let got = pixels(&mut g, a);
                let differ = got.iter().zip(&want).filter(|(x, y)| x != y).count();
                assert_eq!(
                    differ, 0,
                    "{w}x{h}: screen {screen}, overlays {n}, armed {armed}: \
                     {differ} pixels of the stop differ"
                );
            }
        }
    }
    // The touch thread's rectangle against the red drawn: a touch at
    // each corner of the red (the middle row and column, outside the
    // rounded corners) is the stop's; one a pixel outside the red is not.
    g.app().global::<ui::Stop>().set_armed(false);
    g.app().set_screen(0);
    overlays(&g, 0);
    let _ = g.render().unwrap();
    let (x0, y0, x1, y1, cx, cy) = red_box(&g, a);
    let (cx, cy) = (cx as f32, cy as f32);
    assert!(
        x1 - x0 >= 79 && y1 - y0 >= 39,
        "the red found: {x0}..{x1} x {y0}..{y1}"
    );
    let t = kiseki_time::World::new(2).now();
    let inside = [
        (x0 as f32, cy),
        (x1 as f32 + 0.5, cy),
        (cx, y0 as f32),
        (cx, y1 as f32 + 0.5),
        (a.x + a.w / 2.0, a.y + a.h / 2.0),
    ];
    for (x, y) in inside {
        let mut s = StopTaps::new();
        s.set_area(a);
        assert_eq!(s.touch(Input::Press { x, y }, t), vec![], "({x}, {y})");
        let v = s.touch(Input::Release { x, y }, t);
        assert!(matches!(v[..], [Tap::Armed { .. }]), "({x}, {y}): {v:?}");
    }
    let outside = [
        (x0 as f32 - 1.0, cy),
        (x1 as f32 + 1.0, cy),
        (cx, y0 as f32 - 1.0),
        (cx, y1 as f32 + 1.0),
    ];
    for (x, y) in outside {
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            continue;
        }
        let mut s = StopTaps::new();
        s.set_area(a);
        assert_eq!(
            s.touch(Input::Press { x, y }, t),
            vec![Tap::Forward(Input::Press { x, y })],
            "({x}, {y}) is outside the red but the stop's"
        );
    }
}

#[test]
fn never_covered_800x480() {
    never_covered(800, 480);
}

#[test]
fn never_covered_1024x600() {
    never_covered(1024, 600);
}

#[test]
fn never_covered_480x272() {
    never_covered(480, 272);
}

#[test]
fn never_covered_320x240() {
    never_covered(320, 240);
}

#[test]
fn never_covered_480x320() {
    never_covered(480, 320);
}

#[test]
fn never_covered_240x320() {
    never_covered(240, 320);
}

#[test]
fn never_covered_320x480() {
    never_covered(320, 480);
}

/// Two taps stop before the screens have drawn anything: the touch
/// thread is handed the stop's place when the screens are made, from the
/// layout alone.
#[test]
fn the_stop_works_before_the_first_frame() {
    let mut g = gui(480, 272);
    let a = handed(&mut g);
    assert_eq!(g.stats().frames, 0, "nothing drawn yet");
    let t = kiseki_time::World::new(2).now();
    let (x, y) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
    let mut s = StopTaps::new();
    s.set_area(a);
    s.touch(Input::Press { x, y }, t);
    s.touch(Input::Release { x, y }, t);
    s.touch(Input::Press { x, y }, t);
    let v = s.touch(Input::Release { x, y }, t);
    assert!(matches!(v[..], [Tap::Fire { .. }]), "{v:?}");
}

/// Arming redraws the stop and nothing else; disarming the same.
#[test]
fn arming_redraws_only_the_stop() {
    let mut g = gui(800, 480);
    let a = area(&g);
    let _ = g.render().unwrap();
    assert_eq!(g.render().unwrap(), None);
    for armed in [true, false] {
        g.app().global::<ui::Stop>().set_armed(armed);
        let d = g.render().unwrap().expect("a frame");
        for r in &d.rects {
            assert!(
                r.x as f32 >= a.x - 1.0
                    && r.y as f32 >= a.y - 1.0
                    && (r.x + r.w) as f32 <= a.x + a.w + 1.0
                    && (r.y + r.h) as f32 <= a.y + a.h + 1.0,
                "armed {armed}: {r:?} outside the stop {a:?}"
            );
        }
        eprintln!(
            "arming {armed}: {} pixels redrawn ({} rects)",
            d.pixels(),
            d.rects.len()
        );
    }
}
