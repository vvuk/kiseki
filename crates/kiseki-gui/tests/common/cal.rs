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
pub const KEYS: [&str; 13] = [
    "mesh",
    "clear-mesh",
    "level",
    "shaper-x",
    "shaper-y",
    "apply-x",
    "apply-y",
    "fit-hotend",
    "fit-bed",
    "eddy-home",
    "eddy-start",
    "eddy-accept",
    "eddy-home-z",
];

/// Calibrate's page where `key` is asked (0 otherwise).
pub fn page_of(key: &str) -> i32 {
    match key {
        "level" => 1,
        k if k.starts_with("eddy-") => 2,
        k if k.starts_with("shaper-") || k.starts_with("apply-") => 3,
        k if k.starts_with("fit-") => 4,
        _ => 0,
    }
}

/// The state where Calibrate's `key` is asked, from the idle fixture:
/// homed, with the eddy session at the step that asks it.
pub fn doc_for(key: &str, idle: StateDoc) -> StateDoc {
    match key {
        "eddy-home" => with(idle, [false; 3], Some(eddy(None, None))),
        "eddy-start" => with(idle, [true, true, false], Some(eddy(None, None))),
        "eddy-accept" => with(idle, [true, true, false], Some(eddy(Some("open"), None))),
        "eddy-home-z" => with(idle, [true, true, false], Some(eddy(None, Some(true)))),
        _ => with(idle, [true; 3], Some(eddy(None, None))),
    }
}
