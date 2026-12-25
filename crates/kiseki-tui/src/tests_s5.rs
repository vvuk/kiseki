// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stage 5: every screen at every size and in every look (colour depths,
//! schemes, ASCII), text contrast on the drawn frames, the mouse against
//! the keys (a click does nothing or exactly what the key or control
//! under it does, and never sends), a click after the screen changed,
//! a resize in the middle of a question, a field or an operation, and
//! every tab usable at 80 x 24.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::dump::{self, DashFixture, Fixture};
use crate::mouse::{Hit, Mouse, MouseKind};
use crate::panel::PanelId;
use crate::shell::{self, Screen, Tab};
use crate::tests_dash::{Tui, app, sends};
use crate::theme::{self, Depth, Scheme, Theme};
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::time::{Duration, Instant};

fn now() -> Instant {
    kiseki_time::World::new(1).now()
}

/// Every screen the fixtures give: each Dashboard fixture on each tab,
/// the extra screens of stages 1 to 4 (zoom, question, field, `/` line
/// with its popup, key reference, Calibrate and Monitor states), the
/// Console fixtures.
pub(crate) fn screens(th: Theme, t: Instant) -> Vec<(String, Screen)> {
    let fx = dump::fixture_dir();
    let mut v = Vec::new();
    for f in DashFixture::ALL {
        for tab in Tab::ALL {
            let mut s = dump::dash(f, fx, th, t).unwrap();
            s.tab = tab;
            s.line_focus = tab == Tab::Console;
            v.push((format!("{}-{}", f.word(), tab.word()), s));
        }
    }
    v.extend(dump::dash_variants(fx, th, t).unwrap());
    v.extend(dump::stage2_variants(fx, th, t).unwrap());
    v.extend(dump::stage3_variants(fx, th, t).unwrap());
    v.extend(dump::stage4_variants(fx, th, t).unwrap());
    for f in Fixture::ALL {
        v.push((
            format!("console-{}", f.word()),
            dump::fixture(f, fx, th, t).unwrap(),
        ));
    }
    v
}

/// The looks: four depths, both schemes, ASCII.
fn looks() -> Vec<(&'static str, Theme)> {
    let light = Theme {
        scheme: Scheme::Light,
        ..Theme::dark()
    };
    vec![
        ("dark", Theme::dark()),
        ("light", light),
        ("dark-256", Theme::dark().at_depth(Depth::C256)),
        ("light-256", light.at_depth(Depth::C256)),
        ("16", Theme::dark().at_depth(Depth::C16)),
        ("light-16", light.at_depth(Depth::C16)),
        ("none", Theme::plain()),
        (
            "ascii",
            Theme {
                ascii: true,
                ..Theme::dark()
            },
        ),
        (
            "ascii-none",
            Theme {
                ascii: true,
                ..Theme::plain()
            },
        ),
    ]
}

/// The sizes at which the layout changes, and either side.
pub(crate) const THRESHOLDS: [(u16, u16); 12] = [
    (19, 5),
    (20, 1),
    (20, 4),
    (39, 12),
    (40, 12),
    (79, 23),
    (80, 24),
    (99, 27),
    (100, 28),
    (139, 31),
    (140, 32),
    (200, 60),
];

/// What every frame keeps: the pill and the STOP chip on the first row
/// from [`shell::MIN_WIDTH`] columns; every target and the cursor inside
/// the frame; the chip's target on the chip.
fn check_frame(name: &str, s: &Screen, b: &Buffer, d: &shell::Drawn) {
    let area = b.area;
    let at = format!("{name} {}x{}", area.width, area.height);
    for (r, h) in &d.hits.0 {
        assert!(
            r.x >= area.x
                && r.right() <= area.right()
                && r.y >= area.y
                && r.bottom() <= area.bottom(),
            "{at}: {h:?} at {r:?} outside the frame"
        );
    }
    if let Some(c) = d.cursor {
        assert!(area.contains(c), "{at}: cursor {c:?} outside");
    }
    if area.width < shell::MIN_WIDTH {
        assert!(d.hits.0.is_empty(), "{at}");
        return;
    }
    let row0 = dump::text(b)[0].clone();
    assert!(
        row0.contains("STOP") || row0.contains("AGAIN?"),
        "{at}: {row0}"
    );
    let pill = shell::pill(s).0;
    let head: String = pill.chars().take(4).collect();
    assert!(row0.contains(&head), "{at}: pill {pill:?} not in {row0}");
    let chip = d
        .hits
        .stop()
        .unwrap_or_else(|| panic!("{at}: no chip target"));
    let cells: String = (chip.x..chip.right())
        .map(|x| b[(x, chip.y)].symbol().to_string())
        .collect();
    assert!(
        cells.contains("STOP") || cells.contains("AGAIN?"),
        "{at}: chip target over {cells:?}"
    );
}

/// The colours of a frame fit its depth; ASCII leaves no drawing
/// character.
fn check_look(name: &str, th: &Theme, b: &Buffer) {
    let a = b.area;
    for y in a.top()..a.bottom() {
        for x in a.left()..a.right() {
            let c = &b[(x, y)];
            let at = || format!("{name} {}x{} ({x},{y}) {:?}", a.width, a.height, c);
            for col in [c.fg, c.bg] {
                let ok = match th.depth {
                    Depth::True => !matches!(col, Color::Indexed(_)),
                    Depth::C256 => matches!(col, Color::Indexed(16..) | Color::Reset),
                    Depth::C16 => !matches!(col, Color::Rgb(..) | Color::Indexed(_)),
                    Depth::None => col == Color::Reset,
                };
                assert!(ok, "{}", at());
            }
            if th.ascii {
                let sym = c.symbol();
                assert!(
                    !sym.chars()
                        .any(|ch| matches!(ch as u32, 0x2500..=0x259f | 0x2800..=0x28ff)
                            || theme::ascii_of(ch).is_some()),
                    "{}",
                    at()
                );
            }
        }
    }
}

/// Every screen at every size on a coarse grid from 1 x 1 to 200 x 60,
/// and at the thresholds: no panic, everything inside the frame, the pill
/// and the chip on the first row.
#[test]
fn every_screen_at_every_size_draws() {
    let t = now();
    let widths = [1u16, 2, 7, 19, 20, 21, 33, 40, 61, 80, 99, 120, 140, 200];
    let heights = [1u16, 2, 3, 4, 6, 8, 13, 24, 28, 33, 60];
    for (name, s) in screens(Theme::dark(), t) {
        for &w in &widths {
            for &h in &heights {
                let mut b = Buffer::empty(Rect::new(0, 0, w, h));
                let d = shell::draw(&mut b, &s, t);
                check_frame(&name, &s, &b, &d);
            }
        }
    }
}

/// Every look, every screen, at the thresholds: the same, and the
/// colours fit the depth.
#[test]
fn every_look_at_the_thresholds() {
    let t = now();
    for (look, th) in looks() {
        for (name, s) in screens(th, t) {
            let name = format!("{look} {name}");
            for (w, h) in THRESHOLDS {
                let mut b = Buffer::empty(Rect::new(0, 0, w, h));
                let d = shell::draw(&mut b, &s, t);
                check_frame(&name, &s, &b, &d);
                check_look(&name, &th, &b);
            }
        }
    }
}

/// The drawn frames, 24-bit and in 256 colours, in both schemes: every
/// letter and digit at least 4.5:1 against its background. Drawings
/// (blocks, braille, boxes) are lines and data, not text, and a space has
/// nothing to read.
#[test]
fn text_on_the_drawn_frames_has_contrast() {
    let t = now();
    let light = Theme {
        scheme: Scheme::Light,
        ..Theme::dark()
    };
    // One example per scheme, depth and colour pair.
    let mut worst: std::collections::BTreeMap<String, String> = Default::default();
    for th in [
        Theme::dark(),
        light,
        Theme::dark().at_depth(Depth::C256),
        light.at_depth(Depth::C256),
    ] {
        for (name, s) in screens(th, t) {
            for (w, h) in [(140u16, 42u16), (80, 24)] {
                let b = dump::render(&s, w, h, t);
                for y in 0..h {
                    for x in 0..w {
                        let c = &b[(x, y)];
                        if !c.symbol().chars().any(|ch| ch.is_alphanumeric()) {
                            continue;
                        }
                        let (mut fg, mut bg) = (
                            th.resolve(c.fg, true).unwrap(),
                            th.resolve(c.bg, false).unwrap(),
                        );
                        if c.modifier.contains(Modifier::REVERSED) {
                            (fg, bg) = (bg, fg);
                        }
                        let k = theme::contrast(fg, bg);
                        if k < theme::TEXT_CONTRAST {
                            worst
                                .entry(format!(
                                    "{:?} {:?} {fg:?} on {bg:?} {k:.2}",
                                    th.scheme, th.depth
                                ))
                                .or_insert_with(|| {
                                    format!(
                                        "{name} {w}x{h} ({x},{y}) {:?}: {}",
                                        c.symbol(),
                                        dump::text(&b)[y as usize].trim_end()
                                    )
                                });
                        }
                    }
                }
            }
        }
    }
    assert!(
        worst.is_empty(),
        "{} low-contrast colour pairs:\n{}",
        worst.len(),
        worst
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// What a click may change, as compared with the key.
#[derive(Debug, PartialEq)]
struct View {
    tab: Tab,
    board: Option<(usize, bool)>,
    help: bool,
    line_open: bool,
    line_focus: bool,
    popup: bool,
    question: bool,
    field: bool,
    scroll: usize,
}

fn view(a: &Tui) -> View {
    let s = &a.screen;
    View {
        tab: s.tab,
        board: s.board().map(|b| (b.focus, b.zoom)),
        help: s.help,
        line_open: s.line_open,
        line_focus: s.line_focus,
        popup: s.popup.is_some(),
        question: s.question.is_some(),
        field: s.field.is_some(),
        scroll: s.model.scroll,
    }
}

/// A frame to click on: the tab, the focused panel, zoomed, the key
/// reference, the `/` line.
#[derive(Debug, Clone, Copy)]
struct Setup {
    tab: Tab,
    focus: usize,
    zoom: bool,
    help: bool,
    line: bool,
}

fn set_up(a: &mut Tui, u: Setup) {
    let s = &mut a.screen;
    s.tab = u.tab;
    s.line_focus = u.tab == Tab::Console;
    s.line_open = u.line;
    s.popup = None;
    s.help = u.help;
    s.question = None;
    s.field = None;
    s.flash = None;
    s.model.scroll = 0;
    if let Some(b) = s.board_mut() {
        b.focus = u.focus.min(b.panels.len().saturating_sub(1));
        b.zoom = u.zoom;
    }
    a.settle();
}

fn down(x: u16, y: u16) -> Mouse {
    Mouse {
        kind: MouseKind::Down,
        x,
        y,
    }
}

fn up(x: u16, y: u16) -> Mouse {
    Mouse {
        kind: MouseKind::Up,
        x,
        y,
    }
}

/// The footer and dispatch property with the mouse: on every frame, a
/// click on a cell of each target (and on cells with none) does nothing,
/// or exactly what the key under it does (through the same path), or
/// what the control says (a tab, a panel's focus); it never sends a
/// request, and a control drawn disabled does nothing.
#[test]
fn a_click_does_what_the_key_or_control_under_it_does_and_never_sends() {
    let sizes = [(140u16, 42u16), (80, 24), (60, 20)];
    for f in [DashFixture::Printing, DashFixture::Halted] {
        for &(w, h) in &sizes {
            let (mut a, clock) = app(f, (w, h));
            let (mut b, _) = app(f, (w, h));
            for tab in Tab::ALL {
                for (zoom, help, line) in [
                    (false, false, false),
                    (true, false, false),
                    (false, true, false),
                    (false, false, true),
                ] {
                    for focus in [1usize] {
                        let u = Setup {
                            tab,
                            focus,
                            zoom,
                            help,
                            line,
                        };
                        set_up(&mut a, u);
                        a.draw();
                        // One cell per target, and every 23rd cell with
                        // none.
                        let mut cells: Vec<(u16, u16, Option<Hit>)> = Vec::new();
                        let mut seen: Vec<Hit> = Vec::new();
                        for y in 0..h {
                            for x in 0..w {
                                match a.hits().at(x, y).cloned() {
                                    Some(hit) if !seen.contains(&hit) => {
                                        seen.push(hit.clone());
                                        cells.push((x, y, Some(hit)));
                                    }
                                    None if (x + y * w) % 23 == 0 => cells.push((x, y, None)),
                                    _ => {}
                                }
                            }
                        }
                        for (x, y, hit) in cells {
                            let at = clock.now();
                            set_up(&mut a, u);
                            a.draw();
                            set_up(&mut b, u);
                            let ctx = format!("{f:?} {w}x{h} {u:?} ({x},{y}) {hit:?}");
                            let ra = a.mouse(down(x, y), at);
                            let ra2 = a.mouse(up(x, y), at + Duration::from_millis(80));
                            assert!(ra2.is_none(), "{ctx}: the release acted");
                            let rb = match &hit {
                                None | Some(Hit::Stop | Hit::Log | Hit::Off(_)) => None,
                                Some(Hit::Tab(t)) => b.handle(
                                    TermEvent::Key(Key::Alt(
                                        char::from_digit(t.key() as u32, 10).unwrap(),
                                    )),
                                    at,
                                ),
                                Some(Hit::Panel(tab, id) | Hit::Strip(tab, id)) => {
                                    let s = &mut b.screen;
                                    if *tab == s.tab
                                        && s.field.is_none()
                                        && s.question.is_none()
                                        && !s.line_open
                                        && !(s.tab == Tab::Console && s.line_focus)
                                        && let Some(bd) = s.board_mut()
                                        && bd.focused().is_some_and(|p| p.id() != *id)
                                    {
                                        bd.focus_on(*id);
                                        bd.zoom = false;
                                    }
                                    None
                                }
                                Some(Hit::Key(_, e)) => b.handle(*e, at),
                                Some(Hit::Overlay) => b.handle(TermEvent::Key(Key::Esc), at),
                            };
                            assert!(!sends(&ra), "{ctx}: a click sent {ra:?}");
                            assert_eq!(ra, rb, "{ctx}");
                            assert_eq!(view(&a), view(&b), "{ctx}");
                            if let Some(Hit::Off(_)) = hit {
                                assert_eq!(view(&a), {
                                    set_up(&mut b, u);
                                    view(&b)
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A click is resolved against the frame the user saw: when what was
/// under the pointer has changed since (another tab, the focus moved, a
/// zoom), it is dropped and says so.
#[test]
fn a_click_after_the_screen_changed_is_dropped() {
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.draw();
    // A panel's cell, then the tab changes before the click is read.
    let (x, y) = (70, 20);
    let before = a.hits().at(x, y).cloned();
    assert!(
        matches!(before, Some(Hit::Panel(Tab::Dashboard, _))),
        "{before:?}"
    );
    a.screen.tab = Tab::Machine;
    let r = a.mouse(down(x, y), clock.now());
    assert!(r.is_none());
    assert_eq!(a.screen.tab, Tab::Machine);
    assert!(
        a.screen
            .flash
            .as_deref()
            .unwrap_or("")
            .contains("click dropped"),
        "{:?}",
        a.screen.flash
    );
    // A footer key moved: "z zoom" was there, now zoomed, "Esc back".
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.draw();
    let z = a
        .hits()
        .0
        .iter()
        .find(|(_, h)| matches!(h, Hit::Key(k, _) if k == "z"))
        .map(|(r, _)| *r)
        .unwrap();
    a.screen.dash.zoom = true;
    a.mouse(down(z.x, z.y), clock.now());
    assert!(a.screen.dash.zoom, "the click acted on a key that moved");
    // The same click on the frame as drawn acts.
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.draw();
    a.mouse(down(z.x, z.y), clock.now());
    assert!(a.screen.dash.zoom);
}

/// A click never answers a question: anywhere (the footer's `y` and the
/// question's own row included, before and after the guard) it withdraws
/// the question and sends nothing.
#[test]
fn a_click_never_answers_a_question() {
    for after in [Duration::from_millis(100), Duration::from_millis(900)] {
        let (mut a, clock) = app(DashFixture::Printing, (140, 42));
        a.screen.dash.focus_on(PanelId::Job);
        let t0 = clock.now();
        let r = a.handle(TermEvent::Key(Key::Char('c')), t0);
        assert!(r.is_none());
        assert!(a.screen.question.is_some());
        a.draw();
        let rows = dump::text(a.terminal().backend().buffer());
        let (qy, line) = rows
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains("[y]") || l.contains(" y "))
            .map(|(i, l)| (i as u16, l.clone()))
            .unwrap();
        let qx = line.find('y').unwrap() as u16;
        for (x, y) in [(qx, qy), (5, rows.len() as u16 - 1), (70, 20)] {
            let (mut a, _) = app(DashFixture::Printing, (140, 42));
            a.screen.dash.focus_on(PanelId::Job);
            a.handle(TermEvent::Key(Key::Char('c')), t0);
            a.draw();
            let r = a.mouse(down(x, y), t0 + after);
            assert!(!sends(&r), "{r:?}");
            assert!(a.screen.question.is_none(), "({x},{y})");
            assert!(
                a.screen
                    .flash
                    .as_deref()
                    .unwrap_or("")
                    .contains("withdrawn")
            );
        }
    }
}

/// A resize in the middle of a question, a number field or an operation
/// keeps the mode and its target, through the one-panel and compact
/// sizes and back.
#[test]
fn a_resize_keeps_the_question_the_field_and_the_operation() {
    let sizes = [
        (140u16, 42u16),
        (80, 24),
        (60, 20),
        (20, 4),
        (99, 27),
        (140, 42),
    ];
    // The question.
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Job);
    a.handle(TermEvent::Key(Key::Char('c')), clock.now());
    let q = a.screen.question.clone().unwrap();
    for (w, h) in sizes {
        a.resize_for_test(w, h);
        a.handle(TermEvent::Resize, clock.now());
        a.draw();
        assert_eq!(a.screen.question.as_ref(), Some(&q), "{w}x{h}");
    }
    // The field.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Temps);
    a.handle(TermEvent::Key(Key::Char('t')), clock.now());
    a.handle(TermEvent::Key(Key::Char('5')), clock.now());
    let f = a.screen.field.as_ref().map(|f| (f.panel, f.text.clone()));
    assert!(f.is_some());
    for (w, h) in sizes {
        a.resize_for_test(w, h);
        a.handle(TermEvent::Resize, clock.now());
        a.draw();
        assert_eq!(
            a.screen.field.as_ref().map(|f| (f.panel, f.text.clone())),
            f,
            "{w}x{h}"
        );
    }
    // The operation.
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    crate::tests_s3::calibrating(&mut a, true, false);
    let op = a.screen.extra.op.as_ref().map(|o| (o.id, o.what.clone()));
    assert!(op.is_some());
    for (w, h) in sizes {
        a.resize_for_test(w, h);
        a.handle(TermEvent::Resize, clock.now());
        a.draw();
        assert_eq!(
            a.screen.extra.op.as_ref().map(|o| (o.id, o.what.clone())),
            op,
            "{w}x{h}"
        );
        let all = dump::text(a.terminal().backend().buffer()).join("\n");
        if w >= 80 && h >= 24 {
            assert!(all.contains("Ctrl-C"), "{w}x{h}:\n{all}");
        }
    }
}

/// Every tab is usable at 80 x 24: Tab reaches every shown panel, each
/// drawn whole under the strip with its keys, and a panel key acts.
#[test]
fn every_tab_is_usable_at_80x24() {
    for tab in Tab::ALL {
        if tab == Tab::Console {
            continue;
        }
        let (mut a, clock) = app(DashFixture::Printing, (80, 24));
        a.screen.tab = tab;
        a.screen.line_focus = false;
        // Which panels the config has (the load cell's tool: none here).
        let now = clock.now();
        crate::app::sync_for_dump(&mut a.screen, now);
        a.draw();
        let n = a
            .screen
            .board()
            .map_or(0, |b| b.shown.iter().filter(|s| **s).count());
        assert!(n > 0, "{tab:?}");
        let mut titles = Vec::new();
        for _ in 0..n {
            a.draw();
            let rows = dump::text(a.terminal().backend().buffer());
            let title = a
                .screen
                .board()
                .and_then(|b| b.focused())
                .map(|p| p.title())
                .unwrap();
            assert!(
                rows[2].contains(&format!("[{title}]")),
                "{tab:?}: {}",
                rows[2]
            );
            assert!(
                rows[3].contains(&format!("╭ {title}")),
                "{tab:?}: {}",
                rows[3]
            );
            assert!(rows[22].starts_with("╰"), "{tab:?}: {}", rows[22]);
            titles.push(title);
            a.handle(TermEvent::Key(Key::Tab), clock.now());
        }
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), n, "{tab:?}: {titles:?}");
    }
    // A panel key acts at 80 x 24 (pause on the Job panel).
    let (mut a, clock) = app(DashFixture::Printing, (80, 24));
    a.screen.dash.focus_on(PanelId::Job);
    let r = a.handle(TermEvent::Key(Key::Char('p')), clock.now());
    assert!(sends(&r), "{r:?}");
}

/// The wheel scrolls the Console's log; elsewhere it does nothing (a
/// panel's keys are never pressed by it).
#[test]
fn the_wheel_scrolls_the_log_only() {
    let (mut a, clock) = app(DashFixture::Printing, (100, 30));
    for i in 0..200 {
        a.say(kiseki_cli::console::Kind::Out, None, &format!("line {i}"));
    }
    a.screen.tab = Tab::Console;
    a.screen.line_focus = true;
    a.draw();
    let wheel = |k| Mouse {
        kind: k,
        x: 50,
        y: 10,
    };
    a.mouse(wheel(MouseKind::WheelUp), clock.now());
    assert_eq!(a.screen.model.scroll, crate::mouse::WHEEL_LINES);
    a.mouse(wheel(MouseKind::WheelDown), clock.now());
    assert_eq!(a.screen.model.scroll, 0);
    let (mut a, clock) = app(DashFixture::Idle, (140, 42));
    a.screen.dash.focus_on(PanelId::Toolhead);
    a.draw();
    for y in 0..42 {
        for x in (0..140).step_by(7) {
            let r = a.mouse(
                Mouse {
                    kind: MouseKind::WheelDown,
                    x,
                    y,
                },
                clock.now(),
            );
            assert!(r.is_none());
        }
    }
}

/// Two clicks on a panel within the double-click time zoom it, as `z`.
#[test]
fn a_double_click_zooms() {
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.draw();
    let t = clock.now();
    a.mouse(down(115, 10), t);
    a.mouse(up(115, 10), t + Duration::from_millis(50));
    let id = a.screen.dash.focused().map(|p| p.id());
    assert!(!a.screen.dash.zoom);
    a.draw();
    a.mouse(down(115, 10), t + Duration::from_millis(200));
    assert!(a.screen.dash.zoom);
    assert_eq!(a.screen.dash.focused().map(|p| p.id()), id);
    // Slower than the double-click time: focus only.
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.draw();
    let t = clock.now();
    a.mouse(down(115, 10), t);
    a.draw();
    a.mouse(down(115, 10), t + Duration::from_millis(500));
    assert!(!a.screen.dash.zoom);
}

/// A click on a dimmed footer key says why it is off (a job's reason has
/// no row in the panel), and sends nothing.
#[test]
fn a_click_on_a_dimmed_key_says_why() {
    let (mut a, clock) = app(DashFixture::Printing, (140, 42));
    a.screen.dash.focus_on(PanelId::Toolhead);
    a.draw();
    let x = (0..140)
        .find(|x| matches!(a.hits().at(*x, 41), Some(Hit::Off(_))))
        .unwrap();
    assert!(a.mouse(down(x, 41), clock.now()).is_none());
    let flash = a.screen.flash.clone().unwrap();
    assert!(flash.ends_with(crate::rules::JOB_WHY), "{flash}");
}
