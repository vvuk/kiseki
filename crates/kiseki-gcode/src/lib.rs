// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A thin G-code layer over [`kiseki_machine::Machine`].
//!
//! Layering: G-code is one front end of the
//! core API. Every command maps to machine calls; this crate parses words
//! and keeps the modal state (absolute/relative, feed rate, G92 offsets,
//! speed and flow factors). Moves go into the machine's print-time queue
//! and run continuously with lookahead.
//!
//! | G-code | meaning | machine call |
//! |---|---|---|
//! | `G0`/`G1 [X] [Y] [Z] [E] [F]` | straight move (G0 = G1; F mm/min, modal; E-only: F is the filament speed) | `queue_move` |
//! | `G2`/`G3 [X] [Y] [Z] [E] [F] I J \| R` | arc in the XY plane, clockwise / counter-clockwise (centre offset I/J from the start, or radius R; Z: helix; P1, one turn, is accepted); cut into chords within [`arc::CHORD_TOLERANCE`], each queued as a G1 | `queue_move` per chord |
//! | `G4 P<ms>` / `G4 S<s>` | dwell in print time (the toolhead stops) | `queue_dwell` |
//! | `G17` | XY plane for arcs (the only one; `G18`/`G19` are refused) | none |
//! | `G21` | millimetres (the only unit) | none |
//! | `G28 [X] [Y] [Z]` | home the named axes (none: all); flushes the queue; resets X/Y/Z offsets | `home` |
//! | `G90` / `G91` | absolute / relative X, Y, Z (G91 also makes E relative; G90 never cancels M83) | modal state |
//! | `G10` / `G11` | firmware retract / unretract (the extruder's `retraction` in the config; idempotent; optional z-hop); the G-code E and Z are unchanged | `queue_move` |
//! | `G92 [X] [Y] [Z] [E]` | set the current logical position (X/Y/Z offsets; E sets the G-code E; no motion) | modal state |
//! | `M82` / `M83` | absolute / relative E (E is absolute only under G90 and M82) | modal state |
//! | `M17` | enable motors | `enable` |
//! | `M18`, `M84` | release motors (flushes; homing is lost) | `disable` |
//! | `M114` | report the queued logical position | `queued_pose` |
//! | `M220 S<pct>` / `M221 S<pct>` | speed / flow factor for later moves (flow scales the filament of extruding X/Y/Z moves, not the G-code E); written when the line is read, used from the next planned move or arc chord | the shared [`MotionFactors`] |
//! | `M400` | wait until queued motion has run (print-time hook) | `wait_idle` |
//! | `M999` | recover from a fault | `recover` |
//! | `M112` | the emergency stop, when the line is read: never waits for queued motion; any other word on the line is ignored | `emergency_stop` |
//! | `T<n>` | select tool n: the active toolhead's number is accepted (no motion), any other refused (no tool changing) | `active_toolhead` |
//! | `M104 S<°C> [T<n>]` | tool heater target (no wait): the active toolhead's heater, with `T` tool n's | `set_temperature` |
//! | `M109 S<°C>` / `M109 R<°C>` `[T<n>]` | set and wait: `S` waits only when heating, `R` heating or cooling | `set_temperature`, `wait_temperature` |
//! | `M140 S<°C>` / `M190 S|R<°C>` | bed, as M104 / M109 (`T` accepted and ignored: the bed has no tool) | same |
//! | `M105` | report temperatures (`T:<now> /<target> B:<now> /<target>`) | `temperatures` |
//! | `M106 [S<0..255>] [P<n>]` / `M107 [P<n>]` | fan duty / off; `P` = n-th manual fan (not heater-linked, not bound by `with-motors` or `cool`), default the toolhead's `part-fan` (refused without one) | `set_fan` |
//! | `SET_FAN_SPEED FAN=<name> SPEED=<0..1>` | duty of a fan by name (a manual fan: not heater-linked, not bound by `with-motors` or `cool`); queued state | `queue_fan` |
//! | `SET_HEATER_TEMPERATURE HEATER=<name> TARGET=<°C>` | target of any heater by name (0 off, at most its `max-target`; no wait); queued state as M104 | `queue_temperature` |
//! | `TEMPERATURE_WAIT SENSOR=<name>\|HEATER=<name> [MINIMUM=<°C>] [MAXIMUM=<°C>]` | wait (at most 30 min, after queued motion) until one reading is inside the closed range (MINIMUM default 0, no MAXIMUM: no upper bound); sets no target | `begin_temperature_range`, `poll_temperature_range` |
//! | `TURN_OFF_HEATERS` | every heater target 0 and zero duty, at once (not queued); fans untouched | `turn_off_heaters` |
//! | `SET_LED [LED=<name>] BRIGHTNESS=<0..1>` | brightness of an `led` of the config (0 off, 1 on; `LED` may be left out with one led); queued state | `queue_led` |
//! | `SET_TMC_FIELD STEPPER=<name> FIELD=toff VALUE=<0..15>` | one field of a stepper's TMC2209/TMC5160 (only `toff`, `CHOPCONF.TOFF`; 0: bridges off, the motor unpowered while its steps still run) after queued motion; homing kept, except that TOFF from 0 back to non-zero unhomes the stepper's axes | `set_tmc_field` |
//! | `FORCE_MOVE [X=<mm>] [Y=<mm>] [Z=<mm>] [SPEED=<mm/s>]` | relative move (default 5 mm/s, capped by the axis limits) of the named axes, homed or not, no limit checks; every moved axis becomes unhomed (its offset resets); flushes the queue | `force_move` |
//! | `FORCE_MOVE STEPPER=<name> DISTANCE=<mm> [SPEED=<mm/s>]` | one motor by itself (default 2 mm/s; at most 5 mm where its axis has other motors), + in the axis's + direction, homed or not; the axis becomes unhomed (its offset resets); flushes the queue | `force_move_stepper` |
//! | `STEPPER_BUZZ STEPPER=<name>` | one motor 1 mm in its + direction and back, five times, to see which it is and which way it turns; motors that are off are switched on (`Machine::stepper_buzz`); not during a print |
//! | `Z_TILT_ADJUST [METHOD=scan\|tap]` | level the Z motors from probed heights (`z-tilt` in the config; `METHOD` as for `PROBE`), then home Z again; flushes the queue; resets the Z offset | `z_tilt_adjust_with` |
//! | `QUAD_GANTRY_LEVEL [TOLERANCE=<mm>] [RETRIES=<n>] [MAX_CORRECTION=<mm>] [TRAVEL_HEIGHT=<mm>] [METHOD=scan\|tap]` | level a gantry on four Z motors from probed heights (`quad-gantry-level` in the config; the parameters replace its values for this run, `METHOD` is as for `PROBE`), then home Z again; flushes the queue; resets the Z offset | `quad_gantry_level` |
//! | `BED_MESH_CALIBRATE`, `G29` | measure the bed mesh (`bed-mesh` in the config) and apply it to later moves; flushes the queue; prints the mesh. `BED_MESH_CALIBRATE MESH_MIN=x,y MESH_MAX=x,y`: only that area; `ADAPTIVE=1 [ADAPTIVE_MARGIN=mm]`: only the running job's print area, grown by the margin or by 10 % ([`extents`]); `METHOD=scan`, `static` or `tap` on any of them: how it is measured (default the config's `method`; `tap` touches the bed with the nozzle at every point) | `bed_mesh_calibrate_with` |
//! | `HOME_AXIS X\|Y\|Z [METHOD=scan\|tap]` | home one axis as `G28` does; `METHOD` is for Z with an eddy probe: `scan` as `G28`, `tap` touches the bed with the nozzle; flushes the queue | `home`, `home_tap` |
//! | `PROBE [X=<mm>] [Y=<mm>] [METHOD=scan\|tap]` | measure the bed with the nozzle at X/Y (machine coordinates; an axis left out: the bed where the nozzle stands), with `METHOD=tap` by touching it there with the nozzle, and report point, height and spread; flushes the queue; changes no reference | `probe` |
//! | `BED_MESH_CLEAR` | stop compensating (drop the mesh); flushes the queue | `bed_mesh_clear` |
//! | `SET_PRESSURE_ADVANCE [ADVANCE=<s>] [SMOOTH_TIME=<s>]`, `M900 K<s>` | pressure advance for moves queued after it (0: off); inside a run without a stop when the run can take it, else waits for queued motion to end; no parameters: report | `set_pressure_advance` |
//! | `SET_VELOCITY_LIMIT [VELOCITY=<mm/s>] [ACCEL=<mm/s^2>] [SQUARE_CORNER_VELOCITY=<mm/s>]` | toolhead limits for moves queued after it (capped at the config's, one note; `MINIMUM_CRUISE_RATIO`, `ACCEL_TO_DECEL` ignored with one note each); reset at job start and end; no parameters: report | `set_toolhead_limits` |
//! | `SET_INPUT_SHAPER [AXIS=<X\|Y>] [TYPE=<zv\|mzv\|zvd\|none>] [FREQUENCY=<Hz>] [DAMPING=<ratio>]` | input shaper of one axis (both without `AXIS`) for later moves; waits for queued motion to end; in a job, until the job ends (`job`); no parameters: report | `set_input_shaper` |
//! | `EXCLUDE_OBJECT_DEFINE NAME= [CENTER=] [POLYGON=]`, `EXCLUDE_OBJECT_START NAME=`, `EXCLUDE_OBJECT_END [NAME=]` | slicer object labels: fill the job's object table, name the current object (outside a job: skipped with a note; unreadable: skipped with a note) | none |
//! | `EXCLUDE_OBJECT [NAME=<name>]` | exclude a labelled object of the running job: its moves are skipped from the next line read ([`objects`]); no parameters: list the objects | none |
//!
//! The tool heater is the active toolhead's `heater`, the bed the heater of kind `bed` (`kind "bed"`,
//! or named `bed` without a `kind`), whatever its name. A temperature wait
//! (`M109`, `M190`) follows the heater's kind. Heater commands work before
//! motors are enabled (cold machine).
//!
//! Comments (`;` to end of line, `( ... )`), line numbers (`N12`) and a
//! trailing checksum (`*71`, not verified) are accepted. Any other
//! command (`M117 text`, `M600`, `PRINT_START EXTRUDER=200`, ...)
//! is handled by the [`UnknownPolicy`]: by default the [`HARMLESS`] list
//! is skipped with a note and anything else stops the job; `Error`, `Warn`
//! (unsafe on a real printer) and an extra ignore list are selectable. Bad words of a known
//! command are always errors.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod arc;
#[cfg(test)]
mod arc_hop_tests;
pub mod extents;
pub mod factors;
pub mod job;
pub mod macros;
pub mod objects;
pub mod offset;
pub mod outputs;
pub mod plugin;
#[cfg(feature = "sim")]
pub mod sim;
pub mod testprint;
pub use factors::{Factors, MotionFactors};
pub use offset::{GcodeOffset, OffsetChange, format_offset};

use kiseki_config::Axis;
use kiseki_config::macros::{Arg, ArgValue, line};
use kiseki_machine::{Machine, MachineError, TemperatureSource};
use std::io::BufRead;
use std::time::Duration;

/// Longest G4 dwell accepted, seconds (one hour).
pub const MAX_DWELL_S: f64 = 3600.0;

/// One parsed command.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// G0/G1.
    Move {
        /// X, Y, Z words.
        xyz: [Option<f64>; 3],
        /// E word.
        e: Option<f64>,
        /// F word, mm/min.
        feed: Option<f64>,
    },
    /// G2 (clockwise) / G3: an arc in the XY plane.
    Arc {
        /// X, Y, Z words (the end point; Z: a helix).
        xyz: [Option<f64>; 3],
        /// E word.
        e: Option<f64>,
        /// F word, mm/min.
        feed: Option<f64>,
        /// I/J or R.
        centre: arc::Centre,
        /// G2.
        clockwise: bool,
    },
    /// G4.
    Dwell(Duration),
    /// G28 with the named axes (empty: all), and HOME_AXIS without METHOD.
    Home(Vec<Axis>),
    /// HOME_AXIS Z with a METHOD.
    HomeZ(kiseki_machine::ProbeMethod),
    /// G90.
    Absolute,
    /// G91.
    Relative,
    /// G10 without parameters: firmware retract.
    Retract,
    /// G11 without parameters: firmware unretract.
    Unretract,
    /// G92 (absent words keep their position).
    SetPosition {
        /// X, Y, Z.
        xyz: [Option<f64>; 3],
        /// E.
        e: Option<f64>,
    },
    /// M82.
    AbsoluteE,
    /// M83.
    RelativeE,
    /// M17.
    Enable,
    /// M18 / M84.
    Disable,
    /// M114.
    ReportPosition,
    /// M220 S: speed factor, percent.
    SpeedFactor(f64),
    /// M221 S: flow factor, percent.
    FlowFactor(f64),
    /// M400.
    WaitIdle,
    /// M999.
    Recover,
    /// M104 / M109 / M140 / M190.
    SetTemp {
        /// Bed (M140/M190) rather than the tool heater.
        bed: bool,
        /// Target, °C.
        target: f64,
        /// Wait: `None` no, `Some(false)` only when heating (S), `Some(true)`
        /// either direction (R).
        wait: Option<bool>,
        /// `T<n>`: the heater of tool `n`'s toolhead (M104/M109; always
        /// `None` on M140/M190, which accept `T` and ignore it).
        /// `None`: the active toolhead's.
        tool: Option<u32>,
    },
    /// `T<n>`: select tool `n` (with one toolhead: the active one, no
    /// motion; any other number is refused).
    SelectTool(u32),
    /// M105.
    ReportTemps,
    /// SET_LED: an `led` of the config (the only one if not named),
    /// brightness 0..1.
    Led {
        /// `LED=`.
        name: Option<String>,
        /// `BRIGHTNESS=`.
        brightness: f64,
    },
    /// SET_LED with colours: LEDs of a `neopixel` (the only light if not
    /// named) to `[r, g, b, w]` 0..1.
    Pixels {
        /// `LED=`.
        name: Option<String>,
        /// `INDEX=` / `RANGE=` (0-based here), or every LED.
        range: kiseki_machine::PixelRange,
        /// `RED=`, `GREEN=`, `BLUE=`, `WHITE=`.
        rgbw: [f64; 4],
    },
    /// M106 / M107: fan (P index), duty 0..1.
    Fan {
        /// `P` word.
        index: Option<u8>,
        /// Duty.
        duty: f64,
    },
    /// SET_FAN_SPEED FAN= SPEED=: a fan by name, duty 0..1.
    NamedFan {
        /// `FAN=`.
        name: String,
        /// `SPEED=`.
        duty: f64,
    },
    /// SET_HEATER_TEMPERATURE HEATER= TARGET=: a heater by name, °C.
    NamedHeater {
        /// `HEATER=`.
        name: String,
        /// `TARGET=`, °C (0 = off).
        target: f64,
    },
    /// TEMPERATURE_WAIT: one reading inside `minimum..=maximum`.
    TemperatureWait {
        /// `SENSOR=` or `HEATER=`.
        source: TemperatureSource,
        /// `MINIMUM=` (default 0), °C.
        minimum: f64,
        /// `MAXIMUM=`, °C (`None`: no upper bound).
        maximum: Option<f64>,
    },
    /// TURN_OFF_HEATERS.
    TurnOffHeaters,
    /// M112: the emergency stop.
    EmergencyStop,
    /// FORCE_MOVE X= Y= Z= SPEED=: relative distances, mm; speed, mm/s.
    ForceMove([Option<f64>; 3], Option<f64>),
    /// STEPPER_BUZZ STEPPER=: one motor there and back, five times.
    StepperBuzz(String),
    /// FORCE_MOVE STEPPER= DISTANCE= SPEED=: one motor by itself.
    ForceMoveStepper {
        /// `STEPPER=`.
        stepper: String,
        /// `DISTANCE=`, mm.
        distance: f64,
        /// `SPEED=`, mm/s.
        speed: Option<f64>,
    },
    /// Z_TILT_ADJUST, and its METHOD.
    ZTiltAdjust(Option<kiseki_machine::ProbeMethod>),
    /// QUAD_GANTRY_LEVEL, with what it changes for this run.
    QuadGantryLevel(kiseki_machine::GantryLevelParams),
    /// SET_TMC_FIELD STEPPER= FIELD= VALUE=: one field of a stepper's TMC
    /// driver ([`kiseki_machine::Machine::set_tmc_field`]).
    SetTmcField {
        /// `STEPPER=`.
        stepper: String,
        /// `FIELD=`.
        field: kiseki_machine::TmcField,
        /// `VALUE=`, within the field's range.
        value: u32,
    },
    /// STALLGUARD_TUNE AXIS= [DISTANCE=]: read SG_RESULT during a move at
    /// the homing speed and suggest a `threshold` (docs/tmc2209.md).
    StallGuardTune {
        /// `AXIS=`.
        axis: Axis,
        /// `DISTANCE=`, mm, signed (`None`: half the axis, away from the
        /// homing end, on a homed axis; refused on an unhomed one).
        distance: Option<f64>,
    },
    /// LOAD_CELL_READ [LOAD_CELL=] [SECONDS=]: stream a load cell's raw
    /// readings and summarise them (docs/load-cell.md).
    LoadCellRead {
        /// `LOAD_CELL=` (`None`: the only one).
        load_cell: Option<String>,
        /// `SECONDS=` (default [`LOAD_CELL_READ_DEFAULT_S`]).
        seconds: f64,
    },
    /// LOAD_CELL_CALIBRATE_DELAY [SAMPLES=]: measure and save the sample
    /// delay of the load cell Z homes through (docs/load-cell.md).
    LoadCellCalibrateDelay {
        /// `SAMPLES=`: touches per speed (default
        /// [`kiseki_machine::CALIBRATE_DELAY_SAMPLES`]).
        samples: usize,
    },
    /// BED_MESH_CALIBRATE, G29: over what.
    BedMeshCalibrate {
        /// What to measure.
        area: MeshRequest,
        /// `METHOD=`; `None`: the config's `bed-mesh { method }`.
        method: Option<kiseki_machine::MeshMethod>,
    },
    /// PROBE: measure the bed at one point.
    Probe(kiseki_machine::ProbeRequest),
    /// BED_MESH_CLEAR.
    BedMeshClear,
    /// SET_PRESSURE_ADVANCE / M900 (absent values are kept; none: report).
    PressureAdvance {
        /// `ADVANCE=` / `K`, s.
        advance: Option<f64>,
        /// `SMOOTH_TIME=`, s.
        smooth_time: Option<f64>,
    },
    /// A plugin's command (`plugin.kdl`): run in a session by the plugin's
    /// extension host ([`plugin`]).
    Plugin {
        /// Upper case.
        name: String,
        /// Its arguments, not bound yet.
        args: Vec<Arg>,
        /// It runs beside the motion (`during-job` in the manifest).
        still: bool,
    },
    /// SET_VELOCITY_LIMIT (absent values are kept; none: report).
    VelocityLimit {
        /// `VELOCITY=`, mm/s.
        velocity: Option<f64>,
        /// `ACCEL=`, mm/s^2.
        accel: Option<f64>,
        /// `SQUARE_CORNER_VELOCITY=`, mm/s.
        square_corner_velocity: Option<f64>,
        /// Parameters accepted and ignored (`MINIMUM_CRUISE_RATIO`,
        /// `ACCEL_TO_DECEL`), upper case.
        ignored: Vec<String>,
    },
    /// SET_INPUT_SHAPER (nothing given: report).
    InputShaper {
        /// `AXIS=` (`None`: X and Y).
        axis: Option<Axis>,
        /// `TYPE=`: `Some(None)` is `none` (remove the shaper).
        kind: Option<Option<kiseki_config::ShaperKind>>,
        /// `FREQUENCY=`, Hz.
        frequency: Option<f64>,
        /// `DAMPING=`.
        damping: Option<f64>,
    },
    /// SET_GCODE_OFFSET: set or adjust the live G-code offset; `MOVE=1`
    /// also queues a move of just the change.
    SetGcodeOffset {
        /// The change.
        change: offset::OffsetChange,
        /// `MOVE=1`.
        move_now: bool,
    },
    /// GET_GCODE_OFFSET.
    GetGcodeOffset,
    /// EXCLUDE_OBJECT_DEFINE / _START / _END, EXCLUDE_OBJECT.
    Object(objects::ObjectCommand),
    /// G21 (and other no-ops).
    Nothing,
    /// A command this layer does not know (its name, upper case).
    Unknown(String),
}

/// What a `BED_MESH_CALIBRATE` measures (`docs/host-architecture.md`,
/// "Bed mesh", "Region of a run").
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MeshRequest {
    /// The whole configured region (no parameters, `G29`, `ADAPTIVE=0`).
    #[default]
    Full,
    /// `MESH_MIN=x,y MESH_MAX=x,y`: this rectangle, bed X/Y.
    Area(kiseki_machine::MeshArea),
    /// `ADAPTIVE=1 [ADAPTIVE_MARGIN=mm]`: the running job's print area
    /// grown by the margin.
    Adaptive {
        /// `ADAPTIVE_MARGIN=`, mm on every side (`None`:
        /// [`ADAPTIVE_MARGIN_SHARE`] of the area's size).
        margin: Option<f64>,
    },
}

/// The margin of `ADAPTIVE=1` without `ADAPTIVE_MARGIN`, on each side, as
/// a share of the print area's size along that axis.
pub const ADAPTIVE_MARGIN_SHARE: f64 = 0.1;

/// Largest `ADAPTIVE_MARGIN`, mm. PROPOSED.
pub const MAX_ADAPTIVE_MARGIN: f64 = 100.0;

fn parse_bed_mesh_calibrate(args: &[Arg]) -> Result<Command, String> {
    const CMD: &str = "BED_MESH_CALIBRATE";
    const USAGE: &str = "BED_MESH_CALIBRATE [MESH_MIN=<x>,<y> MESH_MAX=<x>,<y> | ADAPTIVE=1 [ADAPTIVE_MARGIN=<mm>]] [METHOD=scan|static|tap]; its other settings are the config's `bed-mesh`";
    let (mut lo, mut hi, mut adaptive, mut margin) = (None, None, None, None);
    let mut method = None;
    let point = |k: &str, v: &str| -> Result<(f64, f64), String> {
        let bad = || format!("{CMD}: {k} must be <x>,<y> in mm, got `{v}`");
        let (x, y) = v.split_once(',').ok_or_else(bad)?;
        Ok((finite(x.trim(), bad)?, finite(y.trim(), bad)?))
    };
    for (k, v) in kv(CMD, args, &[], USAGE)? {
        let slot_twice = |set: bool| {
            if set {
                Err(format!("{CMD}: `{k}` given twice"))
            } else {
                Ok(())
            }
        };
        match k.to_ascii_uppercase().as_str() {
            "MESH_MIN" => {
                slot_twice(lo.is_some())?;
                lo = Some(point(&k, &v)?);
            }
            "MESH_MAX" => {
                slot_twice(hi.is_some())?;
                hi = Some(point(&k, &v)?);
            }
            "ADAPTIVE" => {
                slot_twice(adaptive.is_some())?;
                adaptive = Some(match v.trim() {
                    "0" => false,
                    "1" => true,
                    _ => return Err(format!("{CMD}: ADAPTIVE must be 0 or 1, got `{v}`")),
                });
            }
            "ADAPTIVE_MARGIN" => {
                slot_twice(margin.is_some())?;
                let bad = || {
                    format!(
                        "{CMD}: ADAPTIVE_MARGIN must be a distance 0..{MAX_ADAPTIVE_MARGIN} mm, got `{v}`"
                    )
                };
                let m = finite(&v, bad)?;
                if !(0.0..=MAX_ADAPTIVE_MARGIN).contains(&m) {
                    return Err(bad());
                }
                margin = Some(m);
            }
            "METHOD" => {
                slot_twice(method.is_some())?;
                method = Some(match v.trim().to_ascii_lowercase().as_str() {
                    "static" => kiseki_machine::MeshMethod::Static,
                    "scan" => kiseki_machine::MeshMethod::Scan,
                    "tap" => kiseki_machine::MeshMethod::Tap,
                    _ => {
                        return Err(format!(
                            "{CMD}: METHOD must be scan, static or tap, got `{v}`"
                        ));
                    }
                });
            }
            _ => return Err(format!("{CMD}: unexpected `{k}={v}` ({USAGE})")),
        }
    }
    let req = match (lo, hi, adaptive) {
        (None, None, Some(true)) => MeshRequest::Adaptive { margin },
        (Some(_), Some(_), Some(true)) => {
            return Err(format!(
                "{CMD}: MESH_MIN/MESH_MAX and ADAPTIVE=1 exclude each other"
            ));
        }
        (Some(a), Some(b), _) => {
            if a.0 > b.0 || a.1 > b.1 {
                return Err(format!(
                    "{CMD}: MESH_MIN {},{} must not be above MESH_MAX {},{}",
                    a.0, a.1, b.0, b.1
                ));
            }
            MeshRequest::Area((a, b))
        }
        (Some(_), None, _) | (None, Some(_), _) => {
            return Err(format!("{CMD}: MESH_MIN and MESH_MAX go together"));
        }
        (None, None, _) => MeshRequest::Full,
    };
    if margin.is_some() && !matches!(req, MeshRequest::Adaptive { .. }) {
        return Err(format!("{CMD}: ADAPTIVE_MARGIN needs ADAPTIVE=1"));
    }
    Ok(Command::BedMeshCalibrate { area: req, method })
}

/// `METHOD=` of the commands that measure with the probe.
fn probe_method(cmd: &str, v: &str) -> Result<kiseki_machine::ProbeMethod, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "scan" => Ok(kiseki_machine::ProbeMethod::Scan),
        "tap" => Ok(kiseki_machine::ProbeMethod::Tap),
        _ => Err(format!("{cmd}: METHOD must be scan or tap, got `{v}`")),
    }
}

fn parse_z_tilt_adjust(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "Z_TILT_ADJUST";
    const USAGE: &str = "Z_TILT_ADJUST [METHOD=scan|tap]; its settings are the config's `z-tilt`";
    let mut method = None;
    for (k, v) in kv(NAME, args, &[], USAGE)? {
        if !k.eq_ignore_ascii_case("METHOD") {
            return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})"));
        }
        if method.replace(probe_method(NAME, &v)?).is_some() {
            return Err(format!("{NAME}: `{k}` given twice"));
        }
    }
    Ok(Command::ZTiltAdjust(method))
}

fn parse_home_axis(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "HOME_AXIS";
    const USAGE: &str = "HOME_AXIS X, Y or Z; Z also with METHOD=scan or METHOD=tap";
    let (words, rest): (Vec<Arg>, Vec<Arg>) = args.iter().cloned().partition(|a| a.key.is_none());
    let axis = match words.as_slice() {
        [w] => match w.value.text().to_ascii_uppercase().as_str() {
            "X" => Axis::X,
            "Y" => Axis::Y,
            "Z" => Axis::Z,
            other => return Err(format!("{NAME}: no axis `{other}` ({USAGE})")),
        },
        _ => return Err(format!("{NAME}: name one axis ({USAGE})")),
    };
    let mut method = None;
    for (k, v) in kv(NAME, &rest, &[], USAGE)? {
        if !k.eq_ignore_ascii_case("METHOD") {
            return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})"));
        }
        if method.replace(probe_method(NAME, &v)?).is_some() {
            return Err(format!("{NAME}: `{k}` given twice"));
        }
    }
    match method {
        None => Ok(Command::Home(vec![axis])),
        Some(_) if axis != Axis::Z => Err(format!("{NAME}: METHOD is only for Z ({USAGE})")),
        Some(m) => Ok(Command::HomeZ(m)),
    }
}

fn parse_probe(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "PROBE";
    const USAGE: &str =
        "PROBE [X=<mm>] [Y=<mm>] [METHOD=scan|tap]; its settings are the config's `probing`";
    let mut p = kiseki_machine::ProbeRequest::default();
    for (k, v) in kv(NAME, args, &[], USAGE)? {
        let key = k.to_ascii_uppercase();
        let twice = match key.as_str() {
            "X" | "Y" => {
                let slot = if key == "X" { &mut p.x } else { &mut p.y };
                let at = finite(&v, || format!("{NAME}: {key} must be in mm, got `{v}`"))?;
                slot.replace(at).is_some()
            }
            "METHOD" => p.method.replace(probe_method(NAME, &v)?).is_some(),
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        };
        if twice {
            return Err(format!("{NAME}: `{k}` given twice"));
        }
    }
    Ok(Command::Probe(p))
}

fn parse_quad_gantry_level(args: &[Arg]) -> Result<Command, String> {
    use kiseki_config::gantry_level::{MAX_CORRECTION, MAX_RETRIES};
    const NAME: &str = "QUAD_GANTRY_LEVEL";
    const USAGE: &str = "QUAD_GANTRY_LEVEL [TOLERANCE=<mm>] [RETRIES=<n>] [MAX_CORRECTION=<mm>] [TRAVEL_HEIGHT=<mm>] [METHOD=scan|tap]; its other settings are the config's `quad-gantry-level`";
    let mut p = kiseki_machine::GantryLevelParams::default();
    for (k, v) in kv(NAME, args, &[], USAGE)? {
        let key = k.to_ascii_uppercase();
        let length = |most: f64| {
            let bad = || format!("{NAME}: {key} must be above 0 and at most {most} mm, got `{v}`");
            let d = finite(&v, bad)?;
            if d > 0.0 && d <= most {
                Ok(d)
            } else {
                Err(bad())
            }
        };
        let twice = match key.as_str() {
            "METHOD" => p.method.replace(probe_method(NAME, &v)?).is_some(),
            "TOLERANCE" => p.tolerance.replace(length(1.0)?).is_some(),
            "MAX_CORRECTION" => p.max_correction.replace(length(MAX_CORRECTION)?).is_some(),
            "TRAVEL_HEIGHT" => p.travel_height.replace(length(100.0)?).is_some(),
            "RETRIES" => {
                let n = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAX_RETRIES).contains(n))
                    .ok_or_else(|| {
                        format!(
                            "{NAME}: RETRIES must be a whole number 1..{MAX_RETRIES}, got `{v}`"
                        )
                    })?;
                p.retries.replace(n).is_some()
            }
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        };
        if twice {
            return Err(format!("{NAME}: `{k}` given twice"));
        }
    }
    Ok(Command::QuadGantryLevel(p))
}

/// One line of quad gantry level progress.
pub fn format_gantry_level_event(ev: &kiseki_machine::GantryLevelEvent) -> String {
    match ev {
        kiseki_machine::GantryLevelEvent::Probed {
            round,
            points,
            spread,
        } => format!(
            "quad-gantry-level: probe pass {round} ({} probe): {} -> spread {spread:.4} mm",
            points.first().map_or("no", |p| p.kind.as_str()),
            points
                .iter()
                .map(|p| format!("X{:.1} Y{:.1} z={:.4}", p.probe.0, p.probe.1, p.z))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        kiseki_machine::GantryLevelEvent::Corrected {
            round,
            scale,
            limit,
            corrections,
        } => format!(
            "quad-gantry-level: correction {round}{}: {}",
            limit.map_or_else(String::new, |l| {
                use kiseki_machine::CorrectionLimit as L;
                let why = match l {
                    L::MaxCorrection => "more than max-correction",
                    L::NozzleClear => "smaller, to keep the nozzle clear",
                    L::CoilRange => "smaller, to keep the coil in its range",
                };
                format!(" ({:.0} % of the need, {why})", scale * 100.0)
            }),
            corner_moves(corrections)
        ),
    }
}

/// The summary line of a quad gantry level run.
pub fn format_gantry_level_report(r: &kiseki_machine::GantryLevelReport) -> String {
    format!(
        "quad-gantry-level: done after {} correction(s), spread {:.4} mm; total {}; Z homed again",
        r.rounds,
        r.spreads.last().copied().unwrap_or(0.0),
        corner_moves(&r.total)
    )
}

fn corner_moves(v: &[(&'static str, String, f64)]) -> String {
    v.iter()
        .map(|(corner, name, d)| format!("{corner} ({name}) {d:+.4} mm"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line of Z tilt progress.
pub fn format_ztilt_event(ev: &kiseki_machine::ZTiltEvent) -> String {
    match ev {
        kiseki_machine::ZTiltEvent::Probed {
            round,
            coarse_step,
            points,
            spread,
        } => format!(
            "z-tilt: probe pass {} ({} probe): {} -> spread {spread:.4} mm",
            match coarse_step {
                Some(n) => format!("after coarse step {n}"),
                None => round.to_string(),
            },
            points.first().map_or("no", |p| p.kind.as_str()),
            points
                .iter()
                .map(|p| format!("X{:.1} Y{:.1} z={:.4}", p.probe.0, p.probe.1, p.z))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        kiseki_machine::ZTiltEvent::Corrected { round, corrections } => format!(
            "z-tilt: round {round} corrections: {}",
            corrections
                .iter()
                .map(|(n, d)| format!("{n} {d:+.4} mm"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        kiseki_machine::ZTiltEvent::CoarseCorrected {
            step,
            alpha,
            corrections,
        } => format!(
            "z-tilt: coarse step {step} ({:.0} % of the need, more than max-correction): {}",
            alpha * 100.0,
            corrections
                .iter()
                .map(|(n, d)| format!("{n} {d:+.4} mm"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        kiseki_machine::ZTiltEvent::CoarseChecked {
            step,
            residual,
            limit,
        } => {
            if residual > limit {
                format!(
                    "z-tilt: coarse step {step} check FAILED: the bed moved unlike the pivots' prediction, off by {residual:.4} mm (limit {limit:.4} mm)"
                )
            } else {
                format!(
                    "z-tilt: coarse step {step} check: the bed moved as the pivots predict within {residual:.4} mm (limit {limit:.4} mm)"
                )
            }
        }
        kiseki_machine::ZTiltEvent::CoarseHandover {
            steps,
            rehome_correction,
        } => format!(
            "z-tilt: within max-correction after {steps} coarse step(s); Z homed again (reference corrected by {rehome_correction:+.4} mm); normal rounds from pass 0"
        ),
    }
}

/// The answer to clearing the mesh. The Z motors stay where they are
/// (moving them could lower the nozzle onto a high spot), so where the
/// compensation was not zero the logical Z changes to the motor Z:
/// `before` (the readout just before) says by how much.
pub fn format_mesh_clear(had: bool, before: Option<kiseki_machine::MeshReadout>) -> String {
    if !had {
        return "bed-mesh: there was none".into();
    }
    match before {
        Some(r) if (r.motor_z - r.logical_z).abs() > 1e-6 => format!(
            "bed-mesh: cleared; logical Z is now {:.4} (was {:.4} with the mesh)",
            r.motor_z, r.logical_z
        ),
        _ => "bed-mesh: cleared".into(),
    }
}

/// Both Z frames where the toolhead stands and the bed mesh value there
/// (`Machine::mesh_readout`): for checking a mesh on the printer.
pub fn format_mesh_readout(r: &kiseki_machine::MeshReadout) -> String {
    format!(
        "bed mesh at X{:.3} Y{:.3}: logical Z{:.4}, motor Z{:.4}, motor - logical {:+.4} = mesh {:+.4} x fade {:.3}",
        r.x,
        r.y,
        r.logical_z,
        r.motor_z,
        r.motor_z - r.logical_z,
        r.mesh,
        r.fade
    )
}

/// The answer of `PROBE`.
pub fn format_probe(p: &kiseki_machine::PointProbe) -> String {
    format!(
        "probe: bed at X{:.3} Y{:.3}: z={:+.4} mm, spread {:.4} mm ({} samples, {} probe, nozzle at X{:.3} Y{:.3})",
        p.probe.0,
        p.probe.1,
        p.z,
        p.spread,
        p.samples.len(),
        p.kind,
        p.nozzle.0,
        p.nozzle.1
    )
}

/// Most points of a mesh whose measuring prints a line for each and the
/// heights. This text is kept with a job's report and sent whole, so it
/// must not grow with the grid; the points of a larger mesh are progress
/// lines only, its heights in `mesh.get`.
pub const MESH_POINTS_PRINTED: usize = 400;

/// What measuring `mesh` prints of it: the heights with their statistics,
/// or above [`MESH_POINTS_PRINTED`] points the statistics alone.
pub fn format_mesh_result(mesh: &kiseki_machine::BedMesh) -> String {
    let dump = mesh.dump();
    if mesh.z.len() <= MESH_POINTS_PRINTED {
        return dump.trim_end().to_string();
    }
    let stats = dump.lines().next().unwrap_or_default();
    format!("{stats}\nbed-mesh: `ks mesh` shows the heights")
}

/// One line of bed mesh progress.
pub fn format_mesh_event(ev: &kiseki_machine::MeshEvent) -> String {
    match ev {
        kiseki_machine::MeshEvent::Point {
            n,
            total,
            bed,
            z,
            spread,
        } => format!(
            "bed-mesh: point {n}/{total} X{:.1} Y{:.1}: z={z:+.4} (samples spread {spread:.4})",
            bed.0, bed.1
        ),
        kiseki_machine::MeshEvent::Reference { bed, z, spread } => format!(
            "bed-mesh: zero reading at the homing point X{:.1} Y{:.1}: z={z:+.4} (samples spread {spread:.4})",
            bed.0, bed.1
        ),
    }
}

/// The summary line of a Z tilt run.
pub fn format_ztilt_report(r: &kiseki_machine::ZTiltReport) -> String {
    format!(
        "z-tilt: done after {}{} round(s), spread {:.4} mm; total {}; {}",
        if r.coarse_steps > 0 {
            format!("{} coarse step(s) and ", r.coarse_steps)
        } else {
            String::new()
        },
        r.rounds,
        r.spreads.last().copied().unwrap_or(0.0),
        r.total
            .iter()
            .map(|(n, d)| format!("{n} {d:+.4} mm"))
            .collect::<Vec<_>>()
            .join(", "),
        if r.rehome.is_some() {
            "Z homed again"
        } else {
            "already level, nothing moved"
        }
    )
}

/// Commands that can never affect motion, temperature or safety: skipped
/// (with one note per name) under the default policy. Progress and display
/// text, print timers, beeps, firmware and line-number housekeeping. Never
/// on it: heater, fan, limit and motion commands
/// (M104/M109/M140/M190/M106/M107, M201-M205, G2/G3, M600, ...), or
/// `M486` (object cancelling). User decision 2026-11-27; the
/// `EXCLUDE_OBJECT_*` labels left the list when they became built-ins
/// (exclude object, user decision 2026-12-06).
pub const HARMLESS: &[&str] = &[
    "M73",
    "M117",
    "M118",
    "M300",
    "M75",
    "M77",
    "M31",
    "M115",
    "M110",
    "SET_PRINT_STATS_INFO",
];

/// What to do with a command this layer does not know.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UnknownPolicy {
    /// Skip the built-in [`HARMLESS`] commands with a note; any other
    /// unknown command stops the job with an error (default, user decision
    /// 2026-11-27).
    #[default]
    Harmless,
    /// Every unknown command is an error.
    Error,
    /// Skip every unknown command with a warning. UNSAFE for real printing:
    /// it would also skip heating and waiting commands (M104, M109, ...).
    /// For slicer files on the simulator.
    Warn,
    /// [`HARMLESS`] plus the listed commands are skipped; any other is an
    /// error.
    Ignore(Vec<String>),
}

impl UnknownPolicy {
    /// Parse `harmless`, `error`, `warn`, or `ignore=M104,M140,...`.
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "harmless" => Ok(Self::Harmless),
            "error" => Ok(Self::Error),
            "warn" => Ok(Self::Warn),
            _ => match s.strip_prefix("ignore=") {
                Some(l) => Ok(Self::Ignore(
                    l.split(',')
                        .filter(|x| !x.is_empty())
                        .map(|x| x.trim().to_ascii_uppercase())
                        .collect(),
                )),
                None => Err(format!(
                    "unknown-command policy `{s}`: harmless (default), error, warn (unsafe on a real printer) or ignore=M104,M140,..."
                )),
            },
        }
    }
}

/// The machine's fault reason after an `M112`.
pub const ESTOP_REASON: &str = "emergency stop (M112)";

/// A G-code problem.
#[derive(Debug, thiserror::Error)]
pub enum GcodeError {
    /// The line does not parse.
    #[error("line {line}: {msg}")]
    Parse {
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        msg: String,
    },
    /// The machine refused or failed.
    #[error("line {line}: {source}")]
    Machine {
        /// 1-based line number.
        line: usize,
        /// Error.
        source: MachineError,
    },
    /// A macro failed: where (macro, file and line, the levels that
    /// called it) and why; the machine's error when a line of it failed
    /// in the machine.
    #[error("line {line}: {msg}")]
    Macro {
        /// 1-based line number of the call.
        line: usize,
        /// Where and what.
        msg: String,
        /// The machine's error, if a line failed there.
        source: Option<Box<MachineError>>,
    },
    /// Reading the input failed.
    #[error("read: {0}")]
    Io(#[from] std::io::Error),
}

/// `v` as a finite f64, or the message `what` builds.
fn finite(v: &str, what: impl FnOnce() -> String) -> Result<f64, String> {
    v.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .ok_or_else(what)
}

fn num(letter: char, v: &str) -> Result<f64, String> {
    finite(v, || format!("{letter} needs a number, found `{v}`"))
}

/// A tool number (`T<n>`, `M104 T<n>`): digits only (no sign).
fn tool_number(cmd: &str, v: &str) -> Result<u32, String> {
    v.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| v.parse::<u32>().ok())
        .flatten()
        .ok_or_else(|| format!("{cmd}: T is a tool number (0, 1, ...), found `{v}`"))
}

/// An extended command's arguments as `(KEY, value text)` pairs, keys as
/// written. Every argument is `KEY=VALUE` (a bare word is an error, with
/// `usage` when given). A quoted value is a string: only the keys in
/// `text` (names, in upper case) take one; a quoted value for any other
/// key (a number) is an error.
pub(crate) fn kv(
    name: &str,
    args: &[Arg],
    text: &[&str],
    usage: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::with_capacity(args.len());
    for a in args {
        let Some(k) = &a.key else {
            let w = a.value.text();
            return Err(if usage.is_empty() {
                format!("{name}: `{w}` is not KEY=VALUE")
            } else {
                format!("{name}: `{w}` is not KEY=VALUE ({usage})")
            });
        };
        let ku = k.to_ascii_uppercase();
        if let ArgValue::Quoted(v) = &a.value
            && !text.contains(&ku.as_str())
        {
            let msg = kiseki_config::macros::quoted_not_text(
                &ku,
                kiseki_config::macros::Type::Number,
                Some(v),
            );
            return Err(format!("{name}: {msg}"));
        }
        out.push((k.clone(), a.value.text()));
    }
    Ok(out)
}

/// `SET_PRESSURE_ADVANCE` / `SET_INPUT_SHAPER`: `KEY=VALUE` parameters.
fn extended(name: &str, args: &[Arg]) -> Result<Command, String> {
    let mut advance = None;
    let mut smooth_time = None;
    let mut axis = None;
    let mut kind = None;
    let mut frequency = None;
    let mut damping = None;
    let pa = name == "SET_PRESSURE_ADVANCE";
    for (k, v) in kv(name, args, &["AXIS", "TYPE"], "")? {
        let (k, v) = (k.as_str(), v.as_str());
        let key = k.to_ascii_uppercase();
        let number = || -> Result<f64, String> {
            finite(v, || format!("{name}: {key} needs a number, found `{v}`"))
        };
        match (pa, key.as_str()) {
            (true, "ADVANCE") => advance = Some(number()?),
            (true, "SMOOTH_TIME") => smooth_time = Some(number()?),
            (false, "AXIS") => {
                axis = Some(match v.to_ascii_uppercase().as_str() {
                    "X" => Axis::X,
                    "Y" => Axis::Y,
                    _ => return Err(format!("{name}: AXIS is X or Y, not `{v}`")),
                })
            }
            (false, "TYPE") => {
                kind = Some(if v.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(kiseki_config::ShaperKind::from_name(v).ok_or_else(|| {
                        format!("{name}: TYPE is zv, mzv, zvd or none, not `{v}`")
                    })?)
                })
            }
            (false, "FREQUENCY") => frequency = Some(number()?),
            (false, "DAMPING") => damping = Some(number()?),
            (true, _) => {
                return Err(format!(
                    "{name}: unknown parameter `{k}` (ADVANCE, SMOOTH_TIME)"
                ));
            }
            (false, _) => {
                return Err(format!(
                    "{name}: unknown parameter `{k}` (AXIS, TYPE, FREQUENCY, DAMPING)"
                ));
            }
        }
    }
    Ok(if pa {
        Command::PressureAdvance {
            advance,
            smooth_time,
        }
    } else {
        Command::InputShaper {
            axis,
            kind,
            frequency,
            damping,
        }
    })
}

/// `SET_VELOCITY_LIMIT [VELOCITY=] [ACCEL=] [SQUARE_CORNER_VELOCITY=]
/// [MINIMUM_CRUISE_RATIO=] [ACCEL_TO_DECEL=]`: keys in any case and
/// order; velocity and accel positive, the square-corner velocity not
/// negative; the last two are checked as numbers and ignored.
fn parse_velocity_limit(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "SET_VELOCITY_LIMIT";
    let (mut velocity, mut accel, mut scv) = (None, None, None);
    let mut ignored: Vec<String> = Vec::new();
    for (k, v) in &kv(NAME, args, &[], "")? {
        let key = k.to_ascii_uppercase();
        let n = finite(v, || format!("{NAME}: {key} needs a number, found `{v}`"))?;
        let positive = |zero: bool| -> Result<f64, String> {
            if n > 0.0 || (zero && n == 0.0) {
                Ok(n)
            } else if zero {
                Err(format!("{NAME}: {key} must not be negative, found `{v}`"))
            } else {
                Err(format!("{NAME}: {key} must be positive, found `{v}`"))
            }
        };
        match key.as_str() {
            "VELOCITY" => velocity = Some(positive(false)?),
            "ACCEL" => accel = Some(positive(false)?),
            "SQUARE_CORNER_VELOCITY" => scv = Some(positive(true)?),
            "MINIMUM_CRUISE_RATIO" | "ACCEL_TO_DECEL" => {
                positive(true)?;
                if !ignored.contains(&key) {
                    ignored.push(key);
                }
            }
            _ => {
                return Err(format!(
                    "{NAME}: unknown parameter `{k}` (VELOCITY, ACCEL, SQUARE_CORNER_VELOCITY, \
                     MINIMUM_CRUISE_RATIO, ACCEL_TO_DECEL)"
                ));
            }
        }
    }
    Ok(Command::VelocityLimit {
        velocity,
        accel,
        square_corner_velocity: scv,
        ignored,
    })
}

/// What `SET_VELOCITY_LIMIT` reports: the toolhead limits for later moves.
pub fn format_velocity_limit(l: &kiseki_machine::ToolheadLimits) -> String {
    format!(
        "toolhead limits: velocity {} mm/s, accel {} mm/s^2, square corner velocity {} mm/s",
        l.velocity, l.accel, l.square_corner_velocity
    )
}

/// What `SET_PRESSURE_ADVANCE` and `SET_INPUT_SHAPER` report.
pub fn format_shaping(m: &Machine) -> String {
    let s = m.shaping();
    let sh = |a: &str, s: Option<kiseki_config::ShaperConfig>| match s {
        Some(s) => format!(
            "{a}: {} {} Hz damping {}",
            s.kind.name(),
            s.frequency,
            s.damping
        ),
        None => format!("{a}: none"),
    };
    // Pressure advance is the active toolhead's.
    let of = m
        .active_toolhead()
        .filter(|t| t.extruder.is_some())
        .map_or(String::new(), |t| format!(" of toolhead `{}`", t.name));
    format!(
        "pressure advance {} s (smooth time {} s){of}; input shaper {}, {}",
        s.advance,
        s.smooth_time,
        sh("X", s.x),
        sh("Y", s.y)
    )
}

/// The toolheads G-code can select, for messages: `configured: T0
/// (toolhead `t0`); ...`, or that there are none.
fn tools_text(m: &Machine) -> String {
    let cfg = m.config();
    if cfg.toolheads.is_empty() {
        return "the config has no toolhead".into();
    }
    let l: Vec<String> = cfg
        .toolheads
        .iter()
        .map(|t| format!("T{} (toolhead `{}`)", t.tool, t.name))
        .collect();
    format!(
        "configured: {}; a toolhead's number is its `tool=`",
        l.join(", ")
    )
}

/// The toolhead with tool number `tool`, or the refusal naming the tools
/// that exist (`T<n>`, `M104 T<n>`; user decision 2026-12-19).
fn toolhead_of(m: &Machine, tool: u32) -> Result<kiseki_config::ToolheadConfig, MachineError> {
    let cfg = m.config();
    cfg.toolhead_of_tool(tool).cloned().ok_or_else(|| {
        MachineError::Refused(format!("tool {tool} is not configured ({})", tools_text(m)))
    })
}

/// `T<n>`: select tool `n`. With one toolhead (tool changing is not
/// built) only the active tool can be named: accepted, nothing moves.
fn select_tool(m: &Machine, tool: u32) -> Result<(), MachineError> {
    let t = toolhead_of(m, tool)?;
    match m.active_toolhead() {
        Some(a) if a.tool == t.tool => Ok(()),
        a => Err(MachineError::Refused(format!(
            "T{tool}: tool changing is not built{}",
            a.map_or(String::new(), |a| format!("; T{} is active", a.tool))
        ))),
    }
}

/// `SET_LED [LED=<name>] BRIGHTNESS=<0..1>` for an `led`, or
/// `SET_LED [LED=<name>] [INDEX=<n>|RANGE=<a>-<b>] [RED=] [GREEN=] [BLUE=] [WHITE=]`
/// for a `neopixel` (LEDs counted from 1, colours 0..1, a colour not
/// given is 0); keys in any case and order.
fn parse_set_led(args: &[Arg]) -> Result<Command, String> {
    const USAGE: &str = "SET_LED [LED=<name>] BRIGHTNESS=<0..1>, or SET_LED [LED=<name>] [INDEX=<n>|RANGE=<a>-<b>] RED=<0..1> GREEN=<0..1> BLUE=<0..1> [WHITE=<0..1>]";
    let (mut name, mut brightness) = (None, None);
    let mut rgbw: [Option<f64>; 4] = [None; 4];
    let mut range: Option<kiseki_machine::PixelRange> = None;
    let unit = |k: &str, v: &str| -> Result<f64, String> {
        v.parse::<f64>()
            .ok()
            .filter(|b| (0.0..=1.0).contains(b))
            .ok_or_else(|| format!("SET_LED: {k} must be 0..1, got `{v}`"))
    };
    // `v`: the number's text, `whole`: the value it came from (`RANGE=1-`).
    let led_no = |k: &str, v: &str, whole: &str| -> Result<u16, String> {
        let n: u64 = v.parse().map_err(|_| {
            format!(
                "SET_LED: {k} is a whole number from 1 (RANGE: `<first>-<last>`), got `{whole}`"
            )
        })?;
        if n < 1 {
            return Err(format!("SET_LED: {k} counts LEDs from 1, got `{whole}`"));
        }
        u16::try_from(n - 1).map_err(|_| {
            format!(
                "SET_LED: {k} `{whole}` is beyond the chain (at most {} LEDs)",
                u16::MAX
            )
        })
    };
    for (k, v) in &kv("SET_LED", args, &["LED"], USAGE)? {
        let tok = format!("{k}={v}");
        let ku = k.to_ascii_uppercase();
        let ch = ["RED", "GREEN", "BLUE", "WHITE"]
            .iter()
            .position(|c| *c == ku);
        match (ku.as_str(), ch) {
            ("LED", _) if name.is_none() && !v.is_empty() => name = Some(v.to_string()),
            ("BRIGHTNESS", _) if brightness.is_none() => brightness = Some(unit(&ku, v)?),
            (_, Some(c)) if rgbw[c].is_none() => rgbw[c] = Some(unit(&ku, v)?),
            ("INDEX", _) if range.is_none() => {
                let i = led_no(&ku, v, v)?;
                range = Some(kiseki_machine::PixelRange::Span(i, i));
            }
            ("RANGE", _) if range.is_none() => {
                let (a, b) = v
                    .split_once('-')
                    .ok_or_else(|| format!("SET_LED: RANGE is <first>-<last>, got `{v}`"))?;
                let (a, b) = (led_no(&ku, a, v)?, led_no(&ku, b, v)?);
                if a > b {
                    return Err(format!("SET_LED: RANGE `{v}` runs backwards"));
                }
                range = Some(kiseki_machine::PixelRange::Span(a, b));
            }
            _ => return Err(format!("SET_LED: unexpected `{tok}` ({USAGE})")),
        }
    }
    let colour = rgbw.iter().any(Option::is_some) || range.is_some();
    match (brightness, colour) {
        (Some(_), true) => Err(format!(
            "SET_LED: BRIGHTNESS is for an `led`, RED/GREEN/BLUE/WHITE/INDEX/RANGE for a `neopixel`; not both ({USAGE})"
        )),
        (Some(brightness), false) => Ok(Command::Led { name, brightness }),
        (None, true) => Ok(Command::Pixels {
            name,
            range: range.unwrap_or(kiseki_machine::PixelRange::All),
            rgbw: rgbw.map(|v| v.unwrap_or(0.0)),
        }),
        (None, false) => Err(format!("SET_LED: BRIGHTNESS or a colour missing ({USAGE})")),
    }
}

/// `FORCE_MOVE [X=<mm>] [Y=<mm>] [Z=<mm>] [SPEED=<mm/s>]`: keys in any
/// case and order, each at most once, at least one distance; `SPEED`
/// must be finite and above 0.
/// `SET_FAN_SPEED FAN=<name> SPEED=<0..1>`.
fn parse_set_fan(args: &[Arg]) -> Result<Command, String> {
    const USAGE: &str = "SET_FAN_SPEED FAN=<name> SPEED=<0..1>";
    let (mut name, mut duty) = (None, None);
    for (k, v) in &kv("SET_FAN_SPEED", args, &["FAN"], USAGE)? {
        let tok = format!("{k}={v}");
        match k.to_ascii_uppercase().as_str() {
            "FAN" if name.is_none() && !v.is_empty() => name = Some(v.to_string()),
            "SPEED" if duty.is_none() => {
                duty = Some(
                    v.parse::<f64>()
                        .ok()
                        .filter(|d| (0.0..=1.0).contains(d))
                        .ok_or_else(|| format!("SET_FAN_SPEED: SPEED must be 0..1, got `{v}`"))?,
                );
            }
            "FAN" | "SPEED" => return Err(format!("SET_FAN_SPEED: `{k}` given twice or empty")),
            _ => return Err(format!("SET_FAN_SPEED: unexpected `{tok}` ({USAGE})")),
        }
    }
    match (name, duty) {
        (Some(name), Some(duty)) => Ok(Command::NamedFan { name, duty }),
        _ => Err(format!(
            "SET_FAN_SPEED: FAN and SPEED are both needed ({USAGE})"
        )),
    }
}

/// A value of the heater commands' parameters.
enum HeaterArg {
    /// A name (`HEATER=`, `SENSOR=`): bare, quoted or a typed string.
    Name(String),
    /// A finite number: unquoted text or a typed number.
    Num(f64),
}

/// The `KEY=VALUE` parameters of `SET_HEATER_TEMPERATURE` and
/// `TEMPERATURE_WAIT` as `(KEY upper case, value)`: keys in any case, each
/// at most once (in any case), none empty, no bare words, no other keys.
/// `names` take a nonempty string, kept exactly; `numbers` an unquoted
/// finite number (a quoted value, a typed string or boolean, NaN or
/// infinity are errors, never coerced).
fn heater_params(
    cmd: &str,
    args: &[Arg],
    names: &[&str],
    numbers: &[&str],
    usage: &str,
) -> Result<Vec<(String, HeaterArg)>, String> {
    use kiseki_config::macros::Value;
    let mut out: Vec<(String, HeaterArg)> = Vec::with_capacity(args.len());
    for a in args {
        let Some(k) = &a.key else {
            return Err(format!(
                "{cmd}: `{}` is not KEY=VALUE ({usage})",
                a.value.text()
            ));
        };
        let ku = k.to_ascii_uppercase();
        if out.iter().any(|(o, _)| *o == ku) {
            return Err(format!("{cmd}: {ku} given twice"));
        }
        let empty = || format!("{cmd}: {ku} is empty ({usage})");
        let v = if names.contains(&ku.as_str()) {
            let s = match &a.value {
                ArgValue::Text(s)
                | ArgValue::Word(s)
                | ArgValue::Quoted(s)
                | ArgValue::Typed(Value::Str(s)) => s.clone(),
                ArgValue::Typed(v) => {
                    return Err(format!(
                        "{cmd}: {ku} is a name, got the {} `{}`",
                        v.ty().name(),
                        v.render()
                    ));
                }
            };
            if s.is_empty() {
                return Err(empty());
            }
            HeaterArg::Name(s)
        } else if numbers.contains(&ku.as_str()) {
            let finite = |x: f64, shown: &str| {
                if x.is_finite() {
                    Ok(x)
                } else {
                    Err(format!(
                        "{cmd}: {ku} must be a finite number in °C, got `{shown}`"
                    ))
                }
            };
            let x = match &a.value {
                ArgValue::Text(t) | ArgValue::Word(t) if t.is_empty() => return Err(empty()),
                ArgValue::Text(t) | ArgValue::Word(t) => match t.parse::<f64>() {
                    Ok(x) => finite(x, t)?,
                    Err(_) => {
                        return Err(format!(
                            "{cmd}: {ku} must be a finite number in °C, got `{t}`"
                        ));
                    }
                },
                ArgValue::Quoted(q) => {
                    let msg = kiseki_config::macros::quoted_not_text(
                        &ku,
                        kiseki_config::macros::Type::Number,
                        Some(q),
                    );
                    return Err(format!("{cmd}: {msg}"));
                }
                ArgValue::Typed(Value::Number(n)) => finite(n.to_f64(), &n.text())?,
                ArgValue::Typed(v) => {
                    return Err(format!(
                        "{cmd}: {ku} must be a number, got the {} `{}`",
                        v.ty().name(),
                        v.render()
                    ));
                }
            };
            HeaterArg::Num(x)
        } else {
            return Err(format!(
                "{cmd}: unexpected `{}` ({usage})",
                line::args_text(std::slice::from_ref(a))
            ));
        };
        out.push((ku, v));
    }
    Ok(out)
}

/// `SET_HEATER_TEMPERATURE HEATER=<name> TARGET=<°C>`: the target is
/// checked against the heater's `max-target` by the machine before it is
/// queued; here only that it is a finite number from 0.
fn parse_set_heater(args: &[Arg]) -> Result<Command, String> {
    const CMD: &str = "SET_HEATER_TEMPERATURE";
    const USAGE: &str = "SET_HEATER_TEMPERATURE HEATER=<name> TARGET=<°C>";
    let (mut name, mut target) = (None, None);
    for (k, v) in heater_params(CMD, args, &["HEATER"], &["TARGET"], USAGE)? {
        match v {
            HeaterArg::Name(n) => name = Some(n),
            HeaterArg::Num(t) if t < 0.0 => {
                return Err(format!("{CMD}: {k} must be 0 (off) or above, got {t} °C"));
            }
            HeaterArg::Num(t) => target = Some(t),
        }
    }
    match (name, target) {
        (Some(name), Some(target)) => Ok(Command::NamedHeater { name, target }),
        _ => Err(format!(
            "{CMD}: HEATER and TARGET are both needed ({USAGE})"
        )),
    }
}

/// `TEMPERATURE_WAIT SENSOR=<name>|HEATER=<name> [MINIMUM=<°C>] [MAXIMUM=<°C>]`.
fn parse_temperature_wait(args: &[Arg]) -> Result<Command, String> {
    const CMD: &str = "TEMPERATURE_WAIT";
    const USAGE: &str =
        "TEMPERATURE_WAIT SENSOR=<name>|HEATER=<name> [MINIMUM=<°C>] [MAXIMUM=<°C>]";
    let (mut source, mut both) = (None, false);
    let (mut minimum, mut maximum) = (None, None);
    for (k, v) in heater_params(
        CMD,
        args,
        &["SENSOR", "HEATER"],
        &["MINIMUM", "MAXIMUM"],
        USAGE,
    )? {
        match (k.as_str(), v) {
            (k, HeaterArg::Name(n)) => {
                both |= source.is_some();
                source = Some(if k == "SENSOR" {
                    TemperatureSource::Sensor(n)
                } else {
                    TemperatureSource::Heater(n)
                });
            }
            ("MINIMUM", HeaterArg::Num(x)) => minimum = Some(x),
            (_, HeaterArg::Num(x)) => maximum = Some(x),
        }
    }
    let source = match source {
        Some(s) if !both => s,
        _ => return Err(format!("{CMD}: supply exactly one of SENSOR or HEATER")),
    };
    let minimum = minimum.unwrap_or(0.0);
    if let Some(mx) = maximum
        && minimum > mx
    {
        return Err(format!(
            "{CMD}: MINIMUM {minimum} °C is above MAXIMUM {mx} °C"
        ));
    }
    Ok(Command::TemperatureWait {
        source,
        minimum,
        maximum,
    })
}

fn parse_stallguard_tune(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "STALLGUARD_TUNE";
    const USAGE: &str = "STALLGUARD_TUNE AXIS=<X|Y|Z> [DISTANCE=<mm>]";
    let (mut axis, mut distance) = (None, None);
    for (k, v) in kv(NAME, args, &["AXIS"], USAGE)? {
        match k.to_ascii_uppercase().as_str() {
            "AXIS" => {
                if axis.is_some() {
                    return Err(format!("{NAME}: `{k}` given twice"));
                }
                axis = Some(match v.to_ascii_uppercase().as_str() {
                    "X" => Axis::X,
                    "Y" => Axis::Y,
                    "Z" => Axis::Z,
                    _ => return Err(format!("{NAME}: AXIS is X, Y or Z, not `{v}`")),
                });
            }
            "DISTANCE" => {
                if distance.is_some() {
                    return Err(format!("{NAME}: `{k}` given twice"));
                }
                let bad =
                    || format!("{NAME}: DISTANCE must be a distance in mm other than 0, got `{v}`");
                let d = finite(&v, bad)?;
                if d == 0.0 {
                    return Err(bad());
                }
                distance = Some(d);
            }
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        }
    }
    let axis = axis.ok_or_else(|| format!("{NAME}: AXIS is required ({USAGE})"))?;
    Ok(Command::StallGuardTune { axis, distance })
}

/// `LOAD_CELL_READ`'s time without `SECONDS=`, s.
pub const LOAD_CELL_READ_DEFAULT_S: f64 = 10.0;

fn parse_load_cell_read(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "LOAD_CELL_READ";
    const USAGE: &str = "LOAD_CELL_READ [LOAD_CELL=<name>] [SECONDS=<s>]";
    let (mut load_cell, mut seconds) = (None, None);
    for (k, v) in kv(NAME, args, &["LOAD_CELL"], USAGE)? {
        match k.to_ascii_uppercase().as_str() {
            "LOAD_CELL" if load_cell.is_none() => load_cell = Some(v),
            "SECONDS" if seconds.is_none() => {
                let max = kiseki_machine::load_cell::MAX_READ_S;
                let bad =
                    || format!("{NAME}: SECONDS must be more than 0 and at most {max}, got `{v}`");
                let t = finite(&v, bad)?;
                if !(t > 0.0 && t <= max) {
                    return Err(bad());
                }
                seconds = Some(t);
            }
            "LOAD_CELL" | "SECONDS" => return Err(format!("{NAME}: `{k}` given twice")),
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        }
    }
    Ok(Command::LoadCellRead {
        load_cell,
        seconds: seconds.unwrap_or(LOAD_CELL_READ_DEFAULT_S),
    })
}

fn parse_load_cell_calibrate_delay(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "LOAD_CELL_CALIBRATE_DELAY";
    const USAGE: &str = "LOAD_CELL_CALIBRATE_DELAY [SAMPLES=<n>]";
    let max = kiseki_machine::CALIBRATE_DELAY_MAX_SAMPLES;
    let min = kiseki_machine::CALIBRATE_DELAY_MIN_SAMPLES;
    let mut samples = None;
    for (k, v) in kv(NAME, args, &[], USAGE)? {
        match k.to_ascii_uppercase().as_str() {
            "SAMPLES" if samples.is_none() => {
                let n: usize = v
                    .parse()
                    .ok()
                    .filter(|n| (min..=max).contains(n))
                    .ok_or_else(|| format!("{NAME}: SAMPLES must be {min} to {max}, got `{v}`"))?;
                samples = Some(n);
            }
            "SAMPLES" => return Err(format!("{NAME}: `{k}` given twice")),
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        }
    }
    Ok(Command::LoadCellCalibrateDelay {
        samples: samples.unwrap_or(kiseki_machine::CALIBRATE_DELAY_SAMPLES),
    })
}

/// The reply of `LOAD_CELL_CALIBRATE_DELAY`: the contacts at each speed,
/// the delay error and the delay saved.
pub fn format_load_cell_delay(r: &kiseki_machine::DelayCalibration) -> String {
    let line = |v: f64, c: &[f64], m: f64| {
        let max = c.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min = c.iter().copied().fold(f64::INFINITY, f64::min);
        format!(
            "at {v} mm/s: {} touches, mean contact Z {m:.4}, spread {:.4} mm",
            c.len(),
            max - min
        )
    };
    [
        format!("load cell `{}` sample delay:", r.name),
        line(r.speeds.0, &r.contacts.0, r.means.0),
        line(r.speeds.1, &r.contacts.1, r.means.1),
        format!(
            "delay error {:+.2} +- {:.2} ms ({:+.2} conversion periods): sample-delay {:.2} ms -> {:.2} ms, saved to {} and in force",
            r.error_s * 1e3,
            r.error_sd_s * 1e3,
            r.error_s / r.period_s,
            r.old_delay_s * 1e3,
            r.new_delay_s * 1e3,
            r.saved.display()
        ),
        "Z is no longer homed: its reference was set with the old delay; home Z again".into(),
    ]
    .join("\n")
}

/// The reply of `LOAD_CELL_READ`: one line each for the readings, the
/// interval of the good ones, the raw statistics, the drift and the failed
/// readings.
pub fn format_load_cell_read(r: &kiseki_machine::LoadCellReadReport) -> String {
    let s = &r.summary;
    let mut out = vec![format!(
        "load cell `{}`: {} readings in {:.1} s, {} SPS configured, {} failed, {} dropped",
        r.name,
        s.count,
        r.seconds,
        r.rate_sps,
        s.failed_total(),
        r.dropped
    )];
    out.push(match s.interval_s {
        Some((mean, lo, hi)) => format!(
            "interval of good readings: mean {:.3} ms, {:.1} readings/s, min {:.3} ms, max {:.3} ms",
            mean * 1e3,
            1.0 / mean,
            lo * 1e3,
            hi * 1e3
        ),
        None => "interval of good readings: fewer than two".into(),
    });
    match &s.raw {
        Some(raw) => {
            out.push(format!(
                "raw: mean {:.1}, std dev {:.1}, min {}, max {}, spread {} counts",
                raw.mean,
                raw.std_dev,
                raw.min,
                raw.max,
                i64::from(raw.max) - i64::from(raw.min)
            ));
            out.push(match raw.drift_per_min {
                Some(d) => format!("drift: {d:+.1} counts/min"),
                None => "drift: fewer than two good readings".into(),
            });
        }
        None => out.push("raw: no good reading".into()),
    }
    let kinds = [
        "no-data-ready",
        "dout-stuck-low",
        "saturated-high",
        "saturated-low",
        "stuck",
    ];
    out.push(format!(
        "failed: {}",
        kinds
            .iter()
            .zip(s.failed)
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    out.join("\n")
}

/// The reply of `STALLGUARD_TUNE`.
pub fn format_stall_tune(r: &kiseki_machine::StallTuneReport) -> String {
    let mut out = vec![format!(
        "stallguard-tune {}: stepper `{}` at {:.1} mm/s, moved {:.2} of {:.2} mm; the axis is unhomed",
        r.axis, r.stepper, r.speed, r.moved, r.distance
    )];
    match (r.min(), r.max(), r.mean()) {
        (Some(lo), Some(hi), Some(mean)) => out.push(format!(
            "SG_RESULT at speed: {} samples, min {lo}, max {hi}, mean {mean:.1} ({} more read below speed, not counted)",
            r.samples.len(),
            r.below_speed
        )),
        _ => out.push(format!(
            "SG_RESULT: no sample at speed ({} read below speed)",
            r.below_speed
        )),
    }
    if r.slow_reads > 0 {
        out.push(format!(
            "{} skipped: the driver bus answered slowly (a TSTEP read over 50 ms)",
            r.slow_reads
        ));
    }
    if r.stalled {
        out.push(format!(
            "DIAG fired after {:.2} mm and stopped the move: the axis reached an end, or threshold={} fires running free (lower it); the readings include the stall, so no suggestion. To run again with a lower threshold, place the carriage by hand away from the ends and pass a short explicit DISTANCE well inside the free travel: a low threshold may not stop the move at an end",
            r.moved.abs(),
            r.threshold
        ));
    }
    if !r.also_unhomed.is_empty() {
        let names: Vec<String> = r.also_unhomed.iter().map(|a| a.to_string()).collect();
        out.push(format!(
            "{} also unhomed: the motors of {} also drive it and ran into the end until the stop, so its position is no longer trusted; home it again",
            names.join(", "),
            r.axis
        ));
    }
    let now = format!(
        "threshold={} now: DIAG fires at SG_RESULT <= {}",
        r.threshold,
        2 * u16::from(r.threshold)
    );
    match (r.suggested(), r.limit(), r.min()) {
        (Some(s), Some(l), Some(lo)) => {
            let fits = if r.threshold <= l {
                "below the lowest reading"
            } else {
                "at or above the lowest reading: it would fire running free"
            };
            out.push(format!("{now} ({fits})"));
            out.push(format!(
                "suggested: threshold={s} (DIAG at SG_RESULT <= {}, half the lowest reading {lo}); keep it at most {l}, then check homing at 75 % to 150 % of the speed (TMC2209 datasheet Rev. 1.09 section 11.2)",
                2 * u16::from(s)
            ));
            out.push(
                "the readings are free running only if the carriage stayed clear of the ends: they are not valid if the motor ran into an end without DIAG stopping it (it grinds there and reads low), which this helper cannot tell".into(),
            );
        }
        _ if r.stalled => out.push(now),
        _ => {
            out.push(now);
            out.push("no suggestion: too few or too low readings at speed (a longer DISTANCE, a higher homing speed, or check the motor and the DIAG stepper)".into());
        }
    }
    out.join("\n")
}

/// `SET_TMC_FIELD STEPPER=<name> FIELD=<field> VALUE=<n>`: keys in any
/// case and order, each once; `FIELD` any case, one of
/// [`kiseki_machine::TmcField::ALL`]; `VALUE` a whole number in the
/// field's range.
fn parse_set_tmc_field(args: &[Arg]) -> Result<Command, String> {
    const NAME: &str = "SET_TMC_FIELD";
    const USAGE: &str = "SET_TMC_FIELD STEPPER=<name> FIELD=toff VALUE=<0..15>";
    use kiseki_machine::TmcField;
    let (mut stepper, mut field, mut value) = (None, None, None);
    for (k, v) in kv(NAME, args, &["STEPPER", "FIELD"], USAGE)? {
        let ku = k.to_ascii_uppercase();
        let given = match ku.as_str() {
            "STEPPER" => stepper.is_some(),
            "FIELD" => field.is_some(),
            "VALUE" => value.is_some(),
            _ => return Err(format!("{NAME}: unexpected `{k}={v}` ({USAGE})")),
        };
        if given {
            return Err(format!("{NAME}: `{k}` given twice"));
        }
        match ku.as_str() {
            "STEPPER" if !v.is_empty() => stepper = Some(v),
            "STEPPER" => return Err(format!("{NAME}: STEPPER is empty ({USAGE})")),
            "FIELD" => {
                field = Some(TmcField::parse(&v).ok_or_else(|| {
                    format!(
                        "{NAME}: FIELD `{v}` is not supported (supported: {})",
                        TmcField::names()
                    )
                })?);
            }
            _ => value = Some(v),
        }
    }
    let (Some(stepper), Some(field), Some(v)) = (stepper, field, value) else {
        return Err(format!(
            "{NAME}: STEPPER, FIELD and VALUE are required ({USAGE})"
        ));
    };
    let value = v
        .parse::<u32>()
        .ok()
        .filter(|x| *x <= field.max())
        .ok_or_else(|| {
            format!(
                "{NAME}: VALUE for {} must be a whole number 0..={}, got `{v}`",
                field.name(),
                field.max()
            )
        })?;
    Ok(Command::SetTmcField {
        stepper,
        field,
        value,
    })
}

/// The reply of `SET_TMC_FIELD`.
pub fn format_tmc_field(r: &kiseki_machine::TmcFieldSet) -> String {
    let axes = |a: &[Axis]| {
        a.iter()
            .map(|a| a.name().to_ascii_uppercase())
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let mut out = format!(
        "stepper `{}`: {} {} (was {})",
        r.stepper,
        r.field.name(),
        r.value,
        r.previous
    );
    if r.unpowered() && r.drives.is_empty() {
        out.push_str(&format!(
            "\nthe motor of stepper `{}` is now unpowered: its steps still run, but it does not turn; it moves no axis, so setting {} back to 1..15 unhomes nothing",
            r.stepper,
            r.field.name(),
        ));
    } else if r.unpowered() {
        out.push_str(&format!(
            "\nthe motor of stepper `{}` is now unpowered: its steps still run, but it does not turn, so the machine's position ({}) and levelling state are no longer valid; setting {} back to 1..15 unhomes {}: then home again and redo any levelling",
            r.stepper,
            axes(&r.drives),
            r.field.name(),
            axes(&r.drives),
        ));
    }
    if !r.unhomed.is_empty() {
        out.push_str(&format!(
            "\nthe motor is powered again: {} unhomed (home again)",
            axes(&r.unhomed)
        ));
    }
    out
}

fn parse_stepper_buzz(args: &[Arg]) -> Result<Command, String> {
    const USAGE: &str = "STEPPER_BUZZ STEPPER=<name>";
    match &kv("STEPPER_BUZZ", args, &["STEPPER"], USAGE)?[..] {
        [(k, v)] if k.eq_ignore_ascii_case("STEPPER") && !v.is_empty() => {
            Ok(Command::StepperBuzz(v.clone()))
        }
        _ => Err(format!(
            "STEPPER_BUZZ: one stepper and nothing else ({USAGE})"
        )),
    }
}

fn parse_force_move(args: &[Arg]) -> Result<Command, String> {
    const USAGE: &str = "FORCE_MOVE [X=<mm>] [Y=<mm>] [Z=<mm>] [SPEED=<mm/s>], or FORCE_MOVE STEPPER=<name> DISTANCE=<mm> [SPEED=<mm/s>]";
    let mut stepper: Option<String> = None;
    let mut distance: Option<f64> = None;
    let mut d: [Option<f64>; 3] = [None; 3];
    let mut speed: Option<f64> = None;
    for (k, v) in &kv("FORCE_MOVE", args, &["STEPPER"], USAGE)? {
        let tok = format!("{k}={v}");
        let i = match k.to_ascii_uppercase().as_str() {
            "X" => 0,
            "Y" => 1,
            "Z" => 2,
            "SPEED" => {
                if speed.is_some() {
                    return Err(format!("FORCE_MOVE: `{k}` given twice"));
                }
                let bad = || format!("FORCE_MOVE: SPEED must be a speed above 0 mm/s, got `{v}`");
                let s = finite(v, bad)?;
                if s <= 0.0 {
                    return Err(bad());
                }
                speed = Some(s);
                continue;
            }
            "STEPPER" => {
                if v.is_empty() {
                    return Err(format!("FORCE_MOVE: STEPPER is empty ({USAGE})"));
                }
                if stepper.replace(v.clone()).is_some() {
                    return Err(format!("FORCE_MOVE: `{k}` given twice"));
                }
                continue;
            }
            "DISTANCE" => {
                let x = finite(v, || {
                    format!("FORCE_MOVE: DISTANCE must be a distance in mm, got `{v}`")
                })?;
                if distance.replace(x).is_some() {
                    return Err(format!("FORCE_MOVE: `{k}` given twice"));
                }
                continue;
            }
            _ => return Err(format!("FORCE_MOVE: unexpected `{tok}` ({USAGE})")),
        };
        if d[i].is_some() {
            return Err(format!("FORCE_MOVE: `{k}` given twice"));
        }
        let x = finite(v, || {
            format!("FORCE_MOVE: {k} must be a distance in mm, got `{v}`")
        })?;
        d[i] = Some(x);
    }
    if stepper.is_some() || distance.is_some() {
        if d.iter().any(Option::is_some) {
            return Err(format!(
                "FORCE_MOVE: move an axis or one stepper, not both in one line ({USAGE})"
            ));
        }
        let (Some(stepper), Some(distance)) = (stepper, distance) else {
            return Err(format!(
                "FORCE_MOVE: STEPPER and DISTANCE go together ({USAGE})"
            ));
        };
        return Ok(Command::ForceMoveStepper {
            stepper,
            distance,
            speed,
        });
    }
    if d.iter().all(Option::is_none) {
        return Err(format!("FORCE_MOVE: no distance given ({USAGE})"));
    }
    Ok(Command::ForceMove(d, speed))
}

/// Which light a `SET_LED` form addresses: the BRIGHTNESS form an `led`,
/// the colour form a `neopixel` (docs/thermal.md "LEDs").
#[derive(Clone, Copy, PartialEq, Eq)]
enum LightKind {
    Led,
    Neopixel,
}

/// The light a `SET_LED` without `LED=` means: the only one *of the kind
/// the form addresses*, so adding a neopixel to a printer with one `led`
/// (or the other way round) leaves existing lines working.
fn only_light(m: &Machine, name: Option<String>, kind: LightKind) -> Result<String, MachineError> {
    if let Some(n) = name {
        return Ok(n);
    }
    let cfg = m.config();
    let (all, what, other): (Vec<&str>, &str, Vec<&str>) = match kind {
        LightKind::Led => (
            cfg.leds.iter().map(|l| l.name.as_str()).collect(),
            "led",
            cfg.neopixels.iter().map(|n| n.name.as_str()).collect(),
        ),
        LightKind::Neopixel => (
            cfg.neopixels.iter().map(|n| n.name.as_str()).collect(),
            "neopixel",
            cfg.leds.iter().map(|l| l.name.as_str()).collect(),
        ),
    };
    match all.as_slice() {
        [only] => Ok((*only).to_string()),
        [] => Err(MachineError::Refused(format!(
            "SET_LED: no {what} is configured{}",
            if other.is_empty() {
                String::new()
            } else {
                format!(
                    " (this form addresses {what}s; the other kind: {})",
                    other.join(", ")
                )
            }
        ))),
        _ => Err(MachineError::Refused(format!(
            "SET_LED: name the {what} with LED= ({what}s: {})",
            all.join(", ")
        ))),
    }
}

/// X, Y, Z, E and F words of a line.
type Words = ([Option<f64>; 3], Option<f64>, Option<f64>);

/// Parse one line; `Ok(None)` for an empty or comment-only line.
///
/// The line is read by `kiseki_config::macros::line::text_line` (line
/// number, comments, the command word and what it is). A built-in extended
/// command (`SET_FAN_SPEED FAN="part fan" SPEED=1`) is lexed into its arguments
/// and parsed by [`parse_call`]. A classic line is G-code words (a `"` is
/// an ordinary character). Any other word (`EXCLUDE_OBJECT_START
/// NAME="C:\x"`, `ECHO`) is [`Command::Unknown`].
pub fn parse_line(line: &str) -> Result<Option<Command>, String> {
    match line::text_line(line, &|_| None) {
        line::TextLine::Extended(name, Err(e)) if objects::MARKERS.contains(&name.as_str()) => {
            // Label metadata never stops a print (user decision 2026-12-06).
            Ok(Some(Command::Object(objects::ObjectCommand::Malformed(
                format!("note: {name} not read ({e}): skipped"),
            ))))
        }
        line::TextLine::Extended(name, args) => {
            let args = args.map_err(|e| format!("{name}: {e}"))?;
            parse_call(&name, &args).map(Some)
        }
        line::TextLine::Classic(text) => parse_classic(&text),
        line::TextLine::Word(n) | line::TextLine::Macro(n, _) => Ok(Some(Command::Unknown(n))),
    }
}

/// Parse a built-in extended command from its arguments (a console or
/// file line lexed, or a macro body line evaluated). Any other name is
/// [`Command::Unknown`].
pub fn parse_call(name: &str, args: &[Arg]) -> Result<Command, String> {
    let none = |cmd: Command, after: &str| -> Result<Command, String> {
        if args.is_empty() {
            Ok(cmd)
        } else {
            Err(format!(
                "{name}: takes no parameters (found `{}`){after}",
                line::args_text(args)
            ))
        }
    };
    match name {
        "BED_MESH_CALIBRATE" => parse_bed_mesh_calibrate(args),
        "PROBE" => parse_probe(args),
        "HOME_AXIS" => parse_home_axis(args),
        "BED_MESH_CLEAR" => none(
            Command::BedMeshClear,
            "; its settings are the config's `bed-mesh`",
        ),
        "Z_TILT_ADJUST" => parse_z_tilt_adjust(args),
        "QUAD_GANTRY_LEVEL" => parse_quad_gantry_level(args),
        "GET_GCODE_OFFSET" => none(Command::GetGcodeOffset, ""),
        "SET_LED" => parse_set_led(args),
        "SET_FAN_SPEED" => parse_set_fan(args),
        "SET_HEATER_TEMPERATURE" => parse_set_heater(args),
        "TEMPERATURE_WAIT" => parse_temperature_wait(args),
        "TURN_OFF_HEATERS" => none(Command::TurnOffHeaters, ""),
        "SET_GCODE_OFFSET" => {
            let (change, move_now) = offset::parse_set_gcode_offset(args)?;
            Ok(Command::SetGcodeOffset { change, move_now })
        }
        "FORCE_MOVE" => parse_force_move(args),
        "STEPPER_BUZZ" => parse_stepper_buzz(args),
        "SET_TMC_FIELD" => parse_set_tmc_field(args),
        "STALLGUARD_TUNE" => parse_stallguard_tune(args),
        "LOAD_CELL_READ" => parse_load_cell_read(args),
        "LOAD_CELL_CALIBRATE_DELAY" => parse_load_cell_calibrate_delay(args),
        "SET_VELOCITY_LIMIT" => parse_velocity_limit(args),
        "SET_PRESSURE_ADVANCE" | "SET_INPUT_SHAPER" => extended(name, args),
        "EXCLUDE_OBJECT_DEFINE"
        | "EXCLUDE_OBJECT_START"
        | "EXCLUDE_OBJECT_END"
        | "EXCLUDE_OBJECT" => objects::parse(name, args).map(Command::Object),
        _ => Ok(Command::Unknown(name.to_string())),
    }
}

/// A classic line from its command word on, comments removed.
fn parse_classic(body: &str) -> Result<Option<Command>, String> {
    let Some(first) = body.split_whitespace().next() else {
        return Ok(None);
    };
    const KNOWN: &[&str] = kiseki_config::macros::BUILTIN_COMMANDS;
    let (cname, after) =
        line::classic_name(body).unwrap_or_else(|| (first.to_ascii_uppercase(), ""));
    if let Some(n) = cname.strip_prefix('T')
        && n.trim_start_matches('+')
            .starts_with(|c: char| c.is_ascii_digit())
    {
        // `T<n>`: a tool number (no sign) and nothing else.
        let tool = tool_number(&cname, n)?;
        let w = line::classic_words(body)?;
        if let Some((l, _)) = w.get(1) {
            return Err(format!("{cname}: unsupported word `{l}`"));
        }
        return Ok(Some(Command::SelectTool(tool)));
    }
    if !KNOWN.contains(&cname.as_str()) {
        return Ok(Some(Command::Unknown(cname)));
    }
    if cname == "M112" {
        // Whatever else the line says, readable or not: it stops.
        return Ok(Some(Command::EmergencyStop));
    }
    if cname == "G29" {
        // The settings live in the config; no parameters (yet).
        let args = after.trim();
        if !args.is_empty() {
            return Err(format!(
                "G29: takes no parameters (found `{args}`); its settings are the config's `bed-mesh` (a region: BED_MESH_CALIBRATE MESH_MIN= MESH_MAX= or ADAPTIVE=1)"
            ));
        }
        return Ok(Some(Command::BedMeshCalibrate {
            area: MeshRequest::Full,
            method: None,
        }));
    }
    let w = line::classic_words(body)?;
    let rest = &w[1..];
    let cmd = cname;
    let only = |allowed: &str| -> Result<(), String> {
        for (l, _) in rest {
            if !allowed.contains(*l) {
                return Err(format!("{cmd}: unsupported word `{l}`"));
            }
        }
        Ok(())
    };
    let axes4 = |rest: &[(char, String)]| -> Result<Words, String> {
        let mut xyz = [None; 3];
        let (mut e, mut f) = (None, None);
        for (l, v) in rest {
            let v = num(*l, v)?;
            match l {
                'X' => xyz[0] = Some(v),
                'Y' => xyz[1] = Some(v),
                'Z' => xyz[2] = Some(v),
                'E' => e = Some(v),
                _ => f = Some(v),
            }
        }
        Ok((xyz, e, f))
    };
    let r = match cmd.as_str() {
        "G0" | "G1" => {
            only("XYZEF")?;
            let (xyz, e, feed) = axes4(rest)?;
            if let Some(v) = feed
                && v <= 0.0
            {
                return Err(format!("F must be positive, not {v}"));
            }
            Command::Move { xyz, e, feed }
        }
        "G2" | "G3" => {
            only("XYZEFIJRP")?;
            let mut ij: [Option<f64>; 2] = [None; 2];
            let mut r = None;
            let mut axes = Vec::new();
            for (l, v) in rest {
                match l {
                    'I' => ij[0] = Some(num(*l, v)?),
                    'J' => ij[1] = Some(num(*l, v)?),
                    'R' => r = Some(num(*l, v)?),
                    // The number of turns. One is the arc itself, and
                    // OrcaSlicer writes it on every spiral lift
                    // (`G3 Z.6 I1.2 J0 P1`); more are another path.
                    'P' => {
                        let turns = num(*l, v)?;
                        if turns != 1.0 {
                            return Err(format!("{cmd}: only one turn (P1), not P{turns}"));
                        }
                    }
                    _ => axes.push((*l, v.clone())),
                }
            }
            let (xyz, e, feed) = axes4(&axes)?;
            if let Some(v) = feed
                && v <= 0.0
            {
                return Err(format!("F must be positive, not {v}"));
            }
            let centre = match (r, ij) {
                (Some(_), [Some(_), _] | [_, Some(_)]) => {
                    return Err(format!(
                        "{cmd}: give the centre as I/J or the radius as R, not both"
                    ));
                }
                (Some(0.0), _) => return Err(format!("{cmd}: R0 is a zero radius")),
                (Some(r), _) => arc::Centre::Radius(r),
                (None, [None, None]) => {
                    return Err(format!(
                        "{cmd}: needs the centre (I/J, relative to the start) or the radius (R)"
                    ));
                }
                (None, [i, j]) => arc::Centre::Offset(i.unwrap_or(0.0), j.unwrap_or(0.0)),
            };
            Command::Arc {
                xyz,
                e,
                feed,
                centre,
                clockwise: cmd == "G2",
            }
        }
        "G4" => {
            only("PS")?;
            let mut secs = 0.0f64;
            for (l, v) in rest {
                let v = num(*l, v)?;
                if v < 0.0 {
                    return Err("G4: negative dwell".into());
                }
                secs += if *l == 'P' { v / 1000.0 } else { v };
            }
            if secs > MAX_DWELL_S {
                return Err(format!(
                    "G4: dwell of {secs} s is longer than the {MAX_DWELL_S} s allowed"
                ));
            }
            Command::Dwell(Duration::try_from_secs_f64(secs).map_err(|e| format!("G4: {e}"))?)
        }
        // XY is the only arc plane: G17 selects it (slicers with arc
        // fitting emit it), G18/G19 are refused.
        "G17" | "G21" => {
            only("")?;
            Command::Nothing
        }
        "G18" | "G19" => {
            return Err(format!(
                "{cmd}: only the XY plane (G17) is supported for arcs"
            ));
        }
        "G28" => {
            only("XYZ")?;
            Command::Home(
                rest.iter()
                    .filter_map(|(l, _)| Axis::parse(&l.to_string()))
                    .collect(),
            )
        }
        "G90" => {
            only("")?;
            Command::Absolute
        }
        "G91" => {
            only("")?;
            Command::Relative
        }
        "G10" | "G11" => {
            // Only the bare forms: G10 P.. L.. (tool offsets) and the like
            // are not supported and must never retract by accident.
            if let Some((l, _)) = rest.first() {
                return Err(format!(
                    "{cmd}: unsupported word `{l}` (only a bare {cmd}, firmware {}, is supported)",
                    if cmd == "G10" { "retract" } else { "unretract" }
                ));
            }
            if cmd == "G10" {
                Command::Retract
            } else {
                Command::Unretract
            }
        }
        "G92" => {
            only("XYZE")?;
            let (xyz, e, _) = axes4(rest)?;
            if xyz.iter().all(Option::is_none) && e.is_none() {
                // Bare G92: every axis to 0.
                Command::SetPosition {
                    xyz: [Some(0.0); 3],
                    e: Some(0.0),
                }
            } else {
                Command::SetPosition { xyz, e }
            }
        }
        "M82" => Command::AbsoluteE,
        "M83" => Command::RelativeE,
        "M17" => {
            only("")?;
            Command::Enable
        }
        "M18" | "M84" => Command::Disable,
        "M114" => Command::ReportPosition,
        "M900" => {
            only("K")?;
            let mut advance = None;
            for (l, v) in rest {
                advance = Some(num(*l, v)?);
            }
            if advance.is_none() {
                return Err("M900: needs K<seconds> (the pressure advance)".into());
            }
            Command::PressureAdvance {
                advance,
                smooth_time: None,
            }
        }
        "M220" | "M221" => {
            only("S")?;
            let s = rest
                .iter()
                .find(|(l, _)| *l == 'S')
                .ok_or(format!("{cmd} needs S<percent>"))?;
            let v = num('S', &s.1)?;
            if !(1.0..=1000.0).contains(&v) {
                return Err(format!("{cmd}: S{v} outside 1..1000 %"));
            }
            if cmd == "M220" {
                Command::SpeedFactor(v)
            } else {
                Command::FlowFactor(v)
            }
        }
        "M400" => Command::WaitIdle,
        "M999" => {
            only("")?;
            Command::Recover
        }
        "M104" | "M109" | "M140" | "M190" => {
            let waits = cmd == "M109" || cmd == "M190";
            only(if waits { "SRT" } else { "ST" })?;
            let mut target = None;
            let mut any = false;
            let mut tool = None;
            for (l, v) in rest {
                match l {
                    'T' if tool.is_some() => return Err(format!("{cmd}: T given twice")),
                    'T' => tool = Some(tool_number(&cmd, v)?),
                    'S' => target = Some(num(*l, v)?),
                    _ => {
                        target = Some(num(*l, v)?);
                        any = true;
                    }
                }
            }
            let target = target.ok_or_else(|| format!("{cmd}: needs S<°C>"))?;
            let bed = cmd == "M140" || cmd == "M190";
            Command::SetTemp {
                bed,
                target,
                wait: waits.then_some(any),
                // The bed has no tool: M140/M190 accept `T` and ignore it.
                tool: if bed { None } else { tool },
            }
        }
        "M105" => {
            only("T")?;
            Command::ReportTemps
        }
        "M106" | "M107" => {
            let n = if cmd == "M106" { 106 } else { 107 };
            only(if n == 106 { "SP" } else { "P" })?;
            let mut index = None;
            let mut duty = if n == 106 { 1.0 } else { 0.0 };
            for (l, v) in rest {
                let x = num(*l, v)?;
                match l {
                    'S' if (0.0..=255.0).contains(&x) => duty = x / 255.0,
                    'S' => return Err(format!("{cmd}: S must be 0..255")),
                    _ if (0.0..=255.0).contains(&x) && x.fract() == 0.0 => index = Some(x as u8),
                    _ => return Err(format!("{cmd}: P must be a fan number")),
                }
            }
            Command::Fan { index, duty }
        }
        _ => Command::Unknown(cmd),
    };
    Ok(Some(r))
}

/// Modal state and execution.
#[derive(Debug, Clone)]
pub struct Interpreter {
    /// G90 (true) or G91 for X, Y, Z.
    pub absolute: bool,
    /// M83 in effect (relative E). E is relative when M83 or G91 is in
    /// effect, absolute only under both G90 and M82; G90 never cancels M83.
    pub relative_e: bool,
    /// The G-code-space E (what the file counts; G92 E sets it; M221 does
    /// not change it, only the filament the machine is asked to move).
    pub e: f64,
    /// Feed rate, mm/min.
    pub feed: f64,
    /// Lines executed.
    pub lines: usize,
    /// Machine position minus logical position, per x y z (G92; index 3
    /// unused: E is [`Interpreter::e`]).
    pub offset: [f64; 4],
    /// The speed (M220) and flow (M221) factors (shared with the daemon
    /// session; a default interpreter has its own cell), read once per
    /// planned move.
    pub factors: MotionFactors,
    /// Unknown commands.
    pub unknown: UnknownPolicy,
    /// Unknown commands skipped.
    pub skipped: usize,
    /// Names already noted as skipped (one note each).
    pub noted: Vec<String>,
    /// Moves queued.
    pub moves: usize,
    /// Told every progress line of a long operation (Z tilt, bed mesh) as
    /// it happens; the lines are also in the command's output.
    pub progress: Option<ProgressSink>,
    /// The live G-code offset (shared with the daemon session; a default
    /// interpreter has its own cell).
    pub gcode_offset: GcodeOffset,
    /// The offset the last planned move used, per x y z (machine =
    /// logical + G92 offset + this).
    pub offset_applied: [f64; 3],
    /// A print job runs this interpreter: `SET_GCODE_OFFSET MOVE=1` is
    /// refused.
    pub in_job: bool,
    /// The running job's print extents, for `BED_MESH_CALIBRATE
    /// ADAPTIVE=1` (set by the job runner; [`extents::PrintArea::NoJob`]
    /// outside a job).
    pub print_area: extents::PrintArea,
    /// The running job's labelled objects and their bounds, read from its
    /// file ahead of the first line (set by the job runner; `Some(empty)`
    /// for a file without labels; `None` outside a job and for a job whose
    /// file was not read ahead: a stream, a macro job). A macro reads them
    /// as `printer.job.objects`; in a job with `None` that is an error.
    pub job_objects: Option<Vec<objects::ObjectBounds>>,
    /// G10 is in effect (the filament is pulled back by the config's
    /// retraction `length`; G11 pushes it again).
    pub retracted: bool,
    /// The z-hop G10 raised Z by and G11 lowers it by, mm (0: none). It is
    /// outside the logical Z: absolute Z moves keep it, M114 and G92 leave
    /// it out.
    pub hop: f64,
    /// [`Machine::motion_drops`] as last seen by [`Interpreter::execute`]
    /// (`None`: not yet). When it moves, queued motion was dropped and
    /// the retraction state is forgotten.
    pub motion_drops: Option<u64>,
    /// [`Machine::idle_releases`] as last seen by [`Interpreter::execute`]
    /// (`None`: not yet). When it moves, the idle timeout released the
    /// motors and the retraction state starts over, as after `M84`.
    pub idle_releases: Option<u64>,
    /// Asked between the steps of a macro run by [`Interpreter::run_line`]:
    /// an error (an abort, an emergency stop) ends the macro with it.
    pub macro_check: Option<MacroCheck>,
    /// The running job's object table (`None`: no job, the markers do
    /// nothing): see [`objects`].
    pub objects: Option<objects::ObjectCell>,
    /// The open dropped stretch of an excluded object, if any (kept by
    /// the interpreter; `None` from outside).
    pub stretch: Option<objects::Stretch>,
    /// How far the file's E moves have pulled the filament back, mm
    /// (never below 0), kept while a job's object table is set: a
    /// retraction adds, any forward E takes off. A dropped stretch replays
    /// its change ([`objects`]).
    pub retraction_depth: f64,
    /// The machine's move count ([`Machine::last_queued_move`]) when the
    /// running job started: `printer.motion.last_move.cruise` reads only a move
    /// queued after it (0 outside a job: any move).
    pub moves_before_job: u64,
    /// Where a macro reads the object fields this crate does not read
    /// itself ([`macros::ObjectSource`]; `None`: no daemon, those names
    /// are run-time errors).
    pub object_source: Option<macros::ObjectSourceRef>,
    /// Who serves the plugins' commands (`None`: nobody, they fail "not
    /// running").
    pub plugins: Option<plugin::PluginHostRef>,
    /// What the session that runs has set (`None`: no session, or one
    /// inside a job, whose end turns everything off).
    pub outputs: Option<outputs::Outputs>,
}

/// The check a macro makes between its steps ([`Interpreter::macro_check`]).
#[derive(Clone)]
pub struct MacroCheck(pub std::sync::Arc<dyn Fn() -> Result<(), String> + Send + Sync>);

impl std::fmt::Debug for MacroCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MacroCheck")
    }
}

/// A receiver of progress lines ([`Interpreter::progress`]): the
/// operation (`z-tilt`, `bed-mesh`) and the line.
#[derive(Clone)]
pub struct ProgressSink(pub std::sync::Arc<ProgressFn>);

/// The function behind a [`ProgressSink`].
pub type ProgressFn = dyn Fn(&str, &str) + Send + Sync;

impl std::fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProgressSink")
    }
}

impl Default for Interpreter {
    /// Absolute, F3000 (50 mm/s), harmless unknown commands skipped,
    /// others errors.
    fn default() -> Self {
        Self {
            absolute: true,
            relative_e: false,
            e: 0.0,
            feed: 3000.0,
            lines: 0,
            offset: [0.0; 4],
            factors: MotionFactors::default(),
            unknown: UnknownPolicy::Harmless,
            skipped: 0,
            noted: Vec::new(),
            moves: 0,
            progress: None,
            gcode_offset: GcodeOffset::default(),
            offset_applied: [0.0; 3],
            in_job: false,
            print_area: extents::PrintArea::NoJob,
            job_objects: None,
            retracted: false,
            hop: 0.0,
            motion_drops: None,
            idle_releases: None,
            macro_check: None,
            objects: None,
            stretch: None,
            retraction_depth: 0.0,
            moves_before_job: 0,
            object_source: None,
            plugins: None,
            outputs: None,
        }
    }
}

impl Interpreter {
    /// The logical (G-code) position of axis `i` (0..3) from the queued
    /// machine pose `q`: without the G92 offset, the applied G-code offset
    /// and, for Z, the z-hop.
    pub fn logical(&self, q: &[f64; 4], i: usize) -> f64 {
        let hop = if i == 2 { self.hop } else { 0.0 };
        q[i] - self.offset[i] - self.offset_applied[i] - hop
    }

    /// Forget firmware retraction and the z-hop (job end, M999, motors
    /// released).
    pub fn clear_retraction(&mut self) {
        self.retracted = false;
        self.hop = 0.0;
    }

    /// Forget the retraction state if queued motion was dropped since the
    /// last look (a fault, an abort during a dwell, a motion stop): a
    /// queued G10 or G11 may never have run. Forgetting is the safe side
    /// whichever it was: the nozzle is then at or above the logical Z and
    /// the next G11 does nothing, so nothing lowers Z by a hop that never
    /// ran or pushes filament that was never pulled back.
    ///
    /// An idle release (`machine { idle-timeout }`) since the last look
    /// forgets it too: the motors were released, as by `M84`.
    fn forget_dropped_retraction(&mut self, m: &Machine) {
        let n = m.motion_drops();
        let r = m.idle_releases();
        if self.motion_drops.is_some_and(|seen| seen != n)
            || self.idle_releases.is_some_and(|seen| seen != r)
        {
            self.clear_retraction();
        }
        self.motion_drops = Some(n);
        self.idle_releases = Some(r);
    }

    /// `X:.. Y:.. Z:.. E:..` as M114 reports it: the queued logical position.
    pub fn format_position(&self, m: &Machine) -> String {
        let Ok(q) = m.queued_pose() else {
            return format!("position unknown (machine {})", m.state());
        };
        let homed = m.homed();
        let f = |i: usize| {
            if i == 3 {
                format!("{:.4}", self.e)
            } else if homed[i] {
                format!("{:.4}", self.logical(&q, i))
            } else {
                "?".to_string()
            }
        };
        let mut s = format!("X:{} Y:{} Z:{}", f(0), f(1), f(2));
        if m.active_toolhead().is_some_and(|t| t.extruder.is_some()) {
            s.push_str(&format!(" E:{}", f(3)));
        }
        if homed != [true; 3] {
            let un: String = Axis::ALL
                .iter()
                .filter(|a| !homed[a.index()])
                .map(|a| a.name().to_uppercase())
                .collect();
            s.push_str(&format!(" (not homed: {un})"));
        }
        s
    }
}

/// M105 reply text: `T:<now> /<target> B:<now> /<target>`, then every
/// other heater by name.
pub fn format_temps(m: &Machine) -> String {
    let tool = m.tool_heater();
    let bed = m.bed_heater();
    let mut parts = Vec::new();
    let mut rest = Vec::new();
    for h in m.temperatures() {
        let now = h.temp.map_or("--".to_string(), |t| format!("{t:.1}"));
        let s = format!("{now} /{:.1}", h.target);
        if Some(&h.name) == tool.as_ref() {
            parts.insert(0, format!("T:{s}"));
        } else if Some(&h.name) == bed.as_ref() {
            parts.push(format!("B:{s}"));
        } else {
            rest.push(format!("{}:{s}", h.name));
        }
    }
    parts.extend(rest);
    parts.join(" ")
}

/// The heater M104/M109 (tool: [`Machine::tool_heater`]) or M140/M190
/// (bed: [`Machine::bed_heater`]) address.
pub(crate) fn heater_name(m: &Machine, bed: bool) -> Result<String, MachineError> {
    let name = if bed { m.bed_heater() } else { m.tool_heater() };
    name.ok_or_else(|| {
        MachineError::Refused(if bed {
            "no bed heater in the config (a heater of kind `bed`: `kind \"bed\"`, or named `bed` without `kind`)".to_string()
        } else {
            "no tool heater in the config (the toolhead's `heater`)".to_string()
        })
    })
}

/// The heater M104/M109 (`bed` false) or M140/M190 address, with their
/// `T<n>` (`tool`): M104/M109 the heater of tool `n`'s toolhead, refused
/// for a tool that is not configured or a toolhead without a heater;
/// M140/M190 the bed, whatever `tool` says. Without `T`:
/// [`heater_name`].
pub fn temp_heater(m: &Machine, bed: bool, tool: Option<u32>) -> Result<String, MachineError> {
    let (false, Some(n)) = (bed, tool) else {
        return heater_name(m, bed);
    };
    let t = toolhead_of(m, n)?;
    t.heater.clone().ok_or_else(|| {
        MachineError::Refused(format!("toolhead `{}` (T{n}) names no `heater`", t.name))
    })
}

/// `sensor `chamber`` / `heater `bed`` for messages.
pub(crate) fn source_text(s: &TemperatureSource) -> String {
    match s {
        TemperatureSource::Sensor(n) => format!("sensor `{n}`"),
        TemperatureSource::Heater(n) => format!("heater `{n}`"),
    }
}

/// The fan M106/M107 `P<index>` addresses: the index-th manual fan
/// (neither heater-linked nor bound); without `P` the toolhead's
/// `part-fan`.
pub(crate) fn fan_name(m: &Machine, index: Option<u8>) -> Result<String, MachineError> {
    let cfg = m.config();
    let free: Vec<&str> = cfg
        .fans
        .iter()
        .filter(|f| f.heater.is_none() && f.bound().is_none())
        .map(|f| f.name.as_str())
        .collect();
    let name = match index {
        Some(i) => free.get(usize::from(i)).copied(),
        None => {
            return cfg.part_fan().map(String::from).ok_or_else(|| {
                MachineError::Refused(format!(
                    "no part fan: the toolhead names no `part-fan` (write `part-fan \"<fan>\"` in it), or address a manual fan with P<index> ({})",
                    if free.is_empty() {
                        "none configured".to_string()
                    } else {
                        free.join(", ")
                    }
                ))
            });
        }
    };
    name.map(String::from).ok_or_else(|| {
        MachineError::Refused(format!(
            "no such fan (manual fans, neither heater-linked nor bound by `with-motors` or `cool`: {})",
            free.join(", ")
        ))
    })
}

/// `X:.. Y:.. Z:..` as M114 reports it (default interpreter state).
pub fn format_position(m: &Machine) -> String {
    Interpreter::default().format_position(m)
}

/// A straight move in the machine's terms ([`Interpreter::plan_linear`]).
pub(crate) struct Linear {
    target: [Option<f64>; 3],
    e: Option<f64>,
    /// mm/s.
    speed: f64,
    /// [`Interpreter::offset_applied`] once it is queued.
    applied: [f64; 3],
    /// What it adds to the G-code E.
    delta: Option<f64>,
}

impl Linear {
    fn moves(&self) -> bool {
        self.target.iter().any(Option::is_some) || self.e.is_some()
    }
}

/// A G2/G3 arc planned and checked ([`Interpreter::arc_begin`]), queued
/// one chord at a time ([`Interpreter::arc_step`]).
#[derive(Debug)]
pub(crate) struct ArcRun {
    /// Each chord: its absolute logical X/Y/Z target and relative E share.
    chords: Vec<([Option<f64>; 3], Option<f64>)>,
    /// The next chord to queue.
    next: usize,
    /// The live G-code offset taken when the arc began, used for every
    /// chord (a change applies from the next line after the arc).
    offset: [f64; 3],
    /// The G-code E after the last chord (exactly the commanded value).
    final_e: Option<f64>,
    /// F before the line, restored if the first chord is refused.
    old_feed: f64,
}

impl Interpreter {
    /// Execute one command; returns text to print (M114, warnings).
    pub fn execute(&mut self, m: &Machine, c: Command) -> Result<Option<String>, MachineError> {
        // Queued motion dropped before this command (the error may have
        // gone to another caller) or while it ran (whatever it queued, or
        // what was queued before it, may not run): see
        // `forget_dropped_retraction`.
        self.forget_dropped_retraction(m);
        // Every command but a pure read is activity: the machine's idle
        // timeout does not count while it runs and restarts after it (a
        // host polling M105 keeps nothing awake).
        let _busy = (!matches!(
            c,
            Command::ReportPosition
                | Command::ReportTemps
                | Command::GetGcodeOffset
                | Command::Nothing
        ))
        .then(|| m.hold_busy());
        let off = matches!(c, Command::TurnOffHeaters);
        let set = self.outputs.as_ref().and_then(|o| o.before(m, &c));
        let mut r = self.execute_inner(m, c);
        if let Some(o) = &mut self.outputs {
            if off {
                o.heaters_off();
            } else if let Some(set) = set {
                match r {
                    Err(_) => o.failed(m, set),
                    Ok(_) => {
                        if let Err(e) = o.accepted(m, set) {
                            r = Err(e);
                        }
                    }
                }
            }
        }
        self.forget_dropped_retraction(m);
        r
    }

    fn execute_inner(&mut self, m: &Machine, c: Command) -> Result<Option<String>, MachineError> {
        if let objects::Gate::Done(r) = self.object_gate(m, &c)? {
            return Ok(r);
        }
        match c {
            Command::Object(oc) => return self.object_command(oc),
            Command::Move { xyz, e, feed } => {
                if let Some(f) = feed {
                    self.feed = f;
                }
                let (absolute, relative_e) = (self.absolute, self.relative_e || !self.absolute);
                let u = self.gcode_offset.get();
                self.linear(m, xyz, e, absolute, relative_e, u)?;
            }
            Command::Arc {
                xyz,
                e,
                feed,
                centre,
                clockwise,
            } => {
                // Outside a job (console, `exec`, a macro run by the
                // interpreter) the whole arc is queued here; the job
                // runner steps it itself, serving pause, cancel and
                // console lines between chords.
                let mut run = self.arc_begin(m, xyz, e, feed, centre, clockwise)?;
                while self.arc_step(m, &mut run)? {}
            }
            Command::Retract => return self.retract(m),
            Command::Unretract => return self.unretract(m),
            Command::Dwell(d) => m.queue_dwell(d)?,
            cmd @ (Command::Home(_) | Command::HomeZ(_)) => {
                let (axes, method) = match cmd {
                    Command::Home(axes) => (axes, None),
                    Command::HomeZ(method) => (vec![Axis::Z], Some(method)),
                    _ => (Vec::new(), None),
                };
                if method == Some(kiseki_machine::ProbeMethod::Scan)
                    && m.config().axis(Axis::Z).eddy_probe.is_none()
                {
                    return Err(MachineError::Refused(
                        "HOME_AXIS: METHOD=scan needs an eddy probe as the Z endstop".into(),
                    ));
                }
                if axes.is_empty() || axes.contains(&Axis::Z) {
                    // Z gets a new frame: the hop is forgotten. Also when
                    // homing fails, even before Z moved: the safe side (the
                    // nozzle is then above the logical Z, G11 does not
                    // lower).
                    self.hop = 0.0;
                }
                let was = m.homed();
                let mut moved = false;
                let r = if method == Some(kiseki_machine::ProbeMethod::Tap) {
                    m.home_tap(&mut moved)
                } else {
                    m.home_moved(&axes, &mut moved)
                };
                if r.is_err() {
                    // A failure after motion started unhomed every axis
                    // (`Machine::home`; a tap that failed keeps what was
                    // homed): each unhomed one loses its G-code state, also
                    // a named axis this G28 had just homed. One that
                    // failed before anything moved changed nothing.
                    let named = Axis::ALL.map(|a| axes.is_empty() || axes.contains(&a));
                    self.clear_unhomed(was, m.homed(), named, !moved);
                }
                let reps = r?;
                // Homing defines the machine frame: X/Y/Z offsets reset.
                for i in 0..3 {
                    self.offset[i] = 0.0;
                }
                // The live offset is kept; the next move applies it on the
                // homed axes only (the others still carry what was applied).
                for a in Axis::ALL {
                    if axes.is_empty() || axes.contains(&a) {
                        self.offset_applied[a.index()] = 0.0;
                    }
                }
                // Absorbed events (rare) go to the reply, so the log
                // shows them.
                let notes: Vec<&str> = reps
                    .iter()
                    .flat_map(|r| r.notes.iter().map(String::as_str))
                    .collect();
                if !notes.is_empty() {
                    return Ok(Some(notes.join("\n")));
                }
            }
            Command::ForceMove(d, speed) => {
                // `force_move` waits for queued motion first (a flush point).
                let was = m.homed();
                let r = m.force_move(d, speed);
                // A moved axis is unhomed, also after a fault or abort
                // mid-move: its G92 offset no longer applies. A refusal
                // never started: the offsets stay as they were, also on an
                // axis that was already unhomed (cleared only if the axis
                // lost its homing).
                let refused = matches!(r, Err(MachineError::Refused(_)));
                let homed = m.homed();
                // Z moved or may have: the hop is forgotten, also after a
                // refusal that never started (the safe side, as for G28).
                if d[2].is_some_and(|v| v != 0.0) {
                    self.hop = 0.0;
                }
                for (i, (v, h)) in d.iter().zip(homed).enumerate() {
                    if v.is_some_and(|v| v != 0.0) && !h && (was[i] || !refused) {
                        self.offset[i] = 0.0;
                        self.offset_applied[i] = 0.0;
                    }
                }
                let r = r?;
                return Ok(Some(format!(
                    "force-move: {:.3} mm; moved axes are unhomed",
                    r.distance
                )));
            }
            Command::ForceMoveStepper {
                stepper,
                distance,
                speed,
            } => {
                let was = m.homed();
                let r = m.force_move_stepper(&stepper, distance, speed);
                // As above: a refusal never started, and a fault unhomes
                // every axis.
                let commanded = match &r {
                    Ok((axis, _)) => Axis::ALL.map(|a| a == *axis),
                    Err(e) => [matches!(e, MachineError::Faulted(_)); 3],
                };
                self.clear_unhomed(was, m.homed(), commanded, false);
                let (axis, d) = r?;
                return Ok(Some(format!(
                    "force-move: `{stepper}` alone {d:+.3} mm; {axis} is unhomed"
                )));
            }
            Command::StepperBuzz(stepper) => {
                if self.in_job {
                    return Err(MachineError::Refused(
                        "STEPPER_BUZZ: not during a print or while paused".into(),
                    ));
                }
                let was = m.homed();
                let r = m.stepper_buzz(&stepper);
                self.clear_unhomed(was, m.homed(), [false; 3], false);
                let on = if r? {
                    "; the motors were off: they were turned on and stay on"
                } else {
                    ""
                };
                return Ok(Some(format!(
                    "stepper-buzz: `{stepper}` alone moved +1 mm and back, 5 times{on}"
                )));
            }
            Command::SetTmcField {
                stepper,
                field,
                value,
            } => {
                // A flush point (`set_tmc_field` waits for the queue).
                let was = m.homed();
                let r = m.set_tmc_field(&stepper, field, value);
                // Powering a motor again unhomes its axes (a fault every
                // axis): their G92 offsets no longer apply.
                let refused = matches!(r, Err(MachineError::Refused(_)));
                self.clear_unhomed(was, m.homed(), [false; 3], refused);
                return Ok(Some(format_tmc_field(&r?)));
            }
            Command::StallGuardTune { axis, distance } => {
                // A flush point like G28 (`stall_tune` waits for the queue).
                let i = axis.index();
                let was = m.homed();
                let r = m.stall_tune(axis, distance);
                // The axis is unhomed after the move (also after a fault
                // mid-move); its G92 offset no longer applies. A refusal
                // moved nothing and leaves the homed state as it was: the
                // offsets stay, also on an axis that was already unhomed.
                // Another axis (CoreXY after a stall, every axis after a
                // fault) loses its offset only when the command unhomed it.
                let refused = matches!(r, Err(MachineError::Refused(_)));
                let commanded = [0, 1, 2].map(|j| j == i);
                self.clear_unhomed(was, m.homed(), commanded, refused);
                return Ok(Some(format_stall_tune(&r?)));
            }
            Command::LoadCellRead { load_cell, seconds } => {
                // A flush point (`load_cell_read` waits for the queue).
                let r = m.load_cell_read(load_cell.as_deref(), seconds)?;
                return Ok(Some(format_load_cell_read(&r)));
            }
            Command::LoadCellCalibrateDelay { samples } => {
                m.wait_idle()?;
                // The touches move Z: the z-hop is gone.
                self.hop = 0.0;
                let r = m.load_cell_calibrate_delay(samples)?;
                return Ok(Some(format_load_cell_delay(&r)));
            }
            Command::ZTiltAdjust(method) => {
                // A flush point like G28: queued motion runs to its end.
                m.wait_idle()?;
                let mut out = Vec::new();
                let sink = self.progress.clone();
                let was = m.homed();
                let r = m.z_tilt_adjust_with(method, &mut |ev| {
                    let l = format_ztilt_event(ev);
                    if let Some(p) = &sink {
                        (p.0)("z-tilt", &l);
                    }
                    out.push(l);
                });
                // Z was re-homed (or is unhomed after a failure): the
                // Z offset of G92 and the z-hop no longer apply.
                self.offset[2] = 0.0;
                self.hop = 0.0;
                self.offset_applied[2] = 0.0;
                self.clear_unhomed(was, m.homed(), [false; 3], false);
                let r = r?;
                out.push(format_ztilt_report(&r));
                return Ok(Some(out.join("\n")));
            }
            Command::QuadGantryLevel(params) => {
                // A flush point like Z_TILT_ADJUST, and Z is homed again
                // (or left unhomed) in the same way.
                m.wait_idle()?;
                let mut out = Vec::new();
                let sink = self.progress.clone();
                let was = m.homed();
                let r = m.quad_gantry_level(&params, &mut |ev| {
                    let l = format_gantry_level_event(ev);
                    if let Some(p) = &sink {
                        (p.0)("quad-gantry-level", &l);
                    }
                    out.push(l);
                });
                self.offset[2] = 0.0;
                self.hop = 0.0;
                self.offset_applied[2] = 0.0;
                self.clear_unhomed(was, m.homed(), [false; 3], false);
                out.push(format_gantry_level_report(&r?));
                return Ok(Some(out.join("\n")));
            }
            Command::BedMeshCalibrate { area: req, method } => {
                m.wait_idle()?;
                // Probing moves Z: the z-hop is gone.
                self.hop = 0.0;
                let mut out = Vec::new();
                // An error names the failing point.
                let sink = self.progress.clone();
                let (area, notes) = self.mesh_area(m, req);
                for l in notes {
                    if let Some(p) = &sink {
                        (p.0)("bed-mesh", &l);
                    }
                    out.push(l);
                }
                let was = m.homed();
                let mesh = m.bed_mesh_calibrate_with(area, method, &mut |ev| {
                    let l = format_mesh_event(ev);
                    if let Some(p) = &sink {
                        (p.0)("bed-mesh", &l);
                    }
                    if matches!(ev, kiseki_machine::MeshEvent::Point { total, .. } if *total > MESH_POINTS_PRINTED)
                    {
                        return;
                    }
                    out.push(l);
                });
                // A failure can unhome axes: their offsets no longer apply.
                self.clear_unhomed(was, m.homed(), [false; 3], false);
                let mesh = mesh?;
                out.push(format_mesh_result(&mesh));
                out.push("bed-mesh: applied".into());
                return Ok(Some(out.join("\n")));
            }
            Command::Probe(req) => {
                m.wait_idle()?;
                // Probing moves Z: the z-hop is gone.
                self.hop = 0.0;
                let was = m.homed();
                let r = m.probe(&req);
                // As for the mesh.
                self.clear_unhomed(was, m.homed(), [false; 3], false);
                return Ok(Some(format_probe(&r?)));
            }
            Command::BedMeshClear => {
                m.wait_idle()?;
                let before = m.mesh_readout();
                let had = m.bed_mesh_clear()?;
                return Ok(Some(format_mesh_clear(had, before)));
            }
            Command::PressureAdvance {
                advance,
                smooth_time,
            } => {
                if advance.is_some() || smooth_time.is_some() {
                    m.set_pressure_advance(advance, smooth_time)?;
                }
                return Ok(Some(format_shaping(m)));
            }
            Command::VelocityLimit {
                velocity,
                accel,
                square_corner_velocity,
                ignored,
            } => {
                let mut lines = Vec::new();
                for k in ignored {
                    let tag = format!("SET_VELOCITY_LIMIT {k}");
                    if !self.noted.contains(&tag) {
                        lines.push(format!(
                            "note: SET_VELOCITY_LIMIT {k} ignored (the planner has no such setting)"
                        ));
                        self.noted.push(tag);
                    }
                }
                let now = m.toolhead_limits();
                if velocity.is_some() || accel.is_some() || square_corner_velocity.is_some() {
                    let want = kiseki_machine::ToolheadLimits {
                        velocity: velocity.unwrap_or(now.velocity),
                        accel: accel.unwrap_or(now.accel),
                        square_corner_velocity: square_corner_velocity
                            .unwrap_or(now.square_corner_velocity),
                    };
                    let set = m.set_toolhead_limits(want)?;
                    for (key, w, got) in [
                        ("VELOCITY", velocity, set.velocity),
                        ("ACCEL", accel, set.accel),
                        (
                            "SQUARE_CORNER_VELOCITY",
                            square_corner_velocity,
                            set.square_corner_velocity,
                        ),
                    ] {
                        let tag = format!("SET_VELOCITY_LIMIT {key} cap");
                        if w.is_some_and(|w| w > got) && !self.noted.contains(&tag) {
                            lines.push(format!(
                                "note: SET_VELOCITY_LIMIT {key} capped at the printer config's {got}"
                            ));
                            self.noted.push(tag);
                        }
                    }
                    if lines.is_empty() {
                        return Ok(None);
                    }
                    return Ok(Some(lines.join("\n")));
                }
                lines.push(format_velocity_limit(&now));
                return Ok(Some(lines.join("\n")));
            }
            Command::InputShaper {
                axis,
                kind,
                frequency,
                damping,
            } => {
                if kind.is_some() || frequency.is_some() || damping.is_some() {
                    let now = m.shaping();
                    let axes = match axis {
                        Some(a) => vec![a],
                        None => vec![Axis::X, Axis::Y],
                    };
                    // Everything is checked before anything changes.
                    let mut set = Vec::new();
                    for a in axes {
                        let cur = if a == Axis::X { now.x } else { now.y };
                        let new = match (kind, cur) {
                            (Some(None), _) => None,
                            (Some(Some(k)), cur) => Some(kiseki_config::ShaperConfig {
                                kind: k,
                                frequency: frequency.or(cur.map(|c| c.frequency)).ok_or_else(
                                    || {
                                        MachineError::Refused(format!(
                                            "SET_INPUT_SHAPER: axis {a} has no shaper yet: give FREQUENCY"
                                        ))
                                    },
                                )?,
                                damping: damping
                                    .or(cur.map(|c| c.damping))
                                    .unwrap_or(kiseki_config::SHAPER_DAMPING_DEFAULT),
                            }),
                            (None, Some(c)) => Some(kiseki_config::ShaperConfig {
                                kind: c.kind,
                                frequency: frequency.unwrap_or(c.frequency),
                                damping: damping.unwrap_or(c.damping),
                            }),
                            (None, None) => {
                                return Err(MachineError::Refused(format!(
                                    "SET_INPUT_SHAPER: axis {a} has no shaper yet: give TYPE and FREQUENCY"
                                )));
                            }
                        };
                        if let Some(s) = &new {
                            s.check().map_err(MachineError::Refused)?;
                        }
                        set.push((a, new));
                    }
                    for (a, new) in set {
                        m.set_input_shaper(a, new)?;
                    }
                }
                return Ok(Some(format_shaping(m)));
            }
            Command::Absolute => self.absolute = true,
            Command::Relative => self.absolute = false,
            Command::AbsoluteE => self.relative_e = false,
            Command::RelativeE => self.relative_e = true,
            Command::SetPosition { xyz, e } => {
                let q = m.queued_pose()?;
                for i in 0..3 {
                    if let Some(v) = xyz[i] {
                        let hop = if i == 2 { self.hop } else { 0.0 };
                        self.offset[i] = q[i] - self.offset_applied[i] - hop - v;
                    }
                }
                if let Some(v) = e {
                    self.e = v;
                }
            }
            Command::Enable => m.enable()?,
            Command::Disable => {
                // Motors released: retraction and hop start over.
                self.clear_retraction();
                m.disable()?;
            }
            Command::ReportPosition => {
                let mut s = self.format_position(m);
                let u = self.gcode_offset.get();
                if u != [0.0; 3] {
                    s.push('\n');
                    s.push_str(&format_offset(u));
                }
                return Ok(Some(s));
            }
            Command::GetGcodeOffset => return Ok(Some(format_offset(self.gcode_offset.get()))),
            Command::SetGcodeOffset { change, move_now } => {
                if move_now && self.in_job {
                    return Err(MachineError::Refused(
                        "SET_GCODE_OFFSET MOVE=1: not during a print or while paused (the next move applies the change)".into(),
                    ));
                }
                self.gcode_offset
                    .set_max_change(m.config().gcode_offset.max_change);
                if move_now {
                    // Atomic: an unhomed axis refuses the whole command
                    // before the offset changes, so a retry cannot apply
                    // the change twice.
                    let new = self
                        .gcode_offset
                        .preview(&change)
                        .map_err(MachineError::Refused)?;
                    self.check_offset_move_homed(m, new)?;
                }
                let (_, new) = self
                    .gcode_offset
                    .apply(&change)
                    .map_err(MachineError::Refused)?;
                if move_now {
                    self.move_offset_change(m)?;
                }
                return Ok(Some(format_offset(new)));
            }
            // Written when the line is read; the next planned move uses it.
            Command::SpeedFactor(p) => {
                self.factors
                    .apply(Some(p), None)
                    .map_err(|e| MachineError::Refused(format!("M220: {e}")))?;
            }
            Command::FlowFactor(p) => {
                self.factors
                    .apply(None, Some(p))
                    .map_err(|e| MachineError::Refused(format!("M221: {e}")))?;
            }
            Command::WaitIdle => m.wait_idle()?,
            Command::Recover => {
                // Queued motion was dropped: whether a G10/G11 ran is
                // unknown; start over unretracted.
                self.clear_retraction();
                m.recover()?;
                // A load cell whose configuration failed: the machine runs.
                let w = m.take_warnings();
                if !w.is_empty() {
                    return Ok(Some(w.join("\n")));
                }
            }
            Command::SetTemp {
                bed,
                target,
                wait,
                tool,
            } => {
                let name = temp_heater(m, bed, tool)?;
                if let Some(any) = wait {
                    if let Some((name, w)) = self.begin_wait_on(m, name, target, any)? {
                        m.wait_temperature(&name, w)?;
                    }
                } else {
                    // M104/M140: queued state, at the print time of this line.
                    m.queue_temperature(&name, target)?;
                }
            }
            Command::SelectTool(n) => {
                // A known command: no policy skips it, but a tool named in
                // `ignore=` is skipped as the user asked.
                if let UnknownPolicy::Ignore(l) = &self.unknown
                    && l.contains(&format!("T{n}"))
                {
                    self.skipped += 1;
                    return Ok(None);
                }
                select_tool(m, n)?
            }
            Command::ReportTemps => return Ok(Some(format_temps(m))),
            Command::Led { name, brightness } => {
                let name = only_light(m, name, LightKind::Led)?;
                if m.config().neopixels.iter().any(|n| n.name == name) {
                    return Err(MachineError::Refused(format!(
                        "SET_LED: `{name}` is a neopixel: set it with RED=, GREEN=, BLUE= (and WHITE=), not BRIGHTNESS="
                    )));
                }
                // Queued state: at the print time of this line.
                m.queue_led(&name, brightness)?;
            }
            Command::Pixels { name, range, rgbw } => {
                let name = only_light(m, name, LightKind::Neopixel)?;
                if m.config().leds.iter().any(|l| l.name == name) {
                    return Err(MachineError::Refused(format!(
                        "SET_LED: `{name}` is a single-colour led: set it with BRIGHTNESS="
                    )));
                }
                // Queued state: at the print time of this line.
                m.queue_neopixel(&name, range, rgbw)?;
            }
            Command::Fan { index, duty } => {
                let name = fan_name(m, index)?;
                // Queued state: at the print time of this line.
                m.queue_fan(&name, duty)?;
            }
            Command::NamedFan { name, duty } => {
                // Queued state: at the print time of this line (as M106).
                m.queue_fan(&name, duty)?;
            }
            Command::NamedHeater { name, target } => {
                // As M104: checked now, applied at the print time of this
                // line (at once when not Ready).
                m.queue_temperature(&name, target)?;
            }
            // Immediate, never queued: zero targets now and cut off the
            // targets queued before it.
            Command::TurnOffHeaters => m.turn_off_heaters()?,
            Command::EmergencyStop => {
                m.emergency_stop(ESTOP_REASON);
                return Err(MachineError::Faulted(ESTOP_REASON.into()));
            }
            Command::TemperatureWait {
                source,
                minimum,
                maximum,
            } => self.wait_range(m, source, minimum, maximum)?,
            Command::Nothing => {}
            Command::Plugin { name, args, still } => {
                return self.run_plugin(m, &name, &args, still);
            }
            Command::Unknown(name) => {
                let harmless = HARMLESS.contains(&name.as_str());
                let note = |me: &mut Self| {
                    me.skipped += 1;
                    if me.noted.contains(&name) {
                        None
                    } else {
                        me.noted.push(name.clone());
                        Some(format!(
                            "note: skipped `{name}` (no effect on motion or temperature; further ones silently)"
                        ))
                    }
                };
                return match &self.unknown {
                    UnknownPolicy::Harmless if harmless => Ok(note(self)),
                    UnknownPolicy::Warn => {
                        self.skipped += 1;
                        let kind = if harmless { "unsupported" } else { "unknown" };
                        Ok(Some(format!("warning: skipped {kind} command `{name}`")))
                    }
                    UnknownPolicy::Ignore(l) if harmless || l.contains(&name) => {
                        self.skipped += 1;
                        Ok(None)
                    }
                    _ => Err(MachineError::Refused(self.unknown_command(m, &name))),
                };
            }
        }
        Ok(None)
    }

    /// Why the command `name` is refused: *unsupported* when it is a known
    /// one ([`HARMLESS`]), else *unknown*, with the likely spelling. Which
    /// commands are skipped is said only in a job: a print that stops here
    /// may have passed others.
    fn unknown_command(&self, m: &Machine, name: &str) -> String {
        if HARMLESS.contains(&name) {
            return format!("unsupported command `{name}`");
        }
        let hint = match m.config().suggest_command(name) {
            Some(s) => format!("did you mean `{s}`?"),
            None => "not a built-in command or a macro in the config".into(),
        };
        let policy = match &self.unknown {
            _ if !self.in_job => "",
            UnknownPolicy::Harmless => {
                " (a print skips only commands that cannot affect motion, temperature or safety)"
            }
            UnknownPolicy::Ignore(_) => " (not in the ignore list)",
            UnknownPolicy::Error | UnknownPolicy::Warn => "",
        };
        format!("unknown command `{name}`: {hint}{policy}")
    }

    /// The area a `BED_MESH_CALIBRATE` asks the machine for (`None`: the
    /// whole configured region) and the lines that say what is measured
    /// and why. `ADAPTIVE=1` without a known print area falls back to the
    /// whole region with a line saying so (never an error: it is meant
    /// for the start G-code of any file).
    fn mesh_area(
        &self,
        m: &Machine,
        req: MeshRequest,
    ) -> (Option<kiseki_machine::MeshArea>, Vec<String>) {
        use extents::PrintArea;
        let mut notes = Vec::new();
        // The area to measure, and the part of it that moves are known to
        // use (without the margin).
        let (area, used) = match req {
            MeshRequest::Full => return (None, notes),
            MeshRequest::Area(a) => (a, a),
            MeshRequest::Adaptive { margin } => {
                let why = match self.print_area {
                    PrintArea::Area(a) => {
                        // Machine X/Y of the file plus the live offset.
                        let u = self.gcode_offset.get();
                        let share = |size: f64| margin.unwrap_or(size * ADAPTIVE_MARGIN_SHARE);
                        let (mx, my) = (share(a.1.0 - a.0.0), share(a.1.1 - a.0.1));
                        let print = ((a.0.0 + u[0], a.0.1 + u[1]), (a.1.0 + u[0], a.1.1 + u[1]));
                        let a = (
                            (print.0.0 - mx, print.0.1 - my),
                            (print.1.0 + mx, print.1.1 + my),
                        );
                        let margin = match margin {
                            Some(mm) => format!("{mm} mm"),
                            None => format!("{:.0} %", ADAPTIVE_MARGIN_SHARE * 100.0),
                        };
                        notes.push(format!(
                            "bed-mesh: print area X{:.1}..{:.1} Y{:.1}..{:.1} (the file's extruding moves, margin {margin})",
                            a.0.0, a.1.0, a.0.1, a.1.1
                        ));
                        Ok((a, print))
                    }
                    PrintArea::NoJob => Err("outside a print job"),
                    PrintArea::NotScanned => {
                        Err("the job's print area is unknown (not a file read ahead)")
                    }
                    PrintArea::NoExtrusion => Err("the job's file has no extruding move"),
                    PrintArea::Incomplete => Err(
                        "the file sets G92 X/Y on a position the read-ahead does not know (after G28), so its print area is not known",
                    ),
                };
                match why {
                    Ok(a) => a,
                    Err(why) => {
                        notes.push(format!(
                            "bed-mesh: ADAPTIVE=1: {why}; measuring the whole configured region"
                        ));
                        return (None, notes);
                    }
                }
            }
        };
        if let Some(mc) = &m.config().bed_mesh
            && let Some(r) = m.bed_mesh_region(area)
        {
            if r.full {
                notes.push(format!(
                    "bed-mesh: measuring the whole configured region ({} x {} points)",
                    r.count.0, r.count.1
                ));
            } else {
                notes.push(format!(
                    "bed-mesh: measuring X{:.1}..{:.1} Y{:.1}..{:.1}, {} x {} points (configured {} x {} over X{}..{} Y{}..{})",
                    r.min.0,
                    r.max.0,
                    r.min.1,
                    r.max.1,
                    r.count.0,
                    r.count.1,
                    mc.count.0,
                    mc.count.1,
                    mc.min.0,
                    mc.max.0,
                    mc.min.1,
                    mc.max.1
                ));
            }
            if m.bed_mesh_region(used).is_some_and(|r| r.clipped) {
                notes.push(format!(
                    "bed-mesh: part of the area lies outside the configured region X{}..{} Y{}..{}: moves there get the mesh's edge values",
                    mc.min.0, mc.max.0, mc.min.1, mc.max.1
                ));
            }
        }
        (Some(area), notes)
    }

    /// One straight move at the current feed (G1, and each chord of an
    /// arc): X/Y/Z words absolute (logical) or relative, the E word
    /// absolute or relative (in G-code space). `u` is the live G-code
    /// offset to apply (G1: the cell now; an arc: the cell when the arc
    /// began). The G-code E and the applied live offset change only once
    /// the move is queued.
    fn linear(
        &mut self,
        m: &Machine,
        xyz: [Option<f64>; 3],
        e: Option<f64>,
        absolute: bool,
        relative_e: bool,
        u: [f64; 3],
    ) -> Result<(), MachineError> {
        let l = self.plan_linear(m, xyz, e, absolute, relative_e, u)?;
        if l.moves() {
            m.queue_move(l.target, l.e, l.speed)
                .map_err(|err| self.name_the_hop(err))?;
        }
        self.linear_queued(&l);
        Ok(())
    }

    /// The machine move of [`Self::linear`]; changes nothing.
    fn plan_linear(
        &self,
        m: &Machine,
        xyz: [Option<f64>; 3],
        e: Option<f64>,
        absolute: bool,
        relative_e: bool,
        u: [f64; 3],
    ) -> Result<Linear, MachineError> {
        let q = m.queued_pose()?;
        let homed = m.homed();
        let mut target = [None; 3];
        let mut unhomed = String::new();
        // The live offset: a move naming any of X/Y/Z carries the
        // change on all three (user decision 2026-12-03); an
        // unnamed axis moves by the change alone, if homed.
        let names_xyz = xyz.iter().any(Option::is_some);
        let mut applied = self.offset_applied;
        for a in Axis::ALL {
            let i = a.index();
            let du = u[i] - self.offset_applied[i];
            if let Some(v) = xyz[i] {
                if absolute {
                    // The z-hop stays on until G11 (G1 and every arc
                    // chord: the hop is added here and nowhere else).
                    let hop = if i == 2 { self.hop } else { 0.0 };
                    target[i] = Some(v + self.offset[i] + u[i] + hop);
                    applied[i] = u[i];
                } else if homed[i] {
                    target[i] = Some(q[i] + v + du);
                    applied[i] = u[i];
                } else {
                    unhomed.push_str(&a.name().to_uppercase());
                }
            } else if names_xyz && du != 0.0 && homed[i] {
                target[i] = Some(q[i] + du);
                applied[i] = u[i];
            }
        }
        if !unhomed.is_empty() {
            return Err(MachineError::NotHomed { axes: unhomed });
        }
        let has_xyz = (0..3).any(|i| target[i].is_some_and(|t| (t - q[i]).abs() > 1e-12));
        // The factors as they are now, once for this move: a change
        // applies from the next move planned (the next chord in an arc).
        let f = self.factors.get();
        // Delta in G-code space; the machine moves it times the flow
        // factor (extrusion with X/Y/Z motion only).
        let delta = e.map(|v| if relative_e { v } else { v - self.e });
        let e_target = delta.map(|d| {
            let flow = if has_xyz && d > 0.0 {
                f.flow_ratio()
            } else {
                1.0
            };
            q[3] + d * flow
        });
        Ok(Linear {
            target,
            e: e_target,
            speed: self.feed / 60.0 * if has_xyz { f.speed_ratio() } else { 1.0 },
            applied,
            delta,
        })
    }

    /// `l` (or its first piece) is queued.
    fn linear_queued(&mut self, l: &Linear) {
        if l.moves() {
            self.moves += 1;
            self.offset_applied = l.applied;
        }
        if let Some(d) = l.delta {
            self.e += d;
        }
    }

    /// G2/G3, first half: the arc from the queued logical position, cut
    /// into chords ([`arc::plan`]), each to be queued by [`Self::arc_step`]
    /// as an absolute G1 with its share of the E delta (by chord length).
    /// Z, when given, goes linearly along the sweep (a helix). Everything
    /// that can be checked before queueing is checked here (X/Y homed, the
    /// geometry, every chord end inside the axis limits with the live
    /// offset taken now, once for the whole arc), so a malformed arc
    /// queues nothing and changes no modal state, F included. F takes the
    /// line's value here, once the checks passed.
    pub(crate) fn arc_begin(
        &mut self,
        m: &Machine,
        xyz: [Option<f64>; 3],
        e: Option<f64>,
        feed: Option<f64>,
        centre: arc::Centre,
        clockwise: bool,
    ) -> Result<ArcRun, MachineError> {
        // The job runner calls this directly, not through `execute`: a
        // drop since the last command forgets the retraction state here
        // too, so no chord is computed from a stale hop.
        self.forget_dropped_retraction(m);
        let name = if clockwise { "G2" } else { "G3" };
        let homed = m.homed();
        let mut unhomed = String::new();
        for a in Axis::ALL {
            let i = a.index();
            if (i < 2 || xyz[i].is_some()) && !homed[i] {
                unhomed.push_str(&a.name().to_uppercase());
            }
        }
        if !unhomed.is_empty() {
            return Err(MachineError::NotHomed { axes: unhomed });
        }
        let q = m.queued_pose()?;
        // The logical start: without the z-hop, which `linear` adds to
        // every chord's Z.
        let start: [f64; 3] = std::array::from_fn(|i| self.logical(&q, i));
        let end: [f64; 3] = std::array::from_fn(|i| match xyz[i] {
            Some(v) if self.absolute => v,
            Some(v) => start[i] + v,
            None => start[i],
        });
        let chords = arc::plan([start[0], start[1]], [end[0], end[1]], centre, clockwise)
            .map_err(|e| MachineError::Refused(format!("{name}: {e}")))?;
        let n = chords.points.len();
        let z_at = |k: usize| {
            xyz[2].map(|_| {
                if k == n {
                    end[2]
                } else {
                    start[2] + (end[2] - start[2]) * k as f64 / n as f64
                }
            })
        };
        // Every chord end in the machine frame inside the limits (the
        // chords are straight, so the whole path is).
        let cfg = m.config();
        let u = self.gcode_offset.get();
        if self.hop > 0.0 && xyz[2].is_some() {
            // While hopped, the end Z first (Z is linear along the sweep,
            // so the end is the extreme), so the refusal names the hop
            // and the commanded Z.
            let ac = cfg.axis(Axis::Z);
            let t = end[2] + self.offset[2] + u[2] + self.hop;
            if !t.is_finite() || t < ac.min || t > ac.max {
                let err = MachineError::OutOfLimits {
                    axis: Axis::Z,
                    value: t,
                    min: ac.min,
                    max: ac.max,
                };
                return Err(self.name_the_hop(err));
            }
        }
        for (k, p) in chords.points.iter().enumerate() {
            for (i, v) in [Some(p[0]), Some(p[1]), z_at(k + 1)]
                .into_iter()
                .enumerate()
            {
                let Some(v) = v else { continue };
                let a = Axis::ALL[i];
                let ac = cfg.axis(a);
                let hop = if i == 2 { self.hop } else { 0.0 };
                let t = v + self.offset[i] + u[i] + hop;
                if !t.is_finite() || t < ac.min || t > ac.max {
                    return Err(MachineError::OutOfLimits {
                        axis: a,
                        value: t,
                        min: ac.min,
                        max: ac.max,
                    });
                }
            }
        }
        // E: the G-code delta, shared by chord length (Z included).
        let relative_e = self.relative_e || !self.absolute;
        let total_e = e.map(|v| if relative_e { v } else { v - self.e });
        let mut lengths = Vec::with_capacity(n);
        let mut prev = start;
        for (k, p) in chords.points.iter().enumerate() {
            let z = z_at(k + 1).unwrap_or(start[2]);
            lengths.push((p[0] - prev[0]).hypot(p[1] - prev[1]).hypot(z - prev[2]));
            prev = [p[0], p[1], z];
        }
        let path: f64 = lengths.iter().sum();
        let mut done = 0.0;
        let mut given = 0.0;
        let mut chord_list = Vec::with_capacity(n);
        for (k, p) in chords.points.iter().enumerate() {
            done += lengths[k];
            let share = total_e.map(|t| {
                let upto = if k + 1 == n || path <= 0.0 {
                    t
                } else {
                    t * done / path
                };
                let d = upto - given;
                given = upto;
                d
            });
            chord_list.push(([Some(p[0]), Some(p[1]), z_at(k + 1)], share));
        }
        // The G-code E lands exactly where the line says.
        let final_e = total_e.map(|t| match e {
            Some(v) if !relative_e => v,
            _ => self.e + t,
        });
        let old_feed = self.feed;
        if let Some(f) = feed {
            self.feed = f;
        }
        Ok(ArcRun {
            chords: chord_list,
            next: 0,
            offset: u,
            final_e,
            old_feed,
        })
    }

    /// G2/G3, second half: queue the next chord of `run`; `Ok(true)` while
    /// chords remain. After the last one the G-code E is exactly the
    /// commanded value. A refusal (the machine's checks run again on every
    /// chord: the cold-extrusion guard, a fault) leaves the chords before
    /// it queued, with the position, applied offset and E they reached; a
    /// refusal of the first chord also restores F (nothing was queued), a
    /// later one keeps the line's F, as the queued chords ran at it. A
    /// caller that stops stepping (a cancelled job) leaves the same state.
    pub(crate) fn arc_step(&mut self, m: &Machine, run: &mut ArcRun) -> Result<bool, MachineError> {
        let Some(&(target, share)) = run.chords.get(run.next) else {
            return Ok(false);
        };
        // As in `arc_begin`: a drop between chords (the job runner serves
        // console lines there) forgets the retraction state before the
        // next chord adds the hop.
        self.forget_dropped_retraction(m);
        let r = self.linear(m, target, share, true, true, run.offset);
        self.forget_dropped_retraction(m);
        if let Err(err) = r {
            if run.next == 0 {
                self.feed = run.old_feed;
            }
            return Err(err);
        }
        run.next += 1;
        if run.next < run.chords.len() {
            return Ok(true);
        }
        if let Some(v) = run.final_e {
            self.e = v;
        }
        Ok(false)
    }

    /// A Z limit refusal of a move made while hopped names the hop, but
    /// only when the hop is the cause: the move ends above the Z maximum
    /// and would be inside it without the hop (K-428). The machine Z is
    /// given with the hop included, not as G-code Z plus the hop, which
    /// would not add up under a `G92` or G-code offset. Any other Z limit
    /// refusal (below the minimum, or over the maximum even without the
    /// hop) stays the plain limit error.
    fn name_the_hop(&self, e: MachineError) -> MachineError {
        match e {
            MachineError::OutOfLimits {
                axis: kiseki_config::Axis::Z,
                value,
                min,
                max,
            } if self.hop > 0.0
                && value > max
                && value - self.hop <= max
                && value - self.hop >= min =>
            {
                MachineError::Refused(format!(
                    "the move ends at machine Z {value:.3} with the {} mm z-hop of G10 included, \
                     above the axis limits {min}..{max}; it fits without the hop, which stays until G11",
                    self.hop
                ))
            }
            e => e,
        }
    }

    /// The active toolhead's extruder's firmware retraction settings, or
    /// why there are none.
    fn retraction(m: &Machine, cmd: &str) -> Result<kiseki_config::RetractionConfig, MachineError> {
        let Some(x) = m.active_toolhead().and_then(|t| t.extruder.as_ref()) else {
            return Err(MachineError::Refused(format!(
                "{cmd}: no extruder in the printer config"
            )));
        };
        x.retraction.ok_or_else(|| {
            MachineError::Refused(format!(
                "{cmd}: firmware retraction is not configured: add `retraction {{ length <mm>; speed <mm/s>; }}` to `extruder` in the printer config, or turn firmware retraction off in the slicer (`--unknown` and `ignore=` do not skip G10/G11)"
            ))
        })
    }

    /// G10: retract by the config's `length` (an extrude-only move), then
    /// raise Z by `z-hop`. A no-op while retracted. A hop needs Z homed
    /// (checked before anything is queued).
    fn retract(&mut self, m: &Machine) -> Result<Option<String>, MachineError> {
        let r = Self::retraction(m, "G10")?;
        if self.retracted {
            return Ok(None);
        }
        if r.z_hop > 0.0 && !m.homed()[2] {
            return Err(MachineError::NotHomed { axes: "Z".into() });
        }
        let q = m.queued_pose()?;
        m.queue_move([None; 3], Some(q[3] - r.length), r.speed)?;
        self.moves += 1;
        self.retracted = true;
        if r.z_hop > 0.0 {
            let speed = m.config().axes[2].max_velocity;
            m.queue_move([None, None, Some(q[2] + r.z_hop)], None, speed)?;
            self.moves += 1;
            self.hop = r.z_hop;
        }
        Ok(None)
    }

    /// G11: lower Z by the hop, then push `length` plus
    /// `unretract-extra-length` back (an extrude-only move). A no-op when
    /// not retracted.
    fn unretract(&mut self, m: &Machine) -> Result<Option<String>, MachineError> {
        let r = Self::retraction(m, "G11")?;
        if !self.retracted {
            return Ok(None);
        }
        if self.hop > 0.0 {
            let q = m.queued_pose()?;
            let speed = m.config().axes[2].max_velocity;
            m.queue_move([None, None, Some(q[2] - self.hop)], None, speed)?;
            self.moves += 1;
            self.hop = 0.0;
        }
        let q = m.queued_pose()?;
        m.queue_move(
            [None; 3],
            Some(q[3] + r.length + r.unretract_extra_length),
            r.unretract_speed,
        )?;
        self.moves += 1;
        self.retracted = false;
        Ok(None)
    }

    /// After a failed homing-type command (G28, `STALLGUARD_TUNE`): clear
    /// the per-axis G-code state (G92 offset, applied offset, and the
    /// z-hop for Z) of every axis the command unhomed. `was` and `now`
    /// are the homed state before and after. An axis the command moves
    /// itself (`commanded`) is cleared when it is unhomed afterwards, also
    /// if it was already unhomed before (it moved, or may have), unless
    /// the command was `refused` (nothing moved, nothing changes); any
    /// other axis only when it went from homed to unhomed (a fault, or
    /// G28's every-axis rule).
    fn clear_unhomed(
        &mut self,
        was: [bool; 3],
        now: [bool; 3],
        commanded: [bool; 3],
        refused: bool,
    ) {
        for j in 0..3 {
            if !now[j] && (was[j] || (commanded[j] && !refused)) {
                self.offset[j] = 0.0;
                self.offset_applied[j] = 0.0;
                if j == Axis::Z.index() {
                    self.hop = 0.0;
                }
            }
        }
    }

    /// Save the live Z offset in the tap's `adjust`
    /// ([`Machine::save_tap_offset`]) and take it off the live one. The
    /// G-code position stays, and so does the nozzle's height at it.
    pub fn save_tap_offset(
        &mut self,
        m: &Machine,
    ) -> Result<kiseki_machine::SavedOffset, MachineError> {
        m.wait_idle()?;
        let z = self.gcode_offset.get()[2];
        let r = m.save_tap_offset(z)?;
        self.gcode_offset.take_z(z);
        if r.shifted {
            // Z's reference took the offset over, applied by a move or not.
            self.offset_applied[2] -= z;
        }
        Ok(r)
    }

    /// `SET_GCODE_OFFSET MOVE=1`: queue a move of just the offset change
    /// not yet applied (machine-frame delta, current feed; the planner caps
    /// it by the axis limits).
    fn check_offset_move_homed(&self, m: &Machine, u: [f64; 3]) -> Result<(), MachineError> {
        let homed = m.homed();
        let mut unhomed = String::new();
        for a in Axis::ALL {
            let i = a.index();
            if u[i] - self.offset_applied[i] != 0.0 && !homed[i] {
                unhomed.push_str(&a.name().to_uppercase());
            }
        }
        if unhomed.is_empty() {
            Ok(())
        } else {
            Err(MachineError::NotHomed { axes: unhomed })
        }
    }

    fn move_offset_change(&mut self, m: &Machine) -> Result<(), MachineError> {
        let u = self.gcode_offset.get();
        let q = m.queued_pose()?;
        let homed = m.homed();
        let mut target = [None; 3];
        let mut unhomed = String::new();
        for a in Axis::ALL {
            let i = a.index();
            let du = u[i] - self.offset_applied[i];
            if du != 0.0 {
                if homed[i] {
                    target[i] = Some(q[i] + du);
                } else {
                    unhomed.push_str(&a.name().to_uppercase());
                }
            }
        }
        if !unhomed.is_empty() {
            return Err(MachineError::NotHomed { axes: unhomed });
        }
        if target.iter().any(Option::is_some) {
            m.queue_move(target, None, self.feed / 60.0)?;
            self.moves += 1;
        }
        self.offset_applied = u;
        Ok(())
    }

    /// `TEMPERATURE_WAIT` outside a job (the job runner drives its own
    /// loop): the machine's range wait with the fixed deadline
    /// ([`kiseki_machine::RANGE_WAIT_MAX`], the drain of queued motion
    /// included), polled on the machine clock. Each poll looks at the
    /// machine abort flag, the state and faults first; [`Self::macro_check`]
    /// (the daemon's `machine.abort` mark, its shutdown) is asked before
    /// every poll, inside the wait, unless the machine abort is already
    /// raised (the poll then reports it as `aborted`). An abort or a stop
    /// from the check ends the wait as an aborted heat wait does
    /// (docs/thermal.md): every heater off, an error, no fault. The poll
    /// that sees the abort consumes the flag and the stop it caused in
    /// queued motion; an abort raised before the wait began (its drain
    /// then fails with that stop) is consumed here the same way.
    fn wait_range(
        &self,
        m: &Machine,
        source: TemperatureSource,
        minimum: f64,
        maximum: Option<f64>,
    ) -> Result<(), MachineError> {
        let clk = m.clock().clone();
        let stopped = |src: &TemperatureSource, why: &str| {
            let _ = m.turn_off_heaters();
            MachineError::Thermal(format!(
                "wait for {} {why}; every heater turned off",
                source_text(src)
            ))
        };
        let mut w = match m.begin_temperature_range(
            source.clone(),
            minimum,
            maximum,
            kiseki_machine::RANGE_WAIT_MAX,
        ) {
            Ok(w) => w,
            // Only the drain's stop is the abort's own;
            // a refused name or range, a bad state or a fault is reported
            // as itself.
            Err(MachineError::Stopped(_)) if m.abort_raised() => {
                m.clear_abort_after_command();
                return Err(stopped(&source, "aborted"));
            }
            Err(e) => return Err(e),
        };
        loop {
            if !m.abort_raised()
                && let Some(Err(e)) = self.macro_check.as_ref().map(|c| (c.0)())
            {
                return Err(stopped(w.source(), &format!("stopped ({e})")));
            }
            match m.poll_temperature_range(&mut w) {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => {}
                Err(_) if w.aborted() => return Err(stopped(w.source(), "aborted")),
                Err(e) => return Err(e),
            }
            clk.sleep(w.sleep_for(clk.now()));
        }
    }

    /// The first half of M109/M190: flush motion, then set the target
    /// (thermal control keeps running on the machine threads). Returns the
    /// heater and the wait to do (`None`: no wait needed: target 0, or
    /// `S` already reached). [`Interpreter::execute`] then waits with
    /// [`Machine::wait_temperature`]; the job runner waits itself so it can
    /// pause and cancel meanwhile.
    pub fn begin_wait(
        &mut self,
        m: &Machine,
        bed: bool,
        target: f64,
        any: bool,
    ) -> Result<Option<(String, kiseki_machine::TempWait)>, MachineError> {
        let name = heater_name(m, bed)?;
        self.begin_wait_on(m, name, target, any)
    }

    /// [`Interpreter::begin_wait`] on the heater `name` (the one
    /// [`temp_heater`] chose).
    pub fn begin_wait_on(
        &mut self,
        m: &Machine,
        name: String,
        target: f64,
        any: bool,
    ) -> Result<Option<(String, kiseki_machine::TempWait)>, MachineError> {
        m.wait_idle()?;
        m.set_temperature(&name, target)?;
        if target <= 0.0 {
            return Ok(None);
        }
        let now = m
            .temperatures()
            .into_iter()
            .find(|h| h.name == name)
            .and_then(|h| h.temp);
        // The wait follows the heater's kind, not the command (M109 on a
        // heater of kind "bed" waits as for a bed).
        let bed_like = m
            .config()
            .heaters
            .iter()
            .find(|h| h.name == name)
            .is_none_or(|h| h.kind.bed_like());
        let w = kiseki_machine::TempWait::for_heater(bed_like);
        Ok((any || now.is_none_or(|t| t < target - w.tolerance)).then_some((name, w)))
    }

    /// Parse and execute one line (`line_no` for messages).
    pub fn run_line(
        &mut self,
        m: &Machine,
        line: &str,
        line_no: usize,
    ) -> Result<Option<String>, GcodeError> {
        if let Some((def, args)) = macros::called(&m.config().macros, line) {
            let args = args.map_err(|msg| GcodeError::Macro {
                line: line_no,
                msg,
                source: None,
            })?;
            return self.run_macro(m, def, &args, line_no);
        }
        let Some(c) = plugin::parse_line_with(&m.config(), line)
            .map_err(|msg| GcodeError::Parse { line: line_no, msg })?
        else {
            return Ok(None);
        };
        self.lines += 1;
        self.execute(m, c).map_err(|source| GcodeError::Machine {
            line: line_no,
            source,
        })
    }

    /// Run a macro to its end through this interpreter (a console line, a
    /// `gcode.batch` line, a line of [`Interpreter::run`]): each line it
    /// yields is parsed and executed as a file line; [`Self::macro_check`]
    /// is asked between steps. Returns the output (lines' replies and
    /// `ECHO`s); `PROGRESS` is ignored here (it counts in a job).
    pub fn run_macro(
        &mut self,
        m: &Machine,
        def: std::sync::Arc<kiseki_config::macros::MacroDef>,
        args: &[Arg],
        line_no: usize,
    ) -> Result<Option<String>, GcodeError> {
        let fail = |msg: String, source: Option<MachineError>| GcodeError::Macro {
            line: line_no,
            msg,
            source: source.map(Box::new),
        };
        let mut run =
            macros::MacroRun::start(def, args, m, self, "none").map_err(|e| fail(e, None))?;
        let mut out = Vec::new();
        let was_stopped = macros::is_stopped(m);
        loop {
            // Before every step (each `next` does one): the caller's check
            // (the daemon: `machine.abort`, shutdown), then the machine (a
            // fault or an emergency stop ends the macro even inside a loop
            // with no command lines).
            let stop = match &self.macro_check {
                Some(c) => (c.0)().err(),
                None => None,
            }
            .or_else(|| macros::machine_stop(m, was_stopped));
            if let Some(e) = stop {
                let at = run.location();
                run.unwind(self);
                return Err(fail(format!("{at}: {e}"), None));
            }
            let r = match run.next(m, self, "none") {
                Ok(None) => break,
                Ok(Some(y @ (macros::Yield::Line(_) | macros::Yield::Command(..)))) => {
                    match y.parsed() {
                        None => Ok(()),
                        Some((t, Err(msg))) => Err((format!("{t}: {msg}"), None)),
                        Some((_, Ok(None))) => Ok(()),
                        Some((t, Ok(Some(c)))) => {
                            self.lines += 1;
                            match self.execute(m, c) {
                                Ok(s) => {
                                    out.extend(s);
                                    Ok(())
                                }
                                Err(e) => Err((format!("{t}: {e}"), Some(e))),
                            }
                        }
                    }
                }
                Ok(Some(macros::Yield::Echo(s))) => {
                    out.push(s);
                    Ok(())
                }
                Ok(Some(macros::Yield::Progress(..) | macros::Yield::Step)) => Ok(()),
                Err(e) => Err((e, None)),
            };
            if let Err((msg, source)) = r {
                let at = run.location();
                run.unwind(self);
                return Err(fail(format!("{at}: {msg}"), source));
            }
        }
        Ok((!out.is_empty()).then(|| out.join("\n")))
    }

    /// Run every line of `input`, stopping at the first error; output
    /// (M114, warnings) goes to `out`. On an error the motion queued before
    /// it still runs to its end at rest (unless the machine faulted) before
    /// this returns; at the end every queued move has run.
    pub fn run(
        &mut self,
        m: &Machine,
        input: impl BufRead,
        mut out: impl FnMut(&str),
    ) -> Result<usize, GcodeError> {
        for (i, line) in input.lines().enumerate() {
            match self.run_line(m, &line?, i + 1) {
                Ok(Some(s)) => out(&s),
                Ok(None) => {}
                Err(e) => {
                    let _ = m.wait_idle();
                    return Err(e);
                }
            }
        }
        m.wait_idle().map_err(|source| GcodeError::Machine {
            line: self.lines,
            source,
        })?;
        Ok(self.lines)
    }
}

/// What a G-code run took.
#[derive(Debug, Clone)]
pub struct RunStats {
    /// Lines read.
    pub lines: usize,
    /// Machine (simulated, for a virtual clock) time.
    pub simulated: Duration,
    /// Wall-clock time.
    pub wall: Duration,
    /// The first error, if the run stopped on one (its line is in it).
    pub error: Option<String>,
}

impl RunStats {
    /// Simulated time per wall-clock time.
    pub fn speedup(&self) -> f64 {
        self.simulated.as_secs_f64() / self.wall.as_secs_f64().max(1e-9)
    }
}

impl std::fmt::Display for RunStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} lines; machine time {:.3} s, wall {:.3} s ({:.1}x)",
            self.lines,
            self.simulated.as_secs_f64(),
            self.wall.as_secs_f64(),
            self.speedup()
        )?;
        if let Some(e) = &self.error {
            write!(f, "; stopped: {e}")?;
        }
        Ok(())
    }
}

impl Interpreter {
    /// [`Interpreter::run`], measuring the machine's time (virtual for a
    /// simulated printer) and the wall-clock time. An error ends the run
    /// and is reported in [`RunStats::error`].
    // The wall-clock time is measured, never waited on.
    #[allow(clippy::disallowed_methods)]
    pub fn run_timed(
        &mut self,
        m: &Machine,
        input: impl BufRead,
        out: impl FnMut(&str),
    ) -> RunStats {
        let (t0, w0) = (m.clock().now(), std::time::Instant::now());
        let r = self.run(m, input, out);
        RunStats {
            lines: self.lines,
            simulated: m.clock().elapsed(t0),
            wall: w0.elapsed(),
            error: r.err().map(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_machine::ProbeMethod;

    #[test]
    fn coarse_check_lines_say_passed_or_failed() {
        let ev = |residual| kiseki_machine::ZTiltEvent::CoarseChecked {
            step: 1,
            residual,
            limit: 0.27,
        };
        assert_eq!(
            format_ztilt_event(&ev(0.0004)),
            "z-tilt: coarse step 1 check: the bed moved as the pivots predict within 0.0004 mm (limit 0.2700 mm)"
        );
        assert_eq!(
            format_ztilt_event(&ev(1.002)),
            "z-tilt: coarse step 1 check FAILED: the bed moved unlike the pivots' prediction, off by 1.0020 mm (limit 0.2700 mm)"
        );
    }

    #[test]
    fn set_fan_parses() {
        assert_eq!(
            parse_line("SET_FAN_SPEED FAN=exhaust SPEED=0.5").unwrap(),
            Some(Command::NamedFan {
                name: "exhaust".into(),
                duty: 0.5
            })
        );
        assert_eq!(
            parse_line("set_fan_speed speed=1 fan=bay-fan ; c").unwrap(),
            Some(Command::NamedFan {
                name: "bay-fan".into(),
                duty: 1.0
            })
        );
        for bad in [
            "SET_FAN_SPEED",
            "SET_FAN_SPEED FAN=x",
            "SET_FAN_SPEED SPEED=0.5",
            "SET_FAN_SPEED FAN=x SPEED=1.5",
            "SET_FAN_SPEED FAN=x SPEED=-0.1",
            "SET_FAN_SPEED FAN=x SPEED=nan",
            "SET_FAN_SPEED FAN=x FAN=y SPEED=1",
            "SET_FAN_SPEED FAN=x SPEED=1 INDEX=2",
            "SET_FAN_SPEED FAN=x 1",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn heater_builtins_parse() {
        use kiseki_machine::TemperatureSource as S;
        assert_eq!(
            parse_line("SET_HEATER_TEMPERATURE HEATER=chamber_heat TARGET=45").unwrap(),
            Some(Command::NamedHeater {
                name: "chamber_heat".into(),
                target: 45.0
            })
        );
        // Command and keys in any case; the name exact, bare or quoted.
        assert_eq!(
            parse_line("set_heater_temperature target=0 heater=\"Bed X\"").unwrap(),
            Some(Command::NamedHeater {
                name: "Bed X".into(),
                target: 0.0
            })
        );
        let wait = |src: S, minimum: f64, maximum: Option<f64>| {
            Some(Command::TemperatureWait {
                source: src,
                minimum,
                maximum,
            })
        };
        assert_eq!(
            parse_line("TEMPERATURE_WAIT SENSOR=chamber MINIMUM=20 MAXIMUM=30").unwrap(),
            wait(S::Sensor("chamber".into()), 20.0, Some(30.0))
        );
        assert_eq!(
            parse_line("TEMPERATURE_WAIT HEATER=bed MAXIMUM=40").unwrap(),
            wait(S::Heater("bed".into()), 0.0, Some(40.0))
        );
        // Omitted bounds: at least 0, no upper bound; equal bounds; negative.
        assert_eq!(
            parse_line("TEMPERATURE_WAIT SENSOR=c").unwrap(),
            wait(S::Sensor("c".into()), 0.0, None)
        );
        assert_eq!(
            parse_line("TEMPERATURE_WAIT SENSOR=c MINIMUM=25 MAXIMUM=25").unwrap(),
            wait(S::Sensor("c".into()), 25.0, Some(25.0))
        );
        assert_eq!(
            parse_line("TEMPERATURE_WAIT SENSOR=c MINIMUM=-10 MAXIMUM=-5").unwrap(),
            wait(S::Sensor("c".into()), -10.0, Some(-5.0))
        );
        assert_eq!(
            parse_line("TURN_OFF_HEATERS").unwrap(),
            Some(Command::TurnOffHeaters)
        );
        assert_eq!(
            parse_line("turn_off_heaters ; all").unwrap(),
            Some(Command::TurnOffHeaters)
        );
        let err = |l: &str| parse_line(l).unwrap_err();
        assert_eq!(
            err("TEMPERATURE_WAIT SENSOR=a HEATER=b"),
            "TEMPERATURE_WAIT: supply exactly one of SENSOR or HEATER"
        );
        assert_eq!(
            err("TEMPERATURE_WAIT MINIMUM=1"),
            "TEMPERATURE_WAIT: supply exactly one of SENSOR or HEATER"
        );
        assert!(err("TEMPERATURE_WAIT SENSOR=a MINIMUM=5 MAXIMUM=4").contains("above MAXIMUM"));
        assert!(err("TEMPERATURE_WAIT SENSOR=a MAXIMUM=-1").contains("above MAXIMUM"));
        assert!(err("SET_HEATER_TEMPERATURE HEATER=a TARGET=-1").contains("0 (off) or above"));
        assert!(err("SET_HEATER_TEMPERATURE HEATER=a TARGET=\"5\"").contains("without quotes"));
        assert!(err("TURN_OFF_HEATERS HEATER=bed").contains("takes no parameters"));
        for bad in [
            "SET_HEATER_TEMPERATURE",
            "SET_HEATER_TEMPERATURE HEATER=a",
            "SET_HEATER_TEMPERATURE TARGET=5",
            "SET_HEATER_TEMPERATURE HEATER= TARGET=5",
            "SET_HEATER_TEMPERATURE HEATER=\"\" TARGET=5",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=nan",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=inf",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=-inf",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=true",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=hot",
            "SET_HEATER_TEMPERATURE HEATER=a heater=b TARGET=5",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=5 TARGET=6",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=5 SPEED=1",
            "SET_HEATER_TEMPERATURE a 5",
            "SET_HEATER_TEMPERATURE HEATER=a TARGET=5 extra",
            "TEMPERATURE_WAIT SENSOR=a SENSOR=b",
            "TEMPERATURE_WAIT SENSOR=a sensor=b",
            "TEMPERATURE_WAIT SENSOR=",
            "TEMPERATURE_WAIT SENSOR=a MINIMUM=",
            "TEMPERATURE_WAIT SENSOR=a MAXIMUM=inf",
            "TEMPERATURE_WAIT SENSOR=a MINIMUM=NaN",
            "TEMPERATURE_WAIT SENSOR=a MINIMUM=\"20\"",
            "TEMPERATURE_WAIT SENSOR=a MAXIMUM=false",
            "TEMPERATURE_WAIT SENSOR=a TARGET=5",
            "TEMPERATURE_WAIT chamber",
            "TURN_OFF_HEATERS 1",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn heater_builtins_typed_values() {
        use kiseki_config::macros::{Num, Value};
        let a = |k: &str, v: ArgValue| Arg {
            key: Some(k.into()),
            value: v,
        };
        let num = |x: &str| ArgValue::Typed(Value::Number(Num::parse(x).unwrap()));
        // A typed number and a typed string name: as the line would be.
        assert_eq!(
            parse_call(
                "SET_HEATER_TEMPERATURE",
                &[
                    a("HEATER", ArgValue::Typed(Value::Str("bed".into()))),
                    a("TARGET", num("60.5")),
                ]
            )
            .unwrap(),
            Command::NamedHeater {
                name: "bed".into(),
                target: 60.5
            }
        );
        // A typed string or boolean for a number is never coerced.
        for v in [
            ArgValue::Typed(Value::Str("60".into())),
            ArgValue::Typed(Value::Bool(true)),
            ArgValue::Quoted("60".into()),
        ] {
            let e = parse_call(
                "SET_HEATER_TEMPERATURE",
                &[
                    a("HEATER", ArgValue::Text("bed".into())),
                    a("TARGET", v.clone()),
                ],
            )
            .unwrap_err();
            assert!(
                e.starts_with("SET_HEATER_TEMPERATURE: TARGET"),
                "{v:?}: {e}"
            );
        }
        // A typed number is not a name.
        assert!(
            parse_call("TEMPERATURE_WAIT", &[a("SENSOR", num("1"))])
                .unwrap_err()
                .contains("SENSOR is a name")
        );
    }

    #[test]
    fn parses_the_shaping_commands() {
        use kiseki_config::ShaperKind;
        assert_eq!(
            parse_line("M900 K0.045").unwrap(),
            Some(Command::PressureAdvance {
                advance: Some(0.045),
                smooth_time: None
            })
        );
        assert!(parse_line("M900").is_err());
        assert!(parse_line("M900 S1").is_err());
        assert_eq!(
            parse_line("set_pressure_advance advance=0.03 SMOOTH_TIME=0.02 ; note").unwrap(),
            Some(Command::PressureAdvance {
                advance: Some(0.03),
                smooth_time: Some(0.02)
            })
        );
        assert_eq!(
            parse_line("SET_INPUT_SHAPER AXIS=y TYPE=MZV FREQUENCY=37.5 DAMPING=0.08").unwrap(),
            Some(Command::InputShaper {
                axis: Some(Axis::Y),
                kind: Some(Some(ShaperKind::Mzv)),
                frequency: Some(37.5),
                damping: Some(0.08)
            })
        );
        assert_eq!(
            parse_line("SET_INPUT_SHAPER TYPE=none").unwrap(),
            Some(Command::InputShaper {
                axis: None,
                kind: Some(None),
                frequency: None,
                damping: None
            })
        );
        for bad in [
            "SET_INPUT_SHAPER AXIS=Z TYPE=zv",
            "SET_INPUT_SHAPER TYPE=ei FREQUENCY=40",
            "SET_INPUT_SHAPER SHAPER_FREQ_X=40",
            "SET_INPUT_SHAPER FREQUENCY",
            "SET_PRESSURE_ADVANCE ADVANCE=abc",
            "SET_PRESSURE_ADVANCE EXTRUDER=extruder",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_set_tmc_field() {
        use kiseki_machine::TmcField;
        let want = |stepper: &str, value| {
            Some(Command::SetTmcField {
                stepper: stepper.into(),
                field: TmcField::Toff,
                value,
            })
        };
        assert_eq!(
            parse_line("SET_TMC_FIELD STEPPER=belt-x FIELD=toff VALUE=0").unwrap(),
            want("belt-x", 0)
        );
        // Keys and the field name in any case, any order; a quoted name.
        assert_eq!(
            parse_line("set_tmc_field value=15 field=TOFF stepper=\"stepper z\"").unwrap(),
            want("stepper z", 15)
        );
        for (bad, says) in [
            ("SET_TMC_FIELD", "required"),
            ("SET_TMC_FIELD STEPPER=a FIELD=toff", "required"),
            ("SET_TMC_FIELD STEPPER=a VALUE=1", "required"),
            (
                "SET_TMC_FIELD STEPPER=a FIELD=hstrt VALUE=1",
                "FIELD `hstrt` is not supported (supported: toff)",
            ),
            ("SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=16", "0..=15"),
            ("SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=-1", "0..=15"),
            (
                "SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=1.5",
                "whole number",
            ),
            ("SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=x", "whole number"),
            ("SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=\"3\"", "VALUE"),
            (
                "SET_TMC_FIELD STEPPER=a STEPPER=b FIELD=toff VALUE=1",
                "twice",
            ),
            ("SET_TMC_FIELD STEPPER= FIELD=toff VALUE=1", "empty"),
            (
                "SET_TMC_FIELD STEPPER=a FIELD=toff VALUE=1 SPEED=2",
                "unexpected",
            ),
        ] {
            let e = parse_line(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn parses_stallguard_tune() {
        assert_eq!(
            parse_line("STALLGUARD_TUNE AXIS=x").unwrap(),
            Some(Command::StallGuardTune {
                axis: Axis::X,
                distance: None
            })
        );
        assert_eq!(
            parse_line("stallguard_tune axis=Y distance=-40").unwrap(),
            Some(Command::StallGuardTune {
                axis: Axis::Y,
                distance: Some(-40.0)
            })
        );
        for bad in [
            "STALLGUARD_TUNE",
            "STALLGUARD_TUNE AXIS=E",
            "STALLGUARD_TUNE AXIS=X DISTANCE=0",
            "STALLGUARD_TUNE AXIS=X DISTANCE=abc",
            "STALLGUARD_TUNE AXIS=X AXIS=Y",
            "STALLGUARD_TUNE AXIS=X SPEED=40",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_load_cell_calibrate_delay() {
        assert_eq!(
            parse_line("LOAD_CELL_CALIBRATE_DELAY").unwrap(),
            Some(Command::LoadCellCalibrateDelay {
                samples: kiseki_machine::CALIBRATE_DELAY_SAMPLES
            })
        );
        assert_eq!(
            parse_line("load_cell_calibrate_delay samples=3").unwrap(),
            Some(Command::LoadCellCalibrateDelay { samples: 3 })
        );
        for bad in [
            "LOAD_CELL_CALIBRATE_DELAY SAMPLES=0",
            "LOAD_CELL_CALIBRATE_DELAY SAMPLES=2",
            "LOAD_CELL_CALIBRATE_DELAY SAMPLES=51",
            "LOAD_CELL_CALIBRATE_DELAY SAMPLES=2.5",
            "LOAD_CELL_CALIBRATE_DELAY SAMPLES=1 SAMPLES=2",
            "LOAD_CELL_CALIBRATE_DELAY SPEED=1",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_load_cell_read() {
        assert_eq!(
            parse_line("LOAD_CELL_READ").unwrap(),
            Some(Command::LoadCellRead {
                load_cell: None,
                seconds: LOAD_CELL_READ_DEFAULT_S
            })
        );
        assert_eq!(
            parse_line("load_cell_read seconds=30 load_cell=\"nozzle\"").unwrap(),
            Some(Command::LoadCellRead {
                load_cell: Some("nozzle".into()),
                seconds: 30.0
            })
        );
        for bad in [
            "LOAD_CELL_READ SECONDS=0",
            "LOAD_CELL_READ SECONDS=-1",
            "LOAD_CELL_READ SECONDS=121",
            "LOAD_CELL_READ SECONDS=abc",
            "LOAD_CELL_READ SECONDS=1 SECONDS=2",
            "LOAD_CELL_READ RATE=80",
            "LOAD_CELL_READ 10",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn formats_the_load_cell_read() {
        use kiseki_machine::load_cell::{RawStats, ReadSummary};
        let mut r = kiseki_machine::LoadCellReadReport {
            name: "nozzle".into(),
            rate_sps: 80,
            seconds: 10.0,
            summary: ReadSummary {
                count: 800,
                span_s: 9.9875,
                interval_s: Some((0.0125, 0.0124, 0.0131)),
                raw: Some(RawStats {
                    count: 798,
                    mean: -200_012.34,
                    std_dev: 173.2,
                    min: -200_300,
                    max: -199_701,
                    drift_per_min: Some(-1.25),
                }),
                failed: [1, 0, 0, 0, 1],
            },
            dropped: 0,
        };
        assert_eq!(
            format_load_cell_read(&r),
            "load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 2 failed, 0 dropped\n\
             interval of good readings: mean 12.500 ms, 80.0 readings/s, min 12.400 ms, max 13.100 ms\n\
             raw: mean -200012.3, std dev 173.2, min -200300, max -199701, spread 599 counts\n\
             drift: -1.2 counts/min\n\
             failed: no-data-ready 1, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 1"
        );
        r.summary.raw = None;
        r.summary.interval_s = None;
        let t = format_load_cell_read(&r);
        assert!(
            t.contains(
                "\ninterval of good readings: fewer than two\nraw: no good reading\nfailed: "
            ),
            "{t}"
        );
    }

    #[test]
    fn formats_the_stall_tune_report() {
        let mut r = kiseki_machine::StallTuneReport {
            axis: Axis::X,
            stepper: "stepper-x".into(),
            speed: 50.0,
            distance: 100.0,
            moved: 100.0,
            samples: vec![200, 180, 190],
            below_speed: 4,
            slow_reads: 0,
            stalled: false,
            threshold: 95,
            also_unhomed: Vec::new(),
        };
        let t = format_stall_tune(&r);
        assert!(
            t.contains("3 samples, min 180, max 200, mean 190.0 (4 more read below speed"),
            "{t}"
        );
        assert!(t.contains("threshold=95 now: DIAG fires at SG_RESULT <= 190 (at or above the lowest reading: it would fire running free)"), "{t}");
        assert!(t.contains("suggested: threshold=45 (DIAG at SG_RESULT <= 90, half the lowest reading 180); keep it at most 89"), "{t}");
        r.stalled = true;
        r.moved = 40.0;
        let t = format_stall_tune(&r);
        assert!(t.contains("DIAG fired after 40.00 mm"), "{t}");
        assert!(
            t.contains("short explicit DISTANCE") && t.contains("may not stop the move at an end"),
            "the stall line says how to rerun with a lower threshold: {t}"
        );
        assert!(!t.contains("suggested"), "{t}");
        assert!(!t.contains("also unhomed"), "{t}");
        r.also_unhomed = vec![Axis::Y];
        let t = format_stall_tune(&r);
        assert!(
            t.contains("Y also unhomed: the motors of X also drive it"),
            "{t}"
        );
        r.also_unhomed.clear();
        r.stalled = false;
        r.samples.clear();
        let t = format_stall_tune(&r);
        assert!(
            t.contains("no sample at speed") && t.contains("no suggestion"),
            "{t}"
        );
        assert!(!t.contains("answered slowly"), "{t}");
        r.slow_reads = 7;
        let t = format_stall_tune(&r);
        assert!(
            t.contains("7 skipped: the driver bus answered slowly"),
            "{t}"
        );
        // Without a stall the reply still says what the readings cannot show.
        r.samples = vec![200, 180, 190];
        let t = format_stall_tune(&r);
        assert!(t.contains("not valid if the motor ran into an end"), "{t}");
    }

    #[test]
    fn parses_set_velocity_limit() {
        assert_eq!(
            parse_line("set_velocity_limit accel=3000 ACCEL_TO_DECEL=1500 MINIMUM_CRUISE_RATIO=0.5 ACCEL_TO_DECEL=1")
                .unwrap(),
            Some(Command::VelocityLimit {
                velocity: None,
                accel: Some(3000.0),
                square_corner_velocity: None,
                ignored: vec!["ACCEL_TO_DECEL".into(), "MINIMUM_CRUISE_RATIO".into()],
            })
        );
        assert_eq!(
            parse_line("SET_VELOCITY_LIMIT VELOCITY=150 SQUARE_CORNER_VELOCITY=0").unwrap(),
            Some(Command::VelocityLimit {
                velocity: Some(150.0),
                accel: None,
                square_corner_velocity: Some(0.0),
                ignored: vec![],
            })
        );
        assert_eq!(
            parse_line("SET_VELOCITY_LIMIT").unwrap(),
            Some(Command::VelocityLimit {
                velocity: None,
                accel: None,
                square_corner_velocity: None,
                ignored: vec![],
            })
        );
        for bad in [
            "SET_VELOCITY_LIMIT ACCEL=0",
            "SET_VELOCITY_LIMIT ACCEL=-5",
            "SET_VELOCITY_LIMIT VELOCITY=0",
            "SET_VELOCITY_LIMIT VELOCITY=inf",
            "SET_VELOCITY_LIMIT VELOCITY=NaN",
            "SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY=-1",
            "SET_VELOCITY_LIMIT ACCEL=abc",
            "SET_VELOCITY_LIMIT ACCEL",
            "SET_VELOCITY_LIMIT MAX_ACCEL=100",
            "SET_VELOCITY_LIMIT MINIMUM_CRUISE_RATIO=-1",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
        assert!(!HARMLESS.contains(&"SET_VELOCITY_LIMIT"));
    }

    #[test]
    fn parses_firmware_retraction() {
        assert_eq!(parse_line("G10").unwrap(), Some(Command::Retract));
        assert_eq!(parse_line("g10 ; retract").unwrap(), Some(Command::Retract));
        assert_eq!(parse_line("N5 G11*12").unwrap(), Some(Command::Unretract));
        assert_eq!(parse_line("G011").unwrap(), Some(Command::Unretract));
        // The forms with parameters never retract: an error, whatever
        // the unknown-command policy.
        for bad in [
            "G10 P1 L2 X0",
            "G10 S1",
            "G10 L20 P0 Z0",
            "G11 S1",
            "G10 E1",
        ] {
            let e = parse_line(bad).unwrap_err();
            assert!(e.contains("unsupported word"), "{bad}: {e}");
        }
        assert!(!HARMLESS.contains(&"G10") && !HARMLESS.contains(&"G11"));
    }

    #[test]
    fn parses_the_subset() {
        assert_eq!(
            parse_line("G1 X10 Y-2.5 F6000 ; comment").unwrap(),
            Some(Command::Move {
                xyz: [Some(10.0), Some(-2.5), None],
                e: None,
                feed: Some(6000.0)
            })
        );
        assert_eq!(
            parse_line("n10 g0z5*33").unwrap(),
            Some(Command::Move {
                xyz: [None, None, Some(5.0)],
                e: None,
                feed: None
            })
        );
        assert_eq!(
            parse_line("z_tilt_adjust ; level").unwrap(),
            Some(Command::ZTiltAdjust(None))
        );
        assert_eq!(
            parse_line("z_tilt_adjust METHOD=tap").unwrap(),
            Some(Command::ZTiltAdjust(Some(kiseki_machine::ProbeMethod::Tap)))
        );
        for bad in [
            "RETRIES=3",
            "METHOD=static",
            "METHOD=tap METHOD=scan",
            "tap",
        ] {
            assert!(
                parse_line(&format!("Z_TILT_ADJUST {bad}")).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            parse_line("QUAD_GANTRY_LEVEL").unwrap(),
            Some(Command::QuadGantryLevel(Default::default()))
        );
        assert_eq!(
            parse_line(
                "quad_gantry_level tolerance=0.03 RETRIES=4 MAX_CORRECTION=2.5 TRAVEL_HEIGHT=20 method=Tap ; x"
            )
            .unwrap(),
            Some(Command::QuadGantryLevel(
                kiseki_machine::GantryLevelParams {
                    tolerance: Some(0.03),
                    retries: Some(4),
                    max_correction: Some(2.5),
                    travel_height: Some(20.0),
                    method: Some(ProbeMethod::Tap),
                }
            ))
        );
        for bad in [
            "RETRIES=0",
            "RETRIES=2.5",
            "RETRIES=51",
            "TOLERANCE=0",
            "TOLERANCE=nan",
            "MAX_CORRECTION=-1",
            "MAX_CORRECTION=11",
            "TRAVEL_HEIGHT=101",
            "TOLERANCE=0.1 TOLERANCE=0.2",
            "MARGIN=3",
            "3",
        ] {
            assert!(
                parse_line(&format!("QUAD_GANTRY_LEVEL {bad}")).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            parse_line("FORCE_MOVE X=-10 y=5 Z=-5 ; down").unwrap(),
            Some(Command::ForceMove(
                [Some(-10.0), Some(5.0), Some(-5.0)],
                None
            ))
        );
        assert_eq!(
            parse_line("force_move z=-1 Speed=2.5").unwrap(),
            Some(Command::ForceMove([None, None, Some(-1.0)], Some(2.5)))
        );
        assert_eq!(
            parse_line("force_move Stepper=z1 distance=-1 SPEED=3").unwrap(),
            Some(Command::ForceMoveStepper {
                stepper: "z1".into(),
                distance: -1.0,
                speed: Some(3.0),
            })
        );
        for bad in [
            "STEPPER_BUZZ",
            "STEPPER_BUZZ z1",
            "STEPPER_BUZZ STEPPER=",
            "STEPPER_BUZZ STEPPER=z1 STEPPER=z2",
            "STEPPER_BUZZ STEPPER=z1 DISTANCE=2",
            "FORCE_MOVE STEPPER=z1",
            "FORCE_MOVE DISTANCE=1",
            "FORCE_MOVE STEPPER=z1 DISTANCE=1 Z=1",
            "FORCE_MOVE STEPPER=z1 Z=1",
            "FORCE_MOVE STEPPER= DISTANCE=1",
            "FORCE_MOVE STEPPER=z1 STEPPER=z2 DISTANCE=1",
            "FORCE_MOVE STEPPER=z1 DISTANCE=1 DISTANCE=1",
            "FORCE_MOVE STEPPER=z1 DISTANCE=nan",
            "FORCE_MOVE STEPPER=z1 DISTANCE=1 SPEED=0",
            "FORCE_MOVE STEPPER=z1 DISTANCE=1 VELOCITY=5",
            "FORCE_MOVE Z=1 SPEED=0",
            "FORCE_MOVE Z=1 SPEED=-1",
            "FORCE_MOVE Z=1 SPEED=nan",
            "FORCE_MOVE Z=1 SPEED=abc",
            "FORCE_MOVE Z=1 SPEED=1 SPEED=2",
            "FORCE_MOVE SPEED=5",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_line("force_move Z=-120").unwrap(),
            Some(Command::ForceMove([None, None, Some(-120.0)], None))
        );
        for bad in [
            "FORCE_MOVE",
            "FORCE_MOVE Z",
            "FORCE_MOVE Z=1 Z=2",
            "FORCE_MOVE E=1",
            "FORCE_MOVE Z=abc",
            "FORCE_MOVE Z=nan",
        ] {
            assert!(parse_line(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_line("G28 X Z").unwrap(),
            Some(Command::Home(vec![Axis::X, Axis::Z]))
        );
        for (line, want) in [
            ("HOME_AXIS X", Command::Home(vec![Axis::X])),
            ("home_axis z", Command::Home(vec![Axis::Z])),
            ("HOME_AXIS Z METHOD=tap", Command::HomeZ(ProbeMethod::Tap)),
            ("HOME_AXIS METHOD=Scan Z", Command::HomeZ(ProbeMethod::Scan)),
        ] {
            assert_eq!(parse_line(line).unwrap(), Some(want), "{line}");
        }
        for (line, says) in [
            ("HOME_AXIS", "name one axis"),
            ("HOME_AXIS X Y", "name one axis"),
            ("HOME_AXIS E", "no axis"),
            ("HOME_AXIS X METHOD=tap", "only for Z"),
            ("HOME_AXIS Y METHOD=scan", "only for Z"),
            ("HOME_AXIS Z METHOD=touch", "scan or tap"),
            ("HOME_AXIS Z METHOD=tap METHOD=tap", "twice"),
            ("HOME_AXIS Z SPEED=3", "unexpected"),
        ] {
            let e = parse_line(line).unwrap_err();
            assert!(e.contains(says), "{line}: {e}");
        }
        assert_eq!(parse_line("G28").unwrap(), Some(Command::Home(vec![])));
        assert_eq!(
            parse_line("G4 P250").unwrap(),
            Some(Command::Dwell(Duration::from_millis(250)))
        );
        assert_eq!(parse_line("M84").unwrap(), Some(Command::Disable));
        assert_eq!(parse_line("M18").unwrap(), Some(Command::Disable));
        assert_eq!(parse_line("(only a comment)").unwrap(), None);
        assert_eq!(parse_line("   ").unwrap(), None);
        assert_eq!(
            parse_line("G1 X1 E2.5").unwrap(),
            Some(Command::Move {
                xyz: [Some(1.0), None, None],
                e: Some(2.5),
                feed: None
            })
        );
        // Slicer lines this layer does not know parse as Unknown.
        for (l, n) in [
            ("M117 Printing layer 3 (of 40)", "M117"),
            ("PRINT_START EXTRUDER=215 BED=60", "PRINT_START"),
            (
                "SET_PRINT_STATS_INFO CURRENT_LAYER=2",
                "SET_PRINT_STATS_INFO",
            ),
            ("N4 M73 P12 R33*90", "M73"),
            ("G29.1", "G29.1"),
            ("M486 S-1", "M486"),
        ] {
            assert_eq!(
                parse_line(l).unwrap(),
                Some(Command::Unknown(n.into())),
                "{l}"
            );
        }
        assert_eq!(parse_line("G21").unwrap(), Some(Command::Nothing));
        assert_eq!(parse_line("G01 X1").unwrap(), parse_line("G1 X1").unwrap());
        assert_eq!(
            parse_line("G92 E0").unwrap(),
            Some(Command::SetPosition {
                xyz: [None; 3],
                e: Some(0.0)
            })
        );
        assert_eq!(parse_line("M83").unwrap(), Some(Command::RelativeE));
        assert_eq!(
            parse_line("M220 S150").unwrap(),
            Some(Command::SpeedFactor(150.0))
        );
        assert_eq!(
            parse_line("M104 S200").unwrap(),
            Some(Command::SetTemp {
                bed: false,
                target: 200.0,
                wait: None,
                tool: None
            })
        );
        assert_eq!(
            parse_line("M190 R60").unwrap(),
            Some(Command::SetTemp {
                bed: true,
                target: 60.0,
                wait: Some(true),
                tool: None
            })
        );
        assert_eq!(
            parse_line("M106 S127.5").unwrap(),
            Some(Command::Fan {
                index: None,
                duty: 0.5
            })
        );
        // Tool numbers: `T<n>`, and M104/M109 `T<n>` (which tools exist is
        // checked when it runs).
        assert_eq!(parse_line("T0").unwrap(), Some(Command::SelectTool(0)));
        assert_eq!(parse_line("t01").unwrap(), Some(Command::SelectTool(1)));
        assert!(parse_line("T1.5").unwrap_err().contains("tool number"));
        assert!(
            parse_line("T0 S1")
                .unwrap_err()
                .contains("unsupported word `S`")
        );
        assert_eq!(
            parse_line("M104 S200 T1").unwrap(),
            Some(Command::SetTemp {
                bed: false,
                target: 200.0,
                wait: None,
                tool: Some(1)
            })
        );
        assert!(
            parse_line("M109 S200 T-1")
                .unwrap_err()
                .contains("tool number")
        );
        assert!(
            parse_line("M104 S200 T0.5")
                .unwrap_err()
                .contains("tool number")
        );
        // Digits only: no sign, on `T<n>` or as a word.
        for l in ["T+5", "T+0", "M104 S200 T+1", "M104 S200 T-0"] {
            let e = parse_line(l).unwrap_err();
            assert!(e.contains("tool number"), "{l}: {e}");
        }
        // One `T` per line.
        for l in ["M104 S200 T0 T1", "M109 T0 S200 T0", "M140 S60 T0 T0"] {
            let e = parse_line(l).unwrap_err();
            assert!(e.contains("T given twice"), "{l}: {e}");
        }
        // The bed has no tool: M140/M190 accept `T` and ignore it.
        for l in ["M140 S60 T3", "M190 S60 T0"] {
            let Some(Command::SetTemp { bed, tool, .. }) = parse_line(l).unwrap() else {
                panic!("{l}")
            };
            assert!(bed && tool.is_none(), "{l}");
        }
        assert!(parse_line("M106 S300").is_err());
        assert!(parse_line("M109").unwrap_err().contains("needs S"));
        assert!(
            UnknownPolicy::parse("ignore=m104,M140").unwrap()
                == UnknownPolicy::Ignore(vec!["M104".into(), "M140".into()])
        );
        assert!(
            parse_line("G1 X1.2.3")
                .unwrap_err()
                .contains("X needs a number")
        );
        assert!(
            parse_line("G1 F0")
                .unwrap_err()
                .contains("F must be positive")
        );
        assert!(
            parse_line("G90 X1")
                .unwrap_err()
                .contains("unsupported word")
        );
    }

    #[test]
    fn parses_arcs() {
        assert_eq!(
            parse_line("G2 X10 Y5 I5 E1.5 F1200").unwrap(),
            Some(Command::Arc {
                xyz: [Some(10.0), Some(5.0), None],
                e: Some(1.5),
                feed: Some(1200.0),
                centre: arc::Centre::Offset(5.0, 0.0),
                clockwise: true,
            })
        );
        assert_eq!(
            parse_line("g03 x1 z2 r-4").unwrap(),
            Some(Command::Arc {
                xyz: [Some(1.0), None, Some(2.0)],
                e: None,
                feed: None,
                centre: arc::Centre::Radius(-4.0),
                clockwise: false,
            })
        );
        assert_eq!(
            parse_line("G3 J-2").unwrap(),
            Some(Command::Arc {
                xyz: [None; 3],
                e: None,
                feed: None,
                centre: arc::Centre::Offset(0.0, -2.0),
                clockwise: false,
            })
        );
        // P1, one turn, is the arc without it: OrcaSlicer's spiral lift.
        assert_eq!(
            parse_line("G3 Z.85 I-.913 J-.805 P1  F60000").unwrap(),
            parse_line("G3 Z.85 I-.913 J-.805 F60000").unwrap()
        );
        for (bad, want) in [
            ("G3 Z1 I1 P2", "only one turn (P1), not P2"),
            ("G3 Z1 I1 P0", "only one turn (P1), not P0"),
            ("G3 Z1 I1 P", "P needs a number"),
            ("G3 Z1 P1", "needs the centre"),
            ("G2 X1 Y1", "needs the centre"),
            ("G2 X1 I1 R1", "not both"),
            ("G2 X1 R0", "zero radius"),
            ("G2 X1 I1 K1", "unsupported word `K`"),
            ("G2 X1 I1 F0", "F must be positive"),
            ("G3 X1 I.", "I needs a number"),
            ("G17 X1", "unsupported word"),
            ("G18", "only the XY plane (G17)"),
            ("g19", "only the XY plane (G17)"),
        ] {
            assert!(parse_line(bad).unwrap_err().contains(want), "{bad}");
        }
        // A number too large for a float is refused, not taken as infinite.
        let huge = format!("1{}", "0".repeat(400));
        for (bad, want) in [
            (format!("G3 X1 I{huge}"), "I needs a number"),
            (format!("G2 X1 R-{huge}"), "R needs a number"),
        ] {
            assert!(parse_line(&bad).unwrap_err().contains(want), "{want}");
        }
        // G17 selects the XY plane, the only one: nothing to do.
        assert_eq!(parse_line("G17").unwrap(), Some(Command::Nothing));
        assert_eq!(parse_line("G17 ; arcs").unwrap(), Some(Command::Nothing));
    }

    /// `M112` is read whatever else its line says, and the look clients and
    /// the daemon take ahead of the queue agrees with the parser.
    #[test]
    fn m112_is_the_emergency_stop_however_it_is_written() {
        let early = kiseki_api::is_m112;
        for l in [
            "M112",
            "m112",
            " M112 ; stop",
            "M112;stop",
            "N12 M112*36",
            "(now) M112(!)",
            "M112 S1",
            "M112S1",
            "M112 now!",
            "M0112",
            "M 112",
            "N5 M\t112 ; stop",
            "M(x)1(y)12",
        ] {
            assert_eq!(parse_line(l).unwrap(), Some(Command::EmergencyStop), "{l}");
            assert!(early(l), "{l}");
        }
        for l in [
            "",
            "; M112",
            "(M112)",
            "M1120",
            "M11",
            "M112.1",
            "M112_X",
            "G112",
            "M117 M112",
            "G1 X112",
            "ECHO M112",
        ] {
            assert_ne!(
                parse_line(l).unwrap_or_default(),
                Some(Command::EmergencyStop),
                "{l}"
            );
            assert!(!early(l), "{l}");
        }
        // Every line of up to five of these pieces. (No `+`: the parser reads
        // `M+112` as `M112`, which then stops in its turn only.)
        fn each(line: &str, left: usize, check: &dyn Fn(&str)) {
            check(line);
            if left > 0 {
                for p in [
                    "M", "112", "1", "0", "N", " ", "(", ")", ";", "*", ".", "_", "S",
                ] {
                    each(&format!("{line}{p}"), left - 1, check);
                }
            }
        }
        each("", 5, &|l| {
            let stop = matches!(parse_line(l), Ok(Some(Command::EmergencyStop)));
            assert_eq!(stop, early(l), "{l:?}");
        });
    }

    /// The extended names the config treats as harmless are skipped here.
    #[test]
    fn harmless_names_agree_with_the_config() {
        for n in kiseki_config::macros::HARMLESS_EXTENDED {
            assert!(HARMLESS.contains(n), "{n}");
        }
        for n in HARMLESS.iter().filter(|n| !n.starts_with(['M', 'G'])) {
            assert!(kiseki_config::macros::HARMLESS_EXTENDED.contains(n), "{n}");
        }
    }

    #[test]
    fn hostile_lines_never_panic() {
        for l in [
            "G4 S99999999999999999999999",
            "G4 P1e30",
            "G4 S1e308 S1e308",
            "G4 P18446744073709551615999",
            "G4 S3600.0001",
            "G1 X1e400 F1",
            "G1 X-0 F0.0000000000000000000000000000000000000001",
            "G1 X.5.5",
            "G1 X+",
            "G28 X Y Z A",
            "N",
            "*",
            "(",
            "G1 X5 (unterminated",
            "G\u{e9}",
            "G\u{661}",
        ] {
            let _ = parse_line(l);
        }
        assert!(parse_line("G4 S3601").unwrap_err().contains("longer than"));
        assert!(parse_line("G4 P1e30").is_err());
        assert_eq!(
            parse_line("G4 S3600").unwrap(),
            Some(Command::Dwell(Duration::from_secs(3600)))
        );
        // Random lines over the G-code alphabet (xorshift, fixed seed).
        let alpha: Vec<char> = "GMXYZFPSNEgmxyzfpsn0123456789.-+ ;()*\t\u{0}e\u{e9}"
            .chars()
            .collect();
        let mut x = 88_172_645_463_325_252u64;
        let mut next = |m: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % m as u64) as usize
        };
        for _ in 0..20_000 {
            let n = next(30);
            let line: String = (0..n).map(|_| alpha[next(alpha.len())]).collect();
            let _ = parse_line(&line);
        }
    }
}

#[cfg(test)]
mod line_number_tests {
    use super::*;

    /// A stray `)` after a line number is dropped as before the macro
    /// scanner (review of ksk-cf0f, minor 2).
    #[test]
    fn stray_paren_after_line_number() {
        assert_eq!(parse_line("N97)1**T]59E").unwrap(), None);
        assert_eq!(
            parse_line("N5)G1 X1").unwrap(),
            parse_line("G1 X1").unwrap()
        );
    }
}
