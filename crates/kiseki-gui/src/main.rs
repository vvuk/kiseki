// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-gui`: the touchscreen front end (docs/proposals/gui-proposal.md).
//!
//! ```text
//! ks-gui [--socket SOCK] [--fb DEVICE] [--touch DEVICE|auto|none]
//!        [--touch-swap-xy] [--touch-invert-x] [--touch-invert-y]
//!        [--backlight DIR|auto|none] [--theme graphite|paper]
//!        [--fb-order rgb|bgr] [--rotate 0|90|180|270]
//!        [--performance full|normal|lite|auto]
//!        [--settings FILE] [--check-settings [--size WxH]]
//! ks-gui --preview ADDR [--size WxH] [--format rgb565|xrgb8888] ...
//! ks-gui --fixture FILE ...
//! ```
//!
//! Connects to `ks-printer` on its Unix socket and draws on the
//! framebuffer (`/dev/fb0` unless `--fb` or the settings file names
//! another), or with `--preview` on a page served on loopback.
//! `--fixture` draws a state document instead of a session (the stop
//! still has its own connection to the socket). The settings file
//! (`gui.kdl`, [`kiseki_gui::settings`]) is read at start; its problems
//! are warnings, never fatal; a flag given beats it. Exit codes: 0 ended,
//! 1 failed (`--check-settings`: the file has problems), 64 usage.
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
use kiseki_gui::backlight;
use kiseki_gui::frame::{ChannelOrder, PixelFormat};
use kiseki_gui::msg::{Link, SessionUi, UiMsg};
use kiseki_gui::palette::Theme;
use kiseki_gui::platform::TouchIn;
use kiseki_gui::session::{Requests, Session};
use kiseki_gui::settings as st;
use kiseki_gui::{evdev_in, fbdev, model, preview, session, start, touch};
use kiseki_term::Message;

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
    /// The framebuffer device (default: the settings file's, else
    /// /dev/fb0).
    #[arg(long, value_name = "DEVICE", conflicts_with = "preview")]
    fb: Option<PathBuf>,
    /// The colour order the panel is wired for: `rgb`, or `bgr` for one
    /// that shows red as blue (default: the settings file's, else rgb).
    /// In the preview, `bgr` shows the swapped picture the framebuffer
    /// would be sent.
    #[arg(long, value_name = "ORDER", value_parser = parse_order)]
    fb_order: Option<ChannelOrder>,
    /// The touch screen: an input event device, `auto` (a device that
    /// says it is a touch screen, else one that is no touchpad; looked
    /// for again while there is none) or `none` (default: the settings
    /// file's, else auto). The preview takes mouse presses instead.
    #[arg(long, value_name = "DEVICE")]
    touch: Option<String>,
    /// The touch panel's X is the display's Y (and the other way);
    /// `--touch-swap-xy=false` turns off the settings file's.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    touch_swap_xy: Option<bool>,
    /// Mirror the touch panel's X on the display (after the swap);
    /// `=false` turns off the settings file's.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    touch_invert_x: Option<bool>,
    /// Mirror the touch panel's Y on the display (after the swap);
    /// `=false` turns off the settings file's.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    touch_invert_y: Option<bool>,
    /// The backlight: a directory in /sys/class/backlight, `auto` (the
    /// only one there; none or several: no dimming) or `none` (default:
    /// the settings file's, else auto). A backlight that cannot be
    /// written is not dimmed.
    #[arg(long, value_name = "DIR")]
    backlight: Option<String>,
    /// Serve the screen on this loopback address instead (a page for a
    /// browser; mouse presses are touches), e.g. 127.0.0.1:8090.
    #[arg(long, value_name = "ADDR")]
    preview: Option<String>,
    /// The preview's size (default 800x480); with --check-settings, the
    /// display's to check the layout against (default: the
    /// framebuffer's). The framebuffer's own size is used on a display.
    #[arg(long, value_name = "WxH", value_parser = kiseki_gui::parse_size)]
    size: Option<(u32, u32)>,
    /// The preview's pixel format (as a display of that format draws).
    #[arg(long, value_enum, default_value = "xrgb8888", requires = "preview")]
    format: FormatArg,
    /// The colour theme (default: the settings file's, else graphite).
    #[arg(long, value_enum)]
    theme: Option<Theme>,
    /// Turn the picture clockwise on the display by 0, 90, 180 or 270
    /// degrees; touches are turned with it (default: the settings
    /// file's, else 0).
    #[arg(long, value_name = "DEGREES", value_parser = parse_rotate)]
    rotate: Option<kiseki_gui::rotate::Rotation>,
    /// The performance level: full (a sheet slides in), normal, lite
    /// (values once a second) or auto (normal, then lite if a full
    /// redraw takes over 50 ms) (default: the settings file's, else
    /// auto). The stop is the same at every level.
    #[arg(long, value_name = "LEVEL", value_parser = parse_level)]
    performance: Option<kiseki_gui::perf::Level>,
    /// The settings file (default $XDG_CONFIG_HOME/kiseki/gui.kdl, else
    /// ~/.config/kiseki/gui.kdl).
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
    /// Print the settings in force, where each comes from, and the
    /// settings file's problems, with what does not fit the display
    /// (--size, else the framebuffer's); exit 1 when there is any, else 0.
    #[arg(long)]
    check_settings: bool,
}

impl Args {
    /// The flags that beat the settings file.
    fn flags(&self) -> st::Flags {
        st::Flags {
            fb: self.fb.clone(),
            fb_order: self.fb_order,
            backlight: self.backlight.clone(),
            touch: self.touch.clone(),
            swap_xy: self.touch_swap_xy,
            invert_x: self.touch_invert_x,
            invert_y: self.touch_invert_y,
            theme: self.theme,
            rotate: self.rotate,
            performance: self.performance,
        }
    }
}

/// The settings file's path (named or the default) and whether it was
/// named.
fn settings_path(args: &Args) -> (Option<PathBuf>, bool) {
    match &args.settings {
        Some(p) => (Some(p.clone()), true),
        None => (
            st::default_path(
                std::env::var_os("XDG_CONFIG_HOME")
                    .as_deref()
                    .map(std::path::Path::new),
                std::env::var_os("HOME")
                    .as_deref()
                    .map(std::path::Path::new),
            ),
            false,
        ),
    }
}

fn parse_rotate(s: &str) -> Result<kiseki_gui::rotate::Rotation, String> {
    s.parse::<i64>()
        .ok()
        .and_then(kiseki_gui::rotate::Rotation::of_degrees)
        .ok_or_else(|| format!("{s:?}: one of 0, 90, 180, 270"))
}

fn parse_order(s: &str) -> Result<ChannelOrder, String> {
    ChannelOrder::WORDS
        .iter()
        .find(|(w, _)| *w == s)
        .map(|(_, o)| *o)
        .ok_or_else(|| format!("{s:?}: one of rgb, bgr"))
}

fn parse_level(s: &str) -> Result<kiseki_gui::perf::Level, String> {
    kiseki_gui::perf::Level::WORDS
        .iter()
        .find(|(w, _)| *w == s)
        .map(|(_, l)| *l)
        .ok_or_else(|| format!("{s:?}: one of full, normal, lite, auto"))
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
    if args.size.is_some() && args.preview.is_none() && !args.check_settings {
        return usage(Message::error(
            "--size is for --preview or --check-settings (a display's size is its framebuffer's)",
        ));
    }
    let preview_size = args.size.unwrap_or((800, 480));
    let (spath, named) = settings_path(&args);
    let (file, diags) = match &spath {
        Some(p) => st::load(p, named),
        None => (st::Settings::default(), vec![]),
    };
    let set = file.with_flags(&args.flags());
    if args.check_settings {
        let mut out = std::io::stdout();
        let _ = writeln!(
            out,
            "settings file: {}",
            spath
                .as_deref()
                .map_or_else(|| "none (no HOME)".into(), |p| p.display().to_string())
        );
        for (k, v, from) in set.table() {
            let _ = writeln!(
                out,
                "{k:<21} {:<40} {}",
                kiseki_api::text::escape_controls(&v),
                from.word()
            );
        }
        for d in &diags {
            let _ = writeln!(out, "problem: {}", st::line(d));
        }
        // What does not fit this display: the size given, else the
        // framebuffer's (read from sysfs, the device is not opened).
        let size = args.size.map(|s| (s, "--size")).or_else(|| {
            start::framebuffer_size(
                &set.display.device,
                std::path::Path::new("/sys/class/graphics"),
            )
            .map(|s| (s, "the framebuffer"))
        });
        let fit = match size {
            Some(((w, h), from)) => {
                let (tw, th) = set.display.rotate.turn_size((w, h));
                let _ = writeln!(
                    out,
                    "{:<21} {:<40} {from}",
                    "display size",
                    format!(
                        "{w}x{h}, drawn {tw}x{th} ({})",
                        kiseki_gui::layout::class(tw, th).word()
                    )
                );
                start::fit_problems(&set, (w, h))
            }
            None => {
                let _ = writeln!(
                    out,
                    "{:<21} {:<40} not known (give --size WxH to check the layout)",
                    "display size", "-"
                );
                vec![]
            }
        };
        for p in &fit {
            let _ = writeln!(out, "problem: {p}");
        }
        return if diags.is_empty() && fit.is_empty() {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    // Never fatal: ks-gui, and so its stop, always starts (a device the
    // file names that does not open: the default, see `start`).
    for d in &diags {
        say(Message::warning(format!("settings: {}", st::line(d))));
    }
    let problems: Vec<String> = diags.iter().map(st::line).collect();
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
    let order = set.display.channel_order;
    let clock = kiseki_time::Clock::real();
    let mut problems = problems;
    let (backend, server): (Box<dyn Backend>, _) = match &args.preview {
        Some(_) => {
            let format = match args.format {
                FormatArg::Rgb565 => PixelFormat::Rgb565,
                FormatArg::Xrgb8888 => PixelFormat::Xrgb8888,
            };
            let (b, s) = preview::Preview::new(preview_size.0, preview_size.1, format);
            (Box::new(b.with_order(order)), Some(s))
        }
        None => {
            match start::framebuffer(&set, |p| {
                fbdev::Fbdev::open(p)
                    .map(|f| f.with_order(order))
                    .map_err(|e| e.to_string())
            }) {
                Ok((b, dev, problem)) => {
                    if let Some(p) = problem {
                        say(Message::warning(format!("settings: {p}")));
                        problems.push(p);
                    }
                    let i = b.info();
                    if i.visible_assumed {
                        say(Message::warning(format!(
                            "{}: sysfs names no visible size; drawing at the virtual size {}x{} \
                         (too tall on a double-buffered display)",
                            dev.display(),
                            i.width,
                            i.height
                        )));
                    }
                    (Box::new(b), None)
                }
                Err(e) => {
                    return fail(
                        Message::error(e)
                            .help("on a computer without a framebuffer: --preview 127.0.0.1:8090"),
                    );
                }
            }
        }
    };
    let preview = args.preview.is_some();
    let set_rotate = set.display.rotate;
    // The backlight and the touch device: nothing here keeps ks-gui from
    // starting (without a backlight it can write, the screen is not
    // dimmed and every touch acts).
    let (light, light_problem, warnings) =
        start::backlight(&set, preview, std::path::Path::new(backlight::SYSFS));
    for w in warnings {
        say(Message::warning(w));
    }
    let light_from_file = set.source("display.backlight") == st::From::File;
    let size = backend.size();
    let (touch_src, touch_problem) = start::touch_source(&set, preview, |p| {
        evdev_in::open(p, size, set.touch.orientation).map(|_| ())
    });
    for p in [light_problem, touch_problem].into_iter().flatten() {
        say(Message::warning(format!("settings: {p}")));
        problems.push(p);
    }
    let requests = Requests::new(&clock);
    if doc.is_some() {
        say(Message::warning(
            "--fixture draws a fixture, but the stop is live: two taps halt the printer on the socket",
        ));
    }
    let running = match start::launch(
        start::Launch {
            clock: clock.clone(),
            backend,
            set,
            problems,
            requests: doc.is_none().then(|| requests.clone()),
            light,
            light_from_file,
            stop: touch::socket_connector(&clock, sock.clone()),
            touch: touch_src,
            preview,
        },
        |clock, src, size, orient, touches| {
            evdev_in::start(clock, src, size, orient, touches, |n| match n {
                evdev_in::Note::Reading(what) => {
                    let _ = writeln!(kiseki_term::stderr(), "ks-gui: touch: reading {what}");
                }
                evdev_in::Note::Failed(why) => say(Message::warning(format!("touch: {why}"))),
            })
        },
        |m| say(Message::warning(m)),
    ) {
        Ok(r) => r,
        Err(e) => return fail(Message::error(e)),
    };
    let start::Running {
        mut gui,
        touches,
        inbox,
        dimmed,
        slow,
        ..
    } = running;

    match &doc {
        Some(d) => {
            gui.message(UiMsg::Session(SessionUi::Link(Link::Up {
                printer: model::printer_name(d),
            })));
            // As the session hands it over (the halt banner too).
            gui.message(UiMsg::Session(SessionUi::State(Box::new(d.clone()))));
        }
        None => {
            let s = Session::new(
                &clock,
                session::socket_connect(&clock, sock),
                inbox.clone(),
                Some(touches.clone()),
                requests,
                dimmed,
            )
            .with_slow(slow);
            if let Err(e) = clock.spawn_daemon("ks-gui-session", move || s.run()) {
                return fail(Message::error(format!("session thread: {e}")));
            }
        }
    }

    if let (Some(s), Some(addr)) = (server, &args.preview) {
        // Clicks land on the turned picture: turned back for the screens.
        let input: Arc<dyn TouchIn> = Arc::new(kiseki_gui::rotate::TurnedTouch {
            inner: touches.clone() as Arc<dyn TouchIn>,
            rot: set_rotate,
            display: preview_size,
        });
        match s.serve(addr, input) {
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
