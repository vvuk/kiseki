// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The stop is never covered: at every size of the
//! medium and small classes, on every screen, with the halt banner and
//! every kind of line under the top bar, armed or not, the stop's
//! rectangle is drawn the same. The rectangle the touch thread is handed
//! (by the screens, before the first frame) is checked against the drawn
//! pixels: the stop's colour fills it to its edges and stops there, and
//! a touch at the corners of the red found in the frame arms the stop
//! while one just outside that red is handed on. Also: what arming
//! redraws. Every sheet and question (the number pad of a heater and of
//! a factor, the live tune, the presets, the filament page, each
//! question) is drawn over every screen with every banner and line.
//! Under the guard, a tap anywhere in the stop's near-miss zone sends
//! nothing, on every screen, sheet and question, with each question's
//! answer ready. One size per test (one Slint platform per process).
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
    model::apply(&doc, Some("hotend"), &g.app().global::<ui::Printer>());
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

/// A pixel of the stop's own anti-aliased edges: a blend of its red and
/// white (the icon, the label, the armed outline). Slint's partial
/// redraw can blend such an edge twice when the boxes of a redrawn
/// region overlap the stop (a new screen's items dirty the top bar), so
/// it may differ between two frames; a pixel of anything drawn over the
/// stop is no such blend.
fn edge(p: (u8, u8, u8)) -> bool {
    let (r, g, b) = p;
    p != ESTOP && p != (255, 255, 255) && r >= 0xd0 && g.abs_diff(b) <= 6 && g >= 0x30
}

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
    l.set_text("Couldn't send emergency stop: printer NOT stopped.".into());
    l.set_detail("no connection to the daemon".into());
    l.set_closable((n >> 1) & 3 != 3);
    app.global::<ui::Ink>().set_stale(n & 8 != 0);
}

/// The sheets and questions: 0 none, then one each: the pads, the
/// tune, the presets, the three questions of slice 2, the filament page;
/// a file chosen with More's machine page, the file and machine
/// questions with More's other pages, and More's menu; then Calibrate's
/// pages, each with its question, an operation running with Abort, the
/// eddy session's lowering step, and the small layout's menu.
const SHEETS: usize = 22;

/// What the lists show (the file list and its choice are the view's).
fn lists(g: &mut Gui) {
    use kiseki_gui::msg::{Extra, SessionUi, UiMsg};
    let files = [
        "a.gcode", "b.gcode", "c.gcode", "d.gcode", "e.gcode", "f.gcode",
    ]
    .into_iter()
    .map(|n| kiseki_api::FileInfo {
        name: n.into(),
        size: 4321,
    })
    .collect();
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(Extra {
        files: Some(files),
        ..Default::default()
    }))));
    let row = |n: &str| ui::RowView {
        name: n.into(),
        detail: "a line".into(),
        enabled: true,
    };
    let rows = slint::ModelRc::new(slint::VecModel::from(
        (0..12)
            .map(|i| row(&format!("ROW_{i}")))
            .collect::<Vec<_>>(),
    ));
    let l = g.app().global::<ui::Lists>();
    l.set_macros(rows.clone());
    l.set_events(rows.clone());
    l.set_problems(rows);
}

/// Choose the first file (the view's state, as a tap does), or show one
/// chosen when the view has no files.
fn choose(g: &Gui) {
    let l = g.app().global::<ui::Lists>();
    l.invoke_pointer(0, 0, 20.0, 5.0, 200.0, 40.0, false);
    l.invoke_pointer(0, 2, 20.0, 5.0, 200.0, 40.0, false);
    let c = g.app().global::<ui::Chosen>();
    if !c.get_shown() {
        c.set_shown(true);
        c.set_name("a.gcode".into());
        c.set_size("4.3 kB".into());
    }
}

fn sheet(g: &Gui, k: usize) {
    let app = g.app();
    let (pad, sh, ask) = (
        app.global::<ui::Pad>(),
        app.global::<ui::Sheet>(),
        app.global::<ui::Ask>(),
    );
    pad.invoke_close();
    ask.invoke_no();
    app.global::<ui::Chosen>().invoke_close();
    sh.set_home(0);
    sh.set_filament(false);
    let more = app.global::<ui::More>();
    more.set_page(0);
    let cal = app.global::<ui::Calib>();
    cal.set_page(0);
    cal.set_running("".into());
    cal.set_step(0);
    if (15..SHEETS).contains(&k) {
        calibrate(g, k);
        return;
    }
    if k >= 9 && k != 14 {
        choose(g);
    }
    match k {
        1 => pad.invoke_open_heater("hotend".into()),
        2 => pad.invoke_open_tune(0),
        3 => sh.set_home(1),
        4 => sh.set_home(2),
        5 => ask.invoke_arm("cancel".into()),
        6 => ask.invoke_arm("all-off".into()),
        7 => ask.invoke_arm("recover".into()),
        8 => sh.set_filament(true),
        9 => more.set_page(2),
        10 => {
            more.set_page(1);
            ask.invoke_arm("print".into());
        }
        11 => {
            more.set_page(3);
            ask.invoke_arm("delete".into());
        }
        12 => {
            more.set_page(2);
            ask.invoke_arm("reconnect".into());
        }
        13 => {
            more.set_page(4);
            ask.invoke_arm("reload".into());
        }
        _ => {}
    }
    // A question the view does not ask in this state (Recover while
    // printing, Cancel without a job) is drawn as it would be: every
    // question over every screen.
    if ((5..=7).contains(&k) || (10..=13).contains(&k)) && ask.get_key().is_empty() {
        let (key, text) = match k {
            5 => ("cancel", "Cancel cube.gcode?"),
            6 => ("all-off", "Turn every heater off?"),
            10 => ("print", "Print a.gcode?"),
            11 => ("delete", "Delete a.gcode?"),
            12 => ("reconnect", "Reconnect the devices?"),
            13 => ("reload", "Reload the config from its file?"),
            _ => ("recover", "Clear the halt? Home again after."),
        };
        ask.set_key(key.into());
        ask.set_text(text.into());
        ask.set_ready(true);
    }
}

/// Calibrate's sheets (15 to 21): each page with a question drawn over
/// it, an operation running (Abort in the row), the eddy session's step
/// 3 with its Z keys, the small layout's menu; a mesh in the grid.
fn calibrate(g: &Gui, k: usize) {
    let app = g.app();
    let (cal, ask) = (app.global::<ui::Calib>(), app.global::<ui::Ask>());
    let cells: Vec<ui::MeshCell> = (0..25)
        .map(|i| ui::MeshCell {
            text: format!("+0.{i:02}").into(),
            color: slint::Color::from_rgb_u8(0xa3, 0xcf, 0x4f),
        })
        .collect();
    cal.set_cols(5);
    cal.set_rows(5);
    cal.set_cells(slint::ModelRc::new(slint::VecModel::from(cells)));
    let (page, key, text) = match k {
        15 => (
            0,
            "mesh",
            "Measure the mesh? The probe moves over the whole bed.",
        ),
        16 => (
            1,
            "level",
            "Level Z? The Z motors move apart, then Z homes.",
        ),
        17 => (
            2,
            "eddy-accept",
            "Accept? Z sweeps, then the calibration is written.",
        ),
        18 => (
            3,
            "apply-x",
            "Use MZV 52.4 Hz on X from now on? It is saved.",
        ),
        19 => (4, "fit", "Heat bed to 60° and hold it there? It ends off."),
        20 => (0, "", ""),
        _ => (if app.get_medium() { 0 } else { -1 }, "", ""),
    };
    cal.set_page(page);
    if k == 17 {
        cal.set_step(3);
        cal.set_step_key("eddy-accept".into());
        cal.set_step_button("Accept this height".into());
    }
    if k == 18 {
        cal.set_key("apply-x".into());
        cal.set_button("Apply X".into());
    }
    if k == 19 {
        cal.set_heat_step(2);
        cal.set_key("fit".into());
        cal.set_button("Start".into());
        cal.set_left("Back".into());
    }
    if k == 17 || k == 20 {
        cal.set_running("Measuring the bed mesh".into());
        cal.set_progress("point 7 of 25".into());
    }
    if !key.is_empty() {
        ask.set_key(key.into());
        ask.set_text(text.into());
        ask.set_short("Go?".into());
        ask.set_ready(true);
    }
}

/// The rectangle the touch thread is handed by the screens: at once
/// when they are made, before any frame is drawn.
fn handed(g: &mut Gui) -> Area {
    let touches = Touches::new(&kiseki_time::World::new(3));
    g.set_shell(Box::new(View::new(
        g.app(),
        &kiseki_time::World::new(1),
        None,
        Some(touches.clone()),
    )));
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
    lists(&mut g);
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
            // (The glance layout's stop takes the whole bottom edge:
            // only above it.)
            let f = g.frame();
            if a.x >= 1.0 {
                assert_ne!(f.rgb(a.x as u32 - 1, (a.y + a.h / 2.0) as u32), ESTOP);
            }
            if a.y + a.h < h as f32 {
                assert_ne!(f.rgb(a.x as u32 + 4, (a.y + a.h) as u32), ESTOP);
            }
            if a.y >= 1.0 {
                assert_ne!(f.rgb((a.x + a.w / 2.0) as u32, a.y as u32 - 1), ESTOP);
            }
        }
        // The sheets of slice 3 with a part of the overlays (each
        // banner and line, alone and together): the run stays short.
        for (screen, n, k) in (0..6)
            .flat_map(|s| (0..16).map(move |n| (s, n)))
            .flat_map(|(s, n)| (0..SHEETS).map(move |k| (s, n, k)))
            .filter(|&(_, n, k)| k < 9 || [0, 1, 2, 4, 7, 8, 15].contains(&n))
        {
            {
                g.app().set_screen(screen);
                overlays(&g, n);
                sheet(&g, k);
                assert_eq!(area(&g), a, "the stop moved");
                let got = pixels(&mut g, a);
                let differ = got
                    .iter()
                    .zip(&want)
                    .filter(|(x, y)| x != y && !(edge(**x) && edge(**y)))
                    .count();
                if differ != 0 {
                    let f = g.frame();
                    let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
                        .join(format!("stop-{w}x{h}-{screen}-{n}-{k}-{armed}.png"));
                    std::fs::write(
                        &out,
                        kiseki_gui::png::encode(f.width(), f.height(), &f.to_rgb8(), true),
                    )
                    .unwrap();
                    eprintln!("the frame: {}", out.display());
                    let aw = a.w as usize;
                    let at: Vec<_> = got
                        .iter()
                        .zip(&want)
                        .enumerate()
                        .filter(|(_, (x, y))| x != y)
                        .take(6)
                        .map(|(i, (x, y))| (i % aw, i / aw, *x, *y))
                        .collect();
                    eprintln!("differ at (x, y, got, want): {at:?}");
                }
                assert_eq!(
                    differ, 0,
                    "{w}x{h}: screen {screen}, overlays {n}, sheet {k}, armed {armed}: \
                     {differ} pixels of the stop differ"
                );
            }
        }
    }
    sheet(&g, 0);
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

#[test]
fn never_covered_160x160() {
    never_covered(160, 160);
}

#[test]
fn never_covered_1920x360() {
    never_covered(1920, 360);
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

/// Under the guard, taps all over the stop's near-miss zone (from a
/// quarter of the stop's width left of it to the right edge, from the
/// stop's bottom down one stop's height) send nothing and change
/// nothing (no question asked or withdrawn, no sheet or pad opened or
/// closed): on every screen, with every sheet and question open and
/// each answer ready, halted or printing. The same taps without the
/// guard do act (the zone holds controls that would), Keep of the
/// Recover question at every size: on the medium layouts that is the
/// only control in the zone, and only the guard of every button keeps
/// it from taking a near miss.
fn near_misses(w: u32, h: u32) {
    use kiseki_gui::msg::{Extra, Link, PartFan, SessionUi, StopUi, UiMsg};
    use kiseki_gui::session::Requests;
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
    let a = area(&g);
    let stop = g.app().global::<ui::Stop>();
    let (zx, zy) = (stop.get_zone_x(), stop.get_zone_y());
    assert!((zx - (a.x - a.w / 4.0)).abs() < 0.01 && (zy - (a.y + 2.0 * a.h)).abs() < 0.01);
    let fixture = |name: &str| {
        model::read_doc(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
        )
        .unwrap()
    };
    let extra = Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        factors: Some((100.0, 100.0)),
        part_fan: Some(PartFan {
            name: "part".into(),
            rule: None,
        }),
        hotend: Some("hotend".into()),
        files: Some(
            ["a.gcode", "b.gcode"]
                .into_iter()
                .map(|n| kiseki_api::FileInfo {
                    name: n.into(),
                    size: 10,
                })
                .collect(),
        ),
        ..Default::default()
    };
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(extra))));
    let mut acted_unguarded = 0;
    for doc in ["halted", "printing", "idle"] {
        let mut d = fixture(doc);
        if doc == "idle" {
            // Homed, with a heater on: every control of Move and Heat live.
            if let Some(m) = &mut d.machine {
                m.homed = [true; 3];
                m.position = [Some(100.0); 3];
            }
            d.heaters[0].target = 200.0;
        }
        g.message(UiMsg::Session(SessionUi::State(Box::new(d))));
        for guard in [true, false] {
            g.message(UiMsg::Stop(StopUi::Guard(guard)));
            // Each screen
            // with the sheets and questions it can show (the halt
            // banner's question on all). Without the guard only the
            // halted banner's Recover question, to show the zone holds a
            // control that acts (its Keep).
            let cases: &[(i32, &[usize])] = if guard {
                &[
                    (0, &[0, 2, 3, 4, 5, 7]),
                    (1, &[0, 9, 10, 11]),
                    (2, &[0, 7, 8]),
                    (3, &[0, 1, 6, 7]),
                    (5, &[0, 9, 10, 12, 13, 14]),
                    (4, &[0, 15, 16, 17, 18, 19, 20, 21]),
                ]
            } else if doc == "halted" {
                &[(0, &[7])]
            } else if doc == "printing" && w >= 3 * h {
                // The strip's zone holds the live tune's controls, live
                // while printing.
                &[(0, &[0])]
            } else {
                &[]
            };
            for &(screen, ks) in cases {
                for &k in ks {
                    g.app().set_screen(screen);
                    sheet(&g, k);
                    // The question's answer, the pad's presets and the
                    // sheets' controls count from 500 ms.
                    clock.sleep(std::time::Duration::from_millis(600));
                    g.render().unwrap();
                    // What a screen asks for when it appears (the file
                    // list) is no tap's.
                    reads(&mut g, &requests);
                    let want = now(&g);
                    // The zone's rows above the stop (all of it on the
                    // glance layout, the strip's name card and panels),
                    // then below it.
                    let mut rows: Vec<f32> = Vec::new();
                    let mut y = 1.0;
                    while y < a.y.min(zy) {
                        rows.push(y);
                        y += 8.0;
                    }
                    let mut y = a.y + a.h + 1.0;
                    while y < zy {
                        rows.push(y);
                        y += 8.0;
                    }
                    for y in rows {
                        let mut x = zx.max(1.0);
                        while x < w as f32 {
                            g.dispatch(Input::Press { x, y });
                            g.dispatch(Input::Release { x, y });
                            g.render().unwrap();
                            let sent = requests.drain();
                            let changed = now(&g) != want;
                            if guard {
                                assert!(
                                    sent.is_empty() && !changed,
                                    "{w}x{h} {doc}: screen {screen}, sheet {k}: a tap at \
                                     ({x}, {y}) under the guard sent {sent:?}, changed \
                                     {want:?} to {:?}",
                                    now(&g)
                                );
                            } else if !sent.is_empty() || changed {
                                acted_unguarded += 1;
                            }
                            // A busy slot would hide the next tap.
                            let acted = !sent.is_empty();
                            for (token, r) in sent {
                                g.message(UiMsg::Session(SessionUi::Answered {
                                    slot: r.slot(),
                                    token,
                                    ok: false,
                                }));
                            }
                            // The tap may have closed the sheet or opened
                            // a question: put the state back.
                            if acted || changed {
                                g.app().set_screen(screen);
                                sheet(&g, k);
                                clock.sleep(std::time::Duration::from_millis(600));
                                g.render().unwrap();
                                reads(&mut g, &requests);
                            }
                            x += 12.0;
                        }
                    }
                }
            }
        }
    }
    assert!(
        acted_unguarded > 0,
        "the zone holds no control that acts: the test proves nothing"
    );
    eprintln!("{w}x{h}: {acted_unguarded} taps in the zone acted without the guard");
}

/// Answer the lists a screen asked for when it appeared.
fn reads(g: &mut Gui, requests: &kiseki_gui::session::Requests) {
    use kiseki_gui::msg::{SessionUi, UiMsg};
    for (token, r) in requests.drain() {
        assert!(
            matches!(
                r,
                kiseki_gui::msg::Request::ListFiles
                    | kiseki_gui::msg::Request::ListMacros
                    | kiseki_gui::msg::Request::Events(_)
                    | kiseki_gui::msg::Request::ResonanceLast
                    | kiseki_gui::msg::Request::HeaterLast
            ),
            "{r:?} asked by no tap"
        );
        g.message(UiMsg::Session(SessionUi::Answered {
            slot: r.slot(),
            token,
            ok: true,
        }));
    }
}

/// What a tap can change of the screens' state.
fn now(g: &Gui) -> (i32, String, bool, i32, bool, String, (i32, i32)) {
    let app = g.app();
    (
        app.get_screen(),
        app.global::<ui::Ask>().get_key().to_string(),
        app.global::<ui::Pad>().get_open(),
        app.global::<ui::Sheet>().get_home(),
        app.global::<ui::Sheet>().get_filament(),
        app.global::<ui::Chosen>().get_name().to_string(),
        (
            app.global::<ui::More>().get_page(),
            app.global::<ui::Calib>().get_page(),
        ),
    )
}

#[test]
fn near_misses_800x480() {
    near_misses(800, 480);
}

#[test]
fn near_misses_480x272() {
    near_misses(480, 272);
}

#[test]
fn near_misses_320x240() {
    near_misses(320, 240);
}

#[test]
fn near_misses_240x320() {
    near_misses(240, 320);
}

#[test]
fn near_misses_160x160() {
    near_misses(160, 160);
}

// The sizes a rotation turns the classes into, and the large and strip
// layouts' near misses.

#[test]
fn never_covered_600x1024() {
    never_covered(600, 1024);
}

#[test]
fn never_covered_360x1920() {
    never_covered(360, 1920);
}

#[test]
fn never_covered_272x480() {
    never_covered(272, 480);
}

#[test]
fn near_misses_1024x600() {
    near_misses(1024, 600);
}

#[test]
fn near_misses_1920x360() {
    near_misses(1920, 360);
}

#[test]
fn near_misses_600x1024() {
    near_misses(600, 1024);
}

/// The strip's halt banner, in its column at the left, is far from the
/// stop, but its Recover and the question's answer take no touch under
/// the guard either (as the banner of every other layout): under the
/// guard a tap on Recover asks nothing and a tap on the answer sends
/// nothing; without it, the same taps ask and send.
#[test]
fn the_strip_banner_takes_no_touch_under_the_guard() {
    use kiseki_gui::msg::{Link, Request, SessionUi, StopUi, UiMsg};
    use kiseki_gui::session::Requests;
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(1920, 360, PixelFormat::Xrgb8888)),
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
    let halted = model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../kiseki-tui/tests/fixtures/halted.json"),
    )
    .unwrap();
    g.message(UiMsg::Session(SessionUi::State(Box::new(halted))));
    g.render().unwrap();
    let tap = |g: &mut Gui, (x, y): (f32, f32)| {
        g.dispatch(Input::Press { x, y });
        g.dispatch(Input::Release { x, y });
        g.render().unwrap();
    };
    // The column: 8 px right of the rail (76 px), 280 px wide; the banner
    // at its top; Recover at 154..204 in it, the answer at 10..66.
    let (recover, answer) = ((224.0, 8.0 + 179.0), (224.0, 8.0 + 38.0));
    let ask = |g: &Gui| g.app().global::<ui::Ask>().get_key().to_string();
    for guard in [true, false] {
        g.message(UiMsg::Stop(StopUi::Guard(guard)));
        g.render().unwrap();
        tap(&mut g, recover);
        assert_eq!(ask(&g) == "recover", !guard, "guard {guard}: Recover");
        // The question, asked by its button's callback, its answer ready.
        g.app().global::<ui::Ask>().invoke_arm("recover".into());
        clock.sleep(std::time::Duration::from_millis(600));
        slint::platform::update_timers_and_animations();
        g.render().unwrap();
        tap(&mut g, answer);
        let sent: Vec<Request> = requests.drain().into_iter().map(|(_, r)| r).collect();
        assert_eq!(
            sent.contains(&Request::Recover),
            !guard,
            "guard {guard}: the answer sent {sent:?}"
        );
        g.app().global::<ui::Ask>().invoke_no();
    }
}
