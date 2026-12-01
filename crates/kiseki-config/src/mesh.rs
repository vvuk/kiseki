// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `bed-mesh` node: a rectangular grid of bed heights measured with
//! the Z probe and applied as Z compensation during motion
//! (`docs/config.md`, "Bed mesh"; `docs/host-architecture.md`, "Bed
//! mesh").
//!
//! All PROPOSED vocabulary (bean ksk-lddy).

use crate::probing::ProbingConfig;
use crate::ztilt::{LIFT_MARGIN, ranged};
use crate::{AxisConfig, Errs, Origin};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const MESH_CHILDREN: &str =
    "min, max, count, max-range, fade-start, fade-end, tolerance, below-min";

/// Smallest clearance kept between an eddy reading height and the bed
/// over the whole mesh range, mm.
pub const EDDY_MIN_CLEARANCE: f64 = 0.5;

/// Raw `bed-mesh` as parsed.
#[derive(Clone, Debug)]
pub(crate) struct RawMesh {
    min: Option<(f64, f64)>,
    max: Option<(f64, f64)>,
    count: (u32, u32),
    max_range: f64,
    fade_start: f64,
    fade_end: f64,
    tolerance: f64,
    below_min: Option<f64>,
    origin: Origin,
}

/// Bed mesh settings.
#[derive(Clone, Debug, PartialEq)]
pub struct BedMeshConfig {
    /// Lower corner of the measured region: BED X/Y (where the nozzle
    /// prints; the probe is there, the nozzle at that minus the probe's
    /// offset).
    pub min: (f64, f64),
    /// Upper corner.
    pub max: (f64, f64),
    /// Points along X and Y (2..20 each).
    pub count: (usize, usize),
    /// Refuse a mesh whose highest and lowest points differ by more, mm
    /// (default 1). Also the probing depth below the reference.
    pub max_range: f64,
    /// Full compensation at and below this logical Z, mm (default 1).
    pub fade_start: f64,
    /// No compensation at and above this logical Z, mm (default 10).
    pub fade_end: f64,
    /// Long moves are split so the compensated path stays within this of
    /// the mesh surface, mm (default 0.005).
    pub tolerance: f64,
    /// How far the Z motors may go below Z `position-min` to follow a low
    /// spot, mm (default `max-range`). A measured mesh that would need
    /// more at the lowest logical Z is refused when it is applied.
    pub below_min: f64,
    /// Where it is defined.
    pub origin: Origin,
}

fn pair(ctx: &mut Ctx<'_>, c: &KdlNode, what: &str) -> Option<(f64, f64)> {
    shape(ctx, c, 2, &[], false);
    let x = arg(ctx, c, 0, &format!("the {what} X")).and_then(|e| v_finite(ctx, e))?;
    let y = arg(ctx, c, 1, &format!("the {what} Y")).and_then(|e| v_finite(ctx, e))?;
    Some((x, y))
}

/// Parse `bed-mesh { ... }`.
pub(crate) fn bed_mesh(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawMesh> {
    let off = node.span().offset();
    let mut m = RawMesh {
        min: None,
        max: None,
        count: (5, 5),
        max_range: 1.0,
        fade_start: 1.0,
        fade_end: 10.0,
        tolerance: 0.005,
        below_min: None,
        origin: ctx.origin(off),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match c.name().value() {
                "min" => m.min = Some(pair(ctx, c, "lower corner")?),
                "max" => m.max = Some(pair(ctx, c, "upper corner")?),
                "count" => {
                    shape(ctx, c, 2, &[], false);
                    let get = |ctx: &mut Ctx<'_>, i: usize| -> Option<u32> {
                        let v =
                            arg(ctx, c, i, "a point count").and_then(|e| v_int::<i128>(ctx, e))?;
                        if !(2..=20).contains(&v) {
                            ctx.err(c.span().offset(), format!("`count` {v} is outside 2..=20"));
                            return None;
                        }
                        u32::try_from(v).ok()
                    };
                    let x = get(ctx, 0)?;
                    let y = get(ctx, 1)?;
                    m.count = (x, y);
                }
                "max-range" => m.max_range = ranged(ctx, c, 0.0, 10.0)?,
                "fade-start" => {
                    shape(ctx, c, 1, &[], false);
                    let v = child_f64(ctx, c)?;
                    if !(0.0..=100.0).contains(&v) {
                        ctx.err(
                            c.span().offset(),
                            format!("`fade-start` {v} is outside 0..=100"),
                        );
                        return None;
                    }
                    m.fade_start = v;
                }
                "fade-end" => m.fade_end = ranged(ctx, c, 0.0, 200.0)?,
                "tolerance" => m.tolerance = ranged(ctx, c, 0.0, 0.1)?,
                "below-min" => {
                    shape(ctx, c, 1, &[], false);
                    let v = child_f64(ctx, c)?;
                    if !(0.0..=10.0).contains(&v) {
                        ctx.err(
                            c.span().offset(),
                            format!("`below-min` {v} is outside 0..=10"),
                        );
                        return None;
                    }
                    m.below_min = Some(v);
                }
                _ => {
                    unknown_child(ctx, "bed-mesh", c, MESH_CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    if m.min.is_none() {
        missing(ctx, node, "min");
        ok = false;
    }
    if m.max.is_none() {
        missing(ctx, node, "max");
        ok = false;
    }
    ok.then_some(m)
}

/// Validate a parsed `bed-mesh` against the axes, the probe and the
/// probing settings.
pub(crate) fn resolve(
    raw: Option<RawMesh>,
    axes: &[Option<AxisConfig>; 3],
    probe: Option<&crate::eddy_probe::EddyProbeConfig>,
    probing: &ProbingConfig,
    e: &mut Errs,
) -> Option<BedMeshConfig> {
    let r = raw?;
    let o = &r.origin;
    let before = e.0.len();
    let (min, max) = (r.min?, r.max?);
    if !(min.0 < max.0 && min.1 < max.1) {
        e.at(
            o,
            format!(
                "bed-mesh: min X{} Y{} must be below max X{} Y{} on both axes",
                min.0, min.1, max.0, max.1
            ),
            None,
        );
    }
    if r.fade_end <= r.fade_start {
        e.at(
            o,
            format!(
                "bed-mesh: fade-end {} must be above fade-start {}",
                r.fade_end, r.fade_start
            ),
            None,
        );
    } else if r.fade_end - r.fade_start < 2.0 * r.max_range {
        // Motor Z = z + mesh * fade(z) must rise with z: d/dz = 1 -
        // mesh / (end - start) > 0; twice the range keeps it above 1/2.
        e.at(
            o,
            format!(
                "bed-mesh: the fade span {} mm (fade-end - fade-start) is less than twice max-range {}: Z would not rise steadily through the fade",
                r.fade_end - r.fade_start,
                r.max_range
            ),
            Some("raise `fade-end` or lower `max-range`".into()),
        );
    }
    if let [Some(x), Some(y), Some(z)] = axes {
        let eddy = z.eddy_probe.is_some();
        let off = if eddy {
            probe.map_or((0.0, 0.0), |p| p.offset)
        } else {
            z.probe_offset.unwrap_or((0.0, 0.0))
        };
        // Bed point p is measured with the nozzle at p - offset.
        let reach = (
            (x.min + off.0, x.max + off.0),
            (y.min + off.1, y.max + off.1),
        );
        let inside = |p: (f64, f64)| {
            p.0 >= reach.0.0 - 1e-9
                && p.0 <= reach.0.1 + 1e-9
                && p.1 >= reach.1.0 - 1e-9
                && p.1 <= reach.1.1 + 1e-9
        };
        if !inside(min) || !inside(max) {
            e.at(
                o,
                format!(
                    "bed-mesh: the region X{}..{} Y{}..{} is not reachable by the probe: with the probe offset X{} Y{} it can measure X{}..{} Y{}..{}",
                    min.0, max.0, min.1, max.1, off.0, off.1, reach.0.0, reach.0.1, reach.1.0, reach.1.1
                ),
                Some("`min`/`max` are BED X/Y (where the probe measures); shrink the region to the reachable one".into()),
            );
        }
        if eddy {
            if let Some(p) = probe {
                let hi = p.calibrate.height;
                if probing.lift - r.max_range < EDDY_MIN_CLEARANCE
                    || probing.lift + r.max_range > hi
                {
                    e.at(
                        probing.origin.as_ref().unwrap_or(o),
                        format!(
                            "bed-mesh with the eddy probe: probing lift {} (the reading height) +- max-range {} must stay within {EDDY_MIN_CLEARANCE}..{hi} mm (the calibrated heights, `calibrate {{ height }}`, kept {EDDY_MIN_CLEARANCE} mm off the bed)",
                            probing.lift, r.max_range
                        ),
                        Some("set `probing { lift 2.5 }` or so, inside the calibration".into()),
                    );
                }
                if probing.lift > z.max {
                    e.at(o, "bed-mesh: probing lift is above position-max", None);
                }
            }
            match &z.homing {
                Some(h) if h.xy.is_some() => {}
                _ => e.at(
                    o,
                    "bed-mesh needs Z homing on the probe at an `xy-position` (the mesh is zero there)",
                    None,
                ),
            }
        } else if z.stall.is_some() || z.endstop.is_none() {
            e.at(
                o,
                "bed-mesh needs a Z probe as the Z endstop: a switch-type probe (`endstop \"<device>:<input>\"` with `probe-offset`) or the eddy probe (`endstop eddy-probe=`)",
                None,
            );
        } else {
            crate::probing::check_switch(probing, z, "bed-mesh", o, e);
            if let Some(h) = &z.homing
                && probing.lift - h.position < r.max_range + LIFT_MARGIN
            {
                e.at(
                    probing.origin.as_ref().unwrap_or(o),
                    format!(
                        "bed-mesh: probing lift {} is only {} mm above the trigger position {}, less than max-range {} plus {LIFT_MARGIN} mm: a high spot could reach the probe while travelling",
                        probing.lift,
                        probing.lift - h.position,
                        h.position,
                        r.max_range
                    ),
                    Some("raise `probing { lift }` or lower `max-range`".into()),
                );
            }
        }
        if r.fade_end > z.max {
            e.at(
                o,
                format!(
                    "bed-mesh: fade-end {} is above position-max {}",
                    r.fade_end, z.max
                ),
                None,
            );
        }
    }
    if e.0.len() > before {
        return None;
    }
    Some(BedMeshConfig {
        min,
        max,
        count: (r.count.0 as usize, r.count.1 as usize),
        max_range: r.max_range,
        fade_start: r.fade_start,
        fade_end: r.fade_end,
        tolerance: r.tolerance,
        below_min: r.below_min.unwrap_or(r.max_range),
        origin: r.origin,
    })
}
