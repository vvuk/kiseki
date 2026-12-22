// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `configfile` object: Klipper's config sections, synthesised from
//! what the daemon publishes. Pure: a model, the Klipper names
//! ([`crate::view::Names`]) and the view's context in, one JSON object
//! out.
//!
//! Klipper's `configfile` carries two maps of the same shape:
//! `config`, every option as the user wrote it (all strings), and
//! `settings`, every option with its defaults filled in and its real
//! type. Kiseki has no Klipper config file at all, so both are built
//! from the object model and hold the same options; a front end reads
//! `settings` for the figures it bounds its controls with
//! (`extruder.max_temp`, `min_extrude_temp`, the axis limits) and
//! `config` for the *presence* of a section.
//!
//! Two rules, as in `crate::meta`:
//!
//! * **A section is only there when the printer has the thing.** No
//!   `probe` without a probe, no `neopixel` without one.
//! * **A value the daemon does not publish is left out**, unless a front
//!   end needs it to draw a control at all; those few are placeholders.

use crate::view::{Names, ViewCtx, heater_of, led_of, num, onum};
use kiseki_api::objects::{ConfigObj, Model, Object, ShaperObj};
use serde_json::{Map, Value, json};

/// The lowest heater target a front end offers (Kiseki's heaters take 0
/// to `max-target`; the daemon publishes no configured minimum).
pub const MIN_TEMP: f64 = 0.0;

/// `config` and `settings` side by side.
#[derive(Debug, Default)]
struct Sections {
    config: Map<String, Value>,
    settings: Map<String, Value>,
}

impl Sections {
    /// Add one section: the typed options go to `settings`, the same
    /// options as text to `config`.
    fn put(&mut self, section: &str, typed: Value) {
        let text = match &typed {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(_, v)| !v.is_null())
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
        // An option the daemon does not publish is absent from both maps,
        // as an option Klipper does not have is; the section stays.
        let typed = match typed {
            Value::Object(o) => {
                Value::Object(o.into_iter().filter(|(_, v)| !v.is_null()).collect())
            }
            other => other,
        };
        self.config.insert(section.to_string(), text);
        self.settings.insert(section.to_string(), typed);
    }
}

/// `x,y` as Klipper writes a pair of coordinates in a config option.
fn pair(a: f64, b: f64) -> Value {
    json!(format!("{a},{b}"))
}

/// The shaper options of one axis, when it has one.
fn shaper_axis(into: &mut Map<String, Value>, axis: char, s: &ShaperObj) {
    let a = match axis {
        'x' => &s.x,
        _ => &s.y,
    };
    let Some(kind) = a.kind.as_deref().filter(|k| *k != "none") else {
        return;
    };
    into.insert(format!("shaper_type_{axis}"), json!(kind));
    if let Some(f) = a.frequency {
        into.insert(format!("shaper_freq_{axis}"), num(f));
    }
    if let Some(d) = a.damping {
        into.insert(format!("damping_ratio_{axis}"), num(d));
    }
}

/// The `bed_mesh` section, from the mesh in hand. Without one the
/// section is left out: the daemon publishes the configured region and
/// probe counts nowhere, and inventing them would put a wrong area on a
/// front end's mesh page (K-717).
fn bed_mesh_section(model: &Model) -> Option<Value> {
    let m = crate::view::mesh_of(model)?;
    let mut o = Map::new();
    o.insert("mesh_min".into(), pair(m.min[0], m.min[1]));
    o.insert("mesh_max".into(), pair(m.max[0], m.max[1]));
    o.insert(
        "probe_count".into(),
        json!(format!("{},{}", m.count[0], m.count[1])),
    );
    // Kiseki interpolates the probed grid bilinearly inside each cell and
    // adds no points between them; `direct` with no points per segment is
    // what that is in Klipper's words.
    o.insert("algorithm".into(), json!("direct"));
    o.insert("mesh_x_pps".into(), json!(0));
    o.insert("mesh_y_pps".into(), json!(0));
    o.insert("fade_start".into(), num(m.fade[0]));
    o.insert("fade_end".into(), num(m.fade[1]));
    o.insert(
        "zero_reference_position".into(),
        pair(m.reference[0], m.reference[1]),
    );
    Some(Value::Object(o))
}

/// Build the whole `configfile` object.
pub fn configfile(model: &Model, names: &Names, ctx: &ViewCtx) -> Value {
    let cfg = model.config();
    let mut s = Sections::default();
    let axis = |pick: fn(&ConfigObj) -> Option<f64>| -> Value { onum(cfg.and_then(pick)) };
    s.put(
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
            "minimum_cruise_ratio": 0.0,
        }),
    );
    // One `mcu <name>` a device, and the first device also as plain
    // `mcu`: a front end looks for that one by name. Kiseki addresses a
    // device by its config name, not by a serial path, so `board` (its
    // board file's id) stands where Klipper has `serial`.
    for (i, (_, name)) in names.devices.iter().enumerate() {
        let board = names
            .device_boards
            .get(i)
            .cloned()
            .unwrap_or_else(|| "unknown".into());
        let section = json!({"board": board});
        if i == 0 {
            s.put("mcu", section.clone());
        }
        // `name` is already Klipper's (`mcu main`).
        s.put(name, section);
    }
    if names.devices.is_empty() {
        s.put("mcu", json!({"board": "unknown"}));
    }
    // The axes: Klipper keeps them per stepper section.
    for (axis_name, pick_min, pick_max) in [
        (
            "stepper_x",
            (|c: &ConfigObj| c.axes.x.min) as fn(&ConfigObj) -> Option<f64>,
            (|c: &ConfigObj| c.axes.x.max) as fn(&ConfigObj) -> Option<f64>,
        ),
        ("stepper_y", |c| c.axes.y.min, |c| c.axes.y.max),
        ("stepper_z", |c| c.axes.z.min, |c| c.axes.z.max),
    ] {
        s.put(
            axis_name,
            json!({
                "position_min": axis(pick_min),
                "position_max": axis(pick_max),
            }),
        );
    }
    for (id, name) in &names.heaters {
        let Some(h) = heater_of(model, id) else {
            continue;
        };
        let mut o = Map::new();
        // Placeholder: the daemon publishes no configured minimum; a
        // Kiseki heater takes 0 (off) to its `max-target`.
        o.insert("min_temp".into(), num(MIN_TEMP));
        o.insert("max_temp".into(), onum(h.max_target));
        if let Some(e) = names.extruder_of_heater(id) {
            // The toolhead's own diameters; the active one's from the
            // context, else the usual ones.
            let th = match model.get(&e.toolhead) {
                Some(Object::Toolhead(t)) => Some(t),
                _ => None,
            };
            o.insert(
                "nozzle_diameter".into(),
                onum(
                    th.and_then(|t| t.nozzle_diameter)
                        .or(ctx.nozzle_diameter)
                        .or(Some(0.4)),
                ),
            );
            o.insert(
                "filament_diameter".into(),
                onum(
                    th.and_then(|t| t.filament_diameter)
                        .or(ctx.filament_diameter)
                        .or(Some(1.75)),
                ),
            );
            // Placeholder: the configured `min-extrude-temp` is not
            // published (the same value `can_extrude` assumes).
            o.insert(
                "min_extrude_temp".into(),
                num(crate::view::ASSUMED_MIN_EXTRUDE_TEMP),
            );
        }
        s.put(name, Value::Object(o));
    }
    for (_, name) in &names.sensors {
        // Nothing of a temperature sensor's config is published; the
        // section's presence is what a front end reads.
        s.put(name, json!({}));
    }
    for (id, name) in &names.fans {
        let heater = match model.get(id) {
            Some(Object::Fan(f)) => f.heater.as_deref().and_then(|h| names.of(h)),
            _ => None,
        };
        match heater {
            Some(h) => s.put(name, json!({"heater": h})),
            None => s.put(name, json!({})),
        }
    }
    for (id, name) in &names.leds {
        match led_of(model, id).and_then(|l| l.colors.as_ref()) {
            Some(colors) => s.put(name, json!({"chain_count": colors.len()})),
            None => s.put(name, json!({})),
        }
    }
    if names.probe.is_some() {
        // Placeholder: the probe's Z offset is not published (K-717); a
        // front end shows `z_offset` beside the live G-code offset.
        s.put("probe", json!({"z_offset": 0.0}));
    }
    if let Some(section) = bed_mesh_section(model) {
        s.put("bed_mesh", section);
    }
    if let Some(shaper) = crate::view::shaper_of(model) {
        let mut o = Map::new();
        shaper_axis(&mut o, 'x', shaper);
        shaper_axis(&mut o, 'y', shaper);
        if !o.is_empty() {
            s.put("input_shaper", Value::Object(o));
        }
    }
    s.put(
        "virtual_sdcard",
        json!({"path": ctx.gcode_dir.clone().unwrap_or_default()}),
    );
    s.put("pause_resume", json!({}));
    s.put("display_status", json!({}));
    s.put("exclude_object", json!({}));
    s.put("gcode_arcs", json!({}));
    s.put("force_move", json!({"enable_force_move": true}));
    for m in &ctx.macros {
        s.put(
            &format!("gcode_macro {}", m.name),
            json!({
                "description": m.description,
                // The body is the config's, which the daemon does not
                // publish; a front end only shows it in a config editor,
                // which this shim has not got.
                "gcode": "",
            }),
        );
    }
    json!({
        "config": s.config,
        "settings": s.settings,
        // Kiseki has no `SAVE_CONFIG`: nothing is ever pending.
        "save_config_pending": false,
        "save_config_pending_items": {},
        "warnings": cfg.map(|c| c.errors.clone()).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::names;

    /// Every section of a printer with one of everything, and the
    /// figures a front end bounds its controls with.
    #[test]
    fn the_sections_follow_what_the_printer_has() {
        let model = crate::view::tests::model();
        let ctx = ViewCtx {
            gcode_dir: Some("/data/gcode".into()),
            nozzle_diameter: Some(0.4),
            filament_diameter: Some(1.75),
            macros: vec![
                kiseki_api::MacroInfo {
                    name: "START_PRINT".into(),
                    description: "warm up and home".into(),
                    visible: true,
                    group: None,
                    params: Vec::new(),
                    plugin: None,
                    during_job: false,
                },
                kiseki_api::MacroInfo {
                    name: "TUNE_SWEEP".into(),
                    description: String::new(),
                    visible: true,
                    group: None,
                    params: Vec::new(),
                    plugin: Some("tune".into()),
                    during_job: false,
                },
            ],
            ..ViewCtx::default()
        };
        let n = names(&model);
        let c = configfile(&model, &n, &ctx);
        let settings = &c["settings"];
        let config = &c["config"];
        for section in [
            "printer",
            "mcu",
            "mcu main",
            "stepper_x",
            "stepper_y",
            "stepper_z",
            "extruder",
            "heater_bed",
            "heater_generic chamber",
            "temperature_sensor board",
            "fan",
            "heater_fan hotend-fan",
            "controller_fan drivers",
            "fan_generic extra",
            "neopixel strip",
            "led case",
            "probe",
            "virtual_sdcard",
            "pause_resume",
            "display_status",
            "exclude_object",
            "force_move",
            "gcode_macro START_PRINT",
            "gcode_macro TUNE_SWEEP",
        ] {
            assert!(settings.get(section).is_some(), "{section} is missing");
            assert!(config.get(section).is_some(), "{section} is missing");
        }
        assert_eq!(settings["extruder"]["max_temp"], json!(300.0));
        assert_eq!(settings["extruder"]["min_temp"], json!(0.0));
        assert_eq!(settings["extruder"]["nozzle_diameter"], json!(0.4));
        assert_eq!(settings["extruder"]["filament_diameter"], json!(1.75));
        assert_eq!(settings["extruder"]["min_extrude_temp"], json!(170.0));
        assert_eq!(settings["heater_bed"]["max_temp"], json!(300.0));
        assert_eq!(settings["stepper_x"]["position_max"], json!(235.0));
        assert_eq!(settings["stepper_z"]["position_max"], json!(250.0));
        assert_eq!(settings["printer"]["max_velocity"], json!(300.0));
        assert_eq!(
            settings["heater_fan hotend-fan"]["heater"],
            json!("extruder"),
            "the fan's heater link, by its Klipper name"
        );
        assert_eq!(settings["neopixel strip"]["chain_count"], json!(2));
        assert_eq!(settings["mcu main"]["board"], json!("skr-mini-e3-v3"));
        assert_eq!(settings["virtual_sdcard"]["path"], json!("/data/gcode"));
        assert_eq!(
            settings["gcode_macro START_PRINT"]["description"],
            json!("warm up and home")
        );
        // `config` is the same options as text, as Klipper's is.
        assert_eq!(config["extruder"]["max_temp"], json!("300.0"));
        assert_eq!(config["printer"]["kinematics"], json!("cartesian"));
        assert_eq!(c["save_config_pending"], json!(false));
        // No mesh has been measured, so no `bed_mesh` section invents one.
        assert!(settings.get("bed_mesh").is_none());
    }

    /// An option the daemon does not publish is left out of both maps,
    /// not reported as `null` or as the string `"null"`.
    #[test]
    fn an_unpublished_option_is_left_out_not_null() {
        fn no_nulls(v: &Value, at: &str) {
            match v {
                Value::Null => panic!("null at {at}"),
                Value::String(s) => assert_ne!(s, "null", "\"null\" at {at}"),
                Value::Object(o) => o
                    .iter()
                    .for_each(|(k, v)| no_nulls(v, &format!("{at}/{k}"))),
                Value::Array(a) => a.iter().for_each(|v| no_nulls(v, at)),
                _ => {}
            }
        }
        let mut model = crate::view::tests::model();
        for (_, obj) in &mut model.objects {
            if let Object::Config(c) = obj {
                c.kinematics.max_velocity = None;
                c.kinematics.max_accel = None;
                c.kinematics.square_corner_velocity = None;
                for a in [&mut c.axes.x, &mut c.axes.y, &mut c.axes.z] {
                    a.min = None;
                    a.max = None;
                }
            }
        }
        let n = names(&model);
        let c = configfile(&model, &n, &ViewCtx::default());
        no_nulls(&c["config"], "config");
        no_nulls(&c["settings"], "settings");
        assert!(c["config"]["printer"].get("max_velocity").is_none());
        assert!(c["settings"]["printer"].get("max_velocity").is_none());
        assert!(c["settings"]["printer"].is_object(), "the section stays");
        assert!(c["settings"]["stepper_x"].get("position_max").is_none());
        assert!(c["settings"]["stepper_x"].get("position_endstop").is_none());
    }

    /// A printer without a probe, LEDs or a shaper gets no sections for
    /// them.
    #[test]
    fn nothing_is_invented_for_hardware_the_printer_lacks() {
        let mut model = crate::view::tests::model();
        model
            .objects
            .retain(|(id, _)| !id.starts_with("probes.") && !id.starts_with("leds."));
        let n = names(&model);
        let c = configfile(&model, &n, &ViewCtx::default());
        assert!(c["settings"].get("probe").is_none());
        assert!(c["settings"].get("neopixel strip").is_none());
        assert!(
            c["settings"].get("input_shaper").is_none(),
            "no shaper is in force"
        );
    }

    /// With a mesh in hand the section carries its real region.
    #[test]
    fn a_measured_mesh_gives_the_bed_mesh_section() {
        let model = crate::view::tests::model_with_mesh();
        let n = names(&model);
        let c = configfile(&model, &n, &ViewCtx::default());
        let m = &c["settings"]["bed_mesh"];
        assert_eq!(m["mesh_min"], json!("20,20"));
        assert_eq!(m["mesh_max"], json!("200,200"));
        assert_eq!(m["probe_count"], json!("3,2"));
        assert_eq!(m["algorithm"], json!("direct"));
        assert_eq!(m["fade_end"], json!(10.0));
    }

    /// An input shaper in force is reported with Klipper's option names.
    #[test]
    fn a_shaper_in_force_is_reported_per_axis() {
        let mut model = crate::view::tests::model();
        model.objects.push((
            "shaper".into(),
            Object::Shaper(ShaperObj {
                x: kiseki_api::objects::ShaperAxis {
                    kind: Some("mzv".into()),
                    frequency: Some(48.5),
                    damping: Some(0.1),
                },
                y: kiseki_api::objects::ShaperAxis {
                    kind: Some("none".into()),
                    frequency: None,
                    damping: None,
                },
            }),
        ));
        let n = names(&model);
        let c = configfile(&model, &n, &ViewCtx::default());
        let o = &c["settings"]["input_shaper"];
        assert_eq!(o["shaper_type_x"], json!("mzv"));
        assert_eq!(o["shaper_freq_x"], json!(48.5));
        assert_eq!(o["damping_ratio_x"], json!(0.1));
        assert!(o.get("shaper_type_y").is_none(), "that axis has none");
    }
}
