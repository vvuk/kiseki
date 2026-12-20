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

const PROBING_CHILDREN: &str = "speed, lift, scan-height, probe-speed, samples, sample-retract, sample-tolerance, settle-ms, dwell-ms, guard-height, guard-slope";

/// Largest `guard-height` accepted, mm (the calibration's own range
/// limits it further at load and run time).
pub const GUARD_HEIGHT_LIMIT: f64 = 10.0;

/// Largest `guard-slope` accepted, percent.
pub const GUARD_SLOPE_LIMIT_PCT: f64 = 20.0;

/// Largest default guard height, mm (calibrated height under the coil):
/// the default distance is [`default_guard_height`].
pub const GUARD_HEIGHT_MAX: f64 = 1.0;

/// `guard-slope` when not set, percent. PROPOSED (not yet confirmed
/// by the user):
/// a round figure above the slope at which the Ender's nozzle meets a bed
/// tied to Z 0 at the homing point (2.13 %), whose guard height (1.145 mm
/// on every X/Y move, 1.186 mm on the descent) still fits every repo
/// config's reading window.
pub const DEFAULT_GUARD_SLOPE_PCT: f64 = 2.5;

/// Latency the slope rule allows from the bed crossing the guard height
/// to the motors standing still, s: the relayed worst-case estimate on
/// hardware (`docs/rp2040.md`; the proposal's "Stopping distance").
pub const GUARD_LATENCY_S: f64 = 0.011;

/// Clearance the slope rule leaves between nozzle and bed at the stop, mm.
pub const GUARD_CLEARANCE: f64 = 0.1;

/// The guard height stays at least this far below the closest bed a
/// procedure accepts under the coil (`scan-height - depth`), mm: an
/// accepted bed never trips the guard.
pub const GUARD_MARGIN: f64 = 0.25;

/// The default guard distance of a procedure whose reading window has
/// half-width `depth`: `min(1.0, (scan-height - depth) / 2)`. The window
/// rule keeps `scan-height - depth >= 0.5`, so it is at least 0.25 mm and
/// at most `scan-height - depth - 0.25`.
pub fn default_guard_height(scan_height: f64, depth: f64) -> f64 {
    GUARD_HEIGHT_MAX.min((scan_height - depth) / 2.0)
}

/// The eddy travel guard's settings, `probing { guard-height; guard-slope }`
///. Each has a
/// default; per move the guard height is the larger of the distance and
/// what the slope needs for that kind of move at its speed
/// ([`TravelGuard::height_for`]). Only with an eddy probe as the Z
/// endstop.
#[derive(Clone, Debug, PartialEq)]
pub struct TravelGuard {
    /// `guard-height "off"`: no travel is watched.
    pub off: bool,
    /// `guard-height`, mm; `None`: [`default_guard_height`] per procedure.
    pub height: Option<f64>,
    /// `guard-slope`, percent (default [`DEFAULT_GUARD_SLOPE_PCT`]).
    pub slope_pct: f64,
    /// Where `guard-height` is set (`None`: not set).
    pub height_origin: Option<Origin>,
    /// Where `guard-slope` is set (`None`: not set, the default).
    pub slope_origin: Option<Origin>,
}

impl Default for TravelGuard {
    fn default() -> Self {
        Self {
            off: false,
            height: None,
            slope_pct: DEFAULT_GUARD_SLOPE_PCT,
            height_origin: None,
            slope_origin: None,
        }
    }
}

/// What a guarded move adds to the slope rule
/// ("The slope rule"): `lead` (mm
/// of horizontal distance the bed may rise over at the slope between what
/// the coil reads and where the nozzle is) and `drop` (mm of height lost
/// directly while stopping).
///
/// With the bed's slope at most `s` in every direction, the bed under the
/// nozzle is at most `s |offset|` higher than under the coil, wherever
/// the toolhead is and whichever way it moves (the worst slope direction
/// points from the coil to the nozzle); after the trigger the motors run
/// on for the stop path, over which the bed can rise by `s` times its
/// horizontal length and the nozzle drop by its vertical one. So every
/// move needs `|offset|` plus its horizontal stop path as lead, whatever
/// its direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuardNeed {
    /// Horizontal distance the slope acts over, mm.
    pub lead: f64,
    /// Height lost regardless of the slope, mm.
    pub drop: f64,
}

impl GuardNeed {
    /// An X/Y move (a bed measurement's travel, Z homing's move to its
    /// `xy-position`) at `speed` mm/s with the coil at `offset` (coil
    /// minus nozzle) from the nozzle: lead `|offset| + speed x`
    /// [`GUARD_LATENCY_S`], in any direction.
    pub fn xy_travel(offset: (f64, f64), speed: f64) -> Self {
        Self {
            lead: offset.0.hypot(offset.1) + speed * GUARD_LATENCY_S,
            drop: 0.0,
        }
    }

    /// A Z descent at `speed` mm/s: lead `|offset|`, and the stop path
    /// `speed x` [`GUARD_LATENCY_S`] is lost directly.
    pub fn z_descent(offset: (f64, f64), speed: f64) -> Self {
        Self {
            lead: offset.0.hypot(offset.1),
            drop: speed * GUARD_LATENCY_S,
        }
    }
}

/// The speeds of the guarded moves, mm/s, as the machine runs them (the
/// slope rule's stop path, [`GuardNeed`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuardSpeeds {
    /// A bed measurement's X/Y travel: `probing { speed }`.
    pub travel: f64,
    /// Its Z descent to `scan-height`: [`z_travel_speed`].
    pub descent: f64,
    /// Eddy Z homing's move to the Z `xy-position`: its `xy-speed`, at
    /// most the kinematics' `max-velocity` (that alone without an
    /// `xy-position`).
    pub homing: f64,
}

impl GuardSpeeds {
    /// The speeds of a config: `p`'s probing speed, Z's travel speed, Z's
    /// homing `xy-speed` capped by the kinematics' `max-velocity`
    /// `kin_max_velocity`.
    pub fn of(p: &ProbingConfig, z: &AxisConfig, kin_max_velocity: f64) -> Self {
        Self {
            travel: p.speed,
            descent: z_travel_speed(z),
            homing: z
                .homing
                .as_ref()
                .filter(|h| h.xy.is_some() && h.xy_speed > 0.0)
                .map_or(kin_max_velocity, |h| h.xy_speed.min(kin_max_velocity)),
        }
    }

    /// The needs of the three guarded moves: the X/Y travel, eddy Z
    /// homing's move, the Z descent.
    pub fn needs(&self, offset: (f64, f64)) -> [GuardNeed; 3] {
        [
            GuardNeed::xy_travel(offset, self.travel),
            GuardNeed::xy_travel(offset, self.homing),
            GuardNeed::z_descent(offset, self.descent),
        ]
    }
}

impl TravelGuard {
    /// The distance part, mm: `guard-height`, else the default of a
    /// procedure of `depth`.
    pub fn distance(&self, scan_height: f64, depth: f64) -> f64 {
        self.height
            .unwrap_or_else(|| default_guard_height(scan_height, depth))
    }

    /// The guard height the slope needs for a move, mm:
    /// `slope x lead + drop +` [`GUARD_CLEARANCE`].
    pub fn slope_height(&self, need: GuardNeed) -> f64 {
        self.slope_pct / 100.0 * need.lead + need.drop + GUARD_CLEARANCE
    }

    /// The guard height of one move, mm: the larger of the distance and
    /// the slope's need; `None` when the guard is off.
    pub fn height_for(&self, scan_height: f64, depth: f64, need: GuardNeed) -> Option<f64> {
        (!self.off).then(|| {
            self.distance(scan_height, depth)
                .max(self.slope_height(need))
        })
    }

    /// The guard height [`guard_problem`] must leave below `scan-height -
    /// depth -` [`GUARD_MARGIN`], mm: the larger of `guard-height` (when
    /// set) and the slope's need of every guarded move at `speeds`; `None`
    /// when the guard is off. The lowest `scan-height` the rule accepts for
    /// a procedure of `depth` is this `+ depth +` [`GUARD_MARGIN`].
    pub fn floor(&self, offset: (f64, f64), speeds: GuardSpeeds) -> Option<f64> {
        (!self.off).then(|| {
            speeds
                .needs(offset)
                .iter()
                .map(|n| self.slope_height(*n))
                .fold(self.height.unwrap_or(0.0), f64::max)
        })
    }

    /// Largest slope, percent, covered within guard height `limit` for
    /// every need in `needs`.
    pub fn slope_cover(limit: f64, needs: &[GuardNeed]) -> f64 {
        needs
            .iter()
            .map(|n| {
                if n.lead > 0.0 {
                    (limit - GUARD_CLEARANCE - n.drop) / n.lead * 100.0
                } else {
                    f64::INFINITY
                }
            })
            .fold(f64::INFINITY, f64::min)
            .max(0.0)
    }
}

/// The speed of the Z move to the travel height, mm/s: the Z homing speed,
/// else Z's `max-velocity` (as the machine moves it).
pub fn z_travel_speed(z: &AxisConfig) -> f64 {
    z.homing.as_ref().map_or(z.max_velocity, |h| h.speed)
}

/// The travel guard rule of one procedure of reading-window half-width
/// `depth` (`depth_name` for the message), the coil at `offset` and the
/// moves' `speeds`: the guard height must stay at or below `scan-height -
/// depth -` [`GUARD_MARGIN`] (else it would stop over a bed the procedure
/// accepts), for the distance and for the slope's need of every guarded
/// move (the X/Y travel, Z homing's move to its `xy-position`, the Z
/// descent; [`GuardSpeeds::needs`]). `None` when it holds, the
/// guard is off, or the reading window itself does not hold (its own
/// error). `Some((message, help))` otherwise; the help names the
/// `scan-height` that would cover the slope. `cal_height` is `calibrate {
/// height }`.
pub fn guard_problem(
    p: &ProbingConfig,
    offset: (f64, f64),
    speeds: GuardSpeeds,
    (depth, depth_name): (f64, &str),
    cal_height: f64,
) -> Option<(String, String)> {
    let g = &p.guard;
    let scan = p.height.z();
    if g.off || eddy_window_problem(scan, depth, depth_name, cal_height).is_some() {
        return None;
    }
    let limit = scan - depth - GUARD_MARGIN;
    let cm = |v: f64| (v * 100.0).ceil() / 100.0;
    let fm = |v: f64| (v * 100.0).floor() / 100.0;
    let room = |needed: f64| {
        if needed + depth <= cal_height + 1e-9 {
            format!(
                "raise `probing {{ scan-height }}` to at least {} mm",
                cm(needed)
            )
        } else {
            format!(
                "no scan-height inside the calibration covers it (scan-height {} + {depth_name} would pass `calibrate {{ height {cal_height} }}`): raise `calibrate {{ height }}` to at least {} mm and recalibrate",
                cm(needed),
                cm(needed + depth)
            )
        }
    };
    if let Some(h) = g.height
        && h > limit + 1e-9
    {
        return Some((
            format!(
                "probing guard-height {h} would stop the travel over a bed this procedure accepts: it must stay at or below scan-height {scan} - {depth_name} - {GUARD_MARGIN} = {} mm",
                fm(limit)
            ),
            format!(
                "lower `guard-height` to at most {} mm, or {}",
                fm(limit),
                room(h + depth + GUARD_MARGIN)
            ),
        ));
    }
    let needs = speeds.needs(offset);
    let worst = needs.iter().map(|n| g.slope_height(*n)).fold(0.0, f64::max);
    if worst > limit + 1e-9 {
        let default = if g.slope_origin.is_none() {
            format!(" (`guard-slope` is not set: {DEFAULT_GUARD_SLOPE_PCT} % is its default)")
        } else {
            String::new()
        };
        return Some((
            format!(
                "probing guard-slope {} %{default} cannot be covered at scan-height {scan}: with the nozzle {:.1} mm from the coil (eddy-probe `offset`), the X/Y travel at probing speed {} mm/s, Z homing's move to its xy-position at {} mm/s (its `xy-speed`) and the Z descent at {} mm/s, the travel guard must stop at {worst:.2} mm, above the {} mm (scan-height - {depth_name} - {GUARD_MARGIN}) at which it would already stop over a bed this procedure accepts",
                g.slope_pct,
                offset.0.hypot(offset.1),
                speeds.travel,
                speeds.homing,
                speeds.descent,
                fm(limit)
            ),
            format!(
                "{}, or lower `guard-slope` to at most {} % (what this scan-height covers)",
                room(worst + depth + GUARD_MARGIN),
                fm(TravelGuard::slope_cover(limit, &needs))
            ),
        ));
    }
    None
}

/// [`guard_problem`] as a config error prefixed by `who`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_guard(
    p: &ProbingConfig,
    offset: (f64, f64),
    speeds: GuardSpeeds,
    cal_height: f64,
    depth: (f64, &str),
    who: &str,
    o: &Origin,
    e: &mut Errs,
) {
    if let Some((m, help)) = guard_problem(p, offset, speeds, depth, cal_height) {
        let at = p
            .guard
            .slope_origin
            .as_ref()
            .or(p.guard.height_origin.as_ref())
            .or(p.height_origin.as_ref())
            .or(p.origin.as_ref())
            .unwrap_or(o);
        e.at(at, format!("{who}: {m}"), Some(help));
    }
}

/// The checks of the guard settings that need no procedure: only with an
/// eddy probe as the Z endstop; `guard-slope` needs a coil offset (with
/// the coil at the nozzle the slope adds only its rise over the stop
/// path, which the distance always covers: setting it would do nothing).
pub(crate) fn check_guard_settings(
    p: &ProbingConfig,
    eddy_offset: Option<(f64, f64)>,
    e: &mut Errs,
) {
    let g = &p.guard;
    if g.off
        && let Some(o) = &g.slope_origin
    {
        e.at(
            o,
            "probing: `guard-slope` with `guard-height \"off\"`: the travel guard is off",
            Some("remove `guard-slope`, or give `guard-height` a height (or remove it) to keep the guard on".into()),
        );
    }
    let Some(offset) = eddy_offset else {
        for (o, name) in [
            (&g.height_origin, "guard-height"),
            (&g.slope_origin, "guard-slope"),
        ] {
            if let Some(o) = o {
                e.at(
                    o,
                    format!("probing: `{name}` is for an eddy probe as the Z endstop; this Z endstop is not one"),
                    Some("the travel guard watches the eddy coil while the toolhead travels low over the bed; a switch probe has no travel guard".into()),
                );
            }
        }
        return;
    };
    if let Some(o) = &g.slope_origin
        && offset == (0.0, 0.0)
    {
        e.at(
            o,
            "probing: `guard-slope` needs the eddy probe's `offset`: the coil is at the nozzle (offset 0 0), so the bed under the nozzle is the bed the coil reads and a slope only adds its rise over the stop path, which the distance always covers",
            Some("set the coil centre minus nozzle in `eddy-probe { offset x=... y=... }`, or use `guard-height` alone".into()),
        );
    }
}

/// Switch probe: `lift` when not set, mm.
pub const DEFAULT_LIFT: f64 = 5.0;

/// Eddy probe: `scan-height` when not set, mm. Inside the reading window
/// of the default calibration (`calibrate { height 5 }`) for the default
/// depths (1 mm: 1.5..4), and the smallest height that keeps Z tilt's
/// travel clearance with the default `max-total-correction` 2 (2 + 1),
/// which with the travel guard on applies only where the guard does not
/// cover the racking (`docs/config.md` "Z tilt").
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
    /// Eddy probe: the travel guard (`guard-height`, `guard-slope`).
    pub guard: TravelGuard,
    /// Where each value was written (empty: defaults).
    pub spots: kiseki_kdl::Spots,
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
            guard: TravelGuard::default(),
            spots: kiseki_kdl::Spots::default(),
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
        spots: kiseki_kdl::Spots::new(ctx, node),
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
                "guard-height" => {
                    shape(ctx, c, 1, &[], false);
                    let v = arg(ctx, c, 0, "a height in mm or \"off\"")?;
                    recorder::enumeration(ctx, v, vec!["off".into()]);
                    if let Some(s) = v.value().as_string() {
                        if s != "off" {
                            ctx.err_help(
                                v.span().offset(),
                                format!("`guard-height` \"{s}\": expected a height in mm or \"off\""),
                                Some("`guard-height 1.5` stops a travel when the bed under the eddy coil comes within 1.5 mm; `guard-height \"off\"` turns the travel guard off"),
                            );
                            return None;
                        }
                        p.guard.off = true;
                    } else {
                        p.guard.height = Some(ranged_nonzero(ctx, c, 0.0, GUARD_HEIGHT_LIMIT)?);
                    }
                    p.guard.height_origin = Some(ctx.origin(c.span().offset()));
                }
                "guard-slope" => {
                    p.guard.slope_pct = ranged_nonzero(ctx, c, 0.0, GUARD_SLOPE_LIMIT_PCT)?;
                    p.guard.slope_origin = Some(ctx.origin(c.span().offset()));
                }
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
    // 1 nm of slack: the advice's bounds, rounded to 0.01 mm, load.
    (scan - depth < EDDY_MIN_CLEARANCE - 1e-9 || scan + depth > height + 1e-9).then(|| {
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
            // A load cell measures at the nozzle, at its own probe-speed.
            let load_cell = z.load_cell.is_some();
            if z.probe_offset.is_none() && !load_cell {
                e.at(
                    o,
                    format!("{who}: the Z axis has no `probe-offset`: give the probe's X/Y offset from the nozzle in `axis \"z\" {{ probe-offset x=... y=... }}` (0 0 if the probe is at the nozzle, e.g. Tap)"),
                    None,
                );
            }
            let lift = p.height.z();
            if !(z.min..=z.max).contains(&lift) || lift <= h.position {
                e.at(
                    p.height_origin.as_ref().unwrap_or(&po),
                    format!(
                        "probing: lift {} is not inside the Z limits {}..{} above the probe's trigger position {}",
                        lift, z.min, z.max, h.position
                    ),
                    None,
                );
            }
            if !load_cell && (p.probe_speed > z.max_velocity || p.probe_speed > h.speed) {
                e.at(
                    p.spots.get("probe-speed").unwrap_or(&po),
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
