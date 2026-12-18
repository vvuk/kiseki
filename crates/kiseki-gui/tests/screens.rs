// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Heat with its number pad, Move, the live tune, the presets and the
//! questions, drawn from `ks-tui`'s fixture state documents through the
//! view and the memory back end, against golden PNGs in
//! `tests/snapshots/` (`KISEKI_UPDATE_SNAPSHOTS=1` rewrites them; the
//! comparison's tolerance is `tests/home.rs`'s). Also: what a key press,
//! a new temperature and a new position redraw. One test per process
//! (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::{Path, PathBuf};

use kiseki_api::StateDoc;
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::{Frame, PixelFormat};
use kiseki_gui::msg::{Extra, Link, PartFan, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Drawn, Gui, Input};
use kiseki_gui::view::View;
use kiseki_gui::{model, png, ui};
use slint::ComponentHandle as _;

const CHANNEL: u8 = 8;
const SHARE: f64 = 0.0001;

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kiseki-tui/tests/fixtures")
            .join(format!("{name}.json")),
    )
    .unwrap()
}

/// What the objects add, as the simulated printers serve it.
pub fn extra() -> Extra {
    Extra {
        limits: vec![("hotend".into(), Some(260.0)), ("bed".into(), Some(110.0))],
        factors: Some((100.0, 98.0)),
        part_fan: Some(PartFan {
            name: "part".into(),
            rule: None,
        }),
        hotend: Some("hotend".into()),
    }
}

/// The idle fixture homed, at a position.
fn homed() -> StateDoc {
    let mut d = fixture("idle");
    if let Some(m) = &mut d.machine {
        m.homed = [true; 3];
        m.position = [Some(150.0), Some(150.0), Some(25.0)];
    }
    d
}

fn shown(doc: StateDoc, w: u32, h: u32, format: PixelFormat) -> Gui {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, format)),
        Theme::Graphite,
    )
    .unwrap();
    g.set_shell(Box::new(View::new(g.app(), &clock, None, None)));
    for m in [
        UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })),
        UiMsg::Session(SessionUi::Extra(Box::new(extra()))),
        UiMsg::Session(SessionUi::State(Box::new(doc))),
        UiMsg::Stop(StopUi::Line {
            up: true,
            why: None,
        }),
    ] {
        g.message(m);
    }
    g.render().unwrap();
    g
}

fn snapshot(file: &str, f: &Frame) {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(file);
    let rgb = f.to_rgb8();
    if std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, png::encode(f.width(), f.height(), &rgb, false)).unwrap();
        return;
    }
    let want = std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (KISEKI_UPDATE_SNAPSHOTS=1 writes it)",
            path.display()
        )
    });
    let (ww, wh, want) = png::decode(&want).unwrap();
    assert_eq!((ww, wh), (f.width(), f.height()), "{file}: size");
    let differ = rgb
        .chunks(3)
        .zip(want.chunks(3))
        .filter(|(a, b)| {
            a.iter()
                .zip(b.iter())
                .any(|(x, y)| x.abs_diff(*y) > CHANNEL)
        })
        .count();
    let allowed = (SHARE * (ww * wh) as f64).floor() as usize;
    if differ > allowed {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(file);
        std::fs::write(&out, png::encode(f.width(), f.height(), &rgb, true)).unwrap();
        panic!(
            "{file}: {differ} pixels differ (at most {allowed}); this run's picture: {}",
            out.display()
        );
    }
}

/// Let the 500 ms pass after a pad, sheet or question appeared (its
/// controls that send are live after it): the look the person sees.
fn settle(g: &mut Gui) {
    g.clock()
        .clone()
        .sleep(std::time::Duration::from_millis(600));
    g.render().unwrap();
}

fn pad(g: &Gui) -> ui::Pad<'_> {
    g.app().global::<ui::Pad>()
}

#[test]
fn heat_pad_800x480() {
    let mut g = shown(fixture("idle"), 800, 480, PixelFormat::Xrgb8888);
    g.app().set_screen(3);
    pad(&g).invoke_open_heater("hotend".into());
    settle(&mut g);
    for k in [2, 3, 0] {
        pad(&g).invoke_key(k);
    }
    g.render().unwrap();
    snapshot("heat-pad-800x480.png", g.frame());
}

/// A value above the heater's limit is refused on the display, with the
/// limit; nothing is sent.
#[test]
fn heat_pad_refused_480x272() {
    let mut g = shown(fixture("idle"), 480, 272, PixelFormat::Rgb565);
    g.app().set_screen(3);
    pad(&g).invoke_open_heater("hotend".into());
    settle(&mut g);
    for k in [3, 0, 0] {
        pad(&g).invoke_key(k);
    }
    pad(&g).invoke_set();
    g.render().unwrap();
    assert_eq!(pad(&g).get_note().as_str(), "300°: above max 260°");
    assert!(pad(&g).get_note_warn());
    snapshot("heat-pad-refused-480x272.png", g.frame());
}

#[test]
fn heat_pad_240x320() {
    let mut g = shown(fixture("printing"), 240, 320, PixelFormat::Rgb565);
    g.app().set_screen(3);
    pad(&g).invoke_open_heater("bed".into());
    settle(&mut g);
    pad(&g).invoke_key(6);
    g.render().unwrap();
    snapshot("heat-pad-240x320.png", g.frame());
}

#[test]
fn heat_pad_320x240() {
    let mut g = shown(fixture("idle"), 320, 240, PixelFormat::Rgb565);
    g.app().set_screen(3);
    pad(&g).invoke_open_heater("hotend".into());
    settle(&mut g);
    g.render().unwrap();
    snapshot("heat-pad-320x240.png", g.frame());
}

#[test]
fn heat_list_320x240() {
    let mut g = shown(fixture("printing"), 320, 240, PixelFormat::Rgb565);
    g.app().set_screen(3);
    g.render().unwrap();
    snapshot("heat-320x240.png", g.frame());
}

#[test]
fn move_800x480() {
    let mut g = shown(homed(), 800, 480, PixelFormat::Xrgb8888);
    g.app().set_screen(2);
    g.render().unwrap();
    snapshot("move-800x480.png", g.frame());
}

#[test]
fn move_printing_800x480() {
    let mut g = shown(fixture("printing"), 800, 480, PixelFormat::Xrgb8888);
    g.app().set_screen(2);
    g.render().unwrap();
    snapshot("move-printing-800x480.png", g.frame());
}

/// Not homed: the jog arrows are disabled, and the line says why.
#[test]
fn move_not_homed_320x240() {
    let mut g = shown(fixture("idle"), 320, 240, PixelFormat::Rgb565);
    g.app().set_screen(2);
    g.render().unwrap();
    snapshot("move-not-homed-320x240.png", g.frame());
}

#[test]
fn move_240x320() {
    let mut g = shown(homed(), 240, 320, PixelFormat::Rgb565);
    g.app().set_screen(2);
    g.render().unwrap();
    snapshot("move-240x320.png", g.frame());
}

/// Printing: moves are refused; the filament page.
#[test]
fn move_printing_filament_480x272() {
    let mut g = shown(fixture("printing"), 480, 272, PixelFormat::Rgb565);
    g.app().set_screen(2);
    g.app().global::<ui::Sheet>().set_filament(true);
    g.render().unwrap();
    snapshot("move-printing-filament-480x272.png", g.frame());
}

#[test]
fn tune_240x320() {
    let mut g = shown(fixture("printing"), 240, 320, PixelFormat::Rgb565);
    g.app().global::<ui::Sheet>().set_home(1);
    g.render().unwrap();
    snapshot("tune-240x320.png", g.frame());
}

/// A tile of Home's live tune opens the number pad in the right column.
#[test]
fn tune_pad_800x480() {
    let mut g = shown(fixture("printing"), 800, 480, PixelFormat::Xrgb8888);
    pad(&g).invoke_open_tune(0);
    settle(&mut g);
    pad(&g).invoke_key(1);
    pad(&g).invoke_key(1);
    pad(&g).invoke_key(0);
    g.render().unwrap();
    snapshot("tune-pad-800x480.png", g.frame());
}

#[test]
fn preheat_800x480() {
    let mut g = shown(fixture("idle"), 800, 480, PixelFormat::Xrgb8888);
    g.app().global::<ui::Sheet>().set_home(2);
    g.render().unwrap();
    snapshot("preheat-800x480.png", g.frame());
}

#[test]
fn ask_cancel_800x480() {
    let mut g = shown(fixture("printing"), 800, 480, PixelFormat::Xrgb8888);
    g.app().global::<ui::Ask>().invoke_arm("cancel".into());
    settle(&mut g);
    g.render().unwrap();
    snapshot("ask-cancel-800x480.png", g.frame());
}

/// Cancel's question on the small layout: its own row in the heater
/// chips' place, Pause and Tune still there, Keep in Cancel's place.
#[test]
fn ask_cancel_240x320() {
    let mut g = shown(fixture("printing"), 240, 320, PixelFormat::Rgb565);
    g.app().global::<ui::Ask>().invoke_arm("cancel".into());
    settle(&mut g);
    snapshot("ask-cancel-240x320.png", g.frame());
}

/// Too narrow for the question on the banner: the answer in the
/// reason's place, Keep in Recover's, the question's text under it.
#[test]
fn ask_recover_160x160() {
    let mut g = shown(fixture("halted"), 160, 160, PixelFormat::Rgb565);
    g.app().global::<ui::Ask>().invoke_arm("recover".into());
    settle(&mut g);
    snapshot("ask-recover-160x160.png", g.frame());
}

#[test]
fn ask_recover_480x272() {
    let mut g = shown(fixture("halted"), 480, 272, PixelFormat::Rgb565);
    g.app().global::<ui::Ask>().invoke_arm("recover".into());
    settle(&mut g);
    g.render().unwrap();
    snapshot("ask-recover-480x272.png", g.frame());
}

/// The narrowest banner: the answer at the left end, the question in
/// two lines, Keep in Recover's place under the stop.
#[test]
fn ask_recover_240x320() {
    let mut g = shown(fixture("halted"), 240, 320, PixelFormat::Rgb565);
    g.app().global::<ui::Ask>().invoke_arm("recover".into());
    settle(&mut g);
    snapshot("ask-recover-240x320.png", g.frame());
}

#[test]
fn ask_all_off_320x240() {
    let mut d = fixture("idle");
    d.heaters[0].target = 200.0;
    let mut g = shown(d, 320, 240, PixelFormat::Rgb565);
    g.app().set_screen(3);
    g.app().global::<ui::Ask>().invoke_arm("all-off".into());
    settle(&mut g);
    g.render().unwrap();
    snapshot("ask-all-off-320x240.png", g.frame());
}

fn small(d: &Drawn, what: &str, limit: u64) -> u64 {
    assert!(
        d.pixels() > 0 && d.pixels() < limit,
        "{what}: {:?}: {} pixels",
        d.rects,
        d.pixels()
    );
    eprintln!(
        "{what}: {} pixels redrawn in {} rectangles: {:?}",
        d.pixels(),
        d.rects.len(),
        d.rects
    );
    d.pixels()
}

/// What changes redraw: a key of the number pad (the key pressed and
/// the value), a temperature on Heat (its row and its chip), a position
/// on Move (its value).
#[test]
fn redraws_on_heat_and_move_are_small() {
    let mut g = shown(homed(), 800, 480, PixelFormat::Xrgb8888);
    g.app().set_screen(3);
    pad(&g).invoke_open_heater("hotend".into());
    settle(&mut g);
    g.render().unwrap();
    assert_eq!(g.render().unwrap(), None);
    // The key "5" of the pad, pressed and lifted: the key, the value.
    let (x, y) = key_of(&g, 5);
    g.dispatch(Input::Press { x, y });
    let d = g.render().unwrap().expect("the press");
    small(&d, "key pressed", 800 * 480 / 20);
    g.dispatch(Input::Release { x, y });
    let d = g.render().unwrap().expect("the release and the value");
    small(&d, "key released and the value", 800 * 480 / 10);
    assert_eq!(pad(&g).get_text().as_str(), "5");
    // A new temperature on Heat.
    let mut doc = homed();
    doc.heaters[0].temp = Some(201.4);
    g.message(UiMsg::Session(SessionUi::State(Box::new(doc.clone()))));
    let d = g.render().unwrap().expect("the temperature");
    small(&d, "temperature on Heat", 800 * 480 / 8);
    // A new position on Move.
    g.app().set_screen(2);
    g.render().unwrap();
    assert_eq!(g.render().unwrap(), None);
    if let Some(m) = &mut doc.machine {
        m.position[0] = Some(160.0);
    }
    g.message(UiMsg::Session(SessionUi::State(Box::new(doc))));
    let d = g.render().unwrap().expect("the position");
    small(&d, "position on Move", 800 * 480 / 40);
}

/// Where the key `k` of the pad is drawn on Heat at 800 x 480: found by
/// tapping the pad's area until the entry gets the digit.
fn key_of(g: &Gui, k: i32) -> (f32, f32) {
    // The keypad's 3 x 4 grid in the pad panel, right column. Its place
    // is found from the frame's layout arithmetic: the panel starts
    // after the list column.
    let room = 800.0 - 76.0;
    let left = 76.0 + 8.0 + (room - 24.0) * 392.0 / 700.0 + 8.0;
    let right = 800.0 - 8.0;
    let top = 64.0 + 8.0 + 12.0 + 30.0 + 8.0 + 56.0 + 8.0 + 42.0 + 8.0;
    let bottom = 480.0 - 8.0 - 12.0;
    let (cw, ch) = ((right - left - 24.0) / 3.0, (bottom - top) / 4.0);
    let (col, row) = (((k - 1) % 3) as f32, ((k - 1) / 3) as f32);
    let _ = g;
    (left + 12.0 + cw * (col + 0.5), top + ch * (row + 0.5))
}
