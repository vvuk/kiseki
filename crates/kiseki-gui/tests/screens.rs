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
        ..Default::default()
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

/// The files the daemon serves in these pictures.
fn files() -> Vec<kiseki_api::FileInfo> {
    [
        ("benchy_0.2mm_PLA.gcode", 3_412_331),
        ("calibration-cube.gcode", 412_007),
        ("first-layer-test.gcode", 88_120),
        ("spool-holder_v3_PETG_long-name-to-elide.gcode", 12_544_002),
        ("tiny.gcode", 512),
    ]
    .into_iter()
    .map(|(n, s)| kiseki_api::FileInfo {
        name: n.into(),
        size: s,
    })
    .collect()
}

/// A Gui showing `doc` with the files served.
fn with_files(doc: StateDoc, w: u32, h: u32) -> Gui {
    let mut g = shown(doc, w, h, PixelFormat::Xrgb8888);
    let mut e = extra();
    e.files = Some(files());
    e.daemon = Some("0.1.0".into());
    e.config = Some(("ender3.kdl".into(), true));
    e.devices = vec![
        ("mcu".into(), "skr-mini-e3-v3".into(), None),
        (
            "eddy".into(),
            "btt-eddy-usb".into(),
            Some("no answer".into()),
        ),
    ];
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(e))));
    g.message(UiMsg::Session(SessionUi::Macros(macros())));
    g.render().unwrap();
    g
}

fn macros() -> Vec<kiseki_api::MacroInfo> {
    let m = |name: &str, d: &str, needs: bool| kiseki_api::MacroInfo {
        name: name.into(),
        description: d.into(),
        visible: true,
        group: None,
        params: if needs {
            vec![kiseki_api::MacroParamInfo {
                name: "TEMP".into(),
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
    };
    vec![
        m("LOAD_FILAMENT", "Heat and load the filament", false),
        m("PURGE", "", false),
        m("SET_HOTEND", "Set the hotend", true),
        m("UNLOAD_FILAMENT", "Heat and unload the filament", false),
    ]
}

/// Choose row `i` of the file list, as a tap does.
fn choose(g: &Gui, i: usize) {
    let l = g.app().global::<ui::Lists>();
    let y = 40.0 * i as f32 + 5.0;
    l.invoke_pointer(0, 0, 20.0, y, 400.0, 40.0, false);
    l.invoke_pointer(0, 2, 20.0, y, 400.0, 40.0, false);
}

fn ask(g: &Gui, key: &str) {
    g.app().global::<ui::Ask>().invoke_arm(key.into());
}

#[test]
fn files_ask_print_800x480() {
    let mut g = with_files(fixture("idle"), 800, 480);
    g.app().set_screen(1);
    choose(&g, 1);
    ask(&g, "print");
    settle(&mut g);
    assert_eq!(g.app().global::<ui::Ask>().get_key().as_str(), "print");
    snapshot("files-ask-print-800x480.png", g.frame());
}

#[test]
fn files_320x240() {
    let mut g = with_files(fixture("idle"), 320, 240);
    g.app().set_screen(1);
    settle(&mut g);
    snapshot("files-320x240.png", g.frame());
}

#[test]
fn files_ask_delete_240x320() {
    let mut g = with_files(fixture("idle"), 240, 320);
    g.app().set_screen(1);
    choose(&g, 3);
    ask(&g, "delete");
    settle(&mut g);
    assert_eq!(g.app().global::<ui::Ask>().get_key().as_str(), "delete");
    snapshot("files-ask-delete-240x320.png", g.frame());
}

/// While printing, Print is disabled with the reason.
#[test]
fn files_printing_480x272() {
    let mut g = with_files(fixture("printing"), 480, 272);
    g.app().set_screen(1);
    choose(&g, 0);
    settle(&mut g);
    snapshot("files-printing-480x272.png", g.frame());
}

#[test]
fn more_macros_800x480() {
    let mut g = with_files(fixture("idle"), 800, 480);
    g.app().set_screen(5);
    settle(&mut g);
    snapshot("more-macros-800x480.png", g.frame());
}

#[test]
fn more_machine_ask_reload_800x480() {
    let mut g = with_files(fixture("idle"), 800, 480);
    g.app().set_screen(5);
    g.app().global::<ui::More>().set_page(2);
    ask(&g, "reload");
    settle(&mut g);
    assert_eq!(g.app().global::<ui::Ask>().get_key().as_str(), "reload");
    snapshot("more-machine-ask-reload-800x480.png", g.frame());
}

#[test]
fn more_menu_320x240() {
    let mut g = with_files(fixture("idle"), 320, 240);
    g.app().set_screen(5);
    settle(&mut g);
    snapshot("more-menu-320x240.png", g.frame());
}

#[test]
fn more_machine_ask_reconnect_480x272() {
    let mut g = with_files(fixture("idle"), 480, 272);
    g.app().set_screen(5);
    g.app().global::<ui::More>().set_page(2);
    ask(&g, "reconnect");
    settle(&mut g);
    snapshot("more-machine-ask-reconnect-480x272.png", g.frame());
}

#[test]
fn more_macros_240x320() {
    let mut g = with_files(fixture("printing"), 240, 320);
    g.app().set_screen(5);
    g.app().global::<ui::More>().set_page(1);
    settle(&mut g);
    snapshot("more-macros-240x320.png", g.frame());
}

/// The settings file's problems on This display.
#[test]
fn more_display_800x480() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        kiseki_gui::defaults::Choices::default(),
        vec![
            "gui.kdl:3: unknown key `thme` (did you mean `theme`?)".into(),
            "gui.kdl:9: `jog-steps`: 0 mm is not above 0".into(),
        ],
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(extra()))));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.app().set_screen(5);
    g.app().global::<ui::More>().set_page(4);
    settle(&mut g);
    snapshot("more-display-800x480.png", g.frame());
}

/// Files and More on the large and strip layouts (one Gui per
/// process).
fn odd_size(w: u32, h: u32) {
    let mut g = with_files(fixture("idle"), w, h);
    for (screen, page, key) in [(1, 0, "print"), (5, 2, "reload"), (5, 1, "")] {
        g.app().global::<ui::Ask>().invoke_no();
        g.app().set_screen(screen);
        g.app().global::<ui::More>().set_page(page);
        choose(&g, 0);
        if !key.is_empty() {
            ask(&g, key);
            assert_eq!(g.app().global::<ui::Ask>().get_key().as_str(), key);
        }
        settle(&mut g);
        snapshot(&format!("odd-{screen}-{page}-{w}x{h}.png"), g.frame());
    }
}

#[test]
fn odd_size_1024x600() {
    odd_size(1024, 600);
}

#[test]
fn odd_size_1920x360() {
    odd_size(1920, 360);
}

/// What the lists redraw: a scroll step (the list's box, nothing else),
/// a list update with one more file (the list's box), and a list update
/// equal to the shown one (nothing). The cost of each is printed: the
/// pixels and the time of the render on this machine (the software
/// renderer, a debug build: an upper bound for the comparison only).
#[test]
fn redraws_of_the_lists_are_the_lists() {
    let mut g = with_files(fixture("idle"), 800, 480);
    let mut many: Vec<kiseki_api::FileInfo> = (0..40)
        .map(|i| kiseki_api::FileInfo {
            name: format!("part-{i:02}.gcode"),
            size: 1000 * i,
        })
        .collect();
    let mut e = extra();
    e.files = Some(many.clone());
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(e.clone()))));
    g.app().set_screen(1);
    settle(&mut g);
    g.render().unwrap();
    assert_eq!(g.render().unwrap(), None);
    // The list's box at 800 x 480: Files' left panel.
    let list = 800 * 480 / 2;
    // The render's real time (a measurement, not a timing the test
    // depends on).
    let real = kiseki_time::Clock::real();
    let timed = |g: &mut Gui| {
        let t = real.now();
        let d = g.render().unwrap();
        (d, real.elapsed(t))
    };
    let (x, y) = (250.0, 200.0);
    g.dispatch(Input::Press { x, y });
    g.render().unwrap();
    for step in 1..=3 {
        g.dispatch(Input::Move {
            x,
            y: y - 12.0 * step as f32,
        });
        let (d, t) = timed(&mut g);
        let d = d.expect("the scroll");
        small(&d, &format!("scroll step {step} ({t:?})"), list);
    }
    g.dispatch(Input::Release { x, y: y - 36.0 });
    g.render().unwrap();
    assert!(g.app().global::<ui::Lists>().get_files_offset() > 30.0);
    // One more file.
    many.push(kiseki_api::FileInfo {
        name: "zz-new.gcode".into(),
        size: 7,
    });
    e.files = Some(many);
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(e.clone()))));
    let (d, t) = timed(&mut g);
    let d = d.expect("the new list");
    small(&d, &format!("list update ({t:?})"), list);
    // The same list again: nothing drawn.
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(e))));
    assert_eq!(g.render().unwrap(), None, "an equal list redraws nothing");
}

/// Home with two macro buttons from the settings (the medium layout).
fn home_macros(w: u32, h: u32) -> Gui {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let c = kiseki_gui::defaults::Choices {
        home_macros: vec![
            kiseki_gui::defaults::HomeMacro {
                name: "LOAD_FILAMENT".into(),
                label: "Load".into(),
                ask: false,
            },
            kiseki_gui::defaults::HomeMacro {
                name: "UNLOAD_FILAMENT".into(),
                label: "Unload".into(),
                ask: false,
            },
        ],
        ..Default::default()
    };
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        c,
        Vec::new(),
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(extra()))));
    g.message(UiMsg::Session(SessionUi::State(Box::new(homed()))));
    g.message(UiMsg::Session(SessionUi::Macros(macros())));
    settle(&mut g);
    g
}

#[test]
fn home_macros_800x480() {
    let g = home_macros(800, 480);
    snapshot("home-macros-800x480.png", g.frame());
}

/// The strip's Home has room for the macro buttons under the machine.
#[test]
fn home_strip_macros_1920x360() {
    let g = home_macros(1920, 360);
    snapshot("home-strip-macros-1920x360.png", g.frame());
}

/// The small layout has no macro buttons, whatever the settings name.
#[test]
fn home_small_has_no_macro_buttons_480x272() {
    let g = home_macros(480, 272);
    snapshot("home-small-no-macros-480x272.png", g.frame());
}

// ------------------------------------------------- glance, large and strip

/// The glance layout's states: idle, printing, halted, the presets, a
/// warning's row and a red line.
#[test]
fn glance_160x160() {
    let mut g = shown(fixture("idle"), 160, 160, PixelFormat::Rgb565);
    settle(&mut g);
    snapshot("glance-idle-160x160.png", g.frame());
    g.app().global::<ui::Sheet>().set_home(2);
    g.app().global::<ui::Sheet>().invoke_opened();
    settle(&mut g);
    snapshot("glance-preheat-160x160.png", g.frame());
    g.app().global::<ui::Sheet>().set_home(0);
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "printing",
    )))));
    settle(&mut g);
    snapshot("glance-printing-160x160.png", g.frame());
    g.message(UiMsg::Stop(StopUi::Line {
        up: false,
        why: Some("refused".into()),
    }));
    settle(&mut g);
    snapshot("glance-line-down-160x160.png", g.frame());
    g.message(UiMsg::Stop(StopUi::NotSent {
        why: "No connection to ks-printer.".into(),
    }));
    settle(&mut g);
    snapshot("glance-not-sent-160x160.png", g.frame());
    g.app().global::<ui::Notice>().invoke_close();
    g.message(UiMsg::Stop(StopUi::Line {
        up: true,
        why: None,
    }));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "halted",
    )))));
    settle(&mut g);
    snapshot("glance-halted-160x160.png", g.frame());
}

/// Cancel's question on the glance (160 x 160): its text and answer
/// above the job's row, Keep in Cancel's place.
#[test]
fn glance_ask_cancel_160x160() {
    let mut g = shown(fixture("printing"), 160, 160, PixelFormat::Rgb565);
    g.app().global::<ui::Ask>().invoke_arm("cancel".into());
    settle(&mut g);
    snapshot("glance-ask-cancel-160x160.png", g.frame());
}

/// A low glance while printing: Pause alone in the job's row (no room
/// for Cancel's question), the percentage on the state line.
#[test]
fn glance_printing_200x120() {
    let mut g = shown(fixture("printing"), 200, 120, PixelFormat::Rgb565);
    settle(&mut g);
    snapshot("glance-printing-200x120.png", g.frame());
}

/// Recover's question at 160 x 128 with the stop's line down.
#[test]
fn glance_ask_recover_160x128() {
    let mut g = shown(fixture("halted"), 160, 128, PixelFormat::Rgb565);
    g.message(UiMsg::Stop(StopUi::Line {
        up: false,
        why: Some("refused".into()),
    }));
    g.app().global::<ui::Ask>().invoke_arm("recover".into());
    settle(&mut g);
    snapshot("glance-ask-recover-line-down-160x128.png", g.frame());
}

/// A long halt reason at 128 x 128: whole lines of it, and its page
/// that reads it whole.
#[test]
fn glance_halted_long_128x128() {
    let mut d = fixture("halted");
    if let Some(m) = &mut d.machine {
        m.reason = Some(
            "heater hotend: thermal runaway, 12.3 °C below its target for 20 s while heating"
                .into(),
        );
    }
    let mut g = shown(d, 128, 128, PixelFormat::Rgb565);
    settle(&mut g);
    snapshot("glance-halted-long-128x128.png", g.frame());
    g.app().global::<ui::Sheet>().set_home(3);
    settle(&mut g);
    snapshot("glance-reason-128x128.png", g.frame());
}

/// The large layout's Home: the job, the heaters and the live tune (the
/// machine while idle) in three columns.
#[test]
fn large_1024x600() {
    let mut g = shown(fixture("printing"), 1024, 600, PixelFormat::Xrgb8888);
    settle(&mut g);
    snapshot("large-printing-1024x600.png", g.frame());
    g.message(UiMsg::Session(SessionUi::State(Box::new(homed()))));
    settle(&mut g);
    snapshot("large-idle-1024x600.png", g.frame());
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "halted",
    )))));
    settle(&mut g);
    snapshot("large-halted-1024x600.png", g.frame());
}

/// The strip: Home's three panels, the halt banner in the side column,
/// and a small screen beside it (Heat).
#[test]
fn strip_1920x360() {
    let mut g = shown(fixture("printing"), 1920, 360, PixelFormat::Xrgb8888);
    settle(&mut g);
    snapshot("strip-printing-1920x360.png", g.frame());
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "halted",
    )))));
    settle(&mut g);
    snapshot("strip-halted-1920x360.png", g.frame());
    g.app().global::<ui::Ask>().invoke_arm("recover".into());
    settle(&mut g);
    snapshot("strip-ask-recover-1920x360.png", g.frame());
    g.app().global::<ui::Ask>().invoke_no();
    g.message(UiMsg::Session(SessionUi::State(Box::new(homed()))));
    g.app().set_screen(3);
    settle(&mut g);
    snapshot("strip-heat-1920x360.png", g.frame());
}

/// Without a rail (`rail "none"`): Files with the way back to Home at
/// the top bar's left.
#[test]
fn rail_none_files_800x480() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let (set, _) = kiseki_gui::settings::parse(
        Path::new("/x/gui.kdl"),
        "layout \"medium\" {\n rail \"none\"\n}\n",
    );
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        set.choices,
        vec![],
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(extra()))));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.app().set_screen(1);
    settle(&mut g);
    snapshot("rail-none-files-800x480.png", g.frame());
}

/// A display with the settings file `src`, showing `doc`.
fn configured(src: &str, doc: StateDoc, w: u32, h: u32) -> Gui {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let (set, d) = kiseki_gui::settings::parse(Path::new("/x/gui.kdl"), src);
    assert!(d.is_empty(), "{d:?}");
    g.set_shell(Box::new(View::configured(
        g.app(),
        &clock,
        None,
        None,
        set.choices,
        vec![],
    )));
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
    settle(&mut g);
    g
}

/// The proposal's `layout` example at 480 x 272: the job, the heaters
/// and the live tune in their compact forms; with the halt banner, the
/// job and the heaters.
#[test]
fn layout_example_480x272() {
    let src = "layout \"480x272\" {\n rail \"left\"\n home columns=2 {\n  panel \"job\"\n  \
               panel \"heaters\" tall=#false\n  panel \"live-tune\"\n }\n heat columns=1 {\n  \
               panel \"heaters\"\n }\n}\n";
    let mut g = configured(src, fixture("printing"), 480, 272);
    snapshot("layout-example-printing-480x272.png", g.frame());
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "halted",
    )))));
    settle(&mut g);
    snapshot("layout-example-halted-480x272.png", g.frame());
}

/// A two-column Home at 800 x 480: the job and the heaters, the machine
/// under them.
#[test]
fn layout_two_columns_800x480() {
    let src = "layout \"medium\" {\n home columns=2 {\n  panel \"job\"\n  panel \"heaters\"\n  \
               panel \"machine\"\n }\n}\n";
    let g = configured(src, homed(), 800, 480);
    snapshot("layout-two-columns-800x480.png", g.frame());
}

/// A strip under 1600 px wide: Home is the job and the heaters.
#[test]
fn strip_1280x400() {
    let g = configured("", fixture("printing"), 1280, 400);
    snapshot("strip-printing-1280x400.png", g.frame());
}

/// A low strip: the job and the heaters.
#[test]
fn strip_1280x320() {
    let g = configured("", fixture("printing"), 1280, 320);
    snapshot("strip-printing-1280x320.png", g.frame());
}
