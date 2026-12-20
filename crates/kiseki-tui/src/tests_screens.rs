// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shell drawn from the fixtures (state documents captured from the
//! simulator, `tests/fixtures/`) at the sizes of the proposal, against
//! the text snapshots in `tests/snapshots/` (colours are checked by the
//! style tests below, not by the snapshots). `KISEKI_UPDATE_SNAPSHOTS=1`
//! rewrites them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::dump::{self, DashFixture, Fixture};
use crate::shell::{Screen, Session, Tab};
use crate::theme::{self, Theme};
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use std::path::Path;
use std::time::Instant;

fn now() -> Instant {
    kiseki_time::World::new(1).now()
}

fn screen(f: Fixture, colour: bool) -> Screen {
    dump::fixture(f, dump::fixture_dir(), Theme::with_colour(colour), now()).unwrap()
}

const SIZES: [(u16, u16); 3] = [(140, 42), (100, 30), (80, 24)];

#[test]
fn shell_snapshots() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
    let update = std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some();
    let mut cases: Vec<(Fixture, (u16, u16))> = Vec::new();
    for f in Fixture::ALL {
        for s in SIZES {
            cases.push((f, s));
        }
    }
    cases.push((Fixture::Printing, (200, 60)));
    let mut failed = Vec::new();
    for (f, (w, h)) in cases {
        let b = dump::render(&screen(f, true), w, h, now());
        let got = dump::text(&b).join("\n") + "\n";
        let name = format!("{}-{w}x{h}.txt", f.word());
        let p = dir.join(&name);
        if update {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&p, &got).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&p).unwrap_or_default();
        if want != got {
            failed.push(format!("{name} differs from the snapshot:\n{got}"));
        }
    }
    assert!(
        failed.is_empty(),
        "{}\n(KISEKI_UPDATE_SNAPSHOTS=1 to accept)",
        failed.join("\n")
    );
}

fn find(b: &Buffer, s: &str) -> (u16, u16) {
    let rows = dump::text(b);
    for (y, r) in rows.iter().enumerate() {
        if let Some(i) = r.find(s) {
            let x = r[..i].chars().count();
            return (x as u16, y as u16);
        }
    }
    panic!("{s:?} not on screen:\n{}", rows.join("\n"));
}

/// The STOP chip, the HALTED banner, the armed hint: their colours, and
/// reverse video without colour.
#[test]
fn the_stop_and_halted_styles() {
    let b = dump::render(&screen(Fixture::Halted, true), 140, 42, now());
    let (x, y) = find(&b, "STOP ^\\^\\");
    assert_eq!(y, 0);
    assert_eq!(b[(x, y)].bg, theme::ESTOP.color());
    assert_eq!(b[(x, y)].fg, theme::STOP_TEXT);
    assert!(b[(x, y)].modifier.contains(Modifier::BOLD));
    let (x, y) = find(&b, " HALTED  emergency stop (api)");
    assert_eq!(y, 2, "the banner is under the tabs");
    assert_eq!(b[(x + 1, y)].bg, theme::ESTOP.color());
    assert_eq!(b[(x + 10, y)].bg, theme::FAULT_BG);
    let b = dump::render(&screen(Fixture::Halted, false), 140, 42, now());
    let (x, y) = find(&b, "STOP ^\\^\\");
    assert!(b[(x, y)].modifier.contains(Modifier::REVERSED));
    let (x, y) = find(&b, " HALTED  emergency stop");
    assert!(b[(x + 1, y)].modifier.contains(Modifier::REVERSED));
    // No colour at all without colour.
    for c in b.content() {
        assert_eq!(c.fg, ratatui::style::Color::Reset);
        assert_eq!(c.bg, ratatui::style::Color::Reset);
    }
    let b = dump::render(&screen(Fixture::Armed, true), 100, 30, now());
    let (x, y) = find(&b, "press Ctrl-\\ again to stop");
    assert_eq!(y, 0);
    assert_eq!(b[(x, y)].fg, theme::FAULT.color());
}

/// The top bar drops what does not fit in the proposal's order and never
/// the pill or the STOP chip.
#[test]
fn the_top_bar_drops_in_order() {
    let top = |f, w| dump::text(&dump::render(&screen(f, true), w, 30, now()))[0].clone();
    let wide = top(Fixture::Printing, 140);
    assert!(wide.contains("devices 1/1"), "{wide}");
    assert!(wide.contains("hotend 61/60"), "{wide}");
    for w in [80, 60, 40, 30, 20] {
        for f in Fixture::ALL {
            let t = top(f, w);
            assert!(
                t.trim_end().ends_with("STOP ^\\^\\")
                    || t.trim_end().ends_with("^\\ AGAIN?")
                    || t.contains("STOP (no link)")
                    || t.contains("AGAIN? down")
                    || (w < crate::shell::NARROW
                        && (t.trim_end().ends_with("STOP")
                            || t.trim_end().ends_with("AGAIN?")
                            || t.contains("STOP down"))),
                "{w}: {t}"
            );
        }
    }
    let narrow = top(Fixture::Printing, 80);
    assert!(narrow.contains("● printing 61%"), "{narrow}");
    assert!(!narrow.contains("devices"), "{narrow}");
    // While armed the hint has the room.
    let armed = top(Fixture::Armed, 80);
    assert!(armed.contains("press Ctrl-\\ again to stop"), "{armed}");
    assert!(armed.contains("● printing"), "{armed}");
}

/// Tabs not built say so; the tab strip has all seven, short names
/// below 100 columns.
#[test]
fn tabs_not_built_say_so() {
    let mut s = screen(Fixture::Idle, true);
    for t in Tab::ALL {
        s.tab = t;
        let rows = dump::text(&dump::render(&s, 140, 42, now()));
        let all = rows.join("\n");
        assert!(rows[1].contains(" 1 Dashboard "), "{}", rows[1]);
        assert!(rows[1].contains(" 7 Machine "), "{}", rows[1]);
        match t.not_built() {
            Some((stage, issue)) => {
                assert!(
                    all.contains(&format!("{} is not built yet.", t.names().0)),
                    "{all}"
                );
                assert!(
                    all.contains(&format!("TUI stage {stage} ({issue})")),
                    "{all}"
                );
            }
            None if t == Tab::Console => assert!(all.contains("kiseki> "), "{all}"),
            None => {
                let b = s.board_of(t).expect("a tab of panels");
                for p in &b.panels {
                    if p.shown(&s.cx(now())) {
                        assert!(all.contains(p.title()), "{t:?}: {}\n{all}", p.title());
                    }
                }
            }
        }
    }
    let rows = dump::text(&dump::render(&s, 99, 30, now()));
    assert!(rows[1].contains(" 1 Dash "), "{}", rows[1]);
}

#[test]
fn the_disconnected_screen() {
    let b = dump::render(&screen(Fixture::Disconnected, true), 140, 42, now());
    let rows = dump::text(&b);
    assert!(rows[0].contains("● no connection"), "{}", rows[0]);
    assert!(rows[0].ends_with(" STOP (no link) "), "{}", rows[0]);
    assert!(
        rows[2].contains("no connection to the daemon"),
        "{}",
        rows[2]
    );
    let (x, y) = find(&b, "no connection to the daemon");
    assert_eq!(b[(x, y)].bg, theme::WARN_BG);
    let mut s = screen(Fixture::Disconnected, true);
    s.session = Session::Connecting;
    let rows = dump::text(&dump::render(&s, 140, 42, now()));
    assert!(rows[0].contains("● connecting"), "{}", rows[0]);
}

/// No size panics, and the STOP chip is on every one that has a row.
#[test]
fn tiny_terminals_do_not_panic() {
    for f in Fixture::ALL {
        let mut s = screen(f, true);
        for i in 0..50 {
            s.model.push(
                kiseki_cli::console::Kind::Out,
                Some(i as f64),
                "a fairly long line of text",
                40,
            );
        }
        s.model.scroll = 1000;
        for (w, h) in [
            (1, 1),
            (5, 1),
            (10, 2),
            (20, 3),
            (30, 6),
            (49, 20),
            (79, 24),
            (80, 23),
            (200, 3),
            (300, 100),
        ] {
            let b = dump::render(&s, w, h, now());
            if w >= 16 {
                let r = &dump::text(&b)[0];
                assert!(r.contains("STOP") || r.contains("AGAIN?"), "{w}x{h}: {r}");
            }
        }
    }
}

/// Audit finding 18: no control character reaches a cell.
#[test]
fn control_characters_never_reach_the_terminal() {
    let mut s = screen(Fixture::Halted, false);
    s.model.push(
        kiseki_cli::console::Kind::Out,
        None,
        "a\u{1b}[2Jb\u{7}c\u{9b}d\te",
        80,
    );
    s.model.printer = "p\u{1b}]0;x\u{7}".into();
    if let Some(d) = s.model.doc.as_mut() {
        d.machine.as_mut().unwrap().reason = Some("r\u{1b}[31m".into());
    }
    for (w, h) in [(140, 42), (60, 10)] {
        let b = dump::render(&s, w, h, now());
        for c in b.content() {
            assert!(
                !c.symbol().chars().any(char::is_control),
                "{:?}",
                c.symbol()
            );
        }
        let all = dump::text(&b).join("\n");
        if w == 140 {
            assert!(all.contains("a\\x1b[2Jb\\x07c"), "{all}");
        }
    }
}

/// Review finding 16: the bidi and zero-width format characters (a
/// printer name with U+202E reads backwards on a bidi terminal) never
/// reach a cell either.
#[test]
fn bidi_and_zero_width_characters_never_reach_the_terminal() {
    let mut s = screen(Fixture::Printing, true);
    s.model.printer = "p\u{202e}rev\u{2066}iso\u{2069}\u{200b}zw\u{feff}".into();
    s.model.push(
        kiseki_cli::console::Kind::Out,
        None,
        "file \u{202d}x\u{200f}.gcode\u{2028}",
        80,
    );
    for (w, h) in [(140, 42), (60, 10)] {
        let b = dump::render(&s, w, h, now());
        for c in b.content() {
            assert!(
                !c.symbol().chars().any(crate::shell::unsafe_char),
                "{:?}",
                c.symbol()
            );
        }
    }
}

/// Review finding 5: a state that is not live (the session down,
/// connecting, or up without its first state yet) is drawn dimmed and
/// marked "last known", and is not trusted for the pill or the banner;
/// a live one is not.
#[test]
fn a_stale_state_is_dimmed_and_marked() {
    let cases = [
        (Session::Down("gone".into()), true, false, "no connection"),
        (Session::Connecting, true, false, "connecting"),
        (Session::Up, false, false, "waiting for the new state"),
        // Delta review finding 4: the objects stopped parsing.
        (Session::Up, false, true, "the state does not parse"),
    ];
    for (session, fresh, bad, why) in cases {
        let mut s = screen(Fixture::Halted, true);
        s.session = session.clone();
        s.state_fresh = fresh;
        s.state_bad = bad;
        let b = dump::render(&s, 140, 42, now());
        let rows = dump::text(&b);
        let all = rows.join("\n");
        assert!(
            all.contains(&format!("last known, {why}")),
            "{session:?}:\n{all}"
        );
        assert!(!rows[0].contains("HALTED"), "{session:?}: {}", rows[0]);
        assert!(
            !rows[2].contains("HALTED") && !rows[3].contains("HALTED"),
            "{session:?}: the banner from a stale state:\n{all}"
        );
        // The panel (here its thermal column) and the top bar's heaters
        // are dimmed.
        let (x, y) = find(&b, "thermal");
        assert_eq!(b[(x, y)].fg, theme::TEXT_3.color(), "{session:?}");
        let (x, y) = find(&b, "hotend ");
        let v = (x..x + 14).find(|&i| b[(i, y)].symbol().starts_with(|c: char| c.is_ascii_digit()));
        let v = v.expect("the hotend chip's value");
        assert_eq!(b[(v, y)].fg, theme::TEXT_3.color(), "{session:?}");
        // The compact view's heaters too.
        let b = dump::render(&s, 60, 20, now());
        let (x, y) = find(&b, "hotend ");
        assert_eq!(
            b[(x + 7, y)].fg,
            theme::TEXT_3.color(),
            "{session:?} compact"
        );
    }
    let b = dump::render(&screen(Fixture::Halted, true), 140, 42, now());
    let all = dump::text(&b).join("\n");
    assert!(!all.contains("last known"), "{all}");
    assert!(dump::text(&b)[0].contains("HALTED"));
}

/// Review finding 8 (rv-4, cut down): with a long stop note and alarm,
/// the pill's text and the STOP chip are on row 0 at every width of the
/// compact and the full view; no size panics.
#[test]
fn the_stop_note_never_covers_the_pill() {
    use crate::shell::Note;
    for f in [Fixture::Printing, Fixture::Halted, Fixture::Disconnected] {
        for variant in 0..2 {
            let mut s = screen(f, true);
            s.stop.note = Some(Note {
                text: "STOP sent, no answer in 2 s".into(),
                alarm: true,
                until: None,
            });
            s.stop.alarm = Some(Note {
                text: "STOP refused: x".into(),
                alarm: true,
                until: None,
            });
            if variant == 1 {
                s.stop.note = None;
                s.stop.armed_until = Some(now() + std::time::Duration::from_secs(1));
            }
            let pill = crate::shell::pill(&s).0;
            for w in crate::shell::MIN_WIDTH..=140u16 {
                for h in [5u16, 12, 23, 24, 30] {
                    let b = dump::render(&s, w, h, now());
                    let r0 = &dump::text(&b)[0];
                    assert!(
                        r0.contains("STOP") || r0.contains("AGAIN?"),
                        "{f:?} {w}x{h}: {r0}"
                    );
                    if w >= pill.chars().count() as u16 + 2 + 18 {
                        assert!(r0.contains(pill.as_str()), "{f:?} v{variant} {w}x{h}: {r0}");
                    }
                }
            }
        }
    }
}

/// The Dashboard in every fixture state at 140x42 and 100x30, and its
/// extra screens (zoom, question, refused number, `/` line and popup, key
/// reference), against `tests/snapshots/dash-*.txt`.
#[test]
fn dashboard_snapshots() {
    // One instant for the whole test: the history is placed before it.
    let t = now();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
    let fx = dump::fixture_dir();
    let update = std::env::var_os("KISEKI_UPDATE_SNAPSHOTS").is_some();
    let th = Theme::dark();
    let mut cases: Vec<(String, Screen)> = Vec::new();
    let mut failed = Vec::new();
    for (w, h) in [(140u16, 42u16), (100, 30)] {
        cases.clear();
        for f in DashFixture::ALL {
            cases.push((f.word().to_string(), dump::dash(f, fx, th, t).unwrap()));
        }
        cases.extend(dump::dash_variants(fx, th, t).unwrap());
        cases.extend(dump::stage2_variants(fx, th, t).unwrap());
        cases.extend(dump::stage3_variants(fx, th, t).unwrap());
        for (name, s) in &cases {
            let b = dump::render(s, w, h, t);
            let got = dump::text(&b).join("\n") + "\n";
            let name = format!("dash-{name}-{w}x{h}.txt");
            let p = dir.join(&name);
            if update {
                std::fs::write(&p, &got).unwrap();
                continue;
            }
            let want = std::fs::read_to_string(&p).unwrap_or_default();
            if want != got {
                failed.push(format!("{name} differs from the snapshot:\n{got}"));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{}\n(KISEKI_UPDATE_SNAPSHOTS=1 to accept)",
        failed.join("\n")
    );
}

/// The Dashboard at every size: no panic, the STOP chip on the top row.
#[test]
fn the_dashboard_at_any_size_does_not_panic() {
    let t = now();
    let fx = dump::fixture_dir();
    for f in DashFixture::ALL {
        let mut screens = vec![dump::dash(f, fx, Theme::dark(), t).unwrap()];
        screens.extend(
            dump::dash_variants(fx, Theme::plain(), t)
                .unwrap()
                .into_iter()
                .map(|v| v.1),
        );
        for s in &mut screens {
            for zoom in [false, true] {
                s.dash.zoom = zoom;
                for (w, h) in [
                    (1, 1),
                    (16, 3),
                    (60, 20),
                    (99, 27),
                    (100, 28),
                    (101, 29),
                    (139, 31),
                    (140, 32),
                    (160, 33),
                    (300, 100),
                ] {
                    let b = dump::render(s, w, h, t);
                    if w >= crate::shell::MIN_WIDTH {
                        let r = &dump::text(&b)[0];
                        assert!(r.contains("STOP") || r.contains("AGAIN?"), "{w}x{h}: {r}");
                    }
                }
            }
        }
    }
}

/// A disabled key is drawn crossed out in the footer and in its panel, in
/// colour and without.
#[test]
fn a_disabled_key_is_crossed_out() {
    let t = now();
    for colour in [true, false] {
        let fx = dump::fixture_dir();
        let mut s = dump::dash(DashFixture::Printing, fx, Theme::with_colour(colour), t).unwrap();
        s.dash.focus_on(crate::panel::PanelId::Job);
        let b = dump::render(&s, 140, 42, t);
        let rows = dump::text(&b);
        let y = 41;
        let x = rows[y].find(" r ").expect("r in the footer");
        let x = rows[y][..x].chars().count() as u16 + 1;
        assert!(b[(x, y as u16)].modifier.contains(Modifier::CROSSED_OUT));
        let x = rows[y].find(" p ").unwrap();
        let x = rows[y][..x].chars().count() as u16 + 1;
        assert!(!b[(x, y as u16)].modifier.contains(Modifier::CROSSED_OUT));
    }
}

/// Odd daemon names (wide characters, a bidi control, 255 bytes, a
/// leading dash, spaces) do not break the layout: on every stage 2 screen
/// at both sizes, each row's last cell is a border or blank, and no
/// control character reaches the buffer.
#[test]
fn odd_names_keep_the_layout() {
    let t = now();
    let fx = dump::fixture_dir();
    let mut all = dump::stage2_variants(fx, Theme::dark(), t).unwrap();
    all.extend(dump::stage3_variants(fx, Theme::dark(), t).unwrap());
    for (name, s) in all {
        for (w, h) in [(140u16, 42u16), (100, 30)] {
            let b = dump::render(&s, w, h, t);
            for y in 2..h - 1 {
                let last = b[(w - 1, y)].symbol().to_string();
                assert!(
                    ["│", "╮", "╯", " ", "╰", "╭"].contains(&last.as_str()),
                    "{name} {w}x{h} row {y}: last cell {last:?}"
                );
                for x in 0..w {
                    let c = b[(x, y)].symbol();
                    assert!(
                        !c.chars()
                            .any(|c| c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c)),
                        "{name} {w}x{h}: control character at {x},{y}"
                    );
                }
            }
        }
    }
}
