// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-gui`: the touchscreen front end (docs/proposals/gui-proposal.md).
//!
//! ```text
//! ks-gui --fixture FILE [--preview ADDR [--size WxH] [--format rgb565|xrgb8888]]
//!        [--fb DEVICE] [--theme graphite|paper]
//! ```
//!
//! Draws Home from a state document (a JSON file as `ks-tui`'s test
//! fixtures) on the framebuffer (`/dev/fb0` unless `--fb`), or with
//! `--preview` on a page served on loopback. There is no connection to
//! the daemon yet. Exit codes: 0 ended, 1 failed, 64 usage.
//!
//! The `ks-gui` binary links Slint under GPL-3.0 and is distributed under
//! GPL-3.0; its source files are MPL-2.0.
#![forbid(unsafe_code)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

use std::io::Write as _;
use std::path::PathBuf;

use clap::Parser;
use kiseki_gui::backend::Backend;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::Gui;
use kiseki_gui::{fbdev, model, preview};
use kiseki_term::Message;
use slint::ComponentHandle as _;

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "ks-gui",
    version,
    about = "The touchscreen front end of ks-printer, drawn on a Linux framebuffer. \
             This build draws Home from a state document and does not connect yet."
)]
struct Args {
    /// A state document (JSON) to draw (as ks-tui's test fixtures).
    #[arg(long, value_name = "FILE")]
    fixture: PathBuf,
    /// The framebuffer device.
    #[arg(
        long,
        value_name = "DEVICE",
        default_value = "/dev/fb0",
        conflicts_with = "preview"
    )]
    fb: PathBuf,
    /// Serve the screen on this loopback address instead (a page for a
    /// browser; mouse presses are touches), e.g. 127.0.0.1:8090.
    #[arg(long, value_name = "ADDR")]
    preview: Option<String>,
    /// The preview's size (the framebuffer's own size is used on a
    /// display).
    #[arg(long, value_name = "WxH", default_value = "800x480", value_parser = kiseki_gui::parse_size, requires = "preview")]
    size: (u32, u32),
    /// The preview's pixel format (as a display of that format draws).
    #[arg(long, value_enum, default_value = "xrgb8888", requires = "preview")]
    format: FormatArg,
    /// The colour theme.
    #[arg(long, value_enum, default_value = "graphite")]
    theme: Theme,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum FormatArg {
    Rgb565,
    Xrgb8888,
}

fn fail(m: Message) -> std::process::ExitCode {
    let mut e = kiseki_term::stderr();
    for l in m.prefixed("ks-gui").lines() {
        let _ = writeln!(e, "{l}");
    }
    std::process::ExitCode::FAILURE
}

fn main() -> std::process::ExitCode {
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e) => {
            let code = if e.use_stderr() { 64 } else { 0 };
            let _ = e.print();
            return std::process::ExitCode::from(code);
        }
    };
    let doc = match model::read_doc(&args.fixture) {
        Ok(d) => d,
        Err(e) => return fail(Message::error(e)),
    };
    let clock = kiseki_time::Clock::real();
    let (backend, server): (Box<dyn Backend>, _) = match &args.preview {
        Some(_) => {
            let format = match args.format {
                FormatArg::Rgb565 => PixelFormat::Rgb565,
                FormatArg::Xrgb8888 => PixelFormat::Xrgb8888,
            };
            let (b, s) = preview::Preview::new(args.size.0, args.size.1, format);
            (Box::new(b), Some(s))
        }
        None => match fbdev::Fbdev::open(&args.fb) {
            Ok(b) => {
                let i = b.info();
                if i.visible_assumed {
                    let m = Message::warning(format!(
                        "{}: sysfs names no visible size; drawing at the virtual size {}x{} \
                         (too tall on a double-buffered display)",
                        args.fb.display(),
                        i.width,
                        i.height
                    ));
                    let mut e = kiseki_term::stderr();
                    for l in m.prefixed("ks-gui").lines() {
                        let _ = writeln!(e, "{l}");
                    }
                }
                (Box::new(b), None)
            }
            Err(e) => {
                return fail(
                    Message::error(e.to_string())
                        .help("on a computer without a framebuffer: --preview 127.0.0.1:8090"),
                );
            }
        },
    };
    let mut gui = match Gui::new(clock, backend, args.theme) {
        Ok(g) => g,
        Err(e) => return fail(Message::error(e)),
    };
    model::apply(&doc, &gui.app().global::<kiseki_gui::ui::Printer>());
    if let (Some(s), Some(addr)) = (server, &args.preview) {
        match s.serve(addr, gui.inbox()) {
            Ok(at) => {
                let _ = writeln!(kiseki_term::stderr(), "ks-gui: preview on http://{at}/");
            }
            Err(e) => return fail(Message::error(format!("preview: {e}"))),
        }
    }
    match gui.run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => fail(Message::error(format!("display: {e}"))),
    }
}
