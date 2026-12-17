// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-tui`: the full-screen terminal front end of a running
//! `ks-printer` (docs/proposals/tui-proposal.md; `ks tui` starts it).
//!
//! ```text
//! ks-tui [--socket SOCK] [--tab dashboard|tune|files|calibrate|monitor|console|machine]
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
use kiseki_tui::theme::Theme;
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
    /// The tab shown first.
    #[arg(long, value_enum, default_value = "dashboard")]
    tab: TabArg,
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
    let screen = Screen::new("", Theme::from_env(), args.tab.into());
    let mut app = RealApp::open(Box::new(rx), screen)?;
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
    kiseki_tui::input::spawn(&clock, Box::new(kiseki_tui::input::Crossterm), line, tx)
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

    #[test]
    fn the_flags_parse() {
        let a = Args::try_parse_from(["ks-tui", "--monitor-url", "none"]).unwrap();
        assert_eq!(a.monitor_url.as_deref(), Some("none"));
        let a = Args::try_parse_from(["ks-tui"]).unwrap();
        assert!(a.monitor_url.is_none());
    }
}
