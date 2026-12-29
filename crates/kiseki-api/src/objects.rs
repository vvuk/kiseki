// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The object model of the API (`docs/dev/09-host.md`, "The object model"):
//! every published thing as a named object of a kind with a fixed set of
//! fields, readable by id and field path (`objects.get`), followed with
//! change-only deltas (`objects.subscribe`, topic `objects`), and described
//! at run time (`objects.schema`).
//!
//! * One struct per kind ([`HeaterObj`], [`ToolheadObj`], ...); every field
//!   is always on the wire (`null` for no value: no `skip_serializing_if`).
//!   Axes are named members (`x`, `y`, `z`, `e`), never array indices.
//! * Each field carries its unit (`x-unit`) and class (`x-class`) as schema
//!   attributes; [`schema`] walks the JSON Schema `schemars` derives from
//!   the structs, so the schema is never written twice by hand. A member of
//!   a structured field inherits the field's unit and class unless it has
//!   its own; `mixed` is the unit of a structured value whose members have
//!   different units (their docs say which).
//! * [`Model`] is the set of objects of one look, in a stable order; the
//!   state document ([`crate::StateDoc`]) is a view of it
//!   ([`Model::state_doc`]).
//! * Deltas are computed on JSON trees ([`diff`], [`merge`]): a structured
//!   field carries only its changed members, arrays are replaced whole.

use crate::{
    ApiError, ConfigState, DeviceDiagnostics, DeviceState, Diagnostics, EddyCalibration,
    EddyCorrection, EddyLastResult, EddyReading, EddySessionState, EddyState, EddySweep, EddyTap,
    ErrorCode, FanState, FileInfo, GcodeOffsetState, HeaterDiagnostics, HeaterHold, HeaterState,
    JobReport, JobStatus, LedState, LinkCounters, MachineState, MeshCorrection, MeshState,
    MotorDiagnostics, QueueState, SensorState, Session, StateDoc, Summary,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The kind of an object: which struct its fields are.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `daemon`: [`DaemonObj`].
    Daemon,
    /// `config`: [`ConfigObj`].
    Config,
    /// `capabilities`: [`CapabilitiesObj`].
    Capabilities,
    /// `machine`: [`MachineObj`].
    Machine,
    /// `motion`: [`MotionObj`].
    Motion,
    /// `toolheads.t<n>` and the view `toolhead`: [`ToolheadObj`].
    Toolhead,
    /// `shaper`: [`ShaperObj`].
    Shaper,
    /// `gcode_offset`: [`GcodeOffsetObj`].
    GcodeOffset,
    /// `factors`: [`FactorsObj`].
    Factors,
    /// `heaters.<name>`: [`HeaterObj`].
    Heater,
    /// `fans.<name>`: [`FanObj`].
    Fan,
    /// `sensors.<name>`: [`SensorObj`].
    Sensor,
    /// `leds.<name>`: [`LedObj`].
    Led,
    /// `devices.<name>`: [`DeviceObj`].
    Device,
    /// `steppers.<name>`: [`StepperObj`].
    Stepper,
    /// `job`: [`JobObj`].
    Job,
    /// `last_job`: [`JobReportObj`].
    JobReport,
    /// `files`: [`FilesObj`].
    Files,
    /// `mesh`: [`MeshObj`].
    Mesh,
    /// `calibration.eddy`: [`EddyCalibrationObj`].
    EddyCalibration,
    /// `probes.<name>`: [`ProbeObj`].
    Probe,
    /// `accelerometers.<name>`: [`AccelerometerObj`].
    Accelerometer,
    /// `sim`: [`SimObj`].
    Sim,
    /// `ext.<plugin>`: [`PluginObj`].
    Plugin,
}

/// Every kind.
pub const KINDS: [Kind; 24] = [
    Kind::Daemon,
    Kind::Config,
    Kind::Capabilities,
    Kind::Machine,
    Kind::Motion,
    Kind::Toolhead,
    Kind::Shaper,
    Kind::GcodeOffset,
    Kind::Factors,
    Kind::Heater,
    Kind::Fan,
    Kind::Sensor,
    Kind::Led,
    Kind::Device,
    Kind::Stepper,
    Kind::Job,
    Kind::JobReport,
    Kind::Files,
    Kind::Mesh,
    Kind::EddyCalibration,
    Kind::Probe,
    Kind::Accelerometer,
    Kind::Sim,
    Kind::Plugin,
];

impl Kind {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Daemon => "daemon",
            Kind::Config => "config",
            Kind::Capabilities => "capabilities",
            Kind::Machine => "machine",
            Kind::Motion => "motion",
            Kind::Toolhead => "toolhead",
            Kind::Shaper => "shaper",
            Kind::GcodeOffset => "gcode_offset",
            Kind::Factors => "factors",
            Kind::Heater => "heater",
            Kind::Fan => "fan",
            Kind::Sensor => "sensor",
            Kind::Led => "led",
            Kind::Device => "device",
            Kind::Stepper => "stepper",
            Kind::Job => "job",
            Kind::JobReport => "job_report",
            Kind::Files => "files",
            Kind::Mesh => "mesh",
            Kind::EddyCalibration => "eddy_calibration",
            Kind::Probe => "probe",
            Kind::Accelerometer => "accelerometer",
            Kind::Sim => "sim",
            Kind::Plugin => "plugin",
        }
    }
}

/// Singleton ids (a bare word); the collection words are in
/// [`COLLECTIONS`]. The two sets are disjoint.
pub const SINGLETONS: [&str; 15] = [
    "daemon",
    "config",
    "capabilities",
    "machine",
    "motion",
    "toolhead",
    "shaper",
    "gcode_offset",
    "factors",
    "job",
    "last_job",
    "files",
    "mesh",
    "calibration.eddy",
    "sim",
];

/// Collection words: an object id is the word, `.`, and the config name
/// (the tool number `t<n>` for toolheads).
pub const COLLECTIONS: [&str; 10] = [
    "toolheads",
    "heaters",
    "fans",
    "sensors",
    "leds",
    "devices",
    "steppers",
    "probes",
    "accelerometers",
    "ext",
];

/// The id of the active-toolhead view.
pub const TOOLHEAD_VIEW: &str = "toolhead";

/// The class of a field (`docs/dev/09-host.md`, "The object model").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FieldClass {
    /// Changes during operation.
    Live,
    /// Fixed for a generation (config values).
    Static,
    /// Never causes a send by itself; carried along when a delta goes out
    /// for another reason.
    Diagnostic,
    /// A macro reads it; the published look lacks it: `null` on the wire.
    MacroOnly,
    /// For machines not supported yet, with a stated value until then.
    Reserved,
}

// ----------------------------------------------------------------- axes

/// X, Y, Z.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Axes3 {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
    /// Z.
    pub z: f64,
}

/// X, Y, Z, each `null` when unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Axes3Opt {
    /// X.
    pub x: Option<f64>,
    /// Y.
    pub y: Option<f64>,
    /// Z.
    pub z: Option<f64>,
}

impl Axes3Opt {
    /// From an array (X, Y, Z).
    pub fn from_array(a: [Option<f64>; 3]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            z: a[2],
        }
    }

    /// As an array (X, Y, Z).
    pub fn to_array(self) -> [Option<f64>; 3] {
        [self.x, self.y, self.z]
    }
}

/// X, Y, Z, E, each `null` when unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Axes4Opt {
    /// X.
    pub x: Option<f64>,
    /// Y.
    pub y: Option<f64>,
    /// Z.
    pub z: Option<f64>,
    /// E.
    pub e: Option<f64>,
}

/// A flag per axis X, Y, Z.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AxesBool {
    /// X.
    pub x: bool,
    /// Y.
    pub y: bool,
    /// Z.
    pub z: bool,
}

impl AxesBool {
    /// From an array (X, Y, Z).
    pub fn from_array(a: [bool; 3]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            z: a[2],
        }
    }

    /// As an array (X, Y, Z).
    pub fn to_array(self) -> [bool; 3] {
        [self.x, self.y, self.z]
    }
}

// --------------------------------------------------------------- kinds

/// `daemon`: the daemon itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonObj {
    /// What most front ends need.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub summary: Summary,
    /// The session.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub session: Session,
    /// Why there is no session, or the last bring-up error.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub last_error: Option<String>,
    /// The method the command thread is executing.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub queue_running: Option<String>,
    /// Commands waiting behind it.
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub queue_pending: u32,
    /// The emergency-stop latch is set (only a `machine.recover` clears it).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub estop_latched: bool,
    /// Random per daemon start (as the hello's).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub instance: String,
    /// The daemon's version.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub version: String,
    /// When the daemon started, UNIX seconds (`null` under a virtual clock).
    #[schemars(extend("x-unit" = "s", "x-class" = "static"))]
    pub started_wall: Option<f64>,
    /// The plugins' extension hosts, by plugin name.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub ext_hosts: Vec<crate::ext::HostState>,
}

/// The `min` and `max` of one axis, and what it homes against.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AxisRange {
    /// Lowest position.
    pub min: Option<f64>,
    /// Highest position.
    pub max: Option<f64>,
    /// What the axis homes against: `switch`, `sensorless` (a driver's
    /// stall detection), `eddy` (the eddy probe), `load_cell`; `null`: the
    /// axis has no homing.
    #[serde(default)]
    #[schemars(extend(
        "x-unit" = "none",
        "enum" = ["switch", "sensorless", "eddy", "load_cell", null]
    ))]
    pub homing: Option<String>,
}

/// The configured axes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfigAxes {
    /// X.
    pub x: AxisRange,
    /// Y.
    pub y: AxisRange,
    /// Z.
    pub z: AxisRange,
}

/// The configured kinematics limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KinematicsLimits {
    /// Largest toolhead speed.
    #[schemars(extend("x-unit" = "mm/s"))]
    pub max_velocity: Option<f64>,
    /// Largest toolhead acceleration.
    #[schemars(extend("x-unit" = "mm/s^2"))]
    pub max_accel: Option<f64>,
    /// Square-corner velocity.
    #[schemars(extend("x-unit" = "mm/s"))]
    pub square_corner_velocity: Option<f64>,
}

/// `config`: the config file and its static values (`null` while it does
/// not load).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfigObj {
    /// The config loaded.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub ok: bool,
    /// The config file.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub file: String,
    /// Diagnostics when it did not load, warnings when it did.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub errors: Vec<String>,
    /// How the config stands: `missing`, `empty`, `errors` or `ok`.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    #[serde(default)]
    pub kind: crate::setup::ConfigKind,
    /// `errors` as structured diagnostics.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    #[serde(default)]
    pub diagnostics: Vec<crate::setup::Diagnostic>,
    /// Axis limits, and what each axis homes against.
    #[schemars(extend("x-unit" = "mm", "x-class" = "static"))]
    pub axes: ConfigAxes,
    /// Kinematics limits (the ceiling of `motion`).
    #[schemars(extend("x-unit" = "mixed", "x-class" = "static"))]
    pub kinematics: KinematicsLimits,
}

/// Whether the config allows a procedure (a field of `capabilities`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Capability {
    /// The config allows the procedure.
    pub available: bool,
    /// Why not (`null` when available): the text the daemon refuses the
    /// procedure with.
    pub reason: Option<String>,
}

impl Capability {
    /// From a rule's result: `Err` holds the reason.
    pub fn of(r: &Result<(), String>) -> Self {
        match r {
            Ok(()) => Capability {
                available: true,
                reason: None,
            },
            Err(why) => Capability {
                available: false,
                reason: Some(why.clone()),
            },
        }
    }
}

/// `capabilities`: the machine-wide procedures the loaded config allows
/// (`docs/dev/09-host.md`, "The object model"). Not readiness: homed,
/// calibrated and faulted are elsewhere. Every field `null` while the
/// config does not load.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilitiesObj {
    /// Probing the bed (`probe.at`, and every procedure that probes): Z
    /// homes toward min at an `xy-position` against an eddy probe, a load
    /// cell or a switch.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub probe: Option<Capability>,
    /// The bed mesh (`BED_MESH_CALIBRATE`): `bed-mesh` in the config, and
    /// `probe`.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub bed_mesh: Option<Capability>,
    /// Z tilt (`Z_TILT_ADJUST`): `z-tilt` in the config, and `probe`.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub z_tilt: Option<Capability>,
    /// Quad gantry levelling (`QUAD_GANTRY_LEVEL`): `quad-gantry-level` in
    /// the config, and `probe`. A config has this or `z-tilt`, never both.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub quad_gantry_level: Option<Capability>,
    /// The eddy probe's calibration (`eddy.start`, `eddy.accept`,
    /// `eddy.abort`): the config has an eddy probe.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub eddy_calibration: Option<Capability>,
    /// The resonance measurement on X (`resonance.check`,
    /// `resonance.measure`): an accelerometer measures X in
    /// `resonance-test`.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub resonance_x: Option<Capability>,
    /// The resonance measurement on Y: an accelerometer measures Y in
    /// `resonance-test`.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub resonance_y: Option<Capability>,
}

/// What a front end's one "Level Z" action runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelBy {
    /// `z-tilt`: the bed, or a gantry on two Z motors.
    ZTilt,
    /// `quad-gantry-level`: a gantry on four Z motors.
    QuadGantry,
}

impl LevelBy {
    /// Every one.
    pub const ALL: [LevelBy; 2] = [LevelBy::ZTilt, LevelBy::QuadGantry];

    /// Its G-code line.
    pub fn line(self) -> &'static str {
        match self {
            LevelBy::ZTilt => "Z_TILT_ADJUST",
            LevelBy::QuadGantry => "QUAD_GANTRY_LEVEL",
        }
    }

    /// Its config node, also the name of its progress events.
    pub fn op(self) -> &'static str {
        match self {
            LevelBy::ZTilt => "z-tilt",
            LevelBy::QuadGantry => "quad-gantry-level",
        }
    }

    /// The one a G-code line runs, with or without parameters.
    pub fn of_line(line: &str) -> Option<Self> {
        let word = line.split_whitespace().next()?;
        Self::ALL
            .into_iter()
            .find(|b| word.eq_ignore_ascii_case(b.line()))
    }

    /// The one progress events named `op` belong to.
    pub fn of_op(op: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.op() == op)
    }
}

impl CapabilitiesObj {
    /// What "Level Z" runs on this printer, and why it cannot (`None`: it
    /// can, or the daemon does not say, and then its own refusal stands).
    /// A daemon without `quad_gantry_level` is judged by `z_tilt` alone.
    pub fn level_z(&self) -> (LevelBy, Option<String>) {
        let off = |c: &Option<Capability>| {
            c.as_ref().filter(|c| !c.available).map(|c| {
                c.reason
                    .clone()
                    .unwrap_or_else(|| "The printer config does not allow it.".into())
            })
        };
        if self.quad_gantry_level.as_ref().is_some_and(|c| c.available) {
            return (LevelBy::QuadGantry, None);
        }
        let Some(tilt) = off(&self.z_tilt) else {
            return (LevelBy::ZTilt, None);
        };
        let Some(gantry) = off(&self.quad_gantry_level) else {
            return (LevelBy::ZTilt, Some(tilt));
        };
        // The reason of the one the config has, when it has one.
        let lacks = |b: LevelBy, why: &str| why.starts_with(&format!("no `{}`", b.op()));
        match (
            lacks(LevelBy::ZTilt, &tilt),
            lacks(LevelBy::QuadGantry, &gantry),
        ) {
            (true, true) => (
                LevelBy::ZTilt,
                Some("no `z-tilt` or `quad-gantry-level` in the printer config".into()),
            ),
            (true, false) => (LevelBy::QuadGantry, Some(gantry)),
            (false, _) => (LevelBy::ZTilt, Some(tilt)),
        }
    }
}

/// `machine`: the machine of the session, as last looked at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MachineObj {
    /// The machine state; `null` while there is no machine or it has not
    /// been looked at yet.
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "live",
        "enum" = ["disconnected", "connected", "configured", "ready", "faulted", "shutdown", null]
    ))]
    pub state: Option<String>,
    /// The fault reason while `faulted`.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub reason: Option<String>,
    /// Faulted: seconds until every driver is released.
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub release_in_s: Option<f64>,
    /// Faulted and every reachable device released its drivers.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub fault_released: Option<bool>,
    /// The idle timeout (`machine { idle-timeout }`); `null` when off.
    #[serde(default)]
    #[schemars(extend("x-unit" = "s", "x-class" = "static"))]
    pub idle_timeout_s: Option<f64>,
    /// Seconds until the idle timeout releases the machine; `null` when
    /// it is not counting (off, busy, or it already fired).
    #[serde(default)]
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub idle_release_in_s: Option<f64>,
    /// Seconds since the look the machine-sourced fields come from (it
    /// grows while an operation holds the machine lock). A diagnostic: its
    /// growth alone sends nothing.
    #[schemars(extend("x-unit" = "s", "x-class" = "diagnostic"))]
    pub age_s: f64,
    /// The longest time anything has held the machine lock since the
    /// session's bring-up.
    #[schemars(extend("x-unit" = "s", "x-class" = "diagnostic"))]
    pub lock_hold_max_s: Option<f64>,
    /// Background clock samples taken since the bring-up.
    #[schemars(extend("x-unit" = "count", "x-class" = "diagnostic"))]
    pub clock_samples: Option<u64>,
    /// The toolhead in the motor frame (the bed mesh in force not
    /// removed); `null` for an axis that is not homed.
    #[schemars(extend("x-unit" = "mm", "x-class" = "diagnostic"))]
    pub motor_position: Axes3Opt,
    /// With a bed mesh in force, its correction where the toolhead stands.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "diagnostic"))]
    pub mesh_correction: Option<MeshCorrection>,
}

/// The last move queued.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LastMove {
    /// Its cruise speed limit.
    pub cruise: Option<f64>,
}

/// `motion`: the planner's limits in force (machine-wide).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MotionObj {
    /// Largest toolhead speed in force (the config's, or lower by
    /// `SET_VELOCITY_LIMIT`).
    #[schemars(extend("x-unit" = "mm/s", "x-class" = "live"))]
    pub velocity: Option<f64>,
    /// Largest toolhead acceleration in force.
    #[schemars(extend("x-unit" = "mm/s^2", "x-class" = "live"))]
    pub accel: Option<f64>,
    /// Square-corner velocity in force.
    #[schemars(extend("x-unit" = "mm/s", "x-class" = "live"))]
    pub square_corner_velocity: Option<f64>,
    /// The last move queued (macros only: `null` here).
    #[schemars(extend("x-unit" = "mm/s", "x-class" = "macro-only"))]
    pub last_move: LastMove,
}

/// `toolheads.t<n>` and `toolhead` (the active one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ToolheadObj {
    /// The toolhead's id (`toolheads.t0`); in `toolhead`, which toolhead
    /// is active (`null`: none).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub id: Option<String>,
    /// The config's name for it (`toolhead "<name>"`); `null` for a
    /// toolhead 0 the config does not declare.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub name: Option<String>,
    /// Its tool number (`tool=`, what `T<n>` selects; the `n` of its id).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub tool: Option<u32>,
    /// Selected by the last tool selection (true for `t0` on a printer
    /// without tool changing, also while faulted or released).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub active: bool,
    /// Where the queue ends, G-code coordinates (macros only: `null` here).
    #[schemars(extend("x-unit" = "mm", "x-class" = "macro-only"))]
    pub position: Axes4Opt,
    /// The nozzle now, machine coordinates; `null` for an axis that is not
    /// homed.
    #[schemars(extend("x-unit" = "mm", "x-class" = "live"))]
    pub live_position: Axes3Opt,
    /// Homed axes.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub homed: AxesBool,
    /// The extruder's filament diameter (`null` without an extruder).
    #[schemars(extend("x-unit" = "mm", "x-class" = "static"))]
    pub filament_diameter: Option<f64>,
    /// The extruder's nozzle diameter (`null` without an extruder).
    #[schemars(extend("x-unit" = "mm", "x-class" = "static"))]
    pub nozzle_diameter: Option<f64>,
    /// The heater that melts its filament (the toolhead's `heater`), by
    /// object id (`heaters.hotend`).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub heater: Option<String>,
    /// The part-cooling fan (the toolhead's `part-fan`), by object id
    /// (`fans.part`).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub part_fan: Option<String>,
    /// The steppers that drive its extruder's filament, by object id
    /// (`steppers.extruder`); `null` without an extruder.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub extruder_steppers: Option<Vec<String>>,
    /// Tool offset (reserved: 0 until tool changing exists).
    #[schemars(extend("x-unit" = "mm", "x-class" = "reserved"))]
    pub offset: Axes3,
    /// Its extruder has firmware retraction (`retraction`: `G10`, `G11`);
    /// false without an extruder.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub firmware_retraction: bool,
}

/// One axis' input shaper.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShaperAxis {
    /// `zv`, `mzv`, `zvd` or `none` (`null`: no machine).
    #[serde(rename = "type")]
    #[schemars(extend("x-unit" = "none", "enum" = ["zv", "mzv", "zvd", "none", null]))]
    pub kind: Option<String>,
    /// The resonance it cancels (`null` without a shaper).
    #[schemars(extend("x-unit" = "Hz"))]
    pub frequency: Option<f64>,
    /// Damping ratio of that resonance (`null` without a shaper).
    #[schemars(extend("x-unit" = "ratio"))]
    pub damping: Option<f64>,
}

/// `shaper`: the input shapers in force (machine-wide).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShaperObj {
    /// X.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub x: ShaperAxis,
    /// Y.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub y: ShaperAxis,
}

/// `gcode_offset`: the live G-code offset (machine-wide).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GcodeOffsetObj {
    /// X.
    #[schemars(extend("x-unit" = "mm", "x-class" = "live"))]
    pub x: f64,
    /// Y.
    #[schemars(extend("x-unit" = "mm", "x-class" = "live"))]
    pub y: f64,
    /// Z.
    #[schemars(extend("x-unit" = "mm", "x-class" = "live"))]
    pub z: f64,
}

/// `factors`: the speed and flow factors (`M220`, `M221`, `factors.set`;
/// machine-wide, 100 at every job's start and end).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FactorsObj {
    /// Speed factor: feed rate of moves with X/Y/Z motion.
    #[schemars(extend("x-unit" = "percent", "x-class" = "live"))]
    pub speed: f64,
    /// Flow factor: filament of extruding moves with X/Y/Z motion.
    #[schemars(extend("x-unit" = "percent", "x-class" = "live"))]
    pub flow: f64,
}

/// `heaters.<name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HeaterObj {
    /// Temperature (`null`: no reading, or no machine).
    #[schemars(extend("x-unit" = "degC", "x-class" = "live"))]
    pub temp: Option<f64>,
    /// Target (0: off; `null`: no machine).
    #[schemars(extend("x-unit" = "degC", "x-class" = "live"))]
    pub target: Option<f64>,
    /// Output duty.
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub duty: Option<f64>,
    /// Control mode (`bang-bang`, `model`, `pid`, `calibration`).
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "live",
        "enum" = ["bang-bang", "model", "pid", "calibration", null]
    ))]
    pub control: Option<String>,
    /// The highest target accepted.
    #[schemars(extend("x-unit" = "degC", "x-class" = "static"))]
    pub max_target: Option<f64>,
    /// The `min-extrude-temp` of the extruder that uses this heater, also
    /// when `allow-cold-extrusion` turns that limit off (`null`: no
    /// extruder uses it).
    #[serde(default)]
    #[schemars(extend("x-unit" = "degC", "x-class" = "static"))]
    pub min_extrude_temp: Option<f64>,
    /// What it heats (the config's `kind`): `bed`, `hotend`, `chamber`,
    /// `other` (`null`: not in the loaded config).
    #[serde(default)]
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "static",
        "enum" = ["bed", "hotend", "chamber", "other", null]
    ))]
    pub kind: Option<String>,
    /// °C per ADC code at the current temperature.
    #[schemars(extend("x-unit" = "degC", "x-class" = "diagnostic"))]
    pub c_per_code: Option<f64>,
}

/// `fans.<name>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FanObj {
    /// The duty the fan runs at, a fraction of its `max-power` (while
    /// `forced`, at least its `on-duty`, 1 by default).
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub duty: Option<f64>,
    /// The duty set (M106, `SET_FAN_SPEED`, `fan.set`, a rule), a fraction of
    /// `max-power`; differs from
    /// `duty` while `forced`.
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub set_duty: Option<f64>,
    /// The heater its config links it to; `null`: unlinked.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub heater: Option<String>,
    /// Held on by its heater link (or the device's cooling backstop)
    /// whatever was set.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub forced: Option<bool>,
    /// The config rule that sets it (`with-motors`, `cool`); `null`: set
    /// by hand (M106, `SET_FAN_SPEED`, `fan.set`), or no config.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub rule: Option<String>,
}

/// `sensors.<name>`: a temperature sensor without a heater.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SensorObj {
    /// Temperature (`null`: no reading yet, a sensor fault, no machine).
    #[schemars(extend("x-unit" = "degC", "x-class" = "live"))]
    pub temp: Option<f64>,
    /// Why there is no reading, if a sensor fault.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub fault: Option<String>,
}

/// `leds.<name>`: a single-colour `led` or a `neopixel` chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LedObj {
    /// `led` or `neopixel`.
    #[schemars(extend("x-unit" = "none", "x-class" = "static", "enum" = ["led", "neopixel"]))]
    pub kind: String,
    /// The last brightness set (`led`; `null` for a neopixel).
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub brightness: Option<f64>,
    /// The last colour of each LED, `[r, g, b, w]` (`neopixel`; empty for
    /// an `led`; `null`: no machine).
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub colors: Option<Vec<[f64; 4]>>,
}

/// `devices.<name>`: a device of the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeviceObj {
    /// Board id.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub board: String,
    /// Link failure, if any.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub link_failed: Option<String>,
    /// Faulted: the device's driver release is started and not yet
    /// confirmed (`null`: no machine).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub drivers_unreleased: Option<bool>,
    /// Which firmware image the device runs, as it reported at bring-up
    /// (eight hex digits, K-475; `null`: no machine, or not known).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub image_id: Option<String>,
    /// Clock rate error against nominal.
    #[schemars(extend("x-unit" = "ppm", "x-class" = "diagnostic"))]
    pub clock_ppm: Option<f64>,
    /// Clock model uncertainty now.
    #[schemars(extend("x-unit" = "us", "x-class" = "diagnostic"))]
    pub clock_uncertainty_us: Option<f64>,
    /// Clock samples in the model.
    #[schemars(extend("x-unit" = "count", "x-class" = "diagnostic"))]
    pub clock_samples: Option<u64>,
    /// Link counters since the session's bring-up (messages and bytes).
    #[schemars(extend("x-unit" = "mixed", "x-class" = "diagnostic"))]
    pub link: Option<LinkCounters>,
}

/// `steppers.<name>`: a stepper of the config.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StepperObj {
    /// Its device, by object id (`devices.main`).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub device: Option<String>,
    /// Motor index on the device.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub index: Option<u8>,
    /// The driver Kiseki sets up over its register interface: `tmc2209`,
    /// `tmc5160`; `null`: none (a driver in STEP/DIR mode only).
    #[serde(default)]
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "static",
        "enum" = ["tmc2209", "tmc5160", null]
    ))]
    pub driver: Option<String>,
    /// Microsteps per full step.
    #[serde(default)]
    #[schemars(extend("x-unit" = "count", "x-class" = "static"))]
    pub microsteps: Option<u16>,
    /// Microsteps per mm of the motor's travel.
    #[serde(default)]
    #[schemars(extend("x-unit" = "usteps/mm", "x-class" = "static"))]
    pub steps_per_mm: Option<f64>,
    /// 1: `usteps` counts up as `mm` does; -1: the other way
    /// (`invert-direction`).
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub direction: Option<i8>,
    /// What one microstep up in `usteps` adds to the driver's microstep
    /// counter (MSCNT, modulo 1024), from the resolution and the board's
    /// DIR polarity; `null` without a `driver`, as the fields below.
    #[serde(default)]
    #[schemars(extend("x-unit" = "count", "x-class" = "static"))]
    pub mscnt_step: Option<i16>,
    /// The driver interpolates to 256 microsteps.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub interpolate: Option<bool>,
    /// The configured chopper mode; a sensorless homing may switch it
    /// while it runs.
    #[serde(default)]
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "static",
        "enum" = ["stealthchop", "spreadcycle", null]
    ))]
    pub chopper: Option<String>,
    /// The configured run current, RMS; the driver gets the nearest step
    /// not above it.
    #[serde(default)]
    #[schemars(extend("x-unit" = "A", "x-class" = "static"))]
    pub run_current: Option<f64>,
    /// The sense resistor.
    #[serde(default)]
    #[schemars(extend("x-unit" = "ohm", "x-class" = "static"))]
    pub sense_ohm: Option<f64>,
    /// Another number after every loss of the motor's position reference:
    /// enabled, released, homed (also when it was homed before), unhomed,
    /// faulted, recovered, its driver set up. It means nothing else, and one
    /// that was there before does not come back while the daemon runs. A
    /// daemon that is started again gives the same numbers again: nothing
    /// kept from before its start can be compared.
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub reference_epoch: Option<u64>,
    /// Whole microsteps; `null` from a fault to the recover, as the device
    /// stopped the motor at a place the host has not read (`mm` is then
    /// where the host had it).
    #[schemars(extend("x-unit" = "usteps", "x-class" = "diagnostic"))]
    pub usteps: Option<i64>,
    /// Machine-frame travel.
    #[schemars(extend("x-unit" = "mm", "x-class" = "diagnostic"))]
    pub mm: Option<f64>,
    /// Segments per second that the ripple of a motion stage on this motor
    /// may need: what is left of the motor's queue and its device's link.
    #[serde(default)]
    #[schemars(extend("x-unit" = "1/s", "x-class" = "live"))]
    pub stage_segment_rate: Option<f64>,
    /// The highest speed that the config lets a move of the toolhead ask of
    /// this motor: the toolhead's and the axes' limits, in the direction that
    /// turns it most. Its step rate may hold it lower. `null` for a motor of
    /// an extruder. With `max_accel` and `stage_max_rate`, what a motion stage
    /// needs for the limits it declares.
    #[serde(default)]
    #[schemars(extend("x-unit" = "usteps/s", "x-class" = "static"))]
    pub max_velocity: Option<f64>,
    /// The highest acceleration, as `max_velocity`; the motor's own
    /// `max-accel` counts too.
    #[serde(default)]
    #[schemars(extend("x-unit" = "usteps/s^2", "x-class" = "static"))]
    pub max_accel: Option<f64>,
    /// A `max_rate` that a motion stage on this motor may declare, 0.1 %
    /// below the most: that follows the measured clock of the device.
    /// `null`: the motor takes no stage (it turns with the extruder, or
    /// belongs to a motor group), or there is no machine.
    #[serde(default)]
    #[schemars(extend("x-unit" = "usteps/s", "x-class" = "diagnostic"))]
    pub stage_max_rate: Option<f64>,
}

/// `ext.<plugin>`: a plugin with motion stages or an object of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginObj {
    /// Its motion stages, in manifest order.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub stages: Vec<crate::ext::StageState>,
    /// The fields that its manifest's `object` declares, as `ext.state.set`
    /// last gave them; `null` without a value, and while the plugin's
    /// program does not run.
    #[serde(flatten)]
    pub values: BTreeMap<String, serde_json::Value>,
}

/// `job`: the running job; every field but `state` is `null` without one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobObj {
    /// `none` without a job, else the job's state.
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "live",
        "enum" = ["none", "idle", "running", "pausing", "paused", "cancelling", "done", "cancelled", "failed"]
    ))]
    pub state: String,
    /// File name.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub name: Option<String>,
    /// The job's identifier.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub id: Option<String>,
    /// Why, when `failed`.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub reason: Option<String>,
    /// Lines executed.
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub line: Option<u64>,
    /// Lines read (ahead of `line`).
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub read_line: Option<u64>,
    /// Lines in the file.
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub total_lines: Option<u64>,
    /// Bytes executed.
    #[schemars(extend("x-unit" = "bytes", "x-class" = "live"))]
    pub bytes: Option<u64>,
    /// Bytes in the file.
    #[schemars(extend("x-unit" = "bytes", "x-class" = "live"))]
    pub total_bytes: Option<u64>,
    /// Layer being printed.
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub layer: Option<u32>,
    /// Executed fraction.
    #[schemars(extend("x-unit" = "fraction", "x-class" = "live"))]
    pub progress: Option<f64>,
    /// Z of the current layer.
    #[schemars(extend("x-unit" = "mm", "x-class" = "live"))]
    pub z_mm: Option<f64>,
    /// Time since the start.
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub elapsed_s: Option<f64>,
    /// Of which paused.
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub paused_s: Option<f64>,
    /// Estimate of the time left.
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub remaining_s: Option<f64>,
    /// What the job waits for, as display text.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub waiting: Option<String>,
    /// The object being printed.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub current_object: Option<String>,
    /// Objects excluded, in file order.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub excluded_objects: Option<Vec<String>>,
    /// Objects the file has named so far.
    #[schemars(extend("x-unit" = "count", "x-class" = "live"))]
    pub object_count: Option<u32>,
}

/// `last_job`: what the last finished job left (`null` fields: none).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobReportObj {
    /// Final status.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub status: Option<JobStatus>,
    /// Its last output lines (200 at most).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub output: Option<Vec<String>>,
    /// Heater hold summary at the end of the job.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub heaters: Option<Vec<HeaterHold>>,
}

/// `files`: the G-code directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FilesObj {
    /// The directory.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub dir: String,
    /// Its G-code files, by name, as of the daemon's last listing (at
    /// start, `files.list`, `files.delete`, an upload); `null` before the
    /// first.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub files: Option<Vec<FileInfo>>,
}

/// `mesh`: the bed mesh held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeshObj {
    /// The mesh (`null`: none, or no machine).
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub mesh: Option<MeshState>,
    /// Seconds since the look it comes from.
    #[schemars(extend("x-unit" = "s", "x-class" = "diagnostic"))]
    pub age_s: f64,
}

/// `calibration.eddy`: the eddy probe's calibration state (every field
/// `null` while no machine is up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EddyCalibrationObj {
    /// The eddy probe, by object id (`probes.eddy`).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub probe: Option<String>,
    /// Why the eddy probe is not working (`null`: configured).
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub problem: Option<String>,
    /// The calibration in force.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub calibrated: Option<EddyCalibration>,
    /// Why there is none.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub uncalibrated: Option<String>,
    /// The correction in force since a homing tap (`null`: none).
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub correction: Option<EddyCorrection>,
    /// The tap (`null`: the probe has no `tap` block).
    #[schemars(extend("x-unit" = "mixed"))]
    pub tap: Option<EddyTap>,
    /// The open session.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub session: Option<EddySessionState>,
    /// The last reading.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub last_reading: Option<EddyReading>,
    /// When it was taken, seconds on the daemon's clock.
    #[schemars(extend("x-unit" = "s", "x-class" = "live"))]
    pub last_reading_t_s: Option<f64>,
    /// While sweeping.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub sweep: Option<EddySweep>,
    /// The last accept's outcome.
    #[schemars(extend("x-unit" = "mixed", "x-class" = "live"))]
    pub last_result: Option<EddyLastResult>,
    /// Why the last session ended without an accept.
    #[schemars(extend("x-unit" = "none", "x-class" = "live"))]
    pub closed: Option<String>,
}

/// X and Y.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Axes2 {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
}

/// The last single measurement of a probe (`PROBE`, `probe.at`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProbeLast {
    /// The measured point of the bed (the nozzle plus the probe's offset; for
    /// `tap` the nozzle's own place).
    #[schemars(extend("x-unit" = "mm"))]
    pub x: f64,
    /// As `x`.
    #[schemars(extend("x-unit" = "mm"))]
    pub y: f64,
    /// The height of the bed there: 0 where Z homing measured it, positive
    /// where the bed is higher.
    #[schemars(extend("x-unit" = "mm"))]
    pub z: f64,
    /// The largest difference between the readings used.
    #[schemars(extend("x-unit" = "mm"))]
    pub spread: f64,
    /// How many readings were used.
    #[schemars(extend("x-unit" = "count"))]
    pub samples: u32,
    /// `scan` for an eddy probe, `tap` when the nozzle touched the bed under
    /// one, `touch` for a switch or a load cell.
    #[schemars(extend("x-unit" = "none", "enum" = ["scan", "tap", "touch"]))]
    pub method: String,
}

/// `probes.<name>`: a bed probe of the config. The eddy probe (when the
/// config has one), the load cell Z homes against, and a switch Z homes
/// against when it can probe (`capabilities.probe`; id `probes.z`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProbeObj {
    /// `eddy`, `switch` or `load_cell`.
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "static",
        "enum" = ["eddy", "switch", "load_cell"]
    ))]
    pub kind: String,
    /// Where it measures, the probe minus the nozzle (0 for a load cell).
    #[serde(default)]
    #[schemars(extend("x-unit" = "mm", "x-class" = "static"))]
    pub offset: Axes2,
    /// Z homes against it (false only for an eddy probe that is
    /// configured and not used for homing).
    #[serde(default)]
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub z_endstop: bool,
    /// The last result of `PROBE` or `probe.at`. `null` before the first,
    /// after one that failed, and once Z's reference is lost or replaced.
    /// One that never ran changes nothing: a `PROBE` line that cannot be
    /// read, a `probe.at` refused during a print.
    #[serde(default)]
    #[schemars(extend("x-unit" = "mixed"))]
    pub last: Option<ProbeLast>,
}

/// `accelerometers.<name>`: an accelerometer of the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccelerometerObj {
    /// Its device, by object id (`devices.toolhead`).
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub device: String,
    /// The sensor: `adxl345` or `lis2dw12`.
    #[schemars(extend(
        "x-unit" = "none",
        "x-class" = "static",
        "enum" = ["adxl345", "lis2dw12"]
    ))]
    pub chip: String,
    /// The axes `resonance-test` measures with it (`x`, `y`); empty: none.
    #[schemars(extend("x-unit" = "none", "x-class" = "static"))]
    pub axes: Vec<String>,
}

/// `sim`: the simulator's own figures (every field `null` without
/// `--sim`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SimObj {
    /// The simulated toolhead from the emitted microsteps.
    #[schemars(extend("x-unit" = "mm", "x-class" = "diagnostic"))]
    pub toolhead: Option<Axes3>,
    /// Frames on the simulated CAN bus, both directions.
    #[schemars(extend("x-unit" = "count", "x-class" = "diagnostic"))]
    pub can_bus_frames: Option<u64>,
}

/// One object: a kind's struct.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
#[allow(missing_docs)]
pub enum Object {
    Daemon(DaemonObj),
    Config(ConfigObj),
    Capabilities(CapabilitiesObj),
    Machine(MachineObj),
    Motion(MotionObj),
    Toolhead(ToolheadObj),
    Shaper(ShaperObj),
    GcodeOffset(GcodeOffsetObj),
    Factors(FactorsObj),
    Heater(HeaterObj),
    Fan(FanObj),
    Sensor(SensorObj),
    Led(LedObj),
    Device(DeviceObj),
    Stepper(StepperObj),
    Job(JobObj),
    JobReport(JobReportObj),
    Files(FilesObj),
    Mesh(MeshObj),
    EddyCalibration(Box<EddyCalibrationObj>),
    Probe(ProbeObj),
    Accelerometer(AccelerometerObj),
    Sim(SimObj),
    Plugin(PluginObj),
}

impl Object {
    /// The fields beside its schema's: a plugin's own.
    pub fn own_values(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Self::Plugin(p) => Some(&p.values),
            _ => None,
        }
    }

    /// Its kind.
    pub fn kind(&self) -> Kind {
        match self {
            Object::Daemon(_) => Kind::Daemon,
            Object::Config(_) => Kind::Config,
            Object::Capabilities(_) => Kind::Capabilities,
            Object::Machine(_) => Kind::Machine,
            Object::Motion(_) => Kind::Motion,
            Object::Toolhead(_) => Kind::Toolhead,
            Object::Shaper(_) => Kind::Shaper,
            Object::GcodeOffset(_) => Kind::GcodeOffset,
            Object::Factors(_) => Kind::Factors,
            Object::Heater(_) => Kind::Heater,
            Object::Fan(_) => Kind::Fan,
            Object::Sensor(_) => Kind::Sensor,
            Object::Led(_) => Kind::Led,
            Object::Device(_) => Kind::Device,
            Object::Stepper(_) => Kind::Stepper,
            Object::Job(_) => Kind::Job,
            Object::JobReport(_) => Kind::JobReport,
            Object::Files(_) => Kind::Files,
            Object::Mesh(_) => Kind::Mesh,
            Object::EddyCalibration(_) => Kind::EddyCalibration,
            Object::Probe(_) => Kind::Probe,
            Object::Accelerometer(_) => Kind::Accelerometer,
            Object::Sim(_) => Kind::Sim,
            Object::Plugin(_) => Kind::Plugin,
        }
    }

    /// As JSON.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

// --------------------------------------------------------------- model

/// The objects of one look, in a stable order (singletons, then each
/// collection in the order the machine reports it).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    /// Counts up with every model the daemon builds.
    pub seq: u64,
    /// Changes when the set of objects changes (a config reload with a
    /// different config).
    pub generation: u64,
    /// By id.
    pub objects: Vec<(String, Object)>,
}

macro_rules! getter {
    ($name:ident, $variant:ident, $ty:ty) => {
        /// The singleton of that kind.
        pub fn $name(&self) -> Option<&$ty> {
            self.objects.iter().find_map(|(_, o)| match o {
                Object::$variant(x) => Some(x),
                _ => None,
            })
        }
    };
}

impl Model {
    /// The object `id`.
    pub fn get(&self, id: &str) -> Option<&Object> {
        self.objects.iter().find(|(i, _)| i == id).map(|(_, o)| o)
    }

    /// Every id with its kind.
    pub fn list(&self) -> Vec<ObjectEntry> {
        self.objects
            .iter()
            .map(|(id, o)| ObjectEntry {
                id: id.clone(),
                kind: o.kind(),
            })
            .collect()
    }

    /// The ids, sorted (what [`Model::generation`] follows).
    pub fn id_set(&self) -> BTreeSet<String> {
        self.objects.iter().map(|(i, _)| i.clone()).collect()
    }

    /// Every object as JSON, by id.
    pub fn values(&self) -> BTreeMap<String, Value> {
        self.objects
            .iter()
            .map(|(i, o)| (i.clone(), o.to_value()))
            .collect()
    }

    getter!(daemon, Daemon, DaemonObj);
    getter!(config, Config, ConfigObj);
    getter!(capabilities, Capabilities, CapabilitiesObj);
    getter!(machine, Machine, MachineObj);
    getter!(job, Job, JobObj);
    getter!(last_job, JobReport, JobReportObj);
    getter!(gcode_offset, GcodeOffset, GcodeOffsetObj);
    getter!(factors, Factors, FactorsObj);
    getter!(sim, Sim, SimObj);

    /// The members of `collection` with their names, in model order.
    fn members<'a, T: 'a>(
        &'a self,
        collection: &'a str,
        pick: impl Fn(&'a Object) -> Option<&'a T> + 'a,
    ) -> impl Iterator<Item = (&'a str, &'a T)> + 'a {
        self.objects.iter().filter_map(move |(id, o)| {
            let name = id.strip_prefix(collection)?.strip_prefix('.')?;
            pick(o).map(|x| (name, x))
        })
    }

    /// The state document as a view of the model (`docs/dev/09-host.md`, "The
    /// object model"): collections back into arrays, the active toolhead back
    /// into `machine.position` and `machine.homed`, axes back into arrays.
    /// `t_s` is the daemon's clock now.
    pub fn state_doc(&self, t_s: f64) -> StateDoc {
        let daemon = self.daemon();
        let machine = self.machine();
        let up = machine.is_some_and(|m| m.state.is_some());
        let th = match self.get(TOOLHEAD_VIEW) {
            Some(Object::Toolhead(t)) => Some(t),
            _ => None,
        };
        let devices: Vec<(&str, &DeviceObj)> = self
            .members("devices", |o| match o {
                Object::Device(d) => Some(d),
                _ => None,
            })
            .collect();
        let heaters: Vec<(&str, &HeaterObj)> = self
            .members("heaters", |o| match o {
                Object::Heater(h) => Some(h),
                _ => None,
            })
            .collect();
        let machine_state = machine.filter(|_| up).map(|m| MachineState {
            state: m.state.clone().unwrap_or_default(),
            reason: m.reason.clone(),
            homed: th.map_or([false; 3], |t| t.homed.to_array()),
            position: th.map_or([None; 3], |t| t.live_position.to_array()),
            release_in_s: m.release_in_s,
            fault_released: m.fault_released.unwrap_or(false),
            idle_timeout_s: m.idle_timeout_s,
            idle_release_in_s: m.idle_release_in_s,
            devices: devices
                .iter()
                .map(|(n, d)| DeviceState {
                    name: (*n).into(),
                    board: d.board.clone(),
                    link_failed: d.link_failed.clone(),
                    drivers_unreleased: d.drivers_unreleased.unwrap_or(false),
                    image_id: d.image_id.clone(),
                })
                .collect(),
            lock_hold_max_s: m.lock_hold_max_s.unwrap_or(0.0),
        });
        let diagnostics = machine.filter(|_| up).map(|m| {
            let sim = self.sim();
            Diagnostics {
                devices: devices
                    .iter()
                    .map(|(n, d)| DeviceDiagnostics {
                        name: (*n).into(),
                        clock_ppm: d.clock_ppm.unwrap_or(0.0),
                        clock_uncertainty_us: d.clock_uncertainty_us.unwrap_or(0.0),
                        clock_samples: d.clock_samples.unwrap_or(0),
                        link: d.link.clone().unwrap_or(LinkCounters {
                            sent_messages: 0,
                            sent_bytes: 0,
                            received_messages: 0,
                            received_bytes: 0,
                        }),
                    })
                    .collect(),
                clock_samples: m.clock_samples.unwrap_or(0),
                heaters: heaters
                    .iter()
                    .map(|(n, h)| HeaterDiagnostics {
                        name: (*n).into(),
                        c_per_code: h.c_per_code,
                    })
                    .collect(),
                motor_position: m.motor_position.to_array(),
                mesh: m.mesh_correction.clone(),
                motors: self
                    .members("steppers", |o| match o {
                        Object::Stepper(s) => Some(s),
                        _ => None,
                    })
                    .filter(|(_, s)| s.mm.is_some())
                    .map(|(n, s)| MotorDiagnostics {
                        stepper: n.into(),
                        device: s
                            .device
                            .as_deref()
                            .and_then(|d| d.strip_prefix("devices."))
                            .unwrap_or_default()
                            .into(),
                        index: s.index.unwrap_or(0),
                        usteps: s.usteps,
                        mm: s.mm.unwrap_or(0.0),
                    })
                    .collect(),
                sim_toolhead: sim.and_then(|s| s.toolhead).map(|t| [t.x, t.y, t.z]),
                can_bus: sim
                    .and_then(|s| s.can_bus_frames)
                    .map(|frames| crate::CanBusDiagnostics { frames }),
            }
        });
        let job = self.job().filter(|j| j.state != "none").map(job_status);
        let last_job = self.last_job().and_then(|r| {
            Some(JobReport {
                status: r.status.clone()?,
                output: r.output.clone().unwrap_or_default(),
                heaters: r.heaters.clone().unwrap_or_default(),
            })
        });
        let eddy = match self.get("calibration.eddy") {
            Some(Object::EddyCalibration(e)) => e.probe.as_ref().map(|p| EddyState {
                name: p.strip_prefix("probes.").unwrap_or(p).into(),
                problem: e.problem.clone(),
                calibrated: e.calibrated.clone(),
                uncalibrated: e.uncalibrated.clone(),
                correction: e.correction,
                tap: e.tap.clone(),
                session: e.session.clone(),
                last_reading: e.last_reading.clone(),
                last_reading_t_s: e.last_reading_t_s,
                sweep: e.sweep,
                last_result: e.last_result.clone(),
                closed: e.closed.clone(),
            }),
            _ => None,
        };
        StateDoc {
            summary: daemon.map_or(Summary::ConfigError, |d| d.summary),
            t_s,
            config: self.config().map_or(
                ConfigState {
                    ok: false,
                    file: String::new(),
                    errors: Vec::new(),
                    kind: crate::setup::ConfigKind::Errors,
                    diagnostics: Vec::new(),
                },
                |c| ConfigState {
                    ok: c.ok,
                    file: c.file.clone(),
                    errors: c.errors.clone(),
                    kind: c.kind,
                    diagnostics: c.diagnostics.clone(),
                },
            ),
            session: daemon.map_or(Session::None, |d| d.session),
            last_error: daemon.and_then(|d| d.last_error.clone()),
            machine: machine_state,
            machine_age_s: if up {
                machine.map_or(0.0, |m| m.age_s)
            } else {
                0.0
            },
            heaters: when_up(
                up,
                heaters
                    .iter()
                    .map(|(n, h)| HeaterState {
                        name: (*n).into(),
                        temp: h.temp,
                        target: h.target.unwrap_or(0.0),
                        duty: h.duty.unwrap_or(0.0),
                        control: h.control.clone(),
                    })
                    .collect(),
            ),
            fans: when_up(
                up,
                self.members("fans", |o| match o {
                    Object::Fan(f) => Some(f),
                    _ => None,
                })
                .map(|(n, f)| FanState {
                    name: n.into(),
                    duty: f.duty.unwrap_or(0.0),
                    set_duty: f.set_duty.unwrap_or(0.0),
                    heater: f.heater.clone(),
                    forced: f.forced.unwrap_or(false),
                })
                .collect(),
            ),
            sensors: when_up(
                up,
                self.members("sensors", |o| match o {
                    Object::Sensor(s) => Some(s),
                    _ => None,
                })
                .map(|(n, s)| SensorState {
                    name: n.into(),
                    temp: s.temp,
                    fault: s.fault.clone(),
                })
                .collect(),
            ),
            leds: when_up(
                up,
                self.members("leds", |o| match o {
                    Object::Led(l) => Some(l),
                    _ => None,
                })
                .map(|(n, l)| LedState {
                    name: n.into(),
                    kind: l.kind.clone(),
                    brightness: l.brightness,
                    colors: l.colors.clone().unwrap_or_default(),
                })
                .collect(),
            ),
            job,
            last_job,
            queue: QueueState {
                running: daemon.and_then(|d| d.queue_running.clone()),
                pending: daemon.map_or(0, |d| d.queue_pending),
            },
            ext: {
                let mut ext = ext_doc(daemon.map_or(&[], |d| &d.ext_hosts));
                let plugins = self.objects.iter().filter_map(|(id, o)| {
                    let name = id.strip_prefix("ext.")?;
                    Some((name.to_string(), o.to_value()))
                });
                ext.extend(plugins);
                ext
            },
            eddy,
            gcode_offset: self
                .gcode_offset()
                .map_or(GcodeOffsetState::default(), |g| GcodeOffsetState {
                    x: g.x,
                    y: g.y,
                    z: g.z,
                }),
            diagnostics,
        }
    }
}

/// The document's `ext`: `{"hosts": {plugin: state}}`.
fn ext_doc(hosts: &[crate::ext::HostState]) -> BTreeMap<String, Value> {
    if hosts.is_empty() {
        return BTreeMap::new();
    }
    let by_name = hosts.iter().map(|h| {
        let mut v = serde_json::to_value(h).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.remove("plugin");
        }
        (h.plugin.clone(), v)
    });
    [("hosts".to_string(), Value::Object(by_name.collect()))].into()
}

/// `v` while the machine is up, else nothing.
fn when_up<T>(up: bool, v: Vec<T>) -> Vec<T> {
    if up { v } else { Vec::new() }
}

/// The job fields back into a [`JobStatus`].
fn job_status(j: &JobObj) -> JobStatus {
    JobStatus {
        name: j.name.clone().unwrap_or_default(),
        state: j.state.clone(),
        id: j.id.clone(),
        reason: j.reason.clone(),
        line: j.line.unwrap_or(0),
        read_line: j.read_line.unwrap_or(0),
        total_lines: j.total_lines,
        bytes: j.bytes.unwrap_or(0),
        total_bytes: j.total_bytes,
        layer: j.layer,
        progress: j.progress,
        z_mm: j.z_mm,
        elapsed_s: j.elapsed_s.unwrap_or(0.0),
        paused_s: j.paused_s.unwrap_or(0.0),
        remaining_s: j.remaining_s,
        waiting: j.waiting.clone(),
        current_object: j.current_object.clone(),
        excluded_objects: j.excluded_objects.clone().unwrap_or_default(),
        object_count: j.object_count.unwrap_or(0),
    }
}

impl JobObj {
    /// From the running job's status; `None`: no job (`state` `none`, the
    /// rest `null`).
    pub fn from_status(s: Option<&JobStatus>) -> Self {
        match s {
            None => JobObj {
                state: "none".into(),
                name: None,
                id: None,
                reason: None,
                line: None,
                read_line: None,
                total_lines: None,
                bytes: None,
                total_bytes: None,
                layer: None,
                progress: None,
                z_mm: None,
                elapsed_s: None,
                paused_s: None,
                remaining_s: None,
                waiting: None,
                current_object: None,
                excluded_objects: None,
                object_count: None,
            },
            Some(j) => JobObj {
                state: j.state.clone(),
                name: Some(j.name.clone()),
                id: j.id.clone(),
                reason: j.reason.clone(),
                line: Some(j.line),
                read_line: Some(j.read_line),
                total_lines: j.total_lines,
                bytes: Some(j.bytes),
                total_bytes: j.total_bytes,
                layer: j.layer,
                progress: j.progress,
                z_mm: j.z_mm,
                elapsed_s: Some(j.elapsed_s),
                paused_s: Some(j.paused_s),
                remaining_s: j.remaining_s,
                waiting: j.waiting.clone(),
                current_object: j.current_object.clone(),
                excluded_objects: Some(j.excluded_objects.clone()),
                object_count: Some(j.object_count),
            },
        }
    }
}

// ------------------------------------------------------ methods, wire

/// An id and its kind (`objects.list`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectEntry {
    /// The object's id.
    pub id: String,
    /// Its kind.
    pub kind: Kind,
}

/// Result of `objects.list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsListResult {
    /// The model's generation.
    pub generation: u64,
    /// Every object.
    pub objects: Vec<ObjectEntry>,
}

/// `objects.schema` parameters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObjectsSchemaParams {
    /// Only these kinds (absent: every kind).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<Kind>>,
}

/// Result of `objects.schema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsSchemaResult {
    /// By kind name.
    pub kinds: BTreeMap<String, KindSchema>,
}

/// What to read: `{id: null | [field path]}`; the id `"*"` is every
/// object (also those added later in the generation), `null` every field.
pub type Selection = BTreeMap<String, Option<Vec<String>>>;

/// `objects.get` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsGetParams {
    /// What to read.
    pub select: Selection,
}

/// `objects.subscribe` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsSubscribeParams {
    /// What to follow; replaces this connection's selection.
    pub select: Selection,
    /// At most one delta per this many seconds (at least 0.25; a change of
    /// `daemon.summary`, `machine.state` or `job.state` goes out at once).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_interval_s: Option<f64>,
}

/// Result of `objects.get` and `objects.subscribe`: the selected values
/// at model sequence `seq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsGetResult {
    /// The model's sequence number.
    pub seq: u64,
    /// The model's generation.
    pub generation: u64,
    /// By id, the selected fields.
    pub objects: Map<String, Value>,
}

/// A notification of topic `objects`: what changed in the connection's
/// selection since the previous one (or the subscribe answer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectsDelta {
    /// The model's sequence number (larger than every earlier one).
    pub seq: u64,
    /// The model's generation.
    pub generation: u64,
    /// By id, the changed fields; a structured field carries only its
    /// changed members (arrays whole). An id in `added` comes with all its
    /// selected fields.
    pub changed: Map<String, Value>,
    /// Ids new in the selection (with a new generation).
    pub added: Vec<String>,
    /// Ids gone (after a config reload).
    pub removed: Vec<String>,
}

impl ObjectsDelta {
    /// Fold a later delta into this one (later values win, nothing is
    /// lost): what a slow connection's outbox does instead of queueing
    /// both.
    pub fn absorb(&mut self, later: ObjectsDelta) {
        self.seq = later.seq;
        self.generation = later.generation;
        for id in &later.removed {
            self.changed.remove(id);
            self.added.retain(|a| a != id);
            if !self.removed.contains(id) {
                self.removed.push(id.clone());
            }
        }
        for (id, v) in later.changed {
            if later.added.contains(&id) {
                // Full values of a (re-)added object.
                self.changed.insert(id, v);
            } else {
                match self.changed.get_mut(&id) {
                    Some(old) => merge(old, v),
                    None => {
                        self.changed.insert(id, v);
                    }
                }
            }
        }
        for id in later.added {
            if !self.added.contains(&id) {
                self.added.push(id.clone());
            }
            // Re-added after an earlier removal: no longer removed (its
            // full values in `changed` replace what `removed` would drop).
            self.removed.retain(|r| r != &id);
        }
    }
}

// ------------------------------------------------------ client mirror

impl Kind {
    /// The kind of an object id (`heaters.bed` -> heater, `toolhead` ->
    /// toolhead); `None` for an id that names no object kind.
    pub fn of_id(id: &str) -> Option<Kind> {
        Some(match id {
            "daemon" => Kind::Daemon,
            "config" => Kind::Config,
            "capabilities" => Kind::Capabilities,
            "machine" => Kind::Machine,
            "motion" => Kind::Motion,
            TOOLHEAD_VIEW => Kind::Toolhead,
            "shaper" => Kind::Shaper,
            "gcode_offset" => Kind::GcodeOffset,
            "factors" => Kind::Factors,
            "job" => Kind::Job,
            "last_job" => Kind::JobReport,
            "files" => Kind::Files,
            "mesh" => Kind::Mesh,
            "calibration.eddy" => Kind::EddyCalibration,
            "sim" => Kind::Sim,
            _ => {
                let (word, name) = id.split_once('.')?;
                if name.is_empty() {
                    return None;
                }
                match word {
                    "toolheads" => Kind::Toolhead,
                    "heaters" => Kind::Heater,
                    "fans" => Kind::Fan,
                    "sensors" => Kind::Sensor,
                    "leds" => Kind::Led,
                    "devices" => Kind::Device,
                    "steppers" => Kind::Stepper,
                    "probes" => Kind::Probe,
                    "accelerometers" => Kind::Accelerometer,
                    "ext" => Kind::Plugin,
                    _ => return None,
                }
            }
        })
    }
}

impl Object {
    /// An object of `kind` from its JSON (every field present).
    pub fn from_value(kind: Kind, v: Value) -> Result<Object, serde_json::Error> {
        use serde_json::from_value as f;
        Ok(match kind {
            Kind::Daemon => Object::Daemon(f(v)?),
            Kind::Config => Object::Config(f(v)?),
            Kind::Capabilities => Object::Capabilities(f(v)?),
            Kind::Machine => Object::Machine(f(v)?),
            Kind::Motion => Object::Motion(f(v)?),
            Kind::Toolhead => Object::Toolhead(f(v)?),
            Kind::Shaper => Object::Shaper(f(v)?),
            Kind::GcodeOffset => Object::GcodeOffset(f(v)?),
            Kind::Factors => Object::Factors(f(v)?),
            Kind::Heater => Object::Heater(f(v)?),
            Kind::Fan => Object::Fan(f(v)?),
            Kind::Sensor => Object::Sensor(f(v)?),
            Kind::Led => Object::Led(f(v)?),
            Kind::Device => Object::Device(f(v)?),
            Kind::Stepper => Object::Stepper(f(v)?),
            Kind::Job => Object::Job(f(v)?),
            Kind::JobReport => Object::JobReport(f(v)?),
            Kind::Files => Object::Files(f(v)?),
            Kind::Mesh => Object::Mesh(f(v)?),
            Kind::EddyCalibration => Object::EddyCalibration(Box::new(f(v)?)),
            Kind::Probe => Object::Probe(f(v)?),
            Kind::Accelerometer => Object::Accelerometer(f(v)?),
            Kind::Sim => Object::Sim(f(v)?),
            Kind::Plugin => Object::Plugin(f(v)?),
        })
    }
}

/// A client's copy of the objects it follows: an `objects.subscribe`
/// answer (or an `objects.get`) with every later delta applied. The ids
/// keep the daemon's order from `objects.list` (the wire's maps are
/// sorted by id), so a [`Model`] built from the copy lists collections in
/// config order, as the daemon's own does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mirror {
    /// The sequence number of the last snapshot or delta applied.
    pub seq: u64,
    /// The generation of the last snapshot or delta applied.
    pub generation: u64,
    order: Vec<(String, Kind)>,
    values: BTreeMap<String, Value>,
}

impl Mirror {
    /// An empty copy whose ids take the order of `list`.
    pub fn new(list: &ObjectsListResult) -> Mirror {
        Mirror {
            seq: 0,
            generation: list.generation,
            order: list
                .objects
                .iter()
                .map(|e| (e.id.clone(), e.kind))
                .collect(),
            values: BTreeMap::new(),
        }
    }

    /// Replace everything with a snapshot (the answer to `objects.get` or
    /// `objects.subscribe`).
    pub fn snapshot(&mut self, r: ObjectsGetResult) {
        self.seq = r.seq;
        self.generation = r.generation;
        self.values = r.objects.into_iter().collect();
        self.order.retain(|(id, _)| self.values.contains_key(id));
        let ids: Vec<String> = self.values.keys().cloned().collect();
        for id in ids {
            self.place(&id);
        }
    }

    /// Apply a delta of topic `objects`. A delta not newer than what the
    /// copy holds (sent for a selection the snapshot has replaced) is
    /// ignored: `false`.
    pub fn apply(&mut self, d: &ObjectsDelta) -> bool {
        if d.seq <= self.seq {
            return false;
        }
        self.seq = d.seq;
        self.generation = d.generation;
        for id in &d.removed {
            self.values.remove(id);
            self.order.retain(|(x, _)| x != id);
        }
        for (id, v) in &d.changed {
            if d.added.contains(id) {
                self.values.insert(id.clone(), v.clone());
            } else {
                match self.values.get_mut(id) {
                    Some(old) => merge(old, v.clone()),
                    None => {
                        self.values.insert(id.clone(), v.clone());
                    }
                }
            }
            self.place(id);
        }
        true
    }

    /// The selected values by id.
    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    /// The ids held, in the daemon's order, with their kinds.
    pub fn ids(&self) -> impl Iterator<Item = (&str, Kind)> {
        self.order
            .iter()
            .filter(|(id, _)| self.values.contains_key(id))
            .map(|(id, k)| (id.as_str(), *k))
    }

    /// The objects as a [`Model`] (for [`Model::state_doc`] and the typed
    /// getters). An object that does not parse is an error naming it: the
    /// caller must surface it, not drop the object silently.
    pub fn model(&self) -> Result<Model, String> {
        let mut objects = Vec::new();
        for (id, k) in self.ids() {
            let Some(v) = self.values.get(id) else {
                continue;
            };
            match Object::from_value(k, v.clone()) {
                Ok(o) => objects.push((id.to_string(), o)),
                Err(e) => return Err(format!("{id} did not parse: {e}")),
            }
        }
        Ok(Model {
            seq: self.seq,
            generation: self.generation,
            objects,
        })
    }

    /// Give an id not in the order yet its place: after the last id of
    /// its collection, else at the end.
    fn place(&mut self, id: &str) {
        if self.order.iter().any(|(x, _)| x == id) {
            return;
        }
        let Some(kind) = Kind::of_id(id) else { return };
        let word = id.split_once('.').map(|(w, _)| w);
        let at = word
            .and_then(|w| {
                self.order
                    .iter()
                    .rposition(|(x, _)| x.split_once('.').map(|(xw, _)| xw) == Some(w))
            })
            .map_or(self.order.len(), |i| i + 1);
        self.order.insert(at, (id.to_string(), kind));
    }
}

// ------------------------------------------------- trees and deltas

/// The fields `fields` of an object's JSON (`None`: all). A path names a
/// field or a member (`live_position.x`); unknown paths give nothing (the
/// caller checks them against the schema first). A leaf whose parent has
/// become `null` (or is absent) is emitted as `null`, so a selected member
/// learns that its parent is gone and learns its value when it returns.
pub fn project(v: &Value, fields: Option<&[String]>) -> Value {
    let Some(fields) = fields else {
        return v.clone();
    };
    let mut out = Value::Object(Map::new());
    for f in fields {
        let parts: Vec<&str> = f.split('.').collect();
        let mut src = v;
        // The leaf's value; `Value::Null` when the walk met a null or
        // missing parent before the leaf.
        let mut leaf = Value::Null;
        for (i, p) in parts.iter().enumerate() {
            match src.get(p) {
                Some(x) => {
                    if i + 1 == parts.len() {
                        leaf = x.clone();
                    } else if x.is_null() {
                        // The parent is null: the leaf is null.
                        break;
                    } else {
                        src = x;
                    }
                }
                None => break,
            }
        }
        let mut dst = &mut out;
        for (i, p) in parts.iter().enumerate() {
            let Value::Object(m) = dst else { break };
            if i + 1 == parts.len() {
                m.insert((*p).to_string(), leaf.clone());
                break;
            }
            dst = m
                .entry((*p).to_string())
                .or_insert_with(|| Value::Object(Map::new()));
        }
    }
    out
}

/// What changed from `old` to `new`: `None` when equal. Two objects are
/// compared member by member (only changed members are kept); anything
/// else that differs is the new value whole.
pub fn diff(old: &Value, new: &Value) -> Option<Value> {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            let mut out = Map::new();
            for (k, nv) in b {
                match a.get(k) {
                    Some(ov) => {
                        if let Some(d) = diff(ov, nv) {
                            out.insert(k.clone(), d);
                        }
                    }
                    None => {
                        out.insert(k.clone(), nv.clone());
                    }
                }
            }
            // A key present in `old` but not `new` became null (the model's
            // fields are always on the wire): report it defensively.
            for (k, _) in a {
                if !b.contains_key(k) {
                    out.insert(k.clone(), Value::Null);
                }
            }
            (!out.is_empty()).then_some(Value::Object(out))
        }
        (a, b) if a == b => None,
        (_, b) => Some(b.clone()),
    }
}

/// Apply a delta from [`diff`] to `into`.
pub fn merge(into: &mut Value, delta: Value) {
    match (into, delta) {
        (Value::Object(a), Value::Object(d)) => {
            for (k, v) in d {
                match a.get_mut(&k) {
                    Some(old) => merge(old, v),
                    None => {
                        a.insert(k, v);
                    }
                }
            }
        }
        (slot, d) => *slot = d,
    }
}

/// Every path in a delta tree where a value was replaced (a leaf, or a
/// structured value sent whole).
pub fn changed_paths(delta: &Value) -> Vec<String> {
    fn walk(v: &Value, prefix: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(m) if !m.is_empty() => {
                for (k, x) in m {
                    let p = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    walk(x, &p, out);
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }
    let mut out = Vec::new();
    walk(delta, "", &mut out);
    out
}

/// What changed for one connection: by id the changed fields, the ids
/// added and the ids removed.
pub type Changes = (Map<String, Value>, Vec<String>, Vec<String>);

/// The changes worth a delta of one connection, from what it was last
/// sent (`sent`, by id, projected) to what its selection gives now
/// (`now`). `None`: nothing changed. The active-toolhead view, when its
/// `id` changed, is sent with every selected field in full.
pub fn compute_delta(
    sent: &BTreeMap<String, Value>,
    now: &BTreeMap<String, Value>,
) -> Option<Changes> {
    let mut changed = Map::new();
    let mut added = Vec::new();
    let removed: Vec<String> = sent
        .keys()
        .filter(|k| !now.contains_key(*k))
        .cloned()
        .collect();
    for (id, v) in now {
        match sent.get(id) {
            None => {
                added.push(id.clone());
                changed.insert(id.clone(), v.clone());
            }
            Some(old) => {
                let switched = id == TOOLHEAD_VIEW && old.get("id") != v.get("id");
                if switched {
                    if old != v {
                        changed.insert(id.clone(), v.clone());
                    }
                } else if let Some(d) = diff(old, v) {
                    changed.insert(id.clone(), d);
                }
            }
        }
    }
    (!changed.is_empty() || !added.is_empty() || !removed.is_empty())
        .then_some((changed, added, removed))
}

/// Whether a set of changes has anything but diagnostic fields in it
/// (`kind_of` gives the kind of an id).
pub fn has_non_diagnostic(
    changed: &Map<String, Value>,
    kind_of: impl Fn(&str) -> Option<Kind>,
) -> bool {
    changed.iter().any(|(id, d)| {
        let Some(kind) = kind_of(id) else {
            return true;
        };
        let s = kind_schema(kind);
        changed_paths(d)
            .iter()
            .any(|p| s.class_of(p) != FieldClass::Diagnostic)
    })
}

/// The fields whose change goes out at once whatever the rate:
/// `daemon.summary`, `machine.state`, `job.state`.
pub fn is_urgent(changed: &Map<String, Value>) -> bool {
    [
        ("daemon", "summary"),
        ("machine", "state"),
        ("job", "state"),
    ]
    .iter()
    .any(|(id, f)| changed.get(*id).and_then(|v| v.get(*f)).is_some())
}

/// Resolve and normalise a selection against a model: the ids with their
/// field lists (`*` stays `*`: every object, also those added later in the
/// generation). Repeated field paths are dropped, a member path whose
/// parent is selected is dropped (the parent covers it), and a field list
/// longer than the kind's schema is refused: the work of one pass is then
/// bounded by the model's size, not by a client's request. An unknown id
/// or field path is refused (`bad-request`, naming it).
pub fn resolve(model: &Model, select: &Selection) -> Result<Selection, ApiError> {
    let bad = |m: String| ApiError::new(ErrorCode::BadRequest, m);
    let mut out: Selection = BTreeMap::new();
    if let Some(f) = select.get("*") {
        if let Some(fields) = f {
            return Err(bad(format!(
                "`*` takes `null` (every field), not a field list ({})",
                fields.join(", ")
            )));
        }
        out.insert("*".to_string(), None);
    }
    for (id, fields) in select {
        if id == "*" {
            continue;
        }
        let Some(o) = model.get(id) else {
            return Err(bad(format!("unknown object `{id}`")));
        };
        let sel: Option<Vec<String>> = match fields {
            None => None,
            Some(fields) => {
                let s = kind_schema(o.kind());
                // What a manifest declares is in no schema.
                let own = o.own_values();
                let most = s.fields.len() + own.map_or(0, BTreeMap::len);
                if fields.len() > most {
                    return Err(bad(format!(
                        "object `{id}` ({}) selects {} field paths, but its schema has {}",
                        o.kind().name(),
                        fields.len(),
                        most
                    )));
                }
                // Minimal antichain of paths: no exact duplicate, no member
                // under a kept parent.
                let mut keep: Vec<String> = Vec::with_capacity(fields.len());
                for f in fields {
                    if !s.has_path(f) && !own.is_some_and(|v| v.contains_key(f)) {
                        return Err(bad(format!(
                            "object `{id}` ({}) has no field `{f}`",
                            o.kind().name()
                        )));
                    }
                    let fs = f.as_str();
                    let covered = keep.iter().any(|k| {
                        let ks = k.as_str();
                        fs.len() > ks.len() && fs.starts_with(ks) && fs.as_bytes()[ks.len()] == b'.'
                    });
                    if covered {
                        continue;
                    }
                    keep.retain(|k| {
                        let ks = k.as_str();
                        !(ks.len() > fs.len()
                            && ks.starts_with(fs)
                            && ks.as_bytes()[fs.len()] == b'.')
                    });
                    if !keep.contains(f) {
                        keep.push(f.clone());
                    }
                }
                Some(keep)
            }
        };
        // With `*` every field is already selected; the explicit entries
        // are validated above but add nothing.
        if !out.contains_key("*") {
            out.insert(id.clone(), sel);
        }
    }
    Ok(out)
}

/// The values of a resolved selection (by id, projected). With `all`,
/// the selection had `"*"`: every id of the model.
pub fn select_values(
    values: &BTreeMap<String, Value>,
    model: &Model,
    select: &Selection,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let all = select.contains_key("*");
    for (id, _) in &model.objects {
        // With `*` every object comes with every field.
        let fields = match select.get(id) {
            _ if all => None,
            Some(f) => f.as_deref(),
            None => continue,
        };
        if let Some(v) = values.get(id) {
            out.insert(id.clone(), project(v, fields));
        }
    }
    out
}

// -------------------------------------------------------------- schema

/// One field (or member) of a kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    /// The field path (`live_position.x`).
    pub path: String,
    /// `number`, `integer`, `string`, `boolean`, `array` or `object`.
    #[serde(rename = "type")]
    pub ty: String,
    /// It can be `null`.
    pub nullable: bool,
    /// The item type of an array.
    pub items: Option<String>,
    /// The values of a closed string.
    #[serde(rename = "enum")]
    pub values: Option<Vec<String>>,
    /// `mm`, `mm/s`, `degC`, ..., `none`, or `mixed` for a structured value
    /// whose members differ (their own entries say).
    pub unit: String,
    /// The class.
    pub class: FieldClass,
    /// One line.
    pub doc: String,
}

/// A method that acts on objects of a kind, and the parameter that names
/// the object (`null`: the method acts on the singleton).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MethodRef {
    /// The method.
    pub method: String,
    /// The parameter naming the object.
    pub param: Option<String>,
}

/// The schema of one kind (`objects.schema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KindSchema {
    /// Every field and member, parents before their members.
    pub fields: Vec<FieldSchema>,
    /// The methods that act on it.
    pub methods: Vec<MethodRef>,
}

impl KindSchema {
    /// Whether `path` is a field or member.
    pub fn has_path(&self, path: &str) -> bool {
        self.fields.iter().any(|f| f.path == path)
    }

    /// The class of a path (a member not listed: its nearest parent's).
    pub fn class_of(&self, path: &str) -> FieldClass {
        let mut p = path;
        loop {
            if let Some(f) = self.fields.iter().find(|f| f.path == p) {
                return f.class;
            }
            match p.rfind('.') {
                Some(i) => p = &p[..i],
                None => return FieldClass::Live,
            }
        }
    }
}

fn methods_of(kind: Kind) -> Vec<MethodRef> {
    let m = |method: &str, param: Option<&str>| MethodRef {
        method: method.into(),
        param: param.map(String::from),
    };
    match kind {
        Kind::Daemon => vec![
            m("estop", None),
            m("session.reconnect", None),
            m("queue.clear", None),
            m("log.get", None),
        ],
        Kind::Config => vec![m("config.reload", None), m("macros.list", None)],
        Kind::Machine => vec![
            m("machine.home", None),
            m("machine.enable", None),
            m("machine.disable", None),
            m("machine.recover", None),
            m("machine.abort", None),
            m("machine.skip_dwell", None),
            m("machine.force_move", None),
            m("machine.jog", None),
            m("machine.endstops", None),
        ],
        Kind::GcodeOffset => vec![m("gcode_offset.set", None), m("gcode_offset.adjust", None)],
        Kind::Factors => vec![m("factors.set", None)],
        Kind::Heater => vec![
            m("heater.set_target", Some("heater")),
            m("heater.off_all", None),
            m("heater.calibrate", Some("heater")),
            m("heater.last", None),
            m("heater.apply", Some("heater")),
        ],
        Kind::Fan => vec![m("fan.set", Some("fan"))],
        Kind::Job => vec![
            m("job.start", None),
            m("job.pause", None),
            m("job.resume", None),
            m("job.cancel", None),
            m("job.objects", None),
            m("job.exclude_object", None),
        ],
        Kind::Files => vec![m("files.list", None), m("files.delete", Some("name"))],
        Kind::Mesh => vec![m("mesh.get", None)],
        Kind::EddyCalibration => vec![
            m("eddy.status", None),
            m("eddy.start", None),
            m("eddy.accept", None),
            m("eddy.abort", None),
            m("eddy.sensitivity", None),
            m("eddy.sensitivity_apply", None),
            m("eddy.offset_apply", None),
        ],
        Kind::Probe => vec![m("probe.at", None)],
        Kind::Accelerometer => vec![m("accel.record", Some("accel"))],
        _ => Vec::new(),
    }
}

fn root_schema(kind: Kind) -> Value {
    fn gen_for<T: JsonSchema>() -> Value {
        let settings = schemars::generate::SchemaSettings::draft2020_12().with(|s| {
            s.inline_subschemas = true;
        });
        settings
            .into_generator()
            .into_root_schema_for::<T>()
            .to_value()
    }
    match kind {
        Kind::Daemon => gen_for::<DaemonObj>(),
        Kind::Config => gen_for::<ConfigObj>(),
        Kind::Capabilities => gen_for::<CapabilitiesObj>(),
        Kind::Machine => gen_for::<MachineObj>(),
        Kind::Motion => gen_for::<MotionObj>(),
        Kind::Toolhead => gen_for::<ToolheadObj>(),
        Kind::Shaper => gen_for::<ShaperObj>(),
        Kind::GcodeOffset => gen_for::<GcodeOffsetObj>(),
        Kind::Factors => gen_for::<FactorsObj>(),
        Kind::Heater => gen_for::<HeaterObj>(),
        Kind::Fan => gen_for::<FanObj>(),
        Kind::Sensor => gen_for::<SensorObj>(),
        Kind::Led => gen_for::<LedObj>(),
        Kind::Device => gen_for::<DeviceObj>(),
        Kind::Stepper => gen_for::<StepperObj>(),
        Kind::Job => gen_for::<JobObj>(),
        Kind::JobReport => gen_for::<JobReportObj>(),
        Kind::Files => gen_for::<FilesObj>(),
        Kind::Mesh => gen_for::<MeshObj>(),
        Kind::EddyCalibration => gen_for::<EddyCalibrationObj>(),
        Kind::Probe => gen_for::<ProbeObj>(),
        Kind::Accelerometer => gen_for::<AccelerometerObj>(),
        Kind::Sim => gen_for::<SimObj>(),
        Kind::Plugin => gen_for::<PluginObj>(),
    }
}

/// A schema node with its nullability: an `anyOf`/`oneOf` with a `null`
/// branch and one other branch is that branch, nullable; the node's own
/// keys (`x-unit`, `description`, `enum`) stay with it.
fn unwrap_node(node: &Value) -> (Map<String, Value>, bool) {
    let mut own = node.as_object().cloned().unwrap_or_default();
    let mut nullable = false;
    for key in ["anyOf", "oneOf"] {
        let Some(Value::Array(branches)) = own.get(key).cloned() else {
            continue;
        };
        let is_null = |b: &Value| b.get("type") == Some(&Value::String("null".into()));
        let rest: Vec<&Value> = branches.iter().filter(|b| !is_null(b)).collect();
        if rest.len() < branches.len() {
            nullable = true;
        }
        if rest.len() == 1 {
            own.remove(key);
            if let Some(m) = rest[0].as_object() {
                for (k, v) in m {
                    own.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
        } else if rest.iter().all(|b| b.get("const").is_some()) {
            // A string enum with documented variants.
            own.remove(key);
            own.insert("type".into(), "string".into());
            own.insert(
                "enum".into(),
                Value::Array(
                    rest.iter()
                        .filter_map(|b| b.get("const").cloned())
                        .collect(),
                ),
            );
        }
    }
    if let Some(Value::Array(types)) = own.get("type").cloned() {
        let rest: Vec<Value> = types.into_iter().filter(|t| t != "null").collect();
        if let [t] = rest.as_slice() {
            nullable = true;
            own.insert("type".into(), t.clone());
        }
    }
    (own, nullable)
}

fn type_name(node: &Map<String, Value>) -> String {
    match node.get("type").and_then(Value::as_str) {
        Some(t) => t.to_string(),
        None if node.contains_key("enum") => "string".into(),
        None => "object".into(),
    }
}

fn walk_schema(
    props: &Map<String, Value>,
    prefix: &str,
    unit: Option<&str>,
    class: Option<FieldClass>,
    out: &mut Vec<FieldSchema>,
) {
    for (name, node) in props {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let (node, nullable) = unwrap_node(node);
        let unit = node
            .get("x-unit")
            .and_then(Value::as_str)
            .or(unit)
            .unwrap_or("")
            .to_string();
        let class = node
            .get("x-class")
            .and_then(|c| serde_json::from_value::<FieldClass>(c.clone()).ok())
            .or(class);
        let ty = type_name(&node);
        let items = (ty == "array").then(|| {
            node.get("items")
                .map(|i| type_name(&unwrap_node(i).0))
                .unwrap_or_else(|| "array".into())
        });
        let values = node.get("enum").and_then(Value::as_array).map(|v| {
            v.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        });
        let doc = node
            .get("description")
            .and_then(Value::as_str)
            .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        out.push(FieldSchema {
            path: path.clone(),
            ty: ty.clone(),
            nullable,
            items,
            values,
            unit: if unit.is_empty() {
                "?".into()
            } else {
                unit.clone()
            },
            class: class.unwrap_or(FieldClass::Live),
            doc,
        });
        if ty == "object"
            && let Some(Value::Object(p)) = node.get("properties")
        {
            walk_schema(
                p,
                &path,
                Some(&unit).filter(|u| !u.is_empty()).map(|u| u.as_str()),
                class,
                out,
            );
        }
    }
}

/// The schema of `kind`, derived from its struct.
pub fn schema(kind: Kind) -> KindSchema {
    let root = root_schema(kind);
    let mut fields = Vec::new();
    if let Some(Value::Object(p)) = root.get("properties") {
        walk_schema(p, "", None, None, &mut fields);
    }
    KindSchema {
        fields,
        methods: methods_of(kind),
    }
}

/// [`schema`], computed once per kind.
pub fn kind_schema(kind: Kind) -> &'static KindSchema {
    use std::sync::OnceLock;
    static ALL: OnceLock<Vec<KindSchema>> = OnceLock::new();
    let all = ALL.get_or_init(|| KINDS.iter().map(|k| schema(*k)).collect());
    let i = KINDS.iter().position(|k| *k == kind).unwrap_or(0);
    &all[i]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A [`Mirror`] object that will not parse is an error, not a silent
    /// drop (review finding 10: the caller learns of the daemon/client
    /// mismatch instead of quietly losing a heater from `status`).
    #[test]
    fn a_model_parse_failure_is_surfaced() {
        let list = ObjectsListResult {
            generation: 1,
            objects: vec![ObjectEntry {
                id: "heaters.bed".into(),
                kind: Kind::Heater,
            }],
        };
        let mut m = Mirror::new(&list);
        m.snapshot(ObjectsGetResult {
            seq: 1,
            generation: 1,
            objects: std::iter::once(("heaters.bed".to_string(), Value::Null)).collect(),
        });
        let e = m.model().unwrap_err();
        assert!(e.contains("heaters.bed"), "{e}");
        assert!(e.contains("did not parse"), "{e}");
        // A piece that parses still does: the error only names the failure.
        let ok = ObjectsListResult {
            generation: 2,
            objects: vec![ObjectEntry {
                id: "fans.part".into(),
                kind: Kind::Fan,
            }],
        };
        let mut f = Mirror::new(&ok);
        f.snapshot(ObjectsGetResult {
            seq: 2,
            generation: 2,
            objects: std::iter::once((
                "fans.part".to_string(),
                json!({"duty": 0.5, "forced": false}),
            ))
            .collect(),
        });
        assert_eq!(f.model().unwrap().objects.len(), 1);
    }

    #[test]
    fn singletons_and_collections_are_disjoint() {
        for s in SINGLETONS {
            let head = s.split('.').next().unwrap_or(s);
            assert!(!COLLECTIONS.contains(&head), "{s}");
        }
    }

    #[test]
    fn diff_and_merge_round_trip() {
        let a = json!({"t": 1.0, "p": {"x": 1.0, "y": 2.0}, "c": [1, 2], "n": null});
        let b = json!({"t": 1.0, "p": {"x": 1.5, "y": 2.0}, "c": [1, 3], "n": {"q": 1}});
        let d = diff(&a, &b).unwrap();
        assert_eq!(d, json!({"p": {"x": 1.5}, "c": [1, 3], "n": {"q": 1}}));
        let mut m = a.clone();
        merge(&mut m, d.clone());
        assert_eq!(m, b);
        assert_eq!(diff(&b, &b), None);
        let mut paths = changed_paths(&d);
        paths.sort();
        assert_eq!(paths, ["c", "n.q", "p.x"]);
    }

    #[test]
    fn projection_keeps_only_the_paths() {
        let v = json!({"a": 1, "p": {"x": 1, "y": 2}, "q": 3});
        assert_eq!(
            project(&v, Some(&["p.x".into(), "q".into()])),
            json!({"p": {"x": 1}, "q": 3})
        );
        assert_eq!(project(&v, None), v);
    }

    #[test]
    fn absorbed_deltas_keep_every_change() {
        let mut a = ObjectsDelta {
            seq: 1,
            generation: 1,
            changed: json!({"heaters.bed": {"temp": 20.0, "duty": 0.1}})
                .as_object()
                .cloned()
                .unwrap(),
            added: vec![],
            removed: vec![],
        };
        a.absorb(ObjectsDelta {
            seq: 2,
            generation: 2,
            changed: json!({"heaters.bed": {"temp": 21.0}, "fans.new": {"duty": 0.0}})
                .as_object()
                .cloned()
                .unwrap(),
            added: vec!["fans.new".into()],
            removed: vec!["fans.old".into()],
        });
        assert_eq!((a.seq, a.generation), (2, 2));
        assert_eq!(a.changed["heaters.bed"], json!({"temp": 21.0, "duty": 0.1}));
        assert_eq!(a.changed["fans.new"], json!({"duty": 0.0}));
        assert_eq!(a.added, ["fans.new"]);
        assert_eq!(a.removed, ["fans.old"]);
    }

    /// A selected member path learns `null` when its parent becomes null,
    /// and its value again when the parent returns (review finding 3).
    #[test]
    fn a_null_parent_sends_null_and_returns() {
        let fields = vec!["mesh_correction.x".to_string()];
        let old =
            json!({"mesh_correction": {"x": 1.0, "y": 2.0, "logical_z": 0.1, "motor_z": 0.2}});
        let new = json!({"mesh_correction": null});
        let sent: BTreeMap<String, Value> =
            [("machine".to_string(), project(&old, Some(&fields)))].into();
        let now: BTreeMap<String, Value> =
            [("machine".to_string(), project(&new, Some(&fields)))].into();
        let (changed, _, _) = compute_delta(&sent, &now).expect("the null leaf is a change");
        assert_eq!(changed["machine"], json!({"mesh_correction": {"x": null}}));
        // And the value comes back.
        let again: BTreeMap<String, Value> =
            [("machine".to_string(), project(&old, Some(&fields)))].into();
        let (changed, _, _) = compute_delta(&now, &again).expect("the value is a change");
        assert_eq!(changed["machine"], json!({"mesh_correction": {"x": 1.0}}));
    }

    /// A merged delta never lists an id in both `removed` and `added`
    /// (review finding 8): a reload removes it, the next re-adds it.
    #[test]
    fn absorb_an_id_cannot_be_both_removed_and_added() {
        let mut a = ObjectsDelta {
            seq: 1,
            generation: 1,
            changed: Map::new(),
            added: vec![],
            removed: vec!["fans.part".into()],
        };
        a.absorb(ObjectsDelta {
            seq: 2,
            generation: 2,
            changed: json!({"fans.part": {"duty": 0.5}})
                .as_object()
                .cloned()
                .unwrap(),
            added: vec!["fans.part".into()],
            removed: vec![],
        });
        assert!(a.removed.is_empty(), "{:?}", a.removed);
        assert_eq!(a.added, ["fans.part"]);
        assert_eq!(a.changed["fans.part"], json!({"duty": 0.5}));
    }

    /// Every kind has a schema; every field and member has a unit (or an
    /// explicit `none`) and a class; enums carry their values.
    #[test]
    fn every_kind_has_a_schema_with_unit_and_class() {
        for k in KINDS {
            let s = schema(k);
            assert!(!s.fields.is_empty(), "{k:?}");
            for f in &s.fields {
                assert_ne!(f.unit, "?", "{k:?}.{}: no unit", f.path);
                // `mixed` only on a structured value: its members say.
                assert!(
                    f.unit != "mixed" || f.ty == "object" || f.items.as_deref() == Some("object"),
                    "{k:?}.{}: a leaf with unit `mixed`",
                    f.path
                );
                assert!(!f.doc.is_empty(), "{k:?}.{}: no doc", f.path);
            }
        }
        let th = schema(Kind::Toolhead);
        let f = |p: &str| th.fields.iter().find(|f| f.path == p).unwrap().clone();
        assert_eq!(f("live_position.x").unit, "mm");
        assert_eq!(f("live_position.x").ty, "number");
        assert!(f("live_position.x").nullable);
        assert_eq!(f("position.e").class, FieldClass::MacroOnly);
        assert_eq!(f("offset.x").class, FieldClass::Reserved);
        assert_eq!(f("homed.z").ty, "boolean");
        let d = schema(Kind::Daemon);
        let summary = d.fields.iter().find(|f| f.path == "summary").unwrap();
        assert!(
            summary
                .values
                .as_ref()
                .unwrap()
                .contains(&"printing".into())
        );
        let sh = schema(Kind::Shaper);
        let t = sh.fields.iter().find(|f| f.path == "x.type").unwrap();
        assert_eq!(t.values.as_ref().unwrap().len(), 4);
        assert_eq!(t.class, FieldClass::Live);
        assert_eq!(
            schema(Kind::Heater).class_of("c_per_code"),
            FieldClass::Diagnostic
        );
        assert_eq!(
            schema(Kind::Device).class_of("link.sent_bytes"),
            FieldClass::Diagnostic
        );
    }

    /// "Level Z" runs what the config has; with neither its reason names
    /// both; a daemon without the newer field is judged by `z_tilt`.
    #[test]
    fn level_z_follows_the_capabilities() {
        let level = |v: serde_json::Value| {
            let c: CapabilitiesObj = serde_json::from_value(v).unwrap();
            let (by, why) = c.level_z();
            (by.line(), why)
        };
        let yes = || serde_json::json!({"available": true, "reason": null});
        let no = |why: &str| serde_json::json!({"available": false, "reason": why});
        let no_tilt = || no("no `z-tilt` in the printer config (more)");
        let no_quad = || no("no `quad-gantry-level` in the printer config (more)");
        let both = |t, q| level(serde_json::json!({"z_tilt": t, "quad_gantry_level": q}));
        assert_eq!(both(no_tilt(), yes()), ("QUAD_GANTRY_LEVEL", None));
        assert_eq!(both(yes(), no_quad()), ("Z_TILT_ADJUST", None));
        assert_eq!(
            both(no_tilt(), no_quad()),
            (
                "Z_TILT_ADJUST",
                Some("no `z-tilt` or `quad-gantry-level` in the printer config".into())
            )
        );
        // Configured, without a probe: that one's own reason.
        assert_eq!(
            both(no_tilt(), no("no probe")),
            ("QUAD_GANTRY_LEVEL", Some("no probe".into()))
        );
        assert_eq!(
            both(no("no probe"), no_quad()),
            ("Z_TILT_ADJUST", Some("no probe".into()))
        );
        // An older daemon.
        let old = |t| level(serde_json::json!({"z_tilt": t}));
        assert_eq!(old(yes()), ("Z_TILT_ADJUST", None));
        assert_eq!(
            old(no_tilt()),
            (
                "Z_TILT_ADJUST",
                Some("no `z-tilt` in the printer config (more)".into())
            )
        );
        // The config does not load.
        assert_eq!(level(serde_json::json!({})), ("Z_TILT_ADJUST", None));
    }

    #[test]
    fn a_levelling_is_known_by_its_line_and_its_progress() {
        for b in LevelBy::ALL {
            assert_eq!(LevelBy::of_line(b.line()), Some(b));
            assert_eq!(LevelBy::of_op(b.op()), Some(b));
        }
        assert_eq!(
            LevelBy::of_line(" quad_gantry_level TOLERANCE=0.05"),
            Some(LevelBy::QuadGantry)
        );
        assert_eq!(LevelBy::of_line("BED_MESH_CALIBRATE"), None);
        assert_eq!(LevelBy::of_line(""), None);
        assert_eq!(LevelBy::of_op("bed-mesh"), None);
    }

    /// The capabilities and the static facts of
    /// `docs/dev/09-host.md`, "The object model": every capability is a
    /// nullable `{available, reason}`, static, unit none; the new enums
    /// carry their words.
    #[test]
    fn capabilities_and_facts_have_their_schema() {
        let c = schema(Kind::Capabilities);
        for name in [
            "probe",
            "bed_mesh",
            "z_tilt",
            "quad_gantry_level",
            "eddy_calibration",
            "resonance_x",
            "resonance_y",
        ] {
            let f = |p: &str| c.fields.iter().find(|f| f.path == p).unwrap().clone();
            let top = f(name);
            assert_eq!(
                (top.ty.as_str(), top.nullable, top.unit.as_str(), top.class),
                ("object", true, "none", FieldClass::Static),
                "{name}"
            );
            let a = f(&format!("{name}.available"));
            assert_eq!((a.ty.as_str(), a.nullable), ("boolean", false), "{name}");
            assert_eq!(a.class, FieldClass::Static);
            let r = f(&format!("{name}.reason"));
            assert_eq!((r.ty.as_str(), r.nullable), ("string", true), "{name}");
        }
        assert_eq!(c.fields.len(), 21);
        let values = |k: Kind, p: &str| {
            kind_schema(k)
                .fields
                .iter()
                .find(|f| f.path == p)
                .unwrap()
                .values
                .clone()
                .unwrap()
        };
        assert_eq!(values(Kind::Probe, "kind"), ["eddy", "switch", "load_cell"]);
        assert_eq!(
            values(Kind::Config, "axes.z.homing"),
            ["switch", "sensorless", "eddy", "load_cell"]
        );
        assert_eq!(
            values(Kind::Heater, "kind"),
            ["bed", "hotend", "chamber", "other"]
        );
        assert_eq!(values(Kind::Stepper, "driver"), ["tmc2209", "tmc5160"]);
        assert_eq!(values(Kind::Accelerometer, "chip"), ["adxl345", "lis2dw12"]);
        let cfg = kind_schema(Kind::Config);
        let homing = cfg
            .fields
            .iter()
            .find(|f| f.path == "axes.x.homing")
            .unwrap();
        assert_eq!(
            (homing.unit.as_str(), homing.class),
            ("none", FieldClass::Static)
        );
        assert_eq!(
            kind_schema(Kind::Probe)
                .fields
                .iter()
                .find(|f| f.path == "offset.y")
                .unwrap()
                .unit,
            "mm"
        );
        assert_eq!(Kind::of_id("capabilities"), Some(Kind::Capabilities));
        assert_eq!(
            Kind::of_id("accelerometers.toolhead"),
            Some(Kind::Accelerometer)
        );
    }
}
