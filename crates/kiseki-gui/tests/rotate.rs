// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The stop under each rotation, at a display of each size class: the
//! picture is turned onto the display by the back end, and a touch on
//! the display is turned back by the touch mapping, so the stop's hit
//! area (the rectangle the screens hand the touch thread, in the
//! picture's pixels) is exactly where its red is on the display. The red
//! is found in the display's own frame (what the framebuffer is sent);
//! a raw touch on each edge of it, for every combination of the panel's
//! `swap-xy`, `invert-x` and `invert-y`, lands inside the hit area, and
//! one just outside the red lands outside it. One display size and
//! rotation per test (one Slint platform per process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::sync::{Arc, Mutex};

use kiseki_gui::backend::Backend;
use kiseki_gui::evdev_in::Mapping;
use kiseki_gui::frame::{Frame, PixelFormat, Rect};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::Gui;
use kiseki_gui::rotate::{Rotated, Rotation};
use kiseki_gui::taps::Area;
use kiseki_gui::touch::{ToTouch, Touches};
use kiseki_gui::view::View;
use kiseki_gui::{layout, ui};
use slint::ComponentHandle as _;

/// The stop's red.
const ESTOP: (u8, u8, u8) = (0xd1, 0x34, 0x38);

/// The display: keeps the last frame it was sent, whole.
struct Grab {
    size: (u32, u32),
    last: Arc<Mutex<Vec<(u8, u8, u8)>>>,
}

impl Backend for Grab {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> PixelFormat {
        PixelFormat::Xrgb8888
    }
    fn present(&mut self, frame: &Frame, _rects: &[Rect]) -> std::io::Result<()> {
        assert_eq!(
            (frame.width(), frame.height()),
            self.size,
            "a frame of another size"
        );
        let mut v = Vec::with_capacity((self.size.0 * self.size.1) as usize);
        for y in 0..frame.height() {
            for x in 0..frame.width() {
                v.push(frame.rgb(x, y));
            }
        }
        *self.last.lock().unwrap() = v;
        Ok(())
    }
}

/// Raw units per display pixel: a raw position is then a whole pixel
/// exactly (no rounding at the hit area's edges).
const PER: u32 = 16;

/// The device's raw ranges for a panel that swaps its axes or not.
fn ranges((dw, dh): (u32, u32), swap: bool) -> ((i32, i32), (i32, i32)) {
    let (a, b) = (((dw - 1) * PER) as i32, ((dh - 1) * PER) as i32);
    if swap {
        ((0, b), (0, a))
    } else {
        ((0, a), (0, b))
    }
}

/// The raw device position that a panel with these flags reports at the
/// display's pixel `(px, py)`.
fn raw_at(
    (dw, dh): (u32, u32),
    (swap, ix, iy): (bool, bool, bool),
    (px, py): (u32, u32),
) -> (i32, i32) {
    let (mut u, mut v) = (px, py);
    if ix {
        u = dw - 1 - u;
    }
    if iy {
        v = dh - 1 - v;
    }
    if swap {
        std::mem::swap(&mut u, &mut v);
    }
    ((u * PER) as i32, (v * PER) as i32)
}

fn turned(dw: u32, dh: u32, rot: Rotation) {
    let last: Arc<Mutex<Vec<(u8, u8, u8)>>> = Arc::default();
    let display = Grab {
        size: (dw, dh),
        last: last.clone(),
    };
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Rotated::new(Box::new(display), rot)),
        Theme::Graphite,
    )
    .unwrap();
    let (pw, ph) = rot.turn_size((dw, dh));
    let touches = Touches::new(&kiseki_time::World::new(3));
    g.set_shell(Box::new(View::new(
        g.app(),
        &clock,
        None,
        Some(touches.clone()),
    )));
    let handed: Vec<Area> = touches
        .drain()
        .into_iter()
        .filter_map(|e| match e {
            ToTouch::Area(a) => Some(a),
            _ => None,
        })
        .collect();
    let a = *handed.last().expect("no area handed to the touch thread");
    // The picture's class decides the stop's place (the class of the
    // turned size).
    let app = g.app().clone_strong();
    let (sx, sy, sw, sh) = layout::stop_rect(pw, ph);
    assert_eq!(
        (a.x, a.y, a.w, a.h),
        (sx, sy, sw, sh),
        "{dw}x{dh} {rot:?}: the hit area is not the class's stop ({:?})",
        layout::class(pw, ph)
    );
    assert_eq!(
        (
            app.get_stop_x(),
            app.get_stop_y(),
            app.get_stop_w(),
            app.get_stop_h()
        ),
        (a.x, a.y, a.w, a.h)
    );
    g.render().unwrap();
    let frame = last.lock().unwrap().clone();
    assert_eq!(
        frame.len(),
        (dw * dh) as usize,
        "nothing sent to the display"
    );
    let at = |x: u32, y: u32| frame[(y * dw + x) as usize];
    // The red's bounding box on the display.
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..dh {
        for x in 0..dw {
            if at(x, y) == ESTOP {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    assert!(x0 <= x1, "{dw}x{dh} {rot:?}: no red on the display");
    // The red, turned back, is the hit area to the pixel.
    let c0 = rot.to_picture((dw, dh), (x0 as f32, y0 as f32));
    let c1 = rot.to_picture((dw, dh), (x1 as f32, y1 as f32));
    let (rx0, rx1) = (c0.0.min(c1.0), c0.0.max(c1.0));
    let (ry0, ry1) = (c0.1.min(c1.1), c0.1.max(c1.1));
    assert_eq!(
        (rx0, ry0, rx1 + 1.0, ry1 + 1.0),
        (a.x, a.y, a.x + a.w, a.y + a.h),
        "{dw}x{dh} {rot:?}: the red turned back is not the hit area"
    );
    // Touches on the red's edges (clear of its rounded corners) and just
    // outside it, through the touch mapping, for each panel's flags.
    let inset = 10;
    let mid = ((x0 + x1) / 2, (y0 + y1) / 2);
    let inside = [
        (x0, mid.1),
        (x1, mid.1),
        (mid.0, y0),
        (mid.0, y1),
        (x0, y0 + inset),
        (x1, y1 - inset),
        (x0 + inset, y1),
        (x1 - inset, y0),
        mid,
    ];
    let mut outside = Vec::new();
    if x0 >= 2 {
        outside.push((x0 - 2, mid.1));
    }
    if x1 + 2 < dw {
        outside.push((x1 + 2, mid.1));
    }
    if y0 >= 2 {
        outside.push((mid.0, y0 - 2));
    }
    if y1 + 2 < dh {
        outside.push((mid.0, y1 + 2));
    }
    assert!(!outside.is_empty());
    for flags in (0..8).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0)) {
        let (rx, ry) = ranges((dw, dh), flags.0);
        let m = Mapping {
            x: rx,
            y: ry,
            size: (dw, dh),
            swap_xy: flags.0,
            invert_x: flags.1,
            invert_y: flags.2,
            rotate: rot,
            mt_only: false,
        };
        for &p in &inside {
            let (rx, ry) = raw_at((dw, dh), flags, p);
            let (x, y) = m.map(rx, ry);
            assert!(
                a.contains(x, y),
                "{dw}x{dh} {rot:?} {flags:?}: the red's ({}, {}) touched lands at ({x}, {y}), \
                 outside the hit area {a:?}",
                p.0,
                p.1
            );
        }
        for &p in &outside {
            let (rx, ry) = raw_at((dw, dh), flags, p);
            let (x, y) = m.map(rx, ry);
            assert!(
                !a.contains(x, y),
                "{dw}x{dh} {rot:?} {flags:?}: ({}, {}) outside the red lands at ({x}, {y}), \
                 inside the hit area {a:?}",
                p.0,
                p.1
            );
        }
    }
    // The picture's own size is the turned one.
    assert_eq!(
        (app.window().size().width, app.window().size().height),
        (pw, ph)
    );
    let _ = app.global::<ui::Stop>();
}

macro_rules! turns {
    ($($name:ident: $w:literal x $h:literal, $rot:ident;)*) => {
        $(
            #[test]
            fn $name() {
                turned($w, $h, Rotation::$rot);
            }
        )*
    };
}

turns! {
    glance_0: 160 x 160, R0;
    glance_90: 160 x 160, R90;
    glance_180: 160 x 160, R180;
    glance_270: 160 x 160, R270;
    small_0: 480 x 272, R0;
    small_90: 480 x 272, R90;
    small_180: 480 x 272, R180;
    small_270: 480 x 272, R270;
    medium_0: 800 x 480, R0;
    medium_90: 800 x 480, R90;
    medium_180: 800 x 480, R180;
    medium_270: 800 x 480, R270;
    large_0: 1024 x 600, R0;
    large_90: 1024 x 600, R90;
    large_180: 1024 x 600, R180;
    large_270: 1024 x 600, R270;
    strip_0: 1920 x 360, R0;
    strip_90: 1920 x 360, R90;
    strip_180: 1920 x 360, R180;
    strip_270: 1920 x 360, R270;
    glance_wide_90: 200 x 120, R90;
    portrait_small_270: 240 x 320, R270;
}

/// A display that shows only what it is handed, as `fbdev` does: its own
/// buffer, into which only the rectangles of each frame are copied (and
/// each rectangle must lie on the display).
struct Partial {
    size: (u32, u32),
    format: PixelFormat,
    shown: Arc<Mutex<Vec<(u8, u8, u8)>>>,
    /// The pixels each frame handed.
    covered: Arc<Mutex<Vec<u64>>>,
}

impl Backend for Partial {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn format(&self) -> PixelFormat {
        self.format
    }
    fn present(&mut self, frame: &Frame, rects: &[Rect]) -> std::io::Result<()> {
        let mut s = self.shown.lock().unwrap();
        self.covered
            .lock()
            .unwrap()
            .push(rects.iter().map(|r| u64::from(r.w * r.h)).sum());
        for r in rects {
            assert!(
                r.x + r.w <= self.size.0 && r.y + r.h <= self.size.1,
                "a rectangle off the display: {r:?}"
            );
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    s[(y * self.size.0 + x) as usize] = frame.rgb(x, y);
                }
            }
        }
        Ok(())
    }
}

fn fixture(name: &str) -> kiseki_api::StateDoc {
    kiseki_gui::model::read_doc(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

/// After partial redraws (the stop armed and disarmed, a state, another
/// screen), what a display that copies only the handed rectangles shows
/// equals the whole picture turned (by an independent reading of
/// "clockwise"), pixel for pixel: the rotated back end hands the turned
/// rectangles, each on the display, and leaves no stale pixel.
fn partial_updates(dw: u32, dh: u32, deg: u32, format: PixelFormat) {
    use kiseki_gui::msg::{Link, SessionUi, StopUi, UiMsg};
    let rot = Rotation::of_degrees(deg.into()).unwrap();
    // Nothing shown yet: a colour no screen draws.
    let shown = Arc::new(Mutex::new(vec![(255, 0, 255); (dw * dh) as usize]));
    let covered = Arc::new(Mutex::new(Vec::new()));
    let display = Partial {
        size: (dw, dh),
        format,
        shown: shown.clone(),
        covered: covered.clone(),
    };
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Rotated::new(Box::new(display), rot)),
        Theme::Graphite,
    )
    .unwrap();
    g.set_shell(Box::new(View::new(g.app(), &clock, None, None)));
    let (pw, ph) = rot.turn_size((dw, dh));
    let to_display = |(x, y): (u32, u32)| match deg {
        90 => (ph - 1 - y, x),
        180 => (pw - 1 - x, ph - 1 - y),
        270 => (y, pw - 1 - x),
        _ => (x, y),
    };
    let check = |g: &Gui, what: &str| {
        let s = shown.lock().unwrap();
        let f = g.frame();
        let mut differ = Vec::new();
        for y in 0..ph {
            for x in 0..pw {
                let (dx, dy) = to_display((x, y));
                if s[(dy * dw + dx) as usize] != f.rgb(x, y) {
                    differ.push((x, y));
                }
            }
        }
        assert!(
            differ.is_empty(),
            "{dw}x{dh} at {deg} ({format:?}), {what}: {} pixels differ from the whole \
             picture turned, the first at {:?}",
            differ.len(),
            differ.first()
        );
    };
    g.render().unwrap();
    check(&g, "the first frame");
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.render().unwrap();
    check(&g, "idle");
    for (what, armed) in [("the stop armed", true), ("the stop disarmed", false)] {
        g.message(UiMsg::Stop(StopUi::Armed(armed)));
        g.render().unwrap();
        check(&g, what);
    }
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture(
        "printing",
    )))));
    g.render().unwrap();
    check(&g, "printing");
    g.app().set_screen(3);
    g.render().unwrap();
    check(&g, "another screen");
    // Some of them were partial (else this tests nothing).
    let areas = covered.lock().unwrap().clone();
    assert!(
        areas.iter().skip(1).any(|a| *a < u64::from(dw * dh)),
        "{dw}x{dh} at {deg}: every frame was whole: {areas:?}"
    );
}

macro_rules! partial {
    ($($name:ident: $w:literal x $h:literal, $deg:literal, $fmt:ident;)*) => {
        $(
            #[test]
            fn $name() {
                partial_updates($w, $h, $deg, PixelFormat::$fmt);
            }
        )*
    };
}

partial! {
    partial_800x480_90_xrgb: 800 x 480, 90, Xrgb8888;
    partial_800x480_270_rgb565: 800 x 480, 270, Rgb565;
    partial_480x272_270_xrgb: 480 x 272, 270, Xrgb8888;
    partial_480x272_90_rgb565: 480 x 272, 90, Rgb565;
    partial_200x120_90_xrgb: 200 x 120, 90, Xrgb8888;
    partial_320x240_180_rgb565: 320 x 240, 180, Rgb565;
}
