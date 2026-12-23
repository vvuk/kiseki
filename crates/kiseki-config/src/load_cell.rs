// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `load-cell` node: a load cell read by an HX711 on a device
//! (`docs/load-cell.md`, `docs/config.md` "Load cell").
//!
//! ```kdl
//! load-cell "nozzle" from="toolhead:HX711" {
//!     direction "either"      // the sign of a press: positive, negative, either
//!     threshold 34000         // counts from the tare
//!     limit 150000            // counts either way: a force limit
//!     count 2                 // filtered samples past the threshold in a row
//!     tare-samples 8
//!     tare-spread 2000        // counts
//!     probe-speed 2           // mm/s
//!     probe-accel 50          // mm/s^2
//!     max-overtravel 0.3      // mm of Z travel before the stop
//! }
//! ```
//!
//! The rate is the board's (`rate-sps`): the chip's RATE pin is wired.
//! The probe speed is checked against it: the longest time from an event
//! at the nozzle to the stop of the Z motors ([`check_delay_s`]) times the
//! speed must not exceed `max-overtravel`.

use crate::ztilt::int;
use crate::{Errs, Origin, Ref, parse};
use kiseki_board::model::ResourceKind;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;
use kiseki_proto::{LOAD_CELL_STUCK_SAMPLES, LoadCellDirection, LoadCellGain};

const CHILDREN: &str = "gain, direction, threshold, limit, count, tare-samples, tare-spread, \
     probe-speed, probe-accel, max-overtravel, sample-delay";

/// `count` default.
pub const DEFAULT_COUNT: u8 = 2;
/// `tare-samples` default.
pub const DEFAULT_TARE_SAMPLES: u8 = 8;
/// `probe-accel` default, mm/s^2.
pub const DEFAULT_PROBE_ACCEL: f64 = 50.0;
/// `max-overtravel` default, mm.
pub const DEFAULT_MAX_OVERTRAVEL: f64 = 0.3;
/// Largest `threshold` and `limit` the device takes (`docs/load-cell.md`
/// "Arm").
const MAX_THRESHOLD: u32 = (1 << 24) - 1;
const MAX_LIMIT: u32 = (1 << 25) - 1;

/// A resolved `load-cell`.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadCellConfig {
    /// Name.
    pub name: String,
    /// Device index.
    pub device: usize,
    /// Index on the device (always 0: one per device).
    pub index: u8,
    /// Board resource name (the `load-cell` build option).
    pub resource: String,
    /// Conversions per second (the board's `rate-sps`).
    pub rate_sps: u16,
    /// Channel and gain (`gain`: `a128` default, `a64`, `b32`).
    pub gain: LoadCellGain,
    /// The sign of `filtered - tare` a press gives (`direction`).
    pub direction: LoadCellDirection,
    /// Trigger threshold, counts from the tare.
    pub threshold: u32,
    /// Force limit either way, counts from the tare.
    pub limit: u32,
    /// Filtered samples past the threshold in a row.
    pub count: u8,
    /// Samples averaged for the tare.
    pub tare_samples: u8,
    /// Largest spread of the tare samples, counts.
    pub tare_spread: u32,
    /// Approach speed, mm/s.
    pub probe_speed: f64,
    /// Approach acceleration, mm/s^2.
    pub probe_accel: f64,
    /// Allowed Z travel from an event at the nozzle to the stop, mm.
    pub max_overtravel: f64,
    /// The time from the force to a reading, s (`sample-delay`; default
    /// half a conversion period, an assumption until measured).
    pub sample_delay_s: f64,
    /// Where.
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawLoadCell {
    name: String,
    from: Option<Ref>,
    gain: LoadCellGain,
    direction: Option<LoadCellDirection>,
    threshold: Option<u32>,
    limit: Option<u32>,
    count: u8,
    tare_samples: u8,
    tare_spread: Option<u32>,
    probe_speed: Option<(f64, Origin)>,
    probe_accel: f64,
    max_overtravel: f64,
    sample_delay_s: Option<(f64, Origin)>,
    origin: Origin,
}

/// The sample delay assumed until it is measured, s: half a conversion
/// period (the HX711 datasheet gives no filter delay).
pub fn assumed_sample_delay_s(rate_sps: f64) -> f64 {
    0.5 / rate_sps.max(1.0)
}

/// Conversion periods the HX711 takes to settle after a step at its input
/// (datasheet 2009-06 p. 3, Table 2: 400 ms at 10 SPS, 50 ms at 80 SPS).
pub const SETTLING_PERIODS: f64 = 4.0;

/// The time a stop relayed through the host may take to reach a motor
/// device, s: the keepalive timeout a motor device enforces on a group
/// that spans devices (`kiseki_host::trigger::Keepalive`'s default; a test
/// holds them together). The relayed path has no tighter bound
/// (`docs/triggered-stops.md` "Stop paths"); past it the motor device stops
/// the group itself.
pub const RELAY_ALLOWANCE_S: f64 = 0.05;

/// The sample delay the speed check assumes, s: the larger of the
/// configured `sample-delay` and the chip's settling time
/// ([`SETTLING_PERIODS`]), since a filter that takes four periods to
/// settle may answer a ramp that late. Only for the check: samples are
/// back-dated by the configured delay.
pub fn worst_sample_delay_s(rate_sps: f64, sample_delay_s: f64) -> f64 {
    sample_delay_s.max(SETTLING_PERIODS / rate_sps.max(1.0))
}

/// The longest time, s, from an event at the nozzle to the stop of the Z
/// motors, which the probe speed is checked against: [`stop_delay_s`]
/// with the [`worst_sample_delay_s`], plus [`RELAY_ALLOWANCE_S`] when
/// `relayed` (a Z motor is on another device than the load cell, so its
/// stop goes through the host).
pub fn check_delay_s(rate_sps: f64, count: u8, sample_delay_s: f64, relayed: bool) -> f64 {
    stop_delay_s(
        rate_sps,
        count,
        worst_sample_delay_s(rate_sps, sample_delay_s),
    ) + if relayed { RELAY_ALLOWANCE_S } else { 0.0 }
}

/// The longest time, s, from an event at the nozzle to the device's stop
/// for a cell converting at `rate_sps` with the trigger's `count` and the
/// sample delay `sample_delay_s`, with the host's timing
/// (`kiseki_host::load_cell::config`: ready timeout three periods, stale
/// bound four periods plus 10 ms after the last read): the largest of the
/// trigger (`count + 1` periods plus the sample delay), a frozen value
/// (`LOAD_CELL_STUCK_SAMPLES` periods), a silent reader and no data-ready
/// (four periods). `kiseki_host::load_cell::stop_delay_s` computes the
/// same from a device configuration (a test holds them together).
pub fn stop_delay_s(rate_sps: f64, count: u8, sample_delay_s: f64) -> f64 {
    let p = 1.0 / rate_sps.max(1.0);
    let trigger = (1.0 + f64::from(count.max(1))) * p + sample_delay_s.max(0.0);
    let stuck = f64::from(LOAD_CELL_STUCK_SAMPLES) * p;
    let stale = 4.0 * p + 0.01;
    let ready = 4.0 * p;
    trigger.max(stuck).max(stale).max(ready)
}

fn counts(ctx: &mut Ctx<'_>, c: &KdlNode, hi: u32) -> Option<u32> {
    int(ctx, c, 1, hi)
}

pub(crate) fn load_cell(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawLoadCell> {
    let from = req(ctx, node, "from").and_then(|e| parse::reference(ctx, e));
    let mut r = RawLoadCell {
        name,
        from,
        gain: LoadCellGain::A128,
        direction: None,
        threshold: None,
        limit: None,
        count: DEFAULT_COUNT,
        tare_samples: DEFAULT_TARE_SAMPLES,
        tare_spread: None,
        probe_speed: None,
        probe_accel: DEFAULT_PROBE_ACCEL,
        max_overtravel: DEFAULT_MAX_OVERTRAVEL,
        sample_delay_s: None,
        origin: ctx.origin(node.span().offset()),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            ok = false;
            continue;
        }
        let v: Option<()> = (|| {
            match c.name().value() {
                "gain" => {
                    shape(ctx, c, 1, &[], false);
                    let e = arg(ctx, c, 0, "a gain")?;
                    r.gain = v_enum(
                        ctx,
                        e,
                        &[
                            ("a128", LoadCellGain::A128),
                            ("a64", LoadCellGain::A64),
                            ("b32", LoadCellGain::B32),
                        ],
                    )?;
                }
                "direction" => {
                    shape(ctx, c, 1, &[], false);
                    let e = arg(ctx, c, 0, "a direction")?;
                    r.direction = Some(v_enum(
                        ctx,
                        e,
                        &[
                            ("positive", LoadCellDirection::Positive),
                            ("negative", LoadCellDirection::Negative),
                            ("either", LoadCellDirection::Either),
                        ],
                    )?);
                }
                "threshold" => r.threshold = Some(counts(ctx, c, MAX_THRESHOLD)?),
                "limit" => r.limit = Some(counts(ctx, c, MAX_LIMIT)?),
                "count" => r.count = int(ctx, c, 1, 16)? as u8,
                "tare-samples" => r.tare_samples = int(ctx, c, 1, 64)? as u8,
                "tare-spread" => r.tare_spread = Some(counts(ctx, c, MAX_THRESHOLD)?),
                "probe-speed" => {
                    r.probe_speed = Some((
                        ranged_nonzero(ctx, c, 0.0, 50.0)?,
                        ctx.origin(c.span().offset()),
                    ))
                }
                "probe-accel" => r.probe_accel = ranged_nonzero(ctx, c, 0.0, 10_000.0)?,
                "max-overtravel" => r.max_overtravel = ranged_nonzero(ctx, c, 0.0, 5.0)?,
                "sample-delay" => {
                    r.sample_delay_s =
                        Some((ranged(ctx, c, 0.0, 1.0)?, ctx.origin(c.span().offset())))
                }
                _ => {
                    unknown_child(ctx, "load-cell", c, CHILDREN);
                    return None;
                }
            }
            Some(())
        })();
        ok &= v.is_some();
    }
    let at = node.span().offset();
    // A child that is present but refused has its own error already.
    let present = |what: &str| children(node).iter().any(|c| c.name().value() == what);
    let mut need = |what: &str, missing: bool, help: &str| {
        if missing && !present(what) {
            ctx.err_help(
                at,
                format!("load-cell `{}` needs `{what}`", r.name),
                Some(help.to_string()),
            );
            ok = false;
        }
    };
    need(
        "threshold",
        r.threshold.is_none(),
        "the trigger force in counts from the tare: well above the noise at rest, e.g. `threshold 34000`",
    );
    need(
        "limit",
        r.limit.is_none(),
        "a force limit in counts either way, above the threshold: it stops the nozzle if `direction` is wrong",
    );
    need(
        "tare-spread",
        r.tare_spread.is_none(),
        "the largest spread of the tare samples at rest, counts (a few times the noise)",
    );
    need(
        "probe-speed",
        r.probe_speed.is_none(),
        "the approach speed, mm/s: slow enough that the travel before the stop stays within `max-overtravel`",
    );
    need(
        "direction",
        r.direction.is_none(),
        "the sign of the reading when the nozzle is pressed: `positive`, `negative`, or `either` until measured",
    );
    ok.then_some(r)
}

/// Free-air readings the contact fit needs before the contact (the
/// host's `FitLimits::for_threshold` `min_free`).
pub const FIT_MIN_FREE: u32 = 4;

/// Longest rounding of the knee the contact fit allows for, in readings
/// (the host's `load_cell::MAX_ROUNDING_STEPS`).
pub const FIT_MAX_ROUNDING: u32 = 4;

/// Readings at speed an approach needs before the contact: the free ones,
/// and the half of the rounding before the contact, which carries force
/// already.
pub const READINGS_BEFORE_CONTACT: u32 = FIT_MIN_FREE + FIT_MAX_ROUNDING / 2;

/// How much more than [`min_free_travel`] a load-cell approach's start
/// must leave between it and the expected contact: a quarter to spare for
/// the contact's scatter and the bed's height under the start.
pub const FREE_TRAVEL_SPARE: f64 = 1.25;

/// The least travel from the start of a load-cell approach of `c` to its
/// contact, mm: the acceleration to `speed` (both within the limits
/// `max_velocity` and `max_accel` of the move) plus
/// [`READINGS_BEFORE_CONTACT`] readings at that speed. Closer, the fit
/// refuses the contact (`docs/load-cell.md` "Homing and probing").
pub fn min_free_travel(c: &LoadCellConfig, speed: f64, max_velocity: f64, max_accel: f64) -> f64 {
    let v = speed.min(max_velocity);
    let a = c.probe_accel.min(max_accel).max(1e-9);
    v * v / (2.0 * a) + f64::from(READINGS_BEFORE_CONTACT) * v / f64::from(c.rate_sps.max(1))
}

/// The saved data block of a measured `sample-delay` for load cell `name`
/// (`crate::saved_data::save`): the cell's node, guarded by `depends-on`
/// it, so a block left behind by a renamed or removed cell is skipped
/// with a warning instead of making a bare `load-cell` node.
pub fn saved_block(name: &str, sample_delay_s: f64) -> String {
    let mut node = KdlNode::new("load-cell");
    node.push(kiseki_kdl::kdl::KdlEntry::new(name.to_string()));
    let id = kiseki_kdl::effective::plain(&node);
    format!("{id} {{\n    depends-on {id}\n    sample-delay {sample_delay_s:.6}\n}}\n")
}

/// Resolve the `load-cell` nodes against the boards: one per device, and
/// the probe speed against the board's rate. `z_devices` are the devices
/// of the Z motors: a cell on another device stops them through the host.
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    z_devices: &[usize],
    raw: Vec<RawLoadCell>,
    e: &mut Errs,
) -> Vec<LoadCellConfig> {
    let mut out: Vec<LoadCellConfig> = Vec::new();
    for r in raw {
        let Some(o) = &r.from else { continue };
        let Some(di) = find_dev(e, o) else { continue };
        let board = &devices[di].board;
        let list: Vec<&str> = board
            .resources
            .iter()
            .filter(|x| matches!(x.kind, ResourceKind::LoadCell(_)))
            .map(|x| x.name.as_str())
            .collect();
        let help = || {
            if list.is_empty() {
                format!("board `{}` has no load-cell", board.id)
            } else {
                format!(
                    "{}load cells on this board: {}",
                    did_you_mean(&o.resource, list.iter().copied()),
                    list.join(", ")
                )
            }
        };
        let Some(res) = board.resource(&o.resource) else {
            e.at(
                &o.origin,
                format!(
                    "board `{}` has no load-cell `{}`{}",
                    board.id,
                    o.resource,
                    board.found(&o.resource)
                ),
                Some(help()),
            );
            continue;
        };
        let ResourceKind::LoadCell(lc) = &res.kind else {
            e.at(
                &o.origin,
                format!(
                    "`{}:{}` is {}, not a load-cell",
                    o.device,
                    o.resource,
                    kiseki_kdl::a_kind(res.kind.node_type())
                ),
                Some(help()),
            );
            continue;
        };
        if let Some(prev) = out.iter().find(|x| x.device == di) {
            e.at(
                &r.origin,
                format!(
                    "load-cell `{}`: device `{}` already reads load-cell `{}`: one per device",
                    r.name, devices[di].name, prev.name
                ),
                None,
            );
            continue;
        }
        let (Some(threshold), Some(limit), Some(tare_spread), Some((speed, speed_at)), Some(dir)) = (
            r.threshold,
            r.limit,
            r.tare_spread,
            r.probe_speed.clone(),
            r.direction,
        ) else {
            continue;
        };
        if limit <= threshold {
            e.at(
                &r.origin,
                format!(
                    "load-cell `{}`: `limit` {limit} must be above `threshold` {threshold}",
                    r.name
                ),
                None,
            );
            continue;
        }
        if tare_spread >= threshold {
            e.at(
                &r.origin,
                format!(
                    "load-cell `{}`: `tare-spread` {tare_spread} must be below `threshold` {threshold}",
                    r.name
                ),
                Some("a tare spread at the threshold lets the force move by a trigger while the tare is taken: a few times the noise at rest".into()),
            );
            continue;
        }
        let rate = f64::from(lc.rate_sps);
        let sample_delay_s = r
            .sample_delay_s
            .as_ref()
            .map_or(assumed_sample_delay_s(rate), |d| d.0);
        let relayed = z_devices.iter().any(|&d| d != di);
        let delay = check_delay_s(rate, r.count, sample_delay_s, relayed);
        let travel = speed * delay;
        if travel > r.max_overtravel * (1.0 + 1e-9) {
            e.at(
                &speed_at,
                format!(
                    "load-cell `{}`: at probe-speed {speed} mm/s the Z axis can move {travel:.2} mm in the {:.0} ms before it stops, more than max-overtravel {} mm",
                    r.name,
                    delay * 1000.0,
                    r.max_overtravel
                ),
                Some(format!(
                    "set probe-speed to {:.2} or less, or raise max-overtravel{}",
                    (r.max_overtravel / delay * 100.0 + 1e-9).floor() / 100.0,
                    r.sample_delay_s.as_ref().map_or(String::new(), |(d, o)| format!(
                        "; the time counts `sample-delay` {:.2} ms, written at {o} (a calibration's when that is the saved data)",
                        d * 1000.0
                    ))
                )),
            );
            continue;
        }
        out.push(LoadCellConfig {
            name: r.name.clone(),
            device: di,
            index: 0,
            resource: res.name.clone(),
            rate_sps: lc.rate_sps,
            gain: r.gain,
            direction: dir,
            threshold,
            limit,
            count: r.count,
            tare_samples: r.tare_samples,
            tare_spread,
            probe_speed: speed,
            probe_accel: r.probe_accel,
            max_overtravel: r.max_overtravel,
            sample_delay_s,
            origin: r.origin.clone(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stop_delay_follows_the_rate() {
        // 80 SPS, count 2, half a period of delay: a frozen value (6
        // periods, 75 ms) is the longest; 10 SPS: 600 ms.
        let d = stop_delay_s(80.0, 2, assumed_sample_delay_s(80.0));
        assert!((d - 0.075).abs() < 1e-12, "{d}");
        let d = stop_delay_s(10.0, 2, assumed_sample_delay_s(10.0));
        assert!((d - 0.6).abs() < 1e-12, "{d}");
        // A long count and a long delay: the trigger decides.
        let d = stop_delay_s(80.0, 8, 0.05);
        assert!((d - (9.0 / 80.0 + 0.05)).abs() < 1e-12, "{d}");
    }

    #[test]
    fn the_check_takes_the_settling_time_and_the_relay() {
        // 80 SPS, count 2, half a period configured: the check assumes
        // four periods of delay (7 periods, 87.5 ms), plus 50 ms relayed.
        let half = assumed_sample_delay_s(80.0);
        let d = check_delay_s(80.0, 2, half, false);
        assert!((d - 0.0875).abs() < 1e-12, "{d}");
        let d = check_delay_s(80.0, 2, half, true);
        assert!((d - 0.1375).abs() < 1e-12, "{d}");
        // A longer measured delay counts as it is.
        let d = check_delay_s(80.0, 8, 0.1, false);
        assert!((d - (9.0 / 80.0 + 0.1)).abs() < 1e-12, "{d}");
        // 10 SPS: the trigger, 3 + 4 periods = 700 ms.
        let d = check_delay_s(10.0, 2, assumed_sample_delay_s(10.0), false);
        assert!((d - 0.7).abs() < 1e-12, "{d}");
    }
}
