// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate screen's fixtures, in the daemon's own wire shapes
//! (`mesh`, `shaper`, `calibration.eddy`, `resonance.last`): included by
//! the tests that draw it (`#[path]`, not a test of its own).
#![allow(dead_code, clippy::unwrap_used)]

use kiseki_api::{EddyState, MeshState, ResonanceLastResult, StateDoc};
use serde_json::json;

/// A 5 x 5 mesh, as the daemon's `mesh` object serves it.
pub fn mesh() -> MeshState {
    serde_json::from_value(json!({
        "min": [20.0, 20.0], "max": [215.0, 215.0], "count": [5, 5],
        "z": [
            [-0.11, -0.07, -0.04, -0.02, 0.01],
            [-0.08, -0.04, -0.01, 0.02, 0.04],
            [-0.05, -0.02, 0.0, 0.03, 0.06],
            [-0.03, 0.0, 0.02, 0.05, 0.09],
            [-0.01, 0.02, 0.05, 0.08, 0.12]
        ],
        "reference": [117.5, 117.5], "shift": 0.0, "fade": [1.0, 10.0],
        "stats": {"min": -0.11, "max": 0.12, "range": 0.23, "rms_from_plane": 0.012, "mean": 0.006},
        "active": true, "text": []
    }))
    .unwrap()
}

/// The shaper in force.
pub fn shaper() -> kiseki_api::objects::ShaperObj {
    serde_json::from_value(json!({
        "x": {"type": "mzv", "frequency": 52.4, "damping": 0.1},
        "y": {"type": "none", "frequency": null, "damping": null}
    }))
    .unwrap()
}

fn result(axis: &str, t_s: f64, f: f64) -> serde_json::Value {
    json!({
        "axis": axis, "t_s": t_s,
        "check": {"axis": axis, "accel": "adxl", "device": "toolhead", "sample_rate": 1600,
                  "band": [5.0, 133.0], "max_accel": 6000.0, "peak_velocity": 80.0,
                  "travel": [-4.0, 4.0], "start": 150.0, "duration_s": 61.0,
                  "segment_rate": 1000.0, "segment_capacity": 64.0, "min_lobe_usteps": 12.0,
                  "stream_s": 70},
        "modes": [{"frequency": f, "damping": 0.08, "peak_gain": 9.0,
                   "damping_unresolved": false, "poorly_resolved": false}],
        "candidates": [
            {"shaper": "zv", "frequency": f, "damping": 0.08, "remaining": 0.08, "worst": 0.2,
             "passes": false, "length_ms": 9.5, "corner_cut_mm": 0.01,
             "config_line": format!("input-shaper \"zv\" frequency={f} damping=0.08")},
            {"shaper": "mzv", "frequency": f, "damping": 0.08, "remaining": 0.03, "worst": 0.07,
             "passes": true, "length_ms": 14.3, "corner_cut_mm": 0.02,
             "config_line": format!("input-shaper \"mzv\" frequency={f} damping=0.08")}
        ],
        "suggested": 1, "flagged": false, "unresolved": false, "tolerance": 0.1,
        "config_text": format!("input-shaper \"mzv\" frequency={f} damping=0.08"),
        "direction": [1.0, 0.0, 0.0], "gain": 1.0, "scale": 1.0, "samples": 97000,
        "lost": 0, "overflows": 0, "alignment_ms": 0.2,
        "plot": {"frequency": [], "gain": [], "coherence": [], "used": [], "shaped": []},
        "output": []
    })
}

/// `resonance.last` with an X result and a Y failure.
pub fn resonance() -> ResonanceLastResult {
    serde_json::from_value(json!({
        "x": {"result": result("x", 100.0, 52.4), "error": null, "cleared": false},
        "y": {"result": null, "error": "no accelerometer measures", "cleared": false}
    }))
    .unwrap()
}

/// `resonance.last` with both axes measured; `t_s` names the run.
pub fn resonance_both(t_s: f64) -> ResonanceLastResult {
    resonance_x(t_s, 52.4)
}

/// `resonance.last` with X measured at `fx` Hz (its suggestion MZV) and
/// Y at 41 Hz; `t_s` names the run.
pub fn resonance_x(t_s: f64, fx: f64) -> ResonanceLastResult {
    serde_json::from_value(json!({
        "x": {"result": result("x", t_s, fx), "error": null, "cleared": false},
        "y": {"result": result("y", t_s, 41.0), "error": null, "cleared": false}
    }))
    .unwrap()
}

/// Progress events as the daemon sends them (its message is
/// `{op}: {line}`, and the line of a mesh or Z levelling names the
/// operation again), copied from end-to-end runs.
pub const MESH_POINT: &str =
    "bed-mesh: bed-mesh: point 7/25 X166.2 Y68.8: z=-0.0012 (samples spread 0.0001)";
/// A Z levelling round.
pub const ZTILT_ROUND: &str = "z-tilt: z-tilt: round 1 corrections: z-front-left +0.2788 mm, \
     z-rear +0.2500 mm, z-front-right -0.5287 mm";
/// A resonance measurement's step.
pub const RESONANCE_STEP: &str = "resonance: X: 50 Hz";

/// The output of a whole Z levelling run (`gcode.run`'s `output`: the
/// report is one element of several lines), from an end-to-end run.
pub fn ztilt_output() -> Vec<String> {
    vec![
        "z-tilt: probe pass 0 (switch probe): X10.0 Y40.0 z=0.2198, X150.0 Y240.0 z=0.1400, \
         X290.0 Y40.0 z=-0.3402 -> spread 0.5600 mm\n\
         z-tilt: round 1 corrections: z-front-left +0.2788 mm, z-rear +0.2500 mm, \
         z-front-right -0.5287 mm\n\
         z-tilt: probe pass 1 (switch probe): X10.0 Y40.0 z=-0.0068, X150.0 Y240.0 z=-0.0071, \
         X290.0 Y40.0 z=-0.0072 -> spread 0.0004 mm\n\
         z-tilt: done after 1 round(s), spread 0.0004 mm; total z-front-left +0.2788 mm, \
         z-rear +0.2500 mm, z-front-right -0.5287 mm; Z homed again\n"
            .into(),
    ]
}

/// The `eddy` object with `session` (`None`, `"open"`, `"sweeping"`)
/// and a last accept `ok` or not.
pub fn eddy(session: Option<&str>, last: Option<bool>) -> EddyState {
    serde_json::from_value(json!({
        "name": "eddy", "problem": null,
        "calibrated": if last == Some(true) {
            json!({"points": 41, "range_mm": [0.0, 4.0], "freq_hz": [3.1e6, 3.4e6],
                   "rms_mm": 0.004, "max_residual_mm": 0.01})
        } else { json!(null) },
        "uncalibrated": if last == Some(true) { json!(null) } else { json!("never calibrated") },
        "session": session.map(|s| json!({"id": 4242, "started_by": 1, "step": s})),
        "last_reading": null, "last_reading_t_s": null,
        "sweep": if session == Some("sweeping") {
            json!({"index": 12, "total": 41, "z": 2.8})
        } else { json!(null) },
        "last_result": last.map(|ok| json!({"ok": ok,
            "message": if ok { "41 points, 0.004 mm rms" } else { "the sweep saw no change" },
            "calibration": null})),
        "closed": null
    }))
    .unwrap()
}

/// The `eddy` object of a probe with a `tap` block: calibrated, Z homed by
/// tap, a correction in force, the sensitivity measured.
pub fn tapped() -> EddyState {
    let mut e = eddy(None, Some(true));
    e.correction = Some(kiseki_api::EddyCorrection {
        at_mm: 2.0,
        offset_mm: -0.084,
        scale: 1.031,
    });
    e.tap = serde_json::from_value(json!({
        "sensitivity_hz": 800.0, "adjust_mm": -0.02,
        "homed": {"x": 75.0, "y": 75.0, "z": 0.012, "spread": 0.006,
                  "samples": 3, "taps": 4, "pressed": 0.11},
        "measured": {"lowest_hz": 390.0, "highest_hz": 980.0, "recommended_hz": 730.0,
                     "press_mm": 0.041, "press_max_mm": 0.058, "touches": 6, "above_bed": 9}}))
    .unwrap();
    e
}

/// `doc` homed on the axes given, with the eddy object given.
pub fn with(mut doc: StateDoc, homed: [bool; 3], e: Option<EddyState>) -> StateDoc {
    if let Some(m) = &mut doc.machine {
        m.homed = homed;
        m.position = [Some(117.5), Some(117.5), Some(5.0)];
    }
    doc.eddy = e;
    doc
}

/// Every question of the Calibrate screen (`Ask.key`).
pub const KEYS: [&str; 22] = [
    "mesh",
    "clear-mesh",
    "level",
    "shaper-x",
    "shaper-y",
    "apply-x",
    "apply-y",
    "fit",
    "gains",
    "home-all",
    "home-xy",
    "home-z",
    "cell-delay",
    "lift-z",
    "eddy-home",
    "eddy-start",
    "eddy-accept",
    "eddy-home-z",
    "tap-home",
    "tap-offset",
    "tap-measure",
    "tap-apply",
];

/// Calibrate's page where `key` is asked (0 otherwise).
pub fn page_of(key: &str) -> i32 {
    match key {
        "level" => 1,
        k if k.starts_with("eddy-") || k.starts_with("tap-") => 2,
        k if k.starts_with("shaper-") || k.starts_with("apply-") => 3,
        "home-xy" => 3,
        "fit" | "gains" => 4,
        "home-all" | "home-z" | "cell-delay" | "lift-z" => 5,
        _ => 0,
    }
}

/// The state where Calibrate's `key` is asked, from the idle fixture:
/// homed, with the eddy session at the step that asks it.
pub fn doc_for(key: &str, idle: StateDoc) -> StateDoc {
    match key {
        "home-all" | "home-xy" => with(idle, [false; 3], None),
        "home-z" | "lift-z" => with(idle, [true, true, false], None),
        "eddy-home" => with(idle, [false; 3], Some(eddy(None, None))),
        "eddy-start" => with(idle, [true, true, false], Some(eddy(None, None))),
        "eddy-accept" => with(idle, [true, true, false], Some(eddy(Some("open"), None))),
        "eddy-home-z" => with(idle, [true, true, false], Some(eddy(None, Some(true)))),
        k if k.starts_with("tap-") => with(idle, [true; 3], Some(tapped())),
        _ => with(idle, [true; 3], Some(eddy(None, None))),
    }
}

/// One tap towards the step where `key` is asked (its page, the axis,
/// the heaters' step); `true`: one was made, so the new step waits
/// 500 ms before the next.
pub fn toward(app: &kiseki_gui::ui::App, key: &str) -> bool {
    use slint::ComponentHandle as _;
    let c = app.global::<kiseki_gui::ui::Calib>();
    let page = page_of(key);
    if c.get_page() != page {
        c.set_page(page);
        c.invoke_opened();
        return true;
    }
    let axis = i32::from(key.ends_with("-y"));
    if page == 3 && key != "home-xy" && c.get_axis() != axis {
        c.invoke_choose_axis(axis);
        return true;
    }
    if key.starts_with("tap-") {
        let head = c.get_head();
        if c.get_tap() && (c.get_key() == key || c.get_b_key() == key) {
            return false;
        }
        let back = head == "Tap: sensitivity" || (c.get_tap() && key == "tap-home");
        c.invoke_go(i32::from(!back));
        return true;
    }
    let step = match key {
        "fit" => 2,
        "gains" => 4,
        _ => return false,
    };
    match c.get_heat_step() {
        s if s == step => return false,
        1 => c.invoke_go(i32::from(step == 2)),
        _ => c.invoke_go(0),
    }
    true
}

/// `heater.last`: the hotend calibrated by PID, its standard gains saved
/// and in force.
pub fn heaters_pid() -> kiseki_api::HeaterLastResult {
    serde_json::from_value(json!({"heaters": [{
        "heater": "hotend", "error": null, "gains": "standard", "cleared": false,
        "result": {"heater": "hotend", "seconds": 134.0,
            "pid": {"gains": {"kp": 0.1673, "ki": 0.006861, "kd": 0.294},
                    "ziegler_nichols": {"kp": 0.2208, "ki": 0.039847, "kd": 0.306},
                    "period": 11.1, "swing": 3.5},
            "config_text": "control \"pid\" { kp 0.1673; ki 0.006861; kd 0.294; }",
            "saved": "/etc/kiseki/printer.saved-data.kdl", "output": []}
    }]}))
    .unwrap()
}

/// `heater.last`: the hotend's fitted model, saved or not.
pub fn heaters_model(saved: bool) -> kiseki_api::HeaterLastResult {
    let mut v = json!({"heaters": [{
        "heater": "hotend", "error": null, "gains": null, "cleared": false,
        "result": {"heater": "hotend", "seconds": 300.0, "rms": 0.042, "samples": 1200,
            "model": {"gain": 412.3, "time_constant": 143.2, "dead_time": 2.4,
                      "fan_loss": 0.0, "ambient": 22.0},
            "config_text": "control \"model\" { gain 412.3; time-constant 143.2; dead-time 2.4; fan-loss 0; }",
            "output": []}
    }]});
    let r = &mut v["heaters"][0]["result"];
    if saved {
        r["saved"] = json!("/etc/kiseki/printer.saved-data.kdl");
    } else {
        r["not_saved"] = json!("printer.saved-data.kdl cannot be written: no space left on device");
    }
    serde_json::from_value(v).unwrap()
}

/// `LOAD_CELL_READ`'s output (`gcode.run`: one element of several
/// lines), its mean `mean`.
pub fn cell_read(mean: f64) -> Vec<String> {
    vec![format!(
        "load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 0 failed, 0 dropped\n\
         interval of good readings: mean 12.501 ms, 80.0 readings/s, min 12.002 ms, max 13.001 ms\n\
         raw: mean {mean:.1}, std dev 177.9, min -200300, max -199706, spread 594 counts\n\
         drift: +12.4 counts/min\n\
         failed: no-data-ready 0, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0"
    )]
}

/// `LOAD_CELL_CALIBRATE_DELAY`'s output.
pub fn cell_delay() -> Vec<String> {
    vec![
        "load cell `nozzle` sample delay:\n\
         at 1 mm/s: 5 touches, mean contact Z 0.0200, spread 0.0006 mm\n\
         at 2 mm/s: 5 touches, mean contact Z 0.0011, spread 0.0013 mm\n\
         delay error +18.90 +- 0.29 ms (+1.51 conversion periods): sample-delay 6.25 ms -> \
         25.15 ms, saved to printer.saved-data.kdl and in force\n\
         Z is no longer homed: its reference was set with the old delay; home Z again"
            .into(),
    ]
}

/// A `LOAD_CELL_READ` in which every reading failed.
pub fn cell_dead() -> Vec<String> {
    vec![
        "load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, 800 failed, 0 dropped\n\
         no good reading\n\
         failed: no-data-ready 800, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0"
            .into(),
    ]
}

/// What the session says as `key`'s question is set up: the lift is asked
/// only after a refusal.
pub fn bed(key: &str) -> kiseki_gui::msg::SessionUi {
    if key == "lift-z" {
        kiseki_gui::msg::SessionUi::NozzleOnBed
    } else {
        kiseki_gui::msg::SessionUi::OffBed
    }
}
