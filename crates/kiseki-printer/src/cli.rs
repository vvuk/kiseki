// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The command line of `ks-printer` (clap): each mode is a subcommand
//! (`serve` is the daemon), the printer config is the global `--config FILE`
//! (before or after the subcommand; `replay` takes none). `main.rs` turns
//! the result into its `Opts`.

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

const ABOUT: &str = "The Kiseki printer daemon, and the same core as one-shot commands";

const LONG_ABOUT: &str = "\
The Kiseki printer daemon: `serve` drives the printer of the config (its devices over their \
links, or a simulated printer with --sim) and serves the API on a Unix socket and a TCP port \
(WebSocket /api/ws, the web app, the monitor feed). The same core runs one command and exits: \
check, run, exec. token manages the API tokens; replay serves a monitor recording.

Every mode but replay reads the printer config named by --config FILE, which may stand before \
or after the subcommand. Without it the config is $KISEKI_CONFIG, then \
$XDG_CONFIG_HOME/kiseki/printer.kdl (~/.config/kiseki/printer.kdl when XDG_CONFIG_HOME is unset); \
the banner names the file used.

Signals (serve): SIGINT or SIGTERM cancel a running job and shut the machine down (every \
device halted, heaters off, motors released); a second exits at once. SIGUSR1 is an \
emergency stop (latched until machine.recover). SIGHUP reloads the config and the token file.";

const AFTER_HELP: &str = "\
Examples:
  ks-printer serve --config configs/machines/deadender.kdl
  ks-printer serve --config configs/printers/sovol-zero.kdl --sim
  ks-printer check --config configs/printers/sovol-zero.kdl
  ks-printer run --config configs/printers/sovol-zero.kdl --sim data/test-data/square.gcode
  ks-printer exec --config configs/printers/sovol-zero.kdl --sim G28 'G1 X10 F3000'";

const SERVE_LONG: &str = "\
Run the printer daemon until it is stopped: bring up the devices of the config (or, with --sim, \
a simulated printer), then serve the API on a Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock) \
and a TCP port (default 0.0.0.0:8780, every address of the host, behind the password or an \
API token: WebSocket /api/ws, the web app, the monitor feed). \
Without --sim the printer is real: devices over their links. A config that does not load, is \
empty or is not there at all (no --config, $KISEKI_CONFIG or XDG file: the XDG file is taken) \
leaves the daemon up in config-error, driving nothing, until a config.reload or SIGHUP; the \
setup page (/setup/) writes the config.

Signals: SIGINT or SIGTERM cancel a running job and shut the machine down (every device \
halted, heaters off, motors released); a second exits at once. SIGUSR1 is an emergency stop \
(latched until machine.recover). SIGHUP reloads the config and the token file.";

/// `ks-printer`.
#[derive(Parser, Debug)]
#[command(
    name = "ks-printer",
    version,
    about = ABOUT,
    long_about = LONG_ABOUT,
    after_help = AFTER_HELP,
    subcommand_required = true,
    arg_required_else_help = true,
    max_term_width = 100
)]
pub struct Cli {
    /// The printer config of every mode but replay (which refuses it); before
    /// or after the subcommand, once. Default: $KISEKI_CONFIG, then
    /// $XDG_CONFIG_HOME/kiseki/printer.kdl (~/.config when unset).
    #[arg(long, value_name = "FILE", global = true, value_parser = non_empty_path)]
    pub config: Option<PathBuf>,
    /// The mode.
    #[command(subcommand)]
    pub cmd: Sub,
}

/// The subcommands.
#[derive(Subcommand, Debug)]
pub enum Sub {
    /// Run the printer daemon: devices (or --sim), the API, the web app.
    #[command(long_about = SERVE_LONG, after_help = SERVE_AFTER)]
    Serve(ServeArgs),
    /// Load and check the config, print its summary; opens nothing.
    #[command(long_about = "\
Load and check the config and print its summary (exit 0), or its diagnostics (exit 1). \
Opens nothing. Without --sim it also refuses what a real start refuses before opening \
anything: what the config describes but no firmware can be built for.")]
    Check(CheckArgs),
    /// Print one G-code file and exit (bring-up, the job, shutdown).
    #[command(visible_alias = "print", long_about = ONESHOT_LONG, after_help = RUN_AFTER)]
    Run(RunArgs),
    /// Run G-code lines (or a file as one batch) and exit.
    #[command(long_about = ONESHOT_LONG, after_help = EXEC_AFTER)]
    Exec(ExecArgs),
    /// Add, list or remove the API tokens (works whether or not the daemon runs).
    #[command(long_about = "\
The API tokens in <data>/state/<printer>/tokens (mode 0600), whether or not the daemon runs. A \
running daemon reads the file again within a second (or at SIGHUP) and closes the connections \
of a removed token. The config is not loaded; its file name is the <printer>.")]
    Token {
        /// What to do.
        #[command(subcommand)]
        verb: TokenVerb,
    },
    /// Serve a recording of the monitor feed and the web app; no machine, no config.
    #[command(after_help = "Example:\n  ks-printer replay session.ksmon.gz --speed 4")]
    Replay(ReplayArgs),
}

const SERVE_AFTER: &str = "\
Examples:
  ks-printer serve --config configs/machines/deadender.kdl
  ks-printer serve --config configs/printers/sovol-zero.kdl --sim --listen 127.0.0.1";

const ONESHOT_LONG: &str = "\
One command, then exit. No listener unless --socket/--listen; a private temporary data \
directory removed at exit unless --data; bring-up once (failure: exit 3); under --sim \
virtual time as fast as the CPU allows unless --sim-pace N or --sim-realtime. The end is the \
daemon's shutdown (every device halted, heaters off, motors released). On real devices a \
latched emergency stop of the daemon refuses the start.

First SIGINT/SIGTERM: the job cancelled (run) or the queue cleared and the line aborted \
(exec), exit 130; a second: emergency stop, exit 131; SIGUSR1: emergency stop, exit 1; \
SIGHUP ignored.

Exit codes: 0 done, 1 failed, 2 cancelled, 3 not ready (config, bring-up, latch), 64 usage, \
70 a thread failed, 130/131 stopped by a signal.";

const RUN_AFTER: &str = "\
On a terminal: p pause, r resume, c cancel; Ctrl-C cancel (twice: halt).

Example:
  ks-printer run --config configs/printers/sovol-zero.kdl --sim data/test-data/square.gcode";

const EXEC_AFTER: &str = "\
Examples:
  ks-printer exec --config configs/printers/sovol-zero.kdl --sim G28 'G1 X10 F3000'
  ks-printer exec --config configs/printers/sovol-zero.kdl --sim --file part.gcode --stats";

/// The `token` verbs.
#[derive(Subcommand, Debug)]
pub enum TokenVerb {
    /// Add a token NAME and print it (shown only now).
    Add {
        #[command(flatten)]
        at: TokenAt,
        /// The token's name.
        name: String,
    },
    /// List the token names.
    List {
        #[command(flatten)]
        at: TokenAt,
    },
    /// Remove the token NAME (a running daemon closes its connections).
    Remove {
        #[command(flatten)]
        at: TokenAt,
        /// The token's name.
        name: String,
    },
}

/// Where the token file is.
#[derive(Args, Debug)]
pub struct TokenAt {
    /// The data directory; the tokens are DIR/state/<printer>/tokens (default
    /// $KISEKI_DATA, else $XDG_DATA_HOME/kiseki, else ~/.local/share/kiseki).
    #[arg(long, value_name = "DIR")]
    pub data: Option<PathBuf>,
}

/// Where boards and includes are looked for.
#[derive(Args, Debug)]
#[command(next_help_heading = "Config")]
pub struct LoadArgs {
    /// A directory searched for boards before the config's own, ./boards,
    /// ../boards and the configs/boards of the release package or deploy
    /// this program is in (repeatable).
    #[arg(long = "board-dir", value_name = "DIR")]
    pub board_dirs: Vec<PathBuf>,
    /// A directory searched for `include` files not found beside the
    /// including file, before the configs/ of the release package or deploy
    /// this program is in (repeatable).
    #[arg(long = "include-dir", value_name = "DIR")]
    pub include_dirs: Vec<PathBuf>,
}

/// The simulator.
#[derive(Args, Debug)]
#[command(next_help_heading = "Simulator")]
pub struct SimArgs {
    /// A simulated printer from the config instead of its devices.
    #[arg(long)]
    pub sim: bool,
    /// The simulation's seed (link jitter, bed bumps); the same seed gives the
    /// same run.
    #[arg(
        long = "sim-seed",
        value_name = "N",
        default_value_t = 1,
        requires = "sim"
    )]
    pub seed: u64,
    /// Pace seeded virtual time at N times real time (serve default 1; run
    /// and exec: as fast as possible). Still deterministic, unlike
    /// --sim-realtime.
    #[arg(long = "sim-pace", value_name = "N", value_parser = positive, requires = "sim", conflicts_with = "realtime")]
    pub pace: Option<f64>,
    /// Run the simulator on the real clock instead of virtual time. Not
    /// deterministic, and not the same as --sim-pace 1, which paces seeded
    /// virtual time.
    #[arg(long = "sim-realtime", requires = "sim")]
    pub realtime: bool,
    /// Serve each simulated device on a pseudo-terminal (needs --sim-realtime).
    #[arg(long = "sim-pty", requires = "realtime")]
    pub sim_pty: bool,
    /// Simulated time per real time (needs --sim-realtime).
    #[arg(long = "sim-scale", value_name = "S", value_parser = positive, requires = "realtime")]
    pub sim_scale: Option<f64>,
    /// The toolhead's start position, mm.
    #[arg(long = "sim-start", value_name = "X,Y,Z", value_parser = triple, requires = "sim")]
    pub sim_start: Option<[f64; 3]>,
    /// The simulated bed's tilt: offset C mm and slopes BX, BY.
    #[arg(long = "sim-bed-tilt", value_name = "C,BX,BY", value_parser = triple, requires = "sim")]
    pub sim_bed_tilt: Option<[f64; 3]>,
    /// The simulated bed's shape: bowl, twist and bumps, mm.
    #[arg(long = "sim-bed-surface", value_name = "BOWL,TWIST,BUMPS", value_parser = triple, requires = "sim")]
    pub sim_bed_surface: Option<[f64; 3]>,
    /// A periodic position error of a simulated motor, felt by the
    /// simulated accelerometer: harmonic of the electrical cycle, `up` or
    /// `down` for one direction of rotation, then points of motor speed
    /// (mm/s), amplitude (µm) and phase (degrees, not wrapped between
    /// points: write 350 and 370, not 350 and 10) (repeatable, adds up).
    #[arg(
        long = "sim-rotor-error",
        value_name = "MOTOR:HARMONIC[:up|:down]:SPEED/AMPLITUDE/PHASE[,...]",
        requires = "sim",
        conflicts_with = "realtime"
    )]
    pub sim_rotor_errors: Vec<kiseki_machine::sim::rotor::RotorError>,
    /// Where the microstep counter (MSCNT, 0 to 1023) of a simulated
    /// motor's driver stands at the start, as after a restart of the board
    /// alone (repeatable; default 0).
    #[arg(
        long = "sim-mscnt",
        value_name = "MOTOR:COUNTS",
        value_parser = kiseki_machine::sim::rotor::parse_mscnt,
        requires = "sim"
    )]
    pub sim_mscnt: Vec<(String, u16)>,
    /// The simulated device DEVICE (a config device name) runs firmware not
    /// built for the config: it reports another build hash, and the
    /// bring-up refuses it as it would a real board (repeatable).
    #[arg(
        long = "sim-firmware-mismatch",
        value_name = "DEVICE",
        requires = "sim"
    )]
    pub sim_firmware_mismatch: Vec<String>,
}

/// The machine's options.
#[derive(Args, Debug)]
#[command(next_help_heading = "Machine")]
pub struct MachineArgs {
    /// Unknown G-code commands: harmless (default: skip the harmless ones,
    /// refuse the rest), error, warn (skip all; unsafe on a real printer) or
    /// ignore=M104,M140,...
    #[arg(long, value_name = "POLICY", value_parser = kiseki_gcode::UnknownPolicy::parse)]
    pub unknown: Option<kiseki_gcode::UnknownPolicy>,
    /// Stop at every junction (reference plans).
    #[arg(long = "stop-at-corners")]
    pub stop_at_corners: bool,
    /// The segment merge tolerance of every motor, microsteps, 0 to 1
    /// (default: each device's config `merge-tolerance`).
    #[arg(long = "merge-tolerance", value_name = "U", value_parser = unit)]
    pub merge_tolerance: Option<f64>,
    /// Bring up a device whose image has another build hash than the config
    /// implies, with a warning (development escape hatch).
    #[arg(long = "allow-firmware-mismatch")]
    pub allow_firmware_mismatch: bool,
    /// Reset CAN node ids even if another host's traffic is seen on the bus
    /// (real devices only).
    #[arg(long = "force-can-reset", conflicts_with = "sim")]
    pub force_can_reset: bool,
    /// No real-time priority for the link threads (as config
    /// `realtime-priority #false`).
    #[arg(long = "no-rt")]
    pub no_rt: bool,
}

/// `serve`.
#[derive(Args, Debug)]
pub struct ServeArgs {
    #[command(flatten)]
    pub load: LoadArgs,
    #[command(flatten)]
    pub sim: SimArgs,
    #[command(flatten)]
    pub machine: MachineArgs,
    #[command(flatten)]
    pub api: DaemonApi,
    #[command(flatten)]
    pub gone: Gone,
}

/// The daemon's API and data.
#[derive(Args, Debug)]
#[command(next_help_heading = "API")]
pub struct DaemonApi {
    /// The Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock, mode 0600;
    /// required when XDG_RUNTIME_DIR is not set).
    #[arg(long, value_name = "PATH")]
    pub socket: Option<PathBuf>,
    /// The TCP address of the WebSocket (/api/ws), the web app and the
    /// monitor feed (default 0.0.0.0:8780, every address of the host; a
    /// bare IP address uses port 8780).
    ///
    /// An address that is not loopback is reachable from the network: every
    /// /api/ request there needs the password (default "kiseki"; `machine {
    /// password }` in the config) or an API token (`ks-printer token add`),
    /// and the daemon refuses to start without either. --listen 127.0.0.1
    /// keeps the port on this machine, where any local user can open it
    /// without a token.
    #[arg(long, value_name = "ADDR[:PORT]")]
    pub listen: Option<String>,
    /// No TCP port: the owner-only Unix socket alone (no web app, no monitor
    /// feed).
    #[arg(long = "no-listen", conflicts_with = "listen")]
    pub no_listen: bool,
    /// Restrict the origins a browser page may connect from to these and the
    /// daemon's own addresses (repeatable; default: every origin where a
    /// token or password is required). On a loopback port without a token,
    /// a further origin beside the daemon's own (the Vite dev server:
    /// http://localhost:5173).
    #[arg(long = "allow-origin", value_name = "ORIGIN")]
    pub allow_origins: Vec<String>,
    /// Require an API token on a loopback port too (behind a local proxy).
    #[arg(long = "require-token")]
    pub require_token: bool,
    /// No token, no password and no Origin check on any address. The listen
    /// address then stays loopback (127.0.0.1:8780): add --listen 0.0.0.0
    /// to open the port to the network. Anyone who can reach the port
    /// controls the printer.
    #[arg(long = "disable-web-auth", conflicts_with_all = ["require_token", "no_listen"])]
    pub disable_token: bool,
    /// The web app's files (default: the built web app, if found).
    #[arg(long = "static", value_name = "DIR")]
    pub static_dir: Option<PathBuf>,
    /// The `ks-fw` the daemon runs for the firmware build request, the
    /// images upload and flashing from the Setup page (default: the one
    /// beside ks-printer in a release package or a deploy; a checkout has
    /// none: give target/debug/ks-fw here).
    #[arg(long = "fw-tool", value_name = "PATH", help_heading = "Firmware")]
    pub fw_tool: Option<PathBuf>,
    /// Let a `--sim` daemon run its `--fw-tool`'s flash from the Setup
    /// page, for a stand-in tool (a real ks-fw would reach a real board on
    /// this computer; without this, flashing from the page is off under
    /// `--sim`).
    #[arg(
        long = "sim-flash",
        requires_all = ["sim", "fw_tool"],
        help_heading = "Firmware"
    )]
    pub sim_flash: bool,
    /// The data directory: print files in DIR/files/ (shared by every
    /// printer), the job journal, the latch and the tokens in DIR/state/<printer>/
    /// (default $KISEKI_DATA, else $XDG_DATA_HOME/kiseki, else
    /// ~/.local/share/kiseki).
    #[arg(long, value_name = "DIR")]
    pub data: Option<PathBuf>,
    /// No telemetry sampler and no monitor feed.
    #[arg(long = "no-telemetry", help_heading = "Telemetry")]
    pub no_telemetry: bool,
    /// The monitor feed's history, MB (default 32, 4 to 1024).
    #[arg(
        long = "telemetry-history-mb",
        value_name = "N",
        value_parser = history_mb,
        conflicts_with_all = ["no_telemetry", "no_listen"],
        help_heading = "Telemetry"
    )]
    pub history_mb: Option<usize>,
}

/// Former daemon flags, refused with what replaced them.
#[derive(Args, Debug)]
pub struct Gone {
    /// `--monitor ADDR` (the proxy, gone).
    #[arg(long, hide = true, value_name = "ADDR")]
    pub monitor: Option<String>,
    /// `--no-monitor` (gone).
    #[arg(long = "no-monitor", hide = true)]
    pub no_monitor: bool,
    /// `--telemetry[=PATH|ADDR]`: a one-shot flag; with a value the removed
    /// raw telemetry socket.
    #[arg(long, hide = true, num_args = 0..=1, require_equals = true, value_name = "PATH")]
    pub telemetry: Option<Option<String>>,
}

/// `check`.
#[derive(Args, Debug)]
pub struct CheckArgs {
    #[command(flatten)]
    pub load: LoadArgs,
    /// Check it as the simulator loads it (and skip the real-start refusals).
    #[arg(long, help_heading = "Simulator")]
    pub sim: bool,
    /// Print the merged config instead of the summary: its includes merged
    /// and `remove`s applied, as KDL, each line with the file and line that
    /// wrote it. The check's warnings and errors go to standard error.
    #[arg(long)]
    pub effective: bool,
    /// Check it with this overlay applied (its name or an alias). May be
    /// repeated: they are applied in the order given, a later one winning.
    #[arg(long, value_name = "NAME")]
    pub overlay: Vec<String>,
}

/// What `run` and `exec` share.
#[derive(Args, Debug)]
pub struct OneShot {
    #[command(flatten)]
    pub load: LoadArgs,
    #[command(flatten)]
    pub sim: SimArgs,
    #[command(flatten)]
    pub machine: MachineArgs,
    /// Also serve the API on this Unix socket while it runs.
    #[arg(long, value_name = "PATH", help_heading = "API")]
    pub socket: Option<PathBuf>,
    /// Also serve the API (and with --telemetry the monitor feed) on this TCP
    /// address while it runs (a bare IP address uses port 8780).
    #[arg(long, value_name = "ADDR[:PORT]", help_heading = "API")]
    pub listen: Option<String>,
    /// The data directory (default: a private temporary one, removed at
    /// exit, with no latch and no journal).
    #[arg(long, value_name = "DIR", help_heading = "API")]
    pub data: Option<PathBuf>,
    /// Serve the monitor feed on the --listen port (for `ks monitor`).
    #[arg(long, requires = "listen", help_heading = "API")]
    pub telemetry: bool,
    /// Print only the final line and errors.
    #[arg(long, help_heading = "Output")]
    pub quiet: bool,
}

/// `run`.
#[derive(Args, Debug)]
pub struct RunArgs {
    /// The G-code file to print.
    pub file: PathBuf,
    #[command(flatten)]
    pub o: OneShot,
}

/// `exec`.
#[derive(Args, Debug)]
pub struct ExecArgs {
    /// G-code lines, each run as the console runs it (`-`: lines from stdin).
    #[arg(
        value_name = "LINE",
        required_unless_present = "file",
        conflicts_with = "file"
    )]
    pub lines: Vec<String>,
    /// Run the lines of FILE as one batch with continuous lookahead (`-`:
    /// stdin); stops at the first error.
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,
    /// With --file: print the batch's statistics.
    #[arg(long, requires = "file", conflicts_with = "lines")]
    pub stats: bool,
    #[command(flatten)]
    pub o: OneShot,
}

/// `replay`.
#[derive(Args, Debug)]
pub struct ReplayArgs {
    /// The recording (from `ks monitor --record`).
    pub file: PathBuf,
    /// Playback speed (0: as fast as possible).
    #[arg(long, value_name = "N", default_value_t = 1.0, value_parser = non_negative)]
    pub speed: f64,
    /// Do not skip the gaps in the recording.
    #[arg(long = "no-skip")]
    pub no_skip: bool,
    /// The TCP address to serve on (a bare IP address uses port 8780). Not
    /// loopback: reachable from the network with no authentication.
    #[arg(long, value_name = "ADDR[:PORT]", default_value = kiseki_printer::replay::DEFAULT_ADDR)]
    pub listen: String,
    /// The web app's files (default: the built web app, if found).
    #[arg(long = "static", value_name = "DIR")]
    pub static_dir: Option<PathBuf>,
}

fn number(v: &str) -> Result<f64, String> {
    v.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("`{v}` is not a number"))
}

/// A positive number.
fn positive(v: &str) -> Result<f64, String> {
    number(v)
        .ok()
        .filter(|x| *x > 0.0)
        .ok_or_else(|| "a positive number".into())
}

/// A number >= 0.
fn non_negative(v: &str) -> Result<f64, String> {
    number(v)
        .ok()
        .filter(|x| *x >= 0.0)
        .ok_or_else(|| "a number >= 0".into())
}

/// A number from 0 to 1.
fn unit(v: &str) -> Result<f64, String> {
    number(v)
        .ok()
        .filter(|x| (0.0..=1.0).contains(x))
        .ok_or_else(|| "a number from 0 to 1".into())
}

/// `A,B,C`: three numbers.
fn triple(v: &str) -> Result<[f64; 3], String> {
    let p: Vec<f64> = v.split(',').map(number).collect::<Result<_, _>>()?;
    match p[..] {
        [a, b, c] => Ok([a, b, c]),
        _ => Err("three numbers, comma-separated".into()),
    }
}

/// The monitor history size in MB.
fn history_mb(v: &str) -> Result<usize, String> {
    use kiseki_printer::monitor::{HISTORY_MB_MAX, HISTORY_MB_MIN};
    v.parse()
        .ok()
        .filter(|n| (HISTORY_MB_MIN..=HISTORY_MB_MAX).contains(n))
        .ok_or_else(|| format!("MB, {HISTORY_MB_MIN} to {HISTORY_MB_MAX}"))
}

/// `--config ""` is refused, not taken as "not given" (it would pick the
/// default lookup's printer, K-775).
fn non_empty_path(s: &str) -> Result<PathBuf, String> {
    if s.is_empty() {
        Err("the value is empty: give a file, or leave the flag out".to_string())
    } else {
        Ok(PathBuf::from(s))
    }
}
