// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Klipper-shaped printer objects, built from the daemon's object
//! model. Pure: a [`kiseki_api::objects::Model`] and a little context in,
//! a map of Klipper objects out. No I/O, no state of its own.
//!
//! The mapping and every placeholder are in this module. In short:
//!
//! | Kiseki | Klipper |
//! |---|---|
//! | a toolhead's heater (`toolheads.t<n>.heater`) | `extruder` for the lowest tool number, `extruder<n>` for any other |
//! | `heaters.bed` | `heater_bed` |
//! | any other heater | `heater_generic <name>` |
//! | `sensors.<name>` | `temperature_sensor <name>` |
//! | the active toolhead's part fan (`toolhead.part_fan`) | `fan` |
//! | a fan with a heater link or the `cool` rule | `heater_fan <name>` |
//! | a fan with the `with-motors` rule | `controller_fan <name>` |
//! | any other fan | `fan_generic <name>` |
//!
//! | `leds.<name>` of kind `led` | `led <name>` |
//! | `leds.<name>` of kind `neopixel` | `neopixel <name>` |
//! | `devices.<name>` | `mcu <name>` (the first device also as `mcu`) |
//! | `probes.<name>` | `probe` |
//!
//! Units are the same in both (fan duty and heater duty are 0..1, as
//! Klipper's `speed` and `power`); positions are four-element
//! `[X, Y, Z, E]` arrays.

use kiseki_api::objects::{
    Axes3Opt, ConfigObj, DeviceObj, FanObj, HeaterObj, JobObj, LedObj, Model, Object, SensorObj,
    ShaperObj, ToolheadObj,
};
use kiseki_api::{JobStatus, MacroInfo, MeshState, ObjectState, Summary};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The extrusion minimum this shim assumes for `extruder.can_extrude`,
/// °C: the daemon does not publish the configured one
/// (`kiseki_config::MIN_EXTRUDE_TEMP_DEFAULT` is the same value).
pub const ASSUMED_MIN_EXTRUDE_TEMP: f64 = 170.0;

/// The one bed-mesh profile name this shim reports: Kiseki holds one
/// mesh and keeps no named profiles.
pub const MESH_PROFILE: &str = "default";

/// The objects of one look, by Klipper name.
pub type Objects = BTreeMap<String, Value>;

/// What the model does not hold.
#[derive(Debug, Clone, Default)]
pub struct ViewCtx {
    /// The daemon's G-code directory (`files.dir`), for
    /// `virtual_sdcard.file_path`.
    pub gcode_dir: Option<String>,
    /// Seconds the shim has been running (Klipper's `eventtime` base).
    pub uptime_s: f64,
    /// Lowest and highest temperature seen per Klipper sensor name.
    pub extremes: BTreeMap<String, (f64, f64)>,
    /// `system_stats` as the host reports it.
    pub system: Value,
    /// The layer count of the file being printed, from its slicer
    /// metadata (`print_stats.info.total_layer`); `None` when the file
    /// was not parsed or says nothing.
    pub total_layer: Option<u64>,
    /// The config's G-code macros (`macros.list`, which is a method and
    /// not an object): the `gcode_macro <name>` objects, the
    /// `gcode_macro` sections of `configfile` and `printer.gcode.help`.
    pub macros: Vec<MacroInfo>,
    /// The running job's labelled objects (`job.objects`, also a
    /// method), for `exclude_object.objects`.
    pub job_objects: Vec<ObjectState>,
    /// The active toolhead's nozzle diameter, for `configfile`.
    pub nozzle_diameter: Option<f64>,
    /// The active toolhead's filament diameter, for `configfile`.
    pub filament_diameter: Option<f64>,
}

/// A finite number, else `null` (JSON has no NaN).
pub(crate) fn num(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// An optional number.
pub(crate) fn onum(v: Option<f64>) -> Value {
    v.map_or(Value::Null, num)
}

/// X, Y, Z, E as Klipper's four-element position.
fn coord4(p: Axes3Opt, e: f64) -> Value {
    json!([
        onum(p.x.or(Some(0.0))),
        onum(p.y.or(Some(0.0))),
        onum(p.z.or(Some(0.0))),
        num(e)
    ])
}

/// The Klipper names of the configured things, in model order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    /// Heaters: object id, Klipper name.
    pub heaters: Vec<(String, String)>,
    /// Temperature sensors: object id, Klipper name.
    pub sensors: Vec<(String, String)>,
    /// Fans: object id, Klipper name.
    pub fans: Vec<(String, String)>,
    /// LEDs: object id, Klipper name (`led <n>` or `neopixel <n>`).
    pub leds: Vec<(String, String)>,
    /// Devices: object id, Klipper name (`mcu <n>`).
    pub devices: Vec<(String, String)>,
    /// Each device's board id, in the order of `devices`.
    pub device_boards: Vec<String>,
    /// The probe, if the printer has one: object id and config name.
    pub probe: Option<(String, String)>,
    /// `probe` is the one Z homes against.
    pub probe_z_endstop: bool,
    /// The configured toolheads, by tool number, with their Klipper
    /// extruder names.
    pub extruders: Vec<Extruder>,
}

/// One configured toolhead as Klipper sees it: an extruder object named
/// after its tool number, which carries its heater.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extruder {
    /// The toolhead's object id (`toolheads.t0`).
    pub toolhead: String,
    /// Its heater's object id, if it names one.
    pub heater: Option<String>,
    /// The Klipper name: `extruder` for the lowest tool number (tool 0 on
    /// every printer that numbers its toolheads from 0), `extruder<n>`
    /// for tool `n` otherwise.
    pub name: String,
}

impl Names {
    /// The extruder whose heater is `id`, if any.
    pub fn extruder_of_heater(&self, id: &str) -> Option<&Extruder> {
        self.extruders
            .iter()
            .find(|e| e.heater.as_deref() == Some(id))
    }
}

impl Names {
    /// The Klipper name of an object id, if it has one.
    pub fn of(&self, id: &str) -> Option<&str> {
        self.heaters
            .iter()
            .chain(&self.sensors)
            .chain(&self.fans)
            .chain(&self.leds)
            .chain(&self.devices)
            .find(|(i, _)| i == id)
            .map(|(_, n)| n.as_str())
    }
}

/// The last component of a collection id (`heaters.bed` -> `bed`).
fn member(id: &str) -> &str {
    id.split_once('.').map_or(id, |(_, n)| n)
}

/// Work out every Klipper name from the model.
pub fn names(model: &Model) -> Names {
    let th = toolhead(model);
    let part = th.and_then(|t| t.part_fan.clone());
    let mut n = Names {
        extruders: extruders(model),
        ..Names::default()
    };
    for (id, o) in &model.objects {
        match o {
            Object::Heater(_) => {
                let name = if let Some(e) = n.extruder_of_heater(id) {
                    e.name.clone()
                } else if member(id) == "bed" {
                    "heater_bed".to_string()
                } else {
                    format!("heater_generic {}", member(id))
                };
                n.heaters.push((id.clone(), name));
            }
            Object::Sensor(_) => n
                .sensors
                .push((id.clone(), format!("temperature_sensor {}", member(id)))),
            Object::Fan(f) => {
                let name = if Some(id.as_str()) == part.as_deref() {
                    "fan".to_string()
                } else if f.rule.as_deref() == Some("with-motors") {
                    format!("controller_fan {}", member(id))
                } else if f.rule.as_deref() == Some("cool") || f.heater.is_some() {
                    format!("heater_fan {}", member(id))
                } else {
                    format!("fan_generic {}", member(id))
                };
                n.fans.push((id.clone(), name));
            }
            Object::Led(l) => {
                let word = if l.kind == "neopixel" {
                    "neopixel"
                } else {
                    "led"
                };
                n.leds.push((id.clone(), format!("{word} {}", member(id))));
            }
            Object::Device(d) => {
                n.devices.push((id.clone(), format!("mcu {}", member(id))));
                n.device_boards.push(d.board.clone());
            }
            // The bed probe: the one Z homes against, else the first (an
            // eddy probe that is configured and not the Z endstop).
            Object::Probe(p) if n.probe.is_none() || (p.z_endstop && !n.probe_z_endstop) => {
                n.probe = Some((id.clone(), member(id).to_string()));
                n.probe_z_endstop = p.z_endstop;
            }
            _ => {}
        }
    }
    n
}

/// The configured toolheads (a member with a config name; toolhead 0
/// of a config that declares none has none) by tool number, with their
/// Klipper names.
fn extruders(model: &Model) -> Vec<Extruder> {
    let mut ths: Vec<(u32, &str, &ToolheadObj)> = model
        .objects
        .iter()
        .filter_map(|(id, o)| match o {
            Object::Toolhead(t) if id.starts_with("toolheads.") && t.name.is_some() => {
                Some((t.tool?, id.as_str(), t))
            }
            _ => None,
        })
        .collect();
    ths.sort_by_key(|(tool, _, _)| *tool);
    let lowest = ths.first().map(|(tool, _, _)| *tool);
    ths.into_iter()
        .map(|(tool, id, t)| Extruder {
            toolhead: id.to_string(),
            heater: t.heater.clone(),
            name: if Some(tool) == lowest {
                "extruder".to_string()
            } else {
                format!("extruder{tool}")
            },
        })
        .collect()
}

/// The active toolhead view.
fn toolhead(model: &Model) -> Option<&ToolheadObj> {
    match model.get(kiseki_api::objects::TOOLHEAD_VIEW) {
        Some(Object::Toolhead(t)) => Some(t),
        _ => None,
    }
}

pub(crate) fn heater_of<'a>(model: &'a Model, id: &str) -> Option<&'a HeaterObj> {
    match model.get(id) {
        Some(Object::Heater(h)) => Some(h),
        _ => None,
    }
}

pub(crate) fn led_of<'a>(model: &'a Model, id: &str) -> Option<&'a LedObj> {
    match model.get(id) {
        Some(Object::Led(l)) => Some(l),
        _ => None,
    }
}

pub(crate) fn device_of<'a>(model: &'a Model, id: &str) -> Option<&'a DeviceObj> {
    match model.get(id) {
        Some(Object::Device(d)) => Some(d),
        _ => None,
    }
}

/// The bed mesh in hand, if there is one.
pub(crate) fn mesh_of(model: &Model) -> Option<&MeshState> {
    model.objects.iter().find_map(|(_, o)| match o {
        Object::Mesh(m) => m.mesh.as_ref(),
        _ => None,
    })
}

/// The input shapers in force, if the model carries them.
pub(crate) fn shaper_of(model: &Model) -> Option<&ShaperObj> {
    model.objects.iter().find_map(|(_, o)| match o {
        Object::Shaper(s) => Some(s),
        _ => None,
    })
}

fn fan_of<'a>(model: &'a Model, id: &str) -> Option<&'a FanObj> {
    match model.get(id) {
        Some(Object::Fan(f)) => Some(f),
        _ => None,
    }
}

fn sensor_of<'a>(model: &'a Model, id: &str) -> Option<&'a SensorObj> {
    match model.get(id) {
        Some(Object::Sensor(s)) => Some(s),
        _ => None,
    }
}

/// `webhooks.state` and `state_message` from the daemon's summary: what a
/// front end's connection state machine watches.
pub fn webhooks(model: &Model) -> (String, String) {
    let d = model.daemon();
    let m = model.machine();
    let summary = d.map(|d| d.summary);
    let state = match summary {
        Some(Summary::ConfigError) => "error",
        Some(Summary::NoDevice | Summary::Connecting) => "startup",
        Some(Summary::Idle | Summary::Printing | Summary::Paused) => "ready",
        Some(Summary::Faulted | Summary::Shutdown) => "shutdown",
        None => "startup",
    };
    let message = match summary {
        Some(Summary::ConfigError) => model
            .config()
            .map(|c| c.errors.join("; "))
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "the printer config does not load".into()),
        Some(Summary::Faulted) => m
            .and_then(|m| m.reason.clone())
            .unwrap_or_else(|| "the machine is faulted".into()),
        Some(Summary::Shutdown) => "the machine was shut down".into(),
        Some(Summary::NoDevice) => d
            .and_then(|d| d.last_error.clone())
            .unwrap_or_else(|| "no session".into()),
        Some(Summary::Connecting) => "bringing the machine up".into(),
        _ => "Printer is ready".into(),
    };
    (state.into(), message)
}

/// `print_stats.state` for a job state (`last_job`'s `interrupted`
/// included).
pub fn print_state(state: &str) -> &'static str {
    match state {
        "running" | "pausing" => "printing",
        "paused" => "paused",
        // Still running until it has stopped; `cancelled` follows.
        "cancelling" => "printing",
        "done" => "complete",
        "cancelled" => "cancelled",
        "failed" | "interrupted" => "error",
        // `none`, `idle`, anything new.
        _ => "standby",
    }
}

/// Is a job on the machine now (printing or paused)?
pub fn job_live(job: Option<&JobObj>) -> bool {
    matches!(
        job.map(|j| j.state.as_str()),
        Some("running" | "pausing" | "paused" | "cancelling")
    )
}

/// What the job layer says about the print now: the figures
/// `print_stats` reports, with the daemon's own job state and id beside
/// them (what the shim's history is built from, `crate::history`).
///
/// It comes from the running job, or from the last finished one when
/// there is none (Klipper keeps the last print's figures until the next
/// one starts). `None` when the daemon has never had a job.
#[derive(Debug, Clone, PartialEq)]
pub struct JobSnapshot {
    /// The file being printed.
    pub filename: String,
    /// The daemon's job id: new for every started job, unique across
    /// daemon restarts.
    pub id: Option<String>,
    /// `print_stats.state`.
    pub state: &'static str,
    /// The daemon's own job state (`running`, `done`, `interrupted`...).
    pub kiseki_state: String,
    /// Why it failed, when it did.
    pub message: Option<String>,
    /// The layer being printed.
    pub layer: Option<u32>,
    /// Seconds since it started, time paused included.
    pub total_duration: f64,
    /// Seconds printing.
    pub print_duration: f64,
    /// Filament used, mm (a placeholder: the daemon does not count it,
    /// K-717).
    pub filament_used: f64,
}

/// The job as of this look.
pub fn job_snapshot(model: &Model) -> Option<JobSnapshot> {
    let job = model.job().filter(|j| j.state != "none");
    let last = model
        .last_job()
        .and_then(|l| l.status.as_ref())
        .filter(|_| job.is_none());
    let (name, kiseki_state, id, message, layer, elapsed, paused) = match (job, last) {
        (Some(j), _) => (
            j.name.clone().unwrap_or_default(),
            j.state.clone(),
            j.id.clone(),
            j.reason.clone(),
            j.layer,
            j.elapsed_s.unwrap_or(0.0),
            j.paused_s.unwrap_or(0.0),
        ),
        (None, Some(l)) => (
            l.name.clone(),
            l.state.clone(),
            l.id.clone(),
            l.reason.clone(),
            l.layer,
            l.elapsed_s,
            l.paused_s,
        ),
        (None, None) => return None,
    };
    Some(JobSnapshot {
        filename: name,
        state: print_state(&kiseki_state),
        kiseki_state,
        id,
        message,
        layer,
        total_duration: elapsed,
        print_duration: (elapsed - paused).max(0.0),
        filament_used: 0.0,
    })
}

/// `print_stats`, from the same snapshot the history is built from.
fn print_stats(model: &Model, ctx: &ViewCtx) -> Value {
    let snap = job_snapshot(model);
    let total_layer = match &snap {
        // Only while a file is on the machine: the layer count belongs
        // to that file.
        Some(_) => ctx.total_layer.map_or(Value::Null, Value::from),
        None => Value::Null,
    };
    json!({
        "filename": snap.as_ref().map(|s| s.filename.clone()).unwrap_or_default(),
        "total_duration": num(snap.as_ref().map_or(0.0, |s| s.total_duration)),
        "print_duration": num(snap.as_ref().map_or(0.0, |s| s.print_duration)),
        // Placeholder: the daemon does not publish filament used (K-717).
        "filament_used": snap.as_ref().map_or(0.0, |s| s.filament_used),
        "state": snap.as_ref().map_or("standby", |s| s.state),
        "message": snap.as_ref().and_then(|s| s.message.clone()).unwrap_or_default(),
        "info": {
            // From the file's slicer metadata (`crate::metastore`); null
            // when the file says nothing or was not parsed.
            "total_layer": total_layer,
            "current_layer": snap.as_ref().and_then(|s| s.layer).map_or(Value::Null, Value::from),
        },
    })
}

/// `virtual_sdcard`: the job's file position in the G-code directory.
fn virtual_sdcard(model: &Model, ctx: &ViewCtx) -> Value {
    let job = model.job().filter(|j| j.state != "none");
    let path = job
        .and_then(|j| j.name.as_ref())
        .map(|n| match &ctx.gcode_dir {
            Some(d) => format!("{}/{n}", d.trim_end_matches('/')),
            None => n.clone(),
        });
    json!({
        "file_path": path.map_or(Value::Null, Value::String),
        "progress": num(job.and_then(|j| j.progress).unwrap_or(0.0)),
        "is_active": job.is_some_and(|j| j.state == "running"),
        "file_position": job.and_then(|j| j.bytes).unwrap_or(0),
        "file_size": job.and_then(|j| j.total_bytes).unwrap_or(0),
    })
}

/// `toolhead`: axes, limits and the position.
fn toolhead_obj(model: &Model, names: &Names, th: Option<&ToolheadObj>, ctx: &ViewCtx) -> Value {
    let homed: String = th
        .map(|t| {
            ["x", "y", "z"]
                .iter()
                .zip(t.homed.to_array())
                .filter(|(_, h)| *h)
                .map(|(a, _)| *a)
                .collect()
        })
        .unwrap_or_default();
    let cfg = model.config();
    let axis = |pick: fn(&ConfigObj) -> [Option<f64>; 3]| -> Value {
        let a = cfg.map(pick).unwrap_or([None; 3]);
        json!([onum(a[0]), onum(a[1]), onum(a[2]), 0.0])
    };
    let motion = model.objects.iter().find_map(|(_, o)| match o {
        Object::Motion(m) => Some(m),
        _ => None,
    });
    let limit = |live: Option<f64>, conf: Option<f64>| onum(live.or(conf));
    json!({
        "homed_axes": homed,
        "axis_minimum": axis(|c| [c.axes.x.min, c.axes.y.min, c.axes.z.min]),
        "axis_maximum": axis(|c| [c.axes.x.max, c.axes.y.max, c.axes.z.max]),
        // Placeholder: the commanded G-code position is macro-only in the
        // daemon, so the live position stands in for it (K-717).
        "position": coord4(th.map(|t| t.live_position).unwrap_or_default(), 0.0),
        // The active toolhead's extruder, when it has a heater to report.
        "extruder": th
            .and_then(|t| t.id.as_deref())
            .and_then(|id| names.extruders.iter().find(|e| e.toolhead == id))
            .filter(|e| e.heater.is_some())
            .map_or("", |e| e.name.as_str()),
        "max_velocity": limit(
            motion.and_then(|m| m.velocity),
            cfg.and_then(|c| c.kinematics.max_velocity),
        ),
        "max_accel": limit(
            motion.and_then(|m| m.accel),
            cfg.and_then(|c| c.kinematics.max_accel),
        ),
        "square_corner_velocity": limit(
            motion.and_then(|m| m.square_corner_velocity),
            cfg.and_then(|c| c.kinematics.square_corner_velocity),
        ),
        // Placeholders: the daemon has no print-time clock in the API.
        "minimum_cruise_ratio": 0.0,
        "print_time": num(ctx.uptime_s),
        "estimated_print_time": num(ctx.uptime_s),
        "stalls": 0,
    })
}

/// `gcode_move`: the live G-code offset is Klipper's `homing_origin`.
fn gcode_move(model: &Model, th: Option<&ToolheadObj>) -> Value {
    let off = model.gcode_offset();
    let (ox, oy, oz) = off.map_or((0.0, 0.0, 0.0), |o| (o.x, o.y, o.z));
    let live = th.map(|t| t.live_position).unwrap_or_default();
    let gcode_pos = Axes3Opt {
        x: live.x.map(|v| v - ox),
        y: live.y.map(|v| v - oy),
        z: live.z.map(|v| v - oz),
    };
    // The `factors` object is in percent; the front ends want ratios.
    let (speed, flow) = model
        .factors()
        .map_or((1.0, 1.0), |f| (f.speed / 100.0, f.flow / 100.0));
    json!({
        "speed_factor": num(speed),
        // Placeholders: the modal G90/G91 state is not published (K-717).
        "speed": 0.0,
        "extrude_factor": num(flow),
        "absolute_coordinates": true,
        "absolute_extrude": true,
        "homing_origin": json!([num(ox), num(oy), num(oz), 0.0]),
        "position": coord4(live, 0.0),
        "gcode_position": coord4(gcode_pos, 0.0),
    })
}

/// `motion_report`: the live position; the velocities are not in the API
/// (only in the diagnostic monitor feed).
fn motion_report(model: &Model, th: Option<&ToolheadObj>) -> Value {
    let steppers: Vec<String> = model
        .objects
        .iter()
        .filter(|(_, o)| matches!(o, Object::Stepper(_)))
        .map(|(id, _)| member(id).to_string())
        .collect();
    json!({
        "live_position": coord4(th.map(|t| t.live_position).unwrap_or_default(), 0.0),
        "live_velocity": 0.0,
        "live_extruder_velocity": 0.0,
        "steppers": steppers,
        "trapq": ["toolhead", "extruder"],
    })
}

/// A heater as Klipper reports it (`temperature`, `target`, `power`).
fn heater_fields(h: &HeaterObj) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("temperature".into(), onum(h.temp));
    m.insert("target".into(), onum(h.target.or(Some(0.0))));
    m.insert("power".into(), onum(h.duty.or(Some(0.0))));
    m
}

/// A fan as Klipper reports it (`speed` 0..1, `rpm`).
fn fan_fields(f: &FanObj) -> Value {
    json!({
        "speed": onum(f.duty.or(Some(0.0))),
        // No tachometer anywhere in Kiseki.
        "rpm": Value::Null,
    })
}

/// An LED as Klipper reports it: `color_data`, one `[r, g, b, w]` per
/// LED. A Kiseki `neopixel` carries exactly that. A Kiseki `led` is a
/// single channel with a brightness and no colour of its own, so its
/// brightness is reported as white (`[0, 0, 0, b]`), which is what such
/// an LED or strip almost always is.
fn led_fields(l: &LedObj) -> Value {
    let colors: Vec<Value> = match (&l.colors, l.brightness) {
        (Some(c), _) if !c.is_empty() => c
            .iter()
            .map(|c| json!([num(c[0]), num(c[1]), num(c[2]), num(c[3])]))
            .collect(),
        (_, Some(b)) => vec![json!([0.0, 0.0, 0.0, num(b)])],
        _ => Vec::new(),
    };
    json!({"color_data": colors})
}

/// A temperature sensor, with the extremes the shim has tracked.
fn sensor_fields(s: &SensorObj, name: &str, ctx: &ViewCtx) -> Value {
    let (lo, hi) = ctx
        .extremes
        .get(name)
        .copied()
        .unwrap_or_else(|| (s.temp.unwrap_or(0.0), s.temp.unwrap_or(0.0)));
    json!({
        "temperature": onum(s.temp),
        "measured_min_temp": num(lo),
        "measured_max_temp": num(hi),
    })
}

/// `bed_mesh`, as Klipper reports it. Kiseki holds one mesh and keeps no
/// profiles, so the mesh in hand is the profile `default` and there is
/// no other; with no mesh the object is still there and empty, as
/// Klipper's is before a `BED_MESH_CALIBRATE`.
///
/// Kiseki interpolates the probed grid itself (bilinearly, with no
/// points added between the probed ones), so `probed_matrix` and
/// `mesh_matrix` are the same grid.
fn bed_mesh(model: &Model) -> Value {
    let Some(m) = mesh_of(model) else {
        return json!({
            "profile_name": "",
            "mesh_min": [0.0, 0.0],
            "mesh_max": [0.0, 0.0],
            "probed_matrix": [[]],
            "mesh_matrix": [[]],
            "profiles": {},
        });
    };
    let rows: Value = Value::Array(
        m.z.iter()
            .map(|row| Value::Array(row.iter().map(|v| num(*v)).collect()))
            .collect(),
    );
    let params = json!({
        "min_x": num(m.min[0]),
        "max_x": num(m.max[0]),
        "min_y": num(m.min[1]),
        "max_y": num(m.max[1]),
        "x_count": m.count[0],
        "y_count": m.count[1],
        "mesh_x_pps": 0,
        "mesh_y_pps": 0,
        "algo": "direct",
        "tension": 0.2,
    });
    json!({
        "profile_name": MESH_PROFILE,
        "mesh_min": [num(m.min[0]), num(m.min[1])],
        "mesh_max": [num(m.max[0]), num(m.max[1])],
        "probed_matrix": rows.clone(),
        "mesh_matrix": rows.clone(),
        "profiles": {
            MESH_PROFILE: {"points": rows, "mesh_params": params},
        },
    })
}

/// `exclude_object`: what the job layer says about the file's labelled
/// objects. The names and the excluded set come from the `job` object
/// (live), the outlines from the `job.objects` method the shim calls
/// when a job starts ([`ViewCtx::job_objects`]).
fn exclude_object(job: Option<&JobObj>, ctx: &ViewCtx) -> Value {
    let objects: Vec<Value> = ctx
        .job_objects
        .iter()
        .map(|o| {
            json!({
                "name": o.name,
                "center": o.center.map_or(Value::Null, |c| json!([num(c[0]), num(c[1])])),
                "polygon": o.polygon.iter().map(|p| json!([num(p[0]), num(p[1])])).collect::<Vec<Value>>(),
            })
        })
        .collect();
    let excluded = job
        .and_then(|j| j.excluded_objects.clone())
        .unwrap_or_default();
    json!({
        "objects": objects,
        "excluded_objects": excluded,
        "current_object": job
            .and_then(|j| j.current_object.clone())
            .map_or(Value::Null, Value::String),
    })
}

/// `probe`: the object carries the probe's kind and name. The model also
/// publishes its offset and `z_endstop`, but not a live query, so the
/// query figures are placeholders (K-717).
fn probe(kind: &str, name: &str) -> Value {
    json!({
        "name": format!("{kind} {name}"),
        "last_query": false,
        "last_z_result": 0.0,
        "last_probe_position": [0.0, 0.0],
    })
}

/// `mcu <name>`: what Kiseki knows about one device. The firmware's own
/// version is not published, so `mcu_version` is the daemon's version,
/// which is the version the image was built from unless it is stale
/// (a placeholder, proposal section 6).
fn mcu(d: &DeviceObj, daemon_version: &str) -> Value {
    let mut stats = Map::new();
    if let Some(l) = &d.link {
        stats.insert("bytes_write".into(), json!(l.sent_bytes));
        stats.insert("bytes_read".into(), json!(l.received_bytes));
        stats.insert("send_seq".into(), json!(l.sent_messages));
        stats.insert("receive_seq".into(), json!(l.received_messages));
    }
    if let Some(ppm) = d.clock_ppm {
        stats.insert("clock_ppm".into(), num(ppm));
    }
    json!({
        "mcu_version": format!("kiseki-{daemon_version}"),
        "mcu_build_versions": "",
        "mcu_constants": {"MCU": d.board.clone()},
        "last_stats": Value::Object(stats),
    })
}

/// The `gcode` object: every command a front end may offer, with its one
/// line of help. The config's macros (the daemon's `macros.list`) and
/// the Klipper commands this shim translates itself
/// ([`crate::script`]); Kiseki's own G-code is in its guide, not here,
/// because the daemon does not publish a list of it.
pub fn gcode_commands(ctx: &ViewCtx) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, help) in crate::script::TRANSLATED {
        out.insert(name.to_string(), json!({"help": *help}));
    }
    for m in &ctx.macros {
        let help = if m.description.is_empty() {
            "a Kiseki macro".to_string()
        } else {
            m.description.clone()
        };
        out.insert(m.name.clone(), json!({"help": help}));
    }
    out
}

/// Build every Klipper object of one look.
pub fn build(model: &Model, ctx: &ViewCtx) -> Objects {
    let names = names(model);
    let th = toolhead(model);
    let job = model.job().filter(|j| j.state != "none");
    let live = job_live(job);
    let (state, state_message) = webhooks(model);
    let mut out: Objects = BTreeMap::new();
    out.insert(
        "webhooks".into(),
        json!({"state": state, "state_message": state_message}),
    );
    out.insert(
        "configfile".into(),
        crate::conf::configfile(model, &names, ctx),
    );
    out.insert("print_stats".into(), print_stats(model, ctx));
    out.insert("bed_mesh".into(), bed_mesh(model));
    out.insert("exclude_object".into(), exclude_object(job, ctx));
    out.insert("gcode".into(), json!({"commands": gcode_commands(ctx)}));
    out.insert("virtual_sdcard".into(), virtual_sdcard(model, ctx));
    out.insert("toolhead".into(), toolhead_obj(model, &names, th, ctx));
    out.insert("gcode_move".into(), gcode_move(model, th));
    out.insert("motion_report".into(), motion_report(model, th));
    out.insert(
        "pause_resume".into(),
        json!({"is_paused": matches!(job.map(|j| j.state.as_str()), Some("paused" | "pausing"))}),
    );
    out.insert(
        "idle_timeout".into(),
        json!({
            "state": if live { "Printing" } else { "Ready" },
            "printing_time": num(job.and_then(|j| j.elapsed_s).unwrap_or(0.0)),
        }),
    );
    out.insert(
        "display_status".into(),
        json!({
            // Placeholder: M117/M118 display messages are not published
            // (K-717).
            "message": Value::Null,
            "progress": num(job.and_then(|j| j.progress).unwrap_or(0.0)),
        }),
    );
    out.insert("system_stats".into(), ctx.system.clone());
    for (id, name) in &names.heaters {
        let Some(h) = heater_of(model, id) else {
            continue;
        };
        let mut fields = heater_fields(h);
        if names.extruder_of_heater(id).is_some() {
            fields.insert(
                "can_extrude".into(),
                Value::Bool(h.temp.is_some_and(|t| t >= ASSUMED_MIN_EXTRUDE_TEMP)),
            );
            // Placeholders: pressure advance is not published (K-717).
            fields.insert("pressure_advance".into(), json!(0.0));
            fields.insert("smooth_time".into(), json!(0.04));
            fields.insert("motion_queue".into(), Value::Null);
        }
        out.insert(name.clone(), Value::Object(fields));
    }
    for (id, name) in &names.fans {
        if let Some(f) = fan_of(model, id) {
            out.insert(name.clone(), fan_fields(f));
        }
    }
    for (id, name) in &names.sensors {
        if let Some(s) = sensor_of(model, id) {
            out.insert(name.clone(), sensor_fields(s, name, ctx));
        }
    }
    for (id, name) in &names.leds {
        if let Some(l) = led_of(model, id) {
            out.insert(name.clone(), led_fields(l));
        }
    }
    let daemon_version = model
        .daemon()
        .map(|d| d.version.clone())
        .unwrap_or_default();
    for (i, (id, name)) in names.devices.iter().enumerate() {
        if let Some(d) = device_of(model, id) {
            let value = mcu(d, &daemon_version);
            if i == 0 {
                out.insert("mcu".into(), value.clone());
            }
            out.insert(name.clone(), value);
        }
    }
    if let Some((id, name)) = &names.probe
        && let Some(Object::Probe(p)) = model.get(id)
    {
        out.insert("probe".into(), probe(&p.kind, name));
    }
    // One empty object per macro, as Klipper has one per `gcode_macro`
    // section: a front end lists the printer's macros from these names.
    // Klipper's carry the macro's `variable_*` values; a Kiseki macro
    // has parameters rather than variables, so there is nothing to put
    // in them.
    for m in &ctx.macros {
        out.insert(format!("gcode_macro {}", m.name), json!({}));
    }
    let heater_names: Vec<&str> = names.heaters.iter().map(|(_, n)| n.as_str()).collect();
    let sensor_names: Vec<&str> = heater_names
        .iter()
        .copied()
        .chain(names.sensors.iter().map(|(_, n)| n.as_str()))
        .collect();
    out.insert(
        "heaters".into(),
        json!({
            "available_heaters": heater_names,
            "available_sensors": sensor_names,
            "available_monitors": Vec::<String>::new(),
        }),
    );
    out
}

/// Every temperature a look holds, by Klipper sensor name: what the
/// extremes and (stage 2) the temperature store follow.
pub fn temperatures(model: &Model) -> Vec<(String, f64)> {
    let names = names(model);
    let mut out = Vec::new();
    for (id, name) in &names.heaters {
        if let Some(t) = heater_of(model, id).and_then(|h| h.temp) {
            out.push((name.clone(), t));
        }
    }
    for (id, name) in &names.sensors {
        if let Some(t) = sensor_of(model, id).and_then(|s| s.temp) {
            out.push((name.clone(), t));
        }
    }
    out
}

/// The status of a job as `print_stats` would report it (for the shim's
/// own state machine).
pub fn job_print_state(job: Option<&JobObj>, last: Option<&JobStatus>) -> &'static str {
    match job.filter(|j| j.state != "none") {
        Some(j) => print_state(&j.state),
        None => last.map_or("standby", |l| print_state(&l.state)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kiseki_api::Session;
    use kiseki_api::objects::{
        AxesBool, ConfigAxes, DaemonObj, FilesObj, KinematicsLimits, MeshObj, MotionObj, ProbeObj,
    };

    /// A printer with one of everything, shared with the `configfile`
    /// tests (`crate::conf`).
    pub(crate) fn model() -> Model {
        let heater = |temp: f64, target: f64| {
            Object::Heater(HeaterObj {
                temp: Some(temp),
                target: Some(target),
                duty: Some(0.25),
                control: Some("model".into()),
                max_target: Some(300.0),
                min_extrude_temp: Some(170.0),
                kind: None,
                c_per_code: None,
            })
        };
        let fan = |duty: f64, heater: Option<&str>, rule: Option<&str>| {
            Object::Fan(FanObj {
                duty: Some(duty),
                set_duty: Some(duty),
                heater: heater.map(String::from),
                forced: Some(false),
                rule: rule.map(String::from),
            })
        };
        let toolhead = ToolheadObj {
            id: Some("toolheads.t0".into()),
            name: Some("t0".into()),
            tool: Some(0),
            active: true,
            position: Default::default(),
            live_position: Axes3Opt {
                x: Some(10.0),
                y: Some(20.0),
                z: Some(0.5),
            },
            homed: AxesBool::from_array([true, true, true]),
            filament_diameter: Some(1.75),
            nozzle_diameter: Some(0.4),
            heater: Some("heaters.hotend".into()),
            part_fan: Some("fans.part".into()),
            extruder_steppers: Some(vec!["steppers.extruder".into()]),
            offset: Default::default(),
            firmware_retraction: false,
        };
        Model {
            seq: 1,
            generation: 1,
            objects: vec![
                (
                    "daemon".into(),
                    Object::Daemon(DaemonObj {
                        summary: Summary::Idle,
                        session: Session::Up,
                        last_error: None,
                        queue_running: None,
                        queue_pending: 0,
                        estop_latched: false,
                        instance: "i".into(),
                        version: "0.1.0".into(),
                        started_wall: None,
                        ext_hosts: Vec::new(),
                    }),
                ),
                (
                    "config".into(),
                    Object::Config(ConfigObj {
                        ok: true,
                        file: "p.kdl".into(),
                        errors: Vec::new(),
                        kind: Default::default(),
                        diagnostics: Vec::new(),
                        axes: ConfigAxes {
                            x: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(235.0),
                                homing: None,
                            },
                            y: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(235.0),
                                homing: None,
                            },
                            z: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(250.0),
                                homing: None,
                            },
                        },
                        kinematics: KinematicsLimits {
                            max_velocity: Some(300.0),
                            max_accel: Some(3000.0),
                            square_corner_velocity: Some(5.0),
                        },
                    }),
                ),
                (
                    "motion".into(),
                    Object::Motion(MotionObj {
                        velocity: Some(200.0),
                        accel: Some(2500.0),
                        square_corner_velocity: Some(5.0),
                        last_move: Default::default(),
                    }),
                ),
                ("toolhead".into(), Object::Toolhead(toolhead.clone())),
                ("toolheads.t0".into(), Object::Toolhead(toolhead)),
                (
                    "gcode_offset".into(),
                    Object::GcodeOffset(kiseki_api::objects::GcodeOffsetObj {
                        x: 0.0,
                        y: 0.0,
                        z: -0.05,
                    }),
                ),
                (
                    "factors".into(),
                    Object::Factors(kiseki_api::objects::FactorsObj {
                        speed: 150.0,
                        flow: 90.0,
                    }),
                ),
                ("heaters.hotend".into(), heater(205.0, 210.0)),
                ("heaters.bed".into(), heater(60.0, 60.0)),
                ("heaters.chamber".into(), heater(30.0, 0.0)),
                (
                    "sensors.board".into(),
                    Object::Sensor(SensorObj {
                        temp: Some(34.5),
                        fault: None,
                    }),
                ),
                ("fans.part".into(), fan(0.5, None, None)),
                (
                    "fans.hotend-fan".into(),
                    fan(1.0, Some("heaters.hotend"), None),
                ),
                ("fans.drivers".into(), fan(0.0, None, Some("with-motors"))),
                ("fans.extra".into(), fan(0.0, None, None)),
                (
                    "leds.case".into(),
                    Object::Led(LedObj {
                        kind: "led".into(),
                        brightness: Some(0.5),
                        colors: None,
                    }),
                ),
                (
                    "leds.strip".into(),
                    Object::Led(LedObj {
                        kind: "neopixel".into(),
                        brightness: None,
                        colors: Some(vec![[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]]),
                    }),
                ),
                (
                    "devices.main".into(),
                    Object::Device(DeviceObj {
                        board: "skr-mini-e3-v3".into(),
                        link_failed: None,
                        drivers_unreleased: None,
                        image_id: None,
                        clock_ppm: Some(-3.5),
                        clock_uncertainty_us: None,
                        clock_samples: None,
                        link: Some(kiseki_api::LinkCounters {
                            sent_messages: 10,
                            sent_bytes: 100,
                            received_messages: 20,
                            received_bytes: 200,
                        }),
                    }),
                ),
                (
                    "probes.eddy".into(),
                    Object::Probe(ProbeObj {
                        kind: "eddy".into(),
                        offset: Default::default(),
                        z_endstop: true,
                    }),
                ),
                (
                    "files".into(),
                    Object::Files(FilesObj {
                        dir: "/data/gcode".into(),
                        files: None,
                    }),
                ),
                ("job".into(), Object::Job(JobObj::from_status(None))),
                (
                    "mesh".into(),
                    Object::Mesh(MeshObj {
                        mesh: None,
                        age_s: 0.0,
                    }),
                ),
            ],
        }
    }

    /// The same printer with a mesh measured.
    pub(crate) fn model_with_mesh() -> Model {
        let mut m = model();
        let mesh = MeshState {
            min: [20.0, 20.0],
            max: [200.0, 200.0],
            count: [3, 2],
            z: vec![vec![0.0, 0.01, 0.02], vec![-0.01, 0.0, 0.03]],
            reference: [110.0, 110.0],
            shift: 0.0,
            fade: [1.0, 10.0],
            stats: kiseki_api::MeshStatsState {
                min: -0.01,
                max: 0.03,
                range: 0.04,
                rms_from_plane: 0.015,
                mean: 0.0,
            },
            active: true,
            text: Vec::new(),
        };
        for (id, o) in &mut m.objects {
            if id == "mesh" {
                *o = Object::Mesh(MeshObj {
                    mesh: Some(mesh.clone()),
                    age_s: 0.0,
                });
            }
        }
        m
    }

    /// [`model`] with its toolhead renamed `left` and numbered 2, its
    /// heater `melt` (not `hotend`) and its part fan `blower` (not
    /// `part`); a fan named `part` that is no toolhead's part fan and a
    /// heater named `hotend` that is no toolhead's heater stay ordinary.
    pub(crate) fn model_renamed() -> Model {
        let mut m = model();
        let rename = |id: &str| match id {
            "heaters.hotend" => "heaters.melt".to_string(),
            "fans.part" => "fans.blower".to_string(),
            "fans.extra" => "fans.part".to_string(),
            "heaters.chamber" => "heaters.hotend".to_string(),
            "toolheads.t0" => "toolheads.t2".to_string(),
            x => x.to_string(),
        };
        for (id, o) in &mut m.objects {
            *id = rename(id);
            match o {
                Object::Toolhead(t) => {
                    t.id = Some("toolheads.t2".into());
                    t.name = Some("left".into());
                    t.tool = Some(2);
                    t.heater = Some("heaters.melt".into());
                    t.part_fan = Some("fans.blower".into());
                }
                Object::Fan(f) if f.heater.is_some() => f.heater = Some("heaters.melt".into()),
                _ => {}
            }
        }
        // Toolhead 0 is in every model; with no such toolhead configured
        // it has no name and links nothing.
        m.objects.push((
            "toolheads.t0".into(),
            Object::Toolhead(ToolheadObj {
                id: Some("toolheads.t0".into()),
                name: None,
                tool: Some(0),
                active: false,
                position: Default::default(),
                live_position: Default::default(),
                homed: AxesBool::default(),
                filament_diameter: None,
                nozzle_diameter: None,
                heater: None,
                part_fan: None,
                extruder_steppers: None,
                offset: Default::default(),
                firmware_retraction: false,
            }),
        ));
        m
    }

    /// The hotend and the part fan come from the toolhead, whatever they
    /// are called: a toolhead numbered 2 alone is still `extruder` (the
    /// lowest tool number), so clients that expect one keep working.
    #[test]
    fn extruder_and_fan_come_from_the_toolhead_not_from_names() {
        let m = model_renamed();
        let n = names(&m);
        assert_eq!(n.of("heaters.melt"), Some("extruder"));
        assert_eq!(n.of("fans.blower"), Some("fan"));
        assert_eq!(n.of("heaters.hotend"), Some("heater_generic hotend"));
        assert_eq!(n.of("fans.part"), Some("fan_generic part"));
        assert_eq!(n.of("fans.hotend-fan"), Some("heater_fan hotend-fan"));
        let v = build(&m, &ViewCtx::default());
        assert_eq!(v["extruder"]["temperature"], json!(205.0));
        assert_eq!(v["extruder"]["can_extrude"], json!(true));
        assert_eq!(v["toolhead"]["extruder"], json!("extruder"));
        assert_eq!(v["fan"]["speed"], json!(0.5));
        assert!(!v.contains_key("extruder2"));
        assert!(v["heater_generic hotend"].get("can_extrude").is_none());
        let c = &v["configfile"]["settings"];
        assert_eq!(c["extruder"]["nozzle_diameter"], json!(0.4));
        assert_eq!(c["heater_fan hotend-fan"]["heater"], json!("extruder"));
    }

    /// Two toolheads (synthetic: a config with two is refused until tool
    /// changing exists): tool 0 is `extruder`, tool 1 `extruder1`, each
    /// with its own heater and diameters; `toolhead.extruder` names the
    /// active one.
    #[test]
    fn a_second_toolhead_is_extruder_n() {
        let mut m = model();
        let mut t1 = match m.get("toolheads.t0") {
            Some(Object::Toolhead(t)) => t.clone(),
            _ => unreachable!(),
        };
        t1.id = Some("toolheads.t1".into());
        t1.name = Some("right".into());
        t1.tool = Some(1);
        t1.active = false;
        t1.heater = Some("heaters.chamber".into());
        t1.part_fan = Some("fans.extra".into());
        t1.nozzle_diameter = Some(0.6);
        m.objects
            .push(("toolheads.t1".into(), Object::Toolhead(t1)));
        let n = names(&m);
        assert_eq!(n.of("heaters.hotend"), Some("extruder"));
        assert_eq!(n.of("heaters.chamber"), Some("extruder1"));
        // `fan` is the active toolhead's part fan only.
        assert_eq!(n.of("fans.extra"), Some("fan_generic extra"));
        let v = build(&m, &ViewCtx::default());
        assert_eq!(v["toolhead"]["extruder"], json!("extruder"));
        assert_eq!(v["extruder1"]["temperature"], json!(30.0));
        assert_eq!(v["extruder1"]["can_extrude"], json!(false));
        assert_eq!(
            v["configfile"]["settings"]["extruder1"]["nozzle_diameter"],
            json!(0.6)
        );
        assert_eq!(
            v["heaters"]["available_heaters"],
            json!(["extruder", "heater_bed", "extruder1"])
        );
    }

    #[test]
    fn names_follow_the_documented_rule() {
        let n = names(&model());
        assert_eq!(n.of("heaters.hotend"), Some("extruder"));
        assert_eq!(n.of("heaters.bed"), Some("heater_bed"));
        assert_eq!(n.of("heaters.chamber"), Some("heater_generic chamber"));
        assert_eq!(n.of("sensors.board"), Some("temperature_sensor board"));
        assert_eq!(n.of("fans.part"), Some("fan"));
        assert_eq!(n.of("fans.hotend-fan"), Some("heater_fan hotend-fan"));
        assert_eq!(n.of("fans.drivers"), Some("controller_fan drivers"));
        assert_eq!(n.of("fans.extra"), Some("fan_generic extra"));
        assert_eq!(n.of("leds.case"), Some("led case"));
        assert_eq!(n.of("leds.strip"), Some("neopixel strip"));
        assert_eq!(n.of("devices.main"), Some("mcu main"));
        assert_eq!(
            n.probe.as_ref().map(|(i, p)| (i.as_str(), p.as_str())),
            Some(("probes.eddy", "eddy"))
        );
    }

    /// With an eddy probe that Z does not home against listed first, the
    /// `probe` object is the probe Z homes against (`probes.z`, a switch).
    #[test]
    fn the_probe_is_the_one_z_homes_against() {
        let mut m = model();
        for (id, o) in &mut m.objects {
            if id == "probes.eddy"
                && let Object::Probe(p) = o
            {
                p.z_endstop = false;
            }
        }
        m.objects.push((
            "probes.z".into(),
            Object::Probe(ProbeObj {
                kind: "switch".into(),
                offset: Default::default(),
                z_endstop: true,
            }),
        ));
        let n = names(&m);
        assert_eq!(
            n.probe.as_ref().map(|(i, p)| (i.as_str(), p.as_str())),
            Some(("probes.z", "z"))
        );
        let v = build(&m, &ViewCtx::default());
        assert_eq!(v["probe"]["name"], json!("switch z"));
    }

    #[test]
    fn the_objects_a_front_end_needs_are_all_there() {
        let v = build(&model(), &ViewCtx::default());
        for name in [
            "webhooks",
            "configfile",
            "print_stats",
            "virtual_sdcard",
            "toolhead",
            "gcode_move",
            "motion_report",
            "extruder",
            "heater_bed",
            "heaters",
            "fan",
            "idle_timeout",
            "display_status",
            "pause_resume",
            "system_stats",
        ] {
            assert!(v.contains_key(name), "{name} is missing");
        }
        assert_eq!(v["webhooks"]["state"], json!("ready"));
        assert_eq!(v["extruder"]["temperature"], json!(205.0));
        assert_eq!(v["extruder"]["target"], json!(210.0));
        assert_eq!(v["extruder"]["power"], json!(0.25));
        assert_eq!(v["extruder"]["can_extrude"], json!(true));
        assert_eq!(v["heater_bed"]["temperature"], json!(60.0));
        assert_eq!(v["fan"]["speed"], json!(0.5), "duty 0..1 is speed 0..1");
        assert_eq!(v["fan"]["rpm"], Value::Null);
        assert_eq!(
            v["heaters"]["available_heaters"],
            json!(["extruder", "heater_bed", "heater_generic chamber"])
        );
        assert_eq!(
            v["heaters"]["available_sensors"],
            json!([
                "extruder",
                "heater_bed",
                "heater_generic chamber",
                "temperature_sensor board"
            ])
        );
        assert_eq!(v["toolhead"]["homed_axes"], json!("xyz"));
        // The factors object is percent; gcode_move wants ratios.
        assert_eq!(v["gcode_move"]["speed_factor"], json!(1.5));
        assert_eq!(v["gcode_move"]["extrude_factor"], json!(0.9));
        let mut bare = model();
        bare.objects.retain(|(id, _)| id != "factors");
        let b = build(&bare, &ViewCtx::default());
        assert_eq!(b["gcode_move"]["speed_factor"], json!(1.0));
        assert_eq!(b["gcode_move"]["extrude_factor"], json!(1.0));
        assert_eq!(
            v["toolhead"]["axis_maximum"],
            json!([235.0, 235.0, 250.0, 0.0])
        );
        assert_eq!(
            v["toolhead"]["max_velocity"],
            json!(200.0),
            "in force, not the config's"
        );
        assert_eq!(v["toolhead"]["position"], json!([10.0, 20.0, 0.5, 0.0]));
        assert_eq!(
            v["gcode_move"]["homing_origin"],
            json!([0.0, 0.0, -0.05, 0.0])
        );
        assert_eq!(
            v["gcode_move"]["gcode_position"],
            json!([10.0, 20.0, 0.55, 0.0]),
            "the live offset is removed"
        );
        // No job: standby, and the four-element positions are arrays.
        assert_eq!(v["print_stats"]["state"], json!("standby"));
        assert_eq!(v["virtual_sdcard"]["is_active"], json!(false));
        assert_eq!(
            v["configfile"]["config"]["printer"]["max_velocity"],
            json!("300.0")
        );
    }

    /// The objects stage 3 added, from the same printer.
    #[test]
    fn the_stage_three_objects_are_built_from_the_model() {
        let ctx = ViewCtx {
            macros: vec![
                kiseki_api::MacroInfo {
                    name: "START_PRINT".into(),
                    description: "warm up".into(),
                    visible: true,
                    group: None,
                    params: Vec::new(),
                    plugin: None,
                    during_job: false,
                },
                kiseki_api::MacroInfo {
                    name: "TUNE_SWEEP".into(),
                    description: "a plugin's command".into(),
                    visible: true,
                    group: None,
                    params: Vec::new(),
                    plugin: Some("tune".into()),
                    during_job: false,
                },
            ],
            ..ViewCtx::default()
        };
        let v = build(&model(), &ctx);
        for name in [
            "bed_mesh",
            "exclude_object",
            "gcode",
            "led case",
            "neopixel strip",
            "mcu",
            "mcu main",
            "probe",
            "gcode_macro START_PRINT",
        ] {
            assert!(v.contains_key(name), "{name} is missing");
        }
        // No mesh measured yet: the object is there and empty, as
        // Klipper's is.
        assert_eq!(v["bed_mesh"]["profile_name"], json!(""));
        assert_eq!(v["bed_mesh"]["profiles"], json!({}));
        assert_eq!(v["bed_mesh"]["mesh_matrix"], json!([[]]));
        // A single-colour LED reads as white at its brightness.
        assert_eq!(v["led case"]["color_data"], json!([[0.0, 0.0, 0.0, 0.5]]));
        assert_eq!(
            v["neopixel strip"]["color_data"],
            json!([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]])
        );
        assert_eq!(v["mcu"]["mcu_constants"]["MCU"], json!("skr-mini-e3-v3"));
        assert_eq!(v["mcu"]["mcu_version"], json!("kiseki-0.1.0"));
        assert_eq!(v["mcu"]["last_stats"]["bytes_read"], json!(200));
        assert_eq!(v["probe"]["name"], json!("eddy eddy"));
        assert_eq!(v["gcode_macro START_PRINT"], json!({}));
        // A plugin's command is listed as a macro (it is one for a front end).
        assert_eq!(v["gcode_macro TUNE_SWEEP"], json!({}));
        assert_eq!(
            v["gcode"]["commands"]["TUNE_SWEEP"]["help"],
            json!("a plugin's command")
        );
        assert_eq!(
            v["gcode"]["commands"]["START_PRINT"]["help"],
            json!("warm up")
        );
        assert!(
            v["gcode"]["commands"].get("PAUSE").is_some(),
            "the commands the shim translates are listed too"
        );
        // Nothing is printing: no objects, nothing excluded.
        assert_eq!(v["exclude_object"]["objects"], json!([]));
        assert_eq!(v["exclude_object"]["current_object"], Value::Null);
    }

    /// A measured mesh is reported as the one profile `default`.
    #[test]
    fn a_measured_mesh_is_the_default_profile() {
        let v = build(&model_with_mesh(), &ViewCtx::default());
        let m = &v["bed_mesh"];
        assert_eq!(m["profile_name"], json!("default"));
        assert_eq!(m["mesh_min"], json!([20.0, 20.0]));
        assert_eq!(m["mesh_max"], json!([200.0, 200.0]));
        assert_eq!(
            m["mesh_matrix"],
            json!([[0.0, 0.01, 0.02], [-0.01, 0.0, 0.03]]),
            "one row per Y, as Klipper's is"
        );
        assert_eq!(m["probed_matrix"], m["mesh_matrix"]);
        assert_eq!(m["profiles"]["default"]["mesh_params"]["x_count"], json!(3));
        assert_eq!(m["profiles"]["default"]["mesh_params"]["y_count"], json!(2));
        assert_eq!(m["profiles"]["default"]["points"], m["mesh_matrix"]);
    }

    /// The objects of the file being printed, and what is excluded.
    #[test]
    fn exclude_object_carries_the_jobs_objects() {
        let mut m = model();
        for (id, o) in &mut m.objects {
            if id == "job" {
                *o = Object::Job(JobObj {
                    state: "running".into(),
                    name: Some("a.gcode".into()),
                    current_object: Some("cube_a".into()),
                    excluded_objects: Some(vec!["cube_b".into()]),
                    object_count: Some(2),
                    ..JobObj::from_status(None)
                });
            }
        }
        let ctx = ViewCtx {
            job_objects: vec![
                ObjectState {
                    name: "cube_a".into(),
                    center: Some([10.0, 20.0]),
                    polygon: vec![[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]],
                    excluded: false,
                    current: true,
                },
                ObjectState {
                    name: "cube_b".into(),
                    center: None,
                    polygon: Vec::new(),
                    excluded: true,
                    current: false,
                },
            ],
            ..ViewCtx::default()
        };
        let v = build(&m, &ctx);
        let e = &v["exclude_object"];
        assert_eq!(e["objects"][0]["name"], json!("cube_a"));
        assert_eq!(e["objects"][0]["center"], json!([10.0, 20.0]));
        assert_eq!(
            e["objects"][0]["polygon"],
            json!([[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]])
        );
        assert_eq!(e["objects"][1]["center"], Value::Null);
        assert_eq!(e["objects"][1]["polygon"], json!([]));
        assert_eq!(e["excluded_objects"], json!(["cube_b"]));
        assert_eq!(e["current_object"], json!("cube_a"));
    }

    #[test]
    fn a_running_job_is_printing_with_the_files_path() {
        let mut m = model();
        let job = JobObj {
            state: "running".into(),
            name: Some("a.gcode".into()),
            id: Some("j1".into()),
            reason: None,
            line: Some(10),
            read_line: Some(12),
            total_lines: Some(100),
            bytes: Some(512),
            total_bytes: Some(2048),
            layer: Some(3),
            progress: Some(0.25),
            z_mm: Some(0.6),
            elapsed_s: Some(60.0),
            paused_s: Some(10.0),
            remaining_s: Some(120.0),
            waiting: None,
            current_object: None,
            excluded_objects: Some(Vec::new()),
            object_count: Some(0),
        };
        for (id, o) in &mut m.objects {
            if id == "job" {
                *o = Object::Job(job.clone());
            }
        }
        let v = build(
            &m,
            &ViewCtx {
                gcode_dir: Some("/data/gcode".into()),
                total_layer: Some(42),
                ..ViewCtx::default()
            },
        );
        assert_eq!(v["print_stats"]["state"], json!("printing"));
        assert_eq!(
            v["print_stats"]["info"]["total_layer"],
            json!(42),
            "the layer count of the file, from its slicer metadata"
        );
        assert_eq!(v["print_stats"]["filename"], json!("a.gcode"));
        assert_eq!(v["print_stats"]["total_duration"], json!(60.0));
        assert_eq!(v["print_stats"]["print_duration"], json!(50.0));
        assert_eq!(v["print_stats"]["info"]["current_layer"], json!(3));
        assert_eq!(v["virtual_sdcard"]["is_active"], json!(true));
        assert_eq!(v["virtual_sdcard"]["progress"], json!(0.25));
        assert_eq!(v["virtual_sdcard"]["file_position"], json!(512));
        assert_eq!(
            v["virtual_sdcard"]["file_path"],
            json!("/data/gcode/a.gcode")
        );
        assert_eq!(v["display_status"]["progress"], json!(0.25));
        assert_eq!(v["idle_timeout"]["state"], json!("Printing"));
        assert_eq!(v["pause_resume"]["is_paused"], json!(false));
    }

    /// A `JobStatus` as `last_job` carries it.
    fn job_status(state: &str, id: &str) -> JobStatus {
        serde_json::from_value(json!({
            "name": "a.gcode",
            "state": state,
            "id": id,
            "reason": "the host was stopped",
            "line": 10,
            "read_line": 12,
            "total_lines": 100,
            "bytes": 512,
            "total_bytes": 2048,
            "layer": 3,
            "progress": 0.5,
            "z_mm": 0.6,
            "elapsed_s": 60.0,
            "paused_s": 10.0,
            "remaining_s": 0.0,
            "waiting": Value::Null,
            "current_object": Value::Null,
            "excluded_objects": [],
            "object_count": 0,
        }))
        .expect("a job status")
    }

    /// The snapshot the history is built from carries the daemon's own
    /// job state and id beside the Klipper ones.
    #[test]
    fn the_job_snapshot_carries_the_daemons_own_state() {
        let mut m = model();
        assert_eq!(job_snapshot(&m), None, "the daemon has never had a job");
        // A job the daemon finished: `print_stats` keeps its figures,
        // and `interrupted` (which Klipper has no word for) is still
        // there for the history.
        m.objects.push((
            "last_job".into(),
            Object::JobReport(kiseki_api::objects::JobReportObj {
                status: Some(job_status("interrupted", "j7")),
                output: None,
                heaters: None,
            }),
        ));
        let snap = job_snapshot(&m).expect("the last job");
        assert_eq!(snap.filename, "a.gcode");
        assert_eq!(snap.id.as_deref(), Some("j7"));
        assert_eq!(snap.state, "error", "what a front end is shown");
        assert_eq!(snap.kiseki_state, "interrupted", "what the history uses");
        assert_eq!(snap.total_duration, 60.0);
        assert_eq!(snap.print_duration, 50.0, "time paused taken off");
        assert_eq!(snap.message.as_deref(), Some("the host was stopped"));
        let v = build(&m, &ViewCtx::default());
        assert_eq!(v["print_stats"]["state"], json!("error"));
        assert_eq!(v["print_stats"]["filename"], json!("a.gcode"));
        assert_eq!(
            v["print_stats"]["info"]["total_layer"],
            Value::Null,
            "nothing parsed that file"
        );
    }

    #[test]
    fn every_job_state_maps_to_a_klipper_one() {
        for (ours, theirs) in [
            ("none", "standby"),
            ("idle", "standby"),
            ("running", "printing"),
            ("pausing", "printing"),
            ("paused", "paused"),
            ("cancelling", "printing"),
            ("done", "complete"),
            ("cancelled", "cancelled"),
            ("failed", "error"),
            ("interrupted", "error"),
        ] {
            assert_eq!(print_state(ours), theirs, "{ours}");
        }
    }

    #[test]
    fn the_daemon_summary_becomes_a_klippy_state() {
        let mut m = model();
        let set = |m: &mut Model, s: Summary| {
            for (id, o) in &mut m.objects {
                if id == "daemon"
                    && let Object::Daemon(d) = o
                {
                    d.summary = s;
                }
            }
        };
        for (summary, state) in [
            (Summary::ConfigError, "error"),
            (Summary::NoDevice, "startup"),
            (Summary::Connecting, "startup"),
            (Summary::Idle, "ready"),
            (Summary::Printing, "ready"),
            (Summary::Paused, "ready"),
            (Summary::Faulted, "shutdown"),
            (Summary::Shutdown, "shutdown"),
        ] {
            set(&mut m, summary);
            assert_eq!(webhooks(&m).0, state, "{summary}");
        }
    }

    #[test]
    fn temperatures_carry_every_sensor() {
        let t = temperatures(&model());
        assert_eq!(
            t,
            vec![
                ("extruder".into(), 205.0),
                ("heater_bed".into(), 60.0),
                ("heater_generic chamber".into(), 30.0),
                ("temperature_sensor board".into(), 34.5),
            ]
        );
    }
}
