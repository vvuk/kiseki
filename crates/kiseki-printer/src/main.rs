// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-printer`: the host daemon, slices 1
//! and 2: the config's real devices, or a simulated printer with `--sim`;
//! and the same core as a one-shot command (`check`, `run FILE` / `print FILE`, `exec LINE...`).
//!
//! ```text
//! ks-printer serve [OPTIONS] [--config FILE]         the daemon
//! ks-printer check [OPTIONS] --config FILE
//! ks-printer run|print [OPTIONS] --config FILE FILE
//! ks-printer exec [OPTIONS] --config FILE LINE... | exec ... --file FILE [--stats]
//! ks-printer token add|list|remove --config FILE [NAME] [--data DIR]
//! ks-printer replay [OPTIONS] FILE
//! ```
//!
//! `--config` is global: it may stand before or after the subcommand.
//!
//! The options of each are in `cli.rs` (`ks-printer --help`,
//! `ks-printer <mode> --help`).
//!
//! One-shot (`run`, `exec`): no listener unless `--socket`/`--listen`, a
//! private temporary data directory removed at exit unless `--data`,
//! bring-up once (failure: exit 3), under `--sim` virtual time as fast as
//! the CPU allows unless `--sim-pace N`/`--sim-realtime`; the end is the daemon's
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
//!   ask for real-time priority as the standalone `ks` did (config
//!   `realtime-priority #false` or `--no-rt` turns it off).
//! * `--sim`: a simulated printer in virtual time held to real time
//!   (`--sim-pace N`: N times real time, default 1; still seeded and
//!   deterministic), or on the real clock with `--sim-realtime` (not
//!   deterministic).
//! * `--socket PATH`: the Unix socket (default
//!   `$XDG_RUNTIME_DIR/kiseki.sock`, mode 0600; required when
//!   `XDG_RUNTIME_DIR` is not set).
//! * `--listen ADDR[:PORT]` (a bare IP uses 8780): the WebSocket (`/api/ws`) and the web app
//!   (default `0.0.0.0:8780`, every address of the host: user decision
//!   2026-12-16, K-938). An address that is not loopback is reachable
//!   from the network: every `/api/` request there needs an API token or
//!   the password (default "kiseki", K-920), and the daemon refuses to
//!   start without one (`machine { password #false }` and no token: add a
//!   token, set a password, or `--listen 127.0.0.1`). Such a port allows
//!   every browser `Origin` unless `--allow-origin` restricts it. Any
//!   process of any local user can open a loopback port, which needs no
//!   token and keeps the Origin rule (`--no-listen`: the owner-only
//!   socket alone).
//! * `--require-token`: a token on a loopback port too (behind a local
//!   proxy); every origin is then allowed as on any port with a token.
//! * `--disable-web-auth`: no token and no Origin check on any address;
//!   the default listen address is then `127.0.0.1:8780` (loopback), and
//!   `--listen 0.0.0.0` opens the network on purpose. Anyone who can reach
//!   the port, or any page a browser that reaches it opens, controls the
//!   printer.
//! * `token add NAME | list | remove NAME`: the token file
//!   `<data>/state/<printer>/tokens` (mode 0600), whether or not the daemon runs; `add`
//!   prints the new token once. A running daemon reads the file again
//!   within a second (or at SIGHUP) and closes the connections of a
//!   removed token.
//! * `--allow-origin ORIGIN`: on a port with a token, restricts the
//!   origins a browser page may connect from to these and the daemon's
//!   own addresses; on a loopback port without a token, a further origin
//!   beside them (the Vite dev server: `http://localhost:5173`).
//! * Telemetry (`docs/monitor.md`): on by default in the daemon. The
//!   sampler feeds the monitor's feed in this process, served on the TCP
//!   port at `/monitor/ws` and `/monitor/history` under the same token
//!   check; a panic in the feed
//!   turns it off and nothing else. `--telemetry-history-mb N`: the
//!   feed's history, N MB (default 32, 4 to 1024). `--no-telemetry`: no
//!   sampler and no feed; the two paths answer `404`. `--no-listen`: no
//!   feed (nothing could read it).
//! * `--data DIR`: the data directory (default `$KISEKI_DATA`, else
//!   `$XDG_DATA_HOME/kiseki`, else `~/.local/share/kiseki`:
//!   `kiseki_config::data_dir`, user decision 2026-12-15). The print files
//!   are in `DIR/files/`, shared by every printer (uploads: `PUT
//!   /api/files/NAME` on the TCP port); the printer's state is in
//!   `DIR/state/<printer>/` (K-861): the tokens, the latch, the firmware
//!   upload staging and the job journal `job.json` (`job-sim.json` with
//!   `--sim`): a job the daemon was stopped in is reported `interrupted`
//!   at the next start, never resumed. A relative `DIR` is made absolute.
//!   A latch file of an earlier layout (`DIR/<printer>/estop-latched[-sim]`
//!   or `DIR/estop-latched[-sim]`) counts as set ([`carry_old_latch`]); a
//!   token file there is reported, not used.
//! * `--telemetry` (one-shots only, with `--listen`): the monitor's feed
//!   on the one-shot's port, for `ks monitor` (the daemon has it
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

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]

// Output never panics (review finding 1): `println!` panics on a closed
// pipe, and in a one-shot that panic on the main thread would skip the
// shutdown (heaters off, motors released). A failed write is ignored;
// the run ends through its normal path.
macro_rules! outln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(kiseki_term::stdout(), $($t)*);
    }};
}
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(kiseki_term::stdout(), $($t)*);
    }};
}
macro_rules! errln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(kiseki_term::stderr(), $($t)*);
    }};
}

mod cli;

use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_machine::sim::SimOptions;
use kiseki_machine::sim::rotor::RotorError;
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
    /// `serve`: the daemon.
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
/// only way out: `--no-listen` has no monitor client) and telemetry on, or a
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
    /// `config` was named (`--config`, `$KISEKI_CONFIG`, an existing XDG
    /// file), not the place `serve` takes when there is none.
    config_named: bool,
    board_dirs: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    sim: bool,
    seed: u64,
    /// `--sim-pace N` as given.
    pace: Option<f64>,
    realtime: bool,
    no_rt: bool,
    socket: Option<PathBuf>,
    listen: Option<String>,
    allow_origins: Vec<String>,
    require_token: bool,
    /// `--disable-web-auth` (daemon only).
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
    /// `check --effective`: print the merged config.
    effective: bool,
    /// `check --overlay`: the overlays to apply, in order.
    overlays: Vec<String>,
    /// Simulator shape (`--sim` only).
    sim_pty: bool,
    sim_scale: Option<f64>,
    sim_start: Option<[f64; 3]>,
    sim_bed_tilt: Option<[f64; 3]>,
    sim_bed_surface: Option<[f64; 3]>,
    /// `--sim-rotor-error`: periodic position errors of simulated motors.
    sim_rotor_errors: Vec<RotorError>,
    /// `--sim-mscnt`: where simulated drivers' microstep counters start.
    sim_mscnt: Vec<(String, u16)>,
    /// `--sim-firmware-mismatch` devices.
    sim_firmware_mismatch: Vec<String>,
    /// `--fw-tool` (daemon only).
    fw_tool: Option<PathBuf>,
    /// `--sim-flash` (daemon only).
    sim_flash: bool,
    unknown: Option<kiseki_gcode::UnknownPolicy>,
    stop_at_corners: bool,
    merge_tolerance: Option<f64>,
    allow_firmware_mismatch: bool,
    force_can_reset: bool,
    cmd: Cmd,
}

/// The subcommand words (a usage error after one exits 64, after `serve`
/// 1 as the daemon's always did).
const SUBCOMMANDS: [&str; 7] = ["serve", "check", "run", "print", "exec", "token", "replay"];

/// What the command line asks for.
enum Parsed {
    /// The daemon, a one-shot or `token`.
    Opts(Box<Opts>),
    /// `replay FILE`.
    Replay(cli::ReplayArgs),
}

/// A usage error: exit 64 with a subcommand, 1 for the daemon as before.
/// Clap's own (help and version included), or one of ours.
struct Usage {
    code: i32,
    err: Result<clap::Error, String>,
}

impl Usage {
    #[cfg(test)]
    fn msg(&self) -> String {
        match &self.err {
            Ok(e) => e.render().to_string(),
            Err(m) => m.clone(),
        }
    }
}

/// The long options that take a value (from the clap definition), so the
/// scan for the mode can skip their values.
fn value_options() -> Vec<String> {
    use clap::CommandFactory as _;
    fn walk(c: &clap::Command, out: &mut Vec<String>) {
        for a in c.get_arguments() {
            if let (true, Some(l)) = (
                a.get_num_args().is_some_and(|n| n.takes_values()),
                a.get_long(),
            ) {
                out.push(format!("--{l}"));
            }
        }
        for s in c.get_subcommands() {
            walk(s, out);
        }
    }
    let mut v = Vec::new();
    let mut c = cli::Cli::command();
    c.build();
    walk(&c, &mut v);
    v
}

/// The arguments before a bare `--`.
fn before_dashes(args: &[String]) -> &[String] {
    let n = args.iter().position(|a| a == "--").unwrap_or(args.len());
    &args[..n]
}

/// The mode word of a command line: the first subcommand word that is not
/// the value of an option, before any `--`.
fn mode_word(args: &[String]) -> Option<&str> {
    let values = value_options();
    let mut it = before_dashes(args).iter().map(String::as_str);
    while let Some(a) = it.next() {
        if SUBCOMMANDS.contains(&a) {
            return Some(a);
        }
        if values.iter().any(|v| v == a) {
            it.next();
        }
    }
    None
}

/// What replaced a former flag, for the command lines that used it: the
/// simulator flags that gained the `sim-` prefix (in the modes that have
/// them), and the daemon's former monitor flags on a one-shot (`run`,
/// `exec`, `check`). Arguments after `--` are not looked at.
fn gone_hint(args: &[String]) -> Option<String> {
    let mode = mode_word(args)?;
    let args = before_dashes(args);
    if mode == "replay" {
        if args
            .iter()
            .any(|a| a == "--pace" || a.starts_with("--pace="))
        {
            return Some("--pace: replay's rate is --speed".into());
        }
    } else if matches!(mode, "serve" | "run" | "print" | "exec") {
        for a in args {
            let name = a.split('=').next().unwrap_or(a);
            for old in ["seed", "pace", "realtime"] {
                if name == format!("--{old}") {
                    return Some(format!("--{old} was renamed to --sim-{old}"));
                }
            }
        }
    }
    if matches!(mode, "check" | "run" | "print" | "exec") {
        for a in args {
            if a == "--monitor" || a.starts_with("--monitor=") || a == "--no-monitor" {
                return Some(
                    "--monitor/--no-monitor are gone: the monitor's feed runs in the daemon; \
                     a one-shot serves it with --telemetry --listen ADDR"
                        .into(),
                );
            }
            if a.starts_with("--telemetry=") {
                return Some(
                    "--telemetry=PATH|ADDR:PORT is gone: the raw telemetry socket was removed; \
                     use --telemetry --listen ADDR for the monitor feed"
                        .into(),
                );
            }
        }
    }
    None
}

/// The lookup of the printer config the flag did not give (`$KISEKI_CONFIG`,
/// then the XDG file; `kiseki_config::lookup`).
type FindConfig<'a> = &'a dyn Fn(Option<&std::path::Path>) -> Result<PathBuf, String>;

fn parse(args: &[String]) -> Result<Parsed, Usage> {
    parse_with(args, &|flag| {
        let c = kiseki_config::lookup::find_config_in_process(flag)?;
        if let Some(note) = c.note() {
            errln!("{note}");
        }
        Ok(c.path)
    })
}

fn parse_with(args: &[String], find: FindConfig<'_>) -> Result<Parsed, Usage> {
    use clap::Parser as _;
    // A mode other than `serve`: 64; the daemon (and no mode) 1.
    let code = match mode_word(args) {
        Some("serve") | None => 1,
        Some(_) => kiseki_printer::oneshot::EXIT_USAGE,
    };
    if let Some(m) = gone_hint(args) {
        return Err(Usage { code, err: Err(m) });
    }
    // `--config` may stand before or after the mode, but only once.
    let configs = before_dashes(args)
        .iter()
        .filter(|a| *a == "--config" || a.starts_with("--config="))
        .count();
    if configs > 1 {
        return Err(Usage {
            code,
            err: Err("--config is given more than once".into()),
        });
    }
    let c = cli::Cli::try_parse_from(
        std::iter::once("ks-printer").chain(args.iter().map(String::as_str)),
    )
    .map_err(|e| Usage { code, err: Ok(e) })?;
    from_cli(c, find).map_err(|m| Usage { code, err: Err(m) })
}

impl Opts {
    fn new(config: PathBuf, cmd: Cmd) -> Opts {
        Opts {
            config,
            config_named: true,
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
            effective: false,
            overlays: Vec::new(),
            sim_pty: false,
            sim_scale: None,
            sim_start: None,
            sim_bed_tilt: None,
            sim_bed_surface: None,
            sim_rotor_errors: Vec::new(),
            sim_mscnt: Vec::new(),
            sim_firmware_mismatch: Vec::new(),
            fw_tool: None,
            sim_flash: false,
            unknown: None,
            stop_at_corners: false,
            merge_tolerance: None,
            allow_firmware_mismatch: false,
            force_can_reset: false,
            cmd,
        }
    }

    fn load(&mut self, l: cli::LoadArgs) {
        self.board_dirs = l.board_dirs;
        self.include_dirs = l.include_dirs;
    }

    fn machine(&mut self, s: cli::SimArgs, m: cli::MachineArgs) {
        self.sim = s.sim;
        self.seed = s.seed;
        self.pace = s.pace;
        self.realtime = s.realtime;
        self.sim_pty = s.sim_pty;
        self.sim_scale = s.sim_scale;
        self.sim_start = s.sim_start;
        self.sim_bed_tilt = s.sim_bed_tilt;
        self.sim_bed_surface = s.sim_bed_surface;
        self.sim_rotor_errors = s.sim_rotor_errors;
        self.sim_mscnt = s.sim_mscnt;
        self.sim_firmware_mismatch = s.sim_firmware_mismatch;
        self.unknown = m.unknown;
        self.stop_at_corners = m.stop_at_corners;
        self.merge_tolerance = m.merge_tolerance;
        self.allow_firmware_mismatch = m.allow_firmware_mismatch;
        self.force_can_reset = m.force_can_reset;
        self.no_rt = m.no_rt;
    }

    fn oneshot(&mut self, o: cli::OneShot) {
        self.load(o.load);
        self.machine(o.sim, o.machine);
        self.socket = o.socket;
        self.listen = o
            .listen
            .map(|l| kiseki_api::listen_addr(&l, kiseki_api::DEFAULT_PORT));
        self.data = o.data;
        self.telemetry = o.telemetry;
        self.quiet = o.quiet;
    }
}

/// The clap result as `Opts`: what clap cannot say itself (the config of
/// the default lookup of every mode but `replay`, the daemon's defaults, the former flags).
fn from_cli(c: cli::Cli, find: FindConfig<'_>) -> Result<Parsed, String> {
    use cli::{Sub, TokenVerb};
    let config = c.config;
    if let Sub::Replay(r) = c.cmd {
        if config.is_some() {
            return Err("replay takes no config: --config does not apply".into());
        }
        return Ok(Parsed::Replay(r));
    }
    let (config, named) = match (find(config.as_deref()), &c.cmd) {
        (Ok(p), _) => (p, true),
        // The daemon with no config anywhere: it comes up with none
        // (`missing`) and the setup page writes the XDG file.
        (Err(e), Sub::Serve(_)) if config.is_none() => {
            let p = kiseki_config::lookup::xdg_config_file(&|k| std::env::var(k).ok()).ok_or(e)?;
            errln!(
                "no printer config yet: serving the setup page; it writes {}",
                p.display()
            );
            (p, false)
        }
        (Err(e), _) => return Err(e),
    };
    let o = match c.cmd {
        Sub::Replay(_) => unreachable!("handled above"),
        Sub::Serve(d) => {
            let mut o = daemon(config, d)?;
            o.config_named = named;
            o
        }
        Sub::Check(a) => {
            let mut o = Opts::new(config, Cmd::Check);
            o.load(a.load);
            o.sim = a.sim;
            o.effective = a.effective;
            o.overlays = a.overlay;
            o
        }
        Sub::Run(a) => {
            let mut o = Opts::new(config, Cmd::Run(a.file));
            o.oneshot(a.o);
            o
        }
        Sub::Exec(a) => {
            let cmd = match a.file {
                Some(f) => Cmd::ExecFile(f, a.stats),
                None => Cmd::Exec(a.lines),
            };
            let mut o = Opts::new(config, cmd);
            o.oneshot(a.o);
            o
        }
        Sub::Token { verb } => {
            let (at, v) = match verb {
                TokenVerb::Add { at, name } => (at, TokenCmd::Add(name)),
                TokenVerb::List { at } => (at, TokenCmd::List),
                TokenVerb::Remove { at, name } => (at, TokenCmd::Remove(name)),
            };
            let mut o = Opts::new(config, Cmd::Token(v));
            o.data = at.data;
            o
        }
    };
    Ok(Parsed::Opts(Box::new(o)))
}

/// The daemon's options with their defaults.
fn daemon(config: PathBuf, d: cli::ServeArgs) -> Result<Opts, String> {
    if d.gone.monitor.is_some() || d.gone.no_monitor {
        let f = if d.gone.no_monitor {
            "--no-monitor"
        } else {
            "--monitor"
        };
        return Err(format!(
            "{f} is gone: the monitor's feed runs in the daemon (--no-telemetry turns it off)"
        ));
    }
    match d.gone.telemetry {
        Some(Some(_)) => {
            return Err(
                "--telemetry=PATH|ADDR:PORT is gone: the raw telemetry socket was removed; \
                 the feed is the daemon's /monitor/ws (a one-shot: --telemetry --listen ADDR)"
                    .into(),
            );
        }
        Some(None) => {
            return Err(
                "--telemetry applies to one-shots (run, exec); the daemon has the monitor feed by default (--no-telemetry turns it off)"
                    .into(),
            );
        }
        None => {}
    }
    let mut o = Opts::new(config, Cmd::Daemon);
    o.load(d.load);
    o.machine(d.sim, d.machine);
    let a = d.api;
    o.socket = a.socket.or_else(kiseki_api::default_socket);
    if o.socket.is_none() {
        return Err(format!(
            "{} with --socket PATH",
            kiseki_api::NO_DEFAULT_SOCKET
        ));
    }
    o.listen = match (a.listen, a.no_listen) {
        (_, true) => None,
        (Some(l), false) => Some(kiseki_api::listen_addr(&l, kiseki_api::DEFAULT_PORT)),
        // Without auth the port stays on loopback unless `--listen` opens
        // it: opening the network without a login is an explicit choice.
        (None, false) if a.disable_token => Some(kiseki_api::DEFAULT_ADDR.into()),
        (None, false) => Some(kiseki_api::DEFAULT_LISTEN.into()),
    };
    o.allow_origins = a.allow_origins;
    o.require_token = a.require_token;
    o.disable_token = a.disable_token;
    o.static_dir = a.static_dir;
    o.fw_tool = a.fw_tool;
    o.sim_flash = a.sim_flash;
    o.data = a.data;
    o.no_telemetry = a.no_telemetry;
    o.history_mb = a.history_mb;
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

/// `token add|list|remove`: on `<data>/state/<printer>/tokens`, the daemon's
/// (`--data`, else the default data directory). The config itself is not
/// loaded.
fn token_cmd(o: &Opts, verb: &TokenCmd) -> i32 {
    use kiseki_printer::auth;
    let root = o
        .data
        .clone()
        .map_or_else(kiseki_config::data_dir, kiseki_config::data_dir::absolute);
    let printer = printer_name(&o.config);
    let path = match state_dir(&root, &printer) {
        Ok(d) => {
            warn_old_tokens(&root, &printer, &d);
            auth::token_file(&d)
        }
        Err(e) => {
            error_line(&format!("ks-printer: {e}"));
            return oneshot::EXIT_FAILED;
        }
    };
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
            error_line(&format!("ks-printer: {e}"));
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

/// The directory of one printer's state (tokens, latch, job journal,
/// firmware staging) in the data directory `root`: `root/state/<printer>`
/// ([`kiseki_config::data_dir::printer_dir`]).
fn state_dir(root: &std::path::Path, printer: &str) -> Result<PathBuf, String> {
    kiseki_config::data_dir::printer_dir(root, printer)
}

/// The print files in the data directory `root`, shared by every printer.
fn files_dir(root: &std::path::Path) -> PathBuf {
    root.join(kiseki_config::data_dir::FILES)
}

/// The banner and the config this run uses (`docs/development.md`, "CLI
/// messages"), on standard error with the rest of the startup lines.
fn banner(config: &std::path::Path) {
    errln!("{}", kiseki_term::banner("Printer"));
    errln!("Using config: {}", kiseki_term::bold(config.display()));
}

/// The config's diagnostics, each `file:line:col: warning|error: message`
/// with its styles, after a blank line.
fn show_diagnostics(ds: &[kiseki_kdl::Diagnostic], level: kiseki_term::Level) {
    use kiseki_term::Term as _;
    if ds.is_empty() {
        return;
    }
    let mut t = kiseki_term::StdTerm::stderr();
    t.gap();
    for d in ds {
        t.message(&d.message(level));
    }
}

/// A fatal line of the program itself: red, one line
/// (`docs/development.md`, "CLI messages").
fn error_line(message: &str) {
    use kiseki_term::Term as _;
    kiseki_term::StdTerm::stderr().message(&kiseki_term::Message::error(message));
}

/// A warning line of the program itself (yellow, one line).
fn warn_line(message: &str) {
    use kiseki_term::Term as _;
    kiseki_term::StdTerm::stderr().message(&kiseki_term::Message::warning(message));
}

/// The lines of a config error, for the API and the daemon's state (never
/// styled: they leave the terminal).
fn diagnostic_lines(e: &kiseki_config::Error) -> Vec<String> {
    e.to_string().lines().map(String::from).collect()
}

/// Load the printer config (with the simulator's eddy-probe calibration under
/// `--sim`): the config, or its diagnostics one per line.
fn load_config(
    path: &std::path::Path,
    board_dirs: &[PathBuf],
    include_dirs: &[PathBuf],
    sim: bool,
    overlays: &[String],
) -> Result<PrinterConfig, kiseki_config::Error> {
    PrinterConfig::load(
        path,
        &LoadOptions::for_program(board_dirs.to_vec(), include_dirs.to_vec()),
    )
    .and_then(|cfg| match overlays {
        [] => Ok(cfg),
        names => cfg.with_overlays(&names.iter().map(String::as_str).collect::<Vec<_>>()),
    })
    .map(|cfg| if sim { sim_config(cfg) } else { cfg })
}

/// A loaded config as the simulator takes it: its eddy probe calibration
/// comes from the simulator's model, and a calibration run here never
/// writes the real machine's saved data.
fn sim_config(mut cfg: PrinterConfig) -> PrinterConfig {
    let name = cfg
        .saved_data
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("printer.saved-data.kdl")
        .to_string();
    cfg.saved_data = std::env::temp_dir().join(format!("kiseki-sim-{name}"));
    kiseki_machine::sim::with_model_calibration(cfg)
}

/// The daemon, or a one-shot: `Ok(code)` is the exit code.
fn run(o: Opts) -> Result<i32, String> {
    let oneshot = o.cmd.oneshot();
    let printer = printer_name(&o.config);
    let (boards, includes) = (o.board_dirs.clone(), o.include_dirs.clone());
    // A config that does not load leaves the daemon up in `config-error`
    // with the diagnostics in the state. The same loader serves
    // `config.reload` and SIGHUP.
    // The daemon's loader is the setup side's (`setup.*`, the config's
    // kind and structured diagnostics); a one-shot loads directly.
    // The `ks-fw` the daemon runs: `--fw-tool`, else the release
    // package's or deploy tree's own.
    let fw_tool: Option<(PathBuf, &'static str)> = match &o.fw_tool {
        Some(p) => {
            if !p.is_file() {
                return Err(format!("--fw-tool {}: not a file", p.display()));
            }
            Some((
                std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()),
                "option",
            ))
        }
        None => kiseki_printer::firmware::locate_tool(std::env::current_exe().ok().as_deref()),
    };
    let setup = (!oneshot).then(|| {
        let sim = o.sim;
        Arc::new(kiseki_printer::setup::Setup::new(
            kiseki_printer::setup::SetupOptions {
                config: o.config.clone(),
                board_dirs: boards.clone(),
                include_dirs: includes.clone(),
                package: kiseki_config::search::release_package(),
                deploy: kiseki_config::search::deploy_tree(),
                data: PathBuf::new(),
                fw_tool: fw_tool.is_some(),
                named: o.config_named,
            },
            Box::new(move |c| if sim { sim_config(c) } else { c }),
        ))
    });
    let load = {
        let (path, sim) = (o.config.clone(), o.sim);
        let setup = setup.clone();
        move || match &setup {
            Some(s) => s.load(),
            None => load_config(&path, &boards, &includes, sim, &[]),
        }
    };
    if !o.quiet {
        banner(&o.config);
    }
    let config = load();
    match &config {
        Err(e) => {
            show_diagnostics(&e.0, kiseki_term::Level::Error);
            if oneshot {
                return Ok(oneshot::EXIT_NOT_READY);
            }
        }
        Ok(c) => show_diagnostics(&c.warnings, kiseki_term::Level::Warning),
    }
    // A `--sim-firmware-mismatch` name that is no device of the config is
    // refused here, before the daemon starts (a config that does not load
    // yet is checked at each bring-up).
    if let Ok(c) = &config
        && let Some(e) = kiseki_printer::unknown_sim_devices(c, &o.sim_firmware_mismatch)
    {
        return Err(e);
    }
    if let Cmd::Run(f) = &o.cmd
        && !f.is_file()
    {
        // Before any device is touched.
        error_line(&format!("ks-printer: {}: not a readable file", f.display()));
        return Ok(oneshot::EXIT_FAILED);
    }
    // A one-shot without `--data`: a private temporary directory, removed
    // at exit; no latch file and no journal in it (decision 5).
    let private = oneshot && o.data.is_none();
    // On real devices it still honours the daemon's persisted latch: read
    // only, refused before any device is opened (user decision 2026-12-03).
    // Fails closed: the latch at every data directory a daemon could have
    // chosen (`$KISEKI_DATA`, `$XDG_DATA_HOME/kiseki`, `$HOME/...`), since
    // a daemon under the systemd user manager may see less of the
    // environment than this shell.
    // The latch of the earlier layouts in each counts as well
    // (`<root>/<printer>/`, `<root>/`; [`carry_old_latch`]).
    if private && !o.sim {
        for root in kiseki_config::data_dir::candidates() {
            let old = kiseki_config::data_dir::old_printer_dirs(&root, &printer)?;
            for dir in std::iter::once(state_dir(&root, &printer)?).chain(old) {
                if let Err(e) = oneshot::check_persisted_latch(&latch_file(&dir, false)) {
                    error_line(&format!("ks-printer: {e}"));
                    return Ok(oneshot::EXIT_NOT_READY);
                }
            }
        }
    }
    // `root` is the data directory (`--data` names it), `data` this
    // printer's state in it.
    let root = match &o.data {
        Some(d) => kiseki_config::data_dir::absolute(d.clone()),
        None if private => make_private_dir()?,
        None => kiseki_config::data_dir(),
    };
    let data = state_dir(&root, &printer)?;
    if let Some(s) = &setup {
        s.set_data(data.clone());
    }
    if !private {
        // A latch of an earlier layout (`<root>/<printer>/`, K-853;
        // `<root>/`, `--data` naming the printer's own directory before it)
        // counts as set.
        if let Err(e) = carry_old_latch(&root, &printer, &data, o.sim) {
            error_line(&format!("ks-printer: {e}"));
            return Ok(oneshot::EXIT_FAILED);
        }
        warn_old_tokens(&root, &printer, &data);
    }
    let gcode_dir = files_dir(&root);
    for d in [&gcode_dir, &data] {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // The API tokens: checked before anything runs, so a port that needs
    // one and has none never starts a bring-up.
    let tokens = kiseki_printer::auth::Tokens::open(&kiseki_printer::auth::token_file(&data));
    // The password of the printer config. A config that does not load at
    // start gives the default one, even if it sets its own or turns the
    // password off (user decision 2026-12-16, K-920: a broken config must
    // not lock the user out of a daemon on the network; the startup line
    // says so). Every later config load sets it again; a failed reload
    // keeps it.
    let default_password = kiseki_config::MachineConfig::default().password;
    let (password, password_unread) = match &config {
        Ok(c) => (c.machine.password.clone(), false),
        Err(_) => (default_password, true),
    };
    tokens.init_password(password.as_ref().map(kiseki_config::Password::credential));
    if let Some(l) = &o.listen
        && !o.disable_token
        && token_required(l, o.require_token)
    {
        tokens.usable().map_err(|e| {
            // An address others can reach (the default 0.0.0.0 among
            // them): listening on loopback alone is the third way out.
            let loopback = if token_required(l, false) {
                ", or listen on this machine only with --listen 127.0.0.1"
            } else {
                ""
            };
            format!("listen on {l}: an API token or password is required here: {e}{loopback}")
        })?;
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
        rotor_errors: o.sim_rotor_errors.clone(),
        mscnt: o.sim_mscnt.clone(),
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
        // The same points in every simulated run.
        tap_seed: o.sim.then_some(0),
        ..Default::default()
    };
    mopts.queue.stop_at_corners = o.stop_at_corners;
    mopts.queue.merge_tolerance = o.merge_tolerance;
    let mut sim_mismatch: Option<kiseki_printer::SimMismatch> = None;
    let mut locks = None;
    let source = if o.sim {
        let (source, _, names) =
            kiseki_printer::sim_source_flashable(so, o.sim_firmware_mismatch.clone());
        sim_mismatch = Some(names);
        source
    } else {
        // Against devices: the link threads ask for
        // real-time priority unless the config or `--no-rt` says not to.
        let rt = config.as_ref().is_ok_and(|c| c.machine.realtime_priority);
        if rt && !o.no_rt {
            mopts.hub = kiseki_host::relay::HubConfig::realtime();
        }
        let (source, held) = kiseki_printer::real_source(kiseki_machine::OpenOptions {
            force_can_reset: o.force_can_reset,
            // This very program, also after an update replaced its file.
            process_program: Some("/proc/self/exe".into()),
            process_priority: mopts.hub.rt_priority,
            ..Default::default()
        });
        locks = Some(held);
        source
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
                source: format!("ks-printer {}", env!("CARGO_PKG_VERSION")),
                interval: kiseki_machine::telemetry::INTERVAL,
                sink,
            })
            .map_err(|e| format!("telemetry: {e}"))?,
        )
    } else {
        None
    };
    let mut dopts = DaemonOptions::new(
        printer.clone(),
        config.map_err(|e| diagnostic_lines(&e)),
        source,
        gcode_dir.clone(),
    );
    // Absolute, so that a client in another working directory (the
    // Moonraker shim) finds the same file.
    dopts.config_file = std::fs::canonicalize(&o.config)
        .unwrap_or_else(|_| o.config.clone())
        .display()
        .to_string();
    dopts.locks = locks;
    dopts.telemetry = telemetry;
    dopts.machine = mopts;
    if let Some(u) = &o.unknown {
        dopts.unknown = u.clone();
    }
    if oneshot {
        // Bring-up once: a failure ends the run (exit 3).
        dopts.retry = None;
    } else {
        let tokens = tokens.clone();
        dopts.reload = Some(Box::new(move || {
            let r = load();
            match &r {
                // A config that does not load keeps the password it had.
                Err(e) => show_diagnostics(&e.0, kiseki_term::Level::Error),
                Ok(c) => {
                    show_diagnostics(&c.warnings, kiseki_term::Level::Warning);
                    tokens.set_password(
                        c.machine
                            .password
                            .as_ref()
                            .map(kiseki_config::Password::credential),
                    );
                }
            }
            r.map_err(|e| diagnostic_lines(&e))
        }));
    }
    if !private {
        // The emergency-stop latch outlives the process.
        dopts.latch_file = Some(latch_file(&data, o.sim));
        // The last job outlives the process too (reported, never resumed).
        dopts.journal_file = Some(journal_file(&data, o.sim));
        dopts.plugin_data = Some(data.join(if o.sim { "plugins-sim" } else { "plugins" }));
    }
    dopts.setup = setup.clone();
    dopts.run_plugins = Some(kiseki_printer::HostLimits::default());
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
                    firmware: None,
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
    // The firmware paths: the release package's own ks-fw or `--fw-tool`,
    // run as a child; none in a checkout without `--fw-tool`, nor with a
    // deploy tree's ks-fw, which has no firmware source.
    if let Some(s) = &setup {
        s.set_fw_host(kiseki_printer::setup_firmware::FwHost {
            tool: fw_tool.as_ref().map(|(p, _)| p.clone()),
            tool_from: fw_tool.as_ref().map(|(_, f)| *f),
            data: Some(root.clone()),
            sim: o.sim,
            flash: kiseki_printer::setup_flash::FlashOptions {
                sim_allowed: o.sim_flash,
                // A simulated board flashed by the stand-in runs the
                // config's build from then on.
                on_flashed: sim_mismatch.filter(|_| o.sim_flash).map(|names| {
                    let f: kiseki_printer::setup_flash::OnFlashed = Arc::new(move |d: &str| {
                        if let Ok(mut g) = names.lock() {
                            g.retain(|n| n != d);
                        }
                    });
                    f
                }),
                ..Default::default()
            },
        });
    }
    let firmware = match fw_tool
        .filter(|(_, from)| *from != kiseki_printer::firmware::FROM_DEPLOY)
        .map(|(p, _)| p)
    {
        None => None,
        Some(tool) => {
            let mut fo = kiseki_printer::firmware::FirmwareOptions::new(
                tool,
                std::fs::canonicalize(&o.config).unwrap_or_else(|_| o.config.clone()),
                data.clone(),
            );
            fo.kiseki_data = Some(root.clone());
            fo.board_dirs = o.board_dirs.clone();
            fo.include_dirs = o.include_dirs.clone();
            match kiseki_printer::firmware::Firmware::new(fo) {
                Ok((fw, left)) => {
                    if left > 0 {
                        daemon.handle().note(
                            kiseki_api::Level::Info,
                            format!(
                                "firmware: removed {left} staged file(s) left by an earlier run"
                            ),
                        );
                    }
                    Some(std::sync::Arc::new(fw))
                }
                Err(e) => {
                    let staging = data.join(kiseki_printer::firmware::STAGING_DIR);
                    daemon.handle().note(
                        kiseki_api::Level::Error,
                        format!(
                            "firmware: {}: {e}; the firmware paths are off",
                            staging.display()
                        ),
                    );
                    None
                }
            }
        }
    };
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
            firmware: firmware.clone(),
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
    // `setup.state` says when the default password opens the TCP port
    // (the Setup page warns), as the startup line does.
    if let Some(st) = &setup {
        let required = srv.tcp_addr().is_some() && srv.token_required();
        let tokens = tokens.clone();
        st.set_default_password(Box::new(move || required && tokens.password_is_default()));
    }
    errln!();
    errln!("Printer `{printer}`");
    errln!("Print files in {}", gcode_dir.display());
    // The addresses as a block: the labels right-aligned on the longest
    // one, bold, each address on its own line.
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(p) = srv.unix_path() {
        rows.push(("api", format!("{} (mode 0600)", p.display())));
    }
    if let Some(a) = srv.tcp_addr() {
        rows.push(("api", format!("ws://{a}/api/ws")));
        if !o.no_telemetry {
            rows.push(("telemetry", format!("http://{a}/#/monitor")));
        }
        if static_dir.is_some() {
            rows.push(("web app", format!("http://{a}/")));
        }
    }
    for l in kiseki_term::labelled(&rows) {
        errln!("{l}");
    }
    if let Some(a) = srv.tcp_addr() {
        if srv.token_required() {
            errln!(
                "API token or password required on {a}: {} token(s) in {}, password {} (no TLS: keep it on a trusted network)",
                tokens.count(),
                tokens.path().display(),
                if tokens.has_password() { "on" } else { "off" }
            );
            if let Some(e) = tokens.error() {
                errln!("{}", kiseki_term::notice(format!("api tokens: {e}")));
            }
            if password
                .as_ref()
                .is_some_and(kiseki_config::Password::is_default)
            {
                let w =
                    kiseki_printer::auth::default_password_warning(&a.to_string(), password_unread);
                errln!("{}", kiseki_term::notice(&w));
                daemon.handle().note(kiseki_api::Level::Warn, w);
            }
        } else if o.disable_token {
            errln!(
                "{}",
                kiseki_term::notice(format!(
                    "--disable-web-auth: no token and no Origin check on {a}: anyone who reaches this port controls the printer"
                ))
            );
        }
        // Only where the Origin rule holds on an address others reach:
        // `--allow-origin` restricted a port that every origin could use.
        if server::is_exposed(&a)
            && !server::any_origin(srv.token_required(), o.disable_token, &o.allow_origins)
        {
            errln!(
                "{}",
                kiseki_term::notice(format!(
                    "a page opened at another address needs --allow-origin http://NAME:PORT (port {})",
                    a.port()
                ))
            );
        }
        if static_dir.is_none() {
            errln!(
                "{}",
                kiseki_term::notice("web app not built (web/README.md)")
            );
        }
        if o.no_telemetry {
            errln!("telemetry: off (--no-telemetry)");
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
    error_line(&format!(
        "ks-printer: thread `{thread}` failed; halting the machine and exiting"
    ));
    start_exit_timer();
    h.fatal("ks-printer process");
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

/// A latch file of an earlier layout counts as set
/// ([`kiseki_config::data_dir::old_printer_dirs`]): `root/<printer>/`
/// (K-853, and every default data directory before it) and
/// `root/estop-latched[-sim]` (when `--data` named the printer's own
/// directory, before K-853). Its reason, with where it is, is written to
/// the printer's latch file in `data` when that has none, so the daemon
/// comes up latched. It is never removed here, so the daemon comes up
/// latched on every start until the user clears or moves it (told on
/// stderr). `Err` only when the latch cannot be written (the run must not
/// start unlatched).
fn carry_old_latch(
    root: &std::path::Path,
    printer: &str,
    data: &std::path::Path,
    sim: bool,
) -> Result<(), String> {
    let new = latch_file(data, sim);
    for dir in kiseki_config::data_dir::old_printer_dirs(root, printer)? {
        let old = latch_file(&dir, sim);
        if std::fs::symlink_metadata(&old).is_err() {
            continue;
        }
        let why = match std::fs::read_to_string(&old) {
            Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
            Ok(_) => "emergency stop".to_string(),
            Err(e) => format!("unreadable ({e}), assumed latched"),
        };
        warn_line(&format!(
            "ks-printer: an emergency-stop latch of the old layout is set ({}: {why}): \
             the printer comes up latched; once the stop is dealt with, remove that file \
             (or move it to {}) and run `ks recover`",
            old.display(),
            new.display()
        ));
        if std::fs::symlink_metadata(&new).is_ok() {
            continue;
        }
        std::fs::create_dir_all(data)
            .and_then(|()| {
                std::fs::write(
                    &new,
                    format!(
                        "{why} (old-layout latch file {}: remove it)\n",
                        old.display()
                    ),
                )
            })
            .map_err(|e| {
                format!(
                    "{}: {e}: the old-layout latch {} could not be carried",
                    new.display(),
                    old.display()
                )
            })?;
    }
    Ok(())
}

/// A token file of an earlier layout (as [`carry_old_latch`]) while the
/// printer's own has none: a warning naming both, so a daemon that now
/// refuses for lack of a token, or a `token list` that shows none, says
/// why. The file is not moved (it holds secrets; the user moves it).
fn warn_old_tokens(root: &std::path::Path, printer: &str, data: &std::path::Path) {
    let new = kiseki_printer::auth::token_file(data);
    if std::fs::symlink_metadata(&new).is_ok() {
        return;
    }
    let Ok(dirs) = kiseki_config::data_dir::old_printer_dirs(root, printer) else {
        return;
    };
    for dir in dirs {
        let old = kiseki_printer::auth::token_file(&dir);
        if std::fs::symlink_metadata(&old).is_ok() {
            warn_line(&format!(
                "ks-printer: API tokens of the old layout in {} are not used: \
                 move the file to {} to keep them",
                old.display(),
                new.display()
            ));
        }
    }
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

/// `replay FILE`: serve a recording of the monitor's feed and the web
/// app until stopped (`replay.rs`).
fn replay_cmd(a: cli::ReplayArgs) -> i32 {
    use kiseki_printer::replay::{self, ReplayOptions};
    let mut o = ReplayOptions::new(a.file);
    o.speed = a.speed;
    o.skip_gaps = !a.no_skip;
    o.addr = kiseki_api::listen_addr(&a.listen, kiseki_api::DEFAULT_PORT);
    o.static_dir = a.static_dir;
    let mut signals = match signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
    ]) {
        Ok(s) => s,
        Err(e) => {
            error_line(&format!("ks-printer: signals: {e}"));
            return oneshot::EXIT_FAILED;
        }
    };
    let r = match replay::start(&o) {
        Ok(r) => r,
        Err(e) => {
            error_line(&format!("ks-printer: replay {e}"));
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
    // Started by the daemon as a device of its own (`mcu "linux"`).
    if let Some(r) = kiseki_linux::run_from_args(&args) {
        return match r {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                error_line(&format!("ks-printer: {e}"));
                std::process::ExitCode::FAILURE
            }
        };
    }
    let o = match parse(&args) {
        Ok(Parsed::Opts(o)) => *o,
        Ok(Parsed::Replay(r)) => return code(replay_cmd(r)),
        Err(u) => return code(usage(&args, u)),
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
            error_line(&format!("ks-printer: {e}"));
            std::process::ExitCode::FAILURE
        }
    }
}

/// Print a usage error (or the help, exit 0): its exit code.
fn usage(args: &[String], u: Usage) -> i32 {
    match u.err {
        Ok(e) => {
            use clap::error::ErrorKind as K;
            let _ = e.print();
            if matches!(e.kind(), K::DisplayHelp | K::DisplayVersion) {
                return 0;
            }
            // Bare `ks-printer` shows the help, as `--help`; bare `token`
            // is a usage error.
            if e.kind() == K::DisplayHelpOnMissingArgumentOrSubcommand {
                return if args.is_empty() { 0 } else { u.code };
            }
            match mode_word(args) {
                // `ks-printer token` without a verb.
                Some("token") if e.kind() == K::MissingSubcommand => {
                    errln!("  tip: token add|list|remove: ks-printer token add --config FILE NAME");
                }
                // The daemon's old command lines (`--config C [options]`,
                // `C [options]`): the daemon is `serve` now.
                None if matches!(
                    e.kind(),
                    K::MissingSubcommand | K::UnknownArgument | K::InvalidSubcommand
                ) =>
                {
                    errln!("  tip: the daemon is a subcommand now: {}", serve_tip(args));
                }
                _ => {}
            }
            u.code
        }
        Err(m) => {
            error_line(&format!("ks-printer: {m}"));
            u.code
        }
    }
}

/// The `serve` command line that an old daemon command line means: the
/// config (after `--config`, or a word ending in `.kdl`) and the rest.
fn serve_tip(args: &[String]) -> String {
    let mut cfg = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--config" {
            cfg = it.next().cloned();
        } else if let Some(v) = a.strip_prefix("--config=") {
            cfg = Some(v.to_string());
        } else if cfg.is_none() && a.ends_with(".kdl") {
            cfg = Some(a.clone());
        } else {
            rest.push(a.as_str());
        }
    }
    let mut t = format!(
        "ks-printer serve --config {}",
        cfg.as_deref().unwrap_or("FILE")
    );
    for r in rest {
        t.push(' ');
        t.push_str(r);
    }
    t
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
    if !o.quiet {
        banner(&o.config);
    }
    if o.effective {
        return check_effective(o);
    }
    match load_config(
        &o.config,
        &o.board_dirs,
        &o.include_dirs,
        o.sim,
        &o.overlays,
    ) {
        Ok(cfg) => {
            show_diagnostics(&cfg.warnings, kiseki_term::Level::Warning);
            // Hints on motor groups (not used by a device's step output,
            // or opted out on one that would use them).
            let notes = kiseki_machine::sim::motor_group_notes(&cfg);
            if !notes.is_empty() {
                errln!();
                for n in notes {
                    errln!("note: {n}");
                }
            }
            show_overridden(&cfg);
            out!("{}", cfg.summary());
            if !o.overlays.is_empty() {
                let mut names: Vec<&str> = Vec::new();
                for x in o.overlays.iter().filter_map(|n| cfg.overlay(n)) {
                    names.retain(|n| *n != x.name);
                    names.push(&x.name);
                }
                out!("checked with overlays, in this order: {}", names.join(", "));
            }
            check_buildable(&cfg, o.sim)
        }
        Err(e) => {
            show_diagnostics(&e.0, kiseki_term::Level::Error);
            oneshot::EXIT_FAILED
        }
    }
}

/// `check`'s notes on the config's values that the saved data overrides.
fn show_overridden(cfg: &PrinterConfig) {
    if !cfg.overridden.is_empty() {
        errln!();
    }
    for n in &cfg.overridden {
        errln!("note: {n}");
    }
}

/// The last step of `check`: without `--sim`, refuse a loaded config that
/// every real start refuses.
fn check_buildable(cfg: &PrinterConfig, sim: bool) -> i32 {
    let unbuilt: Vec<String> = if sim {
        Vec::new()
    } else {
        cfg.devices
            .iter()
            .filter_map(|d| kiseki_config::firmware_options::refuse_unbuilt(d).err())
            .collect()
    };
    if unbuilt.is_empty() {
        return oneshot::EXIT_OK;
    }
    errln!();
    errln!(
        "{}",
        kiseki_term::failure("the config loads, but a real start refuses it (`--sim` takes it)")
    );
    errln!("{}", unbuilt.join("\n"));
    oneshot::EXIT_FAILED
}

/// `check --effective`: the merged config as KDL on standard output
/// (`PrinterConfig::effective`), then the check of it: its warnings and
/// errors on standard error, the exit code `check`'s. A config whose
/// files do not merge (a syntax error, a stale `remove`) prints nothing but
/// the errors.
fn check_effective(o: &Opts) -> i32 {
    let opts = LoadOptions::for_program(o.board_dirs.clone(), o.include_dirs.clone());
    let overlays: Vec<&str> = o.overlays.iter().map(String::as_str).collect();
    match PrinterConfig::effective_with(&o.config, &opts, &overlays) {
        Ok(text) => out!("{text}"),
        Err(e) => {
            show_diagnostics(&e.0, kiseki_term::Level::Error);
            return oneshot::EXIT_FAILED;
        }
    }
    match load_config(
        &o.config,
        &o.board_dirs,
        &o.include_dirs,
        o.sim,
        &o.overlays,
    ) {
        Ok(cfg) => {
            show_diagnostics(&cfg.warnings, kiseki_term::Level::Warning);
            show_overridden(&cfg);
            check_buildable(&cfg, o.sim)
        }
        Err(e) => {
            show_diagnostics(&e.0, kiseki_term::Level::Error);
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
        error_line(&format!("ks-printer: {why}"));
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
                        // Raw: the erase is a control sequence anstream
                        // would strip under NO_COLOR.
                        let _ = write!(std::io::stdout(), "\r{line}\x1b[K");
                        if changed {
                            let _ = writeln!(std::io::stdout());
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
                    error_line(&format!("ks-printer: stdin: {e}"));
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
                    error_line(&format!("ks-printer: {}: {e}", path.display()));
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
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// No `$KISEKI_CONFIG` and no XDG file, whatever the machine has.
    fn no_default(flag: Option<&std::path::Path>) -> Result<PathBuf, String> {
        kiseki_config::lookup::find_config(flag, &|_| None, &|_| false).map(|c| c.path)
    }

    fn parse(a: &[String]) -> Result<Parsed, Usage> {
        parse_with(a, &no_default)
    }

    /// An explicit empty `--config` is refused, never the default lookup.
    #[test]
    fn an_empty_config_flag_is_refused() {
        let found = |_: Option<&std::path::Path>| Ok(PathBuf::from("/x/kiseki/printer.kdl"));
        let a: Vec<String> = ["check", "--config", "", "--sim"]
            .map(String::from)
            .to_vec();
        assert!(parse_with(&a, &found).is_err());
    }

    /// Without `--config` the lookup decides (K-775); `replay` still takes none.
    #[test]
    fn the_default_lookup_gives_the_config() {
        let found = |_: Option<&std::path::Path>| Ok(PathBuf::from("/x/kiseki/printer.kdl"));
        let o = parse_with(&args("check --sim"), &found).ok();
        let Some(Parsed::Opts(o)) = o else {
            panic!("not parsed")
        };
        assert_eq!(o.config, PathBuf::from("/x/kiseki/printer.kdl"));
        let e = p("check --sim").err().map(|u| u.msg()).unwrap_or_default();
        assert!(
            e.contains("$KISEKI_CONFIG") && e.contains("--config"),
            "{e}"
        );
        assert!(parse_with(&args("replay r.ksmon --config c.kdl"), &found).is_err());
    }

    fn args(a: &str) -> Vec<String> {
        a.split_whitespace().map(String::from).collect()
    }

    /// The options of a daemon, one-shot or `token` command line.
    fn p(a: &str) -> Result<Opts, Usage> {
        match parse(&args(a))? {
            Parsed::Opts(o) => Ok(*o),
            Parsed::Replay(_) => Err(Usage {
                code: -1,
                err: Err("replay".into()),
            }),
        }
    }

    /// The renamed simulator flags and the former monitor flags keep their
    /// hints.
    #[test]
    fn former_flags_get_their_hints() {
        let m = |a: &str| p(a).err().map(|u| u.msg()).unwrap_or_default();
        for (old, new) in [
            ("--seed 3", "--sim-seed"),
            ("--pace 2", "--sim-pace"),
            ("--realtime", "--sim-realtime"),
            ("--seed=3", "--sim-seed"),
        ] {
            let name = old.split(['=', ' ']).next().unwrap_or("");
            for pre in [
                "serve --config c.kdl --sim",
                "run --config c.kdl --sim f.gcode",
            ] {
                let e = m(&format!("{pre} {old}"));
                assert!(
                    e.contains(&format!("{name} was renamed to {new}")),
                    "{pre} {old}: {e}"
                );
            }
        }
        assert!(
            m("run --config c.kdl f.gcode --monitor x").contains("--monitor/--no-monitor are gone")
        );
        assert!(m("exec --config c.kdl --no-monitor G28").contains("are gone"));
        assert!(m("check --config c.kdl --telemetry=/x").contains("raw telemetry socket"));
    }

    #[test]
    fn the_command_line_definition_is_consistent() {
        use clap::CommandFactory as _;
        cli::Cli::command().debug_assert();
    }

    /// `--config` is global (before or after the subcommand), required by
    /// every mode that reads a config; `replay` takes none.
    #[test]
    fn the_config_is_a_global_option() {
        // Both places, and the same result.
        for a in [
            "--config c.kdl serve --socket /s --sim",
            "serve --config c.kdl --socket /s --sim",
            "serve --socket /s --sim --config c.kdl",
            "--config=c.kdl serve --socket /s --sim",
        ] {
            let o = p(a).ok();
            assert_eq!(
                o.as_ref().map(|o| (o.config.clone(), o.cmd.clone(), o.sim)),
                Some(("c.kdl".into(), Cmd::Daemon, true)),
                "{a}"
            );
        }
        for a in ["--config c.kdl check --sim", "check --config c.kdl --sim"] {
            let o = p(a).ok();
            assert_eq!(
                o.map(|o| (o.config, o.cmd, o.sim)),
                Some(("c.kdl".into(), Cmd::Check, true)),
                "{a}"
            );
        }
        let o = p("run --config c.kdl f.gcode --sim").ok();
        assert_eq!(
            o.map(|o| (o.config, o.cmd)),
            Some(("c.kdl".into(), Cmd::Run("f.gcode".into())))
        );
        let o = p("--config c.kdl print f.gcode").ok();
        assert_eq!(o.map(|o| o.cmd), Some(Cmd::Run("f.gcode".into())));
        let o = p("exec --config c.kdl --sim G28 M114").ok();
        assert_eq!(
            o.map(|o| (o.config, o.cmd)),
            Some(("c.kdl".into(), Cmd::Exec(vec!["G28".into(), "M114".into()])))
        );
        let o = p("exec --sim --config c.kdl -").ok();
        assert_eq!(o.map(|o| o.cmd), Some(Cmd::Exec(vec!["-".into()])));
        let o = p("exec --config c.kdl --file f.gcode --stats").ok();
        assert_eq!(
            o.map(|o| o.cmd),
            Some(Cmd::ExecFile("f.gcode".into(), true))
        );
        let o = p("token add phone --config c.kdl").ok();
        assert_eq!(
            o.map(|o| (o.config, o.cmd)),
            Some(("c.kdl".into(), Cmd::Token(TokenCmd::Add("phone".into()))))
        );
        for (bad, code) in [
            // A config is required by every mode that reads one but the
            // daemon (below).
            ("check", oneshot::EXIT_USAGE),
            ("run f.gcode", oneshot::EXIT_USAGE),
            ("exec G28", oneshot::EXIT_USAGE),
            ("token list", oneshot::EXIT_USAGE),
            // The positional config is gone.
            ("serve c.kdl --socket /s", 1),
            ("check c.kdl", oneshot::EXIT_USAGE),
            ("c.kdl --socket /s", 1),
            ("run --config c.kdl", oneshot::EXIT_USAGE),
            ("run --config c.kdl a.gcode b.gcode", oneshot::EXIT_USAGE),
            ("exec --config c.kdl", oneshot::EXIT_USAGE),
            ("exec --config c.kdl --stats G28", oneshot::EXIT_USAGE),
            (
                "exec --config c.kdl --file f.gcode G28",
                oneshot::EXIT_USAGE,
            ),
            ("replay", oneshot::EXIT_USAGE),
            ("replay r.ksmon --config c.kdl", oneshot::EXIT_USAGE),
        ] {
            assert_eq!(p(bad).err().map(|u| u.code), Some(code), "{bad}");
        }
        // The daemon with no config anywhere: the XDG file, to be written
        // by the setup page (when HOME or XDG_CONFIG_HOME gives one).
        if kiseki_config::lookup::xdg_config_file(&|k| std::env::var(k).ok()).is_some() {
            let o = p("serve --socket /s").ok().map(|o| o.config);
            assert!(
                o.as_ref()
                    .is_some_and(|c| c.ends_with("kiseki/printer.kdl")),
                "{o:?}"
            );
        }
        // Help is not an error of either kind.
        let h = p("run --help").err().and_then(|u| u.err.ok());
        assert_eq!(
            h.map(|e| e.kind()),
            Some(clap::error::ErrorKind::DisplayHelp)
        );
        assert!(matches!(
            parse(&args("replay r.ksmon --speed 0 --no-skip")),
            Ok(Parsed::Replay(cli::ReplayArgs {
                speed: 0.0,
                no_skip: true,
                ..
            }))
        ));
    }

    /// A subcommand is required: bare `ks-printer` is the help, and a
    /// config alone points at `serve`.
    #[test]
    fn a_subcommand_is_required() {
        use clap::error::ErrorKind as K;
        let kind = |a: &str| p(a).err().and_then(|u| u.err.ok()).map(|e| e.kind());
        assert_eq!(kind(""), Some(K::DisplayHelpOnMissingArgumentOrSubcommand));
        assert_eq!(kind("--config c.kdl"), Some(K::MissingSubcommand));
        assert_eq!(kind("--config c.kdl --sim"), Some(K::UnknownArgument));
        assert_eq!(p("--config c.kdl").err().map(|u| u.code), Some(1));
        // The hint (printed by `usage`) names the command line to use.
        let exit = |a: &str| p(a).err().map(|u| usage(&args(a), u));
        assert_eq!(exit("--config c.kdl"), Some(1));
        // Bare `token` is a usage error (64); bare `ks-printer` is help (0).
        assert_eq!(exit("token"), Some(oneshot::EXIT_USAGE));
        assert_eq!(exit(""), Some(0));
        // An unknown word and an unknown flag exit alike (K-376): 1 for the
        // daemon, 64 with any other subcommand.
        for (a, code) in [
            ("serve --config c.kdl --sim bogus", 1),
            ("serve --config c.kdl --sim --bogus", 1),
            ("check --config c.kdl bogus", oneshot::EXIT_USAGE),
            ("check --config c.kdl --bogus", oneshot::EXIT_USAGE),
            ("exec --config c.kdl --sim --bogus G28", oneshot::EXIT_USAGE),
        ] {
            assert_eq!(exit(a), Some(code), "{a}");
        }
    }

    /// The old daemon command lines get the `serve` tip; `token` without a
    /// verb gets its own; nothing else does.
    #[test]
    fn old_daemon_lines_get_the_serve_tip() {
        use clap::error::ErrorKind as K;
        let kind = |a: &str| p(a).err().and_then(|u| u.err.ok()).map(|e| e.kind());
        assert_eq!(kind("--config c.kdl --socket /s"), Some(K::UnknownArgument));
        assert_eq!(kind("c.kdl --sim"), Some(K::InvalidSubcommand));
        assert_eq!(
            serve_tip(&args("--config c.kdl --socket /s --sim")),
            "ks-printer serve --config c.kdl --socket /s --sim"
        );
        assert_eq!(
            serve_tip(&args("c.kdl --sim")),
            "ks-printer serve --config c.kdl --sim"
        );
        assert_eq!(kind("token --config c.kdl"), Some(K::MissingSubcommand));
        assert_eq!(mode_word(&args("token --config c.kdl")), Some("token"));
    }

    /// The mode is not an option's value, and not after `--`.
    #[test]
    fn the_mode_skips_option_values() {
        assert_eq!(
            mode_word(&args("--config serve check --sim")),
            Some("check")
        );
        assert_eq!(mode_word(&args("--config exec serve --sim")), Some("serve"));
        assert_eq!(mode_word(&args("--config c.kdl -- run")), None);
        // A file named like a mode: `serve` keeps the daemon's code 1, the
        // others 64.
        assert_eq!(p("--config serve check --sim").err().map(|u| u.code), None);
        assert_eq!(
            p("check --config serve --bogus").err().map(|u| u.code),
            Some(oneshot::EXIT_USAGE)
        );
    }

    /// The rename hints only where the new flag exists, and not after `--`.
    #[test]
    fn rename_hints_are_per_mode() {
        let m = |a: &str| p(a).err().map(|u| u.msg()).unwrap_or_default();
        assert!(!m("check --config c.kdl --sim --seed 3").contains("renamed"));
        assert!(!m("token list --config c.kdl --realtime").contains("renamed"));
        assert!(!m("run --config c.kdl --sim -- --seed").contains("renamed"));
        assert!(!m("exec --config c.kdl --sim -- --realtime").contains("renamed"));
        let r = parse(&args("replay r.ksmon --pace 2"))
            .err()
            .map(|u| u.msg());
        assert!(r.is_some_and(|r| r.contains("replay's rate is --speed")));
    }

    /// `--config` twice is refused, wherever the two stand.
    #[test]
    fn a_repeated_config_is_refused() {
        for a in [
            "--config a.kdl check --config b.kdl --sim",
            "check --config a.kdl --config b.kdl --sim",
            "--config=a.kdl check --config b.kdl --sim",
        ] {
            let e = p(a).err().map(|u| (u.code, u.msg()));
            assert!(
                e.is_some_and(|(c, m)| c == oneshot::EXIT_USAGE && m.contains("more than once")),
                "{a}"
            );
        }
    }

    /// `serve` is the daemon, with the daemon's options.
    #[test]
    fn serve_is_the_daemon() {
        let o =
            p("serve --config c.kdl --socket /s --no-listen --sim --sim-seed 7 --sim-pace 4").ok();
        assert_eq!(o.as_ref().map(|o| &o.cmd), Some(&Cmd::Daemon));
        assert_eq!(
            o.map(|o| (o.seed, o.pace, o.realtime, o.listen)),
            Some((7, Some(4.0), false, None))
        );
        assert!(
            p("serve --config c.kdl --socket /s --sim --sim-realtime --sim-pty --sim-scale 2")
                .is_ok()
        );
    }

    #[test]
    fn sim_options_need_sim() {
        assert!(p("serve --config c.kdl --socket /s --sim --sim-pace 4").is_ok());
        assert!(p("serve --config c.kdl --socket /s --sim --sim-seed 9").is_ok());
        assert!(
            p("run --config c.kdl f --sim --sim-start 1,2,3 --sim-bed-tilt 0,0.01,0")
                .ok()
                .is_some_and(|o| o.sim_start == Some([1.0, 2.0, 3.0]))
        );
        let o = p(
            "run --config c.kdl f --sim --sim-rotor-error x:1:up:20/15/30,60/5/0 \
             --sim-rotor-error x:4:20/3/0 --sim-mscnt x:400",
        )
        .ok();
        assert!(o.is_some_and(|o| {
            let e = &o.sim_rotor_errors;
            e.len() == 2
                && o.sim_mscnt == [("x".to_string(), 400)]
                && e[0].harmonics[0].up.len() == 2
                && e[1].harmonics[0].harmonic == 4
        }));
        for bad in [
            "serve --config c.kdl --socket /s --sim-pace 2",
            "serve --config c.kdl --socket /s --sim-realtime",
            "serve --config c.kdl --socket /s --sim-seed 2",
            "serve --config c.kdl --socket /s --sim --sim-pace 2 --sim-realtime",
            "serve --config c.kdl --socket /s --sim --sim-pace 0",
            "serve --config c.kdl --socket /s --sim --sim-pty",
            "serve --config c.kdl --socket /s --sim --sim-scale 2",
            "serve --config c.kdl --socket /s --sim-start 1,2,3",
            "serve --config c.kdl --socket /s --sim --sim-start 1,2",
            "serve --config c.kdl --socket /s --sim-rotor-error x:1:20/15/0",
            "serve --config c.kdl --socket /s --sim --sim-rotor-error x:1:20/15",
            "serve --config c.kdl --socket /s --sim-mscnt x:400",
            "serve --config c.kdl --socket /s --sim --sim-mscnt x:1024",
            "serve --config c.kdl --socket /s --sim --sim-realtime --sim-rotor-error x:1:20/15/0",
            "serve --config c.kdl --socket /s --sim --force-can-reset",
            "serve --config c.kdl --socket /s --merge-tolerance 2",
            "serve --config c.kdl --socket /s --unknown bogus",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn token_verbs_parse() {
        assert_eq!(
            p("token add --config c.kdl phone").ok().map(|o| o.cmd),
            Some(Cmd::Token(TokenCmd::Add("phone".into())))
        );
        let o = p("token list --config c.kdl --data /d").ok();
        assert_eq!(
            o.map(|o| (o.cmd, o.data)),
            Some((Cmd::Token(TokenCmd::List), Some("/d".into())))
        );
        assert_eq!(
            p("token remove --config c.kdl phone").ok().map(|o| o.cmd),
            Some(Cmd::Token(TokenCmd::Remove("phone".into())))
        );
        for bad in [
            "token",
            "token add --config c.kdl",
            "token list --config c.kdl x",
            "token add --config c.kdl a b",
            "token drop c.kdl a",
            "token list --config c.kdl --listen 0.0.0.0:1",
            "token list --config c.kdl --require-token",
            "token list --config c.kdl --sim",
        ] {
            let e = p(bad).err().map(|u| u.code);
            assert_eq!(e, Some(oneshot::EXIT_USAGE), "{bad}");
        }
        assert!(
            p("serve --config c.kdl --socket /s --require-token")
                .ok()
                .is_some_and(|o| o.require_token)
        );
    }

    #[test]
    fn disable_web_auth() {
        let l = |a: &str| p(a).ok().map(|o| (o.disable_token, o.listen));
        // Without auth the default listen address stays loopback: the
        // network is opened only by an explicit --listen. A bare IP gets
        // the default port.
        assert_eq!(
            l("serve --config c.kdl --socket /s --disable-web-auth"),
            Some((true, Some(kiseki_api::DEFAULT_ADDR.into())))
        );
        assert!(!token_required(kiseki_api::DEFAULT_ADDR, false));
        assert_eq!(
            l("serve --config c.kdl --socket /s --disable-web-auth --listen 0.0.0.0"),
            Some((true, Some("0.0.0.0:8780".into())))
        );
        assert_eq!(
            l("serve --config c.kdl --socket /s --listen [::]"),
            Some((false, Some("[::]:8780".into())))
        );
        assert!(p("serve --config c.kdl --socket /s --disable-web-auth-token").is_err());
        let one = |a: &str| p(a).ok().map(|o| o.listen);
        assert_eq!(
            one("run --config c.kdl f.gcode --telemetry --listen 192.168.1.5"),
            Some(Some("192.168.1.5:8780".into()))
        );
        assert_eq!(
            l("serve --config c.kdl --socket /s --disable-web-auth --listen 10.0.0.2:9000"),
            Some((true, Some("10.0.0.2:9000".into())))
        );
        assert_eq!(
            l("serve --config c.kdl --socket /s"),
            Some((false, Some(kiseki_api::DEFAULT_LISTEN.into())))
        );
        // K-938: the default is every address of the host, which needs a
        // token or password; `--listen 127.0.0.1` keeps it local.
        assert_eq!(kiseki_api::DEFAULT_LISTEN, "0.0.0.0:8780");
        assert!(token_required(kiseki_api::DEFAULT_LISTEN, false));
        assert_eq!(
            l("serve --config c.kdl --socket /s --listen 127.0.0.1"),
            Some((false, Some(kiseki_api::DEFAULT_ADDR.into())))
        );
        assert_eq!(
            l("serve --config c.kdl --socket /s --no-listen"),
            Some((false, None))
        );
        for bad in [
            "serve --config c.kdl --socket /s --disable-web-auth --require-token",
            "serve --config c.kdl --socket /s --disable-web-auth --no-listen",
            "serve --config c.kdl --socket /s --listen 127.0.0.1:1 --no-listen",
            "check --config c.kdl --disable-web-auth",
            "exec --config c.kdl --disable-web-auth G28",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn telemetry_flags() {
        let t = |s: &str| p(s).ok().map(|o| (o.no_telemetry, o.history_mb));
        assert_eq!(t("serve --config c.kdl --socket /s"), Some((false, None)));
        assert_eq!(
            t("serve --config c.kdl --socket /s --no-telemetry"),
            Some((true, None))
        );
        assert_eq!(
            t("serve --config c.kdl --socket /s --telemetry-history-mb 64"),
            Some((false, Some(64)))
        );
        for bad in [
            "serve --config c.kdl --socket /s --telemetry-history-mb 3",
            "serve --config c.kdl --socket /s --telemetry-history-mb 1025",
            "serve --config c.kdl --socket /s --telemetry-history-mb x",
            "serve --config c.kdl --socket /s --no-telemetry --telemetry-history-mb 64",
            "serve --config c.kdl --socket /s --no-telemetry --telemetry",
            "serve --config c.kdl --socket /s --no-listen --telemetry-history-mb 64",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        // The feed runs in the daemon with a TCP port and telemetry on.
        let feed = |a: &str| p(a).ok().map(|o| serves_feed(&o));
        assert_eq!(feed("serve --config c.kdl --socket /s"), Some(true));
        assert_eq!(
            feed("serve --config c.kdl --socket /s --no-listen"),
            Some(false)
        );
        assert_eq!(
            feed("serve --config c.kdl --socket /s --no-telemetry"),
            Some(false)
        );
        assert_eq!(feed("run --config c.kdl f.gcode"), Some(false));
        // A one-shot has the feed with `--telemetry --listen`, only then;
        // the daemon has it by default and refuses the flag. The raw
        // socket forms are gone, with a hint.
        assert_eq!(
            feed("run --config c.kdl f.gcode --telemetry --listen 127.0.0.1:0"),
            Some(true)
        );
        assert_eq!(
            feed("exec --config c.kdl --telemetry --listen 127.0.0.1:0 G28"),
            Some(true)
        );
        for bad in [
            "run --config c.kdl f.gcode --telemetry",
            "serve --config c.kdl --telemetry --socket /s",
            "check --config c.kdl --telemetry",
            "serve --config c.kdl --telemetry --listen 127.0.0.1:0",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        let e = p("serve --config c.kdl --socket /s --telemetry=/tmp/t.sock")
            .err()
            .map(|u| u.msg())
            .unwrap_or_default();
        assert!(
            e.contains("is gone") && e.contains("--telemetry --listen"),
            "{e}"
        );
        // The proxy's flags are gone, with a hint.
        for gone in ["--no-monitor", "--monitor 127.0.0.1:8765"] {
            let e = p(&format!("serve --config c.kdl --socket /s {gone}"))
                .err()
                .map(|u| u.msg())
                .unwrap_or_default();
            assert!(e.contains("--no-telemetry"), "{e}");
        }
        // Daemon only.
        for f in ["--no-telemetry", "--telemetry-history-mb 64"] {
            let e = p(&format!("check --config c.kdl {f}"))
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

    /// Under `--sim` a calibration never writes next to the real config:
    /// the saved data is `$TMPDIR/kiseki-sim-<name>` (the CLI's rule);
    /// without `--sim` it is the config's own.
    #[test]
    fn the_simulator_writes_its_eddy_calibration_to_the_temp_dir() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = root.join("configs/printers/ender3-skr-mini-test-fixture.kdl");
        let file = |sim| {
            load_config(&cfg, &[], &[], sim, &[])
                .ok()
                .map(|c| c.saved_data)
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
        assert!(load_config(&cfg, &[], &[], true, &[]).is_ok());
        let e = load_config(
            &cfg,
            &[PathBuf::from("/nonexistent-board-dir")],
            &[],
            true,
            &[],
        )
        .expect_err("a missing board dir fails the load")
        .to_string();
        assert!(e.contains("--board-dir /nonexistent-board-dir"), "{e}");
        let e = load_config(&cfg, &[], &[PathBuf::from("/nonexistent-inc")], true, &[])
            .expect_err("a missing include dir fails the load")
            .to_string();
        assert!(e.contains("--include-dir"), "{e}");
    }
}
