// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The object model from the publisher's look
//! (`docs/dev/09-host.md`, "The object model"): one builder per
//! kind, from the same look the state document comes from. The state
//! document is then a view of the model ([`kiseki_api::objects::Model::state_doc`]).

use crate::convert;
use kiseki_api::objects::{
    AccelerometerObj, Axes2, Axes3, Axes3Opt, Axes4Opt, AxesBool, AxisRange, CapabilitiesObj,
    Capability, ConfigAxes, ConfigObj, DaemonObj, DeviceObj, EddyCalibrationObj, FactorsObj,
    FanObj, FilesObj, GcodeOffsetObj, HeaterObj, JobObj, JobReportObj, KinematicsLimits, LastMove,
    LedObj, MachineObj, MeshObj, MotionObj, Object, ProbeLast, ProbeObj, SensorObj, ShaperAxis,
    ShaperObj, SimObj, StepperObj, TOOLHEAD_VIEW, ToolheadObj,
};
use kiseki_api::{ConfigState, EddyState, FileInfo, JobReport, JobStatus};
use kiseki_config::PrinterConfig;
use kiseki_config::capabilities as caps;
use kiseki_machine::{FanStatus, Machine, PointProbe, ProbeKind, State, Status};
use std::time::Duration;

/// What the config fixes for a generation: the names of every collection
/// and the static fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Statics {
    pub axes: Option<ConfigAxes>,
    pub kinematics: Option<KinematicsLimits>,
    /// (name, max target).
    pub heaters: Vec<(String, f64)>,
    /// (heater name, the lowest temperature its extruder extrudes at).
    pub min_extrude_temps: Vec<(String, f64)>,
    pub fans: Vec<String>,
    /// (fan name, the rule that sets it: `with-motors`, `cool`).
    pub fan_rules: Vec<(String, &'static str)>,
    /// (fan name, the heater its config links it to).
    pub fan_heaters: Vec<(String, String)>,
    pub sensors: Vec<String>,
    /// (name, `led` or `neopixel`).
    pub leds: Vec<(String, &'static str)>,
    /// (name, board id).
    pub devices: Vec<(String, String)>,
    /// (name, device name, motor index).
    pub steppers: Vec<(String, String, u8)>,
    /// Every toolhead, sorted by tool number; toolhead 0 is always
    /// there (a member with nothing configured when the config declares
    /// no toolhead with tool 0).
    pub toolheads: Vec<ToolheadStatic>,
    /// The selected one, an index into `toolheads` (`None`: every tool
    /// docked). Until tool changing exists, the first configured
    /// toolhead, else toolhead 0.
    pub active: Option<usize>,
    /// The eddy probe's name.
    pub eddy_probe: Option<String>,
    /// What the config allows (`None`: the config did not load).
    pub capabilities: Option<CapabilitiesObj>,
    /// (heater name, what it heats: `bed`, `hotend`, ...).
    pub heater_kinds: Vec<(String, &'static str)>,
    /// (stepper name, its object with the static fields filled in).
    pub stepper_facts: Vec<(String, StepperObj)>,
    /// The bed probes (`kiseki_config::capabilities::probes`), by name.
    pub probes: Vec<(String, ProbeObj)>,
    /// The accelerometers, by name.
    pub accelerometers: Vec<(String, AccelerometerObj)>,
}

/// The static fields of one toolhead.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ToolheadStatic {
    /// Tool number: the `n` of `toolheads.t<n>`.
    pub tool: u32,
    /// The config's name (`None`: toolhead 0 not declared).
    pub name: Option<String>,
    /// The extruder's stepper names (`None`: no extruder).
    pub extruder_steppers: Option<Vec<String>>,
    pub filament_diameter: Option<f64>,
    pub nozzle_diameter: Option<f64>,
    /// Heater name.
    pub heater: Option<String>,
    /// Part fan name.
    pub part_fan: Option<String>,
    /// Its extruder has `retraction`.
    pub firmware_retraction: bool,
}

impl Statics {
    /// From a loaded config; `None`: the config did not load (no
    /// collections; toolhead 0 still exists).
    pub fn of(cfg: Option<&PrinterConfig>) -> Self {
        let Some(c) = cfg else {
            return Self {
                toolheads: vec![ToolheadStatic::default()],
                active: Some(0),
                ..Self::default()
            };
        };
        let range = |name: &str| {
            c.axes
                .iter()
                .find(|a| a.axis.name() == name)
                .map_or(AxisRange::default(), |a| AxisRange {
                    min: Some(a.min),
                    max: Some(a.max),
                    homing: caps::homing_kind(a).map(|k| k.name().to_string()),
                })
        };
        let k = &c.kinematics;
        let toolheads = toolheads(c);
        // The machine's active toolhead is the first configured one
        // (`kiseki_machine` `Toolheads`), else toolhead 0.
        let active_tool = c.toolheads.first().map_or(0, |t| u32::from(t.tool));
        let active = toolheads.iter().position(|t| t.tool == active_tool);
        Self {
            axes: Some(ConfigAxes {
                x: range("x"),
                y: range("y"),
                z: range("z"),
            }),
            kinematics: Some(KinematicsLimits {
                max_velocity: Some(k.max_velocity),
                max_accel: Some(k.max_accel),
                square_corner_velocity: Some(k.square_corner_velocity),
            }),
            heaters: c
                .heaters
                .iter()
                .map(|h| (h.name.clone(), h.max_target))
                .collect(),
            min_extrude_temps: c
                .heaters
                .iter()
                .filter_map(|h| Some((h.name.clone(), h.min_extrude_temp?)))
                .collect(),
            fans: c.fans.iter().map(|f| f.name.clone()).collect(),
            fan_rules: c
                .fans
                .iter()
                // The machine's own rule (it refuses `set_fan` on these),
                // without its quoting.
                .filter_map(|f| Some((f.name.clone(), f.bound()?.trim_matches('`'))))
                .collect(),
            fan_heaters: c
                .fans
                .iter()
                .filter_map(|f| Some((f.name.clone(), f.heater.as_ref()?.0.clone())))
                .collect(),
            sensors: c.sensors.iter().map(|s| s.name.clone()).collect(),
            leds: c
                .leds
                .iter()
                .map(|l| (l.name.clone(), "led"))
                .chain(c.neopixels.iter().map(|n| (n.name.clone(), "neopixel")))
                .collect(),
            devices: c
                .devices
                .iter()
                .map(|d| (d.name.clone(), d.board.id.clone()))
                .collect(),
            steppers: c
                .steppers
                .iter()
                .map(|s| {
                    let dev = c
                        .devices
                        .get(s.motor.device)
                        .map_or_else(String::new, |d| d.name.clone());
                    (s.name.clone(), dev, s.motor.index)
                })
                .collect(),
            toolheads,
            active,
            eddy_probe: c.eddy_probe.as_ref().map(|p| p.name.clone()),
            capabilities: Some(capabilities(c)),
            heater_kinds: c
                .heaters
                .iter()
                .map(|h| (h.name.clone(), h.kind.as_str()))
                .collect(),
            stepper_facts: {
                use kiseki_config::kinematics::{Kinematics, KinematicsModel as _};
                let kin = Kinematics::from_config(c).ok();
                let rows = kin.as_ref().and_then(|k| k.linear());
                let row = |i| rows.map(|r| r.row(i));
                (c.steppers.iter().enumerate())
                    .map(|(i, x)| (x.name.clone(), stepper_facts(c, x, row(i))))
                    .collect()
            },
            probes: caps::probes(c)
                .into_iter()
                .map(|p| {
                    (
                        p.name,
                        ProbeObj {
                            kind: p.kind.name().into(),
                            offset: Axes2 {
                                x: p.offset.0,
                                y: p.offset.1,
                            },
                            z_endstop: p.z_endstop,
                            last: None,
                        },
                    )
                })
                .collect(),
            accelerometers: c
                .accelerometers
                .iter()
                .map(|a| {
                    let device = c
                        .devices
                        .get(a.device)
                        .map_or_else(String::new, |d| format!("devices.{}", d.name));
                    let axes = caps::accelerometer_axes(c, a)
                        .into_iter()
                        .map(|x| x.name().to_string())
                        .collect();
                    (
                        a.name.clone(),
                        AccelerometerObj {
                            device,
                            chip: a.kind.board_kind().into(),
                            axes,
                        },
                    )
                })
                .collect(),
        }
    }
}

/// `capabilities` of a loaded config (`kiseki_config::capabilities`).
fn capabilities(c: &PrinterConfig) -> CapabilitiesObj {
    let k = c.capabilities();
    CapabilitiesObj {
        probe: Some(Capability::of(&k.probe)),
        bed_mesh: Some(Capability::of(&k.bed_mesh)),
        z_tilt: Some(Capability::of(&k.z_tilt)),
        quad_gantry_level: Some(Capability::of(&k.quad_gantry_level)),
        eddy_calibration: Some(Capability::of(&k.eddy_calibration)),
        resonance_x: Some(Capability::of(&k.resonance_x)),
        resonance_y: Some(Capability::of(&k.resonance_y)),
    }
}

/// The toolheads of a config, sorted by tool number, with toolhead 0
/// first even when the config declares none with that number.
fn toolheads(c: &PrinterConfig) -> Vec<ToolheadStatic> {
    let mut v: Vec<ToolheadStatic> = c
        .toolheads
        .iter()
        .map(|t| {
            let x = t.extruder.as_ref();
            ToolheadStatic {
                tool: u32::from(t.tool),
                name: Some(t.name.clone()),
                extruder_steppers: x.map(|x| {
                    x.steppers
                        .iter()
                        .filter_map(|i| c.steppers.get(*i).map(|s| s.name.clone()))
                        .collect()
                }),
                filament_diameter: x.map(|e| e.filament_diameter),
                nozzle_diameter: x.map(|e| e.nozzle_diameter),
                heater: t.heater.clone(),
                part_fan: t.part_fan.clone(),
                firmware_retraction: x.is_some_and(|e| e.retraction.is_some()),
            }
        })
        .collect();
    if v.first().is_none_or(|t| t.tool != 0) {
        v.insert(0, ToolheadStatic::default());
    }
    v
}

/// The publisher's look at the machine, as the model needs it.
pub(crate) struct Look<'a> {
    pub status: &'a Status,
    pub fans: &'a [FanStatus],
    pub lock_hold: Duration,
    /// Seconds since the look.
    pub age_s: f64,
    pub sim: Option<convert::SimDiag>,
}

/// What the daemon itself knows, read at the same moment.
pub(crate) struct DaemonPart {
    /// The `daemon` object.
    pub daemon: DaemonObj,
    pub config: ConfigState,
    pub job: Option<JobStatus>,
    pub last_job: Option<JobReport>,
    pub gcode_offset: [f64; 3],
    /// The session's speed and flow factors.
    pub factors: kiseki_gcode::Factors,
    pub files_dir: String,
    pub files: Option<Vec<FileInfo>>,
    pub eddy: Option<EddyState>,
    /// The plugins that have an object, by name.
    pub plugins: Vec<(String, kiseki_api::objects::PluginObj)>,
}

/// Names of a collection: those the machine reports, in its order, then
/// the config's it does not.
fn names<'a>(
    status: impl Iterator<Item = &'a str>,
    config: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut v: Vec<String> = status.map(String::from).collect();
    for n in config {
        if !v.iter().any(|x| x == n) {
            v.push(n.to_string());
        }
    }
    v
}

/// `daemon`.
pub(crate) fn daemon(d: &DaemonPart) -> DaemonObj {
    d.daemon.clone()
}

/// `config`.
pub(crate) fn config(s: &Statics, d: &DaemonPart) -> ConfigObj {
    ConfigObj {
        ok: d.config.ok,
        file: d.config.file.clone(),
        errors: d.config.errors.clone(),
        kind: d.config.kind,
        diagnostics: d.config.diagnostics.clone(),
        axes: s.axes.clone().unwrap_or_default(),
        kinematics: s.kinematics.unwrap_or_default(),
    }
}

/// `machine`.
pub(crate) fn machine(look: Option<&Look<'_>>) -> MachineObj {
    let Some(l) = look else {
        return MachineObj {
            state: None,
            reason: None,
            release_in_s: None,
            fault_released: None,
            idle_timeout_s: None,
            idle_release_in_s: None,
            age_s: 0.0,
            lock_hold_max_s: None,
            clock_samples: None,
            motor_position: Axes3Opt::default(),
            mesh_correction: None,
        };
    };
    let m = convert::machine_state(l.status);
    let d = convert::diagnostics(l.status, l.sim);
    MachineObj {
        state: Some(m.state),
        reason: m.reason,
        release_in_s: m.release_in_s,
        fault_released: Some(m.fault_released),
        idle_timeout_s: m.idle_timeout_s,
        idle_release_in_s: m.idle_release_in_s,
        age_s: l.age_s,
        lock_hold_max_s: Some(l.lock_hold.as_secs_f64()),
        clock_samples: Some(d.clock_samples),
        motor_position: Axes3Opt::from_array(d.motor_position),
        mesh_correction: d.mesh,
    }
}

/// `motion`: the limits in force.
pub(crate) fn motion(look: Option<&Look<'_>>) -> MotionObj {
    let lim = look.map(|l| l.status.limits);
    MotionObj {
        velocity: lim.map(|l| l.velocity),
        accel: lim.map(|l| l.accel),
        square_corner_velocity: lim.map(|l| l.square_corner_velocity),
        last_move: LastMove { cruise: None },
    }
}

/// `toolheads.t<n>` of the `n`-th member (an index into
/// `Statics::toolheads`, not a tool number).
pub(crate) fn toolhead(s: &Statics, n: usize, look: Option<&Look<'_>>) -> ToolheadObj {
    let st = s.toolheads.get(n).cloned().unwrap_or_default();
    // Only a toolhead that exists carries the machine's position and
    // homed flags: a configured one, or toolhead 0 when it is the active
    // one (no toolhead configured). The empty toolhead 0 beside a
    // toolhead with another number has a null position and is unhomed.
    let carried = st.name.is_some() || s.active == Some(n);
    let m = look
        .filter(|_| carried)
        .map(|l| convert::machine_state(l.status));
    ToolheadObj {
        id: Some(format!("toolheads.t{}", st.tool)),
        name: st.name,
        tool: Some(st.tool),
        active: s.active == Some(n),
        position: Axes4Opt::default(),
        live_position: m
            .as_ref()
            .map_or(Axes3Opt::default(), |m| Axes3Opt::from_array(m.position)),
        homed: m
            .as_ref()
            .map_or(AxesBool::default(), |m| AxesBool::from_array(m.homed)),
        filament_diameter: st.filament_diameter,
        nozzle_diameter: st.nozzle_diameter,
        heater: st.heater.map(|h| format!("heaters.{h}")),
        part_fan: st.part_fan.map(|f| format!("fans.{f}")),
        extruder_steppers: st
            .extruder_steppers
            .map(|v| v.iter().map(|x| format!("steppers.{x}")).collect()),
        offset: Axes3::default(),
        firmware_retraction: st.firmware_retraction,
    }
}

/// `shaper`.
pub(crate) fn shaper(look: Option<&Look<'_>>) -> ShaperObj {
    let axis = |sh: Option<Option<kiseki_config::ShaperConfig>>| match sh {
        None => ShaperAxis::default(),
        Some(None) => ShaperAxis {
            kind: Some("none".into()),
            frequency: None,
            damping: None,
        },
        Some(Some(c)) => ShaperAxis {
            kind: Some(c.kind.name().into()),
            frequency: Some(c.frequency),
            damping: Some(c.damping),
        },
    };
    let sh = look.map(|l| l.status.shapers);
    ShaperObj {
        x: axis(sh.map(|s| s.x)),
        y: axis(sh.map(|s| s.y)),
    }
}

/// `heaters.<name>`.
pub(crate) fn heater(s: &Statics, name: &str, look: Option<&Look<'_>>) -> HeaterObj {
    let h = look.and_then(|l| l.status.heaters.iter().find(|h| h.name == name));
    let w = h.map(convert::heater);
    let c_per_code = look.and_then(|l| {
        convert::diagnostics(l.status, None)
            .heaters
            .into_iter()
            .find(|d| d.name == name)
            .and_then(|d| d.c_per_code)
    });
    HeaterObj {
        temp: w.as_ref().and_then(|w| w.temp),
        target: w.as_ref().map(|w| w.target),
        duty: w.as_ref().map(|w| w.duty),
        control: w.and_then(|w| w.control),
        max_target: s.heaters.iter().find(|(n, _)| n == name).map(|(_, m)| *m),
        min_extrude_temp: s
            .min_extrude_temps
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, t)| *t),
        kind: s
            .heater_kinds
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, k)| (*k).to_string()),
        c_per_code,
    }
}

/// `fans.<name>`.
pub(crate) fn fan(s: &Statics, name: &str, look: Option<&Look<'_>>) -> FanObj {
    let f = look.and_then(|l| l.fans.iter().find(|f| f.name == name));
    FanObj {
        duty: f.map(|f| convert::fan(f).duty),
        set_duty: f.map(|f| f.duty),
        heater: s
            .fan_heaters
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, h)| h.clone()),
        forced: f.map(|f| f.forced),
        rule: s
            .fan_rules
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| (*r).to_string()),
    }
}

/// `sensors.<name>`.
pub(crate) fn sensor(name: &str, look: Option<&Look<'_>>) -> SensorObj {
    let t = look
        .and_then(|l| l.status.sensors.iter().find(|t| t.name == name))
        .map(convert::sensor);
    SensorObj {
        temp: t.as_ref().and_then(|t| t.temp),
        fault: t.and_then(|t| t.fault),
    }
}

/// `leds.<name>`.
pub(crate) fn led(s: &Statics, name: &str, look: Option<&Look<'_>>) -> LedObj {
    let l = look.and_then(|l| convert::leds(l.status).into_iter().find(|x| x.name == name));
    let kind = l.as_ref().map_or_else(
        || {
            s.leds
                .iter()
                .find(|(n, _)| n == name)
                .map_or("led", |(_, k)| *k)
                .to_string()
        },
        |l| l.kind.clone(),
    );
    LedObj {
        kind,
        brightness: l.as_ref().and_then(|l| l.brightness),
        colors: l.map(|l| l.colors),
    }
}

/// `devices.<name>`.
pub(crate) fn device(s: &Statics, name: &str, look: Option<&Look<'_>>) -> DeviceObj {
    let st = look.and_then(|l| l.status.devices.iter().find(|d| d.name == name));
    let diag = look.and_then(|l| {
        convert::diagnostics(l.status, None)
            .devices
            .into_iter()
            .find(|d| d.name == name)
    });
    DeviceObj {
        board: st.map(|d| d.board.clone()).unwrap_or_else(|| {
            s.devices
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, b)| b.clone())
                .unwrap_or_default()
        }),
        link_failed: st.and_then(|d| d.link_failed.clone()),
        drivers_unreleased: look
            .filter(|_| st.is_some())
            .map(|l| l.status.unreleased.iter().any(|u| u == name)),
        image_id: st.and_then(|d| d.image_id.known().map(|_| d.image_id.to_string())),
        clock_ppm: diag.as_ref().map(|d| d.clock_ppm),
        clock_uncertainty_us: diag.as_ref().map(|d| d.clock_uncertainty_us),
        clock_samples: diag.as_ref().map(|d| d.clock_samples),
        link: diag.map(|d| d.link),
    }
}

/// The static fields of `steppers.<name>`; `row`: what the motor turns per mm
/// of X, Y and Z.
fn stepper_facts(
    c: &PrinterConfig,
    x: &kiseki_config::StepperConfig,
    row: Option<[f64; 3]>,
) -> StepperObj {
    use kiseki_config::{Chopper, ModuleKind};
    let dev = c.devices.get(x.motor.device);
    let kind = x.driver.as_ref().and_then(|d| match d.kind {
        ModuleKind::Tmc2209 => Some("tmc2209"),
        ModuleKind::Tmc5160 => Some("tmc5160"),
        ModuleKind::Plain => None,
    });
    let d = x.driver.as_ref().filter(|_| kind.is_some());
    // DIR is active for a step up, and a high DIR counts MSCNT down
    // (TMC2209 datasheet Rev. 1.09 p. 64, TMC5160 Rev. 1.17 p. 95).
    let limits = row
        .filter(|r| r.iter().any(|c| *c != 0.0))
        .map(|r| c.motor_limits(r, x.max_accel));
    let up = dev
        .and_then(|d| d.board.steppers().find(|(r, _)| r.name == x.motor.name))
        .map(|(_, s)| if s.dir.active_low { 1 } else { -1 });
    StepperObj {
        device: dev.map(|d| format!("devices.{}", d.name)),
        index: Some(x.motor.index),
        driver: kind.map(String::from),
        microsteps: Some(x.microsteps),
        steps_per_mm: Some(x.steps_per_mm()),
        max_velocity: limits.map(|l| l.0 * x.steps_per_mm()),
        max_accel: limits.map(|l| l.1 * x.steps_per_mm()),
        direction: Some(if x.invert { -1 } else { 1 }),
        mscnt_step: d
            .and(up)
            .map(|up| up * (256 / x.microsteps.clamp(1, 256)) as i16),
        interpolate: d.map(|d| d.interpolate),
        chopper: d.map(|d| {
            match d.chopper {
                Chopper::StealthChop => "stealthchop",
                Chopper::SpreadCycle => "spreadcycle",
            }
            .to_string()
        }),
        run_current: d.map(|d| d.run_current),
        sense_ohm: d.map(|d| d.sense_ohm),
        ..StepperObj::default()
    }
}

/// `steppers.<name>`.
pub(crate) fn stepper(s: &Statics, name: &str, look: Option<&Look<'_>>) -> StepperObj {
    let m = look.and_then(|l| l.status.motors.iter().find(|m| m.stepper == name));
    let cfg = s.stepper_facts.iter().find(|(n, _)| n == name);
    let facts = cfg.map(|(_, f)| f.clone()).unwrap_or_default();
    let stopped = look.is_some_and(|l| matches!(l.status.state, State::Faulted(_)));
    let offset = look.and_then(|l| l.status.offsets.iter().find(|(n, _)| n == name));
    StepperObj {
        device: m.map(|m| format!("devices.{}", m.device)).or(facts.device),
        index: m.map(|m| m.index).or(facts.index),
        reference_epoch: m.map(|m| m.reference_epoch),
        // Until a recover has read where the device stopped it.
        usteps: m.filter(|_| !stopped).map(|m| m.usteps),
        mm: m.map(|m| m.mm),
        stage_segment_rate: offset.map(|(_, o)| o.available),
        stage_max_rate: offset
            .and_then(|(_, o)| o.max_rate)
            .map(|r| (0.999 * r).floor()),
        ..facts
    }
}

/// `last_job`.
pub(crate) fn last_job(r: Option<&JobReport>) -> JobReportObj {
    JobReportObj {
        status: r.map(|r| r.status.clone()),
        output: r.map(|r| r.output.clone()),
        heaters: r.map(|r| r.heaters.clone()),
    }
}

/// `mesh`.
pub(crate) fn mesh(look: Option<&Look<'_>>) -> MeshObj {
    MeshObj {
        mesh: look.and_then(|l| {
            l.status
                .mesh
                .as_ref()
                .map(|(m, active)| convert::mesh(m, *active))
        }),
        age_s: look.map_or(0.0, |l| l.age_s),
    }
}

/// `calibration.eddy`.
pub(crate) fn eddy(e: Option<&EddyState>) -> EddyCalibrationObj {
    EddyCalibrationObj {
        probe: e.map(|e| format!("probes.{}", e.name)),
        problem: e.and_then(|e| e.problem.clone()),
        calibrated: e.and_then(|e| e.calibrated.clone()),
        uncalibrated: e.and_then(|e| e.uncalibrated.clone()),
        correction: e.and_then(|e| e.correction),
        tap: e.and_then(|e| e.tap.clone()),
        session: e.and_then(|e| e.session.clone()),
        last_reading: e.and_then(|e| e.last_reading.clone()),
        last_reading_t_s: e.and_then(|e| e.last_reading_t_s),
        sweep: e.and_then(|e| e.sweep),
        last_result: e.and_then(|e| e.last_result.clone()),
        closed: e.and_then(|e| e.closed.clone()),
    }
}

/// `sim`.
pub(crate) fn sim(look: Option<&Look<'_>>) -> SimObj {
    let s = look.and_then(|l| l.sim);
    SimObj {
        toolhead: s.map(|d| Axes3 {
            x: d.toolhead[0],
            y: d.toolhead[1],
            z: d.toolhead[2],
        }),
        can_bus_frames: s.and_then(|d| d.can_frames),
    }
}

/// Every object of one look, in model order.
pub(crate) fn build(s: &Statics, d: &DaemonPart, look: Option<&Look<'_>>) -> Vec<(String, Object)> {
    let st = look.map(|l| l.status);
    let mut v: Vec<(String, Object)> = vec![
        ("daemon".into(), Object::Daemon(daemon(d))),
        ("config".into(), Object::Config(config(s, d))),
        (
            "capabilities".into(),
            Object::Capabilities(s.capabilities.clone().unwrap_or_default()),
        ),
        ("machine".into(), Object::Machine(machine(look))),
        ("motion".into(), Object::Motion(motion(look))),
    ];
    for (n, t) in s.toolheads.iter().enumerate() {
        v.push((
            format!("toolheads.t{}", t.tool),
            Object::Toolhead(toolhead(s, n, look)),
        ));
    }
    v.push((TOOLHEAD_VIEW.into(), Object::Toolhead(view(s, look))));
    v.push(("shaper".into(), Object::Shaper(shaper(look))));
    v.push((
        "gcode_offset".into(),
        Object::GcodeOffset(GcodeOffsetObj {
            x: d.gcode_offset[0],
            y: d.gcode_offset[1],
            z: d.gcode_offset[2],
        }),
    ));
    v.push((
        "factors".into(),
        Object::Factors(FactorsObj {
            speed: d.factors.speed,
            flow: d.factors.flow,
        }),
    ));
    let heaters = names(
        st.into_iter()
            .flat_map(|s| s.heaters.iter().map(|h| h.name.as_str())),
        s.heaters.iter().map(|(n, _)| n.as_str()),
    );
    for n in heaters {
        let o = Object::Heater(heater(s, &n, look));
        v.push((format!("heaters.{n}"), o));
    }
    let fans = names(
        look.into_iter()
            .flat_map(|l| l.fans.iter().map(|f| f.name.as_str())),
        s.fans.iter().map(String::as_str),
    );
    for n in fans {
        let o = Object::Fan(fan(s, &n, look));
        v.push((format!("fans.{n}"), o));
    }
    let sensors = names(
        st.into_iter()
            .flat_map(|s| s.sensors.iter().map(|t| t.name.as_str())),
        s.sensors.iter().map(String::as_str),
    );
    for n in sensors {
        let o = Object::Sensor(sensor(&n, look));
        v.push((format!("sensors.{n}"), o));
    }
    let led_names: Vec<String> = st.map_or_else(Vec::new, |s| {
        convert::leds(s).into_iter().map(|l| l.name).collect()
    });
    let leds = names(
        led_names.iter().map(String::as_str),
        s.leds.iter().map(|(n, _)| n.as_str()),
    );
    for n in leds {
        let o = Object::Led(led(s, &n, look));
        v.push((format!("leds.{n}"), o));
    }
    let devices = names(
        st.into_iter()
            .flat_map(|s| s.devices.iter().map(|d| d.name.as_str())),
        s.devices.iter().map(|(n, _)| n.as_str()),
    );
    for n in devices {
        let o = Object::Device(device(s, &n, look));
        v.push((format!("devices.{n}"), o));
    }
    let steppers = names(
        st.into_iter()
            .flat_map(|s| s.motors.iter().map(|m| m.stepper.as_str())),
        s.steppers.iter().map(|(n, _, _)| n.as_str()),
    );
    for n in steppers {
        let o = Object::Stepper(stepper(s, &n, look));
        v.push((format!("steppers.{n}"), o));
    }
    for (n, p) in &s.probes {
        v.push((format!("probes.{n}"), Object::Probe(probe(p, look))));
    }
    for (n, a) in &s.accelerometers {
        v.push((
            format!("accelerometers.{n}"),
            Object::Accelerometer(a.clone()),
        ));
    }
    v.push((
        "job".into(),
        Object::Job(JobObj::from_status(d.job.as_ref())),
    ));
    v.push((
        "last_job".into(),
        Object::JobReport(last_job(d.last_job.as_ref())),
    ));
    v.push((
        "files".into(),
        Object::Files(FilesObj {
            dir: d.files_dir.clone(),
            files: d.files.clone(),
        }),
    ));
    v.push(("mesh".into(), Object::Mesh(mesh(look))));
    if s.eddy_probe.is_some() {
        v.push((
            "calibration.eddy".into(),
            Object::EddyCalibration(Box::new(eddy(d.eddy.as_ref()))),
        ));
    }
    v.push(("sim".into(), Object::Sim(sim(look))));
    for (n, p) in &d.plugins {
        v.push((format!("ext.{n}"), Object::Plugin(p.clone())));
    }
    v
}

/// A bed probe: its static facts, and the last result on the one Z homes
/// against, which is the one that measures.
fn probe(p: &ProbeObj, look: Option<&Look<'_>>) -> ProbeObj {
    let last = look
        .and_then(|l| l.status.last_probe.as_ref())
        .filter(|_| p.z_endstop)
        .map(probe_last);
    ProbeObj { last, ..p.clone() }
}

fn probe_last(r: &PointProbe) -> ProbeLast {
    ProbeLast {
        x: r.probe.0,
        y: r.probe.1,
        z: r.z,
        spread: r.spread,
        samples: u32::try_from(r.samples.len()).unwrap_or(u32::MAX),
        method: match r.kind {
            ProbeKind::Eddy => "scan",
            ProbeKind::Tap => "tap",
            ProbeKind::Switch | ProbeKind::LoadCell => "touch",
        }
        .into(),
    }
}

/// A machine-sourced object built now from a live look at `m`, for a
/// macro (`docs/dev/09-host.md`, "The object model"): the same
/// builder the publisher calls, on a look taken now (`machine.age_s` 0).
/// `None`: `id` is not machine-sourced (the daemon's own objects and
/// `sim` come from the published model). `Some(None)`: no such object.
pub(crate) fn live_object(s: &Statics, m: &Machine, id: &str) -> Option<Option<Object>> {
    let (head, name) = match id.split_once('.') {
        Some((h, n)) => (h, Some(n)),
        None => (id, None),
    };
    let machine_sourced = matches!(
        (head, name),
        ("machine" | "motion" | "toolhead" | "shaper" | "mesh", None)
            | (
                "toolheads"
                    | "heaters"
                    | "fans"
                    | "sensors"
                    | "leds"
                    | "devices"
                    | "steppers"
                    | "probes",
                Some(_)
            )
    );
    if !machine_sourced {
        return None;
    }
    let status = m.status();
    let fans = if head == "fans" { m.fans() } else { Vec::new() };
    let look = Look {
        status: &status,
        fans: &fans,
        lock_hold: m.longest_lock_hold().0,
        age_s: 0.0,
        sim: None,
    };
    let l = Some(&look);
    let known = |names: Vec<&str>, n: &str| names.contains(&n);
    Some(match (head, name) {
        ("machine", None) => Some(Object::Machine(machine(l))),
        ("motion", None) => Some(Object::Motion(motion(l))),
        ("toolhead", None) => Some(Object::Toolhead(view(s, l))),
        ("shaper", None) => Some(Object::Shaper(shaper(l))),
        ("mesh", None) => Some(Object::Mesh(mesh(l))),
        ("toolheads", Some(t)) => member_index(s, t).map(|n| Object::Toolhead(toolhead(s, n, l))),
        ("heaters", Some(n)) => known(s.heaters.iter().map(|h| h.0.as_str()).collect(), n)
            .then(|| Object::Heater(heater(s, n, l))),
        ("fans", Some(n)) => {
            known(s.fans.iter().map(String::as_str).collect(), n).then(|| Object::Fan(fan(s, n, l)))
        }
        ("sensors", Some(n)) => known(s.sensors.iter().map(String::as_str).collect(), n)
            .then(|| Object::Sensor(sensor(n, l))),
        ("leds", Some(n)) => known(s.leds.iter().map(|x| x.0.as_str()).collect(), n)
            .then(|| Object::Led(led(s, n, l))),
        ("devices", Some(n)) => known(s.devices.iter().map(|x| x.0.as_str()).collect(), n)
            .then(|| Object::Device(device(s, n, l))),
        ("steppers", Some(n)) => known(s.steppers.iter().map(|x| x.0.as_str()).collect(), n)
            .then(|| Object::Stepper(stepper(s, n, l))),
        ("probes", Some(n)) => {
            (s.probes.iter().find(|p| p.0 == n)).map(|(_, p)| Object::Probe(probe(p, l)))
        }
        _ => None,
    })
}

/// The index in `Statics::toolheads` of the member `t<n>` (`n` the tool
/// number, as the id writes it).
fn member_index(s: &Statics, member: &str) -> Option<usize> {
    let n = member.strip_prefix('t')?;
    s.toolheads.iter().position(|x| x.tool.to_string() == n)
}

/// `toolhead`: the active member of the collection (its `id` names it);
/// with none active, every field `null` and `active` false.
pub(crate) fn view(s: &Statics, look: Option<&Look<'_>>) -> ToolheadObj {
    match s.active {
        Some(n) => toolhead(s, n, look),
        None => ToolheadObj {
            id: None,
            name: None,
            tool: None,
            active: false,
            position: Axes4Opt::default(),
            live_position: Axes3Opt::default(),
            homed: AxesBool::default(),
            filament_diameter: None,
            nozzle_diameter: None,
            heater: None,
            part_fan: None,
            extruder_steppers: None,
            offset: Axes3::default(),
            firmware_retraction: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_api::objects::{Model, compute_delta, select_values};
    use kiseki_api::{Session, Summary};

    fn daemon_part() -> DaemonPart {
        DaemonPart {
            daemon: DaemonObj {
                summary: Summary::Idle,
                session: Session::Up,
                last_error: None,
                queue_running: None,
                queue_pending: 0,
                estop_latched: false,
                instance: "i".into(),
                version: "v".into(),
                started_wall: None,
                ext_hosts: vec![],
            },
            config: ConfigState {
                ok: true,
                file: "p.kdl".into(),
                errors: vec![],
                kind: kiseki_api::setup::ConfigKind::Ok,
                diagnostics: vec![],
            },
            job: None,
            last_job: None,
            gcode_offset: [0.0; 3],
            factors: kiseki_gcode::Factors::default(),
            files_dir: "/g".into(),
            files: None,
            eddy: None,
            plugins: Vec::new(),
        }
    }

    /// `fans.<name>.rule` is the machine's own rule (`FanConfig::bound`,
    /// what `set_fan` refuses), unquoted: `with-motors`, `cool`, or none.
    #[test]
    fn fan_rules_follow_the_machine() {
        let cfg = PrinterConfig::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/sim/trident-manta-extras.kdl"),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        let s = Statics::of(Some(&cfg));
        for f in &cfg.fans {
            let rule = s
                .fan_rules
                .iter()
                .find(|(n, _)| *n == f.name)
                .map(|(_, r)| *r);
            assert_eq!(rule, f.bound().map(|b| b.trim_matches('`')), "{}", f.name);
        }
        let get = |n: &str| s.fan_rules.iter().find(|(f, _)| f == n).map(|(_, r)| *r);
        assert_eq!(get("controller"), Some("with-motors"));
        assert_eq!(get("bay-fan"), Some("cool"));
        assert_eq!(get("exhaust"), None);
    }

    /// Two toolheads (synthetic: no config has two yet). Switching the
    /// active one sends one delta with every selected field of `toolhead`
    /// in full, `id` included; `active` is true on the one `toolhead.id`
    /// names.
    #[test]
    fn active_toolhead_switch_is_one_full_delta() {
        let mut s = Statics::of(None);
        s.toolheads = vec![
            ToolheadStatic {
                tool: 0,
                name: Some("left".into()),
                extruder_steppers: Some(vec!["e0".into()]),
                filament_diameter: Some(1.75),
                nozzle_diameter: Some(0.4),
                heater: Some("hotend".into()),
                part_fan: Some("part".into()),
                firmware_retraction: true,
            },
            ToolheadStatic {
                tool: 1,
                name: Some("right".into()),
                extruder_steppers: Some(vec!["e1".into()]),
                filament_diameter: Some(1.75),
                nozzle_diameter: Some(0.6),
                heater: Some("hotend1".into()),
                part_fan: None,
                firmware_retraction: false,
            },
        ];
        let d = daemon_part();
        let model = |active: usize, s: &mut Statics| {
            s.active = Some(active);
            Model {
                seq: 1,
                generation: 1,
                objects: build(s, &d, None),
            }
        };
        let m0 = model(0, &mut s);
        let m1 = model(1, &mut s);
        let select: kiseki_api::objects::Selection = [
            (
                "toolhead".to_string(),
                Some(vec!["id".into(), "nozzle_diameter".into(), "homed".into()]),
            ),
            ("toolheads.t1".to_string(), Some(vec!["active".into()])),
        ]
        .into();
        let a = select_values(&m0.values(), &m0, &select);
        let b = select_values(&m1.values(), &m1, &select);
        let (changed, added, removed) = compute_delta(&a, &b).unwrap();
        assert!(added.is_empty() && removed.is_empty());
        assert_eq!(
            changed["toolhead"],
            serde_json::json!({
                "id": "toolheads.t1",
                "nozzle_diameter": 0.6,
                "homed": {"x": false, "y": false, "z": false},
            })
        );
        assert_eq!(changed["toolheads.t1"], serde_json::json!({"active": true}));
        // The view names an active toolhead.
        let v = m1.values();
        let id = v["toolhead"]["id"].as_str().unwrap();
        assert_eq!(v[id]["active"], serde_json::json!(true));
        assert_eq!(v["toolheads.t0"]["active"], serde_json::json!(false));
        // No change: no delta.
        assert!(compute_delta(&b, &b).is_none());
    }

    /// Without a loaded config there are no collections, and toolhead 0
    /// is still there and active.
    #[test]
    fn toolhead_zero_exists_without_a_config() {
        let s = Statics::of(None);
        let objs = build(&s, &daemon_part(), None);
        let m = Model {
            seq: 1,
            generation: 1,
            objects: objs,
        };
        let v = m.values();
        assert_eq!(v["toolheads.t0"]["active"], serde_json::json!(true));
        assert_eq!(v["toolhead"]["id"], serde_json::json!("toolheads.t0"));
        assert_eq!(v["toolheads.t0"]["name"], serde_json::Value::Null);
        assert_eq!(v["toolheads.t0"]["tool"], serde_json::json!(0));
        assert!(m.get("heaters.bed").is_none());
    }

    fn model_of(config: &str) -> Model {
        let cfg = PrinterConfig::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(config),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        let s = Statics::of(Some(&cfg));
        Model {
            seq: 1,
            generation: 1,
            objects: build(&s, &daemon_part(), None),
        }
    }

    /// The toolhead object carries the config's name and tool number and
    /// links to its heater, part fan and extruder steppers by id.
    #[test]
    fn the_toolhead_names_its_parts() {
        let v = model_of("../../configs/printers/ender3-skr-mini-test-fixture.kdl").values();
        let t = &v["toolheads.t0"];
        assert_eq!(t["name"], serde_json::json!("t0"));
        assert_eq!(t["tool"], serde_json::json!(0));
        assert_eq!(t["active"], serde_json::json!(true));
        assert_eq!(t["heater"], serde_json::json!("heaters.hotend"));
        assert_eq!(t["part_fan"], serde_json::json!("fans.part"));
        assert_eq!(
            t["extruder_steppers"],
            serde_json::json!(["steppers.extruder"])
        );
        assert_eq!(t["nozzle_diameter"], serde_json::json!(0.4));
        assert_eq!(v["toolhead"], *t, "the view is toolhead 0");
        // Every relation names an object of the model.
        for rel in ["heater", "part_fan"] {
            let id = t[rel].as_str().unwrap();
            assert!(v.contains_key(id), "{id}");
        }
        assert!(v.contains_key("steppers.extruder"));
    }

    /// A toolhead numbered 2 whose heater and fans have other names: its id
    /// follows the tool number and its links the config's names; toolhead
    /// 0 stays, inactive and empty.
    #[test]
    fn the_toolhead_id_follows_its_tool_number() {
        let m = model_of("../../configs/sim/ender3-toolhead-names.kdl");
        let v = m.values();
        let t = &v["toolheads.t2"];
        assert_eq!(t["id"], serde_json::json!("toolheads.t2"));
        assert_eq!(t["name"], serde_json::json!("left"));
        assert_eq!(t["tool"], serde_json::json!(2));
        assert_eq!(t["active"], serde_json::json!(true));
        assert_eq!(t["heater"], serde_json::json!("heaters.melt"));
        assert_eq!(t["part_fan"], serde_json::json!("fans.blower"));
        assert_eq!(v["toolhead"]["id"], serde_json::json!("toolheads.t2"));
        assert_eq!(v["toolhead"]["name"], serde_json::json!("left"));
        let z = &v["toolheads.t0"];
        assert_eq!(z["active"], serde_json::json!(false));
        assert_eq!(z["name"], serde_json::Value::Null);
        assert_eq!(z["heater"], serde_json::Value::Null);
        assert_eq!(z["extruder_steppers"], serde_json::Value::Null);
        // The model's ids are the ones the macro resolver knows.
        let cfg = PrinterConfig::load(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../configs/sim/ender3-toolhead-names.kdl"),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        let s = Statics::of(Some(&cfg));
        let ids: Vec<&str> = m
            .objects
            .iter()
            .map(|(id, _)| id.as_str())
            .filter(|id| id.starts_with("toolhead"))
            .collect();
        assert_eq!(ids, ["toolheads.t0", "toolheads.t2", "toolhead"]);
        let macro_ids: Vec<String> = kiseki_config::macros::object_ids(&cfg)
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| id.starts_with("toolhead"))
            .collect();
        assert_eq!(macro_ids, ids);
        // A macro's live read finds each toolhead by its tool number.
        assert!(matches!(
            live_object_static(&s, "toolheads.t2"),
            Some(Object::Toolhead(t)) if t.name.as_deref() == Some("left")
        ));
        assert!(live_object_static(&s, "toolheads.t02").is_none());
        assert!(live_object_static(&s, "toolheads.t1").is_none());
    }

    /// The static facts of `docs/dev/09-host.md`, "The object model",
    /// come from the config: what each axis homes against, what
    /// each heater heats, each stepper's driver, the toolhead's firmware
    /// retraction, the probes (a switch Z homes against is `probes.z`) and
    /// the accelerometers with their axes; `capabilities` is the config's.
    #[test]
    fn the_static_facts_come_from_the_config() {
        use serde_json::json;
        let v = model_of("../../configs/printers/trident-manta-ebb36.kdl").values();
        let axes = &v["config"]["axes"];
        assert_eq!(axes["x"]["homing"], json!("sensorless"));
        assert_eq!(axes["z"]["homing"], json!("switch"));
        assert_eq!(v["heaters.bed"]["kind"], json!("bed"));
        assert_eq!(v["heaters.hotend"]["kind"], json!("hotend"));
        assert_eq!(v["heaters.bed"]["min_extrude_temp"], json!(null));
        assert_eq!(v["heaters.hotend"]["min_extrude_temp"], json!(170.0));
        let a = &v["steppers.belt-a"];
        assert_eq!(a["driver"], json!("tmc2209"));
        assert_eq!(a["reference_epoch"], json!(null), "no machine");
        assert_eq!(v["toolheads.t0"]["firmware_retraction"], json!(false));
        assert_eq!(
            v["probes.z"],
            json!({"kind": "switch", "offset": {"x": 0.0, "y": 0.0}, "z_endstop": true, "last": null})
        );
        assert_eq!(
            v["capabilities"]["z_tilt"],
            json!({"available": true, "reason": null})
        );
        let gantry = &v["capabilities"]["quad_gantry_level"];
        assert_eq!(gantry["available"], json!(false));
        assert!(
            gantry["reason"]
                .as_str()
                .unwrap()
                .contains("no `quad-gantry-level`")
        );
        assert_eq!(
            v["capabilities"]["eddy_calibration"]["available"],
            json!(false)
        );
        assert!(!v.keys().any(|k| k.starts_with("accelerometers.")));
        // The eddy Ender: its probe, Z homing on it, firmware retraction.
        let v = model_of("../../configs/printers/ender3-skr-mini-test-fixture.kdl").values();
        assert_eq!(v["config"]["axes"]["z"]["homing"], json!("eddy"));
        assert_eq!(v["probes.eddy"]["kind"], json!("eddy"));
        assert_eq!(v["probes.eddy"]["z_endstop"], json!(true));
        assert!(!v.contains_key("probes.z"));
        assert_eq!(v["toolheads.t0"]["firmware_retraction"], json!(true));
        assert_eq!(v["toolhead"]["firmware_retraction"], json!(true));
        // An accelerometer measuring both axes.
        let v = model_of("../../configs/sim/corexy-accel-ebb36.kdl").values();
        assert_eq!(
            v["accelerometers.toolhead"],
            json!({"device": "devices.tool", "chip": "adxl345", "axes": ["x", "y"]})
        );
        assert_eq!(v["capabilities"]["resonance_y"]["available"], json!(true));
        // The load cell Z homes against is a probe.
        let v = model_of("../../configs/sim/sovol-sv06-ace-load-cell.kdl").values();
        assert_eq!(v["config"]["axes"]["z"]["homing"], json!("load_cell"));
        let cell: Vec<&String> = v.keys().filter(|k| k.starts_with("probes.")).collect();
        assert_eq!(cell.len(), 1, "{cell:?}");
        assert_eq!(v[cell[0]]["kind"], json!("load_cell"));
        // A gantry on four Z motors levels with its own procedure.
        let v = model_of("../../configs/sim/sovol-sv08-eddy.kdl").values();
        assert_eq!(
            v["capabilities"]["quad_gantry_level"],
            json!({"available": true, "reason": null})
        );
        assert_eq!(v["capabilities"]["z_tilt"]["available"], json!(false));
        // One with neither: `level_z` tells them apart by the config's reasons.
        let v = model_of("../../configs/printers/ender3-skr-mini-eddy.kdl").values();
        let caps: CapabilitiesObj = serde_json::from_value(v["capabilities"].clone()).unwrap();
        assert_eq!(
            caps.level_z().1.as_deref(),
            Some("no `z-tilt` or `quad-gantry-level` in the printer config")
        );
        // Without a config every capability is null.
        let m = Model {
            seq: 1,
            generation: 1,
            objects: build(&Statics::of(None), &daemon_part(), None),
        };
        let caps = &m.values()["capabilities"];
        for f in [
            "probe",
            "bed_mesh",
            "z_tilt",
            "quad_gantry_level",
            "eddy_calibration",
            "resonance_x",
            "resonance_y",
        ] {
            assert_eq!(caps[f], serde_json::Value::Null, "{f}");
        }
    }

    /// `last` is the measured point of the bed, not the nozzle's, and its
    /// method follows from the kind of probe.
    #[test]
    fn the_last_probe_says_how_it_was_measured() {
        for (kind, method) in [
            (ProbeKind::Eddy, "scan"),
            (ProbeKind::Tap, "tap"),
            (ProbeKind::Switch, "touch"),
            (ProbeKind::LoadCell, "touch"),
        ] {
            let last = probe_last(&PointProbe {
                nozzle: (10.0, 20.0),
                probe: (12.0, 25.0),
                z: 0.1,
                samples: vec![0.09, 0.11],
                spread: 0.02,
                kind,
            });
            assert_eq!(
                serde_json::to_value(last).unwrap(),
                serde_json::json!({"x": 12.0, "y": 25.0, "z": 0.1, "spread": 0.02, "samples": 2, "method": method}),
                "{kind}"
            );
        }
    }

    /// `live_object`'s toolhead lookup, without a machine.
    fn live_object_static(s: &Statics, id: &str) -> Option<Object> {
        let n = member_index(s, id.strip_prefix("toolheads.")?)?;
        Some(Object::Toolhead(toolhead(s, n, None)))
    }
}
