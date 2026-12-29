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
use crate::ztilt::LIFT_MARGIN;
use crate::{AxisConfig, Errs, Origin};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const MESH_CHILDREN: &str =
    "min, max, count, max-range, fade-start, fade-end, tolerance, below-min, method, scan-speed";

pub use crate::probing::EDDY_MIN_CLEARANCE;

/// How the grid is measured (`method`, `BED_MESH_CALIBRATE METHOD=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MeshMethod {
    /// The toolhead stops at every grid point.
    #[default]
    Static,
    /// Eddy probe only: one move per row, read while moving
    /// (`docs/eddy-probe.md`, "Bed mesh by scanning").
    Scan,
    /// Eddy probe with a `tap` block only: the nozzle touches the bed at
    /// every grid point. A choice of the command, not of `method`.
    Tap,
}

/// `scan-speed` when not set, mm/s. PROPOSED.
pub const DEFAULT_SCAN_SPEED: f64 = 50.0;

/// Largest distance along the row from a grid point to a sample its value
/// is fitted from, mm (half the X spacing where that is less).
pub const SCAN_HALF_WINDOW: f64 = 5.0;

/// Samples a grid point at a row end, whose window has one side only, must
/// have at least at full `scan-speed` for the config to load.
pub const SCAN_WINDOW_SAMPLES: f64 = 10.0;

/// Most points a side. The whole mesh goes to clients in one message, which
/// must stay well under what the daemon queues for a connection before it
/// disconnects it; `ks-tui` draws no more than this either.
pub const MAX_COUNT: usize = 100;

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
    method: Option<MeshMethod>,
    scan_speed: Option<f64>,
    origin: Origin,
    /// Where each value was written (checks after the parse report there).
    spots: Spots,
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
    /// Points along X and Y (2 to [`MAX_COUNT`] each).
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
    /// How `BED_MESH_CALIBRATE` without `METHOD=` and `G29` measure
    /// (default static).
    pub method: MeshMethod,
    /// Speed along a scanned row, mm/s (default [`DEFAULT_SCAN_SPEED`]).
    pub scan_speed: f64,
    /// Where it is defined.
    pub origin: Origin,
}

impl BedMeshConfig {
    /// Distance between grid points along X, mm.
    pub fn x_spacing(&self) -> f64 {
        (self.max.0 - self.min.0) / (self.count.0 - 1) as f64
    }

    /// Half the window along the row a scanned grid point is fitted over,
    /// mm.
    pub fn scan_half_window(&self) -> f64 {
        (self.x_spacing() / 2.0).min(SCAN_HALF_WINDOW)
    }
}

/// Why this mesh cannot be scanned with eddy probe `probe` (message, help),
/// `None` when it can: the travel guard is off, `scan-speed` leaves too few
/// samples in a window, or the travel guard's rule does not hold at
/// `scan-speed` (`speeds`: the machine's other guarded moves). Checked at
/// load for a config that asks for scanning and before every scan.
pub fn scan_problem(
    m: &BedMeshConfig,
    probing: &ProbingConfig,
    probe: &crate::eddy_probe::EddyProbeConfig,
    speeds: crate::probing::GuardSpeeds,
) -> Option<(String, String)> {
    let v = m.scan_speed;
    if probing.guard.off {
        return Some((
            "a scan needs the eddy travel guard, and `probing { guard-height \"off\" }` turns it off".into(),
            "remove `guard-height \"off\"`, or measure with `method \"static\"`".into(),
        ));
    }
    let (w, rate) = (m.scan_half_window(), probe.stream_rate());
    let n = w / v * rate;
    if n < SCAN_WINDOW_SAMPLES - 1e-9 {
        return Some((
            format!(
                "scan-speed {v} mm/s gives a grid point at a row end only {n:.1} samples (within {w:.2} mm of it, at {rate:.0} samples/s); it needs {SCAN_WINDOW_SAMPLES}"
            ),
            format!(
                "lower `scan-speed` to at most {} mm/s, or take fewer points along X",
                (w * rate / SCAN_WINDOW_SAMPLES * 10.0).floor() / 10.0
            ),
        ));
    }
    let speeds = crate::probing::GuardSpeeds {
        travel: v,
        ..speeds
    };
    crate::probing::guard_problem(
        probing,
        probe.offset,
        speeds,
        (m.max_range, &format!("max-range {}", m.max_range)),
        probe.calibrate.height,
    )
    .map(|(why, help)| (format!("scan-speed {v}: {why}"), help))
}

/// A corner written as two arguments, X and Y.
pub(crate) fn pair(ctx: &mut Ctx<'_>, c: &KdlNode, what: &str) -> Option<(f64, f64)> {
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
        method: None,
        scan_speed: None,
        origin: ctx.origin(off),
        spots: Spots::new(ctx, node),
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
                        if !(2..=MAX_COUNT as i128).contains(&v) {
                            ctx.err(
                                c.span().offset(),
                                format!("`count` {v} is outside 2..={MAX_COUNT}"),
                            );
                            return None;
                        }
                        u32::try_from(v).ok()
                    };
                    let x = get(ctx, 0)?;
                    let y = get(ctx, 1)?;
                    m.count = (x, y);
                }
                "max-range" => m.max_range = ranged_nonzero(ctx, c, 0.0, 10.0)?,
                "fade-start" => m.fade_start = ranged(ctx, c, 0.0, 100.0)?,
                "fade-end" => m.fade_end = ranged_nonzero(ctx, c, 0.0, 200.0)?,
                "tolerance" => m.tolerance = ranged_nonzero(ctx, c, 0.0, 0.1)?,
                "below-min" => m.below_min = Some(ranged(ctx, c, 0.0, 10.0)?),
                "method" => {
                    shape(ctx, c, 1, &[], false);
                    let e = arg(ctx, c, 0, "the measuring method")?;
                    m.method = Some(v_enum(
                        ctx,
                        e,
                        &[("static", MeshMethod::Static), ("scan", MeshMethod::Scan)],
                    )?);
                }
                "scan-speed" => m.scan_speed = Some(ranged_nonzero(ctx, c, 0.0, 10_000.0)?),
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
    kin_max_velocity: f64,
    e: &mut Errs,
) -> Option<BedMeshConfig> {
    let r = raw?;
    let o = &r.origin;
    let sp = &r.spots;
    let before = e.0.len();
    let (min, max) = (r.min?, r.max?);
    if !(min.0 < max.0 && min.1 < max.1) {
        e.at(
            sp.at(&["min", "max"]),
            format!(
                "bed-mesh: min X{} Y{} must be below max X{} Y{} on both axes",
                min.0, min.1, max.0, max.1
            ),
            None,
        );
    }
    if r.fade_end <= r.fade_start {
        e.at(
            sp.at(&["fade-end", "fade-start"]),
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
            sp.at(&["fade-end", "fade-start", "max-range"]),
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
                sp.at(&["min", "max"]),
                format!(
                    "bed-mesh: the region X{}..{} Y{}..{} is not reachable by the probe: with the probe offset X{} Y{} it can measure X{}..{} Y{}..{}",
                    min.0, max.0, min.1, max.1, off.0, off.1, reach.0.0, reach.0.1, reach.1.0, reach.1.1
                ),
                Some("`min`/`max` are BED X/Y (where the probe measures); shrink the region to the reachable one".into()),
            );
        }
        if eddy {
            if let Some(p) = probe {
                crate::probing::check_eddy_window(
                    probing,
                    p.calibrate.height,
                    (r.max_range, &format!("max-range {}", r.max_range)),
                    "bed-mesh",
                    sp.at(&["max-range"]),
                    e,
                );
                crate::probing::check_guard(
                    probing,
                    p.offset,
                    crate::probing::GuardSpeeds::of(
                        probing,
                        z,
                        kin_max_velocity,
                        p.extra_trigger_s(),
                    ),
                    p.calibrate.height,
                    (r.max_range, &format!("max-range {}", r.max_range)),
                    "bed-mesh",
                    sp.at(&["max-range"]),
                    e,
                );
            }
            match &z.homing {
                Some(h) if h.xy.is_some() => {}
                _ => e.at(
                    o,
                    "bed-mesh needs Z homing on the probe at an `xy-position` (the mesh is zero there)",
                    None,
                ),
            }
        } else if (z.stall.is_some() || z.endstop.is_none()) && z.load_cell.is_none() {
            e.at(
                o,
                "bed-mesh needs a Z probe as the Z endstop: a switch-type probe (`endstop \"<device>:<input>\"` with `probe-offset`) or the eddy probe (`endstop eddy-probe=`) or the load cell (`endstop load-cell=`)",
                None,
            );
        } else {
            crate::probing::check_switch(probing, z, "bed-mesh", o, e);
            if let Some(h) = &z.homing
                && probing.height.z() - h.position < r.max_range + LIFT_MARGIN
            {
                e.at(
                    probing
                        .height_origin
                        .as_ref()
                        .or(probing.origin.as_ref())
                        .unwrap_or(sp.at(&["max-range"])),
                    format!(
                        "bed-mesh: probing lift {} is only {} mm above the trigger position {}, less than max-range {} plus {LIFT_MARGIN} mm: a high spot could reach the probe while travelling",
                        probing.height.z(),
                        probing.height.z() - h.position,
                        h.position,
                        r.max_range
                    ),
                    Some("raise `probing { lift }` or lower `max-range`".into()),
                );
            }
        }
        if r.fade_end > z.max {
            e.at(
                sp.at(&["fade-end"]),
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
    let cfg = BedMeshConfig {
        min,
        max,
        count: (r.count.0 as usize, r.count.1 as usize),
        max_range: r.max_range,
        fade_start: r.fade_start,
        fade_end: r.fade_end,
        tolerance: r.tolerance,
        below_min: r.below_min.unwrap_or(r.max_range),
        method: r.method.unwrap_or_default(),
        scan_speed: r.scan_speed.unwrap_or(DEFAULT_SCAN_SPEED),
        origin: r.origin.clone(),
    };
    // Scanning is checked only when the config asks for it: a printer that
    // measures by static readings loads whatever a scan would need (the
    // machine checks again before a `METHOD=scan`).
    if (cfg.method == MeshMethod::Scan || r.scan_speed.is_some())
        && let Some(z) = &axes[2]
    {
        let at = sp.at(&["scan-speed", "method"]);
        match probe.filter(|_| z.eddy_probe.is_some()) {
            None => e.at(
                at,
                "bed-mesh: `method \"scan\"` and `scan-speed` need the eddy probe as the Z endstop (`endstop eddy-probe=`): no other probe reads the bed while moving",
                Some("remove `scan-speed` and use `method \"static\"`".into()),
            ),
            Some(p) => {
                let speeds = crate::probing::GuardSpeeds::of(
                    probing,
                    z,
                    kin_max_velocity,
                    p.extra_trigger_s(),
                );
                if let Some((m, help)) = scan_problem(&cfg, probing, p, speeds) {
                    e.at(at, format!("bed-mesh: {m}"), Some(help));
                }
            }
        }
    }
    (e.0.len() == before).then_some(cfg)
}
