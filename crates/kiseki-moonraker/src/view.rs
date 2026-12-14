// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Klipper-shaped printer objects, built from the daemon's object
//! model. Pure: a [`kiseki_api::objects::Model`] and a little context in,
//! a map of Klipper objects out. No I/O, no state of its own.
//!
//! The mapping and every placeholder are tabled in
//! `docs/moonraker-shim-proposal.md` (sections 5 and 6). In short:
//!
//! | Kiseki | Klipper |
//! |---|---|
//! | the toolhead's heater (`toolhead.heater`) | `extruder` |
//! | `heaters.bed` | `heater_bed` |
//! | any other heater | `heater_generic <name>` |
//! | `sensors.<name>` | `temperature_sensor <name>` |
//! | the toolhead's part fan (`toolhead.part_fan`) | `fan` |
//! | a fan with a heater link or the `cool` rule | `heater_fan <name>` |
//! | a fan with the `with-motors` rule | `controller_fan <name>` |
//! | any other fan | `fan_generic <name>` |
//!
//! Units are the same in both (fan duty and heater duty are 0..1, as
//! Klipper's `speed` and `power`); positions are four-element
//! `[X, Y, Z, E]` arrays.

use kiseki_api::objects::{
    Axes3Opt, ConfigObj, FanObj, HeaterObj, JobObj, Model, Object, SensorObj, ToolheadObj,
};
use kiseki_api::{JobStatus, Summary};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The extrusion minimum this shim assumes for `extruder.can_extrude`,
/// °C: the daemon does not publish the configured one
/// (`kiseki_config::MIN_EXTRUDE_TEMP_DEFAULT` is the same value).
pub const ASSUMED_MIN_EXTRUDE_TEMP: f64 = 170.0;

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
}

/// A finite number, else `null` (JSON has no NaN).
fn num(v: f64) -> Value {
    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)
}

/// An optional number.
fn onum(v: Option<f64>) -> Value {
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
}

impl Names {
    /// The Klipper name of an object id, if it has one.
    pub fn of(&self, id: &str) -> Option<&str> {
        self.heaters
            .iter()
            .chain(&self.sensors)
            .chain(&self.fans)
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
    let hot = th.and_then(|t| t.heater.clone());
    let part = th.and_then(|t| t.part_fan.clone());
    let mut n = Names::default();
    for (id, o) in &model.objects {
        match o {
            Object::Heater(_) => {
                let name = if Some(id.as_str()) == hot.as_deref() {
                    "extruder".to_string()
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
            _ => {}
        }
    }
    n
}

/// The active toolhead view.
fn toolhead(model: &Model) -> Option<&ToolheadObj> {
    match model.get(kiseki_api::objects::TOOLHEAD_VIEW) {
        Some(Object::Toolhead(t)) => Some(t),
        _ => None,
    }
}

fn heater_of<'a>(model: &'a Model, id: &str) -> Option<&'a HeaterObj> {
    match model.get(id) {
        Some(Object::Heater(h)) => Some(h),
        _ => None,
    }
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
fn toolhead_obj(model: &Model, th: Option<&ToolheadObj>, ctx: &ViewCtx) -> Value {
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
        "extruder": if th.and_then(|t| t.heater.as_ref()).is_some() { "extruder" } else { "" },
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
    json!({
        // Placeholders: no speed or extrusion factor in the object model,
        // and the modal G90/G91 state is not published (K-717).
        "speed_factor": 1.0,
        "speed": 0.0,
        "extrude_factor": 1.0,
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

/// A minimal `configfile`: the sections the objects above imply, so that a
/// front end that reads `config`/`settings` finds them consistent. The
/// full synthesis from the printer config is stage 3.
fn configfile(model: &Model, names: &Names) -> Value {
    let cfg = model.config();
    let mut config = Map::new();
    let mut settings = Map::new();
    let mut put = |section: &str, typed: Value| {
        let text = match &typed {
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| {
                        let s = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        (k.clone(), Value::String(s))
                    })
                    .collect(),
            ),
            _ => json!({}),
        };
        config.insert(section.to_string(), text);
        settings.insert(section.to_string(), typed);
    };
    put(
        "printer",
        json!({
            // Placeholder (proposal section 6, K-717): the daemon's
            // object model does not say which kinematics the config
            // chose, so a CoreXY or delta reads `cartesian` here. A
            // front end uses it for its move panel only.
            "kinematics": "cartesian",
            "max_velocity": onum(cfg.and_then(|c| c.kinematics.max_velocity)),
            "max_accel": onum(cfg.and_then(|c| c.kinematics.max_accel)),
            "square_corner_velocity": onum(cfg.and_then(|c| c.kinematics.square_corner_velocity)),
        }),
    );
    put("mcu", json!({"serial": "kiseki"}));
    put("pause_resume", json!({}));
    put("display_status", json!({}));
    put(
        "virtual_sdcard",
        json!({"path": model.objects.iter().find_map(|(_, o)| match o {
            Object::Files(f) => Some(f.dir.clone()),
            _ => None,
        }).unwrap_or_default()}),
    );
    for (_, name) in names.heaters.iter().chain(&names.sensors) {
        put(name, json!({}));
    }
    for (_, name) in &names.fans {
        put(name, json!({}));
    }
    json!({
        "config": config,
        "settings": settings,
        "save_config_pending": false,
        "save_config_pending_items": {},
        "warnings": cfg.map(|c| c.errors.clone()).unwrap_or_default(),
    })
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
    out.insert("configfile".into(), configfile(model, &names));
    out.insert("print_stats".into(), print_stats(model, ctx));
    out.insert("virtual_sdcard".into(), virtual_sdcard(model, ctx));
    out.insert("toolhead".into(), toolhead_obj(model, th, ctx));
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
        if name == "extruder" {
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
mod tests {
    use super::*;
    use kiseki_api::Session;
    use kiseki_api::objects::{
        AxesBool, ConfigAxes, DaemonObj, FilesObj, KinematicsLimits, MotionObj,
    };

    fn model() -> Model {
        let heater = |temp: f64, target: f64| {
            Object::Heater(HeaterObj {
                temp: Some(temp),
                target: Some(target),
                duty: Some(0.25),
                control: Some("model".into()),
                max_target: Some(300.0),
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
            name: None,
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
            offset: Default::default(),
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
                    }),
                ),
                (
                    "config".into(),
                    Object::Config(ConfigObj {
                        ok: true,
                        file: "p.kdl".into(),
                        errors: Vec::new(),
                        axes: ConfigAxes {
                            x: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(235.0),
                            },
                            y: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(235.0),
                            },
                            z: kiseki_api::objects::AxisRange {
                                min: Some(0.0),
                                max: Some(250.0),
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
                    "files".into(),
                    Object::Files(FilesObj {
                        dir: "/data/gcode".into(),
                        files: None,
                    }),
                ),
                ("job".into(), Object::Job(JobObj::from_status(None))),
            ],
        }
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
        assert_eq!(v["configfile"]["settings"]["heater_bed"], json!({}));
        assert_eq!(
            v["configfile"]["config"]["printer"]["max_velocity"],
            json!("300.0")
        );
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
