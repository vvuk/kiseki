// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The screens for reviewers (docs/proposals/tui-proposal.md section 11):
//! the Dashboard in every fixture state and its extra screens (zoom, the
//! question line, a number field, the `:` line with its popup, the key
//! reference), the Tune, Files, Machine, Calibrate and Monitor tabs, and
//! the Console tab of stage 0, at the sizes of the
//! proposal, in colour and without, drawn exactly as `ks-tui` draws them,
//! into `DIR` as `.ans` (ANSI, for `cat` in a terminal) and `.html`, with
//! an `index.html` holding them all.
//!
//! ```text
//! cargo run -p kiseki-tui --example screens -- DIR
//! ```
#![allow(clippy::print_stderr)]

use kiseki_tui::dump::{self, DashFixture, Fixture};
use kiseki_tui::shell::Screen;
use kiseki_tui::theme::{self, Theme};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SIZES: [(u16, u16); 3] = [(140, 42), (100, 30), (80, 24)];
const DASH_SIZES: [(u16, u16); 2] = [(140, 42), (100, 30)];

fn main() -> std::process::ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        let _ = writeln!(
            std::io::stderr(),
            "usage: cargo run -p kiseki-tui --example screens -- DIR"
        );
        return std::process::ExitCode::from(64);
    };
    match run(&dir) {
        Ok(n) => {
            let _ = writeln!(
                std::io::stderr(),
                "{n} screens in {} (index.html)",
                dir.display()
            );
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "screens: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

struct Out<'a> {
    dir: &'a Path,
    index: String,
    n: usize,
    now: Instant,
}

impl Out<'_> {
    fn shot(&mut self, name: &str, s: &Screen, w: u16, h: u16, colour: bool) -> Result<(), String> {
        self.shot_th(name, s, w, h, colour.then_some(s.theme))
    }

    /// One screen; the page's default colours from `th` (`None`: no
    /// colour, grey on black).
    fn shot_th(
        &mut self,
        name: &str,
        s: &Screen,
        w: u16,
        h: u16,
        th: Option<Theme>,
    ) -> Result<(), String> {
        let b = dump::render(s, w, h, self.now);
        let write = |ext: &str, body: &str| {
            let p = self.dir.join(format!("{name}.{ext}"));
            std::fs::write(&p, body).map_err(|e| format!("{}: {e}", p.display()))
        };
        write("ans", &dump::ansi(&b))?;
        let (fg, bg) = match th.filter(|t| t.colour) {
            Some(t) if t.depth == theme::Depth::C16 => ((0xd0, 0xd0, 0xd0), (0x10, 0x10, 0x10)),
            Some(t) => (t.rgb(theme::TEXT), t.rgb(theme::BG)),
            None => ((0xd0, 0xd0, 0xd0), (0x10, 0x10, 0x10)),
        };
        let pre = dump::html(&b, fg, bg);
        write(
            "html",
            &format!(
                "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{name}</title></head><body>{pre}</body></html>\n"
            ),
        )?;
        self.index += &format!("<h3 id=\"{name}\">{name}</h3>\n{pre}\n");
        self.n += 1;
        Ok(())
    }
}

fn run(dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let now = kiseki_time::World::new(1).now();
    let mut o = Out {
        dir,
        index: String::from(
            "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>ks-tui screens</title></head>\n\
             <body style=\"background:#222;color:#ddd;font-family:sans-serif\">\n<h1>ks-tui screens</h1>\n",
        ),
        n: 0,
        now,
    };
    let fx = dump::fixture_dir();
    for colour in [true, false] {
        let depth = if colour { "truecolor" } else { "none" };
        let th = Theme::with_colour(colour);
        o.index += &format!("<h2>Dashboard, colour: {depth}</h2>\n");
        for f in DashFixture::ALL {
            for (w, h) in DASH_SIZES {
                let s = dump::dash(f, fx, th, now)?;
                o.shot(
                    &format!("dash-{}-{w}x{h}-dark-{depth}", f.word()),
                    &s,
                    w,
                    h,
                    colour,
                )?;
            }
        }
        for (name, s) in dump::dash_variants(fx, th, now)? {
            for (w, h) in DASH_SIZES {
                o.shot(
                    &format!("dash-{name}-{w}x{h}-dark-{depth}"),
                    &s,
                    w,
                    h,
                    colour,
                )?;
            }
        }
        let s = dump::dash(DashFixture::Printing, fx, th, now)?;
        o.shot(
            &format!("dash-printing-80x24-dark-{depth}"),
            &s,
            80,
            24,
            colour,
        )?;
        o.index += &format!("<h2>Tune, Files and Machine tabs (stage 2), colour: {depth}</h2>\n");
        for (name, s) in dump::stage2_variants(fx, th, now)? {
            for (w, h) in DASH_SIZES {
                o.shot(&format!("s2-{name}-{w}x{h}-dark-{depth}"), &s, w, h, colour)?;
            }
        }
        o.index += &format!("<h2>Calibrate tab (stage 3), colour: {depth}</h2>\n");
        for (name, s) in dump::stage3_variants(fx, th, now)? {
            for (w, h) in DASH_SIZES {
                o.shot(&format!("s3-{name}-{w}x{h}-dark-{depth}"), &s, w, h, colour)?;
            }
        }
        o.index += &format!("<h2>Monitor tab (stage 4), colour: {depth}</h2>\n");
        for (name, s) in dump::stage4_variants(fx, th, now)? {
            for (w, h) in SIZES {
                o.shot(&format!("s4-{name}-{w}x{h}-dark-{depth}"), &s, w, h, colour)?;
            }
        }
        o.index += &format!("<h2>Console tab, colour: {depth}</h2>\n");
        for f in Fixture::ALL {
            for (w, h) in SIZES {
                let s = dump::fixture(f, fx, th, now)?;
                o.shot(
                    &format!("console-{}-{w}x{h}-dark-{depth}", f.word()),
                    &s,
                    w,
                    h,
                    colour,
                )?;
            }
        }
    }
    stage5(&mut o, now)?;
    o.index += "</body></html>\n";
    let p = dir.join("index.html");
    std::fs::write(&p, &o.index).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(o.n)
}

/// Stage 5: every tab at 80 x 24 (one panel at a time), the compact view
/// below it, and each look: light, 256 and 16 colours, none, ASCII.
fn stage5(o: &mut Out<'_>, now: Instant) -> Result<(), String> {
    use kiseki_tui::shell::Tab;
    use theme::{Depth, Scheme};
    let fx = dump::fixture_dir();
    let looks: [(&str, Theme); 7] = [
        ("dark", Theme::dark()),
        (
            "light",
            Theme {
                scheme: Scheme::Light,
                ..Theme::dark()
            },
        ),
        ("dark-256", Theme::dark().at_depth(Depth::C256)),
        (
            "light-256",
            Theme {
                scheme: Scheme::Light,
                ..Theme::dark().at_depth(Depth::C256)
            },
        ),
        ("dark-16", Theme::dark().at_depth(Depth::C16)),
        ("none", Theme::plain()),
        (
            "ascii",
            Theme {
                ascii: true,
                ..Theme::dark()
            },
        ),
    ];
    for (look, th) in looks {
        o.index += &format!("<h2>Stage 5: every tab at 80 x 24, {look}</h2>\n");
        for t in Tab::ALL {
            let mut s = dump::dash(DashFixture::Printing, fx, th, now)?;
            s.tab = t;
            s.line_focus = t == Tab::Console;
            let sizes: &[(u16, u16)] = if look == "dark" || look == "light" {
                &[(80, 24), (100, 30)]
            } else {
                &[(80, 24)]
            };
            for (w, h) in sizes {
                o.shot_th(
                    &format!("s5-{}-{w}x{h}-{look}", t.word()),
                    &s,
                    *w,
                    *h,
                    th.colour.then_some(th),
                )?;
            }
        }
        // The STOP chip armed by a first click.
        let mut s = dump::dash(DashFixture::Idle, fx, th, now)?;
        s.stop.chip_armed_until = Some(now + std::time::Duration::from_millis(1200));
        for (w, h) in [(140u16, 42u16), (79, 23), (40, 12)] {
            o.shot_th(
                &format!("s5-chip-armed-{w}x{h}-{look}"),
                &s,
                w,
                h,
                th.colour.then_some(th),
            )?;
        }
        let mut s = dump::dash(DashFixture::Halted, fx, th, now)?;
        s.tab = Tab::Dashboard;
        for (w, h) in [(140u16, 42u16), (79, 23), (40, 12), (20, 4)] {
            o.shot_th(
                &format!("s5-halted-{w}x{h}-{look}"),
                &s,
                w,
                h,
                th.colour.then_some(th),
            )?;
        }
    }
    Ok(())
}
