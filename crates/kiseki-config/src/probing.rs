// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `probing` node: how the bed is measured at a point, shared by Z
//! tilt and the bed mesh (`docs/config.md`, "Probing"). The probe's X/Y
//! offset from the nozzle stays with the probe: `probe-offset` on axis Z
//! for a switch probe, `offset` in `eddy-probe` for the eddy probe
//! ([`crate::PrinterConfig::probe_xy_offset`]).
//!
//! All PROPOSED vocabulary (bean ksk-lddy).

use crate::ztilt::int;
use crate::{AxisConfig, Errs, Origin};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const PROBING_CHILDREN: &str =
    "speed, lift, probe-speed, samples, sample-retract, sample-tolerance, settle-ms, dwell-ms";

/// Point-probing settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbingConfig {
    /// Travel speed between points, mm/s (default 100).
    pub speed: f64,
    /// Z for travel between points, mm (default 5). Switch probe: every
    /// descent starts here. Eddy probe: the readings are taken here, so it
    /// must lie inside the calibrated heights.
    pub lift: f64,
    /// Switch probe: descent speed, mm/s (default 5).
    pub probe_speed: f64,
    /// Samples per point (1..20, default 1): descents (switch) or readings
    /// of `dwell-ms` each (eddy).
    pub samples: u32,
    /// Switch probe: lift between samples, mm (default 2).
    pub sample_retract: f64,
    /// Largest spread (max - min) of one point's samples, mm (default
    /// 0.01).
    pub sample_tolerance: f64,
    /// Eddy probe: wait after arriving at a point before reading, ms
    /// (default 50).
    pub settle_ms: f64,
    /// Eddy probe: length of one averaged reading, ms (default 100).
    pub dwell_ms: f64,
    /// Where it is defined (`None`: defaults).
    pub origin: Option<Origin>,
}

impl Default for ProbingConfig {
    fn default() -> Self {
        Self {
            speed: 100.0,
            lift: 5.0,
            probe_speed: 5.0,
            samples: 1,
            sample_retract: 2.0,
            sample_tolerance: 0.01,
            settle_ms: 50.0,
            dwell_ms: 100.0,
            origin: None,
        }
    }
}

/// Parse `probing { ... }`.
pub(crate) fn probing(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<ProbingConfig> {
    let mut p = ProbingConfig {
        origin: Some(ctx.origin(node.span().offset())),
        ..ProbingConfig::default()
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match c.name().value() {
                "speed" => p.speed = ranged_nonzero(ctx, c, 0.0, 10_000.0)?,
                "lift" => p.lift = ranged_nonzero(ctx, c, 0.0, 100.0)?,
                "probe-speed" => p.probe_speed = ranged_nonzero(ctx, c, 0.0, 50.0)?,
                "samples" => p.samples = int(ctx, c, 1, 20)?,
                "sample-retract" => p.sample_retract = ranged_nonzero(ctx, c, 0.0, 20.0)?,
                "sample-tolerance" => p.sample_tolerance = ranged_nonzero(ctx, c, 0.0, 1.0)?,
                "settle-ms" => p.settle_ms = ranged_nonzero(ctx, c, 0.0, 5000.0)?,
                "dwell-ms" => p.dwell_ms = ranged_nonzero(ctx, c, 0.0, 5000.0)?,
                _ => {
                    unknown_child(ctx, "probing", c, PROBING_CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    ok.then_some(p)
}

/// Smallest clearance kept between an eddy reading height and the bed
/// over the whole probing depth, mm.
pub const EDDY_MIN_CLEARANCE: f64 = 0.5;

/// How far the bed may lie above or below its height at the Z homing
/// point for one `probe.at` measurement, mm: the bed mesh's `max-range`,
/// else Z tilt's `max-correction`, else 1. Switch probe: the descent
/// floor below the trigger position (before
/// [`crate::ztilt::PROBE_DEPTH_MARGIN`]); eddy probe: the half-width of
/// the reading window ([`eddy_window_problem`]).
pub fn probe_at_depth(mesh_max_range: Option<f64>, ztilt_max_correction: Option<f64>) -> f64 {
    mesh_max_range.or(ztilt_max_correction).unwrap_or(1.0)
}

/// The eddy reading window, the one rule for every eddy point
/// measurement (`probe.at`, the bed mesh): the readings are taken at
/// `lift` (the coil's Z in the homing frame), so a bed up to `depth` mm
/// higher or lower than at the homing point must read inside the
/// calibrated heights 0..`height` (`calibrate { height }`), kept
/// [`EDDY_MIN_CLEARANCE`] off the bed: `lift - depth >= 0.5` and
/// `lift + depth <= height`. The lower bound is also the clearance of
/// every X/Y travel, which happens at `lift`. `depth_name` names where
/// `depth` comes from in the message (e.g. `max-range 1`). `None` when it
/// holds.
pub fn eddy_window_problem(lift: f64, depth: f64, depth_name: &str, height: f64) -> Option<String> {
    (lift - depth < EDDY_MIN_CLEARANCE || lift + depth > height).then(|| {
        format!(
            "probing lift {lift} (the eddy reading height) +- {depth_name} must stay within {EDDY_MIN_CLEARANCE}..{height} mm (the calibrated heights, `calibrate {{ height }}`, kept {EDDY_MIN_CLEARANCE} mm off the bed)"
        )
    })
}

/// [`eddy_window_problem`] and `lift` within `position-max`, as config
/// errors prefixed by `who`.
pub(crate) fn check_eddy_window(
    p: &ProbingConfig,
    z: &AxisConfig,
    height: f64,
    (depth, depth_name): (f64, &str),
    who: &str,
    o: &Origin,
    e: &mut Errs,
) {
    if let Some(m) = eddy_window_problem(p.lift, depth, depth_name, height) {
        e.at(
            p.origin.as_ref().unwrap_or(o),
            format!("{who}: {m}"),
            Some(if EDDY_MIN_CLEARANCE + depth <= height - depth {
                // Rounded inwards to 0.01 mm.
                format!(
                    "set `probing {{ lift }}` between {} and {} mm, or raise `calibrate {{ height }}` and recalibrate",
                    ((EDDY_MIN_CLEARANCE + depth) * 100.0).ceil() / 100.0,
                    ((height - depth) * 100.0).floor() / 100.0
                )
            } else {
                format!(
                    "no lift fits: raise `calibrate {{ height }}` to at least {} mm and recalibrate, or lower {depth_name}",
                    ((EDDY_MIN_CLEARANCE + 2.0 * depth) * 100.0).ceil() / 100.0
                )
            }),
        );
    }
    if p.lift > z.max {
        e.at(
            p.origin.as_ref().unwrap_or(o),
            format!(
                "{who}: probing lift {} is above position-max {}",
                p.lift, z.max
            ),
            None,
        );
    }
}

/// Checks for a switch-type Z probe used at points (`who`: "z-tilt",
/// "bed-mesh"): Z homes toward `min` on it with an `xy-position` and a
/// `probe-offset`; `probe-speed` within the homing speed and the Z limit;
/// `lift` inside the Z limits above the trigger position.
pub(crate) fn check_switch(p: &ProbingConfig, z: &AxisConfig, who: &str, o: &Origin, e: &mut Errs) {
    let po = p.origin.clone().unwrap_or_else(|| o.clone());
    match &z.homing {
        Some(h) if h.direction == crate::Direction::Min && h.xy.is_some() => {
            if z.probe_offset.is_none() {
                e.at(
                    o,
                    format!("{who}: the Z axis has no `probe-offset`: give the probe's X/Y offset from the nozzle in `axis \"z\" {{ probe-offset x=... y=... }}` (0 0 if the probe is at the nozzle, e.g. Tap)"),
                    None,
                );
            }
            if !(z.min..=z.max).contains(&p.lift) || p.lift <= h.position {
                e.at(
                    &po,
                    format!(
                        "probing: lift {} is not inside the Z limits {}..{} above the probe's trigger position {}",
                        p.lift, z.min, z.max, h.position
                    ),
                    None,
                );
            }
            if p.probe_speed > z.max_velocity || p.probe_speed > h.speed {
                e.at(
                    &po,
                    format!(
                        "probing: probe-speed {} is above the Z homing speed {} or the Z limit {}",
                        p.probe_speed, h.speed, z.max_velocity
                    ),
                    None,
                );
            }
        }
        _ => e.at(
            o,
            format!("{who} needs Z homing toward the bed on the probe: `homing {{ direction \"min\"; xy-position X Y; ... }}` on axis Z"),
            None,
        ),
    }
}
