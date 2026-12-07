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

const PROBING_CHILDREN: &str = "speed, lift, scan-height, probe-speed, samples, sample-retract, sample-tolerance, settle-ms, dwell-ms";

/// Switch probe: `lift` when not set, mm.
pub const DEFAULT_LIFT: f64 = 5.0;

/// Eddy probe: `scan-height` when not set, mm. Inside the reading window
/// of the default calibration (`calibrate { height 5 }`) for the default
/// depths (1 mm: 1.5..4), and the smallest height that keeps Z tilt's
/// travel clearance with the default `max-total-correction` 2 (2 + 1).
pub const DEFAULT_SCAN_HEIGHT: f64 = 3.0;

/// The one Z of travel between points, resolved from the Z endstop's
/// probe kind: there is no second value an eddy path could read by
/// mistake.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProbeHeight {
    /// Switch probe (or no probe): `lift`, the Z the probe travels at and
    /// starts every descent from.
    Lift(f64),
    /// Eddy probe as the Z endstop: `scan-height`, the coil's Z in the
    /// homing frame for travel and for the stationary readings (nothing
    /// lifts or descends); it must lie inside the calibrated heights.
    ScanHeight(f64),
}

impl ProbeHeight {
    /// The height, mm.
    pub fn z(self) -> f64 {
        match self {
            ProbeHeight::Lift(z) | ProbeHeight::ScanHeight(z) => z,
        }
    }

    /// The `probing` setting it comes from, for messages.
    pub fn setting(self) -> &'static str {
        match self {
            ProbeHeight::Lift(_) => "lift",
            ProbeHeight::ScanHeight(_) => "scan-height",
        }
    }
}

/// Point-probing settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbingConfig {
    /// Travel speed between points, mm/s (default 100).
    pub speed: f64,
    /// Z for travel between points, mm: `lift` (switch probe, default 5)
    /// or `scan-height` (eddy probe, default 3), resolved at load from the
    /// Z endstop.
    pub height: ProbeHeight,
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
    /// Where `lift` / `scan-height` is set (`None`: its default).
    pub height_origin: Option<Origin>,
}

impl Default for ProbingConfig {
    fn default() -> Self {
        Self {
            speed: 100.0,
            height: ProbeHeight::Lift(DEFAULT_LIFT),
            probe_speed: 5.0,
            samples: 1,
            sample_retract: 2.0,
            sample_tolerance: 0.01,
            settle_ms: 50.0,
            dwell_ms: 100.0,
            origin: None,
            height_origin: None,
        }
    }
}

/// A parsed `probing` node: the settings with `height` not yet resolved,
/// and `lift` / `scan-height` as given (with where).
#[derive(Clone, Debug)]
pub(crate) struct RawProbing {
    p: ProbingConfig,
    lift: Option<(f64, Origin)>,
    scan_height: Option<(f64, Origin)>,
}

/// Parse `probing { ... }`.
pub(crate) fn probing(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawProbing> {
    let mut p = ProbingConfig {
        origin: Some(ctx.origin(node.span().offset())),
        ..ProbingConfig::default()
    };
    let (mut lift, mut scan_height) = (None, None);
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match c.name().value() {
                "speed" => p.speed = ranged_nonzero(ctx, c, 0.0, 10_000.0)?,
                "lift" => {
                    lift = Some((
                        ranged_nonzero(ctx, c, 0.0, 100.0)?,
                        ctx.origin(c.span().offset()),
                    ))
                }
                "scan-height" => {
                    scan_height = Some((
                        ranged_nonzero(ctx, c, 0.0, 100.0)?,
                        ctx.origin(c.span().offset()),
                    ))
                }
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
    if lift.is_some() && scan_height.is_some() {
        ctx.err_help(
            node.span().offset(),
            "probing: `lift` and `scan-height` cannot both be set",
            Some("`lift` is for a switch probe (the Z it travels at and starts each descent from), `scan-height` for an eddy probe (the coil height of travel and readings): keep the one for this printer's Z probe"),
        );
        return None;
    }
    ok.then_some(RawProbing {
        p,
        lift,
        scan_height,
    })
}

/// Resolve `probing` for the Z endstop: `scan-height` (default
/// [`DEFAULT_SCAN_HEIGHT`]) with an eddy probe as the Z endstop, `lift`
/// (default [`DEFAULT_LIFT`]) otherwise; the setting for the other kind is
/// refused.
pub(crate) fn resolve(raw: Option<RawProbing>, eddy_z: bool, e: &mut Errs) -> ProbingConfig {
    let Some(r) = raw else {
        return ProbingConfig {
            height: if eddy_z {
                ProbeHeight::ScanHeight(DEFAULT_SCAN_HEIGHT)
            } else {
                ProbeHeight::Lift(DEFAULT_LIFT)
            },
            ..ProbingConfig::default()
        };
    };
    let mut p = r.p;
    if eddy_z {
        if let Some((_, o)) = &r.lift {
            e.at(
                o,
                "probing: `lift` is for a switch probe; the Z endstop is an eddy probe: use `scan-height`",
                Some("`scan-height` is the coil's height above the bed (Z in the homing frame) for travel between points and for the stationary readings; nothing lifts or descends. It must lie inside the calibrated heights (`calibrate { height }`)".into()),
            );
        }
        p.height =
            ProbeHeight::ScanHeight(r.scan_height.as_ref().map_or(DEFAULT_SCAN_HEIGHT, |v| v.0));
        p.height_origin = r.scan_height.map(|v| v.1);
    } else {
        if let Some((_, o)) = &r.scan_height {
            e.at(
                o,
                "probing: `scan-height` is for an eddy probe as the Z endstop; this Z endstop is not one: with a switch probe use `lift`",
                Some("`lift` is the Z the switch probe travels at between points and starts each descent from".into()),
            );
        }
        p.height = ProbeHeight::Lift(r.lift.as_ref().map_or(DEFAULT_LIFT, |v| v.0));
        p.height_origin = r.lift.map(|v| v.1);
    }
    p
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
/// measurement (`probe.at`, Z tilt, the bed mesh): the readings are taken
/// at `scan` (`scan-height`, the coil's Z in the homing frame), so a bed up to `depth` mm
/// higher or lower than at the homing point must read inside the
/// calibrated heights 0..`height` (`calibrate { height }`), kept
/// [`EDDY_MIN_CLEARANCE`] off the bed: `scan - depth >= 0.5` and
/// `scan + depth <= height`. The lower bound is also the clearance of
/// every X/Y travel, which happens at `scan`. `depth_name` names where
/// `depth` comes from in the message (e.g. `max-range 1`). `None` when it
/// holds.
pub fn eddy_window_problem(scan: f64, depth: f64, depth_name: &str, height: f64) -> Option<String> {
    (scan - depth < EDDY_MIN_CLEARANCE || scan + depth > height).then(|| {
        format!(
            "probing scan-height {scan} (the eddy reading height) +- {depth_name} must stay within {EDDY_MIN_CLEARANCE}..{height} mm (the calibrated heights, `calibrate {{ height }}`, kept {EDDY_MIN_CLEARANCE} mm off the bed)"
        )
    })
}

/// [`eddy_window_problem`] as a config error prefixed by `who`. `p.height` is the scan height (the
/// caller checked the Z endstop is the eddy probe).
pub(crate) fn check_eddy_window(
    p: &ProbingConfig,
    height: f64,
    (depth, depth_name): (f64, &str),
    who: &str,
    o: &Origin,
    e: &mut Errs,
) {
    let scan = p.height.z();
    let at = p.height_origin.as_ref().or(p.origin.as_ref()).unwrap_or(o);
    let default = if p.height_origin.is_none() {
        format!(" (`scan-height` is not set: {DEFAULT_SCAN_HEIGHT} is its default)")
    } else {
        String::new()
    };
    if let Some(m) = eddy_window_problem(scan, depth, depth_name, height) {
        e.at(
            at,
            format!("{who}: {m}{default}"),
            Some(if EDDY_MIN_CLEARANCE + depth <= height - depth {
                // Rounded inwards to 0.01 mm.
                format!(
                    "set `probing {{ scan-height }}` between {} and {} mm, or raise `calibrate {{ height }}` and recalibrate",
                    ((EDDY_MIN_CLEARANCE + depth) * 100.0).ceil() / 100.0,
                    ((height - depth) * 100.0).floor() / 100.0
                )
            } else {
                format!(
                    "no scan-height fits: raise `calibrate {{ height }}` to at least {} mm and recalibrate, or lower {depth_name}",
                    ((EDDY_MIN_CLEARANCE + 2.0 * depth) * 100.0).ceil() / 100.0
                )
            }),
        );
    }
}

/// `scan-height` within `position-max` (the caller checked the Z endstop
/// is the eddy probe).
pub(crate) fn check_scan_height_max(p: &ProbingConfig, z: &AxisConfig, o: &Origin, e: &mut Errs) {
    let scan = p.height.z();
    if scan > z.max {
        let at = p.height_origin.as_ref().or(p.origin.as_ref()).unwrap_or(o);
        let default = if p.height_origin.is_none() {
            format!(" (`scan-height` is not set: {DEFAULT_SCAN_HEIGHT} is its default)")
        } else {
            String::new()
        };
        e.at(
            at,
            format!(
                "probing scan-height {scan} is above position-max {}{default}",
                z.max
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
            let lift = p.height.z();
            if !(z.min..=z.max).contains(&lift) || lift <= h.position {
                e.at(
                    &po,
                    format!(
                        "probing: lift {} is not inside the Z limits {}..{} above the probe's trigger position {}",
                        lift, z.min, z.max, h.position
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
