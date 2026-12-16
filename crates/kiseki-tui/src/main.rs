// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-tui`: the full-screen terminal front end of a running
//! `ks-printer` (docs/proposals/tui-proposal.md; `ks tui` starts it).
//!
//! ```text
//! ks-tui [--socket SOCK] [--tab dashboard|tune|files|calibrate|monitor|console|machine]
//!        [--http ADDR:PORT] [--token TOKEN|PASSWORD | --token-file FILE]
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
    /// The API token or password for uploads, when the TCP port needs one
    /// (default $KISEKI_TOKEN; a password is hashed before it is sent).
    /// It shows in the process list for as long as ks-tui runs: prefer
    /// --token-file or $KISEKI_TOKEN.
    #[arg(long, value_name = "TOKEN|PASSWORD", conflicts_with = "token_file")]
    token: Option<String>,
    /// Read the API token or password for uploads from the first line of
    /// FILE (preferred over --token).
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
    app.port = kiseki_tui::upload::Port {
        addr: args.http.clone(),
        token,
    };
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
