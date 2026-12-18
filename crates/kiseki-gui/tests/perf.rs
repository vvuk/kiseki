// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The performance levels through the loop: `full` slides the number
//! pad's sheet in (an animation), `normal` shows it at once, `lite`
//! shows it at once and asks the daemon's values once a second, and
//! `auto` starts `normal` and steps down to `lite` on a slow full redraw
//! (frame times injected). At every level the stop is the same, and an
//! idle screen sleeps: no wake-up between changes. One Slint platform per
//! process: one level or size per test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::perf::Level;
use kiseki_gui::platform::Gui;
use kiseki_gui::view::View;
use kiseki_gui::{model, ui};
use slint::ComponentHandle as _;

fn fixture(name: &str) -> kiseki_api::StateDoc {
    model::read_doc(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../kiseki-tui/tests/fixtures/{name}.json")),
    )
    .unwrap()
}

fn gui(w: u32, h: u32, level: Level) -> (Gui, Arc<AtomicBool>, kiseki_time::Clock) {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(Memory::new(w, h, PixelFormat::Xrgb8888)),
        Theme::Graphite,
    )
    .unwrap();
    let slow = Arc::new(AtomicBool::new(false));
    g.set_performance(level, slow.clone());
    g.set_shell(Box::new(View::new(g.app(), &clock, None, None)));
    g.message(UiMsg::Session(SessionUi::Link(Link::Up {
        printer: "p".into(),
    })));
    g.message(UiMsg::Session(SessionUi::State(Box::new(fixture("idle")))));
    g.render().unwrap();
    (g, slow, clock)
}

/// The stop's place and size.
fn stop(g: &Gui) -> (f32, f32, f32, f32) {
    let a = g.app();
    (
        a.get_stop_x(),
        a.get_stop_y(),
        a.get_stop_w(),
        a.get_stop_h(),
    )
}

/// Open the number pad as a sheet over Home, drawn once.
fn open_pad(g: &mut Gui) {
    let p = g.app().global::<ui::Pad>();
    p.set_title("Hotend target".into());
    p.set_sheet(true);
    p.set_open(true);
    g.render().unwrap();
}

/// After the pad's first frame: is it still moving?
fn moving(g: &mut Gui, clock: &kiseki_time::Clock) -> bool {
    clock.sleep(Duration::from_millis(5));
    slint::platform::update_timers_and_animations();
    let anim = g.app().window().has_active_animations();
    let more = g.render().unwrap().is_some();
    anim || more
}

#[test]
fn full_slides_the_pad_in() {
    let (mut g, slow, clock) = gui(480, 272, Level::Full);
    let before = stop(&g);
    assert_eq!(g.performance(), Level::Full);
    assert!(g.app().global::<ui::Perf>().get_slide());
    assert!(!slow.load(Ordering::SeqCst));
    open_pad(&mut g);
    assert!(moving(&mut g, &clock), "full: the pad did not slide");
    // It comes to rest.
    clock.sleep(Duration::from_millis(300));
    slint::platform::update_timers_and_animations();
    g.render().unwrap();
    assert!(!g.app().window().has_active_animations());
    assert_eq!(stop(&g), before);
}

#[test]
fn normal_shows_the_pad_at_once() {
    let (mut g, slow, clock) = gui(480, 272, Level::Normal);
    let before = stop(&g);
    assert!(!g.app().global::<ui::Perf>().get_slide());
    assert!(!slow.load(Ordering::SeqCst));
    open_pad(&mut g);
    assert!(!moving(&mut g, &clock), "normal: the pad moved");
    assert_eq!(stop(&g), before);
}

#[test]
fn lite_does_not_animate_and_slows_the_values() {
    let (mut g, slow, clock) = gui(480, 272, Level::Lite);
    let before = stop(&g);
    assert!(!g.app().global::<ui::Perf>().get_slide());
    assert!(slow.load(Ordering::SeqCst), "lite: the values not slowed");
    open_pad(&mut g);
    assert!(!moving(&mut g, &clock), "lite: the pad moved");
    // A press shows at once (no transition).
    assert_eq!(stop(&g), before);
}

/// `auto`: normal until three of the last five full redraws (90 % of the
/// pixels or more, not the first frame) took over 50 ms; then lite for
/// good. Partial redraws, however slow, fast full ones and one slow full
/// one do not count.
#[test]
fn auto_steps_down_on_slow_full_redraws() {
    let (mut g, slow, clock) = gui(800, 480, Level::Auto);
    let before = stop(&g);
    let total = 800 * 480;
    assert_eq!(g.performance(), Level::Normal);
    assert!(!slow.load(Ordering::SeqCst));
    g.frame_timed(total, Duration::from_millis(10));
    g.frame_timed(total / 2, Duration::from_millis(200));
    g.frame_timed(total, Duration::from_millis(50));
    assert_eq!(g.performance(), Level::Normal, "not over 50 ms yet");
    g.frame_timed(total * 9 / 10, Duration::from_millis(51));
    assert_eq!(
        g.performance(),
        Level::Normal,
        "one slow frame does nothing"
    );
    g.frame_timed(total, Duration::from_millis(51));
    assert_eq!(g.performance(), Level::Normal, "nor two");
    g.frame_timed(total, Duration::from_millis(51));
    assert_eq!(g.performance(), Level::Lite);
    assert!(slow.load(Ordering::SeqCst));
    assert!(!g.app().global::<ui::Perf>().get_slide());
    for _ in 0..100 {
        g.frame_timed(total, Duration::from_millis(1));
    }
    assert_eq!(g.performance(), Level::Lite, "auto never steps back up");
    open_pad(&mut g);
    assert!(!moving(&mut g, &clock));
    assert_eq!(stop(&g), before);
}

/// A set level never changes, whatever the frames take.
#[test]
fn a_set_level_stays() {
    let (mut g, slow, _clock) = gui(800, 480, Level::Full);
    for _ in 0..5 {
        g.frame_timed(800 * 480, Duration::from_millis(500));
    }
    assert_eq!(g.performance(), Level::Full);
    assert!(!slow.load(Ordering::SeqCst));
}

/// An idle screen at the `full` level sleeps: 10 s with nothing changing
/// wake the loop no more than its first pass and the quit.
fn idle_sleeps(w: u32, h: u32) {
    let (mut g, _slow, clock) = gui(w, h, Level::Full);
    // The 500 ms waits of what appeared at the start are over.
    clock.sleep(Duration::from_millis(600));
    slint::platform::update_timers_and_animations();
    g.render().unwrap();
    let start = g.stats();
    let quit = g.inbox();
    slint::Timer::single_shot(Duration::from_secs(10), move || quit.quit());
    g.run().unwrap();
    let s = g.stats();
    assert!(s.wakes - start.wakes <= 3, "{w}x{h}: {start:?} then {s:?}");
    assert!(
        s.frames - start.frames <= 1,
        "{w}x{h}: {start:?} then {s:?}"
    );
}

#[test]
fn idle_sleeps_160x160() {
    idle_sleeps(160, 160);
}

#[test]
fn idle_sleeps_1024x600() {
    idle_sleeps(1024, 600);
}

#[test]
fn idle_sleeps_1920x360() {
    idle_sleeps(1920, 360);
}

/// A display slow to take a frame: its write takes 60 ms (virtual).
struct SlowDisplay {
    clock: kiseki_time::Clock,
}

impl kiseki_gui::backend::Backend for SlowDisplay {
    fn size(&self) -> (u32, u32) {
        (320, 240)
    }
    fn format(&self) -> PixelFormat {
        PixelFormat::Rgb565
    }
    fn present(
        &mut self,
        _frame: &kiseki_gui::frame::Frame,
        _rects: &[kiseki_gui::frame::Rect],
    ) -> std::io::Result<()> {
        self.clock.sleep(Duration::from_millis(60));
        Ok(())
    }
}

/// A frame's time is the whole frame: drawing it and handing it to the
/// display (on an SPI panel the write is the slow part).
#[test]
fn a_frame_is_timed_with_its_write() {
    let clock = kiseki_time::World::new(1);
    let mut g = Gui::new(
        clock.clone(),
        Box::new(SlowDisplay {
            clock: clock.clone(),
        }),
        Theme::Graphite,
    )
    .unwrap();
    g.set_shell(Box::new(View::new(g.app(), &clock, None, None)));
    assert!(g.render().unwrap().is_some());
    let took = g.stats().last_frame;
    assert!(
        took >= Duration::from_millis(60),
        "the write is not in the frame's time: {took:?}"
    );
}
