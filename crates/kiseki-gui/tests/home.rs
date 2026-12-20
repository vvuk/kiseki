// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Home drawn from `ks-tui`'s fixture state documents through the memory
//! back end, in virtual time, against golden PNGs in `tests/snapshots/`.
//! `KISEKI_UPDATE_SNAPSHOTS=1` rewrites them.
//!
//! The comparison allows a small difference: a pixel counts as changed
//! when a channel differs by more than [`CHANNEL`], and at most
//! [`SHARE`] of the pixels may change. Glyph and edge anti-aliasing can
//! move by a level or two between machines (floating point in the
//! rasteriser); a change of layout, colour or text moves far more.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use kiseki_gui::backend::Memory;
use kiseki_gui::frame::{Frame, PixelFormat};
use kiseki_gui::msg::{Link, SessionUi, StopUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, Input};
use kiseki_gui::view::View;
use kiseki_gui::{model, png, ui};
use slint::ComponentHandle as _;

/// A channel may differ by this much and the pixel still counts as
/// equal.
const CHANNEL: u8 = 8;
/// The share of pixels that may differ by more.
const SHARE: f64 = 0.0001;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../kiseki-tui/tests/fixtures")
        .join(format!("{name}.json"))
}

fn gui(w: u32, h: u32, format: PixelFormat) -> (Gui, kiseki_time::Clock) {
    let clock = kiseki_time::World::new(1);
    let g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, format)),
        Theme::Graphite,
    )
    .expect("gui");
    // As connected: the controls that send are enabled.
    g.app().global::<ui::Session>().set_link(ui::LinkState::Up);
    (g, clock)
}

fn draw(name: &str, w: u32, h: u32, format: PixelFormat) -> Gui {
    let (mut g, _) = gui(w, h, format);
    let doc = model::read_doc(&fixture(name)).unwrap();
    let p = g.app().global::<ui::Printer>();
    model::apply(&doc, Some("hotend"), &p);
    // The fixed defaults, and nothing from the objects (no factors, no
    // part fan: the tiles show "–").
    model::choices(&kiseki_gui::defaults::Choices::default(), &p);
    model::apply_extra(Some(&doc), &kiseki_gui::msg::Extra::default(), &p);
    let d = g.render().unwrap().expect("a first frame");
    assert_eq!(
        d.pixels(),
        w as u64 * h as u64,
        "the first frame is drawn whole"
    );
    g
}

fn snapshot(file: &str, f: &Frame) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(file);
    let rgb = f.to_rgb8();
    if std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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

#[test]
fn home_printing_800x480() {
    let g = draw("printing", 800, 480, PixelFormat::Xrgb8888);
    snapshot("home-printing-800x480.png", g.frame());
}

#[test]
fn home_idle_800x480() {
    let g = draw("idle", 800, 480, PixelFormat::Xrgb8888);
    snapshot("home-idle-800x480.png", g.frame());
}

/// The small layout, in RGB565 (the usual depth of a small SPI panel).
#[test]
fn home_printing_320x240() {
    let g = draw("printing", 320, 240, PixelFormat::Rgb565);
    snapshot("home-printing-320x240.png", g.frame());
}

#[test]
fn home_idle_320x240() {
    let g = draw("idle", 320, 240, PixelFormat::Rgb565);
    snapshot("home-idle-320x240.png", g.frame());
}

type Change<'a> = Box<dyn Fn() + 'a>;

/// With nothing changed nothing is drawn; one value changed draws only
/// around it (each of the values that change while printing). The
/// renderer merges what changed into a few rectangles, so a heater's row
/// and its chip in the top bar together cover about a tenth of the
/// screen; a value inside a layout would redraw most of it.
#[test]
fn only_what_changed_is_drawn() {
    let mut g = draw("printing", 800, 480, PixelFormat::Xrgb8888);
    assert_eq!(g.render().unwrap(), None);
    let app = g.app().clone_strong();
    let p = app.global::<ui::Printer>();
    let doc = model::read_doc(&fixture("printing")).unwrap();
    // The heater first: the whole document is applied again, and only
    // the temperature differs from what is shown.
    let changes: Vec<(&str, Change)> = vec![
        (
            "heater",
            Box::new(|| {
                let mut d = doc.clone();
                d.heaters[0].temp = Some(245.06);
                model::apply(&d, Some("hotend"), &p);
            }),
        ),
        ("z offset", Box::new(|| p.set_z_offset("−0.060".into()))),
        ("remaining", Box::new(|| p.set_remaining("1:05".into()))),
        (
            "state",
            Box::new(|| p.set_state_text("Printing · 62% · 1:05 left".into())),
        ),
        ("percent", Box::new(|| p.set_percent("100".into()))),
        (
            "fact",
            Box::new(|| {
                p.set_fact_1(ui::Fact {
                    lead: "Line".into(),
                    value: "1234".into(),
                    tail: "of 5000".into(),
                })
            }),
        ),
        ("progress", Box::new(|| p.set_progress(0.9))),
    ];
    for (what, change) in changes {
        change();
        let d = g
            .render()
            .unwrap()
            .unwrap_or_else(|| panic!("{what}: a frame"));
        assert!(
            d.pixels() > 0 && d.pixels() < 800 * 480 / 8,
            "{what}: {:?}: {} pixels",
            d.rects,
            d.pixels()
        );
        assert_eq!(g.render().unwrap(), None, "{what}");
    }
}

/// A press shows on the button at once and goes when the finger lifts.
#[test]
fn a_press_shows() {
    let mut g = draw("printing", 800, 480, PixelFormat::Xrgb8888);
    // Inside the Pause button, left of its label.
    let (x, y) = (110.0, 425.0);
    let before = g.frame().rgb(x as u32, y as u32);
    g.dispatch(Input::Press { x, y });
    let d = g.render().unwrap().expect("the pressed state is drawn");
    assert!(d.pixels() < 800 * 480 / 4, "{:?}", d.rects);
    let pressed = g.frame().rgb(x as u32, y as u32);
    assert_ne!(before, pressed);
    g.dispatch(Input::Release { x, y });
    g.render().unwrap().expect("released");
    assert_eq!(g.frame().rgb(x as u32, y as u32), before);
}

/// Slint's time is the clock's: a 5 s Slint timer fires after 5 s of
/// virtual time, and between changes the loop sleeps without waking.
#[test]
fn slint_runs_in_virtual_time_and_sleeps_between_changes() {
    let (mut g, clock) = gui(320, 240, PixelFormat::Rgb565);
    let start = clock.now();
    let inbox = g.inbox();
    let fired = std::rc::Rc::new(std::cell::Cell::new(None));
    let f = fired.clone();
    let c = clock.clone();
    let quit = inbox.clone();
    slint::Timer::single_shot(Duration::from_secs(5), move || {
        f.set(Some(c.elapsed(start)));
        quit.quit();
    });
    g.run().unwrap();
    assert_eq!(fired.get(), Some(Duration::from_secs(5)));
    let s = g.stats();
    assert_eq!(s.frames, 1, "{s:?}");
    // The first pass and the timer's wake-up, nothing in between.
    assert!(s.wakes <= 3, "{s:?}");
}

/// A touch from another thread wakes the loop, which draws the press.
#[test]
fn a_touch_from_another_thread_wakes_the_loop() {
    let (mut g, clock) = gui(800, 480, PixelFormat::Xrgb8888);
    let doc = model::read_doc(&fixture("printing")).unwrap();
    model::apply(&doc, Some("hotend"), &g.app().global::<ui::Printer>());
    let inbox = g.inbox();
    let joiner = clock
        .spawn("toucher", {
            let clock = clock.clone();
            move || {
                clock.sleep(Duration::from_secs(1));
                inbox.input(Input::Press { x: 180.0, y: 425.0 });
                clock.sleep(Duration::from_secs(1));
                inbox.input(Input::Release { x: 180.0, y: 425.0 });
                clock.sleep(Duration::from_secs(1));
                inbox.quit();
            }
        })
        .unwrap();
    g.run().unwrap();
    joiner.join().unwrap();
    let s = g.stats();
    assert_eq!(s.frames, 3, "first, pressed, released: {s:?}");
}

/// The idle panel's title is words, not a Rust variant name.
#[test]
fn the_idle_title_is_words_for_every_summary() {
    use kiseki_api::Summary;
    let (g, _) = gui(320, 240, PixelFormat::Rgb565);
    let mut doc = model::read_doc(&fixture("idle")).unwrap();
    for (s, want) in [
        (Summary::ConfigError, "Config error"),
        (Summary::NoDevice, "No device"),
        (Summary::Connecting, "Connecting"),
        (Summary::Shutdown, "Shut down"),
    ] {
        doc.summary = s;
        doc.machine = None;
        model::apply(&doc, Some("hotend"), &g.app().global::<ui::Printer>());
        let t = g.app().global::<ui::Printer>().get_idle_title();
        assert_eq!(t.as_str(), want);
    }
}

/// A screen drawn as the session and the stop would leave it: the
/// document through the view, then `more` messages.
fn shown(name: &str, w: u32, h: u32, format: PixelFormat, more: Vec<UiMsg>) -> Gui {
    let (mut g, _) = gui(w, h, format);
    g.set_shell(Box::new(View::new(
        g.app(),
        &kiseki_time::World::new(1),
        None,
        None,
    )));
    let doc = model::read_doc(&fixture(name)).unwrap();
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    // As the session: the objects' extra first (the toolhead's heater),
    // then the state.
    g.message(UiMsg::Session(SessionUi::Extra(Box::new(
        kiseki_gui::msg::Extra {
            hotend: Some("hotend".into()),
            ..Default::default()
        },
    ))));
    g.message(UiMsg::Session(SessionUi::State(Box::new(doc))));
    g.message(UiMsg::Stop(StopUi::Line {
        up: true,
        why: None,
    }));
    for m in more {
        g.message(m);
    }
    g.render().unwrap();
    g
}

/// The stop armed: TAP AGAIN.
#[test]
fn stop_armed_800x480() {
    let g = shown(
        "printing",
        800,
        480,
        PixelFormat::Xrgb8888,
        vec![UiMsg::Stop(StopUi::Armed(true))],
    );
    snapshot("stop-armed-800x480.png", g.frame());
}

/// Halted: the red banner with the reason and Recover.
#[test]
fn halted_800x480() {
    let g = shown("halted", 800, 480, PixelFormat::Xrgb8888, vec![]);
    snapshot("halted-800x480.png", g.frame());
}

/// The small layout halted, with a stop that was NOT sent.
#[test]
fn halted_not_sent_480x272() {
    let g = shown(
        "halted",
        480,
        272,
        PixelFormat::Rgb565,
        vec![UiMsg::Stop(StopUi::NotSent {
            why: "no connection to the daemon".into(),
        })],
    );
    snapshot("halted-not-sent-480x272.png", g.frame());
}

/// The connection lost while printing: Disconnected, the values in the
/// secondary colour, the line saying why.
#[test]
fn lost_320x240() {
    let g = shown(
        "printing",
        320,
        240,
        PixelFormat::Rgb565,
        vec![UiMsg::Session(SessionUi::Link(Link::Lost {
            why: "the connection to the daemon was lost: reset".into(),
        }))],
    );
    snapshot("lost-320x240.png", g.frame());
}

/// The small layout in portrait: the bottom bar.
#[test]
fn home_printing_240x320() {
    let g = shown("printing", 240, 320, PixelFormat::Rgb565, vec![]);
    snapshot("home-printing-240x320.png", g.frame());
}

/// Before the daemon has answered.
#[test]
fn waiting_800x480() {
    let (mut g, _) = gui(800, 480, PixelFormat::Xrgb8888);
    g.set_shell(Box::new(View::new(
        g.app(),
        &kiseki_time::World::new(1),
        None,
        None,
    )));
    g.message(UiMsg::Session(SessionUi::Link(Link::Waiting {
        why: Some("/run/user/1000/kiseki.sock: No such file or directory".into()),
    })));
    g.render().unwrap();
    snapshot("waiting-800x480.png", g.frame());
}

/// The rail changes the screen: Heat while printing, no heater picked
/// (the pad's place says to tap one).
#[test]
fn the_rail_changes_the_screen() {
    let mut g = shown("printing", 800, 480, PixelFormat::Xrgb8888, vec![]);
    // Heat, on the medium rail.
    g.dispatch(Input::Press { x: 38.0, y: 330.0 });
    g.dispatch(Input::Release { x: 38.0, y: 330.0 });
    g.render().unwrap();
    assert_eq!(g.app().get_screen(), 3);
    snapshot("heat-800x480.png", g.frame());
}

/// The touch thread has ended: the stop is drawn as not working, and the
/// red line says so (it never closes).
#[test]
fn stop_unavailable_800x480() {
    let g = shown(
        "printing",
        800,
        480,
        PixelFormat::Xrgb8888,
        vec![UiMsg::Stop(StopUi::Armed(true)), UiMsg::Stop(StopUi::Ended)],
    );
    let n = g.app().global::<ui::Notice>();
    assert_eq!(n.get_text().as_str(), kiseki_gui::view::STOP_DEAD);
    assert!(!n.get_closable());
    assert_eq!(n.get_kind(), ui::NoticeKind::Fault);
    assert!(!g.app().global::<ui::Stop>().get_armed());
    snapshot("stop-unavailable-800x480.png", g.frame());
}

/// No touch input: the amber line says the stop cannot be tapped.
#[test]
fn no_touch_480x272() {
    let g = shown(
        "idle",
        480,
        272,
        PixelFormat::Rgb565,
        vec![UiMsg::Stop(StopUi::Touch(false))],
    );
    let n = g.app().global::<ui::Notice>();
    assert_eq!(n.get_text().as_str(), kiseki_gui::view::NO_TOUCH);
    assert_eq!(n.get_kind(), ui::NoticeKind::Warn);
    snapshot("no-touch-480x272.png", g.frame());
}

/// The guard disables Recover and the line's close button (drawn as
/// disabled) while it is on.
#[test]
fn halted_guarded_800x480() {
    let g = shown(
        "halted",
        800,
        480,
        PixelFormat::Xrgb8888,
        vec![
            UiMsg::Stop(StopUi::NotSent {
                why: "no connection to the daemon".into(),
            }),
            UiMsg::Stop(StopUi::Guard(true)),
        ],
    );
    assert!(g.app().global::<ui::Stop>().get_guard());
    snapshot("halted-guarded-800x480.png", g.frame());
}

/// A touch the touch thread forwarded while the guard was on meets the
/// guard, however late the screens' loop takes it: the guard on, a
/// near miss on Recover, and the guard's end 2 s later all wait for a
/// loop that was stuck meanwhile, then go through the real loop in one
/// batch. Recover does not act (its question does not open); once the
/// guard is off it does.
#[test]
fn a_touch_forwarded_under_the_guard_meets_it_however_late_the_loop() {
    let mut g = shown("halted", 800, 480, PixelFormat::Xrgb8888, vec![]);
    let asked = |g: &Gui| g.app().global::<ui::Ask>().get_key().to_string();
    // Recover's place on the halted banner (medium layout).
    let (x, y) = (720.0, 100.0);
    let inbox = g.inbox();
    inbox.post(UiMsg::Stop(StopUi::Guard(true)));
    inbox.input(Input::Press { x, y });
    inbox.input(Input::Release { x, y });
    inbox.post(UiMsg::Stop(StopUi::Guard(false)));
    let i2 = inbox.clone();
    inbox.task(move || i2.quit());
    g.run().unwrap();
    assert!(!g.app().global::<ui::Stop>().get_guard());
    assert_eq!(asked(&g), "", "Recover acted under the guard");
    // The same touch with the guard off: Recover asks (the touch is on
    // it).
    g.render().unwrap();
    g.dispatch(Input::Press { x, y });
    g.dispatch(Input::Release { x, y });
    assert_eq!(asked(&g), "recover");
}
