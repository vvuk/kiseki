// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-tui`: the full-screen terminal front end of a running
//! `ks-printer` (docs/proposals/tui-proposal.md; `ks tui` starts it).
//!
//! ```text
//! ks-tui [--socket SOCK] [--tab dashboard|tune|files|calibrate|monitor|console|machine]
//!        [--theme dark|light] [--accent blue|violet|teal|magenta|slate]
//!        [--colour auto|truecolor|256|16|none] [--ascii] [--no-mouse]
//!        [--settings FILE] [--check-settings]
//!        [--http ADDR:PORT] [--monitor-url [ws://]HOST:PORT[/PATH]|none]
//!        [--token TOKEN|PASSWORD | --token-file FILE]
//! ```
//!
//! Exit codes as `ks`: 0 left with `q`, `quit` or Ctrl-D, 64 usage or no
//! terminal, 130 a signal. A missing or lost daemon is not an exit: the
//! TUI stays up and connects every second.
#![forbid(unsafe_code)]
#![warn(clippy::print_stdout, clippy::print_stderr)]

use clap::Parser;
use kiseki_cli::client::{EXIT_USAGE, Fail, SocketTransport, Transport, clap_fail};
use kiseki_tui::app::RealApp;
use kiseki_tui::bg::Background;
use kiseki_tui::shell::{Screen, Tab};
use kiseki_tui::stop::StopLine;
use std::cell::RefCell;
use std::io::Write as _;
use std::path::PathBuf;
use std::rc::Rc;

/// The command line.
#[derive(Debug, Parser)]
#[command(
    name = "ks-tui",
    version,
    about = "The full-screen terminal front end of a running ks-printer (its Unix socket). \
             Ctrl-\\ pressed twice is the emergency stop, on every screen."
)]
struct Args {
    /// The daemon's Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock).
    #[arg(long, value_name = "SOCK")]
    socket: Option<PathBuf>,
    /// The tab shown first (default: the settings file's, else dashboard).
    #[arg(long, value_enum)]
    tab: Option<TabArg>,
    /// The colour scheme (default: the settings file's, else dark).
    #[arg(long, value_enum)]
    theme: Option<ThemeArg>,
    /// The accent (focus, the active tab; never a state or stop colour).
    #[arg(long, value_enum)]
    accent: Option<AccentArg>,
    /// How many colours to use (default: the settings file's, else auto:
    /// NO_COLOR, COLORTERM and TERM decide).
    #[arg(long, value_name = "auto|truecolor|256|16|none", value_parser = parse_colour)]
    colour: Option<kiseki_tui::settings::Colour>,
    /// Plain ASCII in place of box, block and braille characters (for
    /// terminals and fonts without them).
    #[arg(long)]
    ascii: bool,
    /// No mouse: the terminal keeps every click and the wheel (its own
    /// text selection works without Shift); no mouse sequence does
    /// anything.
    #[arg(long)]
    no_mouse: bool,
    /// Pictures for the bed mesh and the zoomed charts (default: the
    /// settings file's, else auto: ask the terminal, outside tmux and
    /// screen and on a TERM with graphics); on asks everywhere; sixel,
    /// kitty, iterm2 use that protocol unasked; off draws cells only.
    #[arg(long, value_name = "auto|on|off|sixel|kitty|iterm2", value_parser = parse_graphics)]
    graphics: Option<kiseki_tui::settings::Graphics>,
    /// The settings file (default $XDG_CONFIG_HOME/kiseki/tui.kdl, else
    /// ~/.config/kiseki/tui.kdl). It is only read.
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
    /// Print the settings in force, where each comes from, and the
    /// settings file's problems; exit 1 when it has any, else 0.
    #[arg(long)]
    check_settings: bool,
    /// The daemon's TCP address for uploads from the Files tab (the
    /// session itself stays on the Unix socket).
    #[arg(long, value_name = "ADDR:PORT", default_value = kiseki_api::DEFAULT_ADDR)]
    http: String,
    /// The monitor feed the Monitor tab shows (default: the --http
    /// address, path /monitor/ws; `none`: no Monitor feed). It has its own
    /// connection, opened the first time the tab is shown. The token, or
    /// the default password, is sent to that host, in clear (ws:// has no
    /// TLS; across a network use an SSH tunnel).
    #[arg(long, value_name = "[ws://]HOST:PORT[/PATH]|none")]
    monitor_url: Option<String>,
    /// The API token or password for uploads and the monitor feed, when
    /// the TCP port needs one (default $KISEKI_TOKEN; the monitor feed
    /// then sends the default password; a password is hashed before it is
    /// sent).
    /// It shows in the process list for as long as ks-tui runs: prefer
    /// --token-file or $KISEKI_TOKEN.
    #[arg(long, value_name = "TOKEN|PASSWORD", conflicts_with = "token_file")]
    token: Option<String>,
    /// Read the API token or password for uploads and the monitor feed
    /// from the first line of FILE (preferred over --token). It goes to
    /// the --monitor-url host too, in clear.
    #[arg(long, value_name = "FILE")]
    token_file: Option<PathBuf>,
}

fn parse_colour(s: &str) -> Result<kiseki_tui::settings::Colour, String> {
    kiseki_tui::settings::Colour::parse(s)
        .ok_or_else(|| "one of: auto, truecolor, 256, 16, none".to_string())
}

fn parse_graphics(s: &str) -> Result<kiseki_tui::settings::Graphics, String> {
    kiseki_tui::settings::Graphics::parse(s)
        .ok_or_else(|| "one of: auto, on, off, sixel, kitty, iterm2".to_string())
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ThemeArg {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum AccentArg {
    Blue,
    Violet,
    Teal,
    Magenta,
    Slate,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum TabArg {
    Dashboard,
    Tune,
    Files,
    Calibrate,
    Monitor,
    Console,
    Machine,
}

impl From<TabArg> for Tab {
    fn from(t: TabArg) -> Tab {
        match t {
            TabArg::Dashboard => Tab::Dashboard,
            TabArg::Tune => Tab::Tune,
            TabArg::Files => Tab::Files,
            TabArg::Calibrate => Tab::Calibrate,
            TabArg::Monitor => Tab::Monitor,
            TabArg::Console => Tab::Console,
            TabArg::Machine => Tab::Machine,
        }
    }
}

fn main() -> std::process::ExitCode {
    let code = match real_main() {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(
                kiseki_term::stderr(),
                "ks-tui: {}",
                kiseki_api::text::escape_controls(&e.msg)
            );
            e.code
        }
    };
    std::process::ExitCode::from(code)
}

/// The Monitor tab's feed: `--monitor-url` (`none`: no feed), else the
/// `--http` address at the feed's path.
fn monitor_target(
    url: Option<&str>,
    http: &str,
) -> Result<Option<kiseki_cli::monitor_cmd::Target>, Fail> {
    use kiseki_cli::monitor_cmd::Target;
    match url {
        Some("none") => Ok(None),
        Some(u) => Target::parse(u)
            .map(Some)
            .map_err(|e| Fail::usage(format!("--monitor-url {e}"))),
        None => Target::parse(http)
            .map(Some)
            .map_err(|e| Fail::usage(format!("--http {e}"))),
    }
}

/// The settings: the file's (with its problems) under the flags.
fn settings(
    args: &Args,
) -> (
    kiseki_tui::settings::Effective,
    Option<PathBuf>,
    Vec<kiseki_kdl::Diagnostic>,
) {
    use kiseki_tui::settings as st;
    use kiseki_tui::theme::{Accent, Scheme};
    let named = args.settings.is_some();
    let path = args.settings.clone().or_else(|| {
        st::default_path(
            std::env::var_os("XDG_CONFIG_HOME")
                .as_deref()
                .map(std::path::Path::new),
            std::env::var_os("HOME")
                .as_deref()
                .map(std::path::Path::new),
        )
    });
    let (file, diags) = match &path {
        Some(p) => st::load(p, named),
        None => (st::File::default(), vec![]),
    };
    let flags = st::Flags {
        theme: args.theme.map(|t| match t {
            ThemeArg::Dark => Scheme::Dark,
            ThemeArg::Light => Scheme::Light,
        }),
        accent: args.accent.map(|a| match a {
            AccentArg::Blue => Accent::Blue,
            AccentArg::Violet => Accent::Violet,
            AccentArg::Teal => Accent::Teal,
            AccentArg::Magenta => Accent::Magenta,
            AccentArg::Slate => Accent::Slate,
        }),
        colour: args.colour,
        ascii: args.ascii,
        no_mouse: args.no_mouse,
        tab: args.tab.map(Tab::from),
        graphics: args.graphics,
    };
    (
        st::effective(&flags, &file, &st::Env::of_process()),
        path,
        diags,
    )
}

fn real_main() -> Result<u8, Fail> {
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e)
            if matches!(
                e.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            let _ = write!(std::io::stdout(), "{}", e.render());
            return Ok(0);
        }
        Err(e) => return Err(clap_fail(&e)),
    };
    let (eff, spath, diags) = settings(&args);
    if args.check_settings {
        let mut out = std::io::stdout();
        let _ = writeln!(
            out,
            "settings file: {}",
            spath
                .as_deref()
                .map_or_else(|| "none (no HOME)".into(), |p| p.display().to_string())
        );
        for (k, v, from) in &eff.table {
            let _ = writeln!(out, "{k:<15} {v:<32} {}", from.word());
        }
        for d in &diags {
            let _ = writeln!(
                out,
                "problem: {}",
                kiseki_api::text::escape_controls(&kiseki_tui::settings::line(d))
            );
        }
        return Ok(u8::from(!diags.is_empty()));
    }
    if !kiseki_cli::console::editor_terminal() {
        return Err(Fail {
            code: EXIT_USAGE,
            msg: "needs a terminal on stdin and stdout (and TERM other than dumb); \
                  use `ks console` instead"
                .into(),
        });
    }
    let sock = match args.socket {
        Some(s) => s,
        None => kiseki_api::default_socket().ok_or_else(|| {
            Fail::usage(format!("{}: --socket SOCK", kiseki_api::NO_DEFAULT_SOCKET))
        })?,
    };
    let token = match &args.token_file {
        Some(p) => Some(kiseki_cli::client::token_file(p)?),
        None => args.token.clone(),
    };
    let monitor = monitor_target(args.monitor_url.as_deref(), &args.http)?;
    let clock = kiseki_time::Clock::real();
    // The stop's own connection and thread, started before anything that
    // can block on the daemon (and nothing on them blocks: the connect
    // runs on a helper thread, writes are bounded).
    let line = StopLine::new(
        kiseki_tui::stop::socket_connector(&clock, sock.clone()),
        clock.now(),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let mut screen = Screen::new("", eff.theme, eff.tab);
    screen.mouse = eff.mouse;
    screen.extra.mon.span = eff.monitor_window;
    if let Some(p) = &spath {
        screen.settings_note = kiseki_tui::settings::banner(p, &diags);
    }
    let mut app = RealApp::open(Box::new(rx), screen)?;
    for d in &diags {
        app.say(
            kiseki_cli::console::Kind::Error,
            None,
            &format!("settings: {}", kiseki_tui::settings::line(d)),
        );
    }
    app.start_graphics(
        eff.graphics,
        &kiseki_tui::gfx::Facts::of_process(eff.theme.colour),
    );
    let spot = kiseki_tui::mouse::ChipSpot::new();
    app.share_chip(spot.clone());
    let credential = kiseki_api::credential_or_default_from_env(token.as_deref());
    app.port = kiseki_tui::upload::Port {
        addr: args.http.clone(),
        token,
    };
    app.set_monitor(monitor.map(|target| kiseki_tui::feed::FeedConfig {
        target,
        // As `ks monitor`: a password hashed, the default password's when
        // none is given (an empty value sends none).
        credential,
    }));
    let core = kiseki_tui::input::InputCore::with_mouse(line, eff.mouse, spot);
    // The terminal's bytes, read and decoded by the TUI itself (bounded:
    // an escape sequence that never ends cannot hold back a Ctrl-\).
    let mut tty = kiseki_tui::tty::Tty::open(&clock)
        .map_err(|e| Fail::failed(format!("terminal input: {e}")))?;
    if matches!(app.gfx.state, kiseki_tui::gfx::State::Asking { .. }) {
        tty.expect_answers(clock.now() + kiseki_tui::gfx::WAIT);
    }
    let side = tx.clone();
    tty.set_sink(Box::new(move |x| {
        let _ = side.send(kiseki_tui::input::ToMain::Tty(x));
    }));
    kiseki_tui::input::spawn_with(&clock, Box::new(tty), core, tx)
        .map_err(|e| Fail::failed(format!("input thread: {e}")))?;
    let app = Rc::new(RefCell::new(app));
    let s2 = sock.clone();
    let mut bg = Background::new(&clock, "ks-tui-connect", move || {
        SocketTransport::connect(&s2)
    });
    let code = kiseki_tui::session::run(app.clone(), &mut || {
        Ok(bg.poll()?.map(|t| Box::new(t) as Box<dyn Transport>))
    });
    let ended = app.borrow().input_ended().map(str::to_string);
    // The terminal is restored here (the last reference to the app).
    drop(app);
    for p in kiseki_tui::app::late_panics() {
        let _ = writeln!(kiseki_term::stderr(), "ks-tui: {p}");
    }
    if let Some(why) = ended {
        return Err(Fail::failed(format!(
            "the input thread ended ({why}): keys and the stop no longer worked, so ks-tui \
             left; start it again"
        )));
    }
    Ok(code)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn monitor_url_defaults_to_the_http_address() {
        let t = monitor_target(None, "127.0.0.1:7125").unwrap().unwrap();
        assert_eq!(t.to_string(), "ws://127.0.0.1:7125/monitor/ws");
        let t = monitor_target(Some("ws://h:1/x"), "127.0.0.1:7125")
            .unwrap()
            .unwrap();
        assert_eq!(t.to_string(), "ws://h:1/x");
        assert!(
            monitor_target(Some("none"), "127.0.0.1:7125")
                .unwrap()
                .is_none()
        );
        for bad in ["nope", "wss://h:1"] {
            let e = monitor_target(Some(bad), "h:1").unwrap_err();
            assert_eq!(e.code, EXIT_USAGE, "{bad}");
            assert!(e.msg.starts_with("--monitor-url"), "{}", e.msg);
        }
        assert_eq!(monitor_target(None, "nope").unwrap_err().code, EXIT_USAGE);
    }

    /// Review finding 2: a FIFO as the settings file (no writer) neither
    /// blocks nor keeps `ks-tui` from starting: its settings come at once
    /// with the defaults and one problem, as the default path or named.
    #[test]
    fn a_fifo_as_the_settings_file_does_not_block() {
        let dir = std::env::temp_dir().join(format!("ks-tui-main-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("kiseki")).unwrap();
        let fifo = dir.join("kiseki").join("tui.kdl");
        let s = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(s.success());
        let clock = kiseki_time::Clock::real();
        let t0 = clock.now();
        let a = Args::try_parse_from(["ks-tui", "--settings", fifo.to_str().unwrap()]).unwrap();
        let (eff, path, diags) = settings(&a);
        assert_eq!(path.as_deref(), Some(fifo.as_path()));
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(diags[0].message.contains("a FIFO"), "{diags:?}");
        assert!(eff.mouse);
        assert!(clock.elapsed(t0) < std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review note 7: `ks tui` knows every flag of `ks-tui` (but
    /// `--socket`, which is `ks`'s own), so each can be passed on.
    #[test]
    fn ks_tui_passes_every_flag_on() {
        use clap::CommandFactory as _;
        let longs = |c: &clap::Command| -> std::collections::BTreeSet<String> {
            c.get_arguments()
                .filter_map(|a| a.get_long().map(str::to_string))
                .filter(|l| !matches!(l.as_str(), "help" | "version"))
                .collect()
        };
        let mut ours = longs(&Args::command());
        assert!(ours.remove("socket"));
        let ks = <kiseki_cli::cli::TuiArgs as clap::Args>::augment_args(clap::Command::new("tui"));
        assert_eq!(ours, longs(&ks));
    }

    #[test]
    fn the_flags_parse() {
        let a = Args::try_parse_from(["ks-tui", "--monitor-url", "none"]).unwrap();
        assert_eq!(a.monitor_url.as_deref(), Some("none"));
        let a = Args::try_parse_from(["ks-tui"]).unwrap();
        assert!(a.monitor_url.is_none());
    }
}
