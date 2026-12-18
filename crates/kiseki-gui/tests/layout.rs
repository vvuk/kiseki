// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The settings file's `layout` blocks, random, valid and not, at a
//! display of each size class: the file always parses (never a panic),
//! the screens are always built from it, and on Home and Heat, with and
//! without a job and the halt banner, the stop is where its class puts
//! it, at least its minimum size, handed to the touch thread as drawn,
//! and drawn exactly as with no layout block (nothing covers it). Each
//! cell of a grid that was used lies clear of the stop (also the grid
//! while a line shows). At every class but the glance at least 5% of the
//! blocks give a grid of their own (the panels' least sizes are measured,
//! tests/minima.rs). One display size per test (one Slint platform per
//! process).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;

use kiseki_api::StateDoc;
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::Gui;
use kiseki_gui::settings as st;
use kiseki_gui::taps::Area;
use kiseki_gui::touch::{ToTouch, Touches};
use kiseki_gui::view::View;
use kiseki_gui::{layout, model, ui};
use slint::ComponentHandle as _;
use slint::Model as _;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

fn fixture(name: &str) -> StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

const PANELS: &[&str] = &[
    "job",
    "heaters",
    "live-tune",
    "machine",
    "tune-or-machine",
    "target",
    "jobs",
    "",
    "stop",
];

/// A random `layout` block, more often valid than not, for a display of
/// `w` x `h`.
fn block(r: &mut Rng, w: u32, h: u32) -> String {
    let this = format!("\"{w}x{h}\"");
    let name = match r.below(12) {
        0..=2 => this,
        3 => "\"glance\"".into(),
        4 => "\"small\"".into(),
        5 => "\"medium\"".into(),
        6 => "\"large\"".into(),
        7 => "\"strip\"".into(),
        8 => "\"800x480\"".into(),
        9 => r.pick(&["\"huge\"", "\"0x0\"", "5", "", "\"1x1\""]).into(),
        10 => format!("\"{h}x{w}\""),
        _ => "\"1024x600\"".into(),
    };
    let mut body = String::new();
    if r.below(3) == 0 {
        let rail = r.pick(&[
            "\"left\"",
            "\"bottom\"",
            "\"none\"",
            "\"default\"",
            "\"top\"",
            "3",
        ]);
        body.push_str(&format!(" rail {rail}\n"));
    }
    for screen in ["home", "heat"] {
        if r.below(3) == 0 {
            continue;
        }
        let cols = match r.below(8) {
            0 => String::new(),
            1 => " columns=0".into(),
            2 => " columns=5".into(),
            3 => " columns=\"x\"".into(),
            n => format!(" columns={}", n - 3),
        };
        body.push_str(&format!(" {screen}{cols} {{\n"));
        for _ in 0..r.below(6) {
            let p = r.pick(PANELS);
            let tall = r.pick(&["", "", " tall=#true", " tall=#false", " tall=1"]);
            body.push_str(&format!("  panel \"{p}\"{tall}\n"));
        }
        body.push_str(" }\n");
    }
    if r.below(10) == 0 {
        body.push_str(&format!(
            " {} 1\n",
            r.pick(&["move", "stop", "files", "bogus"])
        ));
    }
    format!("layout {name} {{\n{body}}}\n")
}

/// A pixel of the stop's own anti-aliased edges (a blend of its red and
/// white): a partial redraw may blend them a little differently.
fn edge(p: (u8, u8, u8)) -> bool {
    let (r, g, b) = p;
    p != (0xd1, 0x34, 0x38) && p != (255, 255, 255) && r >= 0xd0 && g.abs_diff(b) <= 6 && g >= 0x30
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

/// The stop's pixels.
fn pixels(g: &mut Gui, a: Area) -> Vec<(u8, u8, u8)> {
    g.render().unwrap();
    let f = g.frame();
    let mut v = Vec::new();
    for y in a.y as u32..(a.y + a.h) as u32 {
        for x in a.x as u32..(a.x + a.w) as u32 {
            v.push(f.rgb(x, y));
        }
    }
    v
}

/// The cells of Home's and Heat's grids, as the screens were handed them.
fn cells(g: &Gui) -> Vec<(i32, i32, i32, i32, i32, i32)> {
    let ar = g.app().global::<ui::Arrange>();
    let mut v = Vec::new();
    if ar.get_home_grid() {
        for c in ar.get_home().iter() {
            v.push((
                0,
                ar.get_home_cols(),
                ar.get_home_rows(),
                c.col,
                c.row,
                c.rows,
            ));
        }
    }
    if ar.get_heat_grid() {
        for c in ar.get_heat().iter() {
            v.push((
                1,
                ar.get_heat_cols(),
                ar.get_heat_rows(),
                c.col,
                c.row,
                c.rows,
            ));
        }
    }
    v
}

fn random_layouts(w: u32, h: u32, cases: u64, min_share: u64) {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let want_area = layout::stop_rect(w, h);
    let show = |g: &mut Gui, src: &str| -> Vec<Area> {
        let (set, diags) = st::parse(Path::new("/x/gui.kdl"), src);
        let touches = Touches::new(&kiseki_time::World::new(3));
        g.set_shell(Box::new(View::configured(
            g.app(),
            &clock,
            None,
            Some(touches.clone()),
            set.choices,
            diags.iter().map(st::line).collect(),
        )));
        g.message(UiMsg::Session(SessionUi::Link(Link::Up {
            printer: "p".into(),
        })));
        touches
            .drain()
            .into_iter()
            .filter_map(|e| match e {
                ToTouch::Area(a) => Some(a),
                _ => None,
            })
            .collect()
    };
    // What the stop looks like with no layout block, in each state.
    let docs = [fixture("idle"), fixture("printing"), fixture("halted")];
    let screens = [0, 3];
    let mut base = Vec::new();
    show(&mut g, "");
    let a = area(&g);
    assert_eq!((a.x, a.y, a.w, a.h), want_area);
    for d in &docs {
        g.message(UiMsg::Session(SessionUi::State(Box::new(d.clone()))));
        for s in screens {
            g.app().set_screen(s);
            base.push(pixels(&mut g, a));
        }
    }
    let mut used = 0;
    for case in 0..cases {
        let mut r = Rng::new(case + 1);
        let mut src = String::new();
        for _ in 0..1 + r.below(3) {
            src.push_str(&block(&mut r, w, h));
        }
        let handed = show(&mut g, &src);
        let a = area(&g);
        assert_eq!(
            (a.x, a.y, a.w, a.h),
            want_area,
            "{w}x{h} case {case}: the stop moved\n{src}"
        );
        assert!(a.w >= 80.0 && a.h >= 40.0, "{w}x{h} case {case}: {a:?}");
        assert_eq!(
            handed.last().copied(),
            Some(a),
            "{w}x{h} case {case}: the touch thread was not handed the drawn stop\n{src}"
        );
        let grid = cells(&g);
        // The screens got the arrangement resolved for this display, and
        // each of its cells is clear of the stop.
        let (set, _) = st::parse(Path::new("/x/gui.kdl"), &src);
        let (arr, _) = layout::resolve(&set.choices.layouts, (w, h), set.choices.home_macros.len());
        // A block's own grid (not the strip's built-in one).
        if arr.from.is_some()
            && ((arr.home.is_some() && src.contains(" home")) || arr.heat.is_some())
        {
            used += 1;
        }
        let mut want = Vec::new();
        for (scr, gr) in [(0, &arr.home), (1, &arr.heat)] {
            if let Some(gr) = gr {
                for c in &gr.cells {
                    want.push((
                        scr,
                        gr.columns as i32,
                        gr.rows as i32,
                        c.col as i32,
                        c.row as i32,
                        c.rows as i32,
                    ));
                }
            }
        }
        assert_eq!(grid, want, "{w}x{h} case {case}: the screens' grid\n{src}");
        let ar = layout::area(w, h, arr.rail);
        let la = layout::lined_area(w, h, arr.rail);
        for (scr, gr, ar) in [
            (0, &arr.home, ar),
            (0, &arr.home_lined, la),
            (1, &arr.heat, ar),
        ] {
            let Some(gr) = gr else { continue };
            for c in &gr.cells {
                let (cx, cy, cw, ch) = layout::cell_rect(ar, gr.columns, gr.rows, c);
                let (sx, sy, sw, sh) = want_area;
                let apart = cx + cw <= sx || sx + sw <= cx || cy + ch <= sy || sy + sh <= cy;
                assert!(
                    apart,
                    "{w}x{h} case {case}: screen {scr}'s cell ({cx}, {cy}, {cw}, {ch}) meets the stop\n{src}"
                );
                assert!(
                    cx >= 0.0 && cy >= 0.0 && cx + cw <= w as f32 && cy + ch <= h as f32,
                    "{w}x{h} case {case}: screen {scr}'s cell ({cx}, {cy}, {cw}, {ch}) leaves the picture\n{src}"
                );
            }
        }
        let mut i = 0;
        for d in &docs {
            g.message(UiMsg::Session(SessionUi::State(Box::new(d.clone()))));
            for s in screens {
                g.app().set_screen(s);
                let got = pixels(&mut g, a);
                let aw = a.w as usize;
                let differ: Vec<_> = got
                    .iter()
                    .zip(&base[i])
                    .enumerate()
                    .filter(|(_, (x, y))| x != y && !(edge(**x) && edge(**y)))
                    .take(5)
                    .map(|(k, (x, y))| (k % aw, k / aw, *x, *y))
                    .collect();
                assert!(
                    differ.is_empty(),
                    "{w}x{h} case {case}: the stop is drawn differently on screen {s} \
                     (x, y, got, want: {differ:?})\n{src}"
                );
                i += 1;
            }
        }
    }
    eprintln!("{w}x{h}: {cases} cases, {used} with a block's grid used");
    // Blocks are useful at every size class but the glance: a good share
    // of the random ones (about half name another display, a third no
    // grid, many a panel twice or none) give a grid.
    if layout::class(w, h) != layout::Class::Glance {
        assert!(
            used * 100 >= cases * min_share,
            "{w}x{h}: only {used} of {cases} blocks gave a grid (at least {min_share}% expected)"
        );
    } else {
        assert_eq!(used, 0, "{w}x{h}: a grid on the glance");
    }
}

macro_rules! sizes {
    ($($name:ident: $w:literal x $h:literal;)*) => {
        $(
            #[test]
            fn $name() {
                random_layouts($w, $h, 150, 5);
            }
        )*
    };
}

sizes! {
    layouts_160x160: 160 x 160;
    layouts_480x272: 480 x 272;
    layouts_240x320: 240 x 320;
    layouts_800x480: 800 x 480;
    layouts_1024x600: 1024 x 600;
    layouts_1920x360: 1920 x 360;
    layouts_600x1024: 600 x 1024;
}

/// The screens (ui/app.slint) and the layout code (src/layout.rs) put
/// the stop in the same place at every size: the class and the stop's
/// rectangle are computed in both, and must agree (the touch thread and
/// the layout block's checks use the Rust one). Sizes from 100 to 2400
/// wide and 90 to 1300 high, and each class's edges.
#[test]
fn the_screens_and_the_layout_agree_on_the_stop() {
    let clock = kiseki_time::World::new(1);
    let g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let mut sizes: Vec<(u32, u32)> = Vec::new();
    for w in (100..2400).step_by(23) {
        for h in (90..1300).step_by(19) {
            sizes.push((w, h));
        }
    }
    for (w, h) in [
        (219, 219),
        (220, 219),
        (219, 220),
        (220, 220),
        (900, 300),
        (899, 300),
        (900, 299),
        (960, 540),
        (959, 540),
        (960, 539),
        (640, 400),
        (639, 400),
        (640, 399),
        (1620, 540),
        (1619, 540),
    ] {
        sizes.push((w, h));
    }
    let app = g.app();
    for (w, h) in sizes {
        app.window().set_size(slint::PhysicalSize::new(w, h));
        let drawn = (
            app.get_stop_x(),
            app.get_stop_y(),
            app.get_stop_w(),
            app.get_stop_h(),
        );
        assert_eq!(
            drawn,
            layout::stop_rect(w, h),
            "{w}x{h} ({:?}): the screens and the layout code disagree",
            layout::class(w, h)
        );
        assert!(drawn.2 >= 80.0 && drawn.3 >= 40.0, "{w}x{h}: {drawn:?}");
        assert!(drawn.0 >= 0.0 && drawn.1 >= 0.0, "{w}x{h}: {drawn:?}");
        assert!(
            drawn.0 + drawn.2 <= w as f32 && drawn.1 + drawn.3 <= h as f32,
            "{w}x{h}: {drawn:?}"
        );
    }
}
