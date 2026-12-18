// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-gui`: the touchscreen front end (docs/proposals/gui-proposal.md).
//!
//! ```text
//! ks-gui [--socket SOCK] [--fb DEVICE] [--touch DEVICE|auto|none]
//!        [--touch-swap-xy] [--touch-invert-x] [--touch-invert-y]
//!        [--backlight DIR|auto|none] [--theme graphite|paper]
//! ks-gui --preview ADDR [--size WxH] [--format rgb565|xrgb8888] ...
//! ks-gui --fixture FILE ...
//! ```
//!
//! Connects to `ks-printer` on its Unix socket and draws on the
//! framebuffer (`/dev/fb0` unless `--fb`), or with `--preview` on a page
//! served on loopback. `--fixture` draws a state document instead of a
//! session (the stop still has its own connection to the socket).
//! Exit codes: 0 ended, 1 failed, 64 usage.
//!
//! Threads: the screens' loop (this thread), the session, the touch
//! thread with the stop's own connection, the touch device's reader,
//! the backlight writer.
//!
//! The `ks-gui` binary links Slint under GPL-3.0 and is distributed under
//! GPL-3.0; its source files are MPL-2.0.
#![forbid(unsafe_code)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use kiseki_gui::backend::Backend;
use kiseki_gui::backlight::{self, Levels, Sysfs};
use kiseki_gui::dim::{DimTimes, Dimmer, LightReport};
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::msg::{Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::{Gui, TouchIn};
use kiseki_gui::session::{Requests, Session};
use kiseki_gui::touch::{LightOut, TouchCore, Touches};
use kiseki_gui::view::View;
use kiseki_gui::{evdev_in, fbdev, model, preview, session, touch};
use kiseki_term::Message;
use kiseki_tui::stop::StopLine;
use slint::ComponentHandle as _;

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "ks-gui",
    version,
    about = "The touchscreen front end of ks-printer, drawn on a Linux framebuffer."
)]
struct Args {
    /// The daemon's Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock).
    #[arg(long, value_name = "SOCK")]
    socket: Option<PathBuf>,
    /// Draw this state document (JSON, as ks-tui's test fixtures) instead
    /// of following the daemon (for development and pictures).
    #[arg(long, value_name = "FILE")]
    fixture: Option<PathBuf>,
    /// The framebuffer device.
    #[arg(
        long,
        value_name = "DEVICE",
        default_value = "/dev/fb0",
        conflicts_with = "preview"
    )]
    fb: PathBuf,
    /// The touch screen: an input event device, `auto` (a device that
    /// says it is a touch screen, else one that is no touchpad; looked
    /// for again while there is none) or `none`. The preview takes mouse
    /// presses instead.
    #[arg(long, value_name = "DEVICE", default_value = "auto")]
    touch: String,
    /// The touch panel's X is the display's Y (and the other way).
    #[arg(long)]
    touch_swap_xy: bool,
    /// Mirror the touch panel's X on the display (after the swap).
    #[arg(long)]
    touch_invert_x: bool,
    /// Mirror the touch panel's Y on the display (after the swap).
    #[arg(long)]
    touch_invert_y: bool,
    /// The backlight: a directory in /sys/class/backlight, `auto` (the
    /// only one there; none or several: no dimming) or `none`. A
    /// backlight that cannot be written is not dimmed.
    #[arg(long, value_name = "DIR", default_value = "auto")]
    backlight: String,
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

fn say(m: Message) {
    let mut e = kiseki_term::stderr();
    for l in m.prefixed("ks-gui").lines() {
        let _ = writeln!(e, "{l}");
    }
}

fn fail(m: Message) -> std::process::ExitCode {
    say(m);
    std::process::ExitCode::FAILURE
}

fn usage(m: Message) -> std::process::ExitCode {
    say(m);
    std::process::ExitCode::from(64)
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
    let doc = match &args.fixture {
        Some(f) => match model::read_doc(f) {
            Ok(d) => Some(d),
            Err(e) => return fail(Message::error(e)),
        },
        None => None,
    };
    let sock = match args.socket.clone().or_else(kiseki_api::default_socket) {
        Some(s) => s,
        None => {
            return usage(Message::error(format!(
                "{}: --socket SOCK",
                kiseki_api::NO_DEFAULT_SOCKET
            )));
        }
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
                    say(Message::warning(format!(
                        "{}: sysfs names no visible size; drawing at the virtual size {}x{} \
                         (too tall on a double-buffered display)",
                        args.fb.display(),
                        i.width,
                        i.height
                    )));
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
    let size = backend.size();
    let mut gui = match Gui::new(clock.clone(), backend, args.theme) {
        Ok(g) => g,
        Err(e) => return fail(Message::error(e)),
    };
    let inbox = gui.inbox();
    let touches = Touches::new(&clock);
    let requests = Requests::new(&clock);
    if doc.is_some() {
        say(Message::warning(
            "--fixture draws a fixture, but the stop is live: two taps halt the printer on the socket",
        ));
    }
    // The screens first: they hand the stop's place to the touch thread
    // now, before any touch can reach it.
    gui.set_shell(Box::new(View::new(
        gui.app(),
        &clock,
        doc.is_none().then(|| requests.clone()),
        Some(touches.clone()),
    )));

    // The backlight (none with the preview unless named). Nothing here
    // keeps ks-gui from starting: without a backlight it can write, the
    // screen is not dimmed and every touch acts.
    let light_dir = match args.backlight.as_str() {
        "none" => None,
        "auto" if args.preview.is_some() => None,
        "auto" => match Sysfs::find(std::path::Path::new(backlight::SYSFS)) {
            backlight::Found::None => None,
            backlight::Found::One(d) => Some(d),
            backlight::Found::Several(names) => {
                say(Message::warning(format!(
                    "{} holds several backlights ({}); no dimming (--backlight DIR names one)",
                    backlight::SYSFS,
                    names.join(", ")
                )));
                None
            }
        },
        d => Some(PathBuf::from(d)),
    };
    let report = Arc::new(LightReport::default());
    let light = match light_dir {
        None => None,
        Some(d) => match Sysfs::open(&d) {
            Ok(dev) => match backlight::start(&clock, dev, Levels::default(), report.clone(), |m| {
                say(Message::warning(format!("backlight: {m}")))
            }) {
                Ok(w) => Some(w),
                Err(e) => {
                    say(Message::warning(format!("backlight: {e}; no dimming")));
                    None
                }
            },
            Err(e) => {
                say(Message::warning(format!("backlight: {e}; no dimming")));
                None
            }
        },
    };

    // The touch thread and the stop's own connection.
    let dimmer = light
        .as_ref()
        .map(|_| Dimmer::new(DimTimes::default(), clock.now()));
    let core = TouchCore::new(
        StopLine::new(touch::socket_connector(&clock, sock.clone()), clock.now()),
        dimmer,
    )
    .with_light_report(report);
    let dimmed = core.dimmed();
    {
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        let l = light.clone();
        if let Err(e) = clock.spawn_daemon("ks-gui-touch", move || {
            touch::run(&c, core, &t, &i, l.as_ref().map(|w| w as &dyn LightOut));
        }) {
            return fail(Message::error(format!("touch thread: {e}")));
        }
    }

    // The touch device (none with the preview unless named: the preview
    // feeds touches itself).
    let source = match args.touch.as_str() {
        "none" => None,
        "auto" if args.preview.is_some() => None,
        "auto" => Some(evdev_in::Source::Auto),
        d => Some(evdev_in::Source::Path(PathBuf::from(d))),
    };
    let orient = evdev_in::Orientation {
        swap_xy: args.touch_swap_xy,
        invert_x: args.touch_invert_x,
        invert_y: args.touch_invert_y,
    };
    match source {
        Some(src) => {
            if let Err(e) = evdev_in::start(&clock, src, size, orient, touches.clone(), |n| match n
            {
                evdev_in::Note::Reading(what) => {
                    let _ = writeln!(kiseki_term::stderr(), "ks-gui: touch: reading {what}");
                }
                evdev_in::Note::Failed(why) => say(Message::warning(format!("touch: {why}"))),
            }) {
                return fail(Message::error(format!("touch reader: {e}")));
            }
        }
        // No touch input at all: the screens say the stop cannot be
        // tapped.
        None if args.preview.is_none() => touches.device(false),
        None => {}
    }

    match &doc {
        Some(d) => {
            gui.message(UiMsg::Session(SessionUi::Link(Link::Up {
                printer: model::printer_name(d),
            })));
            model::apply(d, &gui.app().global::<kiseki_gui::ui::Printer>());
        }
        None => {
            let s = Session::new(
                &clock,
                session::socket_connect(&clock, sock),
                inbox.clone(),
                Some(touches.clone()),
                requests,
                dimmed,
            );
            if let Err(e) = clock.spawn_daemon("ks-gui-session", move || s.run()) {
                return fail(Message::error(format!("session thread: {e}")));
            }
        }
    }

    if let (Some(s), Some(addr)) = (server, &args.preview) {
        match s.serve(addr, touches.clone() as Arc<dyn TouchIn>) {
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
