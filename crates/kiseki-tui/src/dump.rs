// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Screens for reviewers and tests: a drawn buffer as plain text (the
//! snapshots), as ANSI (`.ans`, for `cat` in a terminal) and as HTML (one
//! `<pre>` with inline colours), and the fixture screens the screens
//! example and the snapshot tests draw (docs/proposals/tui-proposal.md
//! section 11).

use crate::shell::{Note, Screen, Session, StopView, Tab};
use crate::theme::Theme;
use kiseki_api::StateDoc;
use kiseki_cli::console::Kind;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

/// The buffer as text, one string per row.
pub fn text(b: &Buffer) -> Vec<String> {
    (0..b.area.height)
        .map(|y| {
            (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn rgb(c: Color) -> Option<(u8, u8, u8)> {
    Some(match c {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Black => (0, 0, 0),
        Color::Red => (205, 49, 49),
        Color::Green => (13, 188, 121),
        Color::Yellow => (229, 229, 16),
        Color::Blue => (36, 114, 200),
        Color::Magenta => (188, 63, 188),
        Color::Cyan => (17, 168, 205),
        Color::Gray => (229, 229, 229),
        Color::DarkGray => (102, 102, 102),
        Color::White => (255, 255, 255),
        _ => return None,
    })
}

/// The buffer as ANSI escapes (24-bit colour), one line per row.
pub fn ansi(b: &Buffer) -> String {
    let mut o = String::new();
    for y in 0..b.area.height {
        let mut last = None;
        for x in 0..b.area.width {
            let c = &b[(x, y)];
            let key = (c.fg, c.bg, c.modifier);
            if last != Some(key) {
                o.push_str("\x1b[0");
                if let Some((r, g, bl)) = rgb(c.fg) {
                    let _ = write!(o, ";38;2;{r};{g};{bl}");
                }
                if let Some((r, g, bl)) = rgb(c.bg) {
                    let _ = write!(o, ";48;2;{r};{g};{bl}");
                }
                if c.modifier.contains(Modifier::BOLD) {
                    o.push_str(";1");
                }
                if c.modifier.contains(Modifier::DIM) {
                    o.push_str(";2");
                }
                if c.modifier.contains(Modifier::REVERSED) {
                    o.push_str(";7");
                }
                o.push('m');
                last = Some(key);
            }
            o.push_str(c.symbol());
        }
        o.push_str("\x1b[0m\n");
    }
    o
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The buffer as one HTML `<pre>` with inline styles (default colours:
/// `fg`, `bg`).
pub fn html(b: &Buffer, fg: (u8, u8, u8), bg: (u8, u8, u8)) -> String {
    let mut o = format!(
        "<pre style=\"font-family:monospace;line-height:1.2;color:rgb{fg:?};background:rgb{bg:?};display:inline-block;padding:4px\">"
    );
    for y in 0..b.area.height {
        let mut x = 0;
        while x < b.area.width {
            let c = &b[(x, y)];
            let key = (c.fg, c.bg, c.modifier);
            let mut run = String::new();
            while x < b.area.width && (b[(x, y)].fg, b[(x, y)].bg, b[(x, y)].modifier) == key {
                run.push_str(b[(x, y)].symbol());
                x += 1;
            }
            let (mut f, mut g) = (rgb(c.fg), rgb(c.bg));
            if c.modifier.contains(Modifier::REVERSED) {
                (f, g) = (g.or(Some(bg)), f.or(Some(fg)));
            }
            let mut st = String::new();
            if let Some(f) = f {
                let _ = write!(st, "color:rgb{f:?};");
            }
            if let Some(g) = g {
                let _ = write!(st, "background:rgb{g:?};");
            }
            if c.modifier.contains(Modifier::BOLD) {
                st.push_str("font-weight:bold;");
            }
            if c.modifier.contains(Modifier::DIM) {
                st.push_str("opacity:0.6;");
            }
            if st.is_empty() {
                o.push_str(&esc(&run));
            } else {
                let _ = write!(o, "<span style=\"{st}\">{}</span>", esc(&run));
            }
        }
        o.push('\n');
    }
    o.push_str("</pre>");
    o
}

/// The fixture states of the screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixture {
    /// Idle, connected.
    Idle,
    /// A job running.
    Printing,
    /// Halted by an emergency stop.
    Halted,
    /// The session lost; the stop line down too.
    Disconnected,
    /// Printing, after a first Ctrl-\ (the hint shown).
    Armed,
}

impl Fixture {
    /// Every fixture.
    pub const ALL: [Fixture; 5] = [
        Fixture::Idle,
        Fixture::Printing,
        Fixture::Halted,
        Fixture::Disconnected,
        Fixture::Armed,
    ];

    /// Its file-name word.
    pub fn word(self) -> &'static str {
        match self {
            Fixture::Idle => "idle",
            Fixture::Printing => "printing",
            Fixture::Halted => "halted",
            Fixture::Disconnected => "disconnected",
            Fixture::Armed => "armed",
        }
    }

    /// The state document it is drawn from (a file in `dir`).
    fn doc_file(self) -> &'static str {
        match self {
            Fixture::Idle | Fixture::Disconnected => "idle.json",
            Fixture::Printing | Fixture::Armed => "printing.json",
            Fixture::Halted => "halted.json",
        }
    }
}

/// The fixtures' directory in the source tree.
pub fn fixture_dir() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
}

/// A fixture state document from `dir`.
pub fn fixture_doc(dir: &Path, name: &str) -> Result<StateDoc, String> {
    let p = dir.join(name);
    let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
}

/// The screen of a fixture at `now` (the Console tab).
pub fn fixture(f: Fixture, dir: &Path, theme: Theme, now: Instant) -> Result<Screen, String> {
    let doc = fixture_doc(dir, f.doc_file())?;
    let mut s = Screen::new("ender3-skr-mini-test-fixture", theme, Tab::Console);
    s.daemon = Some("0.1.0".into());
    s.session = Session::Up;
    s.stop = StopView {
        link: true,
        ..StopView::default()
    };
    let t = doc.t_s;
    s.daemon_at = Some((t, now));
    let log: &[(Kind, f64, &str)] = match f {
        Fixture::Idle | Fixture::Disconnected => &[
            (
                Kind::Info,
                0.0,
                "connected to ender3-skr-mini-test-fixture (idle); `help` for commands, `quit` to leave",
            ),
            (Kind::Echo, 1.0, "status"),
            (Kind::Out, 1.0, "idle: machine ready, no job"),
        ],
        Fixture::Printing | Fixture::Armed => &[
            (Kind::Echo, 1.0, "enable"),
            (
                Kind::Event(kiseki_api::Level::Info),
                1.2,
                "[info] machine: motors enabled",
            ),
            (Kind::Echo, 2.0, "print cube.gcode"),
            (Kind::Out, 2.0, "job cube.gcode started"),
        ],
        Fixture::Halted => &[
            (Kind::Echo, 1.0, "G4 S600"),
            (
                Kind::Event(kiseki_api::Level::Error),
                3.0,
                "STOP sent (Ctrl-\\ twice)",
            ),
            (
                Kind::Event(kiseki_api::Level::Error),
                3.0,
                "[error] emergency stop requested",
            ),
            (Kind::Out, 3.0, "STOP sent: halted"),
            (Kind::Error, 3.0, "error: gcode.run: cancelled"),
        ],
    };
    for (k, ts, l) in log {
        s.model.push(*k, Some(t.min(*ts)), l, 120);
    }
    s.model.doc = Some(doc);
    s.state_fresh = true;
    match f {
        Fixture::Disconnected => {
            s.session =
                Session::Down("the connection to the daemon was lost: the daemon closed it".into());
            s.stop.link = false;
            s.model.push(
                Kind::Error,
                None,
                "connection lost: the connection to the daemon was lost: the daemon closed it; reconnecting every second",
                120,
            );
        }
        Fixture::Armed => {
            s.stop.armed_until = Some(now + Duration::from_millis(1200));
        }
        Fixture::Halted => {
            s.stop.note = Some(Note {
                text: "STOP sent: halted".into(),
                alarm: false,
                until: Some(now + Duration::from_secs(5)),
            });
        }
        _ => {}
    }
    Ok(s)
}

/// Draw `s` at `w` x `h`.
pub fn render(s: &Screen, w: u16, h: u16, now: Instant) -> Buffer {
    let mut b = Buffer::empty(Rect::new(0, 0, w, h));
    crate::shell::draw(&mut b, s, now);
    b
}
