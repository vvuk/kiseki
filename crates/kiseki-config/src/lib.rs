// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer configuration loader (`docs/config.md`).
//!
//! A printer config is a KDL v2 file with a closed vocabulary (format 1):
//! `machine` (machine-level settings), `device` (a board instance and its
//! link), `stepper` (a freely named motor, its mechanics and driver
//! settings), `kinematics` (limits and which steppers drive which role),
//! `axis` (limits, the endstop input with its pull, and homing). Files are
//! layered with `include` by the same rule as board files: each file read
//! and checked alone, the KDL trees merged (`remove` at any depth), then
//! the merged document parsed once (`kiseki_kdl::merge_layer`,
//! `docs/config.md` "Includes"). [`PrinterConfig::load`] parses, resolves includes, loads
//! the board files the devices name, checks every reference against them
//! and returns the typed config, or every problem found with file, line,
//! column and a hint.
//!
//! ```no_run
//! let cfg = kiseki_config::PrinterConfig::load("configs/printers/ender3-skr-mini-test-fixture.kdl", &Default::default())?;
//! println!("{}", cfg.summary());
//! # Ok::<(), kiseki_config::Error>(())
//! ```
#![forbid(unsafe_code)]

pub mod accelerometer;
pub mod bed_bounds;
pub mod capabilities;
pub mod data_dir;
pub use data_dir::data_dir;
pub mod eddy_probe;
pub mod eddy_tap;
pub mod exclude_object;
pub mod firmware_options;
pub mod gantry_level;
pub mod gcode_offset;
pub(crate) mod i2c_bus;
pub mod rtd;
pub(crate) mod spi_bus;
pub use i2c_bus::I2cBus as I2cBusConfig;
pub use rtd::RtdConfig;
pub use spi_bus::SpiBusConfig;
pub mod kinematics;
pub mod load_cell;
pub mod lookup;
pub mod macros;
pub mod mesh;
pub mod motor_group;
pub mod neopixel;
mod parse;
pub mod plugin;
pub use motor_group::MotorGroupConfig;
pub use parse::DEVICE_CHILD_NAMES;
pub mod overlay;
pub mod probing;
pub mod saved_data;
pub mod search;
mod stall;
pub mod stepper_mirror;
pub mod thermal;
pub mod ztilt;

/// The printer config's schema files (`schema/*.schema.kdl`, by topic),
/// name and text: the
/// vocabulary as data for the Setup editor (`kiseki_kdl::schema`), held
/// against the parser by the tests in `schema_tests`.
pub const SCHEMA: &[(&str, &str)] = &[
    (
        "printer.schema.kdl",
        include_str!("../schema/printer.schema.kdl"),
    ),
    (
        "printer-thermal.schema.kdl",
        include_str!("../schema/printer-thermal.schema.kdl"),
    ),
    (
        "printer-probing.schema.kdl",
        include_str!("../schema/printer-probing.schema.kdl"),
    ),
    (
        "printer-extras.schema.kdl",
        include_str!("../schema/printer-extras.schema.kdl"),
    ),
];
#[cfg(test)]
mod schema_tests;
use stall::resolve_stall;
pub use stall::{STALL_ENABLE_FRACTION, STALL_MIN_RPS, StallConfig};
pub use thermal::{
    ControlConfig, CoolFan, FanConfig, HeaterConfig, HeaterKind, LedConfig, MotorFan,
    RunawayConfig, SensorConfig, ThermalRef,
};

pub use kiseki_board::model::Bootloader;
pub use kiseki_kdl::effective::quoted;
pub use kiseki_kdl::{Diagnostic, Error, Origin};

pub use kiseki_board::model::Pull;
use kiseki_board::model::{DriverKind, LinkKind as BoardLinkKind, ResourceKind};
use kiseki_board::{Board, DeviceChoices};
use kiseki_kdl::Ctx;
use parse::{Item, Top};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ------------------------------------------------------------------ raw (pre-validation)

/// `<device>:<resource>` as written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ref {
    pub device: String,
    pub resource: String,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawLink {
    pub name: String,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub id: Option<String>,
    pub id_suffix: Option<String>,
    pub bitrate: Option<u32>,
    pub baud: Option<u32>,
    pub sim: bool,
    pub previous_id: Option<String>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawDevice {
    pub name: String,
    pub board: (String, Origin),
    pub link: Option<RawLink>,
    pub jumpers: Vec<(String, bool, Origin)>,
    pub bootloader: Option<Bootloader>,
    pub flash_kib: Option<u32>,
    pub host_loss_timeout: Option<HostLossTimeout>,
    pub heat_without_watchdog: bool,
    pub merge_tolerance: Option<f64>,
    pub max_clock_uncertainty_us: Option<u32>,
    pub firmware: FirmwareConfig,
    pub bridge: Option<RawBridge>,
}

/// `bridge "<board link>" interface="<if>"` of a device.
#[derive(Clone, Debug)]
pub(crate) struct RawBridge {
    pub link: String,
    pub interface: String,
    pub origin: Origin,
}

/// `machine { ... }`: machine-level settings.
#[derive(Clone, Debug, Default)]
pub(crate) struct RawMachine {
    /// `Some(None)` = "off".
    pub faulted_release: Option<Option<std::time::Duration>>,
    /// `Some(None)` = "off".
    pub idle_timeout: Option<Option<std::time::Duration>>,
    pub realtime: Option<bool>,
    /// `Some(None)` = `#false` (passwords off).
    pub password: Option<Option<Password>>,
}

#[derive(Clone, Debug)]
pub(crate) struct RawEndstop {
    pub input: Ref,
    pub active_high: bool,
    pub pull: Option<Pull>,
    pub min_duration_us: f64,
}

/// `emergency-stop "<name>" input="<device>:<input>" trigger=... pull=...`.
#[derive(Clone, Debug)]
pub(crate) struct RawEmergencyStop {
    pub name: String,
    pub input: RawEndstop,
}

#[derive(Clone, Debug)]
pub(crate) struct RawStepper {
    pub name: String,
    pub motor: Option<Ref>,
    pub rotation_distance: Option<f64>,
    pub full_steps: u32,
    pub microsteps: u16,
    pub invert: bool,
    pub run_current: Option<f64>,
    pub hold_fraction: f64,
    pub max_current: Option<f64>,
    pub chopper: Chopper,
    pub interpolate: bool,
    pub max_accel: Option<f64>,
    pub module: Option<DriverModule>,
    /// `driver ... bus="<printer spi-bus>"` and where it is written.
    pub spi_bus: Option<(String, Origin)>,
    /// Child node names as written (to tell an explicit default from none).
    pub written: Vec<String>,
    pub origin: Origin,
    /// Where each value was written (checks after the parse report there).
    pub spots: kiseki_kdl::Spots,
}

#[derive(Clone, Debug)]
pub(crate) struct RawKinematics {
    pub kind: KinematicsKind,
    pub max_velocity: Option<f64>,
    pub max_accel: Option<f64>,
    pub square_corner_velocity: Option<f64>,
    pub roles: Vec<RawRole>,
    /// Where the kind (`"corexy"`) was written: a later layer may change it.
    pub kind_origin: Origin,
    /// Where each value was written (a role taken out by `remove`: there).
    pub spots: kiseki_kdl::Spots,
}

/// `toolhead "<name>" [tool=<n>] { ... }` as written.
#[derive(Clone, Debug)]
pub(crate) struct RawToolhead {
    pub name: String,
    /// `tool=` and where it was written.
    pub tool: Option<(u8, Origin)>,
    /// `heater "<heater>"`.
    pub heater: Option<(String, Origin)>,
    /// `part-fan "<fan>"`.
    pub part_fan: Option<(String, Origin)>,
    pub extruder: Option<RawExtruder>,
    pub origin: Origin,
}

/// `extruder { ... }` in a toolhead, as written.
#[derive(Clone, Debug, Default)]
pub(crate) struct RawExtruder {
    pub origin: Option<Origin>,
    /// `stepper "<s>" ...`: the steppers that drive the filament.
    pub steppers: Vec<(String, Origin)>,
    /// `false` with `group=#false` on the `stepper` line.
    pub group: bool,
    /// Where the `stepper` line was written.
    pub stepper_origin: Option<Origin>,
    /// Where each value was written, `retraction`'s included.
    pub spots: kiseki_kdl::Spots,
    pub max_velocity: Option<f64>,
    pub max_accel: Option<f64>,
    pub max_only_velocity: Option<f64>,
    pub max_only_accel: Option<f64>,
    pub e_jump: Option<f64>,
    pub pressure_advance: Option<f64>,
    pub pressure_advance_smooth_time: Option<f64>,
    pub filament_diameter: Option<f64>,
    pub nozzle_diameter: Option<f64>,
    pub max_cross_section: Option<f64>,
    pub allow_cold: Option<bool>,
    pub min_extrude_temp: Option<f64>,
    pub retraction: Option<RawRetraction>,
}

/// `retraction { ... }` in a toolhead's `extruder`, as written.
#[derive(Clone, Debug)]
pub(crate) struct RawRetraction {
    pub length: f64,
    pub speed: f64,
    pub unretract_speed: Option<f64>,
    pub unretract_extra_length: f64,
    pub z_hop: f64,
}

/// `x "stepper" ...` in `kinematics`, or a toolhead extruder's
/// `stepper` line (role `e`).
#[derive(Clone, Debug)]
pub(crate) struct RawRole {
    pub role: String,
    /// A toolhead extruder's line: the toolhead's index among the raw
    /// toolheads, in declaration order (`None`: a kinematics role).
    pub toolhead: Option<usize>,
    /// What it is in messages: ``kinematics role `x` `` or
    /// ``toolhead "t0" extruder`` (in backticks).
    pub label: String,
    pub steppers: Vec<(String, Origin)>,
    /// `false` with `group=#false`: a role of several steppers runs them
    /// as independent motors, not as a motor group.
    pub group: bool,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawHoming {
    pub direction: Option<Direction>,
    pub position: Option<f64>,
    pub speed: Option<f64>,
    pub second_speed: Option<f64>,
    pub second_approach: Option<bool>,
    pub retract: Option<f64>,
    pub accel: Option<f64>,
    pub xy: Option<(f64, f64)>,
    pub xy_speed: Option<f64>,
    pub random_distance: Option<f64>,
    pub hop: Option<f64>,
}

/// `endstop stall="<stepper>" threshold=N [current=A]` as written.
#[derive(Clone, Debug)]
pub(crate) struct RawStall {
    pub stepper: String,
    pub threshold: u8,
    pub current: Option<f64>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawAxis {
    pub name: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub max_velocity: Option<f64>,
    pub max_accel: Option<f64>,
    pub endstop: Option<RawEndstop>,
    /// `endstop eddy-probe="<name>"`.
    pub eddy_probe: Option<(String, Origin)>,
    /// `endstop load-cell="<name>"`.
    pub load_cell: Option<(String, Origin)>,
    /// `endstop stall="<stepper>" threshold=N`.
    pub stall: Option<RawStall>,
    pub homing: Option<RawHoming>,
    /// `probe-offset x= y=` (Z).
    pub probe_offset: Option<(f64, f64, Origin)>,
    /// `input-shaper "<type>" frequency= damping=` (X, Y).
    pub input_shaper: Option<(ShaperConfig, Origin)>,
    pub origin: Origin,
    /// Where each value was written, `homing`'s included (`homing/speed`).
    pub spots: kiseki_kdl::Spots,
}

// ------------------------------------------------------------------ resolved model

/// Kinematics kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KinematicsKind {
    /// One motor (or several in parallel) per axis.
    Cartesian,
    /// CoreXY: role `a` moves `x + y`, role `b` moves `x - y` ([`Role`]).
    CoreXy,
    /// The test-only kinematics (`kinematics::testing`): cartesian roles
    /// in config text, any roles when a test installs it. Never in a
    /// normal build.
    #[cfg(any(test, feature = "test-kinematics"))]
    Test(kinematics::testing::TestPreset),
}

/// What a stepper drives, as mapped in the `kinematics` node.
///
/// Cartesian: `x`, `y`, `z` move their axis. CoreXY: `a` and `b` are the
/// two belt motors, `z` the Z motors. Sign convention (PROPOSED): with
/// motor travel in mm of belt, `a = x + y` and `b = x - y`. So a move of
/// the head toward +X turns A and B both forward by the same amount; a
/// move toward +Y turns A forward and B backward; a pure A move takes the
/// head diagonally toward +X+Y, a pure B move toward +X-Y. "Forward" is
/// the motor's positive direction after `invert-direction`. A machine that
/// does the mirror image swaps the two names, or inverts one motor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// Cartesian X.
    X,
    /// Cartesian Y.
    Y,
    /// Z (both kinematics).
    Z,
    /// CoreXY belt motor A (`x + y`).
    A,
    /// CoreXY belt motor B (`x - y`).
    B,
}

impl Role {
    /// Lowercase name as written in `kinematics`.
    pub fn name(self) -> &'static str {
        match self {
            Role::X => "x",
            Role::Y => "y",
            Role::Z => "z",
            Role::A => "a",
            Role::B => "b",
        }
    }

    /// The roles a kinematics has, all required.
    pub fn of(kind: KinematicsKind) -> &'static [Role] {
        match kind {
            KinematicsKind::Cartesian => &[Role::X, Role::Y, Role::Z],
            KinematicsKind::CoreXy => &[Role::A, Role::B, Role::Z],
            #[cfg(any(test, feature = "test-kinematics"))]
            KinematicsKind::Test(_) => &[Role::X, Role::Y, Role::Z],
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a stepper drives: a kinematics role, or the filament of a
/// toolhead's extruder (its `stepper` line there; never a role in
/// `kinematics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Drives {
    /// A kinematics role (`x "stepper-x"` in `kinematics`).
    Axis(Role),
    /// The extruder of toolhead `toolhead` (an index into
    /// [`PrinterConfig::toolheads`]).
    Extruder {
        /// Index into [`PrinterConfig::toolheads`].
        toolhead: usize,
    },
}

impl Drives {
    /// The kinematics role, `None` for an extruder stepper.
    pub fn role(self) -> Option<Role> {
        match self {
            Drives::Axis(r) => Some(r),
            Drives::Extruder { .. } => None,
        }
    }

    /// The toolhead whose extruder it drives, `None` for a kinematics
    /// role.
    pub fn toolhead(self) -> Option<usize> {
        match self {
            Drives::Axis(_) => None,
            Drives::Extruder { toolhead } => Some(toolhead),
        }
    }

    /// Short name: the role's (`x`, `a`, ...), `e` for an extruder (the
    /// name `ks-printer check` and the motor-group status show).
    pub fn name(self) -> &'static str {
        match self {
            Drives::Axis(r) => r.name(),
            Drives::Extruder { .. } => "e",
        }
    }
}

impl std::fmt::Display for Drives {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Toolhead axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
}

impl Axis {
    /// All axes in order.
    pub const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    /// Index 0..3.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Lowercase name.
    pub fn name(self) -> &'static str {
        match self {
            Axis::X => "x",
            Axis::Y => "y",
            Axis::Z => "z",
        }
    }

    /// From `x`, `y`, `z` (either case).
    pub fn parse(s: &str) -> Option<Axis> {
        match s {
            "x" | "X" => Some(Axis::X),
            "y" | "Y" => Some(Axis::Y),
            "z" | "Z" => Some(Axis::Z),
            _ => None,
        }
    }
}

impl std::fmt::Display for Axis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name().to_uppercase())
    }
}

/// Which end of an axis the endstop is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Homing moves toward `position-min`.
    Min,
    /// Homing moves toward `position-max`.
    Max,
}

/// TMC chopper mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chopper {
    /// StealthChop (quiet).
    StealthChop,
    /// SpreadCycle.
    SpreadCycle,
}

/// Default CAN bit rate (PROPOSED): 1 Mbit/s.
pub const DEFAULT_CAN_BITRATE: u32 = 1_000_000;

/// Default `max-clock-uncertainty-us` of a device, microseconds (user
/// decision 2026-12-02: 350, raised from 250 after the BTT Eddy USB's
/// model measured 190 to 390 us on hardware).
pub const CLOCK_UNCERTAINTY_DEFAULT_US: u32 = 350;
/// Smallest `max-clock-uncertainty-us`.
pub const CLOCK_UNCERTAINTY_MIN_US: u32 = 50;
/// Largest `max-clock-uncertainty-us`.
pub const CLOCK_UNCERTAINTY_MAX_US: u32 = 5000;

/// Default `merge-tolerance` of a device on a CAN link, microsteps
/// (user decision 2026-11-27).
pub const MERGE_TOLERANCE_CAN: f64 = 0.25;

/// Default `merge-tolerance` of a device on USB or UART, microsteps
/// (PROPOSED 2026-11-27: 1.25 µm at 80 µsteps/mm).
pub const MERGE_TOLERANCE_OTHER: f64 = 0.1;

/// Lowest `baud=` of a UART link: the largest request and its reply fit a
/// quarter of the request timeout on the wire.
pub const UART_BAUD_MIN: u32 = kiseki_board::build_options::UART_BAUD_MIN;
/// Highest `baud=` of a UART link (the firmware checks the rate against
/// its USART clock on top).
pub const UART_BAUD_MAX: u32 = kiseki_board::build_options::UART_BAUD_MAX;

/// How the host reaches a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A serial port (USB CDC-ACM or UART), stream framing.
    Serial {
        /// Device path (`/dev/serial/by-id/...`).
        path: String,
    },
    /// A Kiseki USB device found by its device id (its USB serial number)
    /// under `/dev/serial/by-id`.
    UsbId {
        /// Device id.
        id: String,
    },
    /// SocketCAN; the node id is assigned at every host start by
    /// discovery (`kiseki_host::can_discovery`).
    Can {
        /// Interface (`can0`).
        interface: String,
        /// Device id.
        id: String,
        /// Bus bit rate the host assumes for discovery timeouts (`bitrate=`,
        /// default 1 Mbit/s). The interface's own bit rate is set by the OS
        /// (`ip link set can0 type can bitrate 1000000`).
        bitrate: u32,
    },
    /// A process on this host, started by the daemon (`kiseki-linux`): a
    /// board that is the Linux host itself (`mcu "linux"`).
    Process,
    /// A simulated device (`sim=#true`, or every device with `--sim`).
    Sim,
}

impl DeviceConfig {
    /// Whether the device runs a firmware image that is built and flashed:
    /// not a simulated one, and not a process of this host.
    pub fn has_image(&self) -> bool {
        !self.board.info.simulated
            && !matches!(self.link.transport, Transport::Sim | Transport::Process)
            && !self.board.mcu.is_linux()
    }
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Transport::Serial { path } => write!(f, "serial {path}"),
            Transport::UsbId { id } => write!(f, "USB device `{id}`"),
            Transport::Can { interface, id, .. } => write!(f, "CAN {interface} device `{id}`"),
            Transport::Process => f.write_str("a process on this host"),
            Transport::Sim => f.write_str("simulated"),
        }
    }
}

/// Largest RMS current a TMC2209 drives with sense resistor `sense_ohm`:
/// full scale (CS 31, vsense 0, VFS 0.325 V) over (R_sense + 0.02 Ohm),
/// divided by sqrt 2 (datasheet Rev. 1.08 section 9, p. 53; VSRTL p. 78;
/// see docs/tmc2209.md). 1.77 A for 0.11 Ohm.
pub fn tmc2209_max_current(sense_ohm: f64) -> f64 {
    0.325 / (sense_ohm + 0.020) / std::f64::consts::SQRT_2
}

/// Largest RMS current a TMC5160 drives with sense resistor `sense_ohm`:
/// GLOBALSCALER full scale, CS 31, V_FS 0.325 V over R_sense, divided by
/// sqrt 2 (TMC5160A datasheet Rev. 1.17 section 9, p. 74; VSRT p. 123).
/// 3.06 A for 0.075 Ohm (the table on p. 74: 3.1 A).
pub fn tmc5160_max_current(sense_ohm: f64) -> f64 {
    0.325 / sense_ohm / std::f64::consts::SQRT_2
}

/// Largest RMS current of `kind` with sense resistor `sense_ohm`.
pub fn driver_max_current(kind: ModuleKind, sense_ohm: f64) -> f64 {
    match kind {
        ModuleKind::Tmc5160 => tmc5160_max_current(sense_ohm),
        _ => tmc2209_max_current(sense_ohm),
    }
}

impl ModuleKind {
    /// Chip name for messages.
    pub fn chip(self) -> &'static str {
        match self {
            ModuleKind::Tmc2209 => "TMC2209",
            ModuleKind::Tmc5160 => "TMC5160",
            ModuleKind::Plain => "plain module",
        }
    }
}

/// The link a device instance uses.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkConfig {
    /// Board link name (`"usb"`, `"can"`, ...).
    pub name: String,
    /// Physical layer from the board file.
    pub kind: LinkClass,
    /// How the host reaches it.
    pub transport: Transport,
    /// Device id the device must report (`id=`): always set for CAN and
    /// USB-by-id, optional with `path=` and for simulated devices.
    pub device_id: Option<String>,
    /// `id-suffix="chip"`: `device_id` is `<prefix>-xxxx` and the image is
    /// built with the prefix and the chip suffix (`xxxx`: the first 4 hex
    /// digits of the board's Katapult CAN UUID), so identical boards share
    /// one image (user decision 2026-12-05).
    pub chip_suffix: bool,
    /// `previous-id=`: the id the board had before it was renamed. Never part
    /// of an image and never connected to: the host only warns when a device
    /// is found under it and not under `device_id` (user decision
    /// 2026-12-01).
    pub previous_id: Option<String>,
    /// The `link` node.
    pub origin: Origin,
}

/// A firmware build option written in the config, with where it was written.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting<T> {
    /// The value.
    pub value: T,
    /// The node it came from.
    pub origin: Origin,
}

/// `device { firmware { ... } }`: properties of the firmware image built for
/// this device. Every key is
/// optional; the host ignores them at run time (`cargo fw` reads them).
/// Syntax is checked here; what depends on the board (pins, motor names, the
/// chip family) is checked by `cargo fw` with the firmware build
/// script's own functions.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FirmwareConfig {
    /// `watchdog #true|#false`: the independent watchdog.
    pub watchdog: Option<Setting<bool>>,
    /// `tick-in-ram #true|#false`: the motion tick code in RAM.
    pub tick_in_ram: Option<Setting<bool>>,
    /// `step-output "burst"|"precise-dma"|"precise-ring"|"precise-pio"`
    /// (precise-ring is EXPERIMENTAL: every STM32 family;
    /// precise-dma STM32H7 only; precise-pio RP2040 only, a board of at
    /// most four steppers with active-high STEP pins). The removed
    /// `"precise-interrupt"` is refused.
    pub step_output: Option<Setting<String>>,
    /// `step-edges "rising"|"both"`: which STEP edges step the motor
    /// (burst and precise-dma; "both" needs a TMC2209 or TMC5160 register bus on every
    /// driven motor).
    pub step_edges: Option<Setting<String>>,
    /// `status-pin "<pin>"`: the status LED pin.
    pub status_pin: Option<Setting<String>>,
    /// `spare-pins "<pin>" ...`: header pins as host toggle pins.
    pub spare_pins: Option<Setting<Vec<String>>>,
    /// `unused-motors "<stepper>" ...`: steppers kept inert.
    pub unused_motors: Option<Setting<Vec<String>>>,
    /// `socket-modules "<motor>=<kind>[@<address>]" ...`: the register-bus
    /// modules in the board's sockets, board mode of `cargo fw` only
    /// (a printer config names them on each stepper's `driver` line; user
    /// decision 2026-12-08).
    pub socket_modules: Option<Setting<Vec<String>>>,
    /// `motor-groups "<motor>+<motor>..." ...`: the motor groups of the
    /// image, one argument per group, board mode of `cargo fw` only (a
    /// printer config's groups are its kinematics roles,
    /// `docs/config.md` "Motor groups").
    pub motor_groups: Option<Setting<Vec<String>>>,
    /// `comm-pin-idle "<socket>=<state>" ...`: the state of the comm pin of
    /// a socket no module uses (`pull-up` default, `pull-down`, `float`,
    /// `untouched`, `low`, `high`).
    pub comm_pin_idle: Option<Setting<Vec<String>>>,
    /// `hardware-pwm #true|#false`: hardware PWM where a PWM output's pin
    /// has a timer channel (`#false`: every PWM output on software PWM).
    pub hardware_pwm: Option<Setting<bool>>,
    /// `log #true|#false`: defmt logging over RTT in the image (default:
    /// off when the writable flash window (chip flash after the bootloader
    /// offset) is 128 KiB or less, on above).
    pub log: Option<Setting<bool>>,
    /// Where the `firmware` node is (`None`: the device has none).
    pub origin: Option<Origin>,
}

impl FirmwareConfig {
    /// `step-edges "both"`: every STEP edge is a step.
    pub fn both_edges(&self) -> bool {
        self.step_edges.as_ref().is_some_and(|s| s.value == "both")
    }
    /// No key is set.
    pub fn is_empty(&self) -> bool {
        self.watchdog.is_none()
            && self.tick_in_ram.is_none()
            && self.step_output.is_none()
            && self.step_edges.is_none()
            && self.status_pin.is_none()
            && self.spare_pins.is_none()
            && self.unused_motors.is_none()
            && self.socket_modules.is_none()
            && self.motor_groups.is_none()
            && self.comm_pin_idle.is_none()
            && self.hardware_pwm.is_none()
            && self.log.is_none()
    }
}

/// Physical layer class of a link (what the device reports at identify).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkClass {
    /// USB.
    Usb,
    /// CAN.
    Can,
    /// UART.
    Uart,
    /// A process on this host.
    Process,
}

/// A device instance: a board plus this printer's choices.
#[derive(Clone, Debug)]
pub struct DeviceConfig {
    /// Device name (`"main"`).
    pub name: String,
    /// The resolved board file.
    pub board: Board,
    /// Where the board file was found.
    pub board_file: PathBuf,
    /// Files with the same board id further down the search list, hidden
    /// by `board_file` (a `--board-dir` copy shadowing the stock board).
    pub shadowed_boards: Vec<PathBuf>,
    /// The board search path the board was found in and its `based-on`
    /// bases were looked up in first (module `search`): `ks-fw` resolves
    /// the board for the firmware build with it.
    pub board_search: Vec<PathBuf>,
    /// `board_file` is in the release package's `configs/boards/` (the
    /// last board directory, [`LoadOptions::package`]).
    pub board_in_package: bool,
    /// Link, bootloader, flash and jumper choices.
    pub choices: DeviceChoices,
    /// The chosen link.
    pub link: LinkConfig,
    /// Host-loss timeout the host sets on the device at bring-up
    /// (`host-loss-timeout`; default 5 s).
    pub host_loss_timeout: HostLossTimeout,
    /// `heat-without-watchdog #true`: the user accepts that this device's
    /// image was built with `heat-without-watchdog` (it heats without
    /// a hardware watchdog). Bring-up refuses such an image unless this is
    /// set (default `false`).
    pub heat_without_watchdog: bool,
    /// Segment merge tolerance of this device's motors, microsteps of error
    /// versus the ideal trajectory (`merge-tolerance`, 0 = exact merging
    /// only). Default [`MERGE_TOLERANCE_CAN`] on CAN links,
    /// [`MERGE_TOLERANCE_OTHER`] otherwise.
    pub merge_tolerance: f64,
    /// Largest clock-model uncertainty, microseconds of host time, with
    /// which this device may take part in a triggered move (homing,
    /// probing) or start a move (`max-clock-uncertainty-us`; default
    /// [`CLOCK_UNCERTAINTY_DEFAULT_US`]). Above it the host re-syncs the
    /// clock, then refuses.
    pub max_clock_uncertainty_us: u32,
    /// CAN bit rate of its link (CAN devices, simulated ones included:
    /// `bitrate=`, default [`DEFAULT_CAN_BITRATE`]); `None` for other links.
    pub can_bitrate: Option<u32>,
    /// Baud rate of its link (UART devices, simulated ones included:
    /// `baud=`, default [`kiseki_board::build_options::UART_BAUD_DEFAULT`]);
    /// `None` for other links. The image is built with it (`uart-baud`)
    /// and the host opens the port at it.
    pub uart_baud: Option<u32>,
    /// The `firmware` node (build options of this device's image).
    pub firmware: FirmwareConfig,
    /// `bridge "can" interface="can0"`: the device's image forwards the
    /// board's CAN link to the host as a USB CAN interface
    ///; `None` for most devices.
    pub bridge: Option<BridgeConfig>,
    /// Where it is defined.
    pub origin: Origin,
}

/// A device's CAN bridge (`bridge "<board link>" interface="<if>"`): its
/// USB device carries a gs_usb CAN interface next to its Kiseki tty. The
/// devices whose `link "can" interface=` is this interface are reached
/// through it; the host brings the bridging device up first and checks
/// that the interface belongs to it (by its USB strings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeConfig {
    /// The board's CAN link that is bridged (`"can"`).
    pub link: String,
    /// The host's network interface of the bridged bus (`"can0"`).
    pub interface: String,
    /// The `bridge` node.
    pub origin: Origin,
}

/// `host-loss-timeout` of a device: after this long without a message
/// from the host the device stops motion and releases its drivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostLossTimeout {
    /// `host-loss-timeout "off"`: never release on host loss.
    Off,
    /// Timeout in milliseconds (1 s to 24 h).
    Millis(u32),
}

impl Default for HostLossTimeout {
    fn default() -> Self {
        Self::Millis(kiseki_proto::HOST_TIMEOUT_DEFAULT_MS)
    }
}

impl std::fmt::Display for HostLossTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => f.write_str("off"),
            Self::Millis(ms) => write!(f, "{} s", f64::from(*ms) / 1000.0),
        }
    }
}

/// A stepper port on a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotorRef {
    /// Device index in [`PrinterConfig::devices`].
    pub device: usize,
    /// Board stepper name (`"X"`).
    pub name: String,
    /// Firmware motor index.
    pub index: u8,
}

/// Driver module kind plugged into a board socket (`driver "<kind>"` on a
/// printer-config stepper).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKind {
    /// A TMC2209 stepstick module, configured over the socket's line.
    Tmc2209,
    /// A TMC5160 module in SPI mode: the socket's line is its chip select
    /// on the board's socket SPI bus (`driver "socket" { spi-bus }`).
    Tmc5160,
    /// A module without a register interface (A4988, DRV8825, or any
    /// module left in STEP/DIR mode): current from its VREF.
    Plain,
}

/// The driver module the printer config puts into a socket.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverModule {
    /// Module kind.
    pub kind: ModuleKind,
    /// The module's sense resistor, ohms (`None` for [`ModuleKind::Plain`]).
    pub sense_ohm: Option<f64>,
    /// UART address (TMC2209: MS1/MS2 of the module, 0 with the socket's
    /// MS jumpers open; default 0, VERIFY on the board).
    pub address: u8,
}

/// Driver settings of one stepper (TMC2209 or TMC5160).
#[derive(Clone, Debug, PartialEq)]
pub struct DriverConfig {
    /// Chip: [`ModuleKind::Tmc2209`] or [`ModuleKind::Tmc5160`] (never
    /// `Plain`).
    pub kind: ModuleKind,
    /// UART address (board file, or the socket module's `address`); 0 for
    /// a TMC5160 (its chip select picks it).
    pub address: u8,
    /// Sense resistor (board file, or the socket module's), ohms.
    pub sense_ohm: f64,
    /// `Some(stepper)`: on that board stepper's dedicated line (or, for a
    /// TMC5160 module, its line as chip select): a module in a socket (the
    /// [`StepperConfig::module`] is then `Some`), or a soldered TMC2209 on
    /// its own `comm-pin` line (address and sense resistor from the
    /// board). Used for error messages only: the image's driver table
    /// holds every driver, set up alike.
    pub socket: Option<String>,
    /// RMS run current, A.
    pub run_current: f64,
    /// Hold current as a fraction of run current.
    pub hold_fraction: f64,
    /// Chopper mode.
    pub chopper: Chopper,
    /// Interpolate to 256 microsteps.
    pub interpolate: bool,
    /// Maximum allowed run current (motor rating), A.
    pub max_current: Option<f64>,
}

/// An endstop (trigger input) of an axis.
#[derive(Clone, Debug, PartialEq)]
pub struct EndstopConfig {
    /// Device index.
    pub device: usize,
    /// The reference as written after `<device>:` (`X-STOP`, `Probe.1`, `@PC14`).
    pub name: String,
    /// Firmware input index (the device's input table).
    pub index: u8,
    /// MCU pull set at bring-up: the config's `pull=`, else the board default.
    pub pull: Pull,
    /// `true` when `pull` comes from the printer config, not the board file.
    pub pull_from_config: bool,
    /// Pull resistor fitted on the board (information).
    pub external_pull: Pull,
    /// Triggered when the line is high (`trigger="high"`).
    pub active_high: bool,
    /// The level must hold this long to count (debounce), µs.
    pub min_duration_us: f64,
}

impl EndstopConfig {
    /// Nothing pulls the line: no resistor on the board and no MCU pull.
    /// An open switch or open-collector probe then floats (reads anything).
    pub fn floating(&self) -> bool {
        self.pull == Pull::None && self.external_pull == Pull::None
    }
}

/// An emergency stop button (`emergency-stop`) on a device's input.
#[derive(Clone, Debug, PartialEq)]
pub struct EmergencyStopConfig {
    /// Its name.
    pub name: String,
    /// The input, pressed at its trigger level.
    pub input: EndstopConfig,
}

/// A stepper motor.
#[derive(Clone, Debug, PartialEq)]
pub struct StepperConfig {
    /// Name (any; `"belt-a"`, `"z-left"`).
    pub name: String,
    /// What it drives: a role mapped in `kinematics`, or a toolhead's
    /// extruder.
    pub drives: Drives,
    /// Motor port.
    pub motor: MotorRef,
    /// mm per motor rotation.
    pub rotation_distance: f64,
    /// Full steps per rotation.
    pub full_steps: u32,
    /// Microsteps per full step.
    pub microsteps: u16,
    /// Host-side direction inversion.
    pub invert: bool,
    /// Acceleration limit of this motor, mm/s^2 of its own travel
    /// (`max-accel`; optional: CoreXY belts see up to √2 x the toolhead's
    /// per-axis accelerations).
    pub max_accel: Option<f64>,
    /// Driver settings, for a driver with a register bus.
    pub driver: Option<DriverConfig>,
    /// Module in the board socket, if the board has a socket and the
    /// config names one (`driver "tmc2209" sense-ohm=`).
    pub module: Option<DriverModule>,
    /// Where it is defined.
    pub origin: Origin,
}

impl StepperConfig {
    /// Microsteps per mm of motor travel.
    pub fn steps_per_mm(&self) -> f64 {
        f64::from(self.full_steps) * f64::from(self.microsteps) / self.rotation_distance
    }
}

/// Homing of one axis.
#[derive(Clone, Debug, PartialEq)]
pub struct HomingConfig {
    /// Toward which end.
    pub direction: Direction,
    /// Axis position when the endstop triggers (default: that end).
    pub position: f64,
    /// The config says `position`; without it a probe's trigger height is
    /// not known yet.
    pub position_set: bool,
    /// First approach speed, mm/s.
    pub speed: f64,
    /// Second (slow) approach speed, mm/s (default speed / 5); `None`
    /// with `second-approach #false`: a single approach, whose trigger
    /// tick is the reference.
    pub second_speed: Option<f64>,
    /// Back-off between approaches and after homing, mm (default 5).
    pub retract: f64,
    /// Acceleration for homing moves, mm/s^2 (default: the axis limit).
    pub accel: f64,
    /// Z only: move X and Y here before homing Z (both must be homed).
    pub xy: Option<(f64, f64)>,
    /// Z with `xy-position`: speed of the move there, mm/s (default: the
    /// slower of X's and Y's homing `speed`); 0 without `xy-position`.
    pub xy_speed: f64,
    /// Z with `xy-position`: acceleration of the move there, mm/s^2 (the
    /// smaller of X's and Y's homing `accel`); 0 without `xy-position`.
    pub xy_accel: f64,
    /// How far from the nozzle's place at `xy` a homing tap, or homing
    /// through a load cell, may touch the bed, mm.
    pub random_distance: f64,
    /// Move the axis by this much, mm (positive toward `position-max`),
    /// before any axis of a homing that includes it moves: clamped to the
    /// limits when the axis is homed, blind when it is not. 0: none.
    /// Without one written: [`default_hop`].
    pub hop: f64,
    /// `hop` is written in the config. A default one lifts an unhomed Z
    /// only to its height above where the first such hop found it.
    pub hop_set: bool,
}

/// The default `hop` of a Z that homes toward `min`, mm.
pub const DEFAULT_Z_HOP: f64 = 5.0;

/// The `hop` of an axis with none written: for a Z that homes toward `min`
/// [`DEFAULT_Z_HOP`], at most half of its `travel`; else 0.
#[must_use]
pub fn default_hop(axis: Axis, direction: Direction, travel: f64) -> f64 {
    if axis == Axis::Z && direction == Direction::Min {
        DEFAULT_Z_HOP.min(travel / 2.0).max(0.0)
    } else {
        0.0
    }
}

/// One toolhead axis.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisConfig {
    /// Which.
    pub axis: Axis,
    /// Lower limit, mm.
    pub min: f64,
    /// Upper limit, mm.
    pub max: f64,
    /// Velocity limit along this axis, mm/s.
    pub max_velocity: f64,
    /// Acceleration limit along this axis, mm/s^2.
    pub max_accel: f64,
    /// The trigger input this axis homes against. One per axis (several Z
    /// motors share it and stop together). Extension points, not built:
    /// per-motor Z endstops (one input per Z stepper, for gantry levelling
    /// at homing) and per-stepper DIAG inputs for sensorless homing.
    pub endstop: Option<EndstopConfig>,
    /// Sensorless homing: `endstop` is then the DIAG input of this
    /// stepper's TMC2209 (`endstop stall="<stepper>" threshold=N`).
    pub stall: Option<StallConfig>,
    /// Homes against the eddy probe of this name instead (`endstop
    /// eddy-probe="eddy"`; Z only, [`PrinterConfig::eddy_probe`]).
    pub eddy_probe: Option<String>,
    /// Homes and probes through the load cell of this name instead
    /// (`endstop load-cell="nozzle"`; Z only, [`PrinterConfig::load_cells`]):
    /// each approach at the load cell's `probe-speed`, the contact fitted
    /// from its force samples (`docs/load-cell.md` "Homing and probing").
    pub load_cell: Option<String>,
    /// Homing.
    pub homing: Option<HomingConfig>,
    /// Z with a switch probe as its endstop: the probe's X/Y offset from
    /// the nozzle (probe minus nozzle), mm (`probe-offset x= y=`). Probing
    /// at a point puts the nozzle at the point minus this.
    pub probe_offset: Option<(f64, f64)>,
    /// Input shaper of this axis (`input-shaper "<type>" frequency=
    /// damping=`; X and Y only). `None`: unshaped.
    pub input_shaper: Option<ShaperConfig>,
}

impl AxisConfig {
    /// The endstop's line floats when its contact is open
    /// ([`EndstopConfig::floating`]). Never for a stall endstop: the
    /// driver's DIAG is a push-pull output and needs no pull.
    pub fn endstop_floating(&self) -> bool {
        self.stall.is_none() && self.endstop.as_ref().is_some_and(EndstopConfig::floating)
    }
}

/// Input shaper type (`docs/host-architecture.md`, "Input shaping and
/// pressure advance").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaperKind {
    /// Zero vibration: two impulses half a damped period apart.
    Zv,
    /// Modified zero vibration: three impulses 3/8 of a damped period
    /// apart.
    Mzv,
    /// Zero vibration and derivative: three impulses half a damped period
    /// apart.
    Zvd,
}

impl ShaperKind {
    /// Every kind with its config / G-code name.
    pub const ALL: [(ShaperKind, &'static str); 3] = [
        (ShaperKind::Zv, "zv"),
        (ShaperKind::Mzv, "mzv"),
        (ShaperKind::Zvd, "zvd"),
    ];

    /// The config / G-code name.
    pub fn name(self) -> &'static str {
        match self {
            ShaperKind::Zv => "zv",
            ShaperKind::Mzv => "mzv",
            ShaperKind::Zvd => "zvd",
        }
    }

    /// From its name (case-insensitive).
    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(s))
            .map(|(k, _)| *k)
    }
}

/// Lowest shaper frequency, Hz (PROPOSED; bounds the shaper's length to
/// 0.2 s without damping, 0.231 s at the largest damping:
/// `1 / (5 √(1 - 0.5²))` for `zvd`).
pub const SHAPER_FREQUENCY_MIN: f64 = 5.0;
/// Highest shaper frequency, Hz (PROPOSED).
pub const SHAPER_FREQUENCY_MAX: f64 = 500.0;
/// Largest shaper damping ratio (PROPOSED).
pub const SHAPER_DAMPING_MAX: f64 = 0.5;
/// Default shaper damping ratio (PROPOSED).
pub const SHAPER_DAMPING_DEFAULT: f64 = 0.1;
/// Largest pressure advance, s (PROPOSED).
pub const PRESSURE_ADVANCE_MAX: f64 = 2.0;
/// Shortest pressure advance smoothing window, s (PROPOSED).
pub const PRESSURE_ADVANCE_SMOOTH_MIN: f64 = 0.005;
/// Longest pressure advance smoothing window, s (PROPOSED).
pub const PRESSURE_ADVANCE_SMOOTH_MAX: f64 = 0.2;
/// Default pressure advance smoothing window, s (PROPOSED).
pub const PRESSURE_ADVANCE_SMOOTH_DEFAULT: f64 = 0.04;

/// One axis' input shaper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaperConfig {
    /// Type.
    pub kind: ShaperKind,
    /// The resonance it cancels, Hz
    /// ([`SHAPER_FREQUENCY_MIN`]..=[`SHAPER_FREQUENCY_MAX`]).
    pub frequency: f64,
    /// Damping ratio of that resonance (0..=[`SHAPER_DAMPING_MAX`],
    /// default [`SHAPER_DAMPING_DEFAULT`]).
    pub damping: f64,
}

impl ShaperConfig {
    /// Range check shared by the config loader and the run-time setter.
    pub fn check(&self) -> Result<(), String> {
        if !(SHAPER_FREQUENCY_MIN..=SHAPER_FREQUENCY_MAX).contains(&self.frequency) {
            return Err(format!(
                "input shaper frequency {} Hz is outside {SHAPER_FREQUENCY_MIN}..={SHAPER_FREQUENCY_MAX}",
                self.frequency
            ));
        }
        if !(0.0..=SHAPER_DAMPING_MAX).contains(&self.damping) {
            return Err(format!(
                "input shaper damping {} is outside 0..={SHAPER_DAMPING_MAX}",
                self.damping
            ));
        }
        Ok(())
    }
}

/// Range check of pressure advance settings (config loader and run-time
/// setter): `advance` s, `smooth` s.
pub fn check_pressure_advance(advance: f64, smooth: f64) -> Result<(), String> {
    if !(0.0..=PRESSURE_ADVANCE_MAX).contains(&advance) {
        return Err(format!(
            "pressure advance {advance} s is outside 0..={PRESSURE_ADVANCE_MAX}"
        ));
    }
    if !(PRESSURE_ADVANCE_SMOOTH_MIN..=PRESSURE_ADVANCE_SMOOTH_MAX).contains(&smooth) {
        return Err(format!(
            "pressure advance smooth time {smooth} s is outside {PRESSURE_ADVANCE_SMOOTH_MIN}..={PRESSURE_ADVANCE_SMOOTH_MAX}"
        ));
    }
    Ok(())
}

/// Kinematics and toolhead limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinematicsConfig {
    /// Kind.
    pub kind: KinematicsKind,
    /// Toolhead velocity limit, mm/s.
    pub max_velocity: f64,
    /// Toolhead acceleration limit, mm/s^2.
    pub max_accel: f64,
    /// Cornering: the speed of a 90° corner at `max_accel`, mm/s
    /// (`square-corner-velocity`, default
    /// [`SQUARE_CORNER_VELOCITY_DEFAULT`]; 0 stops at every corner). The
    /// planner turns it into a junction deviation (`docs/motion.md`).
    pub square_corner_velocity: f64,
}

/// Default `square-corner-velocity`, mm/s (PROPOSED).
pub const SQUARE_CORNER_VELOCITY_DEFAULT: f64 = 5.0;

/// A toolhead (`toolhead "<name>" [tool=<n>] { ... }`): the assembly that
/// lays down filament, put together from parts named elsewhere in the
/// config (`docs/config.md`, "Toolhead").
#[derive(Clone, Debug, PartialEq)]
pub struct ToolheadConfig {
    /// Its name.
    pub name: String,
    /// The tool number G-code selects it by (`tool=`, default 0 with one
    /// toolhead), 0 to 99.
    pub tool: u8,
    /// The heater that melts its filament (`heater`, a key of
    /// [`PrinterConfig::heaters`]; of kind hotend). Required with an
    /// extruder. M104/M109 address it.
    pub heater: Option<String>,
    /// Its part-cooling fan (`part-fan`, a manual fan of
    /// [`PrinterConfig::fans`]): M106/M107 without `P` set it.
    pub part_fan: Option<String>,
    /// Its extruder (`extruder { ... }`), if it has one.
    pub extruder: Option<ExtruderConfig>,
    /// Where it was written.
    pub origin: Origin,
}

/// A toolhead's extruder (`extruder { ... }` in a `toolhead`). Its
/// steppers move a motion axis `e` (filament mm) synchronised with X, Y,
/// Z by the planner.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtruderConfig {
    /// Indices of its steppers in [`PrinterConfig::steppers`] (each
    /// [`Drives::Extruder`] of this toolhead), in the order of its
    /// `stepper` line: one, or the
    /// members of a motor group or of independent motors.
    pub steppers: Vec<usize>,
    /// Filament speed limit during moves with X/Y/Z motion, mm/s (default
    /// 50).
    pub max_velocity: f64,
    /// Filament acceleration limit during moves with X/Y/Z motion, mm/s^2
    /// (default 5000).
    pub max_accel: f64,
    /// Limits of extrude-only moves (retract, unretract, priming), mm/s
    /// and mm/s^2 (default: `max-velocity`, `max-accel`).
    pub max_only_velocity: f64,
    /// See `max_only_velocity`.
    pub max_only_accel: f64,
    /// Largest instantaneous change of filament speed at a junction, mm/s
    /// (default 1).
    pub e_jump: f64,
    /// Pressure advance, s: mm of filament the extruder runs ahead per
    /// mm/s of filament speed (`pressure-advance`, default 0 = off).
    pub pressure_advance: f64,
    /// Window over which the advance is smoothed, s
    /// (`pressure-advance-smooth-time`, default
    /// [`PRESSURE_ADVANCE_SMOOTH_DEFAULT`]).
    pub pressure_advance_smooth_time: f64,
    /// Filament diameter, mm (default 1.75).
    pub filament_diameter: f64,
    /// Nozzle diameter, mm (default 0.4).
    pub nozzle_diameter: f64,
    /// Largest extruded cross-section (filament volume per mm of path,
    /// mm^2) of a move with X/Y/Z motion; more is refused (default
    /// `4 nozzle-diameter^2`).
    pub max_cross_section: f64,
    /// Extrude without a hotend temperature check (`allow-cold-extrusion`,
    /// default `#false`).
    pub allow_cold: bool,
    /// Lowest temperature of its toolhead's heater that allows extrusion,
    /// °C (`min-extrude-temp`, default [`MIN_EXTRUDE_TEMP_DEFAULT`]).
    pub min_extrude_temp: f64,
    /// Firmware retraction for `G10`/`G11` (`retraction { ... }`; `None`:
    /// not configured, `G10`/`G11` are refused).
    pub retraction: Option<RetractionConfig>,
}

/// Firmware retraction (`retraction { ... }` in a toolhead's
/// `extruder`): what `G10`
/// and `G11` do. Both are extrude-only moves (and a Z-only move for the
/// hop) through the print-time queue (`docs/config.md`, "Firmware
/// retraction").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetractionConfig {
    /// Filament pulled back by `G10`, mm (`length`, required, at most
    /// [`RETRACT_LENGTH_MAX`]).
    pub length: f64,
    /// Filament speed of the retract, mm/s (`speed`, required, at most the
    /// extruder's `max-extrude-only-velocity`).
    pub speed: f64,
    /// Filament speed of the unretract, mm/s (`unretract-speed`, default
    /// `speed`; at most `max-extrude-only-velocity`).
    pub unretract_speed: f64,
    /// Filament pushed by `G11` on top of `length`, mm
    /// (`unretract-extra-length`, default 0, at most
    /// [`RETRACT_EXTRA_MAX`]).
    pub unretract_extra_length: f64,
    /// Z raised after the retract and lowered before the unretract, mm
    /// (`z-hop`, default 0 = no hop, at most [`Z_HOP_MAX`]); moved at the
    /// Z axis `max-velocity`.
    pub z_hop: f64,
}

/// Largest retraction `length`, mm.
pub const RETRACT_LENGTH_MAX: f64 = 50.0;
/// Largest `unretract-extra-length`, mm.
pub const RETRACT_EXTRA_MAX: f64 = 10.0;
/// Largest `z-hop`, mm.
pub const Z_HOP_MAX: f64 = 10.0;

/// Default minimum extrusion temperature, °C (user decision 2026-11-27).
pub const MIN_EXTRUDE_TEMP_DEFAULT: f64 = 170.0;

/// Default `faulted-release-timeout`: 10 minutes (user decision 2026-11-26).
pub const FAULTED_RELEASE_DEFAULT: std::time::Duration = std::time::Duration::from_secs(600);

/// The daemon API's password (`machine { password "TEXT" }`), kept only as
/// its credential ([`kiseki_api::password_credential`]): the text itself
/// is not kept. `Debug` leaves the credential out.
#[derive(Clone, PartialEq, Eq)]
pub struct Password {
    credential: String,
    default: bool,
}

impl Password {
    /// The password `text`.
    pub fn new(text: &str) -> Password {
        Password {
            credential: kiseki_api::password_credential(text),
            default: text == kiseki_api::DEFAULT_PASSWORD,
        }
    }

    /// The credential a client sends for it (64 hex characters).
    pub fn credential(&self) -> &str {
        &self.credential
    }

    /// It is the default password ([`kiseki_api::DEFAULT_PASSWORD`]).
    pub fn is_default(&self) -> bool {
        self.default
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Password")
            .field("default", &self.default)
            .finish_non_exhaustive()
    }
}

/// Machine-level settings (`machine { ... }`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineConfig {
    /// Release every driver once the machine has been Faulted this long
    /// (`faulted-release-timeout`, default 600 s); `None` = "off".
    pub faulted_release: Option<std::time::Duration>,
    /// Release the motors and turn the heaters and free fans off once the
    /// machine has been idle this long (`idle-timeout`, default "off" =
    /// `None`; user decision 2026-12-02).
    pub idle_timeout: Option<std::time::Duration>,
    /// Hub (relay) threads ask for real-time priority
    /// (`realtime-priority`, default `#true`; never for simulated worlds).
    pub realtime_priority: bool,
    /// The daemon API's password (`password`, default
    /// [`kiseki_api::DEFAULT_PASSWORD`]); `None` = `#false`, API tokens
    /// only.
    pub password: Option<Password>,
}

impl Default for MachineConfig {
    fn default() -> Self {
        Self {
            faulted_release: Some(FAULTED_RELEASE_DEFAULT),
            idle_timeout: None,
            realtime_priority: true,
            password: Some(Password::new(kiseki_api::DEFAULT_PASSWORD)),
        }
    }
}

/// The options a config was loaded with. Not part of what the config says:
/// `Debug` (which compares two loads) shows nothing of it.
#[derive(Clone, Default)]
struct Source(LoadOptions);

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("..")
    }
}

/// What a config with overlays is computed from. `Debug` shows nothing of
/// it, as of [`Source`].
#[derive(Clone, Default)]
struct Base(Option<Arc<overlay::Layers>>);

impl std::fmt::Debug for Base {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("..")
    }
}

/// A loaded, validated printer config.
#[derive(Clone, Debug)]
pub struct PrinterConfig {
    /// Machine-level settings.
    pub machine: MachineConfig,
    /// The file named on load.
    pub file: PathBuf,
    /// Where results are saved (`saved_data::save`): the saved data of
    /// `file` (`<stem>.saved-data.kdl` beside it), loaded as the last layer
    /// when it exists. The simulator points it elsewhere.
    pub saved_data: PathBuf,
    /// How `file` was loaded, for [`Self::with_saved`].
    source: Source,
    /// The merged config and its overlays, for [`Self::with_overlays`].
    base: Base,
    /// The overlays the config has (`overlay` nodes), in the order written.
    /// None is applied unless by [`Self::with_overlays`].
    pub overlays: Vec<overlay::OverlayConfig>,
    /// Devices.
    pub devices: Vec<DeviceConfig>,
    /// Steppers.
    pub steppers: Vec<StepperConfig>,
    /// Motor groups: the kinematics roles of two or more steppers without
    /// `group=#false` (`docs/config.md`, "Motor groups"), in role order.
    pub motor_groups: Vec<MotorGroupConfig>,
    /// The roles with `group=#false` whose steppers would form a valid
    /// motor group (one device, equal microsteps per mm, motors 0 to 7):
    /// `ks-printer check`'s note on what the group would give. Never used
    /// as groups.
    pub opted_out_groups: Vec<MotorGroupConfig>,
    /// Kinematics.
    pub kinematics: KinematicsConfig,
    /// Axes in X, Y, Z order.
    pub axes: Vec<AxisConfig>,
    /// Heaters.
    pub heaters: Vec<HeaterConfig>,
    /// Temperature sensors without a heater.
    pub sensors: Vec<SensorConfig>,
    /// Fans.
    pub fans: Vec<FanConfig>,
    /// LEDs on PWM outputs.
    pub leds: Vec<LedConfig>,
    /// Addressable LED chains (`neopixel`).
    pub neopixels: Vec<neopixel::NeopixelConfig>,
    /// The toolheads, by tool number: at most one until tool changing
    /// exists (a config with more is refused at load).
    pub toolheads: Vec<ToolheadConfig>,
    /// The eddy-current probe, if configured (at most one).
    pub eddy_probe: Option<eddy_probe::EddyProbeConfig>,
    /// Z tilt levelling, if configured.
    pub z_tilt: Option<ztilt::ZTiltConfig>,
    /// Quad gantry levelling, if configured.
    pub gantry_level: Option<gantry_level::GantryLevelConfig>,
    /// Point-probing settings (Z tilt, bed mesh); defaults without a
    /// `probing` node.
    pub probing: probing::ProbingConfig,
    /// The printable area (`bed-bounds`), if configured. Not a motion limit.
    /// `None` also for a node that failed a check: a check that requires
    /// one must not report it missing then.
    pub bed_bounds: Option<bed_bounds::BedBoundsConfig>,
    /// Bed mesh, if configured.
    pub bed_mesh: Option<mesh::BedMeshConfig>,
    /// Limits of the live G-code offset (`gcode-offset`; defaults when absent).
    pub gcode_offset: gcode_offset::GcodeOffsetConfig,
    /// Exclude-object settings (`exclude-object`; defaults when absent).
    pub exclude_object: exclude_object::ExcludeObjectConfig,
    /// Accelerometers (`accelerometer`; at most one per device).
    pub accelerometers: Vec<accelerometer::AccelerometerConfig>,
    /// RTD converters (`rtd`), in channel order per device.
    pub rtds: Vec<RtdConfig>,
    /// Which sensor each channel of a device's thermal report is, per
    /// device.
    pub channels: Vec<kiseki_board::rtd::Channels>,
    /// Load cells (`load-cell`; at most one per device).
    pub load_cells: Vec<load_cell::LoadCellConfig>,
    /// Emergency stop buttons (`emergency-stop`), watched by their devices.
    pub emergency_stops: Vec<EmergencyStopConfig>,
    /// Declared SPI buses (`spi-bus`; at most one per device: the board's
    /// driver SPI bus or its accelerometer's).
    pub spi_buses: Vec<SpiBusConfig>,
    /// Declared I2C buses (`i2c-bus`; at most one per device, the eddy
    /// probe's).
    pub i2c_buses: Vec<I2cBusConfig>,
    /// The resonance measurement's settings (`resonance-test`; defaults
    /// without the node).
    pub resonance_test: accelerometer::ResonanceTestConfig,
    /// Analyser mirror pins (`stepper-mirror`; `None` without the node or
    /// with an empty one).
    pub stepper_mirror: Option<stepper_mirror::StepperMirrorConfig>,
    /// Extended G-code macros (`gcode-macro` nodes), compiled.
    pub macros: macros::Macros,
    /// Plugins (`plugin` nodes) with their manifests.
    pub plugins: Vec<plugin::PluginConfig>,
    /// Problems that do not stop the config from working.
    pub warnings: Vec<Diagnostic>,
    /// The values of the config that its saved data overrides, a line each
    /// (`docs/config.md`, "Saved data"). Not warnings: this is how a saved
    /// calibration works, and must not be repeated at every start.
    pub overridden: Vec<String>,
    /// The test-only kinematics' options when a test installed it
    /// (`kinematics::testing::install`); `None`: the preset's.
    #[cfg(any(test, feature = "test-kinematics"))]
    pub test_kinematics: Option<kinematics::testing::TestOptions>,
}

/// Whether `file` lies in directory `dir`, both resolved on disk (a
/// config inside the package reaching its boards by `../boards`, or a
/// symlinked `--board-dir`); the paths as written when one cannot be.
fn in_dir(file: &Path, dir: &Path) -> bool {
    match (file.canonicalize(), dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => file.starts_with(dir),
    }
}

/// `p` with each `dir/..` folded away, for a comment (the text only: a
/// symlinked `dir` is not followed).
fn fold_dots(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Loader options.
#[derive(Clone, Debug, Default)]
pub struct LoadOptions {
    /// The `--board-dir` directories, in the order given: searched before
    /// the config file's own directory (module `search`).
    pub board_dirs: Vec<PathBuf>,
    /// The `--include-dir` directories, in the order given: searched when an
    /// `include` is not found beside the including file.
    pub include_dirs: Vec<PathBuf>,
    /// The release package the program runs from
    /// ([`search::release_package`]): its `configs/` is searched for
    /// includes and its `configs/boards/` for boards after every other
    /// place. `None` (a checkout, tests): no such default.
    pub package: Option<PathBuf>,
    /// The deploy tree the program runs from ([`search::deploy_tree`]),
    /// searched as `package` is; not used when `package` is set.
    pub deploy: Option<PathBuf>,
    /// Draft texts read in place of files (printer config, includes,
    /// boards): the setup page's validation of an unsaved draft. A draft
    /// counts as an existing file in every search. Empty for a normal load.
    pub overrides: kiseki_kdl::Overrides,
}

impl LoadOptions {
    /// The options of a program: the `--board-dir` and `--include-dir`
    /// directories given, and the release package or deploy tree it runs
    /// from.
    pub fn for_program(board_dirs: Vec<PathBuf>, include_dirs: Vec<PathBuf>) -> Self {
        LoadOptions {
            board_dirs,
            include_dirs,
            package: search::release_package(),
            deploy: search::deploy_tree(),
            overrides: kiseki_kdl::Overrides::default(),
        }
    }

    /// The tree whose `configs/` is searched last: the release package,
    /// else the deploy tree.
    pub fn tree(&self) -> Option<&Path> {
        self.package.as_deref().or(self.deploy.as_deref())
    }

    /// Every directory an `include` in a file of `from_dir` is looked for
    /// in, in order: `from_dir`, `include_dirs`, the shipped `configs/`
    /// that `from_dir` is a child of ([`search::configs_above`]), then the
    /// `configs/` of [`Self::tree`]. A directory is listed once.
    pub fn include_places(&self, from_dir: &Path) -> Vec<PathBuf> {
        let mut v = vec![from_dir.to_path_buf()];
        v.extend(self.include_dirs.iter().cloned());
        for d in search::configs_above(from_dir)
            .into_iter()
            .chain(self.tree().map(search::package_include_dir))
        {
            search::push_new_dir(&mut v, d);
        }
        v
    }

    /// The include directories that do not depend on the including file:
    /// `include_dirs`, then the `configs/` of [`Self::tree`].
    fn all_include_dirs(&self) -> Vec<PathBuf> {
        let mut v = self.include_dirs.clone();
        v.extend(self.tree().map(search::package_include_dir));
        v
    }
}

/// The start of the message of a printer config with no printer in it
/// (an empty or comment-only file): `ks-printer serve` reports such a file
/// as `empty`, not as a config with errors.
pub const EMPTY_CONFIG: &str = "no printer is configured yet";

/// Longest include chain.
pub const MAX_INCLUDE_DEPTH: usize = 16;

impl PrinterConfig {
    /// The first toolhead (lowest tool number), `None` without one. The
    /// config does not know which toolhead is active; the machine takes
    /// this one, and it stays active until tool changing exists
    /// (`kiseki_machine` `Machine::active_toolhead`).
    pub fn toolhead(&self) -> Option<&ToolheadConfig> {
        self.toolheads.first()
    }

    /// The first toolhead's extruder, if it has one.
    pub fn extruder(&self) -> Option<&ExtruderConfig> {
        self.toolhead().and_then(|t| t.extruder.as_ref())
    }

    /// [`PrinterConfig::extruder`], mutable (tests change its values).
    pub fn extruder_mut(&mut self) -> Option<&mut ExtruderConfig> {
        self.toolheads.first_mut().and_then(|t| t.extruder.as_mut())
    }

    /// The first toolhead's heater, if it names one (M104/M109's while
    /// that toolhead is active).
    pub fn tool_heater(&self) -> Option<&str> {
        self.toolhead().and_then(|t| t.heater.as_deref())
    }

    /// The first toolhead's part-cooling fan, if it names one
    /// (M106/M107's without `P` while that toolhead is active).
    pub fn part_fan(&self) -> Option<&str> {
        self.toolhead().and_then(|t| t.part_fan.as_deref())
    }

    /// The toolhead with tool number `tool` (`T<n>`, `M104 T<n>`), if
    /// one is configured.
    pub fn toolhead_of_tool(&self, tool: u32) -> Option<&ToolheadConfig> {
        self.toolheads.iter().find(|t| u32::from(t.tool) == tool)
    }

    /// The toolhead an API object id names: `toolheads.t<n>` the one with
    /// tool number `n` (written without leading zeros), `toolhead` (the
    /// active view) the first one. `None`: no such toolhead configured.
    pub fn toolhead_of_id(&self, id: &str) -> Option<&ToolheadConfig> {
        if id == "toolhead" {
            return self.toolhead();
        }
        let n = id.strip_prefix("toolheads.t")?;
        self.toolheads.iter().find(|t| t.tool.to_string() == n)
    }

    /// The plugin command `name` (upper case) and its plugin: the
    /// dispatch table's plugin entries.
    pub fn plugin_command(
        &self,
        name: &str,
    ) -> Option<(&plugin::PluginConfig, &plugin::PluginCommand)> {
        self.plugins.iter().find_map(|p| {
            p.manifest
                .commands
                .iter()
                .find(|c| c.name == name)
                .map(|c| (p, c))
        })
    }

    /// The command (built-in, macro or plugin) an unknown `word` (upper
    /// case) is likely a typo of. Numbered commands are never matched:
    /// `M204` is one digit from `M104`, not a misspelling of it. Beyond one
    /// wrong letter, each part of `word` must resemble a part of the name:
    /// `TURN_ON_HEATERS` is not a misspelt `TURN_OFF_HEATERS`.
    pub fn suggest_command(&self, word: &str) -> Option<&str> {
        let numbered = |s: &str| macros::line::classic_name(s).is_some();
        if numbered(word) {
            return None;
        }
        let names = macros::BUILTIN_COMMANDS
            .iter()
            .copied()
            .chain(self.macros.list.iter().map(|m| m.name.as_str()))
            .chain(self.macros.renamed.iter().map(|r| r.0.as_str()))
            .chain(
                self.plugins
                    .iter()
                    .flat_map(|p| p.manifest.commands.iter().map(|c| c.name.as_str())),
            );
        let parts = |s: &'_ str| -> Vec<String> { s.split(['_', '-']).map(String::from).collect() };
        let typed = parts(word);
        let alike = |name: &str| {
            let own = parts(name);
            kiseki_kdl::edit_distance(word, name) <= 1
                || typed.iter().all(|t| {
                    own.contains(t)
                        || kiseki_kdl::suggest(t, own.iter().map(String::as_str)).is_some()
                })
        };
        kiseki_kdl::suggest(word, names.filter(|n| !numbered(n) && alike(n)))
    }

    /// Load and validate a printer config.
    pub fn load(path: impl AsRef<Path>, opts: &LoadOptions) -> Result<PrinterConfig, Error> {
        let path = path.as_ref();
        check_dirs(path, opts)?;
        let (mut ctx, merged) = read_merged(path, opts)?;
        let below = ctx.fork();
        let merge_warnings = std::mem::take(&mut ctx.warnings);
        let overlays = overlay::collect(&mut ctx, &merged.nodes, &merged.overlays);
        let items = parse::parse_items(&mut ctx, &merged.nodes, parse::Mode::Full);
        if !ctx.errors.is_empty() {
            return Err(Error(ctx.errors));
        }
        let mut cfg = build(path, items, opts)?;
        let mut warnings = merge_warnings.clone();
        warnings.append(&mut ctx.warnings);
        warnings.append(&mut cfg.warnings);
        let layers = Arc::new(overlay::Layers {
            ctx: below,
            nodes: merged.nodes,
            overlays,
            merge_warnings,
            warnings: warnings.iter().cloned().collect(),
            overridden: merged.overridden,
        });
        // Each overlay alone on the config: a wrong value is found now.
        let mut errors = Vec::new();
        for o in &layers.overlays {
            let opts = LoadOptions {
                overrides: opts.overrides.recounted(),
                ..opts.clone()
            };
            match layers.build(path, &opts, &[o]) {
                Ok(c) => {
                    // The merge's come first, the same for every overlay.
                    let new = c.warnings.into_iter().skip(layers.merge_warnings.len());
                    warnings.extend(new.filter(|w| !layers.warnings.contains(w)));
                }
                Err(e) => errors.extend(e.0),
            }
        }
        if !errors.is_empty() {
            return Err(Error(errors));
        }
        cfg.warnings = warnings;
        cfg.overridden.clone_from(&layers.overridden);
        cfg.set_layers(&layers);
        Ok(cfg)
    }

    fn set_layers(&mut self, layers: &Arc<overlay::Layers>) {
        self.overlays = layers.overlays.iter().map(|o| o.config.clone()).collect();
        self.base = Base(Some(layers.clone()));
    }

    /// The overlay called `name` (its name or an alias, without regard to
    /// case).
    pub fn overlay(&self, name: &str) -> Option<&overlay::OverlayConfig> {
        self.overlays.iter().find(|o| o.is_called(name))
    }

    /// The config with the overlays `names` (names or aliases) applied in
    /// that order, a later one winning, and the result fully checked. One
    /// given twice counts where it was given last. Always computed from the
    /// config as [`Self::load`] read it, without any overlay, whatever was
    /// applied to `self`; `self` stays as it is. The config, its includes
    /// and its saved data are not read again, but the files they name
    /// (boards, macro bodies, plugin manifests) are. A change made to the
    /// config after the load (the simulator's) is not in the result.
    pub fn with_overlays(&self, names: &[&str]) -> Result<PrinterConfig, Error> {
        let Some(layers) = &self.base.0 else {
            return Ok(self.clone());
        };
        let picks = layers.pick(&self.file, names)?;
        let opts = LoadOptions {
            overrides: self.source.0.overrides.recounted(),
            ..self.source.0.clone()
        };
        layers.build(&self.file, &opts, &picks)
    }

    /// The config as the next start would load it with `block` saved
    /// ([`saved_data::save`]), and the edit that saves it. The files are
    /// read again: one that no longer loads, or would not with the block,
    /// is an error, and nothing is written here.
    pub fn with_saved(&self, block: &str) -> Result<(PrinterConfig, saved_data::Edit), String> {
        let edit = saved_data::prepare(&self.saved_data, block)?;
        let mut opts = LoadOptions {
            overrides: self.source.0.overrides.renewed(),
            ..self.source.0.clone()
        };
        opts.overrides
            .insert(&saved_data::path_for(&self.file), edit.text.as_str());
        let cfg = Self::load(&self.file, &opts)
            .map_err(|e| format!("the config would not load with it: {e}"))?;
        Ok((cfg, edit))
    }

    /// `control` (the text of a `control` node, a calibration's result) as
    /// heater `heater`'s in the saved data: the control the next start
    /// would run and the edit that saves it. The same kind in the config
    /// keeps what `control` does not write (`response`). `fan` is the fan
    /// `control` names. An error when the config would not load, or would
    /// run something else.
    pub fn with_saved_control(
        &self,
        heater: &str,
        control: &str,
        fan: Option<&str>,
    ) -> Result<(ControlConfig, saved_data::Edit), String> {
        let want = thermal::control_from_text(control)?;
        let (cfg, edit) = self.with_saved(&thermal::saved_block(heater, control, fan))?;
        let got = cfg
            .heaters
            .iter()
            .find(|h| h.name == heater)
            .map(|h| h.control.clone())
            .ok_or_else(|| format!("the config file has no heater `{heater}` any more"))?;
        if !got.holds(&want) {
            return Err(format!(
                "the config would still set another `control` for heater `{heater}`: another block of {} overrides it, or its fan is gone from the config",
                edit.path.display()
            ));
        }
        Ok((got, edit))
    }

    /// `line` (an `input-shaper` line) as the shaper of `axis` in the saved
    /// data, as [`Self::with_saved_control`].
    pub fn with_saved_shaper(
        &self,
        axis: Axis,
        line: &str,
    ) -> Result<(ShaperConfig, saved_data::Edit), String> {
        let id = format!("axis \"{}\"", axis.name());
        let (want, _) = thermal::one_node(line, parse::input_shaper)?;
        let (cfg, edit) =
            self.with_saved(&format!("{id} {{\n    depends-on {id}\n    {line}\n}}\n"))?;
        match cfg.axis(axis).input_shaper {
            Some(got) if got == want => Ok((got, edit)),
            _ => Err(format!(
                "the config would still set another shaper for {id}: another block of {} overrides it",
                edit.path.display()
            )),
        }
    }

    /// Load only what a firmware build needs (`cargo fw`): the devices
    /// with their `firmware` nodes, the eddy probe's bus, clock and pull-ups,
    /// and the `neopixel` nodes. Every other top-level node is skipped
    /// unread (of a heater or temperature sensor only which input it names
    /// is looked at), `overlay` nodes too, so a config whose measured values are still PLACEHOLDERs (the
    /// firmware is needed to measure them) loads; this is not a validation of
    /// the config, [`PrinterConfig::load`] is. What it does read is parsed and
    /// resolved by the same code as the full load.
    pub fn load_firmware(
        path: impl AsRef<Path>,
        opts: &LoadOptions,
    ) -> Result<FirmwareView, Error> {
        let path = path.as_ref();
        check_dirs(path, opts)?;
        let (mut ctx, merged) = read_merged(path, opts)?;
        let items = firmware_items(&mut ctx, &merged)?;
        build_firmware(path, items, opts, false)
    }

    /// [`PrinterConfig::load_firmware`] of a config held in memory as
    /// layers (board mode of `cargo fw`): `layers[0]` is the base
    /// (with `format-version`), every later one is merged on the result as
    /// an included file is (`docs/config.md`, "Includes"). Each layer's
    /// name is the "file" of its diagnostics. `path` stands for the config
    /// (its directory is searched for boards after `opts.board_dirs`). No
    /// layer may `include` or repeat `format-version`. With `device`, a
    /// later layer writes that device's children bare (`link`, `jumper`,
    /// `firmware`, ... and a `remove` of one): they are merged into the
    /// device by the same rule (K-811).
    pub fn load_firmware_layers(
        path: impl AsRef<Path>,
        layers: &[(PathBuf, String)],
        device: Option<&str>,
        opts: &LoadOptions,
    ) -> Result<FirmwareView, Error> {
        let path = path.as_ref();
        check_dirs(path, opts)?;
        let mut map = kiseki_kdl::SourceMap::new();
        let mut file_layers = Vec::new();
        let mut errors = Vec::new();
        for (i, (name, src)) in layers.iter().enumerate() {
            let mut doc = match map.parse(name, src) {
                Ok(d) => d,
                Err(e) => {
                    errors.extend(e);
                    continue;
                }
            };
            let base = map.files().last().map_or(0, |f| f.base);
            let mut ctx = Ctx::with_map(map.clone());
            let (includes, layer) =
                parse::file_head(&mut ctx, std::mem::take(doc.nodes_mut()), base, i == 0);
            for (_, off) in &includes {
                ctx.err_help(
                    *off,
                    "`include` is not taken here",
                    Some("for more than a few nodes write a printer config and build it with `<printer.kdl> --device <name>`"),
                );
            }
            errors.extend(ctx.errors);
            file_layers.push(match device {
                Some(d) if i > 0 => in_device(layer, d),
                _ => layer,
            });
        }
        if !errors.is_empty() {
            return Err(Error(errors));
        }
        let mut ctx = Ctx::with_map(map);
        let merged = merge_all(&mut ctx, file_layers, None, "the config so far")?;
        let items = firmware_items(&mut ctx, &merged)?;
        build_firmware(path, items, opts, true)
    }

    /// The files a load of `path` reads, as far as the reading gets: the
    /// config first, then every included file in the order read (an
    /// include's own includes before it). A file that does not parse ends
    /// the list after it; nothing is checked beyond reading and including.
    pub fn files(path: impl AsRef<Path>, opts: &LoadOptions) -> Vec<PathBuf> {
        let mut map = kiseki_kdl::SourceMap::new();
        let _ = read_files(
            path.as_ref(),
            &mut Vec::new(),
            opts,
            &mut map,
            &mut Vec::new(),
        );
        map.files().iter().map(|f| f.file.clone()).collect()
    }

    /// The include directories that do not depend on the including file:
    /// `--include-dir`s, then the `configs/` of the release package or
    /// deploy tree ([`LoadOptions::include_places`] has every place).
    pub fn include_dirs(opts: &LoadOptions) -> Vec<PathBuf> {
        opts.all_include_dirs()
    }

    /// The merged config of `path` (its includes merged, `remove`s
    /// applied) as KDL text, each line with a `// file:line` comment of
    /// where it was written (`ks-printer check --effective`,
    /// `docs/config.md` "Includes"). Only the reading and the merge run:
    /// a config whose typed check fails is still printed. A relative path
    /// value (a plugin's `path=`, a macro's `gcode file=`) is rewritten
    /// relative to `path`'s directory, so the text saved beside `path`
    /// loads to the same config. The saved data (`saved_data`) is the
    /// last layer, as in a load.
    /// The `overlay` nodes stand at the end as written, none applied.
    pub fn effective(path: impl AsRef<Path>, opts: &LoadOptions) -> Result<String, Error> {
        Self::effective_with(path, opts, &[])
    }

    /// [`Self::effective`] with the overlays `names` applied as
    /// [`Self::with_overlays`] does. With any, the text is the resulting
    /// config and has no `overlay` nodes.
    pub fn effective_with(
        path: impl AsRef<Path>,
        opts: &LoadOptions,
        names: &[&str],
    ) -> Result<String, Error> {
        let path = path.as_ref();
        check_dirs(path, opts)?;
        let (mut ctx, merged) = read_merged(path, opts)?;
        let has_saved = merged.has_saved;
        let map = ctx.source_map();
        let mut applied = String::new();
        let nodes = if names.is_empty() {
            let mut nodes = merged.nodes;
            nodes.extend(merged.overlays);
            nodes
        } else {
            let overlays = overlay::collect(&mut ctx, &merged.nodes, &merged.overlays);
            if !ctx.errors.is_empty() {
                return Err(Error(ctx.errors));
            }
            let layers = overlay::Layers {
                ctx,
                nodes: merged.nodes,
                overlays,
                merge_warnings: Vec::new(),
                warnings: Default::default(),
                overridden: Vec::new(),
            };
            let picks = layers.pick(path, names)?;
            let shown: Vec<String> = picks.iter().map(|o| quoted(&o.config.name)).collect();
            applied = format!(
                "\n// then the overlays {}, in this order;",
                shown.join(", ")
            );
            layers.apply(&picks)?.1
        };
        let top_dir = path.parent().unwrap_or(Path::new(""));
        let show_file = |f: &Path| -> String {
            if f == path {
                return f
                    .file_name()
                    .map_or(f.display().to_string(), |n| n.to_string_lossy().into());
            }
            fold_dots(f.strip_prefix(top_dir).unwrap_or(f))
                .display()
                .to_string()
        };
        let rewrite = |parents: &[&str],
                       n: &kiseki_kdl::kdl::KdlNode,
                       e: &kiseki_kdl::kdl::KdlEntry,
                       writer: &Path|
         -> Option<kiseki_kdl::kdl::KdlValue> {
            let key = e.name()?.value();
            // Each as its loader reads it: only a plugin's `~` and `~/`
            // are the home directory.
            let plugin = match (parents, n.name().value(), key) {
                ([], "plugin", "path") => true,
                (["gcode-macro"], "gcode", "file") => false,
                _ => return None,
            };
            let v = e.value().as_string()?;
            let home = plugin && (v == "~" || v.starts_with("~/"));
            let dir = writer.parent().unwrap_or(Path::new(""));
            if home || Path::new(v).is_absolute() || dir == top_dir {
                return None;
            }
            let p = match dir.strip_prefix(top_dir) {
                Ok(rel) => rel.join(v),
                Err(_) => std::path::absolute(dir.join(v)).unwrap_or_else(|_| dir.join(v)),
            };
            Some(p.display().to_string().into())
        };
        let body = kiseki_kdl::effective::render(
            &nodes,
            &kiseki_kdl::effective::Render {
                map: &map,
                show_file: &show_file,
                rewrite: &rewrite,
            },
        );
        let layers = if has_saved {
            format!(
                "its includes merged into one, then its saved data\n\
                 // ({}) as the last layer;",
                show_file(&saved_data::path_for(path))
            )
        } else {
            "its includes merged into one;".to_string()
        };
        Ok(format!(
            "// The effective config of {}:\n\
             // {layers}{applied} `remove`s applied and `depends-on`\n\
             // checked (`ks-printer check --effective`). Each line ends with\n\
             // the file and line that wrote it. Saved beside it, it loads to\n\
             // the same config.\n\
             format-version 1\n{body}",
            path.display()
        ))
    }

    /// The axis config.
    pub fn axis(&self, a: Axis) -> &AxisConfig {
        &self.axes[a.index()]
    }

    /// The highest speed and acceleration a motor may be asked for in moves
    /// of the toolhead, mm/s and mm/s^2 of the motor's travel. `row`: how far
    /// the motor turns per mm of X, Y and Z ([`kinematics::LinearMap::row`]);
    /// `own`: its own `max-accel`. A bound over every direction: each axis at
    /// its limit, and no more than the toolhead's own limit along the
    /// direction that turns the motor most.
    pub fn motor_limits(&self, row: [f64; 3], own: Option<f64>) -> (f64, f64) {
        let along = row.iter().map(|c| c * c).sum::<f64>().sqrt();
        let most = |toolhead: f64, of: fn(&AxisConfig) -> f64| {
            let axes = Axis::ALL.iter().map(|a| {
                let limit = of(self.axis(*a)).min(toolhead);
                row[a.index()].abs() * limit
            });
            axes.sum::<f64>().min(along * toolhead)
        };
        let k = &self.kinematics;
        let accel = most(k.max_accel, |a| a.max_accel);
        (
            most(k.max_velocity, |a| a.max_velocity),
            own.map_or(accel, |own| accel.min(own)),
        )
    }

    /// The Z probe's X/Y offset from the nozzle (probe minus nozzle), mm:
    /// the eddy probe's `offset` when Z homes on it, else the switch
    /// probe's `probe-offset` (0 0 when none is given).
    pub fn probe_xy_offset(&self) -> (f64, f64) {
        let z = self.axis(Axis::Z);
        match (&z.eddy_probe, &self.eddy_probe) {
            (Some(_), Some(p)) => p.offset,
            _ => z.probe_offset.unwrap_or((0.0, 0.0)),
        }
    }

    /// Device index by name.
    pub fn device_index(&self, name: &str) -> Option<usize> {
        self.devices.iter().position(|d| d.name == name)
    }

    /// Human-readable summary.
    pub fn summary(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "printer {}: {:?} kinematics, max velocity {} mm/s, max accel {} mm/s^2",
            self.file.display(),
            self.kinematics.kind,
            self.kinematics.max_velocity,
            self.kinematics.max_accel
        );
        let _ = writeln!(
            s,
            "  machine: release drivers after {} Faulted, {}, real-time relay priority {}",
            self.machine
                .faulted_release
                .map_or("never".to_string(), |d| format!("{} s", d.as_secs_f64())),
            self.machine
                .idle_timeout
                .map_or("no idle release".to_string(), |d| format!(
                    "idle release after {} s",
                    d.as_secs_f64()
                )),
            if self.machine.realtime_priority {
                "requested"
            } else {
                "off"
            }
        );
        for (i, d) in self.devices.iter().enumerate() {
            let _ = writeln!(
                s,
                "  device {}: board {} (hash {:016x}), link {} ({}), host-loss timeout {}, image build hash {:016x}",
                d.name,
                d.board.id,
                d.board.hash(),
                d.link.name,
                d.link.transport,
                d.host_loss_timeout,
                self.expected_build(i).hash
            );
            if d.max_clock_uncertainty_us != CLOCK_UNCERTAINTY_DEFAULT_US {
                let _ = writeln!(
                    s,
                    "    clock uncertainty limit {} us",
                    d.max_clock_uncertainty_us
                );
            }
            let _ = writeln!(
                s,
                "    board file: {}{}",
                d.board_file.display(),
                if d.board_in_package {
                    " (the release package's)"
                } else {
                    ""
                }
            );
            for b in &d.board.bases {
                let _ = writeln!(
                    s,
                    "    based on {}: {}{}",
                    b.id,
                    b.file.display(),
                    if b.beside() {
                        ""
                    } else {
                        " (from the board search)"
                    }
                );
            }
        }
        for st in &self.steppers {
            let _ = writeln!(
                s,
                "  stepper {} ({}): {}:{} (motor {}), {:.3} usteps/mm{}{}",
                st.name,
                st.drives,
                self.devices[st.motor.device].name,
                st.motor.name,
                st.motor.index,
                st.steps_per_mm(),
                if st.invert { ", inverted" } else { "" },
                st.driver.as_ref().map_or(String::new(), |d| format!(
                    ", {} {} A",
                    d.kind.chip(),
                    d.run_current
                )),
            );
        }
        for b in &self.emergency_stops {
            let i = &b.input;
            let _ = writeln!(
                s,
                "  emergency stop `{}`: {}:{} (input {}) pressed {} pull {}{}",
                b.name,
                self.devices[i.device].name,
                i.name,
                i.index,
                if i.active_high { "high" } else { "low" },
                i.pull.as_str(),
                if i.pull_from_config {
                    ""
                } else {
                    " (board default)"
                }
            );
        }
        for a in &self.axes {
            let _ = writeln!(
                s,
                "  axis {}: {}..{} mm, max {} mm/s, {} mm/s^2{}{}",
                a.axis,
                a.min,
                a.max,
                a.max_velocity,
                a.max_accel,
                a.endstop.as_ref().map_or(String::new(), |e| format!(
                    ", endstop {}:{} (input {}) trigger {} pull {}{}",
                    self.devices[e.device].name,
                    e.name,
                    e.index,
                    if e.active_high { "high" } else { "low" },
                    e.pull.as_str(),
                    if e.pull_from_config {
                        ""
                    } else {
                        " (board default)"
                    }
                )),
                a.homing.as_ref().map_or(String::new(), |h| {
                    let lc = a
                        .load_cell
                        .as_ref()
                        .and_then(|n| self.load_cells.iter().find(|l| &l.name == n));
                    match lc {
                        Some(l) => format!(
                            ", homes {:?} at {} through load cell {} ({} mm/s, {}, retract {} mm)",
                            h.direction,
                            h.position,
                            l.name,
                            l.probe_speed,
                            if h.second_speed.is_some() {
                                "two approaches"
                            } else {
                                "single approach"
                            },
                            h.retract
                        ),
                        None => format!(
                            ", homes {:?} at {} ({} mm/s{}, retract {} mm)",
                            h.direction,
                            h.position,
                            h.speed,
                            h.second_speed
                                .map_or(", single approach".to_string(), |s| format!(
                                    " then {s} mm/s"
                                )),
                            h.retract
                        ),
                    }
                })
            );
            if let Some(st) = &a.stall {
                let _ = writeln!(
                    s,
                    "    sensorless: DIAG of stepper {} (SGTHRS {}, StealthChop while homing{}){}",
                    self.steppers[st.stepper].name,
                    st.threshold,
                    st.current.map_or(String::new(), |i| format!(
                        ", every motor of the axis at {i} A while homing"
                    )),
                    st.jumper.as_ref().map_or(String::new(), |j| format!(
                        "; jumper {j} must be fitted on the board"
                    ))
                );
            }
        }
        if let Some(z) = self.axes.get(2)
            && let Some(p) = &z.eddy_probe
        {
            let _ = writeln!(s, "  axis Z: homes against eddy probe {p}");
        }
        if let Some(p) = &self.eddy_probe {
            let bus = format!(
                "{}, {} kHz, internal pull-ups {}",
                match &p.bus {
                    eddy_probe::EddyProbeBusConfig::Board { name, scl, sda, .. } =>
                        format!("{name} (SCL {scl}, SDA {sda})"),
                    eddy_probe::EddyProbeBusConfig::Pins { scl, sda } =>
                        format!("pins SCL {scl} SDA {sda}"),
                },
                p.i2c_khz,
                if p.i2c_internal_pull_ups { "on" } else { "off" }
            );
            let _ = writeln!(
                s,
                "  eddy-probe {}: ldc1612 at 0x{:02x} channel {} on {}:{}, f_REF {} Hz, {:.1} samples/s (RCOUNT {}), trigger at {} mm, homing speed limit {:.2} mm/s, coil offset X{} Y{}",
                p.name,
                p.address,
                p.channel,
                self.devices[p.device].name,
                bus,
                p.f_ref(),
                1.0 / p.conversion_s(),
                p.rcount(),
                p.trigger_height,
                p.max_homing_speed(),
                p.offset.0,
                p.offset.1
            );
            let _ = writeln!(
                s,
                "    calibration (saved data {}): {}",
                self.saved_data.display(),
                match (&p.calibration, &p.calibration_problem) {
                    (Some(m), _) => format!(
                        "{} points {:.3}..{:.3} mm, RMS {:.4} mm",
                        m.points.len(),
                        m.h_lo,
                        m.h_hi,
                        m.rms
                    ),
                    (None, Some(eddy_probe::CalibrationProblem::Mismatch { origin, .. })) =>
                        format!(
                            "the one at {origin} was made with other chip settings: calibrate again (`ks eddy start`)"
                        ),
                    (None, _) => "none: calibrate first (`ks eddy start`) before homing Z".into(),
                }
            );
        }
        if let Some(b) = &self.bed_bounds {
            let _ = writeln!(
                s,
                "bed-bounds: printable area X{}..{} Y{}..{}",
                b.min.0, b.max.0, b.min.1, b.max.1
            );
        }
        if let Some(q) = &self.gantry_level {
            s.push_str(&q.summary(&self.steppers));
        }
        if let Some(t) = &self.z_tilt {
            let _ = writeln!(
                s,
                "z-tilt: {} motors ({}), {} points, tolerance {} mm, at most {} rounds, {} mm per motor per round, {} mm in total",
                t.pivots.len(),
                t.pivots
                    .iter()
                    .map(|&(i, x, y)| format!("{} at X{x} Y{y}", self.steppers[i].name))
                    .collect::<Vec<_>>()
                    .join(", "),
                t.points.len(),
                t.tolerance,
                t.max_iterations,
                t.max_correction,
                t.max_total_correction
            );
            let _ = writeln!(
                s,
                "z-tilt: coarse steps for a need over max-correction within max-total-correction and max-skew {}: {}",
                t.max_skew,
                t.coarse_off.as_deref().map_or_else(
                    || if t.pivots.len() == 2 && t.max_skew <= 2.0 * t.max_correction + 1e-9 {
                        // The two corrections are +d and -d: a need over
                        // max-correction moves them more than max-skew
                        // apart, unless earlier runs racked them the other
                        // way.
                        format!(
                            "on, but with two Z motors a need over max-correction {} is past max-skew {} unless earlier runs left the motors racked the other way",
                            t.max_correction, t.max_skew
                        )
                    } else {
                        "on".to_string()
                    },
                    |r| format!("off ({r})")
                )
            );
            if let [a, b] = t.pivots[..] {
                let pv = [(a.1, a.2), (b.1, b.2)];
                // The probe X/Y as `ztilt::resolve` takes it.
                let z = self.axis(Axis::Z);
                let off = if z.eddy_probe.is_some() {
                    self.eddy_probe.as_ref().map_or((0.0, 0.0), |p| p.offset)
                } else {
                    z.probe_offset.unwrap_or((0.0, 0.0))
                };
                let pts: Vec<(f64, f64)> = t
                    .points
                    .iter()
                    .map(|p| (p.0 + off.0, p.1 + off.1))
                    .collect();
                let _ = writeln!(
                    s,
                    "z-tilt: two Z motors: {}",
                    match ztilt::two_pivot_points(pv, &pts) {
                        ztilt::TwoPivotPoints::Plane => format!(
                            "the points span a plane: its slope along the line between the pivots is corrected; with the eddy probe a slope across it over {} % (guard-slope) is refused",
                            t.cross_slope_pct
                        ),
                        _ => format!(
                            "the points lie on one line along the pivots: the bed's slope across that line is not measured (the eddy correction move's clearance assumes at most {} %, guard-slope)",
                            t.cross_slope_pct
                        ),
                    }
                );
            }
            if let Some(n) = &t.cap_note {
                let _ = writeln!(s, "z-tilt: note: {n}");
            }
        }
        if let Some(m) = &self.bed_mesh {
            let _ = writeln!(
                s,
                "bed-mesh: {} x {} points over X{}..{} Y{}..{}, max-range {} mm, fade {}..{} mm, tolerance {} mm{}",
                m.count.0,
                m.count.1,
                m.min.0,
                m.max.0,
                m.min.1,
                m.max.1,
                m.max_range,
                m.fade_start,
                m.fade_end,
                m.tolerance,
                match m.method {
                    mesh::MeshMethod::Static => String::new(),
                    mesh::MeshMethod::Tap => ", tapped".into(),
                    mesh::MeshMethod::Scan => format!(", scanned at {} mm/s", m.scan_speed),
                }
            );
        }
        s.push_str(&thermal::summary(self));
        for p in &self.plugins {
            let _ = writeln!(s, "{}", p.summary());
        }
        for o in &self.overlays {
            let aliases: Vec<String> = o.aliases.iter().map(|a| quoted(a)).collect();
            let _ = writeln!(
                s,
                "overlay {}{} ({})",
                quoted(&o.name),
                if aliases.is_empty() {
                    String::new()
                } else {
                    format!(", alias {}", aliases.join(", "))
                },
                o.origin
            );
        }
        // The warnings are not repeated here: the program prints them
        // itself, in their styles (`docs/development.md`, "CLI messages").
        s
    }
}

/// A `--board-dir` or `--include-dir` that is not a readable directory is an
/// error: it was given explicitly (the built-in defaults may be absent).
fn check_dirs(path: &Path, opts: &LoadOptions) -> Result<(), Error> {
    let bad = search::bad_dirs(&opts.board_dirs, &opts.include_dirs);
    if bad.is_empty() {
        return Ok(());
    }
    Err(Error(
        bad.into_iter()
            .map(|m| {
                Diagnostic::file(
                    path,
                    m,
                    Some("give an existing directory, or remove the option".into()),
                )
            })
            .collect(),
    ))
}

// ------------------------------------------------------------------ includes

/// The merged tree of a config before its typed parse.
struct Merged {
    /// The top-level nodes but the `overlay`s.
    nodes: Vec<kiseki_kdl::kdl::KdlNode>,
    /// Every `overlay` block, in merge order.
    overlays: Vec<kiseki_kdl::kdl::KdlNode>,
    /// The notes on what the saved data overrides
    /// (`saved_data::overridden`).
    overridden: Vec<String>,
    /// Whether saved data was merged in.
    has_saved: bool,
}

/// Read `path` and its includes, each file checked alone
/// ([`parse::file_head`]), and its saved data, and merge the trees in
/// include order (`kiseki_kdl::merge_layer`). The context has the
/// layering's warnings.
fn read_merged(path: &Path, opts: &LoadOptions) -> Result<(Ctx<'static>, Merged), Error> {
    let mut map = kiseki_kdl::SourceMap::new();
    let mut layers = Vec::new();
    read_files(path, &mut Vec::new(), opts, &mut map, &mut layers)?;
    let saved = read_saved_data(path, &opts.overrides, &mut map)?;
    let mut ctx = Ctx::with_map(map);
    let merged = merge_all(&mut ctx, layers, saved, "the included files")?;
    Ok((ctx, merged))
}

/// The items a firmware build reads. The overlays are left out unread: no
/// setting an overlay can change is in an image.
fn firmware_items(ctx: &mut Ctx<'_>, merged: &Merged) -> Result<Vec<Item>, Error> {
    let items = parse::parse_items(ctx, &merged.nodes, parse::Mode::Firmware);
    if ctx.errors.is_empty() {
        Ok(items)
    } else {
        Err(Error(std::mem::take(&mut ctx.errors)))
    }
}

/// What a saved-data layer's messages call the layers below it.
const BELOW_SAVED: &str = "the config and its includes";

/// The saved data of the top-level config `path` (`saved_data`), read
/// into `map` as a layer when the file (or its text in `overrides`)
/// exists: checked alone as an
/// included file is; it takes no `include`.
fn read_saved_data(
    path: &Path,
    overrides: &kiseki_kdl::Overrides,
    map: &mut kiseki_kdl::SourceMap,
) -> Result<Option<Vec<kiseki_kdl::kdl::KdlNode>>, Error> {
    let p = saved_data::path_for(path);
    let read = match overrides.get(&p) {
        Some(s) => Ok(s.to_string()),
        None => std::fs::read_to_string(&p),
    };
    let src = match read {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error(vec![Diagnostic::file(
                &p,
                format!("cannot read the saved data: {e}"),
                None,
            )]));
        }
    };
    let mut doc = map.parse(&p, &src).map_err(Error)?;
    // Empty or only comments (every block deleted): no saved data.
    if doc.nodes().is_empty() {
        return Ok(None);
    }
    let base = map.files().last().map_or(0, |f| f.base);
    let mut ctx = Ctx::with_map(map.clone());
    let (includes, layer) = parse::file_head(&mut ctx, std::mem::take(doc.nodes_mut()), base, true);
    for (_, off) in &includes {
        ctx.err_help(
            *off,
            "the saved data takes no `include`",
            Some(
                "it is loaded after the config and all its includes: include files from the config",
            ),
        );
    }
    for n in layer.iter().filter(|n| {
        let t = n.name().value();
        let removed = || n.get(0).and_then(|v| v.as_string());
        t == overlay::NODE || (t == "remove" && removed() == Some(overlay::NODE))
    }) {
        ctx.err_help(
            n.span().offset(),
            "the saved data takes no `overlay`",
            Some("write overlays in the config or a file it includes"),
        );
    }
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    Ok(Some(layer))
}

/// A board mode layer: its device children (and a `remove` of one) go
/// into a `device "<device>"` node, which the merge puts into the base's
/// device; their spans stay, so diagnostics name the layer's lines.
fn in_device(layer: Vec<kiseki_kdl::kdl::KdlNode>, device: &str) -> Vec<kiseki_kdl::kdl::KdlNode> {
    use kiseki_kdl::kdl::{KdlEntry, KdlNode};
    let child = |n: &KdlNode| {
        let t = n.name().value();
        let removed = || {
            n.entries()
                .iter()
                .find(|e| e.name().is_none())
                .and_then(|e| e.value().as_string())
        };
        DEVICE_CHILD_NAMES.contains(&t)
            || (t == "remove" && removed().is_some_and(|r| DEVICE_CHILD_NAMES.contains(&r)))
    };
    let (kids, mut rest): (Vec<_>, Vec<_>) = layer.into_iter().partition(child);
    let Some(first) = kids.first() else {
        return rest;
    };
    let mut d = KdlNode::new("device");
    d.set_span(first.span());
    d.push(KdlEntry::new(device));
    d.ensure_children().nodes_mut().extend(kids);
    rest.insert(0, d);
    rest
}

/// Merge `layers`, then the saved data `saved` (last), into one tree, the
/// `overlay` nodes apart.
fn merge_all(
    ctx: &mut Ctx<'_>,
    layers: Vec<Vec<kiseki_kdl::kdl::KdlNode>>,
    saved: Option<Vec<kiseki_kdl::kdl::KdlNode>>,
    below: &str,
) -> Result<Merged, Error> {
    let mut merged = Vec::new();
    let mut overridden = Vec::new();
    for layer in layers {
        kiseki_kdl::merge_layer(ctx, &parse::MERGE_RULES, &mut merged, layer, below);
    }
    let (overlays, mut nodes): (Vec<_>, Vec<_>) = merged
        .into_iter()
        .partition(|n| n.name().value() == overlay::NODE);
    let has_saved = saved.is_some();
    if let Some(layer) = saved {
        let own = nodes.clone();
        let from = layer.first().map_or(usize::MAX, |n| n.span().offset());
        kiseki_kdl::merge_layer(ctx, &parse::MERGE_RULES, &mut nodes, layer, BELOW_SAVED);
        overridden = saved_data::overridden(ctx, &parse::MERGE_RULES, &own, &nodes, from);
    }
    if !ctx.errors.is_empty() {
        return Err(Error(std::mem::take(&mut ctx.errors)));
    }
    Ok(Merged {
        nodes,
        overlays,
        overridden,
        has_saved,
    })
}

/// Read `path` into `map`, its includes first (recursively), and push each
/// file's layer to `layers` in merge order.
fn read_files(
    path: &Path,
    stack: &mut Vec<PathBuf>,
    opts: &LoadOptions,
    map: &mut kiseki_kdl::SourceMap,
    layers: &mut Vec<Vec<kiseki_kdl::kdl::KdlNode>>,
) -> Result<(), Error> {
    let src = opts.overrides.read_to_string(path).map_err(|e| {
        Error(vec![Diagnostic::file(
            path,
            format!("cannot read printer config: {e}"),
            None,
        )])
    })?;
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut doc = map.parse(path, &src).map_err(Error)?;
    if stack.is_empty() && doc.nodes().is_empty() {
        return Err(empty_config(path));
    }
    let base = map.files().last().map_or(0, |f| f.base);
    let mut ctx = Ctx::with_map(map.clone());
    let (includes, layer) = parse::file_head(&mut ctx, std::mem::take(doc.nodes_mut()), base, true);
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let places = opts.include_places(&dir);
    for (inc, off) in &includes {
        let p = match search::include_file_in(inc, &places, &|p| opts.overrides.is_file(p)) {
            Ok(p) => p,
            Err(search::NotFound::Absolute) => {
                ctx.err_help(
                    *off,
                    format!("`include \"{inc}\"` is an absolute path"),
                    Some("write the path relative to this file (or to an `--include-dir`): configs stay relocatable"),
                );
                return Err(Error(ctx.errors));
            }
            Err(search::NotFound::Places(places)) => {
                ctx.err_help(
                    *off,
                    format!("included file `{inc}` not found"),
                    Some(format!(
                        "searched, in order: {}",
                        search::show_files(&places)
                    )),
                );
                return Err(Error(ctx.errors));
            }
        };
        let pc = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if pc == canon || stack.contains(&pc) {
            let mut chain: Vec<String> = stack.iter().map(|s| s.display().to_string()).collect();
            chain.push(canon.display().to_string());
            chain.push(pc.display().to_string());
            ctx.err(*off, format!("`include` cycle: {}", chain.join(" -> ")));
            return Err(Error(ctx.errors));
        }
        if stack.len() >= MAX_INCLUDE_DEPTH {
            ctx.err(
                *off,
                format!("includes nested deeper than {MAX_INCLUDE_DEPTH}"),
            );
            return Err(Error(ctx.errors));
        }
        // A file is one layer of a config: read twice, its nodes would
        // merge over the files between, and a load could be made to read
        // a large file thousands of times.
        if map
            .files()
            .iter()
            .any(|f| std::fs::canonicalize(&f.file).unwrap_or_else(|_| f.file.clone()) == pc)
        {
            ctx.err_help(
                *off,
                format!("`{inc}` is included a second time in this config"),
                Some("include each file once"),
            );
            return Err(Error(ctx.errors));
        }
        stack.push(canon.clone());
        let below = read_files(&p, stack, opts, map, layers);
        stack.pop();
        below?;
    }
    layers.push(layer);
    Ok(())
}

/// The error of a printer config with no printer in it: no node at all
/// (an empty or comment-only file, the one the installer creates), or only
/// `format-version` and includes that add nothing. One message saying what
/// to do, in place of a list of everything missing.
fn empty_config(path: &Path) -> Error {
    Error(vec![Diagnostic::file(
        path,
        format!("{EMPTY_CONFIG}: this printer config is empty"),
        Some(
            "below `format-version 1`, `include` the shipped config of your printer \
             (`include \"printers/<name>.kdl\"`, from the `configs/printers/` directory of the \
             release package or the repository) and set what differs on yours, or write a \
             config of your own; the user guide's \"Printer configuration\" chapter explains it"
                .into(),
        ),
    )])
}

// ------------------------------------------------------------------ firmware view

/// The eddy probe as a firmware image sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareProbe {
    /// Index of the device it is on.
    pub device: usize,
    /// Probe name.
    pub name: String,
    /// The bus.
    pub bus: eddy_probe::EddyProbeBusConfig,
    /// The bus's `scl=` and `sda=` as written (resource part, `EXP1.4` or
    /// `@PB8`), when the bus is on pins; the image records them.
    pub pin_refs: Option<(String, String)>,
    /// Where the `eddy-probe` node is.
    pub origin: Origin,
}

/// A `neopixel` node as a firmware image sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareNeopixel {
    /// Index of the device it is on.
    pub device: usize,
    /// Chain name.
    pub name: String,
    /// Where the node is.
    pub origin: Origin,
}

/// A register-bus driver module in a board socket as a firmware image sees
/// it: one entry of the `socket-modules` build option
///.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareModule {
    /// Index of the device it is on.
    pub device: usize,
    /// The socket's motor index (board order).
    pub motor: u8,
    /// The socket's board stepper name.
    pub socket: String,
    /// The module.
    pub kind: kiseki_board::build_options::SocketModuleKind,
    /// TMC2209 address (0 for a TMC5160).
    pub address: u8,
    /// Where it was named: the stepper (printer config) or the board-mode
    /// `firmware { socket-modules }` key.
    pub origin: Origin,
}

/// The register-bus module of a socket that Kiseki configures: a TMC2209
/// on a socket with a line, a TMC5160 on a socket with a line and an SPI
/// bus, each with its sense resistor; `None` for a `plain` module, no
/// module, or a socket that cannot carry it. The full load's and the
/// firmware view's one rule.
fn socket_tmc(
    module: Option<&DriverModule>,
    bs: &kiseki_board::model::Stepper,
) -> Option<(ModuleKind, u8, f64)> {
    let sock = bs
        .driver
        .as_ref()
        .filter(|d| d.kind == DriverKind::Socket)?;
    let m = module?;
    match m.kind {
        ModuleKind::Tmc2209 if sock.comm_pin.is_some() => {
            m.sense_ohm.map(|s| (m.kind, m.address, s))
        }
        ModuleKind::Tmc5160 if sock.comm_pin.is_some() && sock.spi.is_some() => {
            m.sense_ohm.map(|s| (m.kind, 0, s))
        }
        _ => None,
    }
}

fn build_option_kind(k: ModuleKind) -> Option<kiseki_board::build_options::SocketModuleKind> {
    use kiseki_board::build_options::SocketModuleKind as K;
    match k {
        ModuleKind::Tmc2209 => Some(K::Tmc2209),
        ModuleKind::Tmc5160 => Some(K::Tmc5160),
        ModuleKind::Plain => None,
    }
}

/// `firmware { unused-motors }` naming a motor a stepper uses (`used`:
/// device, motor index, stepper name): the full load's and the firmware
/// view's one error, at the `unused-motors` line. Names that are no board
/// stepper are `cargo fw`'s to refuse.
fn unused_motors_in_use(e: &mut Errs, devices: &[DeviceConfig], used: &[(usize, u8, &str)]) {
    for (di, d) in devices.iter().enumerate() {
        let Some(s) = &d.firmware.unused_motors else {
            continue;
        };
        for name in &s.value {
            let Some(index) = d.board.motor_index(name) else {
                continue;
            };
            if let Some((_, _, stepper)) = used.iter().find(|u| u.0 == di && u.1 == index) {
                e.at(
                    &s.origin,
                    format!(
                        "device `{}`: `unused-motors` names motor `{name}`, which stepper `{stepper}` uses",
                        d.name
                    ),
                    Some(
                        "a motor no stepper uses is left unused by the image anyway; \
                         remove it from `unused-motors` or move the stepper"
                            .into(),
                    ),
                );
            }
        }
    }
}

/// A `driver "<module>"` line on a stepper whose board stepper is no
/// socket: the full load's and the firmware view's one error.
#[allow(clippy::too_many_arguments)]
fn module_without_socket(
    e: &mut Errs,
    stepper: &str,
    origin: &Origin,
    module: Option<&DriverModule>,
    res_name: &str,
    bs: &kiseki_board::model::Stepper,
) {
    if module.is_none()
        || bs
            .driver
            .as_ref()
            .is_some_and(|d| d.kind == DriverKind::Socket)
    {
        return;
    }
    e.at(
        origin,
        format!(
            "stepper `{stepper}`: `driver` names a module, but board stepper `{res_name}` has {}",
            if bs.driver.is_some() {
                "a soldered driver"
            } else {
                "no driver socket"
            }
        ),
        Some("remove the `driver` line; the board file describes this driver".into()),
    );
}

/// What [`PrinterConfig::load_firmware`] returns.
#[derive(Clone, Debug)]
pub struct FirmwareView {
    /// The file named on load.
    pub file: PathBuf,
    /// Devices.
    pub devices: Vec<DeviceConfig>,
    /// The eddy probe, if the config has one.
    pub eddy_probe: Option<FirmwareProbe>,
    /// Addressable LED chains.
    pub neopixels: Vec<FirmwareNeopixel>,
    /// Accelerometers (each device's image reads the one it carries).
    pub accelerometers: Vec<accelerometer::AccelerometerConfig>,
    /// RTD converters (`rtd`), in channel order per device.
    pub rtds: Vec<RtdConfig>,
    /// Which sensor each channel of a device's thermal report is, per
    /// device.
    pub channels: Vec<kiseki_board::rtd::Channels>,
    /// Load cells (each device's image reads the one it carries).
    pub load_cells: Vec<load_cell::LoadCellConfig>,
    /// The declared SPI buses (`spi-bus`): each opens its device's SPI
    /// bus (build option `spi-bus`).
    pub spi_buses: Vec<SpiBusConfig>,
    /// The declared I2C buses (`i2c-bus`): each opens its device's I2C bus
    /// (build option `i2c-bus`).
    pub i2c_buses: Vec<I2cBusConfig>,
    /// The register-bus modules in board sockets, from the steppers'
    /// `driver` lines (or board mode's `firmware { socket-modules }`), in
    /// device then board motor order (build option `socket-modules`).
    pub socket_modules: Vec<FirmwareModule>,
    /// `(device, motor index)` of every motor a stepper uses: the others
    /// are left unused (inert) by the image, except in board mode.
    pub motors_used: Vec<(usize, u8)>,
    /// Made by `cargo fw build --board ID`: no stepper, every motor kept.
    pub board_mode: bool,
    /// Analyser mirror pins (`stepper-mirror`): build option `step-mirror`
    /// of their device.
    pub stepper_mirror: Option<stepper_mirror::StepperMirrorConfig>,
    /// The motor groups (`docs/config.md` "Motor groups"): a printer
    /// config's kinematics roles of two or more steppers without
    /// `group=#false`, or board mode's `firmware { motor-groups }`; build
    /// option `motor-groups` of a device whose step output carries groups
    /// (`firmware_options::carries_motor_groups`).
    pub motor_groups: Vec<FirmwareMotorGroup>,
}

/// A motor group as the firmware build sees it: the members' board motor
/// indices on one device.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareMotorGroup {
    /// Index of the device it is on.
    pub device: usize,
    /// The members' motor indices (board order, the leader first).
    pub motors: Vec<u8>,
    /// What declares it: ``kinematics role `z` `` or the board-mode key.
    pub what: String,
    /// Where it is declared (the role's line, or the firmware node's key).
    pub origin: Origin,
}

/// `board_mode`: the config was made by `cargo fw build --board ID`; a link
/// needs no `path=`, `interface=` or `id=` there (none reaches the image).
/// One namespace per printer config (user decision 2026-12-02): every
/// named top-level node, after include/replace/remove layering. A macro
/// that a later one overrides has the name `rename-previous=` gives it.
fn namespace_errors(items: &[Item]) -> Vec<Diagnostic> {
    let mut named: Vec<kiseki_kdl::NamedNode<'_>> = Vec::new();
    for (n, i) in items.iter().enumerate() {
        let overridden = |name: &str| {
            i.ty == macros::NODE
                && items[n + 1..]
                    .iter()
                    .any(|j| j.ty == macros::NODE && j.name.as_deref() == Some(name))
        };
        if let Some(name) = i.name.as_deref().filter(|name| !overridden(name)) {
            named.push(kiseki_kdl::NamedNode {
                ty: i.ty,
                name,
                origin: &i.origin,
            });
        }
        if let Top::Macro(m) = &i.top
            && let Some((name, origin)) = &m.rename_previous
        {
            named.push(kiseki_kdl::NamedNode {
                ty: i.ty,
                name,
                origin,
            });
        }
    }
    kiseki_kdl::check_namespace(&named, "printer config", |_| None)
}

fn build_firmware(
    path: &Path,
    items: Vec<Item>,
    opts: &LoadOptions,
    board_mode: bool,
) -> Result<FirmwareView, Error> {
    if items.is_empty() && !board_mode {
        return Err(empty_config(path));
    }
    let mut e = Errs::new(&items);
    let config_dir = search::dir_of(path);
    let file_origin = Origin {
        file: path.to_path_buf(),
        line: 1,
        column: 1,
    };
    let (mut raw_devices, mut raw_neopixels, mut raw_probes) = (Vec::new(), Vec::new(), Vec::new());
    let mut raw_buses = Vec::new();
    let mut raw_accels = Vec::new();
    let mut raw_load_cells = Vec::new();
    let mut raw_rtds = Vec::new();
    let mut raw_spi = Vec::new();
    let mut raw_steppers = Vec::new();
    let mut raw_mirror = None;
    let mut sensor_uses: Vec<(String, Ref)> = Vec::new();
    let mut raw_roles: Vec<RawRole> = Vec::new();
    let mut raw_toolheads: Vec<RawToolhead> = Vec::new();
    for it in items {
        match it.top {
            Top::Device(d) => raw_devices.push((*d, it.origin)),
            Top::Kinematics(k) => raw_roles = k.roles,
            Top::Toolhead(t) => raw_toolheads.push(t),
            Top::Stepper(s) => raw_steppers.push(s),
            Top::StepperMirror(m) => raw_mirror = Some(m),
            Top::SpiBus(b) => raw_spi.push(b),
            Top::Neopixel(n) => raw_neopixels.push(n),
            Top::EddyProbe(p) => raw_probes.push(p),
            Top::I2cBus(b) => raw_buses.push(b),
            Top::Accelerometer(a) => raw_accels.push(a),
            Top::Rtd(r) => raw_rtds.push(r),
            Top::LoadCell(l) => raw_load_cells.push(l),
            Top::Skipped(Some(r)) => {
                let name = it.name.unwrap_or_default();
                sensor_uses.push((format!("{} `{name}`", it.ty), r));
            }
            _ => {}
        }
    }
    // A toolhead extruder's `stepper` line is role `e`, as in the full load.
    raw_roles.extend(extruder_roles(&raw_toolheads));
    let failed_devices: Vec<String> = raw_devices.iter().map(|(d, _)| d.name.clone()).collect();
    let devices = build_devices(
        raw_devices,
        &config_dir,
        opts,
        &file_origin,
        board_mode,
        &mut e,
    );
    for (node, r) in &sensor_uses {
        thermal::refuse_board_rtd(&mut e, &devices, node, r);
    }
    let dev_names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
    let mut find = |e: &mut Errs, r: &Ref| -> Option<usize> {
        let i = devices.iter().position(|d| d.name == r.device);
        if i.is_none() && !failed_devices.contains(&r.device) {
            e.at(
                &r.origin,
                format!("no device named `{}`", r.device),
                Some(format!(
                    "{}devices: {}",
                    kiseki_kdl::did_you_mean(&r.device, dev_names.iter().map(String::as_str)),
                    dev_names.join(", ")
                )),
            );
        }
        i
    };
    // Pin claims (two users of one pin) are the full load's check.
    let mut no_claim = |_: &mut Errs, _: &Origin, _: usize, _: &str, _: String| {};
    let neopixels = neopixel::resolve(
        &devices,
        &mut find,
        &mut no_claim,
        &[],
        raw_neopixels,
        &mut e,
    )
    .into_iter()
    .map(|n| FirmwareNeopixel {
        device: n.device,
        name: n.name,
        origin: n.origin,
    })
    .collect();
    let buses = i2c_bus::resolve(&devices, &mut find, raw_buses, &mut e);
    let mut eddy = None;
    for (i, mut r) in raw_probes.into_iter().enumerate() {
        if i > 0 {
            e.at(&r.origin, "only one `eddy probe` is supported", None);
            continue;
        }
        if !eddy_probe::merge_board_probe(&devices, &mut find, &mut r, true, &mut e) {
            continue;
        }
        if let Some(pb) = eddy_probe::resolve_bus(&mut find, &mut no_claim, &buses, &r, &mut e) {
            eddy = Some(FirmwareProbe {
                device: pb.device,
                name: r.name().to_string(),
                bus: pb.bus,
                pin_refs: pb.pin_refs,
                origin: r.origin.clone(),
            });
        }
    }
    let rtd_buses: Vec<String> = raw_rtds
        .iter()
        .map(|r: &rtd::RawRtd| r.bus.0.clone())
        .collect();
    let spi_buses = spi_bus::resolve(&devices, &mut find, &rtd_buses, raw_spi, &mut e);
    let accelerometers = accelerometer::resolve_sensors(
        &devices, &mut find, &spi_buses, &rtd_buses, raw_accels, &mut e,
    );
    // The Z motors' devices, as far as the config names them (the full
    // load checks the steppers themselves).
    let z_devices: Vec<usize> = raw_roles
        .iter()
        .filter(|r| r.role == "z")
        .flat_map(|r| r.steppers.iter())
        .filter_map(|(n, _)| raw_steppers.iter().find(|s| &s.name == n))
        .filter_map(|s| s.motor.as_ref())
        .filter_map(|m| devices.iter().position(|d| d.name == m.device))
        .collect();
    let load_cells = load_cell::resolve(&devices, &mut find, &z_devices, raw_load_cells, &mut e);
    // A TMC5160 names its declared SPI bus, as in the full load: an image
    // is not built for a config the host refuses for it. The motor a
    // stepper uses and its socket's module are the image's (the driver
    // table); a module on a board stepper that is no socket is refused as
    // in the full load. The rest of a stepper is the full load's check.
    let mut socket_modules: Vec<FirmwareModule> = Vec::new();
    let mut motors_used: Vec<(usize, u8, String, Origin)> = Vec::new();
    let stepper_names: Vec<String> = raw_steppers.iter().map(|s| s.name.clone()).collect();
    for s in raw_steppers {
        let Some(mref) = &s.motor else { continue };
        let Some(di) = find(&mut e, mref) else {
            continue;
        };
        let board = &devices[di].board;
        let Some(res) = board.resource(&mref.resource) else {
            continue;
        };
        let ResourceKind::Stepper(bs) = &res.kind else {
            continue;
        };
        let Some(index) = board.motor_index(&res.name) else {
            continue;
        };
        if let Some((_, _, other, _)) = motors_used.iter().find(|u| u.0 == di && u.1 == index) {
            e.at(
                &s.origin,
                format!(
                    "stepper `{}` uses motor `{}:{}`, already used by stepper `{other}`",
                    s.name, devices[di].name, res.name
                ),
                None,
            );
            continue;
        }
        motors_used.push((di, index, s.name.clone(), s.origin.clone()));
        module_without_socket(&mut e, &s.name, &s.origin, s.module.as_ref(), &res.name, bs);
        if let Some((kind, address, _)) = socket_tmc(s.module.as_ref(), bs)
            && let Some(kind) = build_option_kind(kind)
        {
            socket_modules.push(FirmwareModule {
                device: di,
                motor: index,
                socket: res.name.clone(),
                kind,
                address,
                origin: s.origin.clone(),
            });
        }
        let socket_5160 = bs.driver.as_ref().is_some_and(|d| {
            d.kind == DriverKind::Socket && d.comm_pin.is_some() && d.spi.is_some()
        }) && s
            .module
            .as_ref()
            .is_some_and(|m| m.kind == ModuleKind::Tmc5160);
        spi_bus::check_stepper_bus(
            &mut e,
            &s.name,
            &s.origin,
            board,
            di,
            &devices[di].name,
            &res.name,
            bs,
            socket_5160,
            s.spi_bus.as_ref(),
            &spi_buses,
        );
    }
    unused_motors_in_use(
        &mut e,
        &devices,
        &motors_used
            .iter()
            .map(|u| (u.0, u.1, u.2.as_str()))
            .collect::<Vec<_>>(),
    );
    // Board mode has no printer steppers: a mirror's `stepper` names a
    // board motor of the one device.
    let mirror_steppers: Vec<(String, usize, u8)> = if board_mode {
        devices
            .iter()
            .enumerate()
            .flat_map(|(di, d)| {
                d.board
                    .steppers()
                    .enumerate()
                    .map(move |(i, (r, _))| (r.name.clone(), di, i as u8))
            })
            .collect()
    } else {
        motors_used
            .iter()
            .map(|u| (u.2.clone(), u.0, u.1))
            .collect()
    };
    let stepper_mirror = stepper_mirror::resolve(
        &devices,
        &mut find,
        &mut no_claim,
        &mirror_steppers
            .iter()
            .map(|u| (u.0.as_str(), u.1, u.2))
            .collect::<Vec<_>>(),
        &stepper_names,
        raw_mirror,
        &mut e,
    );
    // Board mode names the socket modules in the firmware node (user
    // decision 2026-12-08), each checked as a config's module is (the
    // loader refuses the key outside board mode).
    if board_mode {
        for (di, d) in devices.iter().enumerate() {
            if let Some(sm) = &d.firmware.socket_modules {
                board_mode_modules(&mut e, di, d, sm, &mut socket_modules);
            }
        }
    }
    // Board mode drives every motor but the ones it is told to leave.
    let rtd_motors: Vec<(usize, String, String)> = if board_mode {
        devices
            .iter()
            .enumerate()
            .flat_map(|(di, d)| {
                let unused = d.firmware.unused_motors.as_ref();
                d.board
                    .steppers()
                    .filter(move |(r, _)| !unused.is_some_and(|u| u.value.contains(&r.name)))
                    .map(move |(r, _)| (di, r.name.clone(), String::new()))
            })
            .collect()
    } else {
        motors_used
            .iter()
            .filter_map(|u| {
                let (r, _) = devices[u.0].board.steppers().nth(usize::from(u.1))?;
                Some((u.0, r.name.clone(), format!("stepper `{}`", u.2)))
            })
            .collect()
    };
    let (rtds, channels) = rtd::resolve(
        &devices,
        &mut find,
        &mut no_claim,
        &spi_buses,
        &rtd_motors,
        &accelerometers,
        &rtd::thermistors_used(&devices, sensor_uses.iter().map(|(_, r)| r)),
        raw_rtds,
        &mut e,
    );
    socket_modules.sort_by_key(|m| (m.device, m.motor));
    let motor_groups = if board_mode {
        board_mode_groups(&mut e, &devices)
    } else {
        firmware_groups(&raw_roles, &motors_used)
    };
    for (di, d) in devices.iter().enumerate() {
        let with: Vec<u8> = socket_modules
            .iter()
            .filter(|m| m.device == di)
            .map(|m| m.motor)
            .collect();
        check_comm_pin_idle(&mut e, d, &with);
    }
    if e.0.is_empty() {
        Ok(FirmwareView {
            file: path.to_path_buf(),
            devices,
            eddy_probe: eddy,
            neopixels,
            accelerometers,
            rtds,
            channels,
            load_cells,
            spi_buses,
            i2c_buses: buses,
            socket_modules,
            motors_used: motors_used.into_iter().map(|u| (u.0, u.1)).collect(),
            board_mode,
            stepper_mirror,
            motor_groups,
        })
    } else {
        Err(Error(e.0))
    }
}

/// The motor groups of a printer config as the firmware view resolves
/// them: every kinematics role of two or more steppers without
/// `group=#false` whose steppers each resolve to a motor, are named by
/// that role only, sit on one device and are motors 0 to 7. The full
/// load's rules (`motor_group::resolve`) refuse every other grouped role
/// with an error, and also unequal microsteps per mm, which this view
/// does not read (a config refused for it builds no image the host
/// accepts).
fn firmware_groups(
    roles: &[RawRole],
    motors_used: &[(usize, u8, String, Origin)],
) -> Vec<FirmwareMotorGroup> {
    let mut out = Vec::new();
    for r in roles.iter().filter(|r| r.group && r.steppers.len() >= 2) {
        let mut motors: Vec<(usize, u8)> = Vec::new();
        for (n, _) in &r.steppers {
            let roles_of = roles
                .iter()
                .filter(|q| q.steppers.iter().any(|(m, _)| m == n))
                .count();
            if let Some(u) = motors_used.iter().find(|u| &u.2 == n)
                && roles_of == 1
                && !motors.contains(&(u.0, u.1))
            {
                motors.push((u.0, u.1));
            }
        }
        let Some(&(device, _)) = motors.first() else {
            continue;
        };
        if motors.len() != r.steppers.len()
            || motors
                .iter()
                .any(|m| m.0 != device || m.1 > motor_group::MAX_MEMBER_INDEX)
        {
            continue;
        }
        let mut motors: Vec<u8> = motors.into_iter().map(|m| m.1).collect();
        motors.sort_unstable();
        out.push(FirmwareMotorGroup {
            device,
            motors,
            what: r.label.clone(),
            origin: r.origin.clone(),
        });
    }
    out
}

/// Board mode's `firmware { motor-groups "M3+M4+M5" ... }`: each argument
/// a group of two or more board motors, `+` between them, each motor 0 to
/// 7 of the board and in one group at most.
fn board_mode_groups(e: &mut Errs, devices: &[DeviceConfig]) -> Vec<FirmwareMotorGroup> {
    let mut out = Vec::new();
    for (di, d) in devices.iter().enumerate() {
        let Some(mg) = &d.firmware.motor_groups else {
            continue;
        };
        let mut seen: Vec<u8> = Vec::new();
        for g in &mg.value {
            let names: Vec<&str> = g
                .split('+')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .collect();
            let mut motors = Vec::new();
            let mut ok = true;
            for n in &names {
                match d.board.motor_index(n) {
                    None => {
                        let all: Vec<String> =
                            d.board.steppers().map(|(r, _)| r.name.clone()).collect();
                        e.at(
                            &mg.origin,
                            format!("`motor-groups`: board {} has no motor `{n}`", d.board.id),
                            Some(format!(
                                "{}motors: {}",
                                kiseki_kdl::did_you_mean(n, all.iter().map(String::as_str)),
                                all.join(", ")
                            )),
                        );
                        ok = false;
                    }
                    Some(i) if i > motor_group::MAX_MEMBER_INDEX => {
                        e.at(
                            &mg.origin,
                            format!(
                                "`motor-groups`: motor `{n}` is motor {i} of board {}; motor groups hold motors 0 to {}",
                                d.board.id,
                                motor_group::MAX_MEMBER_INDEX
                            ),
                            None,
                        );
                        ok = false;
                    }
                    Some(i) if seen.contains(&i) || motors.contains(&i) => {
                        e.at(
                            &mg.origin,
                            format!("`motor-groups`: motor `{n}` is in two groups or named twice"),
                            None,
                        );
                        ok = false;
                    }
                    Some(i) => motors.push(i),
                }
            }
            if ok && motors.len() < 2 {
                e.at(
                    &mg.origin,
                    format!("`motor-groups`: group `{g}` has fewer than two motors"),
                    Some("write a group as its motors joined by `+`: \"M3+M4+M5\"".into()),
                );
                ok = false;
            }
            if !ok {
                continue;
            }
            seen.extend(&motors);
            motors.sort_unstable();
            out.push(FirmwareMotorGroup {
                device: di,
                motors,
                what: "`motor-groups` of the firmware node".into(),
                origin: mg.origin.clone(),
            });
        }
    }
    out
}

/// Board mode's `firmware { socket-modules "M1=tmc2209" ... }` of device
/// `di`: each entry a board socket with a line, an SPI bus on the socket
/// for a `tmc5160`, a TMC2209 address 0 to 3, each socket once and not
/// named by a stepper as well.
fn board_mode_modules(
    e: &mut Errs,
    di: usize,
    d: &DeviceConfig,
    sm: &Setting<Vec<String>>,
    out: &mut Vec<FirmwareModule>,
) {
    use kiseki_board::build_options::{SocketModule, SocketModuleKind};
    let board = &d.board;
    let sockets: Vec<&str> = board
        .steppers()
        .filter(|(_, s)| {
            s.driver
                .as_ref()
                .is_some_and(|d| d.kind == DriverKind::Socket)
        })
        .map(|(r, _)| r.name.as_str())
        .collect();
    for entry in &sm.value {
        let m = match SocketModule::parse(entry) {
            Ok(m) => m,
            Err(why) => {
                e.at(&sm.origin, format!("`socket-modules`: {why}"), None);
                continue;
            }
        };
        let (Some(index), Some(ResourceKind::Stepper(bs))) = (
            board.motor_index(&m.motor),
            board.resource(&m.motor).map(|r| &r.kind),
        ) else {
            e.at(
                &sm.origin,
                format!(
                    "`socket-modules`: board {} has no stepper `{}`",
                    board.id, m.motor
                ),
                Some(format!(
                    "{}sockets on this board: {}",
                    kiseki_kdl::did_you_mean(&m.motor, sockets.iter().copied()),
                    if sockets.is_empty() {
                        "none".to_string()
                    } else {
                        sockets.join(", ")
                    }
                )),
            );
            continue;
        };
        let why = match bs.driver.as_ref() {
            Some(drv) if drv.kind != DriverKind::Socket => Some("has a soldered driver".to_string()),
            None => Some("has no driver socket".to_string()),
            Some(drv) if drv.comm_pin.is_none() => {
                Some("is a socket without a line (`comm-pin`) on this board".to_string())
            }
            Some(drv) if m.kind == SocketModuleKind::Tmc5160 && drv.spi.is_none() => Some(
                "has no SPI bus on this board (a TMC5160 module needs the socket's `spi-bus` in the board file)"
                    .to_string(),
            ),
            Some(_) => None,
        };
        if let Some(why) = why {
            e.at(
                &sm.origin,
                format!(
                    "`socket-modules`: `{}`: board stepper `{}` {why}",
                    m.render(),
                    m.motor
                ),
                None,
            );
            continue;
        }
        if out.iter().any(|o| o.device == di && o.motor == index) {
            e.at(
                &sm.origin,
                format!("`socket-modules`: socket `{}` is named twice", m.motor),
                None,
            );
            continue;
        }
        out.push(FirmwareModule {
            device: di,
            motor: index,
            socket: m.motor.clone(),
            kind: m.kind,
            address: m.address,
            origin: sm.origin.clone(),
        });
    }
}

/// `firmware { comm-pin-idle "M2=low" ... }` of device `di` (the full
/// load's and the firmware view's one check): each entry names a board
/// socket with a comm pin that no module of the table uses
/// (`with_module`: the motor indices that have one), with a known state, each socket once. What needs the image (the
/// SPI bus it opens, a pin another feature claims) is `cargo fw`'s
/// and the full load's claim. Returns the entries that passed: (socket
/// name, comm pin).
fn check_comm_pin_idle(
    e: &mut Errs,
    d: &DeviceConfig,
    with_module: &[u8],
) -> Vec<(String, String, Origin)> {
    use kiseki_board::build_options::parse_comm_pin_idle;
    let Some(ci) = &d.firmware.comm_pin_idle else {
        return Vec::new();
    };
    let board = &d.board;
    let sockets: Vec<&str> = board
        .steppers()
        .filter(|(_, s)| {
            s.driver
                .as_ref()
                .is_some_and(|d| d.kind == DriverKind::Socket && d.comm_pin.is_some())
        })
        .map(|(r, _)| r.name.as_str())
        .collect();
    let mut out: Vec<(String, String, Origin)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for entry in &ci.value {
        let (motor, state) = match parse_comm_pin_idle(entry).map(|mut v| v.pop()) {
            Ok(Some(x)) => x,
            Ok(None) => {
                e.at(
                    &ci.origin,
                    "`comm-pin-idle`: an empty entry (expected `<socket>=<state>`)",
                    None,
                );
                continue;
            }
            Err(why) => {
                e.at(&ci.origin, format!("`comm-pin-idle`: {why}"), None);
                continue;
            }
        };
        let (Some(index), Some(ResourceKind::Stepper(bs))) = (
            board.motor_index(&motor),
            board.resource(&motor).map(|r| &r.kind),
        ) else {
            e.at(
                &ci.origin,
                format!(
                    "`comm-pin-idle`: board {} has no stepper `{motor}`",
                    board.id
                ),
                Some(format!(
                    "{}sockets with a comm pin on this board: {}",
                    kiseki_kdl::did_you_mean(&motor, sockets.iter().copied()),
                    if sockets.is_empty() {
                        "none".to_string()
                    } else {
                        sockets.join(", ")
                    }
                )),
            );
            continue;
        };
        let why = match bs.driver.as_ref() {
            Some(drv) if drv.kind != DriverKind::Socket => Some(
                "has a soldered driver (a soldered driver's line is not a socket: an unused one stays pulled up)",
            ),
            None => Some("has no driver socket"),
            Some(drv) if drv.comm_pin.is_none() => {
                Some("is a socket without a line (`comm-pin`) on this board")
            }
            Some(_) if with_module.contains(&index) => Some(
                "has a register-bus module (`driver` on a stepper, or `socket-modules`): its line is that driver's",
            ),
            Some(_) => None,
        };
        if let Some(why) = why {
            e.at(
                &ci.origin,
                format!("`comm-pin-idle`: `{entry}`: board stepper `{motor}` {why}"),
                None,
            );
            continue;
        }
        if seen.contains(&motor) {
            e.at(
                &ci.origin,
                format!("`comm-pin-idle`: socket `{motor}` is named twice"),
                None,
            );
            continue;
        }
        if let Some(ohm) = bs.driver.as_ref().and_then(|d| d.comm_pull_up_ohm)
            && matches!(
                state,
                kiseki_board::build_options::CommPinIdle::Low
                    | kiseki_board::build_options::CommPinIdle::PullDown
            )
        {
            e.at(
                &ci.origin,
                format!(
                    "`comm-pin-idle`: `{entry}`: board {} puts a {ohm} ohm pull-up on socket `{motor}`'s line (`pull-up-ohm` in {}): `low` would sink about the line's pull-up current for the life of the image and `pull-down` is overpowered by it",
                    board.id,
                    d.board_file.display()
                ),
                Some("on this board only `pull-up` and `high` change anything (`pull-down`, `float` and `untouched` read high)".into()),
            );
            continue;
        }
        seen.push(motor.clone());
        if let Some(pin) = bs
            .driver
            .as_ref()
            .and_then(|d| d.comm_pin.as_ref())
            .map(|p| p.as_str().to_string())
        {
            out.push((motor, pin, ci.origin.clone()));
        }
    }
    out
}

// ------------------------------------------------------------------ build + validate

/// `link ... id-suffix="chip"`: the only kind, and `id=` must be the full
/// chip-suffixed id, `<prefix>-xxxx` (`xxxx` 4 lowercase hex digits, the
/// prefix at most 15 characters so the id fits 20).
fn check_id_suffix(e: &mut Errs, lo: &Origin, id: Option<&str>, suffix: &str) {
    use kiseki_proto::identity::{CHIP_SUFFIX_PREFIX_MAX, split_chip_suffixed_id};
    let how = "the full id: the image's prefix, `-`, and the first 4 hex digits of the board's Katapult CAN UUID \
               (e.g. UUID 1c5d71fffcd7 -> `id=\"trident-ebb36-1c5d\"`); `ks-device ... identify` prints a running board's UUID and chip suffix";
    if suffix != "chip" {
        e.at(
            lo,
            format!("`id-suffix=\"{suffix}\"`: the only suffix is \"chip\""),
            Some("`id-suffix=\"chip\"` builds the image with the id's prefix and lets each board append the first 4 hex digits of its Katapult CAN UUID".into()),
        );
        return;
    }
    match id {
        None => e.at(
            lo,
            "`id-suffix=\"chip\"` without `id=`",
            Some(format!("write {how}")),
        ),
        Some(id) if kiseki_proto::identity::is_valid_device_id(id) => {
            if split_chip_suffixed_id(id).is_none() {
                e.at(
                    lo,
                    format!(
                        "`id=\"{id}\"` with `id-suffix=\"chip\"`: it does not end in `-` and 4 lowercase hex digits"
                    ),
                    Some(format!("write {how}")),
                );
            }
        }
        // An invalid id has its own error; one too long for the suffix is
        // said here as well (a valid id always leaves the prefix room).
        Some(id) if id.len() > kiseki_proto::DEVICE_ID_MAX => e.at(
            lo,
            format!(
                "`id=\"{id}\"` with `id-suffix=\"chip\"`: the prefix may be at most {CHIP_SUFFIX_PREFIX_MAX} characters, \
                 so that `<prefix>-xxxx` fits {}",
                kiseki_proto::DEVICE_ID_MAX
            ),
            None,
        ),
        // An uppercase UUID copied from a tool: the generic charset error
        // is not enough of a hint.
        Some(id) if split_chip_suffixed_id(&id.to_ascii_lowercase()).is_some() => e.at(
            lo,
            format!("`id=\"{id}\"` with `id-suffix=\"chip\"`: write the chip suffix in lowercase"),
            Some(format!("`id=\"{}\"`", id.to_ascii_lowercase())),
        ),
        Some(_) => {}
    }
}

/// The diagnostics so far, and the config's names with their node types
/// (one namespace per config: a reference that finds the name on another
/// kind says what it found, [`Errs::found`]).
struct Errs(Vec<Diagnostic>, Vec<(String, &'static str)>);

impl Errs {
    fn new(items: &[Item]) -> Self {
        let kinds = items
            .iter()
            .filter_map(|i| Some((i.name.clone()?, i.ty)))
            .collect();
        Errs(namespace_errors(items), kinds)
    }

    fn at(&mut self, o: &Origin, msg: impl Into<String>, help: Option<String>) {
        self.0.push(o.diag(msg.into(), help));
    }

    /// `" (`name` is a <type>)"` when `name` names a node of the config
    /// (of a kind the reference did not want), else empty.
    fn found(&self, name: &str, wanted: &str) -> String {
        // A node of the wanted kind that is named here but did not resolve
        // failed to build (its own error is reported): no second claim.
        self.1
            .iter()
            .find(|(n, t)| n == name && *t != wanted)
            .map_or(String::new(), |(_, t)| {
                format!(" (`{name}` is {})", kiseki_kdl::a_kind(t))
            })
    }
}

/// Whether a device's `bridge` node fits its board and link (problems go to
/// `e`): the device is on a USB link, the board has the named CAN link, the
/// two links share no pin, and the interface name is one a network
/// interface can have. What depends on the chip (the bridge firmware exists
/// for the STM32H723, STM32H743 and STM32H750 only) is `firmware_options::refuse_unbuilt`'s to
/// refuse.
fn check_bridge(
    e: &mut Errs,
    board: &Board,
    chosen: &kiseki_board::model::Link,
    class: LinkClass,
    device: &str,
    b: &RawBridge,
) -> bool {
    let mut ok = true;
    if class != LinkClass::Usb {
        e.at(
            &b.origin,
            format!(
                "device `{device}`: `bridge` needs the device on its USB link (it is on `{}`): the bridge is a USB CAN interface beside the device's Kiseki tty",
                chosen.name
            ),
            None,
        );
        ok = false;
    }
    let can_links: Vec<&str> = board
        .links
        .iter()
        .filter(|l| matches!(l.kind, BoardLinkKind::Can { .. }))
        .map(|l| l.name.as_str())
        .collect();
    match board.links.iter().find(|l| l.name == b.link) {
        Some(l) => match (&l.kind, &chosen.kind) {
            (BoardLinkKind::Can { rx, tx, .. }, BoardLinkKind::Usb { dp, dm }) => {
                let shared: Vec<String> = [rx, tx]
                    .into_iter()
                    .filter(|p| *p == dp || *p == dm)
                    .map(ToString::to_string)
                    .collect();
                if !shared.is_empty() {
                    e.at(
                        &b.origin,
                        format!(
                            "device `{device}`: board {}'s link `{}` shares {} with its USB link `{}`: the board cannot run both",
                            board.id,
                            b.link,
                            shared.join(", "),
                            chosen.name
                        ),
                        None,
                    );
                    ok = false;
                }
            }
            (BoardLinkKind::Can { .. }, _) => {}
            _ => {
                e.at(
                    &b.origin,
                    format!(
                        "device `{device}`: board {}'s link `{}` is not a CAN link",
                        board.id, b.link
                    ),
                    Some(format!(
                        "the board's CAN links: {}",
                        if can_links.is_empty() {
                            "none".to_string()
                        } else {
                            can_links.join(", ")
                        }
                    )),
                );
                ok = false;
            }
        },
        None => {
            e.at(
                &b.origin,
                format!(
                    "device `{device}`: board {} has no link `{}` to bridge",
                    board.id, b.link
                ),
                Some(format!(
                    "{}the board's CAN links: {}",
                    kiseki_kdl::did_you_mean(&b.link, can_links.iter().copied()),
                    if can_links.is_empty() {
                        "none".to_string()
                    } else {
                        can_links.join(", ")
                    }
                )),
            );
            ok = false;
        }
    }
    let i = &b.interface;
    // Linux: 1 to 15 bytes, no `/`, `:` or white space, not `.` or `..`.
    if i.is_empty()
        || i.len() > 15
        || i == "."
        || i == ".."
        || i.chars().any(|c| c == '/' || c == ':' || c.is_whitespace())
    {
        e.at(
            &b.origin,
            format!("`interface=\"{i}\"` is not a network interface name"),
            Some("1 to 15 characters without `/`, `:` or spaces, e.g. `can0`".into()),
        );
        ok = false;
    }
    ok
}

/// The `device` nodes against the board files: one [`DeviceConfig`] each, or
/// the problems found in `e`.
fn build_devices(
    raw_devices: Vec<(RawDevice, Origin)>,
    config_dir: &Path,
    opts: &LoadOptions,
    file_origin: &Origin,
    board_mode: bool,
    e: &mut Errs,
) -> Vec<DeviceConfig> {
    let mut devices: Vec<DeviceConfig> = Vec::new();
    // One device id names one physical device.
    {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (d, _) in &raw_devices {
            if let Some(l) = &d.link
                && let Some(id) = &l.id
            {
                if let Some((_, other)) = seen.iter().find(|(i, _)| i == id) {
                    e.at(
                        &l.origin,
                        format!(
                            "device `{}` has `id=\"{id}\"`, already used by device `{other}`",
                            d.name
                        ),
                        Some("every device has its own id; `ks-device devices` lists them".into()),
                    );
                } else {
                    seen.push((id.as_str(), d.name.as_str()));
                }
            }
        }
        // A previous id names a board that is no longer a device of this
        // config under that id: another device's current id would make the
        // host-side warning ambiguous.
        let mut prevs: Vec<(&str, &str)> = Vec::new();
        for (d, _) in &raw_devices {
            if let Some(l) = &d.link
                && let Some(prev) = &l.previous_id
            {
                if let Some((_, other)) = prevs.iter().find(|(i, _)| i == prev) {
                    e.at(
                        &l.origin,
                        format!(
                            "device `{}` has `previous-id=\"{prev}\"`, already the previous id of device `{other}`",
                            d.name
                        ),
                        Some("one old id names one board; the host warning would be ambiguous".into()),
                    );
                } else {
                    prevs.push((prev.as_str(), d.name.as_str()));
                }
            }
            if let Some(l) = &d.link
                && let Some(prev) = &l.previous_id
                && let Some((_, other)) = seen.iter().find(|(i, n)| i == prev && *n != d.name)
            {
                e.at(
                    &l.origin,
                    format!(
                        "device `{}` has `previous-id=\"{prev}\"`, the current id of device `{other}`",
                        d.name
                    ),
                    None,
                );
            }
        }
    }
    for (d, origin) in raw_devices {
        let (bid, bo) = &d.board;
        let dirs = search::board_dirs(config_dir, &opts.board_dirs, opts.tree());
        if let Some(why) = search::bad_board_id(bid) {
            e.at(
                bo,
                format!("board `{bid}` {why}: `board=` is a bare board id"),
                Some(
                    "write the id (the file name without `.board.kdl`), e.g. \
                     `board=\"btt-skr-mini-e3-v3.0\"`; add directories with `--board-dir DIR`"
                        .into(),
                ),
            );
            continue;
        }
        let (file, shadowed) =
            match search::find_board_in(bid, &dirs, &|p| opts.overrides.is_file(p)) {
                Ok(f) => f,
                Err(dirs) => {
                    let known = search::board_ids(&dirs);
                    e.at(
                        bo,
                        format!(
                            "board `{bid}` not found; directories searched, in order: {}",
                            search::show_dirs(&dirs)
                        ),
                        Some(format!(
                            "{}add a directory with `--board-dir DIR`",
                            kiseki_kdl::did_you_mean(bid, known.iter().map(String::as_str))
                        )),
                    );
                    continue;
                }
            };
        let board = match Board::load_with_overrides(&file, &dirs, &opts.overrides) {
            Ok(b) => b,
            Err(be) => {
                e.at(
                    bo,
                    format!("board `{bid}` ({}) does not load", file.display()),
                    None,
                );
                e.0.extend(be.0);
                continue;
            }
        };
        let choices = DeviceChoices {
            link: d.link.as_ref().map(|l| l.name.clone()),
            bootloader: d.bootloader.clone(),
            flash_kib: d.flash_kib,
            jumpers: d
                .jumpers
                .iter()
                .map(|(n, f, _)| (n.clone(), *f))
                .collect::<BTreeMap<_, _>>(),
        };
        let resolved = match board.resolve(&choices) {
            Ok(r) => r,
            Err(msg) => {
                let names: Vec<String> = board
                    .links
                    .iter()
                    .map(|l| l.name.clone())
                    .chain(board.jumper_names().map(str::to_string))
                    .collect();
                let word = d
                    .link
                    .as_ref()
                    .filter(|l| !board.links.iter().any(|b| b.name == l.name))
                    .map(|l| l.name.clone())
                    .or_else(|| {
                        d.jumpers
                            .iter()
                            .find(|(j, _, _)| !board.jumper_names().any(|n| n == j))
                            .map(|(j, _, _)| j.clone())
                    })
                    .unwrap_or_default();
                let o = d.link.as_ref().map_or(origin.clone(), |l| l.origin.clone());
                e.at(
                    &o,
                    format!("device `{}`: {msg}", d.name),
                    Some(
                        kiseki_kdl::did_you_mean(&word, names.iter().map(String::as_str))
                            .trim()
                            .to_string(),
                    )
                    .filter(|s| !s.is_empty()),
                );
                continue;
            }
        };
        let blink = resolved.link;
        let class = match blink.kind {
            BoardLinkKind::Usb { .. } => LinkClass::Usb,
            BoardLinkKind::Can { .. } => LinkClass::Can,
            BoardLinkKind::Uart(_) => LinkClass::Uart,
            BoardLinkKind::Process => LinkClass::Process,
        };
        let lo = d.link.as_ref().map_or(origin.clone(), |l| l.origin.clone());
        if let Some(Some(id)) = d.link.as_ref().map(|l| &l.id)
            && let Err(err) = kiseki_proto::identity::parse_device_id(id)
        {
            e.at(
                &lo,
                format!("`id=\"{id}\"`: {err}"),
                Some("device ids are 1 to 20 characters of a-z, 0-9 and -; `ks-device devices` lists them".into()),
            );
        }
        if let Some(l) = &d.link
            && let Some(suffix) = &l.id_suffix
        {
            check_id_suffix(e, &lo, l.id.as_deref(), suffix);
        }
        if let Some(l) = &d.link
            && let Some(prev) = &l.previous_id
        {
            if let Err(err) = kiseki_proto::identity::parse_device_id(prev) {
                e.at(
                    &lo,
                    format!("`previous-id=\"{prev}\"`: {err}"),
                    Some("device ids are 1 to 20 characters of a-z, 0-9 and -".into()),
                );
            }
            match &l.id {
                None => e.at(
                    &lo,
                    "`previous-id=` without `id=`",
                    Some("`previous-id` is the id the board had before it was renamed to `id=`".into()),
                ),
                Some(id) if id == prev => e.at(
                    &lo,
                    format!("`previous-id=\"{prev}\"` is the same as `id=`"),
                    Some("`previous-id` is the id before the rename; remove it when the board has the new id".into()),
                ),
                Some(_) => {}
            }
        }
        if let Some((l, baud)) = d.link.as_ref().and_then(|l| Some((l, l.baud?))) {
            if class != LinkClass::Uart {
                e.at(
                    &lo,
                    format!("link `{}` is not a UART link: it takes no `baud=`", l.name),
                    Some(match class {
                        LinkClass::Can => "a CAN link's speed is `bitrate=`".into(),
                        LinkClass::Process => "a process link has no speed setting".into(),
                        _ => "a USB link has no speed setting".into(),
                    }),
                );
            } else if !(UART_BAUD_MIN..=UART_BAUD_MAX).contains(&baud) {
                e.at(
                    &lo,
                    format!("`baud={baud}` is outside {UART_BAUD_MIN} to {UART_BAUD_MAX}"),
                    Some(format!("usually 250000 (what Katapult usually runs; a Katapult at another rate than the link is named in the board file, `bootloader \"katapult\" baud=`); below {UART_BAUD_MIN} the largest request and its reply take more than a quarter of the host's request timeout on the wire; the firmware is built with the rate and refuses one its USART clock misses by more than 1 %")),
                );
            }
        }
        let transport = match &d.link {
            Some(l) if l.sim => {
                if l.path.is_some() || l.interface.is_some() {
                    e.at(&lo, "`sim=#true` takes no `path=` or `interface=`", None);
                }
                Some(Transport::Sim)
            }
            Some(l) => match class {
                LinkClass::Process => {
                    for (given, key) in [
                        (l.path.is_some(), "path"),
                        (l.id.is_some(), "id"),
                        (l.id_suffix.is_some(), "id-suffix"),
                        (l.interface.is_some(), "interface"),
                        (l.bitrate.is_some(), "bitrate"),
                    ] {
                        if given {
                            e.at(
                                &lo,
                                format!(
                                    "link `{}` is a process of this host: it takes no `{key}=`",
                                    l.name
                                ),
                                Some(format!(
                                    "`link \"{}\"`: ks-printer starts the process itself",
                                    l.name
                                )),
                            );
                        }
                    }
                    if d.firmware != FirmwareConfig::default() {
                        e.at(
                            &origin,
                            format!(
                                "device `{}` is a process of this host: it takes no `firmware`",
                                d.name
                            ),
                            Some("no image is built for it".into()),
                        );
                    }
                    Some(Transport::Process)
                }
                LinkClass::Usb | LinkClass::Uart => {
                    if l.bitrate.is_some() {
                        e.at(
                            &lo,
                            format!(
                                "link `{}` is not a CAN link: it takes no `bitrate=`",
                                l.name
                            ),
                            Some(if class == LinkClass::Uart {
                                "a UART link's speed is `baud=` (default 250000)".into()
                            } else {
                                "a USB link has no speed setting".into()
                            }),
                        );
                    }
                    if l.interface.is_some() {
                        e.at(
                            &lo,
                            format!("link `{}` is a serial link: it takes `path=` or `id=`, not `interface=`", l.name),
                            None,
                        );
                    }
                    match (&l.path, &l.id) {
                        (Some(p), _) => Some(Transport::Serial { path: p.clone() }),
                        (None, Some(id)) if class == LinkClass::Usb => {
                            Some(Transport::UsbId { id: id.clone() })
                        }
                        (None, None) if board_mode => Some(Transport::Serial {
                            path: String::new(),
                        }),
                        _ => {
                            e.at(
                                &lo,
                                format!("link `{}` needs `path=` (the serial device){}", l.name, if class == LinkClass::Usb { " or `id=` (the device id)" } else { "" }),
                                Some("e.g. `link \"usb\" id=\"q0eysk1s87ex\"`, `link \"usb\" path=\"/dev/serial/by-id/usb-Kiseki_Kiseki_device_q0eysk1s87ex-if00\"`, or `sim=#true`".into()),
                            );
                            None
                        }
                    }
                }
                LinkClass::Can => {
                    if l.path.is_some() {
                        e.at(&lo, format!("link `{}` is a CAN link: it takes `interface=` and `id=`, not `path=`", l.name), None);
                    }
                    let (iface, id) = if board_mode {
                        (
                            Some(l.interface.clone().unwrap_or_default()),
                            Some(l.id.clone().unwrap_or_default()),
                        )
                    } else {
                        (l.interface.clone(), l.id.clone())
                    };
                    match (&iface, &id) {
                        (Some(i), Some(id)) => {
                            let bitrate = l.bitrate.unwrap_or(DEFAULT_CAN_BITRATE);
                            if !(10_000..=1_000_000).contains(&bitrate) {
                                e.at(&lo, format!("`bitrate={bitrate}` is not a classic CAN bit rate (10000 to 1000000)"), Some("usually 1000000, 500000 or 250000, the same as `ip link set <if> type can bitrate ...`; the firmware is built with it".into()));
                            }
                            Some(Transport::Can {
                                interface: i.clone(),
                                id: id.clone(),
                                bitrate,
                            })
                        }
                        _ => {
                            e.at(
                                &lo,
                                format!("link `{}` needs `interface=` and `id=` (the device id)", l.name),
                                Some("e.g. `link \"can\" interface=\"can0\" id=\"q0eysk1s87ex\"`; `ks-device devices --can can0` lists the ids on a bus".into()),
                            );
                            None
                        }
                    }
                }
            },
            None => {
                e.at(
                    &origin,
                    format!(
                        "device `{}` needs a `link` child (the board's links: {})",
                        d.name,
                        board
                            .links
                            .iter()
                            .map(|l| l.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    Some(
                        "e.g. `link \"usb\" path=\"/dev/ttyACM0\"` or `link \"usb\" sim=#true`"
                            .into(),
                    ),
                );
                None
            }
        };
        let Some(transport) = transport else {
            continue;
        };
        let bridge = d.bridge.as_ref().and_then(|b| {
            check_bridge(e, &board, blink, class, &d.name, b).then(|| BridgeConfig {
                link: b.link.clone(),
                interface: b.interface.clone(),
                origin: b.origin.clone(),
            })
        });
        let link = LinkConfig {
            name: blink.name.clone(),
            kind: class,
            transport,
            device_id: d.link.as_ref().and_then(|l| l.id.clone()),
            chip_suffix: d.link.as_ref().is_some_and(|l| l.id_suffix.is_some()),
            previous_id: d.link.as_ref().and_then(|l| l.previous_id.clone()),
            origin: lo.clone(),
        };
        devices.push(DeviceConfig {
            name: d.name.clone(),
            board,
            board_in_package: opts
                .package
                .as_deref()
                .is_some_and(|p| in_dir(&file, &search::package_board_dir(p))),
            board_file: file,
            shadowed_boards: shadowed,
            board_search: dirs,
            choices,
            link,
            host_loss_timeout: d.host_loss_timeout.unwrap_or_default(),
            heat_without_watchdog: d.heat_without_watchdog,
            merge_tolerance: d.merge_tolerance.unwrap_or(if class == LinkClass::Can {
                MERGE_TOLERANCE_CAN
            } else {
                MERGE_TOLERANCE_OTHER
            }),
            max_clock_uncertainty_us: d
                .max_clock_uncertainty_us
                .unwrap_or(CLOCK_UNCERTAINTY_DEFAULT_US),
            can_bitrate: (class == LinkClass::Can).then(|| {
                d.link
                    .as_ref()
                    .and_then(|l| l.bitrate)
                    .unwrap_or(DEFAULT_CAN_BITRATE)
            }),
            uart_baud: (class == LinkClass::Uart).then(|| {
                d.link
                    .as_ref()
                    .and_then(|l| l.baud)
                    .unwrap_or(kiseki_board::build_options::UART_BAUD_DEFAULT)
            }),
            firmware: d.firmware.clone(),
            bridge,
            origin,
        });
        if let Some(mg) = d.firmware.motor_groups.as_ref().filter(|_| !board_mode) {
            e.at(
                &mg.origin,
                "`motor-groups` is taken in board mode only (`cargo fw build --board <board-id>`)",
                Some(
                    "in a printer config every kinematics role of two or more steppers is a motor \
                     group (`docs/config.md`, \"Motor groups\"); delete this line"
                        .into(),
                ),
            );
        }
        if let Some(sm) = d.firmware.socket_modules.as_ref().filter(|_| !board_mode) {
            e.at(
                &sm.origin,
                "`socket-modules` is taken in board mode only (`cargo fw build --board <board-id>`)",
                Some(
                    "in a printer config each stepper's `driver` line names its socket's module \
                     (`driver \"tmc2209\" sense-ohm=0.11`); delete this line"
                        .into(),
                ),
            );
        }
    }
    // One bridge per interface name.
    for (i, a) in devices.iter().enumerate() {
        if let Some(ba) = &a.bridge
            && let Some(b) = devices[..i].iter().find(|b| {
                b.bridge
                    .as_ref()
                    .is_some_and(|bb| bb.interface == ba.interface)
            })
        {
            e.at(
                &ba.origin,
                format!(
                    "device `{}` bridges `{}`, already bridged by device `{}`",
                    a.name, ba.interface, b.name
                ),
                Some("each bridge is its own interface: name them apart (`can0`, `can1`) with the OS's interface naming (see the user guide)".into()),
            );
        }
    }
    if devices.is_empty() && e.0.is_empty() {
        e.at(
            file_origin,
            "no `device`",
            Some("add `device \"main\" board=\"<board id>\" { link ... }`".into()),
        );
    }
    devices
}

/// Sorts the toolheads by tool number and renumbers every
/// [`Drives::Extruder`] (steppers, motor groups, opted-out groups) from
/// the declaration index the stepper mapping used to the index in the
/// sorted list.
pub(crate) fn sort_toolheads(
    toolheads: &mut [ToolheadConfig],
    steppers: &mut [StepperConfig],
    groups: &mut [MotorGroupConfig],
    opted_out: &mut [MotorGroupConfig],
) {
    // The same order as the stable sort below.
    let mut order: Vec<(u8, usize)> = toolheads
        .iter()
        .enumerate()
        .map(|(i, t)| (t.tool, i))
        .collect();
    order.sort_unstable();
    let mut sorted_of = vec![0; toolheads.len()];
    for (sorted, &(_, raw)) in order.iter().enumerate() {
        if let Some(s) = sorted_of.get_mut(raw) {
            *s = sorted;
        }
    }
    toolheads.sort_by_key(|t| t.tool);
    let drives = steppers
        .iter_mut()
        .map(|s| &mut s.drives)
        .chain(groups.iter_mut().map(|g| &mut g.drives))
        .chain(opted_out.iter_mut().map(|g| &mut g.drives));
    for d in drives {
        if let Drives::Extruder { toolhead } = d
            && let Some(&n) = sorted_of.get(*toolhead)
        {
            *toolhead = n;
        }
    }
}

/// Each toolhead extruder's `stepper` line as role `e` of that toolhead,
/// for the stepper mapping and the motor groups (as a kinematics role).
fn extruder_roles(toolheads: &[RawToolhead]) -> Vec<RawRole> {
    toolheads
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let x = t.extruder.as_ref()?;
            (!x.steppers.is_empty()).then(|| RawRole {
                role: "e".to_string(),
                toolhead: Some(i),
                label: format!("`toolhead {:?} extruder`", t.name),
                steppers: x.steppers.clone(),
                group: x.group,
                origin: x.stepper_origin.clone().unwrap_or_else(|| t.origin.clone()),
            })
        })
        .collect()
}

/// The toolheads' own rules (`docs/config.md`, "Toolhead"), after the
/// heaters and fans are resolved: tool numbers, a heater with an
/// extruder, the extruder's stepper, the part fan (a manual fan of one
/// toolhead), the hotends no toolhead names (a warning), and, every other
/// check made, more than one toolhead (tool changing is not built).
fn check_toolheads(
    toolheads: &[RawToolhead],
    heaters: &[HeaterConfig],
    fans: &[FanConfig],
    e: &mut Errs,
    warnings: &mut Vec<Diagnostic>,
) {
    let many = toolheads.len() > 1;
    for (i, t) in toolheads.iter().enumerate() {
        let name = &t.name;
        match &t.tool {
            None if many => e.at(
                &t.origin,
                format!("toolhead `{name}` needs `tool=`: the config has more than one toolhead"),
                Some(format!(
                    "number every toolhead, e.g. `toolhead {name:?} tool={i}`: the number G-code selects it by"
                )),
            ),
            Some((n, o)) => {
                if let Some(prev) = toolheads[..i]
                    .iter()
                    .find(|p| p.tool.as_ref().is_some_and(|(m, _)| m == n))
                {
                    e.at(
                        o,
                        format!(
                            "toolhead `{name}`: tool {n} is already toolhead `{}`'s",
                            prev.name
                        ),
                        Some("each toolhead has its own tool number".into()),
                    );
                }
            }
            None => {}
        }
        // A name of the form `t<n>` reads as tool n.
        let tool = t.tool.as_ref().map_or(0, |(n, _)| *n);
        if let Some(n) = name
            .strip_prefix('t')
            .filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
            .and_then(|d| d.parse::<u32>().ok())
            && n != u32::from(tool)
        {
            e.at(
                t.tool.as_ref().map_or(&t.origin, |(_, o)| o),
                format!("toolhead `{name}` is tool {tool}: its name reads as tool {n}"),
                Some(format!(
                    "write `tool={n}`, or name it `t{tool}` or by what it is (`left`)"
                )),
            );
        }
        match (&t.heater, &t.extruder) {
            (None, None) => e.at(
                &t.origin,
                format!("toolhead `{name}` has neither a heater nor an extruder"),
                Some(format!(
                    "write what it is made of: `toolhead {name:?} {{ heater \"hotend\"; extruder {{ stepper \"extruder\" }} }}`, or remove it"
                )),
            ),
            (None, Some(_)) => e.at(
                &t.origin,
                format!("toolhead `{name}` has an extruder but no `heater`"),
                Some(
                    "name the heater that melts its filament: `heater \"hotend\"` in the toolhead"
                        .into(),
                ),
            ),
            _ => {}
        }
        if let Some(x) = &t.extruder
            && x.steppers.is_empty()
        {
            e.at(
                x.origin.as_ref().unwrap_or(&t.origin),
                format!("toolhead `{name}`: its extruder has no `stepper`"),
                Some(
                    "name the stepper that drives the filament: `stepper \"extruder\"` in `extruder`"
                        .into(),
                ),
            );
        }
        if let Some((f, o)) = &t.part_fan {
            if let Some(prev) = toolheads[..i]
                .iter()
                .find(|p| p.part_fan.as_ref().is_some_and(|(g, _)| g == f))
            {
                e.at(
                    o,
                    format!(
                        "toolhead `{name}`: fan `{f}` is already toolhead `{}`'s part fan",
                        prev.name
                    ),
                    Some("a fan belongs to one toolhead; name another fan here".into()),
                );
            } else {
                match fans.iter().find(|c| &c.name == f) {
                    None => {
                        let names: Vec<&str> = fans.iter().map(|c| c.name.as_str()).collect();
                        e.at(
                            o,
                            format!("toolhead `{name}`: no fan named `{f}`{}", e.found(f, "fan")),
                            Some(format!(
                                "{}fans: {}",
                                kiseki_kdl::did_you_mean(f, names.iter().copied()),
                                if names.is_empty() {
                                    "none".to_string()
                                } else {
                                    names.join(", ")
                                }
                            )),
                        );
                    }
                    Some(c) => {
                        let by = if c.heater.is_some() {
                            Some("`heater` link")
                        } else {
                            c.bound()
                        };
                        if let Some(by) = by {
                            e.at(
                                o,
                                format!(
                                    "toolhead `{name}`: fan `{f}` is set by its {by} rule, so it cannot be the part fan"
                                ),
                                Some(
                                    "a part fan is a manual fan (no `heater`, `with-motors` or `cool`): name such a fan"
                                        .into(),
                                ),
                            );
                        }
                    }
                }
            }
        }
        // M106/M107 without `P` drive the part fan and are refused
        // without one: a slicer's start G-code would fail the job.
        if t.part_fan.is_none() && t.extruder.is_some() {
            let manual: Vec<&str> = fans
                .iter()
                .filter(|c| c.heater.is_none() && c.bound().is_none())
                .map(|c| c.name.as_str())
                .collect();
            warnings.push(t.origin.diag(
                format!(
                    "toolhead `{name}` names no `part-fan`: M106/M107 without `P` are refused"
                ),
                Some(match manual.iter().find(|f| **f == "part").or(manual.first()) {
                    Some(f) => format!(
                        "name its part-cooling fan: `part-fan {f:?}` in the toolhead (manual fans: {})",
                        manual.join(", ")
                    ),
                    None => "declare the part-cooling fan and name it: `part-fan \"part\"` in the toolhead".into(),
                }),
            ));
        }
    }
    for h in heaters.iter().filter(|h| h.kind == HeaterKind::Hotend) {
        if !toolheads
            .iter()
            .any(|t| t.heater.as_ref().is_some_and(|(n, _)| n == &h.name))
        {
            warnings.push(h.origin.diag(
                format!(
                    "hotend `{}` belongs to no toolhead: M104 cannot reach it; set it by name",
                    h.name
                ),
                Some(format!(
                    "name it in its toolhead: `heater {:?}`, or give it another `kind`",
                    h.name
                )),
            ));
        }
    }
    if many {
        let list: Vec<String> = toolheads
            .iter()
            .map(|t| match &t.tool {
                Some((n, _)) => format!("`{}`, tool {n}", t.name),
                None => format!("`{}`", t.name),
            })
            .collect();
        let count = match toolheads.len() {
            2 => "two".to_string(),
            3 => "three".to_string(),
            4 => "four".to_string(),
            n => n.to_string(),
        };
        let other = &toolheads[1].name;
        e.at(
            &toolheads[1].origin,
            format!(
                "{count} toolheads ({}): tool changing is not built, so a config may declare one toolhead",
                list.join("; ")
            ),
            Some(format!(
                "keep the toolhead you print with; `remove toolhead {other:?}` in a layer above takes the other out"
            )),
        );
    }
}

/// The input of an endstop or an emergency stop button (`what`): its slot
/// in the device's input table, the pin claimed for `user`, the pull
/// checked against the board's.
fn resolve_input(
    e: &mut Errs,
    warnings: &mut Vec<Diagnostic>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    (ei, dev): (usize, &DeviceConfig),
    es: &RawEndstop,
    what: &str,
    user: String,
) -> Option<EndstopConfig> {
    let b = &dev.board;
    let resolved = b.resolve(&dev.choices);
    let slot = resolved
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|d| d.input_slot(&es.input.resource));
    match slot {
        Ok((index, slot)) => {
            let pin = slot.pin.clone();
            claim(e, &es.input.origin, ei, pin.as_str(), user);
            // A driver DIAG output joined to this input by a jumper.
            for (sr, st) in b.steppers() {
                if let Some(dg) = st.driver.as_ref().and_then(|d| d.diag.as_ref())
                    && dg.pin == pin
                {
                    let Some(j) = dg.jumper.clone() else {
                        // Wired on the board, no jumper to take off:
                        // a switch here works against the driver's
                        // DIAG output.
                        warnings.push(es.input.origin.diag(
                                    format!("{what} `{}` shares {} with the DIAG output of stepper {}, wired together on the board", es.input.resource, pin.as_str(), sr.name),
                                    Some(format!("a switch on this input works against the driver's output; for sensorless homing on stepper {} write `endstop stall=\"<stepper>\" threshold=<n>`", sr.name)),
                                ));
                        continue;
                    };
                    match dev.choices.jumpers.get(&j) {
                                Some(true) => e.at(
                                    &es.input.origin,
                                    format!("{what} `{}` shares {} with the DIAG output of stepper {} through jumper {j}, which is fitted", es.input.resource, pin.as_str(), sr.name),
                                    Some(format!("remove the jumper and set `jumper \"{j}\" off` in device `{}`", dev.name)),
                                ),
                                Some(false) => {}
                                None => warnings.push(es.input.origin.diag(
                                    format!("{what} `{}` shares {} with the DIAG output of stepper {} when jumper {j} is fitted", es.input.resource, pin.as_str(), sr.name),
                                    Some(format!("state the jumper position: `jumper \"{j}\" off` in device `{}`", dev.name)),
                                )),
                            }
                }
            }
            let pull = es.pull.unwrap_or(slot.pull);
            if pull.fights(slot.external_pull) {
                // Allowed (user: the printer config can override the
                // pull), but it only forms a divider: with the
                // STM32's ~40 kOhm internal pull against e.g. a 10K
                // board pull-up the open line rests at about
                // 3.3 V x 40 / (10 + 40) = 2.6 V, still high.
                warnings.push(es.input.origin.diag(
                            format!(
                                "{what} `{}`: MCU pull `{}` works against the board's pull-{} resistor: they form a divider (internal pull about 40 kOhm on STM32), so the open line only shifts toward {} and normally still reads as the board's resistor pulls it",
                                es.input.resource,
                                pull.as_str(),
                                slot.external_pull.as_str(),
                                if pull == Pull::Down { "GND" } else { "3.3 V" }
                            ),
                            Some(format!("usually `pull=\"none\"` or `pull=\"{}\"` is meant", slot.external_pull.as_str())),
                        ));
            }
            if pull == Pull::None && slot.external_pull == Pull::None {
                warnings.push(es.input.origin.diag(
                            format!(
                                "{what} `{}` has no pull resistor (none on the board, `pull=\"none\"`): an open switch floats",
                                es.input.resource
                            ),
                            Some("fine for a sensor that drives the line both ways; for a switch or an open-collector (NPN) probe set `pull=\"up\"`".into()),
                        ));
            }
            Some(EndstopConfig {
                device: ei,
                name: es.input.resource.clone(),
                index,
                pull,
                pull_from_config: es.pull.is_some(),
                external_pull: slot.external_pull,
                active_high: es.active_high,
                min_duration_us: es.min_duration_us,
            })
        }
        Err(msg) => {
            let names: Vec<String> = resolved
                .map(|d| d.input_table().into_iter().map(|s| s.name).collect())
                .unwrap_or_default();
            e.at(
                &es.input.origin,
                format!("{what} `{}:{}`: {msg}", es.input.device, es.input.resource),
                Some(format!(
                    "{}usable inputs on board `{}`: {}",
                    kiseki_kdl::did_you_mean(&es.input.resource, names.iter().map(String::as_str)),
                    b.id,
                    names.join(", ")
                )),
            );
            None
        }
    }
}

fn build(path: &Path, items: Vec<Item>, opts: &LoadOptions) -> Result<PrinterConfig, Error> {
    if items.is_empty() {
        return Err(empty_config(path));
    }
    let mut e = Errs::new(&items);
    let mut warnings = Vec::new();
    let config_dir = search::dir_of(path);
    let file_origin = Origin {
        file: path.to_path_buf(),
        line: 1,
        column: 1,
    };

    let mut raw_devices = Vec::new();
    let mut raw_steppers = Vec::new();
    let mut raw_axes = Vec::new();
    let mut raw_kin = None;
    let mut raw_toolheads: Vec<RawToolhead> = Vec::new();
    let mut machine = MachineConfig::default();
    let mut raw_heaters = Vec::new();
    let mut raw_fans = Vec::new();
    let mut raw_sensors = Vec::new();
    let mut raw_leds = Vec::new();
    let mut raw_neopixels = Vec::new();
    let mut raw_eddy_probes = Vec::new();
    let mut raw_i2c_buses = Vec::new();
    let mut raw_spi_buses = Vec::new();
    let mut raw_rtds = Vec::new();
    let mut raw_ztilt = None;
    let mut raw_probing = None;
    let mut raw_gcode_offset = None;
    let mut raw_exclude_object = None;
    let mut raw_accels = Vec::new();
    let mut raw_load_cells = Vec::new();
    let mut raw_emergency_stops: Vec<RawEmergencyStop> = Vec::new();
    let mut raw_resonance_test = None;
    let mut raw_bed_bounds = None;
    let mut has_bed_bounds = false;
    let mut raw_gantry_level = None;
    let mut raw_mesh = None;
    let mut raw_macros = Vec::new();
    let mut raw_plugins = Vec::new();
    let mut raw_mirror = None;
    for it in items {
        match it.top {
            Top::Machine(m) => {
                if let Some(f) = m.faulted_release {
                    machine.faulted_release = f;
                }
                if let Some(t) = m.idle_timeout {
                    machine.idle_timeout = t;
                }
                if let Some(r) = m.realtime {
                    machine.realtime_priority = r;
                }
                if let Some(p) = m.password {
                    machine.password = p;
                }
            }
            Top::Heater(h) => raw_heaters.push(h),
            Top::Fan(f) => raw_fans.push(f),
            Top::Sensor(s) => raw_sensors.push(s),
            Top::Led(l) => raw_leds.push(l),
            Top::Neopixel(n) => raw_neopixels.push(n),
            Top::Device(d) => raw_devices.push((*d, it.origin)),
            Top::Stepper(s) => raw_steppers.push(s),
            Top::Kinematics(k) => raw_kin = Some(k),
            Top::Axis(a) => raw_axes.push(a),
            Top::Toolhead(t) => raw_toolheads.push(t),
            Top::EddyProbe(p) => raw_eddy_probes.push(p),
            Top::I2cBus(b) => raw_i2c_buses.push(b),
            Top::ZTilt(z) => raw_ztilt = Some(z),
            Top::Probing(p) => raw_probing = Some(p),
            Top::GcodeOffset(g) => raw_gcode_offset = Some(g),
            Top::ExcludeObject(g) => raw_exclude_object = Some(g),
            Top::Rtd(r) => raw_rtds.push(r),
            Top::Accelerometer(a) => raw_accels.push(a),
            Top::LoadCell(l) => raw_load_cells.push(l),
            Top::EmergencyStop(s) => raw_emergency_stops.push(s),
            Top::ResonanceTest(r) => raw_resonance_test = Some(r),
            Top::BedBounds(b) => {
                has_bed_bounds = true;
                raw_bed_bounds = b;
            }
            Top::GantryLevel(g) => raw_gantry_level = Some(*g),
            Top::BedMesh(m) => raw_mesh = Some(m),
            Top::Macro(m) => raw_macros.push(m),
            Top::Plugin(p) => raw_plugins.extend(p.map(|b| *b)),
            Top::SpiBus(b) => raw_spi_buses.push(b),
            Top::StepperMirror(m) => raw_mirror = Some(m),
            Top::Skipped(_) => {}
        }
    }

    // Devices. Names of devices that failed to resolve are remembered so
    // their references do not cascade into "no device named" errors.
    let failed_devices: Vec<String> = raw_devices.iter().map(|(d, _)| d.name.clone()).collect();
    let devices = build_devices(raw_devices, &config_dir, opts, &file_origin, false, &mut e);
    // A board file's own warnings (a `remove` of a node it defined), once
    // per board file.
    let mut warned: Vec<&Path> = Vec::new();
    for d in &devices {
        if !warned.contains(&d.board_file.as_path()) {
            warned.push(&d.board_file);
            warnings.extend(d.board.warnings.iter().cloned());
        }
    }
    for d in &devices {
        // A UART has no session signal: only the host-loss timer ends a
        // dead host's session there, and a new host waits for it.
        if d.link.kind == LinkClass::Uart && d.host_loss_timeout == HostLossTimeout::Off {
            warnings.push(d.origin.diag(
                format!(
                    "device `{}`: `host-loss-timeout \"off\"` on a UART link: the board never ends a session itself, so a restarted or reloaded daemon meets the old one (its motors, outputs and streams as the old host left them)",
                    d.name
                ),
                Some("give it a timeout (the default is 5 s); the daemon waits it out before each bring-up".into()),
            ));
        }
        if !d.shadowed_boards.is_empty() {
            warnings.push(d.origin.diag(
                format!(
                    "device `{}`: {}",
                    d.name,
                    search::shadow_note(&d.board.id, &d.board_file, &d.shadowed_boards)
                ),
                None,
            ));
        }
    }
    // A device whose board did not load: errors that are only consequences
    // of it (an endstop or probe that lived on it) are not repeated.
    let board_failed = devices.len() < failed_devices.len();
    let dev_names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
    let find_dev = |e: &mut Errs, r: &Ref| -> Option<usize> {
        let i = devices.iter().position(|d| d.name == r.device);
        if i.is_none() && !failed_devices.contains(&r.device) {
            e.at(
                &r.origin,
                format!("no device named `{}`", r.device),
                Some(format!(
                    "{}devices: {}",
                    kiseki_kdl::did_you_mean(&r.device, dev_names.iter().map(String::as_str)),
                    dev_names.join(", ")
                )),
            );
        }
        i
    };

    // Kinematics.
    // What the kinematics cannot run is about its kind: where that was
    // written (a later layer may have changed it).
    let kin_origin = raw_kin
        .as_ref()
        .map_or(file_origin.clone(), |k| k.kind_origin.clone());
    // A missing role: at the `remove` that took it out, else where the
    // kind that needs it was written.
    let kin_spots = raw_kin.as_ref().map(|k| k.spots.clone());
    let role_missing_at = |role: &str| -> Origin {
        kin_spots
            .as_ref()
            .and_then(|s| s.get(role))
            .unwrap_or(&kin_origin)
            .clone()
    };
    let mut raw_roles = raw_kin
        .as_ref()
        .map(|k| k.roles.clone())
        .unwrap_or_default();
    // A toolhead extruder's `stepper` line is role `e` for the stepper
    // mapping and the motor groups.
    raw_roles.extend(extruder_roles(&raw_toolheads));
    let kin = match raw_kin {
        Some(k) => Some(KinematicsConfig {
            kind: k.kind,
            max_velocity: k.max_velocity.unwrap_or(0.0),
            max_accel: k.max_accel.unwrap_or(0.0),
            square_corner_velocity: k
                .square_corner_velocity
                .unwrap_or(SQUARE_CORNER_VELOCITY_DEFAULT),
        }),
        None => {
            e.at(
                &file_origin,
                "no `kinematics`",
                Some("add `kinematics \"cartesian\" { max-velocity 300; max-accel 3000 }` (or \"corexy\")".into()),
            );
            None
        }
    };

    // Steppers.
    let mut steppers = Vec::new();
    let mut used_pins: Vec<(usize, String, String)> = Vec::new(); // (device, pin, user)
    let mut claim = |e: &mut Errs, o: &Origin, dev: usize, pin: &str, user: String| {
        if let Some((_, _, prev)) = used_pins.iter().find(|(d, p, _)| *d == dev && p == pin) {
            if *prev != user {
                e.at(
                    o,
                    format!(
                        "MCU pin {pin} of device `{}` is used twice: by {user} and by {prev}",
                        dev_names[dev]
                    ),
                    None,
                );
            }
        } else {
            used_pins.push((dev, pin.to_string(), user));
        }
    };
    // Role mapping: kinematics `x "a" "b"` and a toolhead extruder's
    // `stepper "e"` -> stepper name -> what it drives (and the label of
    // what maps it). An extruder's toolhead is its raw index here; it
    // becomes the index into the sorted toolheads at the end.
    let mut role_of: BTreeMap<String, (Drives, String)> = BTreeMap::new();
    let stepper_names: Vec<String> = raw_steppers.iter().map(|s| s.name.clone()).collect();
    if let Some(k) = &kin {
        let allowed = Role::of(k.kind);
        for r in &raw_roles {
            let role = match r.toolhead {
                Some(t) => Some(Drives::Extruder { toolhead: t }),
                None => allowed
                    .iter()
                    .copied()
                    .find(|x| x.name() == r.role)
                    .map(Drives::Axis),
            };
            let Some(role) = role else {
                let names: Vec<&str> = allowed.iter().map(|x| x.name()).collect();
                e.at(
                    &r.origin,
                    format!("{:?} kinematics has no role `{}`", k.kind, r.role),
                    Some(format!(
                        "its roles are {}{}",
                        names.join(", "),
                        if k.kind == KinematicsKind::CoreXy {
                            " (a: belt motor moving x + y, b: x - y)"
                        } else {
                            ""
                        }
                    )),
                );
                continue;
            };
            for (n, o) in &r.steppers {
                if !stepper_names.contains(n) {
                    e.at(
                        o,
                        format!(
                            "{}: no stepper named `{n}`{}",
                            r.label,
                            e.found(n, "stepper")
                        ),
                        Some(format!(
                            "{}steppers: {}",
                            kiseki_kdl::did_you_mean(n, stepper_names.iter().map(String::as_str)),
                            stepper_names.join(", ")
                        )),
                    );
                } else if let Some((_, prev)) = role_of.get(n) {
                    e.at(
                        o,
                        format!(
                            "stepper `{n}` is mapped twice (by {prev} and by {})",
                            r.label
                        ),
                        Some(
                            "each stepper drives one kinematics role or one toolhead's extruder"
                                .into(),
                        ),
                    );
                } else {
                    role_of.insert(n.clone(), (role, r.label.clone()));
                }
            }
        }
        for role in allowed {
            if !raw_roles.iter().any(|r| r.role == role.name()) {
                e.at(
                    &role_missing_at(role.name()),
                    format!("{:?} kinematics needs role `{role}`", k.kind),
                    Some(format!(
                        "list its steppers in `kinematics`, e.g. `{role} \"{}\"`",
                        stepper_names
                            .iter()
                            .find(|n| !role_of.contains_key(*n))
                            .map_or("<stepper>", String::as_str)
                    )),
                );
            }
        }
    }
    // Declared SPI buses (`spi-bus`): their pins are claimed; a TMC5160
    // names its bus below.
    let rtd_buses: Vec<String> = raw_rtds
        .iter()
        .map(|r: &rtd::RawRtd| r.bus.0.clone())
        .collect();
    let spi_buses = spi_bus::resolve(
        &devices,
        &mut |e, r| find_dev(e, r),
        &rtd_buses,
        raw_spi_buses,
        &mut e,
    );
    for b in &spi_buses {
        for p in &b.pins {
            claim(
                &mut e,
                &b.origin,
                b.device,
                p,
                format!("spi-bus `{}`", b.name),
            );
        }
    }
    for s in raw_steppers {
        let Some(drives) = role_of.get(&s.name).map(|r| r.0) else {
            if kin.is_some() {
                let roles: Vec<&str> = kin
                    .map(|k| Role::of(k.kind).iter().map(|r| r.name()).collect())
                    .unwrap_or_default();
                // Suggest a role nobody drives yet, if there is one.
                let missing: Vec<&str> = roles
                    .iter()
                    .copied()
                    .filter(|r| {
                        !raw_roles
                            .iter()
                            .any(|x| x.role == *r && !x.steppers.is_empty())
                    })
                    .collect();
                let hint = if missing.is_empty() {
                    format!(
                        "name it in `kinematics` under one of {}, e.g. `{} \"{}\"` (several steppers per role are fine), or in a toolhead's `extruder {{ stepper \"{}\" }}`",
                        roles.join(", "),
                        roles.first().copied().unwrap_or("x"),
                        s.name,
                        s.name
                    )
                } else {
                    format!(
                        "role{} {} {} no stepper yet: e.g. `{} \"{}\"` in `kinematics`; an extruder stepper goes in a toolhead's `extruder {{ stepper \"{}\" }}`",
                        if missing.len() > 1 { "s" } else { "" },
                        missing.join(", "),
                        if missing.len() > 1 { "have" } else { "has" },
                        missing[0],
                        s.name,
                        s.name
                    )
                };
                e.at(
                    &s.origin,
                    format!("stepper `{}` drives no role", s.name),
                    Some(hint),
                );
            }
            continue;
        };
        let Some(mref) = &s.motor else { continue };
        let Some(di) = find_dev(&mut e, mref) else {
            continue;
        };
        let board = &devices[di].board;
        let Some(res) = board.resource(&mref.resource) else {
            let names: Vec<&str> = board.steppers().map(|(r, _)| r.name.as_str()).collect();
            e.at(
                &mref.origin,
                format!(
                    "board `{}` has no stepper `{}`{}",
                    board.id,
                    mref.resource,
                    board.found(&mref.resource)
                ),
                Some(format!(
                    "{}steppers on this board: {}",
                    kiseki_kdl::did_you_mean(&mref.resource, names.iter().copied()),
                    names.join(", ")
                )),
            );
            continue;
        };
        let ResourceKind::Stepper(bs) = &res.kind else {
            e.at(
                &mref.origin,
                format!(
                    "`{}:{}` is {}, not a stepper",
                    mref.device,
                    mref.resource,
                    kiseki_kdl::a_kind(res.kind.node_type())
                ),
                None,
            );
            continue;
        };
        let index = board.motor_index(&res.name).unwrap_or(0);
        let user = format!("stepper `{}`", s.name);
        for p in [&bs.step.pin, &bs.dir.pin, &bs.enable.pin] {
            claim(&mut e, &mref.origin, di, p.as_str(), user.clone());
        }
        // Driver module in a socket (printer-config fact).
        let socket = bs.driver.as_ref().filter(|d| d.kind == DriverKind::Socket);
        // A socketed TMC2209 on a socket with a line is configured like a
        // soldered one (address and sense resistor from the module).
        // A TMC5160 module needs the socket's SPI bus (its line is the
        // chip select).
        let socket_tmc = socket_tmc(s.module.as_ref(), bs);
        module_without_socket(&mut e, &s.name, &s.origin, s.module.as_ref(), &res.name, bs);
        match (&s.module, socket) {
            (None, Some(_)) if s.run_current.is_some() || s.max_current.is_some() => e.at(
                s.spots.at(&["run-current", "max-current"]),
                format!(
                    "stepper `{}`: board stepper `{}` is a module socket; say which module sits in it",
                    s.name, res.name
                ),
                Some("e.g. `driver \"tmc2209\" sense-ohm=0.11` (configured over the socket's line; its jumpers set to UART)".into()),
            ),
            _ => {}
        }
        if socket.is_some() && socket_tmc.is_none() {
            // A module Kiseki cannot configure (none named, `plain`, or a
            // socket without a line): everything it would have to be told
            // is refused, not silently ignored.
            let why = match (&s.module, socket.and_then(|d| d.comm_pin.as_ref())) {
                (None, _) => "names no module".to_string(),
                (Some(m), _) if m.kind == ModuleKind::Plain => {
                    "holds a `plain` module (no register interface)".to_string()
                }
                (Some(_), None) => "has no UART line (`comm-pin`) on this board".to_string(),
                (Some(m), Some(_)) if m.kind == ModuleKind::Tmc5160 => {
                    "has no SPI bus on this board (a TMC5160 module needs the socket's `spi-bus` in the board file)".to_string()
                }
                (Some(_), Some(_)) => "cannot be configured".to_string(),
            };
            for key in [
                "run-current",
                "max-current",
                "hold-fraction",
                "driver-mode",
                "interpolate",
            ] {
                if s.written.iter().any(|w| w == key)
                    && (s.module.is_some() || !key.ends_with("current"))
                {
                    e.at(
                        s.spots.at(&[key]),
                        format!(
                            "stepper `{}`: `{key}` would be silently ignored: socket `{}` {why}",
                            s.name, res.name
                        ),
                        Some(format!(
                            "remove `{key}`; set it on the module (jumpers, VREF)"
                        )),
                    );
                }
            }
            warnings.push(s.origin.diag(
                format!(
                    "stepper `{}`: motor current is set by the module in socket `{}` (VREF potentiometer) and is not controlled or checked by Kiseki; `microsteps` must match the module's own setting",
                    s.name, res.name
                ),
                Some("set and verify the current on the module before enabling the motor".into()),
            ));
        }
        if let Some(p) = socket.and_then(|d| d.comm_pin.as_ref())
            && socket_tmc.is_some()
        {
            claim(&mut e, &mref.origin, di, p.as_str(), user.clone());
        }
        // The SPI bus of a TMC5160 (soldered, or a module in a socket on
        // the board's SPI bus): declared in the config and named by the
        // driver (`bus=`), else the device firmware has no bus for it.
        spi_bus::check_stepper_bus(
            &mut e,
            &s.name,
            &s.origin,
            board,
            di,
            &dev_names[di],
            &res.name,
            bs,
            socket_tmc.is_some_and(|t| t.0 == ModuleKind::Tmc5160),
            s.spi_bus.as_ref(),
            &spi_buses,
        );

        // Driver.
        let mut driver = None;
        let tmc = match &bs.driver {
            Some(d) if d.kind == DriverKind::Tmc2209 && d.uart.is_some() => {
                let (Some(u), Some(sense)) = (&d.uart, d.sense_ohm) else {
                    e.at(
                        &s.origin,
                        format!(
                            "board stepper `{}` has a TMC2209 on UART but no `sense-ohm`",
                            res.name
                        ),
                        None,
                    );
                    continue;
                };
                Some((ModuleKind::Tmc2209, u.address, sense, None))
            }
            // A soldered TMC2209 on its own line: address and sense
            // resistor from the board, attached over the line like a
            // socket module.
            Some(d) if d.kind == DriverKind::Tmc2209 && d.comm_pin.is_some() => {
                let (Some(p), Some(address), Some(sense)) =
                    (&d.comm_pin, d.comm_address, d.sense_ohm)
                else {
                    e.at(
                        &s.origin,
                        format!(
                            "board stepper `{}` has a TMC2209 on its own line but no `sense-ohm`",
                            res.name
                        ),
                        None,
                    );
                    continue;
                };
                claim(&mut e, &mref.origin, di, p.as_str(), user.clone());
                Some((ModuleKind::Tmc2209, address, sense, Some(res.name.clone())))
            }
            Some(d) if d.kind == DriverKind::Tmc5160 && d.spi.is_some() => {
                let Some(sense) = d.sense_ohm else {
                    e.at(
                        &s.origin,
                        format!(
                            "board stepper `{}` has a TMC5160 on SPI but no `sense-ohm`",
                            res.name
                        ),
                        None,
                    );
                    continue;
                };
                if let Some(cs) = d.spi.as_ref().and_then(|x| x.cs.as_ref()) {
                    claim(&mut e, &mref.origin, di, cs.as_str(), user.clone());
                }
                Some((ModuleKind::Tmc5160, 0, sense, None))
            }
            Some(d) if d.kind == DriverKind::Socket => {
                socket_tmc.map(|(k, a, sense)| (k, a, sense, Some(res.name.clone())))
            }
            _ => {
                if s.run_current.is_some() || s.max_current.is_some() {
                    e.at(
                        s.spots.at(&["run-current", "max-current"]),
                        format!(
                            "stepper `{}`: run-current needs a driver with a UART and a sense resistor; board stepper `{}` has none",
                            s.name, res.name
                        ),
                        Some("remove `run-current` and set the current on the driver module".into()),
                    );
                }
                None
            }
        };
        if let Some((kind, address, sense, socket_name)) = tmc {
            match s.run_current {
                None => e.at(
                    s.spots.at(&["run-current"]),
                    format!("stepper `{}` needs `run-current` (A RMS): its {} must be configured before the motor can be enabled", s.name, kind.chip()),
                    Some("e.g. `run-current 0.8`; check the motor's rating".into()),
                ),
                Some(i) => {
                    let hw = driver_max_current(kind, sense);
                    if i > hw {
                        e.at(
                            s.spots.at(&["run-current"]),
                            format!(
                                "stepper `{}`: run-current {i} A is above the {}'s {hw:.3} A with a {sense} Ohm sense resistor",
                                s.name,
                                kind.chip()
                            ),
                            None,
                        );
                    }
                    if let Some(m) = s.max_current
                        && i > m
                    {
                        e.at(
                            s.spots.at(&["run-current", "max-current"]),
                            format!("stepper `{}`: run-current {i} A is above its max-current {m} A", s.name),
                            None,
                        );
                    }
                    driver = Some(DriverConfig {
                        kind,
                        address,
                        sense_ohm: sense,
                        socket: socket_name,
                        run_current: i,
                        hold_fraction: s.hold_fraction,
                        chopper: s.chopper,
                        interpolate: s.interpolate,
                        max_current: s.max_current,
                    });
                }
            }
        }

        steppers.push(StepperConfig {
            name: s.name.clone(),
            drives,
            motor: MotorRef {
                device: di,
                name: res.name.clone(),
                index,
            },
            rotation_distance: s.rotation_distance.unwrap_or(1.0),
            full_steps: s.full_steps,
            microsteps: s.microsteps,
            invert: s.invert,
            max_accel: s.max_accel,
            driver,
            module: s.module.clone(),
            origin: s.origin.clone(),
        });
    }
    for (i, a) in steppers.iter().enumerate() {
        if let Some(b) = steppers[..i].iter().find(|b| b.motor == a.motor) {
            e.at(
                &a.origin,
                format!(
                    "stepper `{}` uses motor `{}:{}`, already used by stepper `{}`",
                    a.name, dev_names[a.motor.device], a.motor.name, b.name
                ),
                None,
            );
        }
    }
    unused_motors_in_use(
        &mut e,
        &devices,
        &steppers
            .iter()
            .map(|s| (s.motor.device, s.motor.index, s.name.as_str()))
            .collect::<Vec<_>>(),
    );
    let (mut motor_groups, mut opted_out_groups) =
        motor_group::resolve(&mut e, &raw_roles, &steppers, &dev_names);
    // `comm-pin-idle`: the idle state of module-less sockets' comm pins;
    // the pin is the entry's, so another user of it is an error.
    for (di, d) in devices.iter().enumerate() {
        let with: Vec<u8> = steppers
            .iter()
            .filter(|s| s.motor.device == di)
            .filter(|s| {
                matches!(
                    d.board.resource(&s.motor.name).map(|r| &r.kind),
                    Some(ResourceKind::Stepper(bs)) if socket_tmc(s.module.as_ref(), bs).is_some()
                )
            })
            .map(|s| s.motor.index)
            .collect();
        for (socket, pin, origin) in check_comm_pin_idle(&mut e, d, &with) {
            claim(
                &mut e,
                &origin,
                di,
                &pin,
                format!("`comm-pin-idle` on socket `{socket}`"),
            );
        }
    }

    use kinematics::KinematicsModel as _;
    // The kinematics the machine will build from these roles: validation
    // asks it which motors move an axis and by how much. `None` when the
    // roles do not make one (a role missing: reported above; or the motors
    // do not determine X, Y and Z: refused below); the checks that need
    // it are then skipped.
    let kin_model = kinematics::Kinematics::from_roles(
        kin.map_or(KinematicsKind::Cartesian, |k| k.kind),
        steppers.iter().map(|s: &StepperConfig| s.drives),
    )
    .ok();

    // Axes.
    let mut axes: [Option<AxisConfig>; 3] = [None, None, None];
    // (stall stepper, axis) per sensorless axis so far.
    let mut stall_steppers: Vec<(usize, Axis)> = Vec::new();
    // Where each axis's values were written, for the checks below that
    // compare a value with an axis limit.
    let mut axis_spots: [Option<kiseki_kdl::Spots>; 3] = [None, None, None];
    // `endstop load-cell=` on Z: checked against the load cells below.
    let mut z_load_cell: Option<(String, Origin)> = None;
    for a in raw_axes {
        let Some(ax) = Axis::parse(&a.name) else {
            e.at(
                &a.origin,
                format!("unknown axis `{}`", a.name),
                Some(format!(
                    "{}axes are x, y, z",
                    kiseki_kdl::did_you_mean(&a.name, ["x", "y", "z"])
                )),
            );
            continue;
        };
        axis_spots[ax.index()] = Some(a.spots.clone());
        let (Some(min), Some(max)) = (a.min, a.max) else {
            continue;
        };
        if min >= max {
            e.at(
                a.spots.at(&["position-min", "position-max"]),
                format!("axis {ax}: position-min {min} is not below position-max {max}"),
                None,
            );
        }
        let k = kin.unwrap_or(KinematicsConfig {
            kind: KinematicsKind::Cartesian,
            max_velocity: 1.0,
            max_accel: 1.0,
            square_corner_velocity: SQUARE_CORNER_VELOCITY_DEFAULT,
        });
        let max_velocity = a.max_velocity.unwrap_or(k.max_velocity);
        let max_accel = a.max_accel.unwrap_or(k.max_accel);
        let mut endstop = None;
        if let Some(es) = &a.endstop
            && let Some(ei) = find_dev(&mut e, &es.input)
        {
            endstop = resolve_input(
                &mut e,
                &mut warnings,
                &mut claim,
                (ei, &devices[ei]),
                es,
                "endstop",
                format!("the endstop of axis {ax}"),
            );
        }
        let mut stall = None;
        if let Some(rs) = &a.stall {
            if a.endstop.is_some() || a.eddy_probe.is_some() || a.load_cell.is_some() {
                e.at(
                    &rs.origin,
                    format!(
                        "axis {ax}: one `endstop` per axis (a switch input, an eddy probe, a load cell or `stall=`)"
                    ),
                    None,
                );
            }
            let dup = steppers
                .iter()
                .position(|s| s.name == rs.stepper)
                .and_then(|si| stall_steppers.iter().find(|(s, _)| *s == si));
            if let Some(&(_, other)) = dup {
                e.at(
                    &rs.origin,
                    format!(
                        "axis {ax}: stepper `{}` is already the stall stepper of axis {other}: one DIAG output homes one axis",
                        rs.stepper
                    ),
                    Some(format!(
                        "use another stepper that moves axis {ax} (CoreXY: the other belt motor), or a switch endstop"
                    )),
                );
            } else if let Some((es, st)) = resolve_stall(
                &mut e,
                &mut claim,
                &devices,
                &steppers,
                kin_model.as_ref().map(|k| k.axis_motors(ax)),
                ax,
                rs,
                &mut warnings,
            ) {
                stall_steppers.push((st.stepper, ax));
                endstop = Some(es);
                stall = Some(st);
            }
        }
        let homing = a.homing.as_ref().and_then(|h| {
            let direction = h.direction?;
            let speed = h.speed?;
            let end = if direction == Direction::Min { min } else { max };
            let position = h.position.unwrap_or(end);
            if !(min..=max).contains(&position) {
                e.at(
                    a.spots.at(&["homing/position", "position-min", "position-max"]),
                    format!("axis {ax}: homing position {position} is outside {min}..{max}"),
                    None,
                );
            }
            let second_speed = match (h.second_approach, h.second_speed) {
                (Some(false), Some(_)) => {
                    e.at(
                        a.spots.at(&["homing/second-speed", "homing/second-approach"]),
                        format!("axis {ax}: `second-speed` with `second-approach #false`"),
                        Some("remove `second-speed`, or the `second-approach` line".into()),
                    );
                    None
                }
                (Some(false), None) => None,
                (_, s) => Some(s.unwrap_or(speed / 5.0)),
            };
            if let Some(s) = second_speed
                && s > speed
            {
                e.at(
                    a.spots.at(&["homing/second-speed", "homing/speed"]),
                    format!("axis {ax}: second-speed {s} is above speed {speed}"),
                    None,
                );
            }
            if speed > max_velocity {
                e.at(
                    a.spots.at(&["homing/speed", "max-velocity"]),
                    format!("axis {ax}: homing speed {speed} is above the axis limit {max_velocity} mm/s"),
                    None,
                );
            }
            let retract = h.retract.unwrap_or(5.0);
            if retract >= max - min {
                e.at(
                    a.spots.at(&["homing/retract", "position-min", "position-max"]),
                    format!("axis {ax}: retract {retract} mm is not below the travel {} mm", max - min),
                    None,
                );
            }
            if h.xy.is_some() && ax != Axis::Z {
                e.at(a.spots.at(&["homing/xy-position"]), "`xy-position` is only for homing Z", None);
            }
            if h.xy_speed.is_some() && (ax != Axis::Z || h.xy.is_none()) {
                e.at(
                    a.spots.at(&["homing/xy-speed"]),
                    format!("axis {ax}: `xy-speed` is the speed of Z homing's move to its `xy-position`: only for homing Z, with `xy-position`"),
                    Some(if ax == Axis::Z { "add `xy-position`, or remove `xy-speed`".into() } else { "remove `xy-speed`".into() }),
                );
            }
            let hop = h.hop.unwrap_or_else(|| default_hop(ax, direction, max - min));
            if !(hop.is_finite() && hop.abs() < max - min) {
                e.at(
                    a.spots.at(&["homing/hop", "position-min", "position-max"]),
                    format!("axis {ax}: hop {hop} mm is longer than the travel {} mm (|hop| must be below it)", max - min),
                    None,
                );
            }
            Some(HomingConfig {
                direction,
                position,
                position_set: h.position.is_some(),
                speed,
                second_speed,
                retract,
                accel: h.accel.unwrap_or(max_accel).min(max_accel),
                xy: h.xy,
                // Resolved below, once X and Y are known.
                xy_speed: h.xy_speed.unwrap_or(0.0),
                xy_accel: 0.0,
                random_distance: h.random_distance.unwrap_or(0.0),
                hop,
                hop_set: h.hop.is_some(),
            })
        });
        let mut homing = homing;
        if let (Some(st), Some(rh)) = (&stall, &a.homing) {
            if rh.second_speed.is_some() || rh.second_approach == Some(true) {
                e.at(
                    a.spots.at(&["homing/second-speed", "homing/second-approach"]),
                    format!("axis {ax}: sensorless homing has one approach: `second-speed` and `second-approach #true` do not apply"),
                    Some("StallGuard needs speed (datasheet 11.5): a slow second approach would not detect the stall; remove the lines".into()),
                );
            }
            if let Some(h) = &mut homing {
                h.second_speed = None;
                let s = &steppers[st.stepper];
                // Belt (motor) speed of the homing move: CoreXY moves A and
                // B by the axis distance each, cartesian the axis motor (the
                // stall stepper's constant share along the axis; a
                // kinematics without one is refused below).
                let share = kin_model
                    .as_ref()
                    .and_then(|k| k.const_share(st.stepper, ax))
                    .map(f64::abs);
                if let Some(share) = share {
                    let rps = h.speed * share / s.rotation_distance;
                    // DIAG is enabled from STALL_ENABLE_FRACTION x the homing
                    // speed (TCOOLTHRS): that speed, not the homing speed, must
                    // clear the floor, or StallGuard would be armed inside the
                    // band the datasheet calls unstable.
                    let enable = STALL_ENABLE_FRACTION * rps;
                    if enable < STALL_MIN_RPS {
                        e.at(
                        a.spots.at(&["homing/speed"]),
                        format!(
                            "axis {ax}: homing speed {} mm/s turns stepper `{}` at {rps:.2} rev/s, so StallGuard is enabled from {enable:.2} rev/s ({STALL_ENABLE_FRACTION} x the homing speed); it needs at least {STALL_MIN_RPS} rev/s there (datasheet Rev. 1.09 section 11.5, p. 59: unstable well below 1 rev/s)",
                            h.speed, s.name
                        ),
                        Some(format!(
                            "raise `speed` to at least {} mm/s",
                            (STALL_MIN_RPS / STALL_ENABLE_FRACTION * s.rotation_distance
                                / share)
                            .ceil()
                        )),
                    );
                    }
                }
                // A stall inside the acceleration distance is suspect and
                // retried after backing off 2 x retract: from the end the
                // retry must reach the homing speed before the end again.
                let v = h.speed.min(k.max_velocity);
                let acc = h.accel.min(k.max_accel);
                let accel_dist = if acc > 0.0 {
                    v * v / (2.0 * acc)
                } else {
                    f64::INFINITY
                };
                if accel_dist >= 2.0 * h.retract {
                    e.at(
                        a.spots.at(&["homing/retract", "homing/accel", "homing/speed"]),
                        format!(
                            "axis {ax}: the homing move needs {accel_dist:.2} mm to reach {v} mm/s at {acc} mm/s^2, not less than the back-off of 2 x retract = {:.2} mm: from the end a sensorless retry could never reach its speed",
                            2.0 * h.retract
                        ),
                        Some(format!(
                            "raise `retract` above {:.1} mm or the homing `accel`",
                            accel_dist / 2.0
                        )),
                    );
                }
            }
        }
        if stall.is_some() && a.homing.is_none() {
            e.at(
                &a.origin,
                format!("axis {ax}: `endstop stall=` needs a `homing` block"),
                None,
            );
        }
        axes[ax.index()] = Some(AxisConfig {
            axis: ax,
            min,
            max,
            max_velocity,
            max_accel,
            endstop,
            stall,
            eddy_probe: a.eddy_probe.as_ref().map(|p| p.0.clone()),
            load_cell: a.load_cell.as_ref().map(|p| p.0.clone()),
            probe_offset: a.probe_offset.as_ref().map(|p| (p.0, p.1)),
            input_shaper: a.input_shaper.as_ref().map(|p| p.0),
            // Eddy-probe homing: one approach, the probe's reading sets Z.
            // Load-cell homing: both approaches at the load cell's
            // `probe-speed` (`second_speed` only says whether there is a
            // second one).
            homing: homing.map(|mut h| {
                if a.eddy_probe.is_some() {
                    h.second_speed = None;
                }
                h
            }),
        });
        if let Some((_, oo)) = &a.input_shaper
            && ax == Axis::Z
        {
            e.at(
                oo,
                "axis Z: `input-shaper` is only for X and Y".to_string(),
                None,
            );
        }
        if let Some((.., oo)) = &a.probe_offset {
            if ax != Axis::Z {
                e.at(oo, format!("axis {ax}: `probe-offset` is only for Z"), None);
            } else if a.endstop.is_none()
                || a.stall.is_some()
                || a.eddy_probe.is_some()
                || a.load_cell.is_some()
            {
                e.at(
                    oo,
                    "axis Z: `probe-offset` is for a switch-type probe as the Z endstop (`endstop \"<device>:<input>\"`); the eddy probe has its own `offset`, and a load cell measures at the nozzle",
                    None,
                );
            }
        }
        if let Some((pn, po)) = &a.eddy_probe {
            if a.endstop.is_some() {
                e.at(
                    po,
                    format!("axis {ax}: both an endstop input and `endstop eddy-probe=`"),
                    None,
                );
            }
            if ax != Axis::Z {
                e.at(
                    po,
                    format!("axis {ax}: only Z homes against an eddy probe"),
                    None,
                );
            }
            if let Some(h) = &a.homing {
                if h.direction != Some(Direction::Min) {
                    e.at(
                        a.spots.at(&["homing/direction"]),
                        format!(
                            "axis {ax}: eddy-probe homing is toward the bed: `direction \"min\"`"
                        ),
                        None,
                    );
                }
                if h.position.is_some() || h.second_speed.is_some() || h.second_approach.is_some() {
                    e.at(
                        a.spots.at(&["homing/position", "homing/second-speed", "homing/second-approach"]),
                        format!("axis {ax}: `position`, `second-speed` and `second-approach` do not apply to eddy-probe homing (the probe's reading sets Z)"),
                        None,
                    );
                }
            }
            let _ = pn;
        }
        if let Some((ln, lo)) = &a.load_cell {
            if ax == Axis::Z {
                z_load_cell = Some((ln.clone(), lo.clone()));
            }
            if a.endstop.is_some() || a.eddy_probe.is_some() {
                e.at(
                    lo,
                    format!(
                        "axis {ax}: one `endstop` per axis (a switch input, an eddy probe, a load cell or `stall=`)"
                    ),
                    None,
                );
            }
            if ax != Axis::Z {
                e.at(
                    lo,
                    format!("axis {ax}: only Z homes against a load cell"),
                    None,
                );
            }
            if let Some(h) = &a.homing {
                if h.direction != Some(Direction::Min) {
                    e.at(
                        a.spots.at(&["homing/direction"]),
                        format!(
                            "axis {ax}: load-cell homing is toward the bed: `direction \"min\"`"
                        ),
                        None,
                    );
                }
                if h.second_speed.is_some() {
                    e.at(
                        a.spots.at(&["homing/second-speed"]),
                        format!("axis {ax}: `second-speed` does not apply to load-cell homing: every approach runs at the load cell's `probe-speed`"),
                        Some("remove `second-speed`; `second-approach #false` makes one approach".into()),
                    );
                }
            }
        }
    }
    // Z's move to its `xy-position`: unset `xy-speed` is the slower of X's
    // and Y's homing speeds; the acceleration the smaller of their homing
    // accelerations (an axis without homing: its own limits).
    if let (Some(x), Some(y)) = (&axes[0], &axes[1]) {
        let sa = |c: &AxisConfig| {
            c.homing
                .as_ref()
                .map_or((c.max_velocity, c.max_accel), |h| (h.speed, h.accel))
        };
        let ((xs, xa), (ys, ya)) = (sa(x), sa(y));
        if let Some(h) = axes[2].as_mut().and_then(|z| z.homing.as_mut())
            && h.xy.is_some()
        {
            if h.xy_speed == 0.0 {
                h.xy_speed = xs.min(ys);
            }
            h.xy_accel = xa.min(ya);
        }
    }
    if let (Some(z), Some(x), Some(y)) = (&axes[2], &axes[0], &axes[1])
        && let Some(h) = &z.homing
        && let Some((px, py)) = h.xy
    {
        for (v, c, n) in [(px, x, "X"), (py, y, "Y")] {
            if !(c.min..=c.max).contains(&v) {
                e.at(
                    axis_spots[2]
                        .as_ref()
                        .map_or(&file_origin, |s| s.at(&["homing/xy-position"])),
                    format!(
                        "axis Z: homing xy-position {n} {v} is outside the {n} limits {}..{}",
                        c.min, c.max
                    ),
                    None,
                );
            }
        }
    }
    for ax in Axis::ALL {
        let has_stepper = kin_model
            .as_ref()
            .is_some_and(|k| !k.axis_motors(ax).is_empty());
        match &axes[ax.index()] {
            None if has_stepper || e.0.is_empty() => e.at(
                &file_origin,
                format!("no `axis \"{}\"`", ax.name()),
                Some(format!(
                    "add `axis \"{}\" {{ position-min 0; position-max 200 }}`",
                    ax.name()
                )),
            ),
            Some(a) => {
                if a.homing.is_some()
                    && a.endstop.is_none()
                    && a.eddy_probe.is_none()
                    && a.load_cell.is_none()
                    && !board_failed
                {
                    e.at(
                        &file_origin,
                        format!("axis {ax} has `homing` but no `endstop`"),
                        Some(format!(
                            "add `endstop \"<device>:<input>\" trigger=\"low\"` to `axis \"{}\"`",
                            ax.name()
                        )),
                    );
                }
                if a.endstop.is_some() && a.homing.is_none() {
                    warnings.push(
                        file_origin.diag(format!("axis {ax} has an endstop but no `homing`"), None),
                    );
                }
            }
            None => {}
        }
    }
    let mut emergency_stops = Vec::new();
    for s in &raw_emergency_stops {
        let Some(di) = find_dev(&mut e, &s.input.input) else {
            continue;
        };
        if let Some(input) = resolve_input(
            &mut e,
            &mut warnings,
            &mut claim,
            (di, &devices[di]),
            &s.input,
            "emergency-stop",
            format!("the emergency stop button `{}`", s.name),
        ) {
            emergency_stops.push(EmergencyStopConfig {
                name: s.name.clone(),
                input,
            });
        }
    }
    let mut find = find_dev;
    // A toolhead's heater is a hotend.
    thermal::toolhead_heaters(
        &mut raw_heaters,
        &raw_toolheads
            .iter()
            .filter_map(|t| {
                t.heater
                    .as_ref()
                    .map(|(h, o)| (h.as_str(), o, t.name.as_str()))
            })
            .collect::<Vec<_>>(),
        &mut e,
    );
    let (accelerometers, resonance_test) = accelerometer::resolve(
        &devices,
        &mut find,
        &spi_buses,
        &rtd_buses,
        raw_accels,
        raw_resonance_test,
        kin.as_ref().map_or(0.0, |k| k.max_accel),
        &mut warnings,
        &mut e,
    );
    let (rtds, channels) = rtd::resolve(
        &devices,
        &mut find,
        &mut claim,
        &spi_buses,
        &steppers
            .iter()
            .map(|s| {
                let user = format!("stepper `{}`", s.name);
                (s.motor.device, s.motor.name.clone(), user)
            })
            .collect::<Vec<_>>(),
        &accelerometers,
        &rtd::thermistors_used(
            &devices,
            raw_heaters
                .iter()
                .filter_map(|h| h.sensor.as_ref())
                .chain(raw_sensors.iter().filter_map(|s| s.sensor.as_ref())),
        ),
        raw_rtds,
        &mut e,
    );
    let (heaters, sensors, fans) = thermal::resolve(
        &devices,
        &mut find,
        &mut claim,
        (&rtds, &channels),
        (raw_heaters, raw_fans, raw_sensors),
        &steppers.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        &mut e,
        &mut warnings,
    );
    check_toolheads(&raw_toolheads, &heaters, &fans, &mut e, &mut warnings);
    let leds = thermal::resolve_leds(&devices, &mut find, &mut claim, raw_leds, &mut e);
    let neopixels = neopixel::resolve(
        &devices,
        &mut find,
        &mut claim,
        &leds.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        raw_neopixels,
        &mut e,
    );
    warnings.extend(
        neopixels
            .iter()
            .filter_map(|n| n.dark_warning(&devices[n.device].name)),
    );
    let stepper_mirror = stepper_mirror::resolve(
        &devices,
        &mut find,
        &mut claim,
        &steppers
            .iter()
            .map(|s| (s.name.as_str(), s.motor.device, s.motor.index))
            .collect::<Vec<_>>(),
        &stepper_names,
        raw_mirror,
        &mut e,
    );
    let i2c_buses = i2c_bus::resolve(&devices, &mut find, raw_i2c_buses, &mut e);
    let z_devices: Vec<usize> = steppers
        .iter()
        .filter(|s| s.drives == Drives::Axis(Role::Z))
        .map(|s| s.motor.device)
        .collect();
    let load_cells = load_cell::resolve(&devices, &mut find, &z_devices, raw_load_cells, &mut e);
    if let Some((name, at)) = &z_load_cell {
        match load_cells.iter().find(|l| &l.name == name) {
            Some(l) => {
                let zmax = axes[2].as_ref().map_or(f64::INFINITY, |z| z.max_velocity);
                if l.probe_speed > zmax {
                    e.at(
                        &l.origin,
                        format!(
                            "load-cell `{}`: probe-speed {} mm/s is above the Z axis limit {zmax} mm/s",
                            l.name, l.probe_speed
                        ),
                        None,
                    );
                }
            }
            None if e.0.is_empty() => {
                let names: Vec<&str> = load_cells.iter().map(|l| l.name.as_str()).collect();
                e.at(
                    at,
                    format!("axis Z: no load-cell `{name}`"),
                    Some(if names.is_empty() {
                        "add a top-level `load-cell` node for the nozzle's load cell".into()
                    } else {
                        format!(
                            "{}load cells: {}",
                            kiseki_kdl::did_you_mean(name, names.iter().copied()),
                            names.join(", ")
                        )
                    }),
                );
            }
            None => {}
        }
    }
    let mut eddy_probe = eddy_probe::resolve(
        &devices,
        &mut find,
        &mut claim,
        &i2c_buses,
        raw_eddy_probes,
        path,
        &saved_data::path_for(path),
        &mut e,
        &mut warnings,
    );
    if let Some(z) = &axes[2]
        && let Some(pn) = &z.eddy_probe
    {
        match &mut eddy_probe {
            Some(p) if p.name == *pn => {
                let xy = z.homing.as_ref().and_then(|h| h.xy);
                // `calibration-xy` defaults to the Z homing `xy-position`;
                // without either it is an error below (calibration goes to
                // a stated place; homing in place needs no position).
                if p.calibration_xy.0.is_nan()
                    && let Some(xy) = xy
                {
                    p.calibration_xy = xy;
                }
                if let Some(h) = &z.homing {
                    let lim = p.max_homing_speed();
                    if h.speed > lim {
                        e.at(
                            &p.origin,
                            format!(
                                "axis Z: eddy-probe homing speed {} mm/s is above the eddy probe's limit {lim:.2} mm/s (at most {} mm/s and a quarter of home-trigger-height per stop latency, docs/eddy-probe.md)",
                                h.speed, eddy_probe::EDDY_PROBE_MAX_HOMING_SPEED
                            ),
                            None,
                        );
                    }
                }
                // Eddy-probe homing and calibration place the COIL over the
                // given point (the nozzle goes to point - offset): both the
                // coil point and the nozzle point must lie inside the X/Y
                // limits (the only bed geometry known here). A point that
                // is inside the limits but off the bed still homes into
                // the bed: docs/eddy-probe.md, "Approach bounds".
                if let (Some(x), Some(y)) = (&axes[0], &axes[1]) {
                    for (what, (cx, cy)) in [
                        ("xy-position", xy),
                        ("calibration-xy", Some(p.calibration_xy)),
                    ]
                    .into_iter()
                    .filter_map(|(w, v)| v.map(|v| (w, v)))
                    {
                        let (nx, ny) = (cx - p.offset.0, cy - p.offset.1);
                        for (who, (px, py)) in [("coil", (cx, cy)), ("nozzle", (nx, ny))] {
                            if !(x.min..=x.max).contains(&px) || !(y.min..=y.max).contains(&py) {
                                e.at(
                                    &p.origin,
                                    format!("eddy-probe `{}`: for {what} X{cx} Y{cy} (the coil's position) the {who} is at X{px} Y{py}, outside the X/Y limits X{}..{} Y{}..{} (coil offset X{} Y{})", p.name, x.min, x.max, y.min, y.max, p.offset.0, p.offset.1),
                                    Some("for eddy-probe homing `xy-position` and `calibration-xy` are where the coil goes; the nozzle goes there minus `offset`".into()),
                                );
                            }
                        }
                    }
                }
                if let Some(t) = &p.tap
                    && let Some((m, help)) = t.problem(z.max_accel, p.calibrate.height)
                {
                    e.at(
                        &p.origin,
                        format!("eddy-probe `{}`: {m}", p.name),
                        Some(help),
                    );
                }
                // A homing tap's nozzle, and before it the coil, anywhere
                // over the disc about the homing spot.
                if let (Some(x), Some(y), Some(h), Some((cx, cy))) =
                    (&axes[0], &axes[1], &z.homing, xy)
                    && p.tap.is_some()
                {
                    let r = h.random_distance;
                    let reach = |c: f64, a: &AxisConfig| a.min <= c - r && c + r <= a.max;
                    for (who, (px, py)) in [
                        ("nozzle", (cx - p.offset.0, cy - p.offset.1)),
                        ("coil", (cx - 2.0 * p.offset.0, cy - 2.0 * p.offset.1)),
                    ] {
                        if !(reach(px, x) && reach(py, y)) {
                            e.at(
                                &p.origin,
                                format!("eddy-probe `{}`: a tap within {r} mm (`random-distance`) of where the nozzle stands at the Z `xy-position` needs the {who} there, so the toolhead within {r} mm of X{px} Y{py}, which is not all inside the X/Y limits X{}..{} Y{}..{}", p.name, x.min, x.max, y.min, y.max),
                                Some("lower `random-distance`, or move `xy-position`".into()),
                            );
                        }
                    }
                }
            }
            // A device whose board did not load may have carried the probe.
            _ if board_failed => {}
            _ => e.at(
                &file_origin,
                format!("axis Z: `endstop eddy-probe=\"{pn}\"`: no eddy-probe named `{pn}`"),
                None,
            ),
        }
    }
    for ax in Axis::ALL {
        if let Some(a) = &axes[ax.index()]
            && let Some(h) = &a.homing
            && h.random_distance > 0.0
            && !board_failed
            && !(ax == Axis::Z
                && h.xy.is_some()
                && (a.load_cell.is_some()
                    || a.eddy_probe.is_some()
                        && eddy_probe.as_ref().is_some_and(|p| p.tap.is_some())))
        {
            e.at(
                axis_spots[ax.index()]
                    .as_ref()
                    .map_or(&file_origin, |s| s.at(&["homing/random-distance"])),
                format!("axis {ax}: `random-distance` is for homing Z by tap or through a load cell: it needs `xy-position`, and a load cell or an eddy probe with a `tap` block"),
                Some("remove `random-distance`".into()),
            );
        }
    }
    // Load-cell homing's nozzle, anywhere over the disc.
    if let (Some(x), Some(y), Some(z)) = (&axes[0], &axes[1], &axes[2])
        && z.load_cell.is_some()
        && let Some(h) = &z.homing
        && let Some((px, py)) = h.xy
        && h.random_distance > 0.0
    {
        let r = h.random_distance;
        let reach = |c: f64, a: &AxisConfig| a.min <= c - r && c + r <= a.max;
        if !(reach(px, x) && reach(py, y)) {
            e.at(
                axis_spots[2]
                    .as_ref()
                    .map_or(&file_origin, |s| s.at(&["homing/random-distance"])),
                format!("axis Z: homing within {r} mm (`random-distance`) of `xy-position` X{px} Y{py} is not all inside the X/Y limits X{}..{} Y{}..{}", x.min, x.max, y.min, y.max),
                Some("lower `random-distance`, or move `xy-position`".into()),
            );
        }
    }
    if let Some(p) = &eddy_probe
        && p.calibration_xy.0.is_nan()
    {
        e.at(
            &p.origin,
            format!(
                "eddy-probe `{}`: give `calibration-xy` (no Z homing `xy-position` to default to)",
                p.name
            ),
            None,
        );
    }
    // The speed of eddy Z homing's guarded move to its `xy-position`.
    let kin_max_velocity = kin.as_ref().map_or(0.0, |k| k.max_velocity);
    // A Z tilt or bed mesh is configured (even if it fails to resolve).
    let has_procedure = raw_ztilt.is_some() || raw_mesh.is_some();
    let probing = probing::resolve(
        raw_probing,
        axes[2].as_ref().is_some_and(|z| z.eddy_probe.is_some()),
        &mut e,
    );
    // Load-cell Z: every approach's start must leave the free travel the
    // contact fit needs (the acceleration and six readings at speed),
    // with a quarter to spare: homing's second approach (`retract`), the
    // probe descents (`lift` above the homing position) and the samples
    // after the first (`sample-retract`). Checked again at run time.
    if let (Some(z), Some((name, _))) = (&axes[2], &z_load_cell)
        && let Some(l) = load_cells.iter().find(|l| &l.name == name)
    {
        let (kv, ka) = kin.as_ref().map_or((f64::INFINITY, f64::INFINITY), |k| {
            (k.max_velocity, k.max_accel)
        });
        let need = load_cell::min_free_travel(
            l,
            l.probe_speed,
            z.max_velocity.min(kv),
            z.max_accel.min(ka),
        );
        let want = load_cell::FREE_TRAVEL_SPARE * need;
        let help = || {
            Some(format!(
                "at probe-speed {} mm/s and probe-accel {} mm/s^2 the axis needs {need:.3} mm to reach speed and take {} readings before the contact, which the fit needs to tell a contact from a nozzle already on the bed; this asks {want:.3} mm (a quarter to spare): raise the value, or raise `probe-accel`",
                l.probe_speed,
                l.probe_accel,
                load_cell::READINGS_BEFORE_CONTACT
            ))
        };
        let short = |what: &str, v: f64| {
            format!(
                "load-cell `{}`: {what} {v} mm leaves less than the {want:.3} mm of free travel the load cell's approach needs",
                l.name
            )
        };
        if let Some(h) = &z.homing {
            if h.second_speed.is_some() && h.retract < want {
                e.at(
                    &l.origin,
                    short(
                        "Z homing `retract`, where the second approach starts,",
                        h.retract,
                    ),
                    help(),
                );
            }
            if let probing::ProbeHeight::Lift(lift) = probing.height
                && lift - h.position < want
            {
                let at = probing.height_origin.as_ref().unwrap_or(&l.origin);
                e.at(at, short("`probing { lift }`, where each probe descent starts, above the homing position,", lift - h.position), help());
            }
        }
        if probing.samples > 1 && probing.sample_retract < want {
            let at = probing.origin.as_ref().unwrap_or(&l.origin);
            e.at(
                at,
                short(
                    "`probing { sample-retract }`, where each sample after the first starts,",
                    probing.sample_retract,
                ),
                help(),
            );
        }
    }
    let z_tilt_at = raw_ztilt.as_ref().map(|t| t.origin.clone());
    let z_tilt = ztilt::resolve(
        raw_ztilt,
        &steppers,
        &axes,
        &probing,
        eddy_probe.as_ref(),
        kin_max_velocity,
        &mut e,
    );
    let bed_bounds = bed_bounds::resolve(raw_bed_bounds, &axes, &axis_spots, &mut e);
    let gantry_level = gantry_level::resolve(
        raw_gantry_level,
        &gantry_level::Around {
            steppers: &steppers,
            axes: &axes,
            probing: &probing,
            bed_bounds: bed_bounds.as_ref(),
            eddy: eddy_probe.as_ref(),
            kin_max_velocity,
            has_bed_bounds,
            z_tilt: z_tilt_at.as_ref(),
        },
        &mut e,
    );
    let bed_mesh = mesh::resolve(
        raw_mesh,
        &axes,
        eddy_probe.as_ref(),
        &probing,
        kin_max_velocity,
        &mut e,
    );
    // The eddy reading window is checked per procedure with that
    // procedure's depth: `ztilt::resolve` (Z tilt's own depth) and
    // `mesh::resolve` (`max-range`) above, at load and again at run time.
    // `probe.at` is checked only at run time, before any motion
    // (`bed_probe`). `scan-height` within `position-max` does not depend on
    // the calibration: checked here for every eddy Z endstop.
    if let Some(z) = &axes[2]
        && z.eddy_probe.is_some()
    {
        probing::check_scan_height_max(&probing, z, &file_origin, &mut e);
    }
    // The travel guard settings: eddy Z endstop only, `guard-slope` with a
    // coil offset. The guard rule per procedure is checked with Z tilt's
    // and the mesh's depths above; `probe.at`'s depth, as its reading
    // window, only at run time when one of them is configured, and here
    // when neither is (so a config with no procedure still has its slope
    // checked at load; skipped when that window itself does not hold).
    let eddy_z = axes[2].as_ref().is_some_and(|z| z.eddy_probe.is_some());
    probing::check_guard_settings(
        &probing,
        eddy_probe.as_ref().filter(|_| eddy_z).map(|p| p.offset),
        &mut e,
    );
    if let (Some(z), Some(p), false) = (&axes[2], &eddy_probe, has_procedure)
        && z.eddy_probe.is_some()
    {
        let depth = probing::probe_at_depth(None, None);
        probing::check_guard(
            &probing,
            p.offset,
            probing::GuardSpeeds::of(&probing, z, kin_max_velocity, p.extra_trigger_s()),
            p.calibrate.height,
            (depth, &format!("the probe-at depth {depth}")),
            "probe-at",
            &file_origin,
            &mut e,
        );
    }
    if !e.0.is_empty() {
        return Err(Error(e.0));
    }
    let (Some(kinematics), [Some(x), Some(y), Some(z)]) = (kin, axes) else {
        return Err(Error(vec![
            file_origin.diag("incomplete config".into(), None),
        ]));
    };
    let mut toolheads = Vec::new();
    for t in raw_toolheads {
        let extruder = t.extruder.map(|x| {
            let max_velocity = x.max_velocity.unwrap_or(50.0);
            let max_accel = x.max_accel.unwrap_or(5000.0);
            let nozzle = x.nozzle_diameter.unwrap_or(0.4);
            let ex = ExtruderConfig {
                steppers: x
                    .steppers
                    .iter()
                    .filter_map(|(n, _)| steppers.iter().position(|s| &s.name == n))
                    .collect(),
                max_velocity,
                max_accel,
                max_only_velocity: x.max_only_velocity.unwrap_or(max_velocity),
                max_only_accel: x.max_only_accel.unwrap_or(max_accel),
                e_jump: x.e_jump.unwrap_or(1.0),
                pressure_advance: x.pressure_advance.unwrap_or(0.0),
                pressure_advance_smooth_time: x
                    .pressure_advance_smooth_time
                    .unwrap_or(PRESSURE_ADVANCE_SMOOTH_DEFAULT),
                filament_diameter: x.filament_diameter.unwrap_or(1.75),
                nozzle_diameter: nozzle,
                max_cross_section: x.max_cross_section.unwrap_or(4.0 * nozzle * nozzle),
                allow_cold: x.allow_cold.unwrap_or(false),
                min_extrude_temp: x.min_extrude_temp.unwrap_or(MIN_EXTRUDE_TEMP_DEFAULT),
                retraction: x.retraction.as_ref().map(|r| RetractionConfig {
                    length: r.length,
                    speed: r.speed,
                    unretract_speed: r.unretract_speed.unwrap_or(r.speed),
                    unretract_extra_length: r.unretract_extra_length,
                    z_hop: r.z_hop,
                }),
            };
            (ex, x.spots)
        });
        if let Some((x, spots)) = &extruder
            && let Some(r) = x.retraction
        {
            for (key, v) in [("speed", r.speed), ("unretract-speed", r.unretract_speed)] {
                if v > x.max_only_velocity {
                    // The value, or `speed` when `unretract-speed` is its
                    // default; the limit if that was written later.
                    let k = format!("retraction/{key}");
                    let v_at = if spots.get(&k).is_some() {
                        k.as_str()
                    } else {
                        "retraction/speed"
                    };
                    return Err(Error(vec![spots.at(&[v_at, "max-extrude-only-velocity"]).diag(
                        format!(
                            "retraction `{key}` {v} mm/s is above the extruder's extrude-only velocity limit {} mm/s",
                            x.max_only_velocity
                        ),
                        Some(
                            "lower it, or raise `max-extrude-only-velocity` in the toolhead's `extruder`"
                                .into(),
                        ),
                    )]));
                }
            }
        }
        toolheads.push(ToolheadConfig {
            name: t.name,
            // Checked: with one toolhead `tool=` may be left out (0).
            tool: t.tool.map_or(0, |(n, _)| n),
            heater: t.heater.map(|(h, _)| h),
            part_fan: t.part_fan.map(|(f, _)| f),
            extruder: extruder.map(|(x, _)| x),
            origin: t.origin,
        });
    }
    sort_toolheads(
        &mut toolheads,
        &mut steppers,
        &mut motor_groups,
        &mut opted_out_groups,
    );
    // The heater a toolhead's extruder melts for carries its minimum.
    let mut heaters = heaters;
    for t in &toolheads {
        if let (Some(h), Some(x)) = (&t.heater, &t.extruder)
            && let Some(h) = heaters.iter_mut().find(|c| &c.name == h)
        {
            h.min_extrude_temp = Some(x.min_extrude_temp);
        }
    }
    let mut cfg = PrinterConfig {
        machine,
        file: path.to_path_buf(),
        saved_data: saved_data::path_for(path),
        source: Source(LoadOptions {
            overrides: opts.overrides.renewed(),
            ..opts.clone()
        }),
        base: Base::default(),
        overlays: Vec::new(),
        devices,
        steppers,
        motor_groups,
        opted_out_groups,
        kinematics,
        axes: vec![x, y, z],
        heaters,
        sensors,
        fans,
        leds,
        neopixels,
        toolheads,
        eddy_probe,
        z_tilt,
        gantry_level,
        probing,
        bed_bounds,
        bed_mesh,
        gcode_offset: raw_gcode_offset.unwrap_or_default(),
        exclude_object: raw_exclude_object.unwrap_or_default(),
        accelerometers,
        rtds,
        channels,
        load_cells,
        emergency_stops,
        spi_buses,
        i2c_buses,
        resonance_test,
        stepper_mirror,
        macros: macros::Macros::default(),
        plugins: raw_plugins,
        warnings,
        overridden: Vec::new(),
        #[cfg(any(test, feature = "test-kinematics"))]
        test_kinematics: None,
    };
    // The kinematics the machine will build from these roles: one it
    // cannot run (no exact segments) fails here, at load, so `check` and
    // the daemon's `config-error` report it and no device is opened.
    let built = kinematics::Kinematics::from_config(&cfg).and_then(|k| {
        kinematics::exact_map(&k)?;
        // Every axis that homes along itself needs a constant share for
        // each of its motors (proposal 5.3): refused here, never part way
        // through a homing at homing current.
        for a in cfg.axes.iter().filter(|a| a.homing.is_some()) {
            kinematics::per_axis_homing_shares(&k, a.axis, &|i| cfg.steppers[i].name.clone())?;
        }
        Ok(())
    });
    if let Err(msg) = built {
        return Err(Error(vec![kin_origin.diag(msg, None)]));
    }
    let (raw_macros, renamed) = macros::stack(raw_macros, &cfg).map_err(Error)?;
    macros::compile_plugins(&raw_macros, &mut cfg).map_err(Error)?;
    cfg.macros.renamed = renamed;
    cfg.macros.list = macros::compile(&raw_macros, &cfg).map_err(Error)?;
    for d in &cfg.macros.list {
        let lower = d.name.to_ascii_lowercase();
        if macros::CLIENT_WORDS.contains(&lower.as_str()) {
            cfg.warnings.push(d.origin.diag(
                format!(
                    "macro {}: `{lower}` is also a ks console command; typed in lower case it runs that command, in upper case this macro",
                    d.name
                ),
                Some("rename the macro to avoid the confusion".into()),
            ));
        }
    }
    Ok(cfg)
}
