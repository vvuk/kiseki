// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The screens for reviewers (docs/proposals/tui-proposal.md section 11):
//! every fixture state at every size, in colour and without, drawn
//! exactly as `ks-tui` draws them, into `DIR` as `.ans` (ANSI, for `cat`
//! in a terminal) and `.html`, with an `index.html` holding them all.
//!
//! ```text
//! cargo run -p kiseki-tui --example screens -- DIR
//! ```
#![allow(clippy::print_stderr)]

use kiseki_tui::dump::{self, Fixture};
use kiseki_tui::theme::{self, Theme};
use std::io::Write as _;
use std::path::PathBuf;

const SIZES: [(u16, u16); 3] = [(140, 42), (100, 30), (80, 24)];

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

fn run(dir: &std::path::Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let now = kiseki_time::World::new(1).now();
    let mut index = String::from(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>ks-tui screens</title></head>\n\
         <body style=\"background:#222;color:#ddd;font-family:sans-serif\">\n<h1>ks-tui screens (stage 0)</h1>\n",
    );
    let mut n = 0;
    for colour in [true, false] {
        let depth = if colour { "truecolor" } else { "none" };
        index += &format!("<h2>colour: {depth}</h2>\n");
        for f in Fixture::ALL {
            for (w, h) in SIZES {
                let s = dump::fixture(f, dump::fixture_dir(), Theme { colour }, now)?;
                let b = dump::render(&s, w, h, now);
                let name = format!("{}-{w}x{h}-dark-{depth}", f.word());
                let write = |ext: &str, body: &str| {
                    let p = dir.join(format!("{name}.{ext}"));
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
                index += &format!("<h3 id=\"{name}\">{name}</h3>\n{pre}\n");
                n += 1;
            }
        }
    }
    index += "</body></html>\n";
    let p = dir.join("index.html");
    std::fs::write(&p, index).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(n)
}
