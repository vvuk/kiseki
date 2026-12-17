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
        let b = dump::render(s, w, h, self.now);
        let write = |ext: &str, body: &str| {
            let p = self.dir.join(format!("{name}.{ext}"));
            std::fs::write(&p, body).map_err(|e| format!("{}: {e}", p.display()))
        };
        write("ans", &dump::ansi(&b))?;
        let (fg, bg) = if colour {
            (theme::TEXT.rgb, theme::BG.rgb)
        } else {
            ((0xd0, 0xd0, 0xd0), (0x10, 0x10, 0x10))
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
             <body style=\"background:#222;color:#ddd;font-family:sans-serif\">\n<h1>ks-tui screens (stage 2)</h1>\n",
        ),
        n: 0,
        now,
    };
    let fx = dump::fixture_dir();
    for colour in [true, false] {
        let depth = if colour { "truecolor" } else { "none" };
        let th = Theme { colour };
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
    o.index += "</body></html>\n";
    let p = dir.join("index.html");
    std::fs::write(&p, &o.index).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(o.n)
}
