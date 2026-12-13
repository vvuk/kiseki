// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-printer`: the host daemon (`docs/daemon-proposal.md`), slices 1
//! and 2: the config's real devices, or a simulated printer with `--sim`;
//! and the same core as a one-shot command (`docs/binaries-proposal.md`,
//! slice 1: `check`, `run FILE` / `print FILE`, `exec LINE...`).
//!
//! ```text
//! kiseki-printer --config FILE [--sim [--seed N] [--pace N | --realtime]]
//!               [--board-dir DIR]... [--include-dir DIR]... [--no-rt]
//!               [--socket PATH] [--listen ADDR:PORT | --no-listen]
//!               [--allow-origin ORIGIN]... [--require-token | --disable-web-auth-token] [--static DIR]
//!               [--no-telemetry | --telemetry-history-mb N]
//!               [--data DIR]
//! kiseki-printer --config FILE [COMMON] check
//! kiseki-printer --config FILE [--data DIR] token add NAME | token list | token remove NAME
//! kiseki-printer --config FILE [COMMON] [--socket PATH] [--listen ADDR:PORT]
//!               [--data DIR] [--quiet] [--telemetry] run FILE | print FILE | exec LINE...
//! kiseki-printer replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT] [--static DIR]
//! ```
//!
//! One-shot (`run`, `exec`): no listener unless `--socket`/`--listen`, a
//! private temporary data directory removed at exit unless `--data`,
//! bring-up once (failure: exit 3), under `--sim` virtual time as fast as
//! the CPU allows unless `--pace N`/`--realtime`; the end is the daemon's
//! shutdown (every device halted, heaters off, motors released). First
//! SIGINT/SIGTERM: the job cancelled (`run`) or the queue cleared and the
//! line aborted (`exec`), exit 130; a second: emergency stop, exit 131;
//! SIGUSR1: emergency stop, exit 1; SIGHUP ignored. Exit codes in
//! `kiseki_printer::oneshot`.
//!
//! * without `--sim`: the devices of the config over their links (serial
//!   path, USB id, CAN). A device that is absent or does not answer leaves
//!   the daemon in `no-device`, tried again every 2 s; a link lost later
//!   faults the machine and needs `session.reconnect`. The link threads
//!   ask for real-time priority as the standalone `kiseki-cli` did (config
//!   `realtime-priority #false` or `--no-rt` turns it off).
//! * `--sim`: a simulated printer in virtual time held to real time
//!   (`--pace N`: N times real time, default 1), or on the real clock with
//!   `--realtime`.
//! * `--socket PATH`: the Unix socket (default
//!   `$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600; required when
//!   `XDG_RUNTIME_DIR` is not set).
//! * `--listen ADDR:PORT`: the WebSocket (`/api/ws`) and the web app
//!   (default `127.0.0.1:8780`). Any process of any local user can open
//!   the loopback port (`--no-listen`: the owner-only socket alone). An
//!   address that is not loopback is reachable from the network: every
//!   `/api/` request there needs an API token, and the daemon refuses to
//!   start without one (`docs/daemon-front-door-proposal.md` section 3).
//! * `--require-token`: the same on a loopback port (behind a local proxy).
//! * `--disable-web-auth-token`: no token and no Origin check on any
//!   address, and the default listen address becomes `0.0.0.0:8780`
//!   (every interface); anyone who can reach the port, or any page a
//!   browser on the network opens, controls the printer.
//! * `token add NAME | list | remove NAME`: the token file
//!   `<data>/tokens` (mode 0600), whether or not the daemon runs; `add`
//!   prints the new token once. A running daemon reads the file again
//!   within a second (or at SIGHUP) and closes the connections of a
//!   removed token.
//! * `--allow-origin ORIGIN`: a further origin a browser page may connect
//!   from (the Vite dev server: `http://localhost:5173`; a host name the
//!   daemon is reached by).
//! * Telemetry (`docs/monitor.md`): on by default in the daemon. The
//!   sampler feeds the monitor's feed in this process, served on the TCP
//!   port at `/monitor/ws` and `/monitor/history` under the same token
//!   check (`docs/monitor-in-daemon-proposal.md`); a panic in the feed
//!   turns it off and nothing else. `--telemetry-history-mb N`: the
//!   feed's history, N MB (default 32, 4 to 1024). `--no-telemetry`: no
//!   sampler and no feed; the two paths answer `404`. `--no-listen`: no
//!   feed (nothing could read it).
//! * `--data DIR`: the data directory (default
//!   `$XDG_DATA_HOME/kiseki/<printer>/`); G-code files are in `DIR/gcode/`
//!   (uploads: `PUT /api/files/NAME` on the TCP port), the job journal is
//!   `DIR/job.json` (`job-sim.json` with `--sim`): a job the daemon was
//!   stopped in is reported `interrupted` at the next start, never
//!   resumed.
//! * `--telemetry` (one-shots only, with `--listen`): the monitor's feed
//!   on the one-shot's port, for `kiseki-cli monitor` (the daemon has it
//!   by default).
//! * `replay FILE`: serves a recording of the feed and the web app
//!   (`replay.rs`), no machine and no config.
//!
//! SIGINT or SIGTERM: a running job is cancelled, the machine is shut down
//! (every device halted, heaters off, motors released) and the socket
//! removed; a second signal exits at once (the devices' host-loss timeout
//! then releases the drivers).
//!
//! SIGUSR1: an emergency stop, exactly as the API's `estop` (latched until
//! a `machine.recover` requested afterwards); the daemon keeps running.
//! Works when no client can connect. Repeated signals are harmless.
//!
//! SIGHUP: a `config.reload`, queued exactly as the API's (refused in the
//! same states); its outcome is an event in the log. The token file is
//! read again at the same time.

// Output never panics (review finding 1): `println!` panics on a closed
// pipe, and in a one-shot that panic on the main thread would skip the
// shutdown (heaters off, motors released). A failed write is ignored;
// the run ends through its normal path.
macro_rules! outln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stdout(), $($t)*);
    }};
}
macro_rules! errln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::telemetry::{Tap, TapOptions};
use kiseki_printer::oneshot::{self, Out, Signals};
use kiseki_printer::server::{self, ServerOptions};
use kiseki_printer::{Daemon, DaemonOptions};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Simulated link delay and jitter (USB-like).
const SIM_LINK_DELAY: Duration = Duration::from_micros(100);
const SIM_LINK_JITTER: Duration = Duration::from_micros(50);

/// What the process does.
#[derive(Debug, Clone, PartialEq)]
enum Cmd {
    /// No subcommand: the daemon.
    Daemon,
    /// `check`: load and check the config.
    Check,
    /// `run FILE` / `print FILE`.
    Run(PathBuf),
    /// `exec LINE...` (`-`: stdin).
    Exec(Vec<String>),
    /// `exec --file FILE [--stats]` (`-`: stdin): one `gcode.batch`.
    ExecFile(PathBuf, bool),
    /// `token add NAME | list | remove NAME`.
    Token(TokenCmd),
}

/// The `token` verbs.
#[derive(Debug, Clone, PartialEq)]
enum TokenCmd {
    Add(String),
    List,
    Remove(String),
}

impl Cmd {
    fn oneshot(&self) -> bool {
        matches!(self, Cmd::Run(_) | Cmd::Exec(_) | Cmd::ExecFile(..))
    }
}

/// Whether the monitor's feed runs: the daemon with a TCP port (the feed's
/// only way out: `--no-listen` has no monitor client,
/// `docs/monitor-in-daemon-proposal.md` decision 6) and telemetry on, or a
/// one-shot with `--telemetry` and `--listen`.
fn serves_feed(o: &Opts) -> bool {
    if o.cmd.oneshot() {
        // Asked for (`--telemetry`), and a port to serve it on.
        o.telemetry && o.listen.is_some()
    } else {
        !o.no_telemetry && o.listen.is_some()
    }
}

struct Opts {
    config: PathBuf,
    board_dirs: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    sim: bool,
    seed: u64,
    /// `--pace N` as given.
    pace: Option<f64>,
    realtime: bool,
    no_rt: bool,
    socket: Option<PathBuf>,
    listen: Option<String>,
    allow_origins: Vec<String>,
    require_token: bool,
    /// `--disable-web-auth-token` (daemon only).
    disable_token: bool,
    static_dir: Option<PathBuf>,
    /// `--no-telemetry` (daemon only).
    no_telemetry: bool,
    /// `--telemetry-history-mb N` (daemon only).
    history_mb: Option<usize>,
    data: Option<PathBuf>,
    /// `--telemetry` (one-shots only).
    telemetry: bool,
    quiet: bool,
    /// Simulator shape (`--sim` only).
    sim_pty: bool,
    sim_scale: Option<f64>,
    sim_start: Option<[f64; 3]>,
    sim_bed_tilt: Option<[f64; 3]>,
    sim_bed_surface: Option<[f64; 3]>,
    unknown: Option<kiseki_gcode::UnknownPolicy>,
    stop_at_corners: bool,
    merge_tolerance: Option<f64>,
    allow_firmware_mismatch: bool,
    force_can_reset: bool,
    cmd: Cmd,
}

/// `A,B,C` as three numbers.
fn triple(flag: &str, what: &str, v: &str) -> Result<[f64; 3], String> {
    let p: Vec<f64> = v
        .split(',')
        .map(|s| s.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{flag} {what}: bad `{v}`"))?;
    match p[..] {
        [a, b, c] if p.iter().all(|x| x.is_finite()) => Ok([a, b, c]),
        _ => Err(format!("{flag} needs {what}")),
    }
}

const USAGE: &str = "usage: kiseki-printer --config FILE [--sim [--seed N] [--pace N | --realtime] \
[--sim-pty] [--sim-scale S] [--sim-start X,Y,Z] [--sim-bed-tilt C,BX,BY] [--sim-bed-surface B,T,U]] \
[--unknown POLICY] [--stop-at-corners] [--merge-tolerance U] [--allow-firmware-mismatch] [--force-can-reset] \
[--board-dir DIR]... [--include-dir DIR]... [--no-rt] [--socket PATH] [--listen ADDR:PORT | --no-listen] \
[--allow-origin ORIGIN]... [--require-token | --disable-web-auth-token] [--static DIR] [--no-telemetry | --telemetry-history-mb N] \
[--data DIR]
       kiseki-printer --config FILE [COMMON] check
       kiseki-printer --config FILE [--data DIR] token add NAME | token list | token remove NAME
       kiseki-printer --config FILE [COMMON] [--socket PATH] [--listen ADDR:PORT] [--data DIR] [--quiet] \
[--telemetry] run FILE | print FILE | exec LINE... | exec --file FILE [--stats]
       kiseki-printer replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT] [--static DIR]";

/// A usage error: exit 64 with a subcommand (`docs/binaries-proposal.md`
/// section 2), 1 for the daemon as before.
struct Usage {
    code: i32,
    msg: String,
}

fn parse(args: &[String]) -> Result<Opts, Usage> {
    let sub = args
        .iter()
        .any(|a| matches!(a.as_str(), "check" | "run" | "print" | "exec" | "token"));
    let code = if sub {
        kiseki_printer::oneshot::EXIT_USAGE
    } else {
        1
    };
    parse_inner(args).map_err(|msg| Usage { code, msg })
}

fn parse_inner(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        config: PathBuf::new(),
        board_dirs: Vec::new(),
        include_dirs: Vec::new(),
        sim: false,
        seed: 1,
        pace: None,
        realtime: false,
        no_rt: false,
        socket: None,
        listen: None,
        allow_origins: Vec::new(),
        require_token: false,
        disable_token: false,
        static_dir: None,
        no_telemetry: false,
        history_mb: None,
        data: None,
        telemetry: false,
        quiet: false,
        sim_pty: false,
        sim_scale: None,
        sim_start: None,
        sim_bed_tilt: None,
        sim_bed_surface: None,
        unknown: None,
        stop_at_corners: false,
        merge_tolerance: None,
        allow_firmware_mismatch: false,
        force_can_reset: false,
        cmd: Cmd::Daemon,
    };
    let mut no_listen = false;
    // Daemon-only options given (refused with a subcommand).
    let mut daemon_only: Option<&str> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match a.as_str() {
            "--config" => o.config = val("--config")?.into(),
            "--board-dir" => o.board_dirs.push(val("--board-dir")?.into()),
            "--include-dir" => o.include_dirs.push(val("--include-dir")?.into()),
            "--sim" => o.sim = true,
            "--realtime" => o.realtime = true,
            "--no-rt" => o.no_rt = true,
            "--quiet" => o.quiet = true,
            "--seed" => {
                o.seed = val("--seed")?
                    .parse()
                    .map_err(|_| "--seed: an unsigned integer")?;
            }
            "--pace" => {
                o.pace = Some(
                    val("--pace")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| v.is_finite() && *v > 0.0)
                        .ok_or("--pace: a positive number (1 = real time)")?,
                );
            }
            "--sim-pty" => o.sim_pty = true,
            "--sim-scale" => {
                o.sim_scale = Some(
                    val("--sim-scale")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| v.is_finite() && *v > 0.0)
                        .ok_or("--sim-scale: a positive number")?,
                );
            }
            "--sim-start" => {
                o.sim_start = Some(triple("--sim-start", "X,Y,Z", &val("--sim-start")?)?);
            }
            "--sim-bed-tilt" => {
                o.sim_bed_tilt = Some(triple(
                    "--sim-bed-tilt",
                    "C,BX,BY",
                    &val("--sim-bed-tilt")?,
                )?);
            }
            "--sim-bed-surface" => {
                o.sim_bed_surface = Some(triple(
                    "--sim-bed-surface",
                    "BOWL,TWIST,BUMPS",
                    &val("--sim-bed-surface")?,
                )?);
            }
            "--unknown" => {
                o.unknown = Some(kiseki_gcode::UnknownPolicy::parse(&val("--unknown")?)?);
            }
            "--stop-at-corners" => o.stop_at_corners = true,
            "--merge-tolerance" => {
                o.merge_tolerance = Some(
                    val("--merge-tolerance")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| (0.0..=1.0).contains(v))
                        .ok_or("--merge-tolerance: microsteps, 0 to 1")?,
                );
            }
            "--allow-firmware-mismatch" => o.allow_firmware_mismatch = true,
            "--force-can-reset" => o.force_can_reset = true,
            "--socket" => o.socket = Some(val("--socket")?.into()),
            "--listen" => o.listen = Some(val("--listen")?),
            "--no-listen" => {
                no_listen = true;
                daemon_only = Some("--no-listen");
            }
            "--allow-origin" => {
                o.allow_origins.push(val("--allow-origin")?);
                daemon_only = Some("--allow-origin");
            }
            "--require-token" => {
                o.require_token = true;
                daemon_only = Some("--require-token");
            }
            "--disable-web-auth-token" => {
                o.disable_token = true;
                daemon_only = Some("--disable-web-auth-token");
            }
            "--static" => {
                o.static_dir = Some(val("--static")?.into());
                daemon_only = Some("--static");
            }
            "--monitor" | "--no-monitor" => {
                return Err(format!(
                    "{a} is gone: the monitor's feed runs in the daemon (--no-telemetry turns it off)"
                ));
            }
            "--no-telemetry" => {
                o.no_telemetry = true;
                daemon_only = Some("--no-telemetry");
            }
            "--telemetry-history-mb" => {
                let lim = kiseki_printer::monitor::HISTORY_MB_MIN
                    ..=kiseki_printer::monitor::HISTORY_MB_MAX;
                o.history_mb = Some(
                    val("--telemetry-history-mb")?
                        .parse()
                        .ok()
                        .filter(|v| lim.contains(v))
                        .ok_or_else(|| {
                            format!(
                                "--telemetry-history-mb: MB, {} to {}",
                                lim.start(),
                                lim.end()
                            )
                        })?,
                );
                daemon_only = Some("--telemetry-history-mb");
            }
            "--data" => o.data = Some(val("--data")?.into()),
            "--telemetry" => o.telemetry = true,
            "-h" | "--help" => return Err(USAGE.into()),
            // A subcommand ends the options.
            "token" => {
                let verb = it.next().map(String::as_str);
                let name = it.next().cloned();
                let more = it.next();
                o.cmd = Cmd::Token(match (verb, name, more) {
                    (Some("add"), Some(n), None) => TokenCmd::Add(n),
                    (Some("remove"), Some(n), None) => TokenCmd::Remove(n),
                    (Some("list"), None, None) => TokenCmd::List,
                    _ => {
                        return Err(format!(
                            "token takes add NAME, list or remove NAME\n{USAGE}"
                        ));
                    }
                });
            }
            "check" => {
                o.cmd = Cmd::Check;
                if let Some(x) = it.next() {
                    return Err(format!("check takes no arguments (`{x}`)\n{USAGE}"));
                }
            }
            "run" | "print" => {
                let file = it
                    .next()
                    .ok_or_else(|| format!("{a} needs FILE (the G-code file to print)"))?;
                if let Some(x) = it.next() {
                    return Err(format!("{a} takes one FILE (`{x}`)\n{USAGE}"));
                }
                o.cmd = Cmd::Run(file.into());
            }
            "exec" => {
                let lines: Vec<String> = it.by_ref().cloned().collect();
                if lines.iter().any(|l| l == "--file" || l == "--stats") {
                    let (mut file, mut stats) = (None, false);
                    let mut w = lines.iter();
                    while let Some(x) = w.next() {
                        match x.as_str() {
                            "--stats" => stats = true,
                            "--file" if file.is_none() => {
                                file = Some(w.next().ok_or_else(|| {
                                    format!("exec --file needs FILE (`-`: stdin)\n{USAGE}")
                                })?);
                            }
                            _ => {
                                return Err(format!(
                                    "exec --file FILE [--stats] takes nothing else (`{x}`)\n{USAGE}"
                                ));
                            }
                        }
                    }
                    let Some(file) = file else {
                        return Err(format!("--stats applies to exec --file FILE\n{USAGE}"));
                    };
                    o.cmd = Cmd::ExecFile(file.into(), stats);
                    continue;
                }
                if lines.is_empty() {
                    return Err(format!("exec needs LINE... (G-code; `-`: stdin)\n{USAGE}"));
                }
                o.cmd = Cmd::Exec(lines);
            }
            a if a.starts_with("--telemetry=") => {
                return Err(
                    "--telemetry=PATH|ADDR:PORT is gone: the raw telemetry socket was removed; \
                     the feed is the daemon's /monitor/ws (a one-shot: --telemetry --listen ADDR)"
                        .into(),
                );
            }
            "replay" => {
                return Err(format!(
                    "`replay` is a command of its own: it must be the first word and takes no --config or other option before it\n{USAGE}"
                ));
            }
            a => return Err(format!("unknown argument `{a}`\n{USAGE}")),
        }
    }
    if o.config.as_os_str().is_empty() {
        return Err(format!("--config FILE is required\n{USAGE}"));
    }
    if o.realtime && o.pace.is_some() {
        return Err("--pace and --realtime exclude each other".into());
    }
    if !o.sim && (o.realtime || o.pace.is_some()) {
        return Err("--pace and --realtime apply to --sim only".into());
    }
    for (given, f) in [
        (o.sim_pty, "--sim-pty"),
        (o.sim_scale.is_some(), "--sim-scale"),
        (o.sim_start.is_some(), "--sim-start"),
        (o.sim_bed_tilt.is_some(), "--sim-bed-tilt"),
        (o.sim_bed_surface.is_some(), "--sim-bed-surface"),
    ] {
        if given && !o.sim {
            return Err(format!("{f} applies to --sim only\n{USAGE}"));
        }
    }
    for (given, f) in [
        (o.sim_pty, "--sim-pty"),
        (o.sim_scale.is_some(), "--sim-scale"),
    ] {
        if given && !o.realtime {
            return Err(format!(
                "{f} needs a real-time simulation (--sim --realtime)\n{USAGE}"
            ));
        }
    }
    if o.sim && o.force_can_reset {
        return Err(format!(
            "--force-can-reset applies to real devices only\n{USAGE}"
        ));
    }
    if o.cmd != Cmd::Daemon
        && let Some(f) = daemon_only
    {
        return Err(format!(
            "{f} applies to the daemon only (no subcommand)\n{USAGE}"
        ));
    }
    match &o.cmd {
        Cmd::Daemon => {
            if o.socket.is_none() {
                o.socket = kiseki_api::default_socket();
            }
            if o.socket.is_none() {
                return Err(format!(
                    "{} with --socket PATH",
                    kiseki_api::NO_DEFAULT_SOCKET
                ));
            }
            if o.disable_token && o.require_token {
                return Err(
                    "--disable-web-auth-token and --require-token exclude each other".into(),
                );
            }
            if o.disable_token && no_listen {
                return Err(
                    "--disable-web-auth-token and --no-listen exclude each other (no TCP port)"
                        .into(),
                );
            }
            if o.listen.is_none() && !no_listen {
                // `--disable-web-auth-token`: every address, the default port.
                o.listen = Some(if o.disable_token {
                    kiseki_api::DEFAULT_ADDR.replace("127.0.0.1", "0.0.0.0")
                } else {
                    kiseki_api::DEFAULT_ADDR.into()
                });
            }
            if no_listen {
                o.listen = None;
            }
            if o.no_telemetry && o.history_mb.is_some() {
                return Err("--no-telemetry and --telemetry-history-mb exclude each other".into());
            }
            if no_listen && o.history_mb.is_some() {
                return Err(
                    "--no-listen and --telemetry-history-mb exclude each other (no TCP port, no monitor feed)"
                        .into(),
                );
            }
            if o.telemetry {
                return Err(
                    "--telemetry applies to one-shots (run, exec); the daemon has the monitor feed by default (--no-telemetry turns it off)"
                        .into(),
                );
            }
        }
        Cmd::Check => {
            for (given, f) in [
                (o.socket.is_some(), "--socket"),
                (o.listen.is_some(), "--listen"),
                (o.data.is_some(), "--data"),
                (o.telemetry, "--telemetry"),
                (o.quiet, "--quiet"),
            ] {
                if given {
                    return Err(format!("{f} does not apply to check\n{USAGE}"));
                }
            }
        }
        Cmd::Token(_) => {
            for (given, f) in [
                (o.socket.is_some(), "--socket"),
                (o.listen.is_some(), "--listen"),
                (o.telemetry, "--telemetry"),
                (o.quiet, "--quiet"),
                (o.sim, "--sim"),
            ] {
                if given {
                    return Err(format!("{f} does not apply to token\n{USAGE}"));
                }
            }
        }
        Cmd::Run(_) | Cmd::Exec(_) | Cmd::ExecFile(..) => {
            if o.telemetry && o.listen.is_none() {
                return Err(format!(
                    "--telemetry needs --listen ADDR:PORT (the feed is served there; nothing would read it)\n{USAGE}"
                ));
            }
        }
    }
    Ok(o)
}

/// The printer's name: the config file's stem.
fn printer_name(config: &std::path::Path) -> String {
    config
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("printer")
        .to_string()
}

/// `token add|list|remove`: on `<data>/tokens`, the daemon's data
/// directory (`--data`, else the default for the config's printer). The
/// config itself is not loaded.
fn token_cmd(o: &Opts, verb: &TokenCmd) -> i32 {
    use kiseki_printer::auth;
    let data = o
        .data
        .clone()
        .unwrap_or_else(|| default_data(&printer_name(&o.config)));
    let path = auth::token_file(&data);
    let r = match verb {
        TokenCmd::Add(name) => auth::add(&path, name).map(|t| {
            // The token alone on stdout (for a script); how to use it on
            // stderr.
            outln!("{t}");
            errln!(
                "token `{name}` added to {} (shown only now: keep it). A browser logs in with it; other clients send `Authorization: Bearer TOKEN`. A running daemon takes it within a second.",
                path.display()
            );
        }),
        TokenCmd::List => auth::list(&path).map(|names| {
            for n in names {
                outln!("{n}");
            }
        }),
        TokenCmd::Remove(name) => auth::remove(&path, name).map(|()| {
            errln!(
                "token `{name}` removed from {}; a running daemon closes its connections within a second",
                path.display()
            );
        }),
    };
    match r {
        Ok(()) => oneshot::EXIT_OK,
        Err(e) => {
            errln!("kiseki-printer: {e}");
            oneshot::EXIT_FAILED
        }
    }
}

/// Whether the TCP address `listen` (as given) needs a token: one of its
/// addresses is not loopback, or `--require-token`. An address that does
/// not resolve is left to the bind to report.
fn token_required(listen: &str, require: bool) -> bool {
    use std::net::ToSocketAddrs;
    require
        || listen
            .to_socket_addrs()
            .is_ok_and(|mut a| a.any(|a| server::is_exposed(&a)))
}

/// `$XDG_DATA_HOME/kiseki/<printer>` (else `~/.local/share/...`, else the
/// temporary directory).
fn default_data(printer: &str) -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|d| !d.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("kiseki").join(printer)
}

/// Load the printer config (with the simulator's eddy-probe calibration under
/// `--sim`): the config, or its diagnostics one per line.
fn load_config(
    path: &std::path::Path,
    board_dirs: &[PathBuf],
    include_dirs: &[PathBuf],
    sim: bool,
) -> Result<PrinterConfig, Vec<String>> {
    PrinterConfig::load(
        path,
        &LoadOptions {
            board_dirs: board_dirs.to_vec(),
            include_dirs: include_dirs.to_vec(),
        },
    )
    .map(|mut cfg| {
        if !sim {
            return cfg;
        }
        // The simulator's eddy probe is not the machine's: its calibration
        // comes from the simulator's model, and a calibration run
        // here never writes the real machine's file.
        if let Some(p) = cfg.eddy_probe.as_mut() {
            let name = p
                .calibration_file
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("printer.eddy-probe.kdl")
                .to_string();
            p.calibration_file = std::env::temp_dir().join(format!("kiseki-sim-{name}"));
        }
        kiseki_machine::sim::with_model_calibration(cfg)
    })
    .map_err(|e| e.to_string().lines().map(String::from).collect::<Vec<_>>())
}

/// The daemon, or a one-shot: `Ok(code)` is the exit code.
fn run(o: Opts) -> Result<i32, String> {
    let oneshot = o.cmd.oneshot();
    let printer = printer_name(&o.config);
    let (boards, includes) = (o.board_dirs.clone(), o.include_dirs.clone());
    // A config that does not load leaves the daemon up in `config-error`
    // with the diagnostics in the state. The same loader serves
    // `config.reload` and SIGHUP.
    let load = {
        let (path, sim) = (o.config.clone(), o.sim);
        move || load_config(&path, &boards, &includes, sim)
    };
    let config = load();
    if let Err(e) = &config {
        errln!("config: {}", e.join("\n"));
        if oneshot {
            return Ok(oneshot::EXIT_NOT_READY);
        }
    }
    if let Ok(c) = &config {
        for w in &c.warnings {
            errln!("{}", w.to_string().replace(": error: ", ": warning: "));
        }
    }
    if let Cmd::Run(f) = &o.cmd
        && !f.is_file()
    {
        // Before any device is touched.
        errln!("kiseki-printer: {}: not a readable file", f.display());
        return Ok(oneshot::EXIT_FAILED);
    }
    // A one-shot without `--data`: a private temporary directory, removed
    // at exit; no latch file and no journal in it (decision 5).
    let private = oneshot && o.data.is_none();
    // On real devices it still honours the daemon's persisted latch: read
    // only, refused before any device is opened (user decision 2026-12-03).
    if private && !o.sim {
        let latch = latch_file(&default_data(&printer), false);
        if let Err(e) = oneshot::check_persisted_latch(&latch) {
            errln!("kiseki-printer: {e}");
            return Ok(oneshot::EXIT_NOT_READY);
        }
    }
    let data = match &o.data {
        Some(d) => d.clone(),
        None if private => make_private_dir()?,
        None => default_data(&printer),
    };
    let gcode_dir = data.join("gcode");
    std::fs::create_dir_all(&gcode_dir).map_err(|e| format!("{}: {e}", gcode_dir.display()))?;
    // The API tokens: checked before anything runs, so a port that needs
    // one and has none never starts a bring-up.
    let tokens = kiseki_printer::auth::Tokens::open(&kiseki_printer::auth::token_file(&data));
    if let Some(l) = &o.listen
        && !o.disable_token
        && token_required(l, o.require_token)
    {
        tokens
            .usable()
            .map_err(|e| format!("--listen {l}: an API token is required here: {e}"))?;
    }

    // The creator of a virtual world is one of its participants: this
    // thread, which from here on waits only through the clock.
    let clock = if o.realtime || !o.sim {
        kiseki_time::Clock::real()
    } else {
        kiseki_time::World::new(o.seed)
    };
    let virtual_time = clock.is_virtual();
    let bed_surface = {
        let [bowl, twist, bumps] = o.sim_bed_surface.unwrap_or([0.0; 3]);
        let ((x0, x1), (y0, y1)) = match &config {
            Ok(c) => {
                let (x, y) = (
                    c.axis(kiseki_config::Axis::X),
                    c.axis(kiseki_config::Axis::Y),
                );
                ((x.min, x.max), (y.min, y.max))
            }
            Err(_) => ((0.0, 0.0), (0.0, 0.0)),
        };
        kiseki_machine::sim::BedSurface {
            centre: ((x0 + x1) / 2.0, (y0 + y1) / 2.0),
            radius: (x1 - x0) / 2.0,
            bowl,
            twist,
            bumps,
            bump_count: 6,
            bump_width: (x1 - x0) / 8.0,
            bump_seed: o.seed,
        }
    };
    let so = SimOptions {
        clock: virtual_time.then(|| clock.clone()),
        seed: o.seed,
        pty: o.sim_pty,
        // CAN devices share one simulated bus (not with ptys).
        can_bus: !o.sim_pty,
        start: o.sim_start,
        time_scale: o.sim_scale.unwrap_or(1.0),
        bed_tilt: o.sim_bed_tilt.unwrap_or([0.0; 3]),
        bed_surface,
        delay: if virtual_time {
            vec![SIM_LINK_DELAY]
        } else {
            Vec::new()
        },
        jitter: if virtual_time {
            vec![SIM_LINK_JITTER]
        } else {
            Vec::new()
        },
        ..SimOptions::default()
    };
    let mut mopts = kiseki_machine::MachineOptions {
        allow_firmware_mismatch: o.allow_firmware_mismatch,
        ..Default::default()
    };
    mopts.queue.stop_at_corners = o.stop_at_corners;
    mopts.queue.merge_tolerance = o.merge_tolerance;
    let source = if o.sim {
        kiseki_printer::sim_source(so).0
    } else {
        // Against devices: the link threads ask for
        // real-time priority unless the config or `--no-rt` says not to.
        let rt = config.as_ref().is_ok_and(|c| c.machine.realtime_priority);
        if rt && !o.no_rt {
            mopts.hub = kiseki_host::relay::HubConfig::realtime();
        }
        kiseki_printer::real_source(kiseki_machine::OpenOptions {
            force_can_reset: o.force_can_reset,
            ..Default::default()
        })
    };
    // The monitor's feed (the daemon with a TCP port, unless
    // `--no-telemetry`): its thread reads what the sampler's sink sends.
    let (feed, sink) = if !serves_feed(&o) {
        (None, None)
    } else {
        let (sink, rx) = kiseki_machine::telemetry::Sink::channel();
        let mb = o
            .history_mb
            .unwrap_or(kiseki_printer::monitor::HISTORY_MB_DEFAULT);
        let f = kiseki_printer::monitor::Feed::start(rx, mb << 20)
            .map_err(|e| format!("monitor feed: {e}"))?;
        (Some(f), Some(sink))
    };
    // Bound before bring-up: a failure here ends the start.
    let telemetry = if sink.is_some() {
        Some(
            Tap::bind(TapOptions {
                source: format!("kiseki-printer {}", env!("CARGO_PKG_VERSION")),
                interval: kiseki_machine::telemetry::INTERVAL,
                sink,
            })
            .map_err(|e| format!("telemetry: {e}"))?,
        )
    } else {
        None
    };
    let mut dopts = DaemonOptions::new(printer.clone(), config, source, gcode_dir.clone());
    dopts.config_file = o.config.display().to_string();
    dopts.telemetry = telemetry;
    dopts.machine = mopts;
    if let Some(u) = &o.unknown {
        dopts.unknown = u.clone();
    }
    if oneshot {
        // Bring-up once: a failure ends the run (exit 3).
        dopts.retry = None;
    } else {
        dopts.reload = Some(Box::new(move || {
            let r = load();
            if let Err(e) = &r {
                errln!("config reload: {}", e.join("\n"));
            }
            r
        }));
    }
    if !private {
        // The emergency-stop latch outlives the process.
        dopts.latch_file = Some(latch_file(&data, o.sim));
        // The last job outlives the process too (reported, never resumed).
        dopts.journal_file = Some(journal_file(&data, o.sim));
    }
    // `daemon.started_wall` of the object model: the one wall-clock read.
    #[allow(clippy::disallowed_methods)]
    {
        dopts.started_wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs_f64());
    }
    // A failed thread anywhere in the process (the daemon's own through
    // their guards, any other through the panic hook): the main loop
    // below halts the machine and exits non-zero, so a supervisor restarts
    // the daemon (which comes up latched) and the links close (the
    // boards' host-loss timeout is the last backstop).
    let failed: Arc<kiseki_printer::FailedThread> = Arc::default();
    {
        let f = failed.clone();
        dopts.on_fatal = Some(Arc::new(move |t: &str| f.record(t)));
        // Runs on the panicking thread before it unwinds (it may hold any
        // lock): it records the thread without taking a lock and starts
        // the exit timer, nothing else; a contained panic of the monitor's
        // feed is only printed (`kiseki_printer::panic_hook`). A guarded
        // thread's halt runs as it unwinds; the main loop waits for it
        // before exiting.
        std::panic::set_hook(kiseki_printer::panic_hook(
            std::panic::take_hook(),
            failed.clone(),
            start_exit_timer,
        ));
    }

    let stop = Arc::new(AtomicBool::new(false));
    let sigs: Arc<Signals> = Arc::default();
    // The signal handlers (signal-hook's) only write to a pipe; this
    // thread reads it. Registered before the daemon starts so a signal
    // never takes the default action (SIGUSR1's is to terminate).
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGUSR1,
        signal_hook::consts::SIGHUP,
    ])
    .map_err(|e| format!("signals: {e}"))?;
    let estop_slot: Arc<std::sync::OnceLock<kiseki_printer::DaemonHandle>> = Arc::default();
    let early_estop = Arc::new(AtomicBool::new(false));
    {
        let (stop, slot, early) = (stop.clone(), estop_slot.clone(), early_estop.clone());
        let sigs = sigs.clone();
        let tokens = tokens.clone();
        // A real-time thread outside any virtual world: it only hands the
        // stop to the daemon's intake, which never blocks.
        #[allow(clippy::disallowed_methods)] // a plain OS thread blocking on the signal pipe
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                for sig in signals.forever() {
                    if oneshot {
                        oneshot_signal(sig, &sigs, &slot, &early);
                        continue;
                    }
                    if sig == signal_hook::consts::SIGHUP {
                        // Queued as an API `config.reload`; before the
                        // daemon exists the config is being loaded anyway.
                        errln!("signal: SIGHUP, config reload and token file");
                        tokens.request_reload();
                        if let Some(h) = slot.get() {
                            h.reload_from_signal();
                        }
                    } else if sig == signal_hook::consts::SIGUSR1 {
                        errln!("signal: SIGUSR1, emergency stop");
                        // Before the daemon exists the stop waits in
                        // `early` and is applied right after the spawn.
                        early.store(true, Ordering::SeqCst);
                        if let Some(h) = slot.get()
                            && early.swap(false, Ordering::SeqCst)
                        {
                            h.estop_from_signal();
                        }
                    } else if stop.swap(true, Ordering::SeqCst) {
                        // The second signal: at once (the socket is
                        // removed by the next start, which replaces a
                        // stale one).
                        std::process::exit(130);
                    } else {
                        errln!("\nsignal: shutting down (again to exit at once)");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }

    let pace_stop = Arc::new(AtomicBool::new(false));
    // The daemon holds virtual time to real time by default; a one-shot
    // runs it as fast as the CPU allows unless `--pace` is given.
    let pace = match (o.pace, oneshot) {
        (Some(p), _) => Some(p),
        (None, false) => Some(1.0),
        (None, true) => None,
    };
    let pacer = if !o.sim {
        errln!("devices: real, from the config");
        None
    } else if virtual_time {
        match pace {
            Some(p) => {
                errln!("sim: virtual time, paced at {p}x real time");
                clock
                    .pace(p, Duration::from_millis(10), pace_stop.clone())
                    .transpose()
                    .map_err(|e| e.to_string())?
            }
            None => {
                errln!("sim: virtual time, as fast as possible");
                None
            }
        }
    } else {
        errln!("sim: real time");
        None
    };
    // One watcher for every thread of the process (ksk-jlr9 fix round 3):
    // whatever thread fails (a daemon thread, the one-shot's `keys` thread,
    // the signal thread, any helper), the machine is halted and the process
    // exits 70 from here, even when the thread that would otherwise notice
    // (the daemon's main loop, a one-shot loop) is blocked or is the one
    // that failed. The main thread's own paths call the same `fail_exit`,
    // which runs once per process.
    {
        let (f, slot) = (failed.clone(), estop_slot.clone());
        let ck = clock.clone();
        // A participant of the clock's world (the halt waits on it); a
        // daemon participant, so it never counts for liveness.
        let _detached = clock
            .spawn_daemon("fatal-watch", move || {
                loop {
                    if let (Some(t), Some(h)) = (f.get(), slot.get()) {
                        watcher_fail_exit(h, t);
                    }
                    ck.sleep(Duration::from_millis(20));
                }
            })
            .map_err(|e| e.to_string())?;
    }
    let daemon = Daemon::spawn(&clock, dopts).map_err(|e| e.to_string())?;
    let _ = estop_slot.set(daemon.handle());
    if let Some(f) = &feed {
        let h = daemon.handle();
        f.on_failure(move |t| h.note(kiseki_api::Level::Warn, t));
    }
    if early_estop.swap(false, Ordering::SeqCst) {
        daemon.handle().estop_from_signal();
    }
    let static_dir = o
        .static_dir
        .clone()
        .or_else(kiseki_httpd::default_static_dir);
    if oneshot {
        let srv = if o.socket.is_some() || o.listen.is_some() {
            match server::start(
                &daemon.handle(),
                ServerOptions {
                    unix: o.socket.clone(),
                    tcp: o.listen.clone(),
                    allow_origins: Vec::new(),
                    static_dir: None,
                    tokens: Some(tokens.clone()),
                    require_token: false,
                    disable_token: false,
                    feed: feed.clone(),
                },
            ) {
                Ok(s) => {
                    if let Some(p) = s.unix_path() {
                        errln!("api: unix socket {} (mode 0600)", p.display());
                    }
                    if let Some(a) = s.tcp_addr() {
                        errln!("api: ws://{a}/api/ws");
                    }
                    Some(s)
                }
                Err(e) => {
                    begin_shutdown();
                    daemon.shutdown();
                    return Err(format!("listen: {e}"));
                }
            }
        } else {
            None
        };
        // A panic on this thread (the one-shot's own loop) halts the
        // machine and exits 70 as a failed daemon thread does; the panic
        // hook has recorded it and started the exit timer.
        let code = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_oneshot(&o, &daemon, &sigs, &clock, &failed)
        }));
        let handle = daemon.handle();
        let Ok(code) = code else {
            fail_exit(&handle, failed.get().unwrap_or("main"));
        };
        #[cfg(feature = "test-hooks")]
        if std::env::var_os("KISEKI_TEST_PANIC_IN_SHUTDOWN").is_some() {
            panic_in_thread("test-shutdown");
        }
        // A panic in the shutdown itself takes the same path.
        begin_shutdown();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| daemon.shutdown())).is_err() {
            fail_exit(&handle, failed.get().unwrap_or("main"));
        }
        if let Some(t) = failed.get() {
            fail_exit(&handle, t);
        }
        if let Some(s) = srv {
            s.shutdown();
        }
        if let Some(f) = &feed {
            f.shutdown();
        }
        pace_stop.store(true, Ordering::SeqCst);
        if let Some(p) = pacer {
            let _ = p.join();
        }
        return Ok(oneshot::exit_code_after_shutdown(code, &sigs));
    }
    let srv = server::start(
        &daemon.handle(),
        ServerOptions {
            unix: o.socket.clone(),
            tcp: o.listen.clone(),
            allow_origins: o.allow_origins.clone(),
            static_dir: static_dir.clone(),
            tokens: Some(tokens.clone()),
            require_token: o.require_token,
            disable_token: o.disable_token,
            feed: feed.clone(),
        },
    )
    .map_err(|e| format!("listen: {e}"));
    let srv = match srv {
        Ok(s) => s,
        Err(e) => {
            begin_shutdown();
            daemon.shutdown();
            return Err(e);
        }
    };
    errln!(
        "printer `{printer}`; G-code files in {}",
        gcode_dir.display()
    );
    if let Some(p) = srv.unix_path() {
        errln!("api: unix socket {} (mode 0600)", p.display());
    }
    if let Some(a) = srv.tcp_addr() {
        if srv.token_required() {
            errln!(
                "api: every /api/ request on {a} needs an API token ({} in {}; no TLS: keep it on a trusted network)",
                tokens.count(),
                tokens.path().display()
            );
        } else if o.disable_token {
            errln!(
                "warning: --disable-web-auth-token: no API token and no Origin check on {a}; anyone who can reach this port, or any web page a browser on the network opens, controls the printer"
            );
        }
        if server::is_exposed(&a) {
            errln!(
                "note: a browser page may connect when it was opened at the address it reaches this daemon on (http://<address>:{}); a host name or a forwarded port needs --allow-origin http://NAME:PORT",
                a.port()
            );
        }
        match &static_dir {
            Some(d) => errln!(
                "api: ws://{a}/api/ws; web app http://{a}/#/control (files from {})",
                d.display()
            ),
            None => errln!("api: ws://{a}/api/ws; web app not built (web/README.md)"),
        }
        if o.no_telemetry {
            errln!("telemetry: off (--no-telemetry)");
        } else {
            errln!(
                "telemetry: the monitor feed on http://{a}/#/monitor (history {} MB; --no-telemetry: off)",
                o.history_mb
                    .unwrap_or(kiseki_printer::monitor::HISTORY_MB_DEFAULT)
            );
        }
    }
    while !stop.load(Ordering::SeqCst) {
        clock.sleep(Duration::from_millis(100));
        if let Some(t) = failed.get() {
            fail_exit(&daemon.handle(), t);
        }
    }
    let handle = daemon.handle();
    // A panic in the shutdown halts and exits 70, as in the one-shot path
    // (while SHUTTING the watcher leaves the failure to this thread).
    begin_shutdown();
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(feature = "test-hooks")]
        #[allow(clippy::panic)] // test hook: a panic on this thread is the point
        if std::env::var_os("KISEKI_TEST_PANIC_MAIN_IN_SHUTDOWN").is_some() {
            panic!("injected (KISEKI_TEST_PANIC_MAIN_IN_SHUTDOWN)");
        }
        daemon.shutdown();
    }))
    .is_err()
    {
        fail_exit(&handle, failed.get().unwrap_or("main"));
    }
    // A thread that failed during the shutdown: its guard halted the
    // machine; the exit code says so (the exit timer bounds a shutdown
    // that hangs on it).
    if let Some(t) = failed.get() {
        fail_exit(&handle, t);
    }
    srv.shutdown();
    if let Some(f) = &feed {
        f.shutdown();
    }
    pace_stop.store(true, Ordering::SeqCst);
    if let Some(p) = pacer {
        let _ = p.join();
    }
    // A thread that failed during the server shutdown or the pacer join:
    // the machine is already shut down, but the exit code must say so.
    if let Some(t) = failed.get() {
        fail_exit(&handle, t);
    }
    Ok(0)
}

/// Exit code after a failed thread.
const EXIT_THREAD_FAILED: i32 = 70;
/// How long the halt after a failed thread may take before the process
/// exits regardless (real time).
const FATAL_HALT_LIMIT: Duration = Duration::from_secs(3);

/// Exit with [`EXIT_THREAD_FAILED`] [`FATAL_HALT_LIMIT`] from now, whatever
/// the halt does (once per process; started by the panic hook).
fn start_exit_timer() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        #[allow(clippy::disallowed_methods)] // a plain OS timer outside every clock
        let _ = std::thread::Builder::new()
            .name("fatal-exit".into())
            .spawn(|| {
                std::thread::sleep(FATAL_HALT_LIMIT);
                exit(EXIT_THREAD_FAILED);
            });
    });
}

/// A thread failed: halt the machine and exit non-zero, within
/// [`FATAL_HALT_LIMIT`] whatever the halt does. When a guard's halt has
/// already begun, `fatal` returns only once it has finished.
fn fail_exit(h: &kiseki_printer::DaemonHandle, thread: &str) -> ! {
    // Once per process: a second caller (the watcher and the main thread,
    // or a panic inside the halt) waits for the first to exit; the exit
    // timer bounds both. The main thread may take over from its own
    // shutdown (state SHUTTING).
    if EXIT_STATE.swap(FAILING, Ordering::SeqCst) == FAILING {
        wait_for_exit();
    }
    fail_exit_now(h, thread)
}

fn fail_exit_now(h: &kiseki_printer::DaemonHandle, thread: &str) -> ! {
    errln!("kiseki-printer: thread `{thread}` failed; halting the machine and exiting");
    start_exit_timer();
    h.fatal("kiseki-printer process");
    exit(EXIT_THREAD_FAILED);
}

/// [`EXIT_STATE`]: running.
const RUNNING: u8 = 0;
/// [`EXIT_STATE`]: a `fail_exit` is halting and exiting.
const FAILING: u8 = 1;
/// [`EXIT_STATE`]: the main thread is shutting the daemon down (its own
/// path halts nothing twice; a failure meanwhile is the main thread's to
/// act on once the shutdown returns or panics).
const SHUTTING: u8 = 2;
static EXIT_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(RUNNING);

/// The watcher's claim: halt and exit unless the main thread is shutting
/// down or another caller is already failing.
fn watcher_fail_exit(h: &kiseki_printer::DaemonHandle, thread: &str) {
    if EXIT_STATE
        .compare_exchange(RUNNING, FAILING, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        fail_exit_now(h, thread);
    }
}

/// The main thread starts the daemon's shutdown: never alongside a
/// `fail_exit` (the halt and the shutdown would race on the machine).
fn begin_shutdown() {
    if EXIT_STATE
        .compare_exchange(RUNNING, SHUTTING, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        wait_for_exit();
    }
}

/// Another thread is halting and exiting: wait for it (the exit timer
/// bounds the wait).
#[allow(clippy::disallowed_methods)] // parks outside every clock until the process exits
fn wait_for_exit() -> ! {
    start_exit_timer();
    loop {
        std::thread::park();
    }
}

/// Test hook (feature `test-hooks`, never in a release build): a thread
/// named `name` that panics at once, as an unguarded helper thread would.
#[cfg(feature = "test-hooks")]
#[allow(clippy::panic)] // the injected failure itself
fn panic_in_thread(name: &str) {
    #[allow(clippy::disallowed_methods)] // a plain OS thread, as the helpers are
    let _ = std::thread::Builder::new()
        .name(name.into())
        .spawn(|| panic!("injected (KISEKI_TEST_PANIC_*)"))
        .map(std::thread::JoinHandle::join);
}

/// The latch file in the data directory: the simulator keeps its own, so
/// that a simulated estop or recover never touches the real printer's.
fn latch_file(data: &std::path::Path, sim: bool) -> PathBuf {
    data.join(if sim {
        "estop-latched-sim"
    } else {
        "estop-latched"
    })
}

/// The job journal in the data directory (the simulator's own, as the
/// latch).
fn journal_file(data: &std::path::Path, sim: bool) -> PathBuf {
    data.join(if sim { "job-sim.json" } else { "job.json" })
}

/// `replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT] [--static DIR]`:
/// serve a recording of the monitor's feed and the web app until stopped
/// (`replay.rs`).
fn replay_cmd(args: &[String]) -> i32 {
    use kiseki_printer::replay::{self, ReplayOptions};
    let usage = "usage: kiseki-printer replay FILE [--speed N] [--no-skip] [--listen ADDR:PORT] [--static DIR]";
    let mut file = None;
    let mut o = ReplayOptions::new(PathBuf::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |n: &str| it.next().cloned().ok_or(format!("{n} needs a value"));
        let r: Result<(), String> = (|| {
            match a.as_str() {
                "--speed" => {
                    o.speed = val("--speed")?
                        .parse()
                        .ok()
                        .filter(|v: &f64| v.is_finite() && *v >= 0.0)
                        .ok_or("--speed: a number >= 0 (0: as fast as possible)")?;
                }
                "--no-skip" => o.skip_gaps = false,
                "--listen" => o.addr = val("--listen")?,
                "--static" => o.static_dir = Some(val("--static")?.into()),
                "-h" | "--help" => return Err(usage.into()),
                x if x.starts_with("--") => return Err(format!("unknown option {x}\n{usage}")),
                x if file.is_none() => file = Some(PathBuf::from(x)),
                x => return Err(format!("replay takes one FILE (`{x}`)\n{usage}")),
            }
            Ok(())
        })();
        if let Err(e) = r {
            errln!("kiseki-printer: {e}");
            return oneshot::EXIT_USAGE;
        }
    }
    let Some(file) = file else {
        errln!("kiseki-printer: replay needs FILE (a recording)\n{usage}");
        return oneshot::EXIT_USAGE;
    };
    o.file = file;
    let mut signals = match signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
    ]) {
        Ok(s) => s,
        Err(e) => {
            errln!("kiseki-printer: signals: {e}");
            return oneshot::EXIT_FAILED;
        }
    };
    let r = match replay::start(&o) {
        Ok(r) => r,
        Err(e) => {
            errln!("kiseki-printer: replay {e}");
            return oneshot::EXIT_FAILED;
        }
    };
    if !r.addr.ip().is_loopback() {
        errln!(
            "warning: replay on {} is reachable from the network: no authentication; it serves the recording and the files of --static",
            r.addr
        );
    }
    match &r.static_dir {
        Some(d) => errln!("replay: serving {}", d.display()),
        None => errln!("replay: the web app is not built (web/README.md); serving a placeholder"),
    }
    errln!(
        "replay: {} at {}x; http://{}/#/monitor (feed ws://{}{})",
        o.file.display(),
        o.speed,
        r.addr,
        r.addr,
        kiseki_monitor::feed::WS_PATH
    );
    let _ = signals.forever().next();
    r.stop();
    oneshot::EXIT_OK
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("replay") {
        return code(replay_cmd(&args[1..]));
    }
    let o = match parse(&args) {
        Ok(o) => o,
        Err(u) => {
            errln!("kiseki-printer: {}", u.msg);
            return code(u.code);
        }
    };
    if o.cmd == Cmd::Check {
        return code(check(&o));
    }
    if let Cmd::Token(v) = &o.cmd {
        return code(token_cmd(&o, v));
    }
    let r = run(o);
    cleanup();
    match r {
        Ok(c) => code(c),
        Err(e) => {
            errln!("kiseki-printer: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn code(c: i32) -> std::process::ExitCode {
    std::process::ExitCode::from(u8::try_from(c).unwrap_or(1))
}

/// `check`: load and check the config, print its summary (exit 0), or
/// the diagnostics (exit 1). Opens nothing. Without `--sim` it also
/// refuses what every real start refuses before opening anything: what the
/// config describes but no firmware can be built for (a CAN bridge on a
/// chip without bridge firmware, `firmware_options::refuse_unbuilt`).
fn check(o: &Opts) -> i32 {
    match load_config(&o.config, &o.board_dirs, &o.include_dirs, o.sim) {
        Ok(cfg) => {
            for w in &cfg.warnings {
                errln!("{}", w.to_string().replace(": error: ", ": warning: "));
            }
            out!("{}", cfg.summary());
            let unbuilt: Vec<String> = if o.sim {
                Vec::new()
            } else {
                cfg.devices
                    .iter()
                    .filter_map(|d| kiseki_config::firmware_options::refuse_unbuilt(d).err())
                    .collect()
            };
            if !unbuilt.is_empty() {
                errln!(
                    "{}\nthe config loads, but a real start refuses it (`--sim` takes it)",
                    unbuilt.join("\n")
                );
                return oneshot::EXIT_FAILED;
            }
            oneshot::EXIT_OK
        }
        Err(e) => {
            errln!("{}", e.join("\n"));
            oneshot::EXIT_FAILED
        }
    }
}

/// The private data directory of a one-shot, removed by [`cleanup`].
static PRIVATE_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// A new private directory `$TMPDIR/kiseki-printer-<pid>-<n>` (mode 0700).
fn make_private_dir() -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let base = std::env::temp_dir();
    for n in 0..1000u32 {
        let d = base.join(format!("kiseki-printer-{}-{n}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&d) {
            Ok(()) => {
                if let Ok(mut g) = PRIVATE_DIR.lock() {
                    *g = Some(d.clone());
                }
                return Ok(d);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("{}: {e}", d.display())),
        }
    }
    Err(format!("no free private directory in {}", base.display()))
}

/// Remove the private data directory and restore the terminal: on every
/// exit path of a one-shot (`std::process::exit` runs no destructors).
fn cleanup() {
    tty::restore();
    let d = PRIVATE_DIR.lock().ok().and_then(|mut g| g.take());
    if let Some(d) = d {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// `std::process::exit` after [`cleanup`].
fn exit(code: i32) -> ! {
    cleanup();
    std::process::exit(code)
}

/// A signal in a one-shot. SIGINT/SIGTERM are counted (the run loop
/// cancels or aborts at the first); the second sends the emergency stop
/// at once, a third exits at once. SIGUSR1 is the emergency stop. SIGHUP
/// is ignored (no reload in a one-shot).
fn oneshot_signal(
    sig: i32,
    sigs: &Signals,
    slot: &std::sync::OnceLock<kiseki_printer::DaemonHandle>,
    early: &AtomicBool,
) {
    let estop = || {
        early.store(true, Ordering::SeqCst);
        if let Some(h) = slot.get()
            && early.swap(false, Ordering::SeqCst)
        {
            h.estop_from_signal();
        }
    };
    match sig {
        signal_hook::consts::SIGHUP => errln!("signal: SIGHUP ignored (one-shot)"),
        signal_hook::consts::SIGUSR1 => {
            errln!("signal: SIGUSR1, emergency stop");
            sigs.estop();
            estop();
        }
        _ => match sigs.stop() {
            1 => errln!("\nsignal: stopping cleanly (again to halt at once)"),
            2 => {
                errln!("signal: emergency stop");
                estop();
            }
            _ => exit(oneshot::EXIT_HALTED),
        },
    }
}

/// The one-shot after the daemon started: wait for the session, run the
/// command, return its exit code (the caller shuts the daemon down).
fn run_oneshot(
    o: &Opts,
    daemon: &Daemon,
    sigs: &Signals,
    clock: &kiseki_time::Clock,
    failed: &kiseki_printer::FailedThread,
) -> i32 {
    use std::io::Write;
    let c = daemon.handle().client();
    if let Err((code, why)) = oneshot::wait_ready(&c, sigs) {
        errln!("kiseki-printer: {why}");
        return code;
    }
    if failed.get().is_some() {
        return oneshot::EXIT_THREAD_FAILED;
    }
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("KISEKI_TEST_PANIC_THREAD").is_some() {
        panic_in_thread("test-helper");
    }
    #[allow(clippy::disallowed_methods)] // wall time of the run, for the footer only
    let wall0 = std::time::Instant::now();
    let t0 = clock.now();
    let quiet = o.quiet;
    let code = match &o.cmd {
        Cmd::Run(path) => {
            use std::io::IsTerminal;
            let term = std::io::stdout().is_terminal();
            let keys = term && !quiet && std::io::stdin().is_terminal();
            if keys {
                errln!("keys: p pause, r resume, c cancel; Ctrl-C cancel (twice: halt)");
                tty::keys(daemon.handle());
            }
            let (mut last_state, mut last_plain) = (String::new(), None::<f64>);
            let mut out = |m: Out| match m {
                Out::Job(st, heaters) => {
                    if quiet {
                        return;
                    }
                    let changed = st.state != last_state;
                    last_state.clone_from(&st.state);
                    let line = kiseki_api::text::job_line(&st, &heaters);
                    if term {
                        out!("\r{line}\x1b[K");
                        if changed {
                            outln!();
                        }
                        let _ = std::io::stdout().flush();
                    } else if changed || last_plain.is_none_or(|t| st.elapsed_s >= t + 10.0) {
                        last_plain = Some(st.elapsed_s);
                        outln!("{line}");
                    }
                }
                Out::Lines(_) => {}
                Out::Text(t) => {
                    if !quiet {
                        outln!("{t}");
                    }
                }
                Out::Error(e) => errln!("{e}"),
                Out::Final(f) => {
                    if term && !quiet {
                        outln!();
                    }
                    outln!("{f}");
                }
            };
            oneshot::run_job(&c, path, sigs, &mut out)
        }
        Cmd::Exec(args) => {
            let lines = match oneshot::split_lines(args, &mut std::io::stdin().lock()) {
                Ok(l) => l,
                Err(e) => {
                    errln!("kiseki-printer: stdin: {e}");
                    return oneshot::EXIT_USAGE;
                }
            };
            let mut shown = false;
            let mut out = |m: Out| exec_out(quiet, &mut shown, m);
            let code = oneshot::exec_lines(&c, &lines, sigs, &mut out);
            end_lines(shown);
            code
        }
        Cmd::ExecFile(path, stats) => {
            let text = if path.as_os_str() == "-" {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut s).map(|_| s)
            } else {
                std::fs::read_to_string(path)
            };
            let text = match text {
                Ok(t) => t,
                Err(e) => {
                    errln!("kiseki-printer: {}: {e}", path.display());
                    return oneshot::EXIT_FAILED;
                }
            };
            let lines: Vec<String> = text.lines().map(String::from).collect();
            let mut shown = false;
            let mut out = |m: Out| exec_out(quiet, &mut shown, m);
            let code = oneshot::exec_batch(&c, lines, *stats, sigs, &mut out);
            end_lines(shown);
            code
        }
        Cmd::Daemon | Cmd::Check | Cmd::Token(_) => oneshot::EXIT_USAGE,
    };
    tty::restore();
    if o.sim && !quiet {
        let machine = clock.elapsed(t0).as_secs_f64();
        #[allow(clippy::disallowed_methods)] // wall time, for the footer only
        let wall = wall0.elapsed().as_secs_f64().max(1e-9);
        errln!(
            "machine time {machine:.1} s, wall time {wall:.1} s, {:.1}x real time",
            machine / wall
        );
    }
    code
}

/// What `exec` prints. The line count (`N lines`) is drawn on stderr, only
/// on a terminal and not with `--quiet`, redrawn with `\r`; `shown` says it
/// is on screen, and it is wiped before any other output.
fn exec_out(quiet: bool, shown: &mut bool, m: Out) {
    use std::io::{IsTerminal as _, Write as _};
    if let Out::Lines(n) = m {
        if !quiet && std::io::stderr().is_terminal() {
            let _ = write!(std::io::stderr(), "\r{n} lines\x1b[K");
            *shown = true;
        }
        return;
    }
    if *shown {
        let _ = write!(std::io::stderr(), "\r\x1b[K");
        *shown = false;
    }
    match m {
        Out::Text(t) if !quiet => outln!("{t}"),
        Out::Error(e) => errln!("{e}"),
        Out::Final(f) => outln!("{f}"),
        _ => {}
    }
}

/// End the line count's line when the command finishes.
fn end_lines(shown: bool) {
    if shown {
        errln!();
    }
}

/// Terminal keys for `run` (`p`/`r`/`c`, as the standalone `print`).
mod tty {
    use kiseki_api::Call;
    use kiseki_printer::{DaemonHandle, Sink};
    use std::sync::Arc;

    /// The terminal settings to restore (`stty -g`) while keys are read.
    static SAVED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    struct Nowhere;
    impl Sink for Nowhere {
        fn send(&self, _: &Arc<kiseki_api::ServerMessage>) {}
    }

    /// Restore the terminal if keys were read (every exit path).
    pub fn restore() {
        let saved = SAVED.lock().ok().and_then(|mut g| g.take());
        if let (Some(s), Ok(t)) = (saved, std::fs::File::open("/dev/tty")) {
            let _ = std::process::Command::new("stty").arg(s).stdin(t).status();
        }
    }

    /// Put the terminal in cbreak mode and read keys on a thread outside
    /// every clock; each key is one request (`job.pause`, `job.resume`,
    /// `job.cancel`) from a client of its own, whose answers go nowhere.
    pub fn keys(h: DaemonHandle) {
        use std::io::Read;
        let tty = || std::fs::File::open("/dev/tty").ok();
        let saved = tty().and_then(|t| {
            std::process::Command::new("stty")
                .arg("-g")
                .stdin(t)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        });
        if let Ok(mut g) = SAVED.lock() {
            *g = saved;
        }
        if let Some(t) = tty() {
            let _ = std::process::Command::new("stty")
                .args(["-icanon", "-echo", "min", "1"])
                .stdin(t)
                .status();
        }
        let c = h.connect(Arc::new(Nowhere));
        #[allow(clippy::disallowed_methods)] // a plain OS thread blocking on the terminal
        let _ = std::thread::Builder::new()
            .name("keys".into())
            .spawn(move || {
                let mut b = [0u8; 1];
                let mut stdin = std::io::stdin();
                let mut id = 1u64;
                while stdin.read(&mut b).is_ok_and(|n| n == 1) {
                    let call = match b[0] {
                        b'p' | b'P' => Call::JobPause,
                        b'r' | b'R' => Call::JobResume,
                        b'c' | b'C' => Call::JobCancel,
                        _ => continue,
                    };
                    h.submit(c, id, call);
                    id += 1;
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &str) -> Vec<String> {
        a.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn token_verbs_parse() {
        let p = |a: &str| parse(&args(a));
        assert_eq!(
            p("--config c.kdl token add phone").ok().map(|o| o.cmd),
            Some(Cmd::Token(TokenCmd::Add("phone".into())))
        );
        assert_eq!(
            p("--config c.kdl --data /d token list").ok().map(|o| o.cmd),
            Some(Cmd::Token(TokenCmd::List))
        );
        assert_eq!(
            p("--config c.kdl token remove phone").ok().map(|o| o.cmd),
            Some(Cmd::Token(TokenCmd::Remove("phone".into())))
        );
        for bad in [
            "--config c.kdl token",
            "--config c.kdl token add",
            "--config c.kdl token list x",
            "--config c.kdl token add a b",
            "--config c.kdl token drop a",
            "--config c.kdl --listen 0.0.0.0:1 token list",
            "--config c.kdl --require-token token list",
        ] {
            let e = p(bad).err().map(|u| u.code);
            assert_eq!(e, Some(oneshot::EXIT_USAGE), "{bad}");
        }
        assert!(
            p("--config c.kdl --require-token")
                .ok()
                .is_some_and(|o| o.require_token)
        );
    }

    #[test]
    fn disable_web_auth_token() {
        let p = |a: &str| parse(&args(a));
        let l = |a: &str| p(a).ok().map(|o| (o.disable_token, o.listen));
        // Every interface on the default port, or the address given.
        assert_eq!(
            l("--config c.kdl --socket /s --disable-web-auth-token"),
            Some((true, Some("0.0.0.0:8780".into())))
        );
        assert_eq!(
            l("--config c.kdl --socket /s --disable-web-auth-token --listen 10.0.0.2:9000"),
            Some((true, Some("10.0.0.2:9000".into())))
        );
        assert_eq!(
            l("--config c.kdl --socket /s"),
            Some((false, Some(kiseki_api::DEFAULT_ADDR.into())))
        );
        for bad in [
            "--config c.kdl --socket /s --disable-web-auth-token --require-token",
            "--config c.kdl --socket /s --disable-web-auth-token --no-listen",
            "--config c.kdl --disable-web-auth-token check",
            "--config c.kdl --disable-web-auth-token exec G28",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn telemetry_flags() {
        let p = |a: &str| parse(&args(a));
        let t = |s: &str| p(s).ok().map(|o| (o.no_telemetry, o.history_mb));
        assert_eq!(t("--config c.kdl --socket /s"), Some((false, None)));
        assert_eq!(
            t("--config c.kdl --socket /s --no-telemetry"),
            Some((true, None))
        );
        assert_eq!(
            t("--config c.kdl --socket /s --telemetry-history-mb 64"),
            Some((false, Some(64)))
        );
        for bad in [
            "--config c.kdl --socket /s --telemetry-history-mb 3",
            "--config c.kdl --socket /s --telemetry-history-mb 1025",
            "--config c.kdl --socket /s --telemetry-history-mb x",
            "--config c.kdl --socket /s --no-telemetry --telemetry-history-mb 64",
            "--config c.kdl --socket /s --no-telemetry --telemetry",
            "--config c.kdl --socket /s --no-listen --telemetry-history-mb 64",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        // The feed runs in the daemon with a TCP port and telemetry on.
        let feed = |a: &str| p(a).ok().map(|o| serves_feed(&o));
        assert_eq!(feed("--config c.kdl --socket /s"), Some(true));
        assert_eq!(feed("--config c.kdl --socket /s --no-listen"), Some(false));
        assert_eq!(
            feed("--config c.kdl --socket /s --no-telemetry"),
            Some(false)
        );
        assert_eq!(feed("--config c.kdl run f.gcode"), Some(false));
        // A one-shot has the feed with `--telemetry --listen`, only then;
        // the daemon has it by default and refuses the flag. The raw
        // socket forms are gone, with a hint.
        assert_eq!(
            feed("--config c.kdl --telemetry --listen 127.0.0.1:0 run f.gcode"),
            Some(true)
        );
        assert_eq!(
            feed("--config c.kdl --telemetry --listen 127.0.0.1:0 exec G28"),
            Some(true)
        );
        for bad in [
            "--config c.kdl --telemetry run f.gcode",
            "--config c.kdl --telemetry --socket /s",
            "--config c.kdl --telemetry check",
            "--config c.kdl --telemetry --listen 127.0.0.1:0",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        let e = p("--config c.kdl --socket /s --telemetry=/tmp/t.sock")
            .err()
            .map(|u| u.msg)
            .unwrap_or_default();
        assert!(
            e.contains("is gone") && e.contains("--telemetry --listen"),
            "{e}"
        );
        // The proxy's flags are gone, with a hint.
        for gone in ["--no-monitor", "--monitor 127.0.0.1:8765"] {
            let e = p(&format!("--config c.kdl --socket /s {gone}"))
                .err()
                .map(|u| u.msg)
                .unwrap_or_default();
            assert!(e.contains("--no-telemetry"), "{e}");
        }
        // Daemon only.
        for f in ["--no-telemetry", "--telemetry-history-mb 64"] {
            let e = p(&format!("--config c.kdl {f} check"))
                .err()
                .map(|u| u.code);
            assert_eq!(e, Some(oneshot::EXIT_USAGE), "{f}");
        }
    }

    #[test]
    fn a_token_is_required_off_loopback_or_when_asked() {
        assert!(!token_required("127.0.0.1:8780", false));
        assert!(!token_required("[::1]:8780", false));
        assert!(token_required("127.0.0.1:8780", true));
        assert!(token_required("0.0.0.0:8780", false));
        assert!(token_required("[::]:8780", false));
        assert!(token_required("192.168.1.20:8780", false));
    }

    #[test]
    fn the_simulator_has_its_own_latch_file() {
        let d = std::path::Path::new("/data");
        assert_ne!(latch_file(d, true), latch_file(d, false));
        assert_eq!(latch_file(d, false), d.join("estop-latched"));
        assert_ne!(journal_file(d, true), journal_file(d, false));
        assert_eq!(journal_file(d, false), d.join("job.json"));
    }

    /// Under `--sim` an eddy calibration never writes next to the real
    /// config: the file is `$TMPDIR/kiseki-sim-<name>` (the CLI's rule);
    /// without `--sim` it is the config's own.
    #[test]
    fn the_simulator_writes_its_eddy_calibration_to_the_temp_dir() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = root.join("configs/printers/ender3-skr-mini-test-fixture.kdl");
        let file = |sim| {
            load_config(&cfg, &[], &[], sim)
                .ok()
                .and_then(|c| c.eddy_probe)
                .map(|p| p.calibration_file)
                .unwrap_or_default()
        };
        let (real, sim) = (file(false), file(true));
        assert!(real.starts_with(root.join("configs/printers")), "{real:?}");
        assert_eq!(
            sim.parent(),
            Some(std::env::temp_dir().as_path()),
            "{sim:?}"
        );
        assert!(
            sim.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("kiseki-sim-")),
            "{sim:?}"
        );
    }

    /// A `--board-dir` that is not a directory fails the load (start and
    /// reload share this function): the daemon stays in `config-error`.
    #[test]
    fn a_missing_board_dir_is_a_config_error_even_when_the_board_is_found() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = root.join("configs/printers/ender3-skr-mini-test-fixture.kdl");
        assert!(load_config(&cfg, &[], &[], true).is_ok());
        let e = load_config(&cfg, &[PathBuf::from("/nonexistent-board-dir")], &[], true)
            .err()
            .unwrap_or_default();
        assert!(
            e.join("\n").contains("--board-dir /nonexistent-board-dir"),
            "{e:?}"
        );
        let e = load_config(&cfg, &[], &[PathBuf::from("/nonexistent-inc")], true)
            .err()
            .unwrap_or_default();
        assert!(e.join("\n").contains("--include-dir"), "{e:?}");
    }
}
