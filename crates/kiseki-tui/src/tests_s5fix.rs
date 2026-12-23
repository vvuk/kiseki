// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stage 5's review and fix round: the stop's two rules (Ctrl-\ twice,
//! the STOP chip clicked twice) under random mouse and key traffic, the
//! cause of a stop kept with its note, and random clicks that never act
//! on the machine. The core property and the click property are the
//! reviewer's (adopted with the chip's notes on their own channel).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::app::App;
use crate::dump::DashFixture;
use crate::input::{InEvent, InputCore, ToMain};
use crate::mouse::{ChipSpot, Mouse, MouseKind};
use crate::panel::PanelId;
use crate::shell::Tab;
use crate::stop::{StopLine, StopNote};
use crate::tests_dash::{Tui, app};
use kiseki_cli::client::Fail;
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use std::time::{Duration, Instant};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn down_line(now: Instant) -> StopLine {
    StopLine::new(Box::new(|| Err(Fail::no_daemon("refused (test)"))), now)
}

/// At the input core, a random mix of Ctrl-\ presses, wheel, motion,
/// left press/release/drag, other keys and resizes, at random gaps around
/// the 1.5 s window. Model: the keys fire iff the previous Ctrl-\ is
/// within 1.5 s and no key, press, release, drag or paste came between.
/// Wheel, motion and resize never disarm. (The reviewer's; the chip's
/// stops come as [`ToMain::Chip`], so every `ToMain::Stop(NotSent)` here
/// is the keys'.)
#[test]
fn core_stop_model_with_mouse_noise() {
    for seed in 1..400u64 {
        let mut r = Rng(seed * 0x9e37_79b9 + 7);
        let clock = kiseki_time::World::new(1);
        let mut t = clock.now();
        let spot = ChipSpot::new();
        spot.set(Some(Rect::new(60, 0, 11, 1)));
        let mut core = InputCore::with_mouse(down_line(t), true, spot.clone());
        let mut last: Option<Instant> = None;
        for step in 0..60 {
            let gap = match r.below(6) {
                0 => Duration::from_millis(r.below(30)),
                1 => Duration::from_millis(1490 + r.below(20)),
                2 => Duration::from_millis(r.below(1600)),
                _ => Duration::from_millis(r.below(400)),
            };
            t += gap;
            let k = r.below(9);
            let (x, y) = (r.below(80) as u16, r.below(3) as u16);
            let (ev, disarms, is_stop) = match k {
                0..=2 => (Some(InEvent::StopKey), false, true),
                3 => (
                    Some(InEvent::Mouse(Mouse {
                        kind: if r.below(2) == 0 {
                            MouseKind::WheelUp
                        } else {
                            MouseKind::WheelDown
                        },
                        x,
                        y,
                    })),
                    false,
                    false,
                ),
                4 => (Some(InEvent::Pass(None)), false, false),
                5 => (Some(InEvent::Pass(Some(TermEvent::Resize))), false, false),
                6 => (
                    Some(InEvent::Mouse(Mouse {
                        kind: [MouseKind::Down, MouseKind::Up, MouseKind::Drag]
                            [r.below(3) as usize],
                        x,
                        y,
                    })),
                    true,
                    false,
                ),
                7 => (
                    Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('a'))))),
                    true,
                    false,
                ),
                _ => (None, false, false),
            };
            let expect_fire = is_stop
                && last
                    .is_some_and(|l| t.saturating_duration_since(l) <= Duration::from_millis(1500));
            let out = core.step(ev.clone(), t);
            let keyfire = out
                .iter()
                .filter(|m| matches!(m, ToMain::Stop(StopNote::NotSent { .. })))
                .count();
            assert_eq!(
                keyfire,
                usize::from(expect_fire),
                "seed {seed} step {step} {ev:?} gap {gap:?} out {out:?}"
            );
            if is_stop {
                last = Some(t);
            } else if disarms {
                last = None;
            }
        }
    }
}

/// The STOP chip's rule against a model, under random traffic: a click
/// on the chip (press and release on it) fires iff the previous chip
/// click is within 1.5 s and nothing came between but the wheel, motion
/// or a resize that left the chip where it was. A key, Ctrl-\, a paste,
/// a click elsewhere, a press released off the chip, another button and
/// a chip that moved (drawn elsewhere after a resize) each disarm it.
#[test]
fn chip_stop_model_under_random_traffic() {
    let places = [Rect::new(60, 0, 11, 1), Rect::new(29, 0, 11, 1)];
    let (mut fires, mut arms) = (0, 0);
    for seed in 1..400u64 {
        let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
        let clock = kiseki_time::World::new(1);
        let mut t = clock.now();
        let spot = ChipSpot::new();
        let mut place = 0;
        spot.set(Some(places[place]));
        let mut core = InputCore::with_mouse(down_line(t), true, spot.clone());
        let mut last: Option<Instant> = None;
        for step in 0..60 {
            t += match r.below(5) {
                0 => Duration::from_millis(r.below(30)),
                1 => Duration::from_millis(1490 + r.below(20)),
                2 => Duration::from_millis(r.below(1600)),
                _ => Duration::from_millis(r.below(500)),
            };
            let chip = places[place];
            let on = (chip.x + r.below(11) as u16, 0);
            let off = (r.below(28) as u16, 1 + r.below(5) as u16);
            let m = |kind, (x, y): (u16, u16)| Some(InEvent::Mouse(Mouse { kind, x, y }));
            let k = r.below(12);
            // (events, a chip click, disarms the chip)
            let (evs, is_click, disarms) = match k {
                0..=3 => (
                    vec![m(MouseKind::Down, on), m(MouseKind::Up, on)],
                    true,
                    false,
                ),
                4 => (
                    vec![m(MouseKind::Down, off), m(MouseKind::Up, off)],
                    false,
                    true,
                ),
                5 => (
                    vec![m(MouseKind::Down, on), m(MouseKind::Up, off)],
                    false,
                    true,
                ),
                6 => (
                    vec![Some(InEvent::Disarm(Some(TermEvent::Key(Key::Char('a')))))],
                    false,
                    true,
                ),
                7 => (vec![Some(InEvent::StopKey)], false, true),
                8 => (vec![Some(InEvent::Paste("p".into()))], false, true),
                9 => (
                    vec![m(MouseKind::WheelUp, on), Some(InEvent::Pass(None))],
                    false,
                    false,
                ),
                10 => (
                    vec![Some(InEvent::Pass(Some(TermEvent::Resize)))],
                    false,
                    false,
                ),
                _ => {
                    // The main thread draws the chip elsewhere.
                    place = 1 - place;
                    spot.set(Some(places[place]));
                    (vec![None], false, true)
                }
            };
            let expect_fire = is_click
                && last
                    .is_some_and(|l| t.saturating_duration_since(l) <= Duration::from_millis(1500));
            let mut out = Vec::new();
            for e in evs.clone() {
                out.extend(core.step(e, t));
            }
            let fired = out
                .iter()
                .filter(|m| matches!(m, ToMain::Chip(StopNote::NotSent { .. })))
                .count();
            let armed = out
                .iter()
                .filter(|m| matches!(m, ToMain::Chip(StopNote::Armed { .. })))
                .count();
            assert_eq!(
                (fired, armed),
                (
                    usize::from(expect_fire),
                    usize::from(is_click && !expect_fire)
                ),
                "seed {seed} step {step} {evs:?} out {out:?}"
            );
            assert!(
                !out.iter()
                    .any(|m| matches!(m, ToMain::Stop(StopNote::NotSent { .. })))
                    || k == 7,
                "seed {seed} step {step}: a chip click fired the keys' stop: {out:?}"
            );
            fires += fired;
            arms += armed;
            if is_click {
                last = Some(t);
            } else if disarms {
                last = None;
            }
        }
    }
    assert!(fires > 500 && arms > 1000, "fires {fires}, arms {arms}");
}

/// Review finding 1: a chip stop that was NOT sent carries its cause in
/// its own note: the next stop, sent by the keys, is logged as the keys'.
#[test]
fn a_chip_stop_not_sent_does_not_label_a_later_key_stop() {
    let (tx, rx) = std::sync::mpsc::channel::<ToMain>();
    let clock = kiseki_time::World::new(1);
    let s = crate::dump::dash(
        DashFixture::Idle,
        crate::dump::fixture_dir(),
        crate::theme::Theme::dark(),
        clock.now(),
    )
    .unwrap();
    let mut a: Tui = App::with(
        Terminal::new(TestBackend::new(100, 30)).unwrap(),
        Box::new(rx),
        s,
        clock.clone(),
    );
    a.force_up();
    // Two clicks on the chip while the stop line is down.
    tx.send(ToMain::Chip(StopNote::NotSent {
        why: "line down".into(),
    }))
    .unwrap();
    while a.poll_input().is_some() {}
    // Later, Ctrl-\ twice, sent; then two clicks, sent.
    tx.send(ToMain::Stop(StopNote::Sent { at: clock.now() }))
        .unwrap();
    tx.send(ToMain::Chip(StopNote::Sent { at: clock.now() }))
        .unwrap();
    while a.poll_input().is_some() {}
    let log: Vec<String> = a.screen.model.log.iter().map(|e| e.text.clone()).collect();
    let stops: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("STOP ") || l.contains("NOT stopped"))
        .collect();
    assert_eq!(
        stops,
        vec![
            "Couldn't send emergency stop: printer NOT stopped (line down; the STOP chip clicked twice)",
            "STOP sent (Ctrl-\\ twice)",
            "STOP sent (the STOP chip clicked twice)",
        ],
        "log: {log:#?}"
    );
}

fn keys() -> Vec<Key> {
    let mut v = vec![
        Key::Tab,
        Key::Esc,
        Key::Enter,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Char('/'),
        Key::Char('?'),
        Key::Char('z'),
        Key::Char('t'),
        Key::Char('c'),
        Key::Char('x'),
        Key::Char('e'),
        Key::Char('h'),
        Key::Char('5'),
        Key::Char('a'),
        Key::Ctrl('c'),
        Key::Backspace,
    ];
    for d in '1'..='7' {
        v.push(Key::Char(d));
        v.push(Key::Alt(d));
    }
    v
}

/// Random sessions (every fixture, many sizes and resizes, random keys
/// that open fields, questions, the line, help, popups, operations),
/// random mouse events (any kind, any cell, frames drawn or not before
/// the click): a mouse event never returns an input (no send, no line,
/// no interrupt), never opens a question or a field, never changes one.
/// (The reviewer's.)
#[test]
fn random_clicks_never_act_on_the_machine() {
    let sizes = [
        (140u16, 42u16),
        (100, 28),
        (99, 27),
        (80, 24),
        (79, 23),
        (60, 20),
        (40, 12),
        (25, 6),
    ];
    let ks = keys();
    for seed in 1..=60u64 {
        let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
        let f = DashFixture::ALL[r.below(5) as usize];
        let (w, h) = sizes[r.below(sizes.len() as u64) as usize];
        let (mut a, clock) = app(f, (w, h));
        let mut t = clock.now();
        let (mut w, mut h) = (w, h);
        if r.below(3) == 0 {
            crate::tests_s3::calibrating(&mut a, true, false);
        }
        for step in 0..160 {
            t += Duration::from_millis(r.below(700));
            match r.below(10) {
                0..=3 => {
                    let k = ks[r.below(ks.len() as u64) as usize];
                    let _ = a.handle(TermEvent::Key(k), t);
                }
                4 => {
                    let (nw, nh) = sizes[r.below(sizes.len() as u64) as usize];
                    a.resize_for_test(nw, nh);
                    a.handle(TermEvent::Resize, t);
                    (w, h) = (nw, nh);
                }
                5 => a.draw(),
                _ => {
                    if r.below(2) == 0 {
                        a.draw();
                    }
                    let kind = [
                        MouseKind::Down,
                        MouseKind::Up,
                        MouseKind::Drag,
                        MouseKind::WheelUp,
                        MouseKind::WheelDown,
                    ][r.below(5) as usize];
                    let (x, y) = if r.below(3) > 0 && !a.hits().0.is_empty() {
                        let (rect, _) = &a.hits().0[r.below(a.hits().0.len() as u64) as usize];
                        (
                            rect.x + r.below(u64::from(rect.width)) as u16,
                            rect.y + r.below(u64::from(rect.height)) as u16,
                        )
                    } else {
                        (
                            r.below(u64::from(w) + 3) as u16,
                            r.below(u64::from(h) + 3) as u16,
                        )
                    };
                    let hit = a.hits().at(x, y).cloned();
                    let q0 = a.screen.question.is_some();
                    let f0 = a.screen.field.as_ref().map(|f| (f.panel, f.text.clone()));
                    let tab0 = a.screen.tab;
                    let res = a.mouse(Mouse { kind, x, y }, t);
                    let ctx = format!(
                        "seed {seed} step {step} {f:?} {w}x{h} {kind:?} ({x},{y}) {hit:?} tab {tab0:?}"
                    );
                    assert!(res.is_none(), "{ctx}: a click returned {res:?}");
                    if !q0 {
                        assert!(
                            a.screen.question.is_none(),
                            "{ctx}: a click opened a question"
                        );
                    }
                    let f1 = a.screen.field.as_ref().map(|f| (f.panel, f.text.clone()));
                    if f0.is_none() {
                        assert!(f1.is_none(), "{ctx}: a click opened a field {f1:?}");
                    } else if f1.is_some() {
                        assert_eq!(f0, f1, "{ctx}: a click changed the field");
                    }
                }
            }
        }
    }
}

/// A click on another panel while a number field is open does not move
/// the focus (the following Enter must land in the field's panel). (The
/// reviewer's.)
#[test]
fn a_click_on_a_panel_with_a_field_open_keeps_the_focus() {
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    a.handle(TermEvent::Key(Key::Char('t')), clock.now());
    a.handle(TermEvent::Key(Key::Char('5')), clock.now());
    assert!(a.screen.field.is_some());
    a.draw();
    let mut other = None;
    for y in 0..42 {
        for x in 0..140 {
            if let Some(crate::mouse::Hit::Panel(Tab::Dashboard, id)) = a.hits().at(x, y)
                && *id != PanelId::Temps
            {
                other = Some((x, y));
            }
        }
    }
    let (x, y) = other.unwrap();
    let t = clock.now() + Duration::from_secs(2);
    a.mouse(
        Mouse {
            kind: MouseKind::Down,
            x,
            y,
        },
        t,
    );
    a.mouse(
        Mouse {
            kind: MouseKind::Up,
            x,
            y,
        },
        t,
    );
    assert_eq!(
        a.screen.dash.focused().map(|p| p.id()),
        Some(PanelId::Temps)
    );
    assert!(a.screen.field.is_some());
}

/// Review finding 4: the terminal restore switches off each thing the TUI
/// switched on: every mouse mode, bracketed paste, raw mode (between
/// them), the alternate screen; and shows the cursor.
#[test]
fn the_restore_switches_everything_off() {
    let mut out = Vec::new();
    let mut raw_off = 0;
    crate::app::restore_to(&mut out, || raw_off += 1);
    let s = String::from_utf8(out).unwrap();
    assert_eq!(raw_off, 1);
    for off in [
        "\x1b[?1000l",
        "\x1b[?1002l",
        "\x1b[?1003l",
        "\x1b[?1006l",
        "\x1b[?2004l",
        "\x1b[?1049l",
        "\x1b[?25h",
    ] {
        assert!(s.contains(off), "{off:?} not in {s:?}");
    }
    // The mouse and the paste first; the screen last.
    let at = |p: &str| s.find(p).unwrap();
    assert!(at("\x1b[?1000l") < at("\x1b[?1049l") && at("\x1b[?2004l") < at("\x1b[?1049l"));
}

/// Review finding 4: taking the terminal turns on the alternate screen and
/// bracketed paste, and the mouse only when it is on (`--no-mouse`: no
/// mouse mode at all).
#[test]
fn the_mouse_is_turned_on_only_when_wanted() {
    let mut on = Vec::new();
    crate::app::enter(&mut on, true).unwrap();
    let on = String::from_utf8(on).unwrap();
    for p in ["\x1b[?1049h", "\x1b[?2004h", "\x1b[?1000h", "\x1b[?1006h"] {
        assert!(on.contains(p), "{p:?} not in {on:?}");
    }
    let mut off = Vec::new();
    crate::app::enter(&mut off, false).unwrap();
    let off = String::from_utf8(off).unwrap();
    assert!(
        off.contains("\x1b[?1049h") && off.contains("\x1b[?2004h"),
        "{off:?}"
    );
    for p in ["?1000h", "?1002h", "?1003h", "?1006h", "?1015h"] {
        assert!(!off.contains(p), "{p:?} in {off:?}");
    }
}

/// Review note 8: in 16 colours two lines of one chart that share a
/// colour are drawn with different glyphs (in 24-bit and 256 colours all
/// are braille).
#[test]
fn lines_that_share_a_colour_in_16_differ_by_glyph() {
    use crate::theme::{self, Depth, Theme};
    use ratatui::symbols::Marker;
    let toks: Vec<theme::Token> = (0..8).map(theme::series).collect();
    let th = Theme::dark().at_depth(Depth::C16);
    let m = th.line_markers(&toks);
    // ser-2 and ser-5 are both cyan, ser-3 and ser-6 both magenta.
    assert_eq!(m[2], Marker::Braille);
    assert_eq!(m[5], Marker::Bar);
    assert_eq!(m[3], Marker::Braille);
    assert_eq!(m[6], Marker::Bar);
    for (i, a) in toks.iter().enumerate() {
        for (j, b) in toks.iter().enumerate().skip(i + 1) {
            let same = Theme::dark().at_depth(Depth::C16).c16(*a) == th.c16(*b);
            assert!(!same || m[i] != m[j], "ser-{i} and ser-{j} look alike");
        }
    }
    for d in [Depth::True, Depth::C256] {
        let th = Theme::dark().at_depth(d);
        assert!(th.line_markers(&toks).iter().all(|m| *m == Marker::Braille));
    }
}

/// Review note 8: in 16 colours the HALTED label (white on red) is not on
/// a row of the same red: the banner's row is on the terminal's own
/// background.
#[test]
fn the_halted_label_stands_out_from_its_row_in_16_colours() {
    use crate::dump::{self, Fixture};
    use crate::theme::{Depth, Scheme, Theme};
    use ratatui::style::Color;
    let t = kiseki_time::World::new(1).now();
    for th in [
        Theme::dark().at_depth(Depth::C16),
        Theme {
            scheme: Scheme::Light,
            ..Theme::dark()
        }
        .at_depth(Depth::C16),
    ] {
        let s = dump::fixture(Fixture::Halted, dump::fixture_dir(), th, t).unwrap();
        let b = dump::render(&s, 140, 42, t);
        let rows = dump::text(&b);
        let y = rows.iter().position(|r| r.contains(" HALTED  ")).unwrap();
        let x = rows[y].find(" HALTED  ").unwrap() as u16;
        assert_eq!(b[(x + 1, y as u16)].bg, Color::Red);
        assert_eq!(b[(x + 1, y as u16)].fg, Color::White);
        assert_eq!(b[(x + 12, y as u16)].bg, Color::Reset, "{}", rows[y]);
    }
}
