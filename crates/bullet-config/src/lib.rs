// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Printer configuration loader (`docs/config.md`).
//!
//! A printer config is a KDL v2 file with a closed vocabulary (format 1):
//! `device` (a board instance and its link), `stepper` (a motor, its
//! mechanics, driver settings and endstop), `kinematics`, `axis` (limits
//! and homing). Files are layered with `include` and the same whole-node
//! replace / explicit `remove` rules as board files (shared code in
//! `bullet-kdl`). [`PrinterConfig::load`] parses, resolves includes, loads
//! the board files the devices name, checks every reference against them
//! and returns the typed config, or every problem found with file, line,
//! column and a hint.
//!
//! ```no_run
//! let cfg = bullet_config::PrinterConfig::load("printers/ender3-skr-mini.kdl", &Default::default())?;
//! println!("{}", cfg.summary());
//! # Ok::<(), bullet_config::Error>(())
//! ```
#![forbid(unsafe_code)]

mod parse;

pub use bullet_board::model::Bootloader;
pub use bullet_kdl::{Diagnostic, Error, Origin};

use bullet_board::model::{DriverKind, LinkKind as BoardLinkKind, ResourceKind};
use bullet_board::{Board, DeviceChoices};
use bullet_kdl::Ctx;
use parse::{FileDoc, Item, Top};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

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
    pub node_id: Option<u8>,
    pub sim: bool,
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
}

#[derive(Clone, Debug)]
pub(crate) struct RawEndstop {
    pub input: Ref,
    pub active_high: bool,
    pub min_duration_us: f64,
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
    pub endstop: Option<RawEndstop>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawKinematics {
    pub kind: KinematicsKind,
    pub max_velocity: Option<f64>,
    pub max_accel: Option<f64>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawHoming {
    pub direction: Option<Direction>,
    pub position: Option<f64>,
    pub speed: Option<f64>,
    pub second_speed: Option<f64>,
    pub retract: Option<f64>,
    pub accel: Option<f64>,
    pub xy: Option<(f64, f64)>,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawAxis {
    pub name: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub max_velocity: Option<f64>,
    pub max_accel: Option<f64>,
    pub homing: Option<RawHoming>,
    pub origin: Origin,
}

// ------------------------------------------------------------------ resolved model

/// Kinematics kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KinematicsKind {
    /// One motor (or several in parallel) per axis.
    Cartesian,
    /// CoreXY: motor A moves `x + y`, motor B `x - y` (steppers `x` and `y`).
    CoreXy,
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

/// How the host reaches a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A serial port (USB CDC-ACM or UART), stream framing.
    Serial {
        /// Device path (`/dev/serial/by-id/...`).
        path: String,
    },
    /// SocketCAN.
    Can {
        /// Interface (`can0`).
        interface: String,
        /// Node id: the host sends on `0x100 + 2 * id`, the device on
        /// `0x101 + 2 * id` (PROPOSED; id 0 is the default pair).
        node_id: u8,
    },
    /// A simulated device (`sim=#true`, or every device with `--sim`).
    Sim,
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Transport::Serial { path } => write!(f, "serial {path}"),
            Transport::Can { interface, node_id } => write!(f, "CAN {interface} node {node_id}"),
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

/// The link a device instance uses.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkConfig {
    /// Board link name (`"usb"`, `"can"`, ...).
    pub name: String,
    /// Physical layer from the board file.
    pub kind: LinkClass,
    /// How the host reaches it.
    pub transport: Transport,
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
    /// Link, bootloader, flash and jumper choices.
    pub choices: DeviceChoices,
    /// The chosen link.
    pub link: LinkConfig,
    /// Host-loss timeout the host sets on the device at bring-up
    /// (`host-loss-timeout`; default 5 s).
    pub host_loss_timeout: HostLossTimeout,
    /// Where it is defined.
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
        Self::Millis(bullet_proto::HOST_TIMEOUT_DEFAULT_MS)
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

/// TMC2209 settings of one stepper.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverConfig {
    /// UART address (board file).
    pub address: u8,
    /// Sense resistor (board file), ohms.
    pub sense_ohm: f64,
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

/// An endstop input.
#[derive(Clone, Debug, PartialEq)]
pub struct EndstopConfig {
    /// Device index.
    pub device: usize,
    /// Board input name.
    pub name: String,
    /// Firmware input index.
    pub index: u8,
    /// Triggered when the line is high (`trigger="high"`).
    pub active_high: bool,
    /// The level must hold this long to count (debounce), µs.
    pub min_duration_us: f64,
}

/// A stepper motor.
#[derive(Clone, Debug, PartialEq)]
pub struct StepperConfig {
    /// Name (`"x"`, `"z1"`).
    pub name: String,
    /// The axis whose name it carries (`x`, `y`, `z` plus digits). For
    /// CoreXY, `x*` steppers are motor A (`x + y`), `y*` motor B (`x - y`).
    pub axis: Axis,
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
    /// Driver settings, for a driver with a register bus.
    pub driver: Option<DriverConfig>,
    /// The endstop this stepper's axis homes against.
    pub endstop: Option<EndstopConfig>,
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
    /// First approach speed, mm/s.
    pub speed: f64,
    /// Second approach speed, mm/s (default speed / 5).
    pub second_speed: f64,
    /// Back-off between approaches and after homing, mm (default 5).
    pub retract: f64,
    /// Acceleration for homing moves, mm/s^2 (default: the axis limit).
    pub accel: f64,
    /// Z only: move X and Y here before homing Z (both must be homed).
    pub xy: Option<(f64, f64)>,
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
    /// Homing.
    pub homing: Option<HomingConfig>,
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
}

/// A loaded, validated printer config.
#[derive(Clone, Debug)]
pub struct PrinterConfig {
    /// The file named on load.
    pub file: PathBuf,
    /// Devices.
    pub devices: Vec<DeviceConfig>,
    /// Steppers.
    pub steppers: Vec<StepperConfig>,
    /// Kinematics.
    pub kinematics: KinematicsConfig,
    /// Axes in X, Y, Z order.
    pub axes: Vec<AxisConfig>,
    /// Problems that do not stop the config from working.
    pub warnings: Vec<Diagnostic>,
}

/// Loader options.
#[derive(Clone, Debug, Default)]
pub struct LoadOptions {
    /// Directories searched for `<board id>.board.kdl`, after the config
    /// file's own directory and its `boards/` subdirectory.
    pub board_dirs: Vec<PathBuf>,
}

/// Longest include chain.
pub const MAX_INCLUDE_DEPTH: usize = 16;

impl PrinterConfig {
    /// Load and validate a printer config.
    pub fn load(path: impl AsRef<Path>, opts: &LoadOptions) -> Result<PrinterConfig, Error> {
        let path = path.as_ref();
        let mut stack = Vec::new();
        let items = resolve(path, &mut stack)?;
        build(path, items, opts)
    }

    /// The axis config.
    pub fn axis(&self, a: Axis) -> &AxisConfig {
        &self.axes[a.index()]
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
        for d in &self.devices {
            let _ = writeln!(
                s,
                "  device {}: board {} (hash {:016x}), link {} ({}), host-loss timeout {}",
                d.name,
                d.board.id,
                d.board.hash(),
                d.link.name,
                d.link.transport,
                d.host_loss_timeout
            );
        }
        for st in &self.steppers {
            let _ = writeln!(
                s,
                "  stepper {}: {}:{} (motor {}), {:.3} usteps/mm{}{}{}",
                st.name,
                self.devices[st.motor.device].name,
                st.motor.name,
                st.motor.index,
                st.steps_per_mm(),
                if st.invert { ", inverted" } else { "" },
                st.driver
                    .as_ref()
                    .map_or(String::new(), |d| format!(", TMC2209 {} A", d.run_current)),
                st.endstop.as_ref().map_or(String::new(), |e| format!(
                    ", endstop {}:{} (input {}) trigger {}",
                    self.devices[e.device].name,
                    e.name,
                    e.index,
                    if e.active_high { "high" } else { "low" }
                )),
            );
        }
        for a in &self.axes {
            let _ = writeln!(
                s,
                "  axis {}: {}..{} mm, max {} mm/s, {} mm/s^2{}",
                a.axis,
                a.min,
                a.max,
                a.max_velocity,
                a.max_accel,
                a.homing.as_ref().map_or(String::new(), |h| format!(
                    ", homes {:?} at {} ({} then {} mm/s, retract {} mm)",
                    h.direction, h.position, h.speed, h.second_speed, h.retract
                ))
            );
        }
        for w in &self.warnings {
            let _ = writeln!(s, "{}", w.to_string().replace(": error: ", ": warning: "));
        }
        s
    }
}

// ------------------------------------------------------------------ includes

fn resolve(path: &Path, stack: &mut Vec<PathBuf>) -> Result<Vec<Item>, Error> {
    let src = std::fs::read_to_string(path).map_err(|e| {
        Error(vec![Diagnostic::file(
            path,
            format!("cannot read printer config: {e}"),
            None,
        )])
    })?;
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut ctx = Ctx::new(path, &src);
    let doc: FileDoc = parse::parse_file(&mut ctx);
    bullet_kdl::check_duplicates(&mut ctx, &doc.items, &doc.removes);
    if doc.includes.is_empty()
        && let Some(r) = doc.removes.first()
    {
        ctx.err_help(
            r.offset,
            "`remove` needs an included file to remove from",
            Some("add `include \"<file>\"` or delete this line"),
        );
    }
    if !ctx.errors.is_empty() {
        return Err(Error(ctx.errors));
    }
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut result: Vec<Item> = Vec::new();
    for (inc, off) in &doc.includes {
        let p = dir.join(inc);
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
        if !p.is_file() {
            ctx.err_help(
                *off,
                format!("included file `{}` not found", p.display()),
                Some("include paths are relative to the including file"),
            );
            return Err(Error(ctx.errors));
        }
        stack.push(canon.clone());
        let below = resolve(&p, stack);
        stack.pop();
        let below = below?;
        // Each include is a layer on the earlier ones.
        bullet_kdl::apply_layer(
            &mut ctx,
            &mut result,
            &[],
            below,
            |i| i,
            "the included files",
        );
    }
    bullet_kdl::apply_layer(
        &mut ctx,
        &mut result,
        &doc.removes,
        doc.items,
        |i| i,
        "the included files",
    );
    if ctx.errors.is_empty() {
        Ok(result)
    } else {
        Err(Error(ctx.errors))
    }
}

// ------------------------------------------------------------------ build + validate

struct Errs(Vec<Diagnostic>);

impl Errs {
    fn at(&mut self, o: &Origin, msg: impl Into<String>, help: Option<String>) {
        self.0.push(o.diag(msg.into(), help));
    }
}

fn find_board(id: &str, config_dir: &Path, opts: &LoadOptions) -> Result<PathBuf, Vec<PathBuf>> {
    let mut dirs = vec![config_dir.to_path_buf(), config_dir.join("boards")];
    dirs.extend(opts.board_dirs.iter().cloned());
    let file = format!("{id}{}", bullet_board::FILE_SUFFIX);
    dirs.iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .ok_or(dirs)
}

/// Stepper name -> axis: `x`, `y`, `z`, optionally followed by digits.
fn stepper_axis(name: &str) -> Option<Axis> {
    let mut c = name.chars();
    let a = Axis::parse(&c.next()?.to_string())?;
    let rest = c.as_str();
    (rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit())).then_some(a)
}

fn build(path: &Path, items: Vec<Item>, opts: &LoadOptions) -> Result<PrinterConfig, Error> {
    let mut e = Errs(Vec::new());
    let mut warnings = Vec::new();
    let config_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let file_origin = Origin {
        file: path.to_path_buf(),
        line: 1,
        column: 1,
    };

    let mut raw_devices = Vec::new();
    let mut raw_steppers = Vec::new();
    let mut raw_axes = Vec::new();
    let mut raw_kin = None;
    for it in items {
        match it.top {
            Top::Device(d) => raw_devices.push((d, it.origin)),
            Top::Stepper(s) => raw_steppers.push(s),
            Top::Kinematics(k) => raw_kin = Some(k),
            Top::Axis(a) => raw_axes.push(a),
        }
    }

    // Devices. Names of devices that failed to resolve are remembered so
    // their references do not cascade into "no device named" errors.
    let mut devices: Vec<DeviceConfig> = Vec::new();
    let failed_devices: Vec<String> = raw_devices.iter().map(|(d, _)| d.name.clone()).collect();
    for (d, origin) in raw_devices {
        let (bid, bo) = &d.board;
        let file = match find_board(bid, &config_dir, opts) {
            Ok(f) => f,
            Err(dirs) => {
                let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                let known: Vec<String> = dirs
                    .iter()
                    .filter_map(|d| std::fs::read_dir(d).ok())
                    .flat_map(|rd| rd.flatten())
                    .filter_map(|f| {
                        f.file_name()
                            .to_str()
                            .and_then(|n| n.strip_suffix(bullet_board::FILE_SUFFIX))
                            .map(str::to_string)
                    })
                    .collect();
                e.at(
                    bo,
                    format!(
                        "board `{bid}` not found (looked for {bid}.board.kdl in {})",
                        shown.join(", ")
                    ),
                    Some(format!(
                        "{}pass the boards directory with `--boards DIR`",
                        bullet_kdl::did_you_mean(bid, known.iter().map(String::as_str))
                    )),
                );
                continue;
            }
        };
        let board = match Board::load(&file) {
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
                        bullet_kdl::did_you_mean(&word, names.iter().map(String::as_str))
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
        };
        let lo = d.link.as_ref().map_or(origin.clone(), |l| l.origin.clone());
        let transport = match &d.link {
            Some(l) if l.sim => {
                if l.path.is_some() || l.interface.is_some() {
                    e.at(&lo, "`sim=#true` takes no `path=` or `interface=`", None);
                }
                Some(Transport::Sim)
            }
            Some(l) => match class {
                LinkClass::Usb | LinkClass::Uart => {
                    if l.interface.is_some() || l.node_id.is_some() {
                        e.at(
                            &lo,
                            format!("link `{}` is a serial link: it takes `path=`, not `interface=` or `node-id=`", l.name),
                            None,
                        );
                    }
                    match &l.path {
                        Some(p) => Some(Transport::Serial { path: p.clone() }),
                        None => {
                            e.at(
                                &lo,
                                format!("link `{}` needs `path=` (the serial device)", l.name),
                                Some("e.g. `link \"usb\" path=\"/dev/serial/by-id/usb-Bullet_...\"`, or `sim=#true`".into()),
                            );
                            None
                        }
                    }
                }
                LinkClass::Can => {
                    if l.path.is_some() {
                        e.at(&lo, format!("link `{}` is a CAN link: it takes `interface=` and `node-id=`, not `path=`", l.name), None);
                    }
                    match (&l.interface, l.node_id) {
                        (Some(i), Some(n)) if n < 64 => Some(Transport::Can {
                            interface: i.clone(),
                            node_id: n,
                        }),
                        (Some(_), Some(n)) => {
                            e.at(&lo, format!("node-id {n} is not in 0..=63"), None);
                            None
                        }
                        _ => {
                            e.at(
                                &lo,
                                format!("link `{}` needs `interface=` and `node-id=`", l.name),
                                Some("e.g. `link \"can\" interface=\"can0\" node-id=0`".into()),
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
        let link = LinkConfig {
            name: blink.name.clone(),
            kind: class,
            transport,
        };
        devices.push(DeviceConfig {
            name: d.name.clone(),
            board,
            board_file: file,
            choices,
            link,
            host_loss_timeout: d.host_loss_timeout.unwrap_or_default(),
            origin,
        });
    }
    if devices.is_empty() && e.0.is_empty() {
        e.at(
            &file_origin,
            "no `device`",
            Some("add `device \"main\" board=\"<board id>\" { link ... }`".into()),
        );
    }
    let dev_names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
    let find_dev = |e: &mut Errs, r: &Ref| -> Option<usize> {
        let i = devices.iter().position(|d| d.name == r.device);
        if i.is_none() && !failed_devices.contains(&r.device) {
            e.at(
                &r.origin,
                format!("no device named `{}`", r.device),
                Some(format!(
                    "{}devices: {}",
                    bullet_kdl::did_you_mean(&r.device, dev_names.iter().map(String::as_str)),
                    dev_names.join(", ")
                )),
            );
        }
        i
    };

    // Kinematics.
    let kin_origin = raw_kin
        .as_ref()
        .map_or(file_origin.clone(), |k| k.origin.clone());
    let kin = match raw_kin {
        Some(k) => Some(KinematicsConfig {
            kind: k.kind,
            max_velocity: k.max_velocity.unwrap_or(0.0),
            max_accel: k.max_accel.unwrap_or(0.0),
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
    for s in raw_steppers {
        let Some(axis) = stepper_axis(&s.name) else {
            let help = if s.name.starts_with('e') {
                "extruders are not supported yet (printer config format-version 1)".to_string()
            } else {
                "motion steppers are named after their axis: x, y, z, with digits for further \
                 motors on the same axis (z1, z2, ...); for CoreXY `x` is motor A (x+y) and `y` \
                 motor B (x-y)"
                    .to_string()
            };
            e.at(
                &s.origin,
                format!("stepper `{}`: not an axis stepper name", s.name),
                Some(help),
            );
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
                format!("board `{}` has no stepper `{}`", board.id, mref.resource),
                Some(format!(
                    "{}steppers on this board: {}",
                    bullet_kdl::did_you_mean(&mref.resource, names.iter().copied()),
                    names.join(", ")
                )),
            );
            continue;
        };
        let ResourceKind::Stepper(bs) = &res.kind else {
            e.at(
                &mref.origin,
                format!(
                    "`{}:{}` is a {}, not a stepper",
                    mref.device,
                    mref.resource,
                    res.kind.node_type()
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
        // Driver.
        let mut driver = None;
        match &bs.driver {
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
                match s.run_current {
                    None => e.at(
                        &s.origin,
                        format!("stepper `{}` needs `run-current` (A RMS): its TMC2209 must be configured before the motor can be enabled", s.name),
                        Some("e.g. `run-current 0.8`; check the motor's rating".into()),
                    ),
                    Some(i) => {
                        let hw = tmc2209_max_current(sense);
                        if i > hw {
                            e.at(
                                &s.origin,
                                format!(
                                    "stepper `{}`: run-current {i} A is above the TMC2209's {hw:.3} A with the board's {sense} Ohm sense resistor",
                                    s.name
                                ),
                                None,
                            );
                        }
                        if let Some(m) = s.max_current
                            && i > m
                        {
                            e.at(
                                &s.origin,
                                format!("stepper `{}`: run-current {i} A is above its max-current {m} A", s.name),
                                None,
                            );
                        }
                        driver = Some(DriverConfig {
                            address: u.address,
                            sense_ohm: sense,
                            run_current: i,
                            hold_fraction: s.hold_fraction,
                            chopper: s.chopper,
                            interpolate: s.interpolate,
                            max_current: s.max_current,
                        });
                    }
                }
            }
            _ => {
                if s.run_current.is_some() || s.max_current.is_some() {
                    e.at(
                        &s.origin,
                        format!(
                            "stepper `{}`: run-current needs a driver with a UART and a sense resistor; board stepper `{}` has none",
                            s.name, res.name
                        ),
                        Some("remove `run-current` and set the current on the driver module".into()),
                    );
                }
            }
        }
        // Endstop.
        let mut endstop = None;
        if let Some(es) = &s.endstop {
            if s.name.len() > 1 {
                e.at(
                    &es.input.origin,
                    format!("stepper `{}`: put the endstop on stepper `{}`", s.name, axis.name()),
                    Some("an axis homes against one endstop, given on the stepper named after the axis".into()),
                );
            }
            if let Some(ei) = find_dev(&mut e, &es.input) {
                let b = &devices[ei].board;
                match b.lookup(&es.input.resource) {
                    Ok(bullet_board::Target::Resource(r))
                        if matches!(r.kind, ResourceKind::Input(_)) =>
                    {
                        let index = b.input_index(&r.name).unwrap_or(0);
                        if let Some(pin) = r.kind.pin() {
                            claim(
                                &mut e,
                                &es.input.origin,
                                ei,
                                pin.as_str(),
                                format!("endstop {}", r.name),
                            );
                            // A driver DIAG output joined to this input by a jumper.
                            for (sr, st) in b.steppers() {
                                if let Some(dg) = st.driver.as_ref().and_then(|d| d.diag.as_ref())
                                    && dg.pin == *pin
                                {
                                    let j = dg.jumper.clone().unwrap_or_default();
                                    match devices[ei].choices.jumpers.get(&j) {
                                        Some(true) => e.at(
                                            &es.input.origin,
                                            format!("endstop `{}` shares {pin} with the DIAG output of stepper {} through jumper {j}, which is fitted", r.name, sr.name),
                                            Some(format!("remove the jumper and set `jumper \"{j}\" off` in device `{}`", devices[ei].name)),
                                        ),
                                        Some(false) => {}
                                        None => warnings.push(es.input.origin.diag(
                                            format!("endstop `{}` shares {pin} with the DIAG output of stepper {} when jumper {j} is fitted", r.name, sr.name),
                                            Some(format!("state the jumper position: `jumper \"{j}\" off` in device `{}`", devices[ei].name)),
                                        )),
                                    }
                                }
                            }
                        }
                        endstop = Some(EndstopConfig {
                            device: ei,
                            name: r.name.clone(),
                            index,
                            active_high: es.active_high,
                            min_duration_us: es.min_duration_us,
                        });
                    }
                    Ok(t) => {
                        let what = match t {
                            bullet_board::Target::Resource(r) => {
                                format!("a {}", r.kind.node_type())
                            }
                            bullet_board::Target::HeaderPin { .. } => "a header pin".into(),
                            bullet_board::Target::StepperPin { .. } => "a stepper signal".into(),
                            bullet_board::Target::RawPin(_) => "a raw MCU pin".into(),
                        };
                        let inputs: Vec<&str> = b.inputs().map(|(r, _)| r.name.as_str()).collect();
                        e.at(
                            &es.input.origin,
                            format!("endstop `{}:{}` is {what}; trigger inputs must be board `input` resources", es.input.device, es.input.resource),
                            Some(format!(
                                "the firmware numbers only `input` nodes as trigger inputs (header and raw pins: not yet); inputs on this board: {}",
                                inputs.join(", ")
                            )),
                        );
                    }
                    Err(msg) => {
                        let inputs: Vec<&str> = b.inputs().map(|(r, _)| r.name.as_str()).collect();
                        e.at(
                            &es.input.origin,
                            format!("endstop `{}:{}`: {msg}", es.input.device, es.input.resource),
                            Some(format!(
                                "{}inputs on board `{}`: {}",
                                bullet_kdl::did_you_mean(
                                    &es.input.resource,
                                    inputs.iter().copied()
                                ),
                                b.id,
                                inputs.join(", ")
                            )),
                        );
                    }
                }
            }
        }
        steppers.push(StepperConfig {
            name: s.name.clone(),
            axis,
            motor: MotorRef {
                device: di,
                name: res.name.clone(),
                index,
            },
            rotation_distance: s.rotation_distance.unwrap_or(1.0),
            full_steps: s.full_steps,
            microsteps: s.microsteps,
            invert: s.invert,
            driver,
            endstop,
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

    // Axes.
    let mut axes: [Option<AxisConfig>; 3] = [None, None, None];
    for a in raw_axes {
        let Some(ax) = Axis::parse(&a.name) else {
            e.at(
                &a.origin,
                format!("unknown axis `{}`", a.name),
                Some(format!(
                    "{}axes are x, y, z",
                    bullet_kdl::did_you_mean(&a.name, ["x", "y", "z"])
                )),
            );
            continue;
        };
        let (Some(min), Some(max)) = (a.min, a.max) else {
            continue;
        };
        if min >= max {
            e.at(
                &a.origin,
                format!("axis {ax}: position-min {min} is not below position-max {max}"),
                None,
            );
        }
        let k = kin.unwrap_or(KinematicsConfig {
            kind: KinematicsKind::Cartesian,
            max_velocity: 1.0,
            max_accel: 1.0,
        });
        let max_velocity = a.max_velocity.unwrap_or(k.max_velocity);
        let max_accel = a.max_accel.unwrap_or(k.max_accel);
        let homing = a.homing.as_ref().and_then(|h| {
            let direction = h.direction?;
            let speed = h.speed?;
            let end = if direction == Direction::Min { min } else { max };
            let position = h.position.unwrap_or(end);
            if !(min..=max).contains(&position) {
                e.at(&h.origin, format!("axis {ax}: homing position {position} is outside {min}..{max}"), None);
            }
            let second_speed = h.second_speed.unwrap_or(speed / 5.0);
            if second_speed > speed {
                e.at(&h.origin, format!("axis {ax}: second-speed {second_speed} is above speed {speed}"), None);
            }
            if speed > max_velocity {
                e.at(&h.origin, format!("axis {ax}: homing speed {speed} is above the axis limit {max_velocity} mm/s"), None);
            }
            let retract = h.retract.unwrap_or(5.0);
            if retract >= max - min {
                e.at(&h.origin, format!("axis {ax}: retract {retract} mm is not below the travel {} mm", max - min), None);
            }
            if h.xy.is_some() && ax != Axis::Z {
                e.at(&h.origin, "`xy-position` is only for homing Z", None);
            }
            Some(HomingConfig {
                direction,
                position,
                speed,
                second_speed,
                retract,
                accel: h.accel.unwrap_or(max_accel).min(max_accel),
                xy: h.xy,
            })
        });
        axes[ax.index()] = Some(AxisConfig {
            axis: ax,
            min,
            max,
            max_velocity,
            max_accel,
            homing,
        });
    }
    if let (Some(z), Some(x), Some(y)) = (&axes[2], &axes[0], &axes[1])
        && let Some(h) = &z.homing
        && let Some((px, py)) = h.xy
    {
        for (v, c, n) in [(px, x, "X"), (py, y, "Y")] {
            if !(c.min..=c.max).contains(&v) {
                e.at(
                    &file_origin,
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
        let has_stepper = steppers.iter().any(|s| s.axis == ax);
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
                if !has_stepper {
                    e.at(
                        &file_origin,
                        format!("axis {ax} has no stepper (name one `{}`)", ax.name()),
                        None,
                    );
                }
                let primary = steppers.iter().find(|s| s.name == ax.name());
                if a.homing.is_some()
                    && primary.and_then(|s| s.endstop.as_ref()).is_none()
                    && has_stepper
                {
                    e.at(
                        &file_origin,
                        format!(
                            "axis {ax} has `homing` but stepper `{}` has no `endstop`",
                            ax.name()
                        ),
                        Some(format!(
                            "add `endstop \"<device>:<input>\" trigger=\"low\"` to stepper `{}`",
                            ax.name()
                        )),
                    );
                }
                if let Some(s) = primary
                    && s.endstop.is_some()
                    && a.homing.is_none()
                {
                    warnings.push(s.origin.diag(
                        format!(
                            "stepper `{}` has an endstop but axis {ax} has no `homing`",
                            s.name
                        ),
                        None,
                    ));
                }
            }
            None => {}
        }
    }
    if let Some(k) = kin
        && k.kind == KinematicsKind::CoreXy
    {
        for n in ["x", "y"] {
            if !steppers.iter().any(|s| s.name == n) {
                e.at(&kin_origin, format!("CoreXY needs stepper `{n}`"), None);
            }
        }
    }
    if !e.0.is_empty() {
        return Err(Error(e.0));
    }
    let (Some(kinematics), [Some(x), Some(y), Some(z)]) = (kin, axes) else {
        return Err(Error(vec![
            file_origin.diag("incomplete config".into(), None),
        ]));
    };
    Ok(PrinterConfig {
        file: path.to_path_buf(),
        devices,
        steppers,
        kinematics,
        axes: vec![x, y, z],
        warnings,
    })
}
