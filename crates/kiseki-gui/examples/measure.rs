// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Frame times of Home through the memory back end, in real time.
//!
//! ```text
//! cargo run --release -p kiseki-gui --example measure -- 800x480 xrgb8888 [FIXTURE]
//! ```
//!
//! Prints the start-up (platform, screens, first frame), a full redraw
//! (the theme switched, every pixel changes) and a one-value change (the
//! Z offset; a heater's temperature), each the median and the worst of
//! 50 runs, with the pixels drawn; then what turning a whole frame by a
//! quarter costs (`rotate 90`, the copy the back end adds to every frame
//! it is sent). The screens are the binary's (the view, with the size's
//! own layout). One size per run: Slint keeps one platform per process.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    missing_docs
)]

use std::time::Duration;

use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::frame::{Frame, Rect};
use kiseki_gui::msg::{Link, SessionUi, UiMsg};
use kiseki_gui::palette::{self, Theme};
use kiseki_gui::platform::Gui;
use kiseki_gui::rotate::{self, Rotation};
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::ComponentHandle as _;

fn stats(name: &str, mut t: Vec<Duration>, px: u64) {
    t.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{name:<12} median {:>7.3} ms  worst {:>7.3} ms  pixels {px}",
        ms(t[t.len() / 2]),
        ms(t[t.len() - 1])
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (w, h) = kiseki_gui::parse_size(args.get(1).map_or("800x480", String::as_str)).unwrap();
    let format = match args.get(2).map_or("xrgb8888", String::as_str) {
        "rgb565" => PixelFormat::Rgb565,
        _ => PixelFormat::Xrgb8888,
    };
    let fixture = args.get(3).cloned().unwrap_or_else(|| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kiseki-tui/tests/fixtures/printing.json"
        )
        .into()
    });
    let clock = kiseki_time::Clock::real();
    let t0 = clock.now();
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, format)),
        Theme::Graphite,
    )
    .expect("gui");
    let t1 = clock.now();
    let doc = model::read_doc(std::path::Path::new(&fixture)).unwrap();
    let app = g.app().clone_strong();
    g.set_shell(Box::new(View::new(&app, &clock, None, None)));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(doc.clone()))));
    let d = g.render().unwrap().expect("first frame");
    let t2 = clock.now();
    println!("{w}x{h} {format:?}");
    println!(
        "start-up     platform+screens {:.3} ms  first frame {:.3} ms  pixels {}",
        (t1 - t0).as_secs_f64() * 1000.0,
        (t2 - t1).as_secs_f64() * 1000.0,
        d.pixels()
    );

    let pal = app.global::<ui::Palette>();
    let mut full = Vec::new();
    let mut px = 0;
    for i in 0..50 {
        let theme = if i % 2 == 0 {
            Theme::Paper
        } else {
            Theme::Graphite
        };
        palette::of(theme).apply(&pal);
        let s = clock.now();
        let d = g.render().unwrap().expect("frame");
        full.push(clock.elapsed(s));
        px = d.pixels();
    }
    palette::of(Theme::Graphite).apply(&pal);
    g.render().unwrap();
    stats("full redraw", full, px);

    let p = app.global::<ui::Printer>();
    let mut one = Vec::new();
    for i in 0..50 {
        p.set_z_offset(format!("−0.{:03}", i % 2 * 10 + 50).into());
        let s = clock.now();
        // The small layout shows no Z offset: nothing to draw.
        let d = g.render().unwrap();
        one.push(clock.elapsed(s));
        px = d.map_or(0, |d| d.pixels());
    }
    stats("z offset", one, px);

    let mut heat = Vec::new();
    let mut doc2 = doc.clone();
    for i in 0..50 {
        if let Some(h) = doc2.heaters.first_mut() {
            h.temp = Some(200.0 + i as f64 * 0.1);
        }
        let s = clock.now();
        g.message(UiMsg::Session(SessionUi::State(Box::new(doc2.clone()))));
        let d = g.render().unwrap();
        heat.push(clock.elapsed(s));
        px = d.map_or(0, |d| d.pixels());
    }
    stats("heater temp", heat, px);

    // A quarter turn of the whole frame.
    let src = Frame::new(w, h, format);
    let mut dst = Frame::new(h, w, format);
    let mut turn = Vec::new();
    for _ in 0..50 {
        let s = clock.now();
        rotate::copy_turned(Rotation::R90, &src, &mut dst, Rect { x: 0, y: 0, w, h });
        turn.push(clock.elapsed(s));
    }
    stats("rotate 90", turn, u64::from(w) * u64::from(h));
}
