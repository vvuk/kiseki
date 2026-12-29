// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The command line of `ks` (clap). The same commands are the words of
//! the console (`console.rs`): [`Line`] parses one console line with the
//! [`Cmd`] the command line uses.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const AFTER_HELP: &str = "\
SOCK defaults to $XDG_RUNTIME_DIR/kiseki.sock. upload and monitor use the daemon's TCP \
port instead (default 127.0.0.1:8780). Device-level commands (identify, endpoint calls, \
drivers, bench, bootloader, device listing): ks-device.

Exit codes: 0 ok, 1 the daemon answered with an error (refused, failed line, fault, a job \
failed), 2 the followed job was cancelled, 3 no daemon (cannot connect, or the connection \
was lost), 64 usage.

Examples:
  ks status
  ks gcode G28
  ks upload part.gcode && ks print part.gcode
  ks console";

/// `ks`.
#[derive(Parser, Debug)]
#[command(
    name = "ks",
    version,
    about = "The client of a running ks-printer (its Unix socket)",
    after_help = AFTER_HELP,
    subcommand_required = true,
    arg_required_else_help = true,
    max_term_width = 100
)]
pub struct Cli {
    /// The daemon's Unix socket (default $XDG_RUNTIME_DIR/kiseki.sock).
    #[arg(long, value_name = "SOCK")]
    pub socket: Option<PathBuf>,
    /// The command.
    #[command(subcommand)]
    pub cmd: Cmd,
}

/// One console line: the words of [`Cmd`] without a program name.
#[derive(Parser, Debug)]
#[command(
    name = "console",
    no_binary_name = true,
    subcommand_required = true,
    disable_version_flag = true,
    help_template = "{subcommands}",
    max_term_width = 100
)]
pub struct Line {
    /// The command.
    #[command(subcommand)]
    pub cmd: Cmd,
}

/// The commands.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum Cmd {
    /// State summary: machine, heaters, sensors, fans, LEDs, job.
    Status(Verbose),
    /// Heaters and temperature sensors.
    Temps(Verbose),
    /// Every endstop's level, read now.
    Endstops,
    /// The bed mesh held (calibrate, clear: the G-code commands).
    Mesh {
        /// What to do.
        #[arg(value_enum, default_value_t = MeshAction::Show)]
        action: MeshAction,
    },
    /// The kept event log, oldest first.
    Log {
        /// Only events after sequence number SEQ.
        #[arg(long, value_name = "SEQ")]
        after: Option<u64>,
        /// At most N events (the daemon's page limit applies).
        #[arg(long, value_name = "N")]
        limit: Option<u64>,
    },
    /// One console line, answered when its motion ended.
    #[command(
        allow_hyphen_values = true,
        after_help = "Example:\n  ks gcode G1 X10 Y10 F6000"
    )]
    Gcode {
        /// The G-code line (the words are joined with spaces).
        #[arg(required = true, trailing_var_arg = true)]
        line: Vec<String>,
    },
    /// A file of console lines as one batch: continuous lookahead, stops at the first error.
    #[command(long_about = "\
A file of console lines as one batch (gcode.batch): continuous lookahead, stops at the first \
error. The whole file is one request; a file over the daemon's request limit is refused \
(upload it and print it, or run it with `ks-printer exec --file`).")]
    Batch {
        /// The file (`-`: stdin; not in the console).
        #[arg(value_name = "FILE|-")]
        file: String,
        /// Print the batch's statistics.
        #[arg(long)]
        stats: bool,
    },
    /// Home (all axes without arguments).
    Home {
        /// The axes: x, y, z.
        #[arg(value_name = "AXIS")]
        axes: Vec<String>,
        /// Home Z alone by touching the bed with the nozzle (eddy probe with
        /// a `tap` block).
        #[arg(long)]
        tap: bool,
    },
    /// Relative move, homed or not, with no limit check; every moved axis becomes unhomed.
    #[command(
        allow_negative_numbers = true,
        after_help = "Examples:\n  ks force-move z=-0.5 speed=5\n  ks force-move stepper=z1 distance=1"
    )]
    ForceMove {
        /// x=MM, y=MM, z=MM (at least one), or stepper=NAME distance=MM for one motor alone; and speed=MM/S.
        #[arg(value_name = "KEY=VALUE", required = true)]
        moves: Vec<String>,
    },
    /// Enable the motor drivers.
    Enable,
    /// Release the motor drivers.
    Disable,
    /// Recover from a fault or emergency stop (when the cause is fixed); homing is lost.
    Recover,
    /// End the session (motors released, heaters off) and bring the devices up again.
    Reconnect,
    /// Emergency stop (never waits for the queue).
    Estop,
    /// End the running console or typed command.
    Abort,
    /// End the dwell (G4) being waited out now.
    SkipDwell,
    /// Drop the queued commands not yet started.
    ClearQueue,
    /// Load the config file again (exit 1: it does not load).
    Reload,
    /// The files in the daemon's G-code directory.
    Files,
    /// Copy a local file to the daemon's G-code directory (over its TCP port).
    Upload {
        /// The local file.
        local: String,
        /// Its name on the daemon (default: the local file's name).
        name: Option<String>,
        /// The daemon's TCP address.
        #[arg(long, value_name = "ADDR:PORT", default_value = kiseki_api::DEFAULT_ADDR)]
        http: String,
        /// The API token or password (default: $KISEKI_TOKEN, else the default password "kiseki"; empty: none).
        #[arg(long, value_name = "TOKEN|PASSWORD")]
        token: Option<String>,
    },
    /// Delete a file from the daemon's G-code directory.
    Delete {
        /// A name `files` lists.
        name: String,
    },
    /// Print a file of the daemon's G-code directory (or a macro call) and follow the job.
    #[command(long_about = "\
Start a print job: a file of the daemon's G-code directory (`files`), or with --run one \
macro call as the job. Follows the job to its end (exit 2: cancelled) unless --no-wait; \
from the console it never follows.")]
    Print {
        /// A name `files` lists.
        #[arg(required_unless_present = "run")]
        name: Option<String>,
        /// One macro call of the config as the job: MACRO [KEY=VALUE]...
        #[arg(long, value_name = "MACRO", num_args = 1.., conflicts_with = "name")]
        run: Option<Vec<String>>,
        /// Return once the job started.
        #[arg(long = "no-wait")]
        no_wait: bool,
    },
    /// Pause the job.
    Pause,
    /// Resume the job.
    Resume,
    /// Cancel the job.
    Cancel,
    /// The running job's labelled objects.
    Objects,
    /// Cancel one object of the running job.
    Exclude {
        /// An exact name or a unique prefix of it (`objects`); the words are
        /// joined with spaces, one pair of single quotes stripped.
        #[arg(required = true)]
        name: Vec<String>,
    },
    /// The object model as JSON (for scripts).
    Model {
        /// What to do.
        #[command(subcommand)]
        what: ModelCmd,
    },
    /// Heater commands.
    Heater {
        /// What to do.
        #[command(subcommand)]
        what: HeaterCmd,
    },
    /// Set a fan's duty (`fan set NAME DUTY`).
    Fan {
        /// What to do.
        #[command(subcommand)]
        what: FanCmd,
    },
    /// The speed factor, percent (none: show it).
    #[command(allow_negative_numbers = true)]
    Speed {
        /// New factor, `PCT` or `PCT%` (1..=1000); a bare value below 10
        /// needs the `%`.
        pct: Option<String>,
    },
    /// The flow factor, percent (none: show it).
    #[command(allow_negative_numbers = true)]
    Flow {
        /// New factor, `PCT` or `PCT%` (1..=1000); a bare value below 10
        /// needs the `%`.
        pct: Option<String>,
    },
    /// Measure resonances with the accelerometer, and apply a shaper.
    Resonance {
        /// What to do.
        #[command(subcommand)]
        what: ResonanceCmd,
    },
    /// Accelerometer recordings.
    Accel {
        /// What to do.
        #[command(subcommand)]
        what: AccelCmd,
    },
    /// Measure the bed at one point (Z probe).
    #[command(allow_negative_numbers = true)]
    ProbeAt {
        /// X, mm.
        x: f64,
        /// Y, mm.
        y: f64,
        /// How: `scan`, or `tap` to touch the bed with the nozzle (eddy
        /// probe with a `tap` block).
        #[arg(long)]
        method: Option<String>,
    },
    /// The live G-code offset: adjust or set (none: show it).
    #[command(
        long_about = "\
The live G-code offset (babystepping): z+MM or z-MM adjusts, z=MM sets; several axes (x, y, \
z) in one form. No argument: show it.",
        after_help = "Examples:\n  ks offset z-0.02\n  ks offset z=0"
    )]
    Offset {
        /// z+MM | z-MM | z=MM (x, y, z; all adjust or all set).
        #[arg(value_name = "AXIS±MM|AXIS=MM")]
        adjust: Vec<String>,
    },
    /// The eddy probe's calibration session.
    Eddy {
        /// What to do.
        #[command(subcommand)]
        what: EddyCmd,
    },
    /// Interactive session (line editing on a terminal).
    Console,
    /// Full-screen session: starts ks-tui (Ctrl-\ twice is the emergency stop).
    Tui(TuiArgs),
    /// The telemetry monitor over the daemon's TCP port (on a terminal: ks-tui's Monitor tab).
    Monitor(MonitorArgs),
}

/// `--verbose`.
#[derive(Args, Debug, Clone, PartialEq)]
pub struct Verbose {
    /// Also the details (temperatures, diagnostics).
    #[arg(short, long)]
    pub verbose: bool,
}

/// `mesh` actions.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq)]
pub enum MeshAction {
    /// The mesh held.
    Show,
    /// BED_MESH_CALIBRATE.
    Calibrate,
    /// BED_MESH_CLEAR.
    Clear,
}

/// `model` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum ModelCmd {
    /// The object ids and kinds.
    List,
    /// The objects selected, pretty-printed (none: every object).
    Get {
        /// ID or ID:FIELD,FIELD.
        #[arg(value_name = "SELECT")]
        select: Vec<String>,
    },
    /// Subscribe: the snapshot, then one delta per line (not in the console).
    Watch {
        /// Stop after N deltas.
        #[arg(long, value_name = "N")]
        count: Option<u64>,
        /// ID or ID:FIELD,FIELD (none: every object).
        #[arg(value_name = "SELECT")]
        select: Vec<String>,
    },
}

/// `heater` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum HeaterCmd {
    /// Measure a heater for `control "model"`, or `"pid"` with `--pid`, save
    /// the result and use it (several minutes; progress shown live).
    #[command(allow_negative_numbers = true)]
    Calibrate {
        /// The heater.
        heater: String,
        /// The target, °C.
        target: f64,
        /// A manual fan run at full in the last hold (its fan loss).
        fan: Option<String>,
        /// PID gains instead of a model; give the temperature you print at.
        #[arg(long, conflicts_with = "fan")]
        pid: bool,
    },
    /// Save and use the gains of the heater's last PID calibration: the
    /// standard ones, or the more aggressive (the heater off).
    Apply {
        /// The heater.
        heater: String,
        /// The Ziegler-Nichols gains: recover sooner, overshoot more.
        #[arg(long)]
        aggressive: bool,
    },
    /// Set a heater's target now, °C (0: off).
    #[command(allow_negative_numbers = true)]
    Set {
        /// The heater.
        heater: String,
        /// The target, °C.
        target: String,
    },
    /// Switch one heater off (target 0).
    Off {
        /// The heater.
        heater: String,
    },
}

/// `fan` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum FanCmd {
    /// Set a fan's duty now: 0..1, or N%.
    #[command(allow_negative_numbers = true)]
    Set {
        /// The fan.
        fan: String,
        /// The duty: 0..1 or N%.
        duty: String,
    },
}

/// An axis of `resonance`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq)]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
}

impl Axis {
    /// `x` or `y`.
    pub fn name(self) -> &'static str {
        match self {
            Axis::X => "x",
            Axis::Y => "y",
        }
    }
}

/// `resonance` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum ResonanceCmd {
    /// Pre-flight of a measurement; moves nothing.
    Check(Sweep),
    /// Measure one axis (about a minute, the axis shakes; progress shown live).
    Measure(Sweep),
    /// The last results.
    Last {
        /// Only this axis.
        #[arg(value_enum, ignore_case = true)]
        axis: Option<Axis>,
    },
    /// Write the samples of an axis's latest sweep to a file, as CSV.
    Save {
        /// The axis.
        #[arg(value_enum, ignore_case = true)]
        axis: Axis,
        /// The file.
        file: String,
    },
    /// Use a shaper of the last result from now on, and save it.
    Apply {
        /// The axis.
        #[arg(value_enum, ignore_case = true)]
        axis: Axis,
        /// zv, mzv or zvd from the result's candidates (default: the suggestion).
        shaper: Option<String>,
    },
}

/// One axis sweep.
#[derive(Args, Debug, Clone, PartialEq)]
pub struct Sweep {
    /// The axis.
    #[arg(value_enum, ignore_case = true)]
    pub axis: Axis,
    /// Lowest frequency, Hz.
    #[arg(long, value_name = "HZ", value_parser = finite)]
    pub from: Option<f64>,
    /// Highest frequency, Hz.
    #[arg(long, value_name = "HZ", value_parser = finite)]
    pub to: Option<f64>,
    /// Acceleration limit, mm/s².
    #[arg(long = "max-accel", value_name = "MM/S2", value_parser = finite)]
    pub max_accel: Option<f64>,
    /// How hard to shake: acceleration per frequency, mm/s² per Hz, 10 to 500.
    #[arg(long = "accel-per-hz", value_name = "N", value_parser = finite)]
    pub accel_per_hz: Option<f64>,
    /// How far the axis glides back and forth while it shakes, mm: 5 to 200, 0: not at all.
    #[arg(long = "glide-distance", value_name = "MM", value_parser = finite)]
    pub glide_distance: Option<f64>,
    /// The glide's acceleration, mm/s², 100 to 5000.
    #[arg(long = "glide-accel", value_name = "MM/S2", value_parser = finite)]
    pub glide_accel: Option<f64>,
    /// The accelerometer (default: the one `resonance-test` names for the axis).
    #[arg(long, value_name = "NAME")]
    pub accel: Option<String>,
}

/// `accel` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum AccelCmd {
    /// Record an accelerometer at rest (moves nothing): summary, timing fit, clock models.
    Record {
        /// The accelerometer.
        name: String,
        /// Output data rate, Hz: 800, 1600 or 3200.
        #[arg(long, value_name = "HZ", default_value_t = 1600, value_parser = rate)]
        rate: u16,
        /// Range, g: 2, 4, 8 or 16.
        #[arg(long, value_name = "G", default_value_t = 16, value_parser = range)]
        range: u8,
        /// Length, s.
        #[arg(long, value_name = "S", default_value_t = 10.0, value_parser = finite)]
        seconds: f64,
        /// Write every sample and read to FILE as CSV.
        file: Option<String>,
    },
}

/// `eddy` verbs.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum EddyCmd {
    /// The probe and its calibration session.
    Status,
    /// Open a calibration session.
    Start,
    /// This position is Z = 0: sample every height and end the session.
    Accept,
    /// Abort the calibration session.
    Abort,
    /// Measure which `sensitivity` of the tap fits the coil: touches the
    /// bed.
    Sensitivity,
    /// Use and save the sensitivity measured last.
    ApplySensitivity,
    /// Save the live Z offset in the tap's `adjust` (after homing by tap).
    ApplyOffset,
}

/// `monitor`.
#[derive(Args, Debug, Clone, PartialEq)]
pub struct MonitorArgs {
    /// Plain text lines instead of the full-screen view (the full-screen
    /// view is ks-tui's Monitor tab, started on a terminal).
    #[arg(long)]
    pub plain: bool,
    /// Record the feed to FILE (gzip with .gz), for `ks-printer replay`.
    #[arg(long, value_name = "FILE[.gz]")]
    pub record: Option<PathBuf>,
    /// The daemon (or replay) to watch. The token or the default password
    /// is sent to it, in clear (ws:// has no TLS).
    #[arg(long, value_name = "[ws://]HOST:PORT[/PATH]", default_value = kiseki_api::DEFAULT_ADDR)]
    pub url: String,
    /// The API token or password (default: $KISEKI_TOKEN, else the default password "kiseki"; empty: none).
    #[arg(long, value_name = "TOKEN|PASSWORD")]
    pub token: Option<String>,
}

/// `ks tui`: what is passed on to `ks-tui` (besides `--socket`).
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct TuiArgs {
    /// The daemon's TCP address for uploads from the Files tab (ks-tui's
    /// default when not given).
    #[arg(long, value_name = "ADDR:PORT")]
    pub http: Option<String>,
    /// The monitor feed of the Monitor tab (ks-tui's default, the --http
    /// address, when not given; `none`: no feed). The token or the default
    /// password is sent to that host, in clear (ws:// has no TLS).
    #[arg(long, value_name = "[ws://]HOST:PORT[/PATH]|none")]
    pub monitor_url: Option<String>,
    /// The API token or password for uploads and the monitor feed
    /// (default: $KISEKI_TOKEN). Handed to ks-tui in its environment, not
    /// its command line; --token-file keeps it off this one too.
    #[arg(long, value_name = "TOKEN|PASSWORD", conflicts_with = "token_file")]
    pub token: Option<String>,
    /// Read the API token or password for uploads and the monitor feed
    /// from the first line of FILE. It goes to the --monitor-url host too,
    /// in clear.
    #[arg(long, value_name = "FILE")]
    pub token_file: Option<PathBuf>,
    /// The tab shown first (ks-tui checks the word).
    #[arg(long, value_name = "TAB")]
    pub tab: Option<String>,
    /// The colour scheme: dark or light.
    #[arg(long, value_name = "dark|light")]
    pub theme: Option<String>,
    /// The accent: blue, violet, teal, magenta or slate.
    #[arg(long, value_name = "ACCENT")]
    pub accent: Option<String>,
    /// How many colours to use.
    #[arg(long, value_name = "auto|truecolor|256|16|none")]
    pub colour: Option<String>,
    /// Plain ASCII in place of box, block and braille characters.
    #[arg(long)]
    pub ascii: bool,
    /// No mouse: the terminal keeps every click and the wheel.
    #[arg(long)]
    pub no_mouse: bool,
    /// Terminal graphics for the mesh and the zoomed charts.
    #[arg(long, value_name = "auto|on|off|sixel|kitty|iterm2")]
    pub graphics: Option<String>,
    /// The settings file (default $XDG_CONFIG_HOME/kiseki/tui.kdl).
    #[arg(long, value_name = "FILE")]
    pub settings: Option<PathBuf>,
    /// Print the settings in force and the settings file's problems.
    #[arg(long)]
    pub check_settings: bool,
}

fn finite(v: &str) -> Result<f64, String> {
    v.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("`{v}` is not a number"))
}

/// `--rate`: a number that fits the field (the machine checks the value).
fn rate(v: &str) -> Result<u16, String> {
    let n: u32 = v.parse().map_err(|_| format!("`{v}` is not a number"))?;
    u16::try_from(n).map_err(|_| "give 800, 1600 or 3200".into())
}

/// `--range`: a number that fits the field (the machine checks the value).
fn range(v: &str) -> Result<u8, String> {
    let n: u32 = v.parse().map_err(|_| format!("`{v}` is not a number"))?;
    u8::try_from(n).map_err(|_| "give 2, 4, 8 or 16".into())
}
