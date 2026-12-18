// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The command line of `ks-device` (clap). The transport options are
//! global (before or after the command); the commands that talk to one
//! device take them, the five that open their own devices (`devices`,
//! `board`, `home`, `home-sim`, `sync-toggle`) refuse a transport
//! ([`Cli::check`]). `tick-bench` has its own [`BenchArgs`], also parsed by
//! `bench::Opts::parse`.

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const ABOUT: &str = "Talk to one Kiseki device: identify, move a motor, drivers, bench, bootloader";

const LONG_ABOUT: &str = "\
The device-level debug and bench tool: opens one device (--serial PATH, --can IFNAME or --sim) \
and runs one command on it; without a command it identifies the device. Exactly one transport \
is required for the commands that talk to a device. --sim starts a simulated device inside \
the process in virtual time (nothing is opened, no hardware); it is the way to try a command, \
and `tick-bench` gets a simulated bench device there.

devices, board, home, home-sim and sync-toggle take their own options and no --serial or \
--sim: give the word first (`ks-device devices ...`).

The device releases every motor driver once it hears nothing from a host for its host-loss \
timeout (5 s by default): a motor enabled by `motor enable` is released after the command \
exits, unless `host-timeout off` was set first. The daemon `ks-printer` owns the devices of \
its printer: while it runs, this tool is refused on them (the device lock).";

const AFTER_HELP: &str = "\
Examples:
  ks-device --sim identify
  ks-device --serial /dev/ttyACM0 clock
  ks-device --can can0 --id ebb36 identify
  ks-device --can can0 --id ebb36 bootloader
  ks-device --serial /dev/ttyACM0 driver setup 0 --current 0.8
  ks-device --serial /dev/ttyACM0 move 0 -3200 2
  ks-device --sim tick-bench --profile a --seconds 2
  ks-device devices --can can0
  ks-device board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl";

/// `ks-device`.
#[derive(Parser, Debug)]
#[command(
    name = "ks-device",
    version,
    about = ABOUT,
    long_about = LONG_ABOUT,
    after_help = AFTER_HELP,
    max_term_width = 100
)]
pub struct Cli {
    /// The transport (global options).
    #[command(flatten)]
    pub transport: Transport,
    /// What to do; default `identify`.
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

/// Which device, and how to reach it.
#[derive(Args, Debug, Default)]
pub struct Transport {
    /// USB CDC-ACM device (e.g. /dev/ttyACM0) or the pty printed by `ks-sim --pty`.
    #[arg(long, value_name = "PATH", global = true, help_heading = "Device")]
    pub serial: Option<String>,
    /// With --serial: the device is on a UART at this rate (the printer config's `link "uart"
    /// baud=`), not USB. The port is then left silent for --uart-quiet first.
    #[arg(long, value_name = "BAUD", global = true, help_heading = "Device")]
    pub baud: Option<u32>,
    /// With --baud: seconds to leave the port silent before the first request, so that a previous
    /// host's session ends on the device (its host-loss timeout; a UART has no session signal).
    /// Default: the default host-loss timeout plus 2 s (7 s). 0 skips it.
    #[arg(long, value_name = "SECONDS", global = true, help_heading = "Device")]
    pub uart_quiet: Option<f64>,
    /// SocketCAN interface (Linux): brings the bus up as a host does (guard, reset of node ids,
    /// discovery) and talks to the device with --id, or to the only device on the bus. `devices`
    /// takes it more than once.
    #[arg(long, value_name = "IFNAME", global = true, help_heading = "Device")]
    pub can: Vec<String>,
    /// A simulated device in-process, in virtual time (a bench device for `tick-bench`); not
    /// with --serial or --can.
    #[arg(long, global = true, help_heading = "Device")]
    pub sim: bool,
    /// With --can: the device id to talk to (default: the only device on the bus).
    #[arg(long, value_name = "DEVICE-ID", global = true, help_heading = "CAN")]
    pub id: Option<String>,
    /// Reset the node ids even if another host's traffic is seen (the guard refuses otherwise).
    #[arg(long, global = true, help_heading = "CAN")]
    pub force_can_reset: bool,
    /// Debug, simulator only: skip discovery and use the fixed node-0 pair 0x100/0x101, e.g.
    /// against `ks-sim --can IF --tx-id 0x101 --rx-id 0x100`; real firmware never answers there.
    #[arg(long, global = true, help_heading = "CAN")]
    pub can_fixed_ids: bool,
    /// The bus bit rate, for discovery timeouts (the interface's own rate is set with `ip link`).
    #[arg(long, value_name = "BIT/S", global = true, help_heading = "CAN")]
    pub bitrate: Option<u32>,
    /// Directory of the schema files `call` uses for a device on another schema.
    #[arg(
        long,
        value_name = "DIR",
        default_value = "schema-out",
        global = true,
        help_heading = "Schema"
    )]
    pub schema_dir: String,
    /// Removed.
    #[arg(long, hide = true, global = true)]
    pub sim_bench: bool,
}

/// The commands.
#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Identity, schema check, bootloader kind, reset cause (the default)
    #[command(long_about = "\
Identify the device: its id, schema and board hash, link, the Katapult CAN UUID, the system \
info (bootloader kind, reset cause, watchdog) and a fault that was raised while no host \
listened. Warns when the last reset was the hardware watchdog.")]
    Identify,
    /// Reboot into the bootloader and print the flashing command
    #[command(long_about = "\
Reboot the device into its bootloader (Katapult over USB or CAN, or the RP2040 ROM's USB drive) \
and print the flashing command. Works on an image of another schema too (the bootloader \
request is frozen across schemas; a notice names both hashes and that its state is not read: \
the reset releases the drivers, so support the axes). On CAN it prints the Katapult \
UUID when the image answers the chip-id message; an older image's UUID comes from the Katapult \
query. Refused while a motor moves, and for a bootloader without software entry (SD card: \
flash from the card at power on).")]
    Bootloader,
    /// Estimate the clock offset and rate
    Clock,
    /// Enable a motor and move it (trapezoid)
    #[command(long_about = "\
Enable the motor, wait the driver settle time and move USTEPS microsteps (negative: the other \
direction) in SECONDS seconds as a trapezoid. With --poll-driver the status of driver M is read \
back to back during the move.")]
    Move {
        /// The motor index.
        motor: u8,
        /// Microsteps to move; the sign is the direction.
        #[arg(allow_negative_numbers = true)]
        usteps: f64,
        /// Duration of the move in seconds.
        seconds: f64,
        /// Read the status of this driver (motor index) back to back during the move.
        #[arg(long, value_name = "MOTOR")]
        poll_driver: Option<u8>,
    },
    /// Energise or release a motor's driver
    Motor {
        /// `enable` or `disable`.
        action: Switch,
        /// The motor index.
        motor: u8,
    },
    /// Query or set the host-loss timeout
    #[command(long_about = "\
Query the device's host-loss timeout, or set it: 1 s to 86400 s, or `off` (never release the \
drivers on host loss). It is RAM only: a device reset restores 5 s.")]
    HostTimeout {
        /// `off` or a number of seconds; omitted: only query.
        #[arg(value_name = "off|SECONDS", value_parser = parse_host_timeout)]
        value: Option<HostTimeoutArg>,
    },
    /// Stepper driver registers and setup (TMC2209, TMC5160)
    #[command(subcommand)]
    Driver(DriverCmd),
    /// Stop all motion (a latched fault stays latched)
    Halt,
    /// Clear the latched fault and re-arm the device
    ClearFault,
    /// Addressable LED chain 0: report it or send a frame
    #[command(long_about = "\
`led info` reports the chain. `led HEX...` sends one frame of raw bytes in wire order (e.g. \
`led 00ff00 ff0000`); --repeat sends it N times, rotated by 3 bytes each time, --every MS apart.")]
    Led {
        /// `info`, or the frame's bytes as hex words.
        #[arg(value_name = "info|HEX", required = true)]
        words: Vec<String>,
        /// Send the frame this many times, each rotated by 3 bytes.
        #[arg(long, value_name = "N", default_value_t = 1)]
        repeat: u32,
        /// Milliseconds between two repeats.
        #[arg(long, value_name = "MS", default_value_t = 20)]
        every: u64,
    },
    /// Set a raw PWM output
    #[command(long_about = "\
Set PWM output INDEX (the board's `pwm-output` order) to a duty: 0..1, N% or A/B (e.g. 1/255). \
Raw: no printer config, no heater and no motor is touched. The session stays open --hold \
seconds before it exits.")]
    Pwm {
        /// The output index.
        index: u8,
        /// The duty: 0..1, `N%` or `A/B`.
        #[arg(value_name = "DUTY", value_parser = parse_duty)]
        duty: u16,
        /// Keep the session open this many seconds before exiting.
        #[arg(long, value_name = "SECS", default_value_t = 0.0)]
        hold: f64,
    },
    /// Measure the motion tick with motors streaming (bench images only)
    #[command(long_about = "\
Measure the motion tick with motors streaming (profiles a to d, s). Refused unless the device \
is a bench image (firmware feature `bench-stream`); `--sim` gives a simulated bench device in \
virtual time. The recorded profiles (b, d, all) replay a print and need a printer config (--config, else $KISEKI_CONFIG, else $XDG_CONFIG_HOME/kiseki/printer.kdl) and --gcode.")]
    TickBench(BenchArgs),
    /// Read and judge the exact halt's self-test (precise-pio bench image)
    #[command(long_about = "\
Read the self-test of the precise-pio step output's exact halt, which the `bench-stream` image \
with `step-output \"precise-pio\"` runs once at boot, before USB comes up (about 1.4 s; motor \
0's STEP pulses meanwhile, drivers never enabled), and judge it: no fault force noted at boot, \
a forced side-set on a stopped state machine read back after the halt's settle, the arm's FIFO \
drain, the FIFO join and the forced push, and the halt's count against a PIO1 pulse counter at \
22 731 halts, one every 11 cycles of each run to the cycle (every address, every cycle of a \
pulse and around each edge), with its STEP level read checked against the pad. One line per \
check, PASS or FAIL; the exit status fails unless all pass. Refused unless the device is a \
bench image.

With --during-motion it tests the exact halt by a fault on real motion instead: it asks the \
device for a lock-out (a pair of `kiseki/system/timing` requests, no other message), then moves \
motor 0 one way at --steps per tick; 2 000 ticks (0.2 s) into the move the device locks out \
(InternalError, INTERNAL_BENCH_LOCKOUT) and halts its state machines exactly. Then the steps \
handed over (the change of motor 0's position) must equal motor 0's STEP pulses that a PIO1 \
state machine counted from the request plus the steps the halt dropped. Once per boot: reset \
the device after it.")]
    HaltTest {
        /// Lock the device out during a move of motor 0 and check the
        /// halt's count against the pulses on its STEP pin
        #[arg(long)]
        during_motion: bool,
        /// Steps per motion tick of the move (1 to the device's limit)
        #[arg(long, default_value_t = 7, requires = "during_motion")]
        steps: u8,
    },
    /// Call an endpoint by name using the schema file
    Call {
        /// The endpoint path, e.g. kiseki/system/info.
        path: String,
        /// The request as JSON (default `null`).
        #[arg(allow_negative_numbers = true)]
        json: Option<String>,
    },
    /// Check a board definition file (no device)
    #[command(subcommand)]
    Board(BoardCmd),
    /// List Kiseki devices: the id to put in a printer config (no device)
    #[command(long_about = "\
List the Kiseki devices: USB ones by their /dev/serial/by-id name (--usb-details opens them), \
CAN ones by a passive scan that changes nothing (id, board hash, firmware compatibility, \
current node id). --reset first resets every node id of the scanned buses (refused while \
another host is active unless --force). Takes --can IFNAME once per bus.")]
    Devices(DevicesArgs),
    /// Triggered stop on two simulated devices (no device)
    HomeSim {
        /// The link delay in milliseconds.
        #[arg(value_name = "MS", default_value_t = 1.0)]
        delay_ms: f64,
    },
    /// Triggered move on real devices, stopped by an input on another (no device)
    #[command(long_about = "\
A triggered move on real devices: the motors on the motor device move up to DISTANCE microsteps \
(the sign is the direction) until input INPUT on the sensor device reaches the level; the host \
relays the stop. The same path for both devices means the trigger is local to one device. The \
motors are left enabled. Takes --sensor-serial or --sensor-can, never --serial/--can.")]
    Home(HomeArgs),
    /// Toggle a pin on each of two devices at the same host instant (no device)
    #[command(long_about = "\
Toggle pin PIN_A on device A and pin PIN_B on device B at the same host instant (each device's \
clock model), COUNT times, PERIOD_MS apart. The edge offset on a logic analyser is the \
cross-device clock error, including the link-delay asymmetry (hardware test queue #34).")]
    SyncToggle(SyncArgs),
}

/// `motor enable|disable`.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Energise the driver.
    Enable,
    /// Release the driver.
    Disable,
}

/// The value of `host-timeout`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HostTimeoutArg {
    /// Never release.
    Off,
    /// Seconds.
    Seconds(f64),
}

fn parse_host_timeout(s: &str) -> Result<HostTimeoutArg, String> {
    if s == "off" {
        return Ok(HostTimeoutArg::Off);
    }
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(HostTimeoutArg::Seconds)
        .ok_or_else(|| "give `off` or a number of seconds".into())
}

/// A PWM duty on the wire's scale from `0..1`, `N%` or `A/B` (rounded to
/// the nearest of 0..=65 535); `None` if malformed or outside 0..=1.
pub fn parse_pwm_duty(s: &str) -> Option<u16> {
    let f = if let Some(p) = s.strip_suffix('%') {
        p.trim().parse::<f64>().ok()? / 100.0
    } else if let Some((a, b)) = s.split_once('/') {
        let b: f64 = b.trim().parse().ok()?;
        if b == 0.0 {
            return None;
        }
        a.trim().parse::<f64>().ok()? / b
    } else {
        s.trim().parse().ok()?
    };
    (0.0..=1.0)
        .contains(&f)
        .then(|| (f * 65_535.0).round() as u16)
}

fn parse_duty(s: &str) -> Result<u16, String> {
    parse_pwm_duty(s).ok_or_else(|| "give 0..1, N% (0..100) or A/B".into())
}

/// `driver ...`: every subcommand but `unconfigure` and `attach` takes
/// the motor first.
#[derive(Subcommand, Debug)]
pub enum DriverCmd {
    /// Driver kind and bus address: the image's driver table entry
    #[command(long_about = "\
Print the driver kind and bus address of a motor: the image's driver table entry (the board \
file plus the socket modules it was built with, `cargo fw`). Every entry is gated until \
`driver setup`.")]
    Info {
        /// The motor index.
        motor: u8,
    },
    /// Read a register
    Read {
        /// The motor index.
        motor: u8,
        /// The register: a name (gconf, gstat, ifcnt, slaveconf, ioin, ihold_irun, tpowerdown,
        /// chopconf, drv_status) or a number.
        #[arg(value_parser = crate::parse_reg)]
        reg: u8,
    },
    /// Write a register, checked by IFCNT (TMC5160: mirrored back)
    Write {
        /// The motor index.
        motor: u8,
        /// The register: a name or a number.
        #[arg(value_parser = crate::parse_reg)]
        reg: u8,
        /// The value: decimal or 0x hex.
        #[arg(value_parser = crate::parse_u32)]
        value: u32,
    },
    /// GSTAT and DRV_STATUS decoded
    #[command(long_about = "\
GSTAT and DRV_STATUS decoded, and whether the status is ok. A driver reset marks the motor \
unconfigured.")]
    Status {
        /// The motor index.
        motor: u8,
    },
    /// Mark a motor unconfigured (releases it)
    Unconfigure {
        /// The motor index.
        motor: u8,
    },
    /// Configure a driver from physical units, verify it and mark it configured
    #[command(long_about = "\
Configure a driver from physical units, verify it and mark it configured (required before \
`motor enable`; the motor must be released). The sense resistor comes from --sense-ohm, else \
from the stepper of that motor index (board order) in the board file --board (default: the \
SKR Mini E3 V3.0).")]
    Setup {
        /// The motor index.
        motor: u8,
        /// RMS run current in amperes; never exceeded (rounded down).
        #[arg(long, value_name = "A", required = true)]
        current: Option<f64>,
        /// Hold current as a fraction of the run current (0..1; default 0.5).
        #[arg(long, value_name = "F")]
        hold: Option<f64>,
        /// Microsteps per full step: 1, 2, 4 ... 256 (default 16).
        #[arg(long, value_name = "N")]
        microsteps: Option<u16>,
        /// Chopper mode SpreadCycle instead of StealthChop.
        #[arg(long)]
        spreadcycle: bool,
        /// Do not interpolate to 256 microsteps.
        #[arg(long)]
        no_interpolate: bool,
        /// The sense resistor in ohms.
        #[arg(long, value_name = "R", conflicts_with = "board")]
        sense_ohm: Option<f64>,
        /// Board file to read the sense resistor from.
        #[arg(
            long,
            value_name = "FILE",
            default_value = "configs/boards/btt-skr-mini-e3-v3.0.board.kdl"
        )]
        board: String,
    },
    /// Removed: the drivers of an image are fixed when it is built
    #[command(hide = true)]
    Attach {
        /// Ignored.
        #[arg(num_args = 0.., allow_hyphen_values = true, trailing_var_arg = true)]
        rest: Vec<String>,
    },
}

/// `board ...`.
#[derive(Subcommand, Debug)]
pub enum BoardCmd {
    /// Load a board definition file and print a summary
    Check {
        /// The board file.
        file: String,
        /// Print the merged board file instead of the summary: its
        /// `based-on` chain merged and `remove`s applied, as KDL, each line
        /// with the file and line that wrote it.
        #[arg(long)]
        effective: bool,
    },
}

/// The options of `devices`.
#[derive(Args, Debug)]
pub struct DevicesArgs {
    /// Directory of the USB serial names.
    #[arg(long, value_name = "DIR", help_heading = "USB")]
    pub by_id_dir: Option<String>,
    /// Open each USB device to read its identity.
    #[arg(long, help_heading = "USB")]
    pub usb_details: bool,
    /// Reset every node id of the scanned buses first (refused while another host is active).
    #[arg(long, help_heading = "CAN")]
    pub reset: bool,
    /// With --reset: override the refusal.
    #[arg(long, requires = "reset", help_heading = "CAN")]
    pub force: bool,
    /// List a simulated bus of N devices instead (no USB, no CAN).
    #[arg(long, value_name = "N", help_heading = "CAN")]
    pub sim_bus: Option<usize>,
    /// Another host is active on the simulated bus.
    #[arg(long, hide = true)]
    pub sim_busy: bool,
}

/// The options of `home`.
#[derive(Args, Debug)]
pub struct HomeArgs {
    /// The sensor device: a USB serial path.
    #[arg(long, value_name = "PATH", help_heading = "Sensor")]
    pub sensor_serial: Option<String>,
    /// The sensor device: a SocketCAN interface (one of the two sensor options).
    #[arg(long, value_name = "IFNAME", help_heading = "Sensor")]
    pub sensor_can: Option<String>,
    /// With --sensor-can: the sensor's device id.
    #[arg(long, value_name = "ID", help_heading = "Sensor")]
    pub sensor_id: Option<String>,
    /// The motor device: a USB serial path.
    #[arg(long, value_name = "PATH", required = true, help_heading = "Motors")]
    pub motor_serial: Option<String>,
    /// The motors to move, comma separated.
    #[arg(
        long,
        value_name = "0[,1..]",
        required = true,
        value_delimiter = ',',
        help_heading = "Motors"
    )]
    pub motors: Vec<u8>,
    /// Microsteps to move at most; the sign is the direction (nonzero).
    #[arg(
        long,
        value_name = "USTEPS",
        required = true,
        allow_negative_numbers = true,
        help_heading = "Motion"
    )]
    pub distance: Option<f64>,
    /// Speed in microsteps per second (positive).
    #[arg(
        long,
        value_name = "USTEPS_PER_S",
        required = true,
        help_heading = "Motion"
    )]
    pub speed: Option<f64>,
    /// Acceleration in microsteps per second squared (default: the speed in 0.1 s).
    #[arg(long, value_name = "USTEPS_PER_S2", help_heading = "Motion")]
    pub accel: Option<f64>,
    /// The sensor's input index.
    #[arg(long, value_name = "N", default_value_t = 0, help_heading = "Sensor")]
    pub input: u8,
    /// The level that stops the move.
    #[arg(long, value_enum, default_value = "high", help_heading = "Sensor")]
    pub level: Level,
    /// Keepalive period in milliseconds.
    #[arg(long, value_name = "T", help_heading = "Motion")]
    pub keepalive_ms: Option<f64>,
    /// Real-time priority of the relay thread (1..=99).
    #[arg(
        long,
        value_name = "P",
        value_parser = clap::value_parser!(u8).range(1..=99),
        help_heading = "Motion"
    )]
    pub rt_priority: Option<u8>,
}

/// The stop level of `home`.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// High (also `1`).
    #[value(alias = "1")]
    High,
    /// Low (also `0`).
    #[value(alias = "0")]
    Low,
}

/// The options of `sync-toggle`.
#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Device A: a USB serial path.
    #[arg(long, value_name = "PATH", help_heading = "Device A")]
    pub a_serial: Option<String>,
    /// Device A: a SocketCAN interface.
    #[arg(long, value_name = "IFNAME", help_heading = "Device A")]
    pub a_can: Option<String>,
    /// With --a-can: device A's id.
    #[arg(long, value_name = "ID", help_heading = "Device A")]
    pub a_id: Option<String>,
    /// Device B: a USB serial path.
    #[arg(long, value_name = "PATH", help_heading = "Device B")]
    pub b_serial: Option<String>,
    /// Device B: a SocketCAN interface.
    #[arg(long, value_name = "IFNAME", help_heading = "Device B")]
    pub b_can: Option<String>,
    /// With --b-can: device B's id.
    #[arg(long, value_name = "ID", help_heading = "Device B")]
    pub b_id: Option<String>,
    /// The pin to toggle on device A.
    #[arg(long, value_name = "N", required = true)]
    pub pin_a: Option<u8>,
    /// The pin to toggle on device B.
    #[arg(long, value_name = "M", required = true)]
    pub pin_b: Option<u8>,
    /// How many toggles.
    #[arg(long, value_name = "K", default_value_t = 20)]
    pub count: u64,
    /// Milliseconds between two toggles.
    #[arg(long, value_name = "T", default_value_t = 200)]
    pub period_ms: u64,
}

/// The options of `tick-bench` (`bench::Opts` is built from them).
#[derive(Args, Debug)]
pub struct BenchArgs {
    /// Profiles to run, comma separated, or `all` (a, b, c, d; default). `s` is the sweep.
    #[arg(long, value_name = "a|b|c|d|s|all", value_parser = parse_profiles)]
    pub profile: Option<Profiles>,
    /// Streaming time per profile (0 to 3600; default 20).
    #[arg(long, value_name = "N", value_parser = parse_seconds)]
    pub seconds: Option<f64>,
    /// Printer config for the recorded profiles (b, d, all). Default:
    /// $KISEKI_CONFIG, then $XDG_CONFIG_HOME/kiseki/printer.kdl.
    #[arg(long, value_name = "FILE", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub config: Option<String>,
    /// G-code for the recorded profiles (b, d, all).
    #[arg(long, value_name = "FILE")]
    pub gcode: Option<String>,
    /// Board file directory for the config (repeatable).
    #[arg(long, value_name = "DIR")]
    pub board_dir: Vec<PathBuf>,
    /// Include directory for the config (repeatable).
    #[arg(long, value_name = "DIR")]
    pub include_dir: Vec<PathBuf>,
    /// The motor for profiles a and d.
    #[arg(long, value_name = "M")]
    pub motor: Option<u8>,
    /// Send a whole addressable LED frame this often while streaming (1 to 10000 ms).
    #[arg(long, value_name = "MS", value_parser = clap::value_parser!(u64).range(1..=10_000))]
    pub leds: Option<u64>,
    /// Profile c at this many steps per tick instead of the device's limit (1 to the limit).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..))]
    pub steps: Option<u8>,
    /// First step count of the sweep, in every series run (default 1).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..))]
    pub from: Option<u8>,
    /// A sweep series to run (repeatable; default all): steady1 .. steady4, rev4.
    #[arg(long, value_name = "NAME", value_parser = parse_series)]
    pub series: Vec<String>,
    /// Run the chosen profiles this many times in a row (1 to 100).
    #[arg(long, value_name = "K", value_parser = clap::value_parser!(u32).range(1..=100))]
    pub repeat: Option<u32>,
}

/// The profiles of `--profile` (a newtype: clap would read a `Vec` as several values).
#[derive(Clone, Debug, PartialEq)]
pub struct Profiles(pub Vec<char>);

fn parse_profiles(s: &str) -> Result<Profiles, String> {
    if s == "all" {
        return Ok(Profiles(vec!['a', 'b', 'c', 'd']));
    }
    s.split(',')
        .map(|p| match p {
            "a" | "b" | "c" | "d" | "s" => Ok(p.chars().next().unwrap_or('a')),
            _ => Err(format!("unknown profile `{p}` (a, b, c, d, s or all)")),
        })
        .collect::<Result<_, _>>()
        .map(Profiles)
}

fn parse_seconds(s: &str) -> Result<f64, String> {
    s.parse()
        .ok()
        .filter(|s: &f64| s.is_finite() && *s > 0.0 && *s <= 3600.0)
        .ok_or_else(|| "0 < N <= 3600".into())
}

fn parse_series(s: &str) -> Result<String, String> {
    if crate::bench::SERIES_NAMES.contains(&s) {
        Ok(s.to_string())
    } else {
        Err(format!(
            "unknown series `{s}` (one of {})",
            crate::bench::SERIES_NAMES.join(", ")
        ))
    }
}

/// The words the standalone commands are named by (no transport).
pub fn standalone_word(c: &Cmd) -> Option<&'static str> {
    match c {
        Cmd::Devices(_) => Some("devices"),
        Cmd::Board(_) => Some("board"),
        Cmd::Home(_) => Some("home"),
        Cmd::HomeSim { .. } => Some("home-sim"),
        Cmd::SyncToggle(_) => Some("sync-toggle"),
        _ => None,
    }
}

/// The transport options each standalone command refuses (its help does not
/// list them): `(command, hidden options)`; the rest of the transport it
/// takes. `schema_dir` is read by `call` only.
const HIDDEN_ON_STANDALONE: [(&str, &[&str]); 5] = [
    ("board", &ALL_TRANSPORT),
    ("home-sim", &ALL_TRANSPORT),
    (
        "devices",
        &["serial", "baud", "uart_quiet", "sim", "id", "schema_dir"],
    ),
    (
        "home",
        &[
            "serial",
            "baud",
            "uart_quiet",
            "can",
            "sim",
            "id",
            "schema_dir",
        ],
    ),
    (
        "sync-toggle",
        &[
            "serial",
            "baud",
            "uart_quiet",
            "can",
            "sim",
            "id",
            "schema_dir",
        ],
    ),
];

const ALL_TRANSPORT: [&str; 10] = [
    "serial",
    "baud",
    "uart_quiet",
    "can",
    "sim",
    "id",
    "force_can_reset",
    "can_fixed_ids",
    "bitrate",
    "schema_dir",
];

/// The clap command, with the transport options a standalone command
/// refuses hidden from its help. A global option is copied into each
/// subcommand when the command is built, unless the subcommand already has
/// an argument of that id: so a hidden copy is added to those.
pub fn command() -> clap::Command {
    use clap::CommandFactory as _;
    let root = Cli::command();
    let globals: Vec<clap::Arg> = root
        .get_arguments()
        .filter(|a| a.is_global_set())
        .cloned()
        .collect();
    let mut c = root;
    for (word, hide) in HIDDEN_ON_STANDALONE {
        c = c.mut_subcommand(word, |s| {
            let nested: Vec<String> = s.get_subcommands().map(|n| n.get_name().into()).collect();
            let mut s = hide_args(s, &globals, hide);
            for n in nested {
                s = s.mut_subcommand(n, |n| hide_args(n, &globals, hide));
            }
            s
        });
    }
    c
}

fn hide_args(mut s: clap::Command, globals: &[clap::Arg], hide: &[&str]) -> clap::Command {
    for a in globals
        .iter()
        .filter(|a| hide.contains(&a.get_id().as_str()))
    {
        s = s.arg(a.clone().hide(true));
    }
    s
}

/// Parse the process's arguments; a usage error exits 2 (help and version 0).
pub fn parse() -> Cli {
    use clap::FromArgMatches as _;
    let mut c = command();
    let m = c.get_matches_mut();
    match Cli::from_arg_matches(&m) {
        Ok(cli) => cli,
        Err(e) => e.format(&mut c).exit(),
    }
}

impl Cli {
    /// [`Cli::check`] as a clap usage error (exit 2).
    pub fn check_or_exit(&self) {
        if let Err(m) = self.check() {
            command()
                .error(clap::error::ErrorKind::ArgumentConflict, m)
                .exit();
        }
    }

    /// The refusals that need the whole line (a transport with a
    /// standalone command, `--sim` with a real transport or a CAN option,
    /// no transport). Messages as before the move to clap.
    pub fn check(&self) -> Result<(), String> {
        let t = &self.transport;
        if t.sim_bench {
            return Err(
                "--sim-bench was removed: use --sim (the bench device for `tick-bench`)".into(),
            );
        }
        if let Some(w) = self.cmd.as_ref().and_then(standalone_word) {
            // `devices` takes --can and --bitrate, `home` and `sync-toggle`
            // the CAN flags; nothing takes the rest.
            let allowed_can = matches!(self.cmd, Some(Cmd::Devices(_)));
            let allowed_flags = matches!(
                self.cmd,
                Some(Cmd::Home(_) | Cmd::SyncToggle(_) | Cmd::Devices(_))
            );
            let bad = t.serial.is_some()
                || t.baud.is_some()
                || t.uart_quiet.is_some()
                || t.sim
                || t.id.is_some()
                || (!t.can.is_empty() && !allowed_can)
                || ((t.force_can_reset || t.can_fixed_ids) && !allowed_flags)
                || (t.bitrate.is_some() && !allowed_flags);
            if bad {
                return Err(format!(
                    "`{w}` takes its own options and no transport: give it first, \
                     as `ks-device {w} ...` (see `ks-device {w} --help`)"
                ));
            }
            return Ok(());
        }
        if t.can.len() > 1 {
            return Err("give --can once: only `devices` takes several interfaces".into());
        }
        if (t.baud.is_some() || t.uart_quiet.is_some()) && t.serial.is_none() {
            return Err("--baud and --uart-quiet belong to --serial PATH (a UART device)".into());
        }
        if t.baud == Some(0) || t.baud == Some(1200) {
            return Err("--baud: 0 and 1200 are refused (1200 is the USB bootloader touch)".into());
        }
        if t.uart_quiet.is_some() && t.baud.is_none() {
            return Err("--uart-quiet needs --baud N (it is for a UART device)".into());
        }
        if t.uart_quiet
            .is_some_and(|q| !q.is_finite() || !(0.0..=3600.0).contains(&q))
        {
            return Err("--uart-quiet: 0 to 3600 seconds".into());
        }
        if t.sim && (t.serial.is_some() || !t.can.is_empty()) {
            return Err(
                "--sim starts a simulated device in-process: not with --serial or --can".into(),
            );
        }
        if t.sim {
            let can_only = if t.force_can_reset {
                Some("--force-can-reset")
            } else if t.can_fixed_ids {
                Some("--can-fixed-ids")
            } else if t.bitrate.is_some() {
                Some("--bitrate")
            } else if t.id.is_some() {
                Some("--id")
            } else {
                None
            };
            if let Some(o) = can_only {
                return Err(format!("{o} is a CAN option: not with --sim"));
            }
        }
        if t.id.is_some() && t.can.is_empty() {
            return Err("--id needs --can IFNAME".into());
        }
        if t.serial.is_some() && !t.can.is_empty() {
            return Err("give one transport: --serial or --can".into());
        }
        if !t.sim && t.serial.is_none() && t.can.is_empty() {
            return Err(
                "no device given: use --serial PATH, --can IFNAME or --sim (a simulated \
                 device in-process; see `ks-device --help`)"
                    .into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(words: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("ks-device").chain(words.iter().copied()))
    }

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
        command().debug_assert();
    }

    fn help_of(path: &[&str]) -> String {
        let mut c = command();
        c.build();
        let mut c = &mut c;
        for p in path {
            c = c.find_subcommand_mut(p).unwrap();
        }
        c.render_help().to_string()
    }

    /// `--baud` and `--uart-quiet`: accepted with `--serial`, refused elsewhere.
    #[test]
    fn baud_options() {
        let ok = |w: &[&str]| parse(w).unwrap().check();
        let t = parse(&["--serial", "/dev/ttyS1", "--baud", "250000", "bootloader"]).unwrap();
        assert_eq!(t.transport.baud, Some(250_000));
        assert!(t.check().is_ok());
        assert!(
            ok(&[
                "--serial",
                "x",
                "--baud",
                "250000",
                "--uart-quiet",
                "0",
                "clock"
            ])
            .is_ok()
        );
        for (w, msg) in [
            (
                &["--baud", "250000", "--sim", "clock"][..],
                "belong to --serial",
            ),
            (
                &["--can", "can0", "--baud", "250000", "clock"],
                "belong to --serial",
            ),
            (&["--serial", "x", "--baud", "1200", "clock"], "1200"),
            (
                &["--serial", "x", "--uart-quiet", "5", "clock"],
                "needs --baud",
            ),
            (
                &[
                    "--serial",
                    "x",
                    "--baud",
                    "9600",
                    "--uart-quiet",
                    "99999",
                    "clock",
                ],
                "0 to 3600",
            ),
            (
                &["--serial", "x", "--baud", "9600", "home-sim"],
                "no transport",
            ),
        ] {
            let e = parse(w).unwrap().check().unwrap_err();
            assert!(e.contains(msg), "{w:?}: {e}");
        }
    }

    /// The standalone commands' help lists no transport option they refuse.
    #[test]
    fn standalone_help_hides_refused_transport_options() {
        for (path, shown, hidden) in [
            (
                &["board", "check"][..],
                &[][..],
                &["--serial", "--can", "--bitrate"][..],
            ),
            (&["board"], &[], &["--serial", "--sim"]),
            (&["home-sim"], &[], &["--serial", "--can", "--schema-dir"]),
            (
                &["devices"],
                &["--can", "--bitrate"],
                &["--serial", "--sim ", "--id ", "--schema-dir"],
            ),
            (
                &["home"],
                &["--bitrate", "--force-can-reset"],
                &["--serial", "--can ", "--sim ", "--id "],
            ),
            (
                &["sync-toggle"],
                &["--bitrate"],
                &["--serial", "--sim", "--schema-dir"],
            ),
            (
                &["identify"],
                &["--serial", "--sim", "--can", "--schema-dir"],
                &[],
            ),
        ] {
            let h = help_of(path);
            for s in shown {
                assert!(h.contains(s), "{path:?} lacks {s}: {h}");
            }
            // An option is listed on a line that starts with it.
            let listed = |o: &str| {
                h.lines().any(|l| {
                    let l = l.trim_start();
                    let l = l.strip_prefix("-h, ").unwrap_or(l);
                    l.strip_prefix(o.trim())
                        .is_some_and(|r| r.is_empty() || r.starts_with([' ', '=']))
                })
            };
            for s in hidden {
                assert!(!listed(s), "{path:?} lists {s}: {h}");
            }
        }
    }

    #[test]
    fn transport_options_go_before_or_after_the_command() {
        for w in [
            &["--serial", "/dev/x", "clock"][..],
            &["clock", "--serial", "/dev/x"],
        ] {
            let c = parse(w).unwrap();
            assert_eq!(c.transport.serial.as_deref(), Some("/dev/x"), "{w:?}");
            assert!(matches!(c.cmd, Some(Cmd::Clock)));
            c.check().unwrap();
        }
        // No command: identify.
        let c = parse(&["--sim"]).unwrap();
        assert!(c.cmd.is_none());
        c.check().unwrap();
    }

    #[test]
    fn transport_refusals() {
        for (w, want) in [
            (&["clock"][..], "no device given"),
            (
                &["--sim", "--serial", "x", "clock"],
                "not with --serial or --can",
            ),
            (
                &["--sim", "--can", "can0", "clock"],
                "not with --serial or --can",
            ),
            (&["--sim", "--bitrate", "5", "clock"], "CAN option"),
            (&["--sim", "--id", "x", "clock"], "CAN option"),
            (
                &["--can", "can0", "--serial", "x", "clock"],
                "one transport",
            ),
            (&["--serial", "x", "--id", "a", "clock"], "--id needs --can"),
            (
                &["--sim", "--sim-bench", "clock"],
                "--sim-bench was removed",
            ),
            (&["--sim", "devices"], "`devices` takes its own options"),
            (
                &["--serial", "x", "home-sim"],
                "`home-sim` takes its own options",
            ),
            (
                &[
                    "--can",
                    "can0",
                    "home",
                    "--motor-serial",
                    "m",
                    "--motors",
                    "0",
                    "--distance",
                    "-1",
                    "--speed",
                    "1",
                    "--sensor-serial",
                    "s",
                ],
                "`home` takes its own options",
            ),
        ] {
            let e = parse(w).unwrap().check().unwrap_err();
            assert!(e.contains(want), "{w:?}: {e}");
        }
        // The standalone commands take no transport but their own options.
        parse(&[
            "devices",
            "--can",
            "can0",
            "--can",
            "can1",
            "--bitrate",
            "500000",
        ])
        .unwrap()
        .check()
        .unwrap();
        parse(&["home-sim", "2.5"]).unwrap().check().unwrap();
        assert!(parse(&["--sim", "stream"]).is_err());
        assert!(parse(&["--sim", "bench", "stream"]).is_err());
    }

    #[test]
    fn commands_parse_their_arguments() {
        let Some(Cmd::Move {
            motor,
            usteps,
            seconds,
            poll_driver,
        }) = parse(&["--sim", "move", "1", "-3200", "2", "--poll-driver", "0"])
            .unwrap()
            .cmd
        else {
            panic!()
        };
        assert_eq!(
            (motor, usteps, seconds, poll_driver),
            (1, -3200.0, 2.0, Some(0))
        );
        assert!(matches!(
            parse(&["--sim", "host-timeout", "off"]).unwrap().cmd,
            Some(Cmd::HostTimeout {
                value: Some(HostTimeoutArg::Off)
            })
        ));
        assert!(parse(&["--sim", "host-timeout", "x"]).is_err());
        assert!(parse(&["--sim", "host-timeout", "-1"]).is_err());
        let Some(Cmd::Pwm { duty, .. }) = parse(&["--sim", "pwm", "0", "10%"]).unwrap().cmd else {
            panic!()
        };
        assert_eq!(duty, 6_554);
        assert!(parse(&["--sim", "pwm", "0", "1.5"]).is_err());
        let Some(Cmd::Driver(DriverCmd::Write { reg, value, .. })) =
            parse(&["--sim", "driver", "write", "0", "gconf", "0x1_0"])
                .unwrap()
                .cmd
        else {
            panic!()
        };
        assert_eq!((reg, value), (0, 16));
        assert!(parse(&["--sim", "driver", "read", "0", "nope"]).is_err());
        assert!(
            parse(&["--sim", "driver", "setup", "0"]).is_err(),
            "--current is required"
        );
        assert!(parse(&["--sim", "driver", "attach", "0", "x", "--y"]).is_ok());
        assert!(parse(&["--sim", "motor", "enable", "0"]).is_ok());
        assert!(parse(&["--sim", "motor", "toggle", "0"]).is_err());
        assert!(parse(&["--sim", "led", "info"]).is_ok());
        assert!(parse(&["--sim", "led"]).is_err());
        assert!(parse(&["--sim", "call", "kiseki/system/info", "{\"a\":1}"]).is_ok());
        assert!(parse(&["board", "check", "f.kdl"]).is_ok());
        assert!(parse(&["board", "check", "--effective", "f.kdl"]).is_ok());
        assert!(parse(&["board"]).is_err());
    }

    #[test]
    fn home_and_sync_toggle_arguments() {
        let Some(Cmd::Home(h)) = parse(&[
            "home",
            "--sensor-can",
            "can0",
            "--motor-serial",
            "m",
            "--motors",
            "0,1",
            "--distance",
            "-1000",
            "--speed",
            "500",
            "--level",
            "0",
            "--rt-priority",
            "50",
        ])
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert_eq!(
            (h.motors, h.distance, h.level, h.rt_priority),
            (vec![0, 1], Some(-1000.0), Level::Low, Some(50))
        );
        assert!(parse(&["home", "--motor-serial", "m"]).is_err());
        assert!(parse(&["home", "--rt-priority", "0"]).is_err());
        assert!(
            parse(&[
                "sync-toggle",
                "--a-serial",
                "a",
                "--b-serial",
                "b",
                "--pin-a",
                "1",
                "--pin-b",
                "2"
            ])
            .is_ok()
        );
        assert!(parse(&["sync-toggle", "--a-serial", "a"]).is_err());
        assert!(
            parse(&["devices", "--force"]).is_err(),
            "--force needs --reset"
        );
    }

    #[test]
    fn tick_bench_options() {
        let Some(Cmd::TickBench(b)) = parse(&[
            "--sim",
            "tick-bench",
            "--profile",
            "a,c",
            "--series",
            "rev4",
            "--leds",
            "5",
        ])
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert_eq!(
            (b.profile, b.series, b.leds),
            (
                Some(Profiles(vec!['a', 'c'])),
                vec!["rev4".to_string()],
                Some(5)
            )
        );
        for bad in [
            &["--profile", "z"][..],
            &["--seconds", "0"],
            &["--seconds", "4000"],
            &["--repeat", "0"],
            &["--repeat", "101"],
            &["--leds", "0"],
            &["--steps", "0"],
            &["--series", "steady9"],
        ] {
            let w: Vec<&str> = ["--sim", "tick-bench"].iter().chain(bad).copied().collect();
            assert!(parse(&w).is_err(), "{bad:?}");
        }
    }
}
