// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `heater` and `fan` nodes (docs/config.md, "Heaters and fans"):
//! parsing, resolution against the board files and validation, including
//! the sensor-resolution warnings.

use crate::{DeviceConfig, Errs, Origin, Ref, parse};
use kiseki_board::model::ResourceKind;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;
use kiseki_thermal::pid::PidGains;
use kiseki_thermal::sensor::{Curve, Divider};

/// ADC resolution assumed for config-time checks (the device reports its
/// own at bring-up, which the machine uses).
pub const CHECK_ADC_BITS: u8 = 12;
/// Conversions per report assumed for config-time checks.
pub const CHECK_OVERSAMPLE: u8 = 16;
/// Warn when one ADC code is worth more than this many °C at `max-temp`.
pub const RESOLUTION_WARN_C: f64 = 1.0;

const HEATER_CHILDREN: &str = "kind, sensor-type, min-temp, max-temp, max-target, max-power, wattage, \
     pwm-period-ms, control, runaway";
const FAN_CHILDREN: &str = "max-power, heater, on-above, on-duty, with-motors, cool";
const COOL_CHILDREN: &str =
    "target, min-temp, min-duty, max-duty, hysteresis, kick, fault-duty, max-temp";
const SENSOR_CHILDREN: &str = "sensor-type, min-temp, max-temp";
const LED_CHILDREN: &str = "default, max-power";
const BANG_BANG_CHILDREN: &str = "hysteresis, lead";
const MODEL_CHILDREN: &str = "gain, time-constant, dead-time, fan-loss, fan, response, ambient";
const PID_CHILDREN: &str = "kp, ki, kd";
/// Largest `kp`, `ki` and `kd`. The relay calibration gives at most
/// about 0.6, and small ki and kd; gains for a duty of 0..255 are far above and
/// would make the control a bang-bang without hysteresis.
const PID_MAX: (f64, f64, f64) = (2.0, 1.0, 100.0);
const WITH_MOTORS_CHILDREN: &str = "steppers, duty, idle-duty, off-delay";
/// Shortest `stuck-grace` accepted, s: it is also the rate rule's window,
/// and a window of a few samples never sees a rise (review of ksk-mxbp).
pub const MIN_STUCK_GRACE: f64 = 10.0;
/// Device reports (and safety checks) per second: fw-core's `REPORT_HZ`.
/// `stuck-time`'s upper end is the device cap in reports at this rate;
/// the machine clamps the converted count to the cap whatever the rate.
pub const DEVICE_REPORTS_PER_S: f64 = 4.0;
/// "Stuck on" rate rule: `stuck-grace` (its window) at most this many
/// seconds per °C of `stuck-rise`, i.e. the rule faults only on a rise
/// faster than 10 °C/min, the bed default's rate (hotend 30 °C/min). An
/// idle heater warmed from outside climbs slower: an enclosure warming
/// about 1 °C/min; a step of the surroundings of ΔT faults it only if
/// ΔT (1 - e^(-window/τ)) reaches `stuck-rise`, and a nozzle warmed 15 °C
/// by the bed (τ 90 s, the simulated small hotend) faulted with 12 s per
/// °C, not with 6 (`tests/runaway_corners.rs`).
pub const STUCK_MAX_S_PER_C: f64 = 6.0;
/// Model control, (hotend, bed): the model divergence window (the longer
/// of `heating-window` and 2 x dead-time) at most this many seconds per °C
/// of `stuck-rise`. The rule compares the measured rise with the model's,
/// which cools towards the model's `ambient`; a hotend in a room 13 °C
/// warmer than that, warmed 15 °C more by the bed, faulted with a window
/// of 6 s per °C on the simulated small hotend, not with 4 (beds: none up
/// to 12). The defaults (20 s, bed 60 s, for 10 °C) are inside.
pub const MODEL_MAX_S_PER_C: (f64, f64) = (4.0, 12.0);
/// "Not heating" and the device runaway rule, (hotend, bed): `S` s per
/// °C of rise and a lag allowance `L` s. The window must be at least
/// `max(S x rise, L + S / 2 x rise)` ([`heating_min_window`]). `S x rise`
/// keeps the demanded rate at or below the default's (2 °C per 20 s, bed
/// 60 s): a heater heating slower at full power, as a bed does close to
/// its target, trips a stricter rule. `L + S / 2 x rise` leaves room for
/// the reading to keep falling for the sensor's lag after a switch-on (a
/// bed held by bang-bang: 5-10 s), which a short window at the default's
/// rate does not (1 °C in 30 s tripped a healthy simulated bed). The
/// defaults sit on both lines. `tests/runaway_corners.rs` walks the bound
/// on simulated plants (see there for what it models).
pub const HEATING_WINDOW_BOUND: [(f64, f64); 2] = [(10.0, 10.0), (30.0, 30.0)];

/// Shortest window, s, accepted for a rise of `rise` °C per window
/// ([`HEATING_WINDOW_BOUND`]; `bed_like`: [`HeaterKind::bed_like`]).
pub fn heating_min_window(bed_like: bool, rise: f64) -> f64 {
    let (lag, spc) = HEATING_WINDOW_BOUND[usize::from(bed_like)];
    (spc * rise).max(lag + spc / 2.0 * rise)
}

/// Largest rise, °C, accepted with a window of `window` s (the inverse of
/// [`heating_min_window`]).
pub fn heating_max_rise(bed_like: bool, window: f64) -> f64 {
    let (lag, spc) = HEATING_WINDOW_BOUND[usize::from(bed_like)];
    (window / spc).min(2.0 * (window - lag) / spc)
}

/// Tolerance of the bounds between keys: a value written at the bound
/// (stuck-rise 10.1, stuck-grace 121.2) is accepted despite rounding.
const BOUND_EPS: f64 = 1e-9;

/// `v` rounded to 0.1 upwards (a suggested minimum), past rounding noise.
fn up01(v: f64) -> f64 {
    (v * 10.0 - 1e-6).ceil() / 10.0
}

/// `v` rounded to 0.1 downwards (a suggested maximum).
fn down01(v: f64) -> f64 {
    (v * 10.0 + 1e-6).floor() / 10.0
}

/// Whether `v` is inside the range of runaway key `key`
/// ([`RUNAWAY_BOUNDS`]).
fn in_range(key: &str, v: f64) -> bool {
    RUNAWAY_BOUNDS
        .iter()
        .find(|b| b.0 == key)
        .is_some_and(|b| v >= b.1 - BOUND_EPS && v <= b.2 + BOUND_EPS)
}

/// A suggestion "`key` at least/at most v unit", only when `v` is a value
/// the key accepts (a help text never suggests a refused value).
fn suggest(key: &str, least: bool, v: f64, unit: &str) -> Option<String> {
    in_range(key, v).then(|| {
        format!(
            "`{key}` at {} {v} {unit}",
            if least { "least" } else { "most" }
        )
    })
}

/// "use A or B" over the suggestions that exist; without any, no single
/// key fixes it.
fn use_one_of(opts: Vec<Option<String>>) -> String {
    let o: Vec<String> = opts.into_iter().flatten().collect();
    if o.is_empty() {
        "no value of these keys alone fits their ranges: change the other keys of the rule (a smaller rise or a shorter window elsewhere)".into()
    } else {
        format!("use {}", o.join(" or "))
    }
}

/// "Temperature lost": the rule's threshold at `max-target`
/// (`max-target` - `hold-band`) is at least this, °C, so a lost heater
/// cooling to room temperature crosses it.
pub const HOLD_LIVE_ABOVE: f64 = 30.0;
/// "Temperature lost" with bang-bang control: `hold-band` at least the
/// hysteresis plus this, °C (the reading dips below `target - hysteresis`
/// by the sensor's lag: under 1 °C on the simulated beds and hotends).
pub const HOLD_HYSTERESIS_MARGIN: f64 = 2.0;
/// `wattage` of a heater without one, W: a common hotend cartridge.
pub const DEFAULT_WATTAGE: f64 = 50.0;
/// Bang-bang hysteresis of a heater without `control`, °C.
const DEFAULT_HYSTERESIS: f64 = 2.0;

/// Bounds of every `runaway` key (K-402), inclusive: key, lowest, highest,
/// unit, and why (the help of the refusal). Each range keeps its rule
/// able to fire and keeps it from firing on a healthy or idle heater;
/// values outside switched a host rule off, delayed it past use or
/// tripped a healthy heater. Cross-key bounds are checked at resolution:
/// `hold-band` against `max-target` and the bang-bang hysteresis,
/// `stuck-rise` per `stuck-grace` (and per model window), the rise per
/// window of "not heating" and the device rule, `passive-ceiling` at most
/// `max-temp` - `stuck-rise`, `jump` within a quarter of the ADC's scale.
pub const RUNAWAY_BOUNDS: &[(&str, f64, f64, &str, &str)] = &[
    (
        "heating-window",
        12.5,
        600.0,
        "s",
        "the \"not heating\" window: shorter trips on a healthy heater's lag at switch-on (12.5 s is the shortest for the smallest rise; a bed needs 37.5 s), longer lets a heater run at full power for over 10 minutes before the host's rule sees it",
    ),
    (
        "heating-rise",
        0.5,
        50.0,
        "°C",
        "the rise \"not heating\" needs per window: at 0 any wobble of the reading restarts the window and the rule never fires",
    ),
    (
        "hold-band",
        2.0,
        30.0,
        "°C",
        "how far below a reached target \"temperature lost\" starts counting: below 2 °C a healthy hold trips it; above 30 °C the threshold of a low target (a 60 °C bed) is at room temperature and the rule never counts",
    ),
    (
        "hold-time",
        5.0,
        600.0,
        "s",
        "how long \"temperature lost\" waits below the band: shorter trips on a disturbance, longer lets a lost heater run for over 10 minutes before the host's rule sees it",
    ),
    (
        "stuck-rise",
        10.0,
        50.0,
        "°C",
        "the rise with the heater off that the \"stuck on\" rules fault on: an idle nozzle warmed by the bed rises about 10 °C, so a smaller rise faults it; above 50 °C they come late",
    ),
    (
        "stuck-grace",
        MIN_STUCK_GRACE,
        300.0,
        "s",
        "also the window of the \"stuck on\" rate rule: a shorter window never sees a rise of `stuck-rise`, which would switch the rule off; a longer one delays all three rules, and above 300 s no accepted `stuck-rise` (at most 50 °C, 6 s per °C) goes with it",
    ),
    (
        "passive-ceiling",
        60.0,
        500.0,
        "°C",
        "the hottest the surroundings make the heater while it is off, with a margin: an open printer in a warm room (35 °C) with the nozzle warmed up to 15 °C by the bed reaches 50 °C, and a ceiling at that temperature faults it on sensor noise, so the lowest is 10 °C above; an enclosure needs more (the default is 75); it is also at most max-temp - stuck-rise",
    ),
    (
        "device-window",
        12.5,
        kiseki_proto::MAX_RUNAWAY_WINDOW_MS as f64 / 1000.0,
        "s",
        "the device's own runaway window: shorter trips on a healthy heater's lag at switch-on, as the host's `heating-window`; the device refuses anything longer",
    ),
    (
        "device-rise",
        0.5,
        12.0,
        "°C",
        "the rise the device's runaway rule needs per window: at 0 it never fires; more than 12 °C needs a longer `device-window` than the device's 120 s",
    ),
    (
        "jump",
        5.0,
        100.0,
        "°C",
        "the largest change between two 250 ms reports: a small hotend heating at full power moves up to about 2 °C per report, so below 5 °C a healthy heat-up can trip it; above 100 °C a loose contact goes unseen",
    ),
    (
        "stuck-time",
        10.0,
        kiseki_proto::MAX_STUCK_REPORTS as f64 / DEVICE_REPORTS_PER_S,
        "s",
        "how long a bit-identical reading with the heater on is a frozen ADC: shorter can catch a quiet ADC at a steady hold; it cannot be off, and the device counts at most 2400 reports of 250 ms",
    ),
];

/// The `runaway` children, for the unknown-key message.
fn runaway_children() -> String {
    RUNAWAY_BOUNDS
        .iter()
        .map(|b| b.0)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The field of `r` that runaway key `key` sets (`None`: not a key of
/// [`RUNAWAY_BOUNDS`]; a test pins that every key has one).
pub fn runaway_slot<'a>(r: &'a mut RunawayConfig, key: &str) -> Option<&'a mut f64> {
    Some(match key {
        "heating-window" => &mut r.heating_window,
        "heating-rise" => &mut r.heating_rise,
        "hold-band" => &mut r.hold_band,
        "hold-time" => &mut r.hold_time,
        "stuck-rise" => &mut r.stuck_rise,
        "stuck-grace" => &mut r.stuck_grace,
        "passive-ceiling" => &mut r.passive_ceiling,
        "device-window" => &mut r.device_window,
        "device-rise" => &mut r.device_rise,
        "jump" => &mut r.jump,
        "stuck-time" => &mut r.stuck_time,
        _ => return None,
    })
}

/// How a heater is controlled.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlConfig {
    /// Bang-bang with hysteresis (°C, half band).
    BangBang {
        /// Half band, °C.
        hysteresis: f64,
        /// Predictive switch-off horizon, s: off once `temp + rate x lead`
        /// reaches `target + hysteresis` (`None`: 5 s for a hotend, else 0).
        lead: Option<f64>,
    },
    /// Model-based controller with an identified model.
    Model {
        /// °C rise at full power.
        gain: f64,
        /// s.
        time_constant: f64,
        /// s.
        dead_time: f64,
        /// Fraction of extra loss at full fan.
        fan_loss: f64,
        /// The fan whose duty enters the model.
        fan: Option<String>,
        /// Closed-loop time constant, s.
        response: f64,
        /// Ambient the model refers to, °C (calibration records it;
        /// default 22). Set it for an enclosure.
        ambient: f64,
    },
    /// PID on the measured temperature, gains for a duty of 0..1.
    Pid {
        /// Duty per °C.
        kp: f64,
        /// Duty per °C and second.
        ki: f64,
        /// Duty per °C/s.
        kd: f64,
    },
}

impl ControlConfig {
    /// Whether every measured value of `want` is in force in `self`. A
    /// model's `response` is the user's, and its fan counts only when
    /// `want` names one.
    pub(crate) fn holds(&self, want: &ControlConfig) -> bool {
        match (self, want) {
            (
                ControlConfig::Model { fan, response, .. },
                ControlConfig::Model { fan: wanted, .. },
            ) => {
                let mut w = want.clone();
                if let ControlConfig::Model {
                    fan: f,
                    response: r,
                    ..
                } = &mut w
                {
                    *r = *response;
                    if wanted.is_none() {
                        f.clone_from(fan);
                    }
                }
                *self == w
            }
            _ => self == want,
        }
    }
}

/// One node from `text`, read by the config's own parser `read`; its
/// errors as text.
pub(crate) fn one_node<T>(
    text: &str,
    read: impl Fn(&mut Ctx<'_>, &KdlNode) -> Option<T>,
) -> Result<T, String> {
    let doc = kiseki_kdl::parse_kdl(text).map_err(|e| format!("{text}: {}", e.message()))?;
    let mut ctx = Ctx::new(std::path::Path::new("result"), text);
    let got = doc.nodes().first().and_then(|n| read(&mut ctx, n));
    match got {
        Some(v) if ctx.errors.is_empty() => Ok(v),
        _ => Err(ctx
            .errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("; ")),
    }
}

/// The control of a `control` node's text, within the config's ranges.
pub(crate) fn control_from_text(text: &str) -> Result<ControlConfig, String> {
    one_node(text, control)
}

/// The saved data block of a calibrated `control` (its KDL text) for
/// `heater` (`crate::saved_data::save`): the heater's node, guarded by
/// `depends-on` it and on the fan the control names, so that a block left
/// behind by a renamed heater or fan is skipped with a warning.
pub(crate) fn saved_block(heater: &str, control: &str, fan: Option<&str>) -> String {
    let id = |ty: &str, name: &str| {
        let mut n = KdlNode::new(ty);
        n.push(kiseki_kdl::kdl::KdlEntry::new(name.to_string()));
        kiseki_kdl::effective::plain(&n)
    };
    let h = id("heater", heater);
    let mut s = format!("{h} {{\n    depends-on {h}\n");
    if let Some(f) = fan {
        s.push_str(&format!("    depends-on {}\n", id("fan", f)));
    }
    s + &format!("    {control}\n}}\n")
}

/// Runaway rule numbers (host rules in °C, device rule converted to raw
/// units by the machine).
#[derive(Clone, Debug, PartialEq)]
pub struct RunawayConfig {
    /// Host "not heating" window, s.
    pub heating_window: f64,
    /// Host "not heating" rise, °C.
    pub heating_rise: f64,
    /// Host "temperature lost" band, °C.
    pub hold_band: f64,
    /// Host "temperature lost" time, s.
    pub hold_time: f64,
    /// Host "stuck on" rise, °C.
    pub stuck_rise: f64,
    /// Host "stuck on" settling time and rate window, s (at least
    /// [`MIN_STUCK_GRACE`]).
    pub stuck_grace: f64,
    /// Host "stuck on" passive ceiling, °C: the hottest the surroundings can
    /// make the heater; at most `max-temp` - `stuck_rise`.
    pub passive_ceiling: f64,
    /// Device runaway window, s (backstop; longer than the host's).
    pub device_window: f64,
    /// Device runaway rise, °C (converted at the least sensitive point).
    pub device_rise: f64,
    /// Device jump limit per report, °C (converted at the most sensitive
    /// point).
    pub jump: f64,
    /// Device stuck-reading time, s (never off).
    pub stuck_time: f64,
}

impl RunawayConfig {
    fn defaults(kind: HeaterKind) -> Self {
        let m = if kind.bed_like() {
            kiseki_thermal::monitor::MonitorParams::bed()
        } else {
            kiseki_thermal::monitor::MonitorParams::hotend()
        };
        Self {
            heating_window: m.heating_window,
            heating_rise: m.heating_rise,
            hold_band: m.hold_band,
            hold_time: m.hold_time,
            stuck_rise: m.stuck_rise,
            stuck_grace: m.stuck_grace,
            passive_ceiling: m.passive_ceiling,
            device_window: m.heating_window * 1.5,
            device_rise: 2.0,
            jump: 20.0,
            stuck_time: 60.0,
        }
    }
}

/// A board resource on a device: (device index, firmware index, name).
#[derive(Clone, Debug, PartialEq)]
pub struct ThermalRef {
    /// Device index in the config.
    pub device: usize,
    /// Firmware index (heater, fan or ADC channel).
    pub index: u8,
    /// Board resource name.
    pub name: String,
}

/// What a heater heats (`kind`; user decision 2026-12-14, K-792). It
/// picks the safety defaults: the hotend's for `Hotend`, the bed's for
/// every other kind ([`HeaterKind::bed_like`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaterKind {
    /// The bed; at most one per config.
    Bed,
    /// A hotend (nozzle heater).
    Hotend,
    /// A chamber heater.
    Chamber,
    /// Anything else.
    Other,
}

impl HeaterKind {
    /// Every kind, in the order the config names them.
    pub const ALL: [HeaterKind; 4] = [Self::Bed, Self::Hotend, Self::Chamber, Self::Other];

    /// The name in the config (`"bed"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bed => "bed",
            Self::Hotend => "hotend",
            Self::Chamber => "chamber",
            Self::Other => "other",
        }
    }

    /// The kind named `s` in the config.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The kind of a heater without `kind`: from its name exactly
    /// (`bed`, `hotend`, `chamber`), else `Other`.
    pub fn from_name(name: &str) -> Self {
        Self::parse(name).unwrap_or(Self::Other)
    }

    /// Takes the bed's safety defaults and bounds: every kind but
    /// `Hotend`.
    pub fn bed_like(self) -> bool {
        self != Self::Hotend
    }
}

/// A heater.
#[derive(Clone, Debug)]
pub struct HeaterConfig {
    /// Name (`"hotend"`, `"bed"`).
    pub name: String,
    /// Output (board `heater`).
    pub output: ThermalRef,
    /// Sensor (board `thermistor`), on the same device.
    pub sensor: ThermalRef,
    /// Sensor type as written.
    pub sensor_type: String,
    /// Sensor curve.
    pub curve: Curve,
    /// Effective pull-up, Ω (jumpers applied).
    pub pullup: f64,
    /// Series resistance in the sensor leg, Ω.
    pub series: f64,
    /// Below: sensor fault (open NTC reads very cold). °C.
    pub min_temp: f64,
    /// Hard limit, °C: the device shuts the heater down at it.
    pub max_temp: f64,
    /// Highest target the host accepts, °C; strictly below `max_temp`.
    pub max_target: f64,
    /// Largest duty, 0..1.
    pub max_power: f64,
    /// What it draws at duty 1, W (`wattage`): how much duty the filament
    /// takes in the runaway rules that use the model.
    pub wattage: f64,
    /// Time-proportioning period, ms.
    pub pwm_period_ms: u16,
    /// Extrusion allowed from this temperature: the `min-extrude-temp`
    /// of the extruder whose toolhead names this heater (set by the
    /// loader); `None` for every other heater.
    pub min_extrude_temp: Option<f64>,
    /// Control.
    pub control: ControlConfig,
    /// Runaway numbers.
    pub runaway: RunawayConfig,
    /// What it heats (`kind`, or from the name); picks the defaults.
    pub kind: HeaterKind,
    /// Where.
    pub origin: Origin,
}

impl HeaterConfig {
    /// The divider for a device ADC (`bits`, conversions per report).
    pub fn divider(&self, bits: u8, oversample: u8) -> Divider {
        Divider {
            curve: self.curve.clone(),
            pullup: self.pullup,
            series: self.series,
            bits,
            oversample,
        }
    }
}

/// A fan.
#[derive(Clone, Debug)]
pub struct FanConfig {
    /// Name.
    pub name: String,
    /// Output (board `pwm-output`).
    pub output: ThermalRef,
    /// Largest duty, 0..1: a hard limit on every path, the heater link
    /// included. Every other duty of the fan is a fraction of it.
    pub max_power: f64,
    /// Heater-linked: held at least at `on_duty` while this heater is at
    /// or above the temperature (host rule; the device enforces it too
    /// when the heater's sensor is on the fan's device).
    pub heater: Option<(String, f64)>,
    /// `on-duty`: the duty a heater-linked fan is held at above
    /// `on-above`, a fraction of `max_power` above 0 up to 1 (default 1;
    /// 1 without `heater`).
    pub on_duty: f64,
    /// Motor-linked (`with-motors`): runs while a stepper is enabled.
    pub motors: Option<MotorFan>,
    /// Temperature-controlled (`cool`): keeps a sensor below a target.
    pub cool: Option<CoolFan>,
    /// Where.
    pub origin: Origin,
}

impl FanConfig {
    /// What sets this fan's duty instead of the user (`None`: a manual
    /// fan, set by M106 / `set_fan`). A heater-linked fan stays manual
    /// below its threshold.
    pub fn bound(&self) -> Option<&'static str> {
        if self.motors.is_some() {
            Some("`with-motors`")
        } else if self.cool.is_some() {
            Some("`cool`")
        } else {
            None
        }
    }
}

/// A fan that follows the motors' enable state (`with-motors`), e.g. an
/// electronics-bay fan cooling the stepper drivers.
#[derive(Clone, Debug, PartialEq)]
pub struct MotorFan {
    /// The steppers watched (never empty; default: every stepper): the
    /// fan runs while any of them is enabled.
    pub steppers: Vec<String>,
    /// Duty while enabled, 0..1 (scaled by `max-power`).
    pub duty: f64,
    /// Duty otherwise, 0..1.
    pub idle_duty: f64,
    /// Seconds the fan keeps `duty` after the last stepper is released.
    pub off_delay: f64,
}

/// A fan that keeps a temperature sensor at or below a target (`cool`):
/// the law is `kiseki_thermal::cooling`.
#[derive(Clone, Debug, PartialEq)]
pub struct CoolFan {
    /// The `temperature-sensor` or heater whose reading is held down.
    pub sensor: String,
    /// The law's numbers.
    pub params: kiseki_thermal::cooling::CoolingParams,
}

/// A temperature sensor without a heater (`temperature-sensor`): a board
/// thermistor input read for display and for `cool` fans.
#[derive(Clone, Debug)]
pub struct SensorConfig {
    /// Name.
    pub name: String,
    /// Input (board `thermistor`).
    pub sensor: ThermalRef,
    /// Sensor type as written.
    pub sensor_type: String,
    /// Sensor curve.
    pub curve: Curve,
    /// Effective pull-up, Ω (jumpers applied).
    pub pullup: f64,
    /// Series resistance in the sensor leg, Ω.
    pub series: f64,
    /// A reading below is a sensor fault (open NTC), °C.
    pub min_temp: f64,
    /// A reading above is a sensor fault (shorted NTC), °C.
    pub max_temp: f64,
    /// Where.
    pub origin: Origin,
}

impl SensorConfig {
    /// The divider for a device ADC (`bits`, conversions per report).
    pub fn divider(&self, bits: u8, oversample: u8) -> Divider {
        Divider {
            curve: self.curve.clone(),
            pullup: self.pullup,
            series: self.series,
            bits,
            oversample,
        }
    }
}

/// A single-colour LED or LED strip on a PWM output (`led`): on,
/// off and brightness by the output's PWM.
#[derive(Clone, Debug)]
pub struct LedConfig {
    /// Name.
    pub name: String,
    /// Output (a switched, PWM-capable board output).
    pub output: ThermalRef,
    /// Brightness applied when the host connects, 0..1.
    pub default: f64,
    /// Duty at brightness 1, 0..1.
    pub max_power: f64,
    /// Where.
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct RawLed {
    name: String,
    output: Option<Ref>,
    default: f64,
    max_power: f64,
    origin: Origin,
}

pub(crate) fn led(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawLed> {
    let output = req(ctx, node, "output").and_then(|e| parse::reference(ctx, e));
    let mut l = RawLed {
        name,
        output,
        default: 0.0,
        max_power: 1.0,
        origin: ctx.origin(node.span().offset()),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "default" => match ranged(ctx, c, 0.0, 1.0) {
                Some(v) => l.default = v,
                None => ok = false,
            },
            "max-power" => match max_power(ctx, c) {
                Some(v) => l.max_power = v,
                None => ok = false,
            },
            _ => {
                unknown_child(ctx, "led", c, LED_CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(l)
}

/// Resolve `led` nodes: each drives a PWM output of its own.
pub(crate) fn resolve_leds(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    raw: Vec<RawLed>,
    e: &mut Errs,
) -> Vec<LedConfig> {
    let mut leds = Vec::new();
    for l in raw {
        let Some(o) = &l.output else { continue };
        // The board's own `led` resources are the firmware's status LEDs.
        if let Some(di) = devices.iter().position(|d| d.name == o.device)
            && devices[di]
                .board
                .resource(&o.resource)
                .is_some_and(|r| matches!(r.kind, ResourceKind::Led(_)))
        {
            e.at(
                &o.origin,
                format!(
                    "led `{}`: `{}:{}` is the board's status LED, which the firmware drives itself",
                    l.name, o.device, o.resource
                ),
                Some("an `led` uses a PWM output: name one of the board's `pwm-output`s".into()),
            );
            continue;
        }
        let Some(out) = lookup(devices, find_dev, e, o, "pwm-output") else {
            continue;
        };
        if let Some(p) = devices[out.device]
            .board
            .resource(&out.name)
            .and_then(|x| x.kind.pin())
        {
            claim(
                e,
                &l.origin,
                out.device,
                p.as_str(),
                format!("led `{}`", l.name),
            );
        }
        leds.push(LedConfig {
            name: l.name.clone(),
            output: out,
            default: l.default,
            max_power: l.max_power,
            origin: l.origin.clone(),
        });
    }
    leds
}

/// Default plausible range of a `temperature-sensor`, °C. PROPOSED.
pub const DEFAULT_SENSOR_RANGE_C: (f64, f64) = (-20.0, 150.0);

/// Default `off-delay` of a `with-motors` fan, s. PROPOSED.
pub const DEFAULT_MOTOR_FAN_OFF_DELAY_S: f64 = 30.0;

// ------------------------------------------------------------------ raw

#[derive(Clone, Debug)]
pub(crate) struct RawHeater {
    name: String,
    kind: Option<HeaterKind>,
    output: Option<Ref>,
    sensor: Option<Ref>,
    sensor_type: Option<SensorType>,
    min_temp: f64,
    max_temp: Option<f64>,
    max_target: Option<f64>,
    max_power: f64,
    wattage: f64,
    pwm_period_ms: u16,
    control: Option<ControlConfig>,
    runaway: Vec<(String, f64, Origin)>,
    origin: Origin,
    /// Where each value was written (checks after the parse report there).
    spots: Spots,
}

#[derive(Clone, Debug)]
pub(crate) struct RawFan {
    name: String,
    output: Option<Ref>,
    max_power: f64,
    heater: Option<String>,
    on_above: Option<f64>,
    on_duty: Option<f64>,
    motors: Option<MotorFan>,
    cool: Option<RawCool>,
    origin: Origin,
    spots: Spots,
}

#[derive(Clone, Debug)]
struct RawCool {
    sensor: String,
    target: f64,
    min_temp: Option<f64>,
    min_duty: f64,
    max_duty: f64,
    hysteresis: f64,
    kick: f64,
    fault_duty: f64,
    max_temp: Option<f64>,
}

#[derive(Clone, Debug)]
pub(crate) struct RawSensor {
    name: String,
    sensor: Option<Ref>,
    sensor_type: Option<SensorType>,
    min_temp: f64,
    max_temp: f64,
    origin: Origin,
    spots: Spots,
}

/// The firmware view's check of a heater's or temperature sensor's input
/// `r` (`node`: its type and name): refused when it is an `rtd` amplifier
/// on an RP2040 device, whose image has no SPI bus to read it on.
/// Everything else about the node is the full load's.
pub(crate) fn refuse_rp2040_rtd(e: &mut Errs, devices: &[DeviceConfig], node: &str, r: &Ref) {
    let Some(d) = devices.iter().find(|d| d.name == r.device) else {
        return;
    };
    let rp = kiseki_board::build_target::build_target(&d.board.mcu.chip)
        .is_some_and(|t| t.family == kiseki_board::build_target::ChipFamily::Rp2040);
    let rtd = d
        .board
        .resource(&r.resource)
        .is_some_and(|x| matches!(x.kind, ResourceKind::Rtd(_)));
    if rp && rtd {
        e.at(
            &r.origin,
            format!(
                "{node}: `{}:{}` is an rtd input: the RP2040 image has no SPI bus and cannot read it",
                r.device, r.resource
            ),
            Some(format!("use a thermistor input of board {}", d.board.id)),
        );
    }
}

/// A `max-power` child: above 0 up to 1. 0 is an error, not a silent
/// "disabled" (a typo must not remove the node); remove the node to
/// disable it. PROPOSED.
fn max_power(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<f64> {
    let v = ranged(ctx, c, 0.0, 1.0)?;
    // The device's duty is in 1/65 535 steps: below half a step is 0.
    if (v * 65_535.0).round() < 1.0 {
        ctx.err(
            c.span().offset(),
            "`max-power` 0 would keep the output off for good; use a value above 0 (remove the node to disable it)"
                .to_string(),
        );
        return None;
    }
    Some(v)
}

/// PWM outputs the wire can address per device, as
/// `kiseki_fw_core::thermal::MAX_PWM_OUTPUTS`: a board's further `pwm-output`s
/// cannot be used. Checked at load so it is a config error, not a
/// connect-time one.
pub const MAX_PWM_OUTPUTS: u8 = 4;

/// The warning for a `points` curve read above its highest point: a
/// warning, not a refusal (the fit's form there is a choice, the points'
/// own error dominates; docs/thermal.md "Sensor models").
fn extrapolated(
    user: &str,
    pts: Option<Points>,
    max_temp: f64,
    origin: &Origin,
) -> Option<kiseki_kdl::Diagnostic> {
    let top = pts?.iter().map(|p| p.0).reduce(f64::max)?;
    let top = Some(top).filter(|&t| max_temp > t)?;
    Some(origin.diag(
        format!(
            "{user}: max-temp {max_temp} °C is {} °C above the highest point ({top} °C); readings there are extrapolated",
            max_temp - top
        ),
        None,
    ))
}

/// The three (°C, Ω) points of a `sensor-type "points"`.
type Points = [(f64, f64); 3];

/// A parsed `sensor-type`: its name, the curve, and for `points` the
/// points (above the highest the curve is extrapolated).
type SensorType = (String, Curve, Option<Points>);

/// Refuses a curve that does not map resistance to temperature one to one
/// over `lo..=hi` °C (K-603: a Steinhart-Hart fit that turns over), with
/// a message naming the points or the coefficients. Returns whether it
/// passed.
#[allow(clippy::too_many_arguments)]
fn monotonic(
    e: &mut Errs,
    origin: &Origin,
    user: &str,
    curve: &Curve,
    pts: Option<Points>,
    lo: f64,
    hi: f64,
    range: &str,
) -> bool {
    let Err(why) = curve.check_monotonic(lo, hi) else {
        return true;
    };
    let what = match (pts, curve) {
        (Some(p), _) => format!(
            "the curve through the points {}",
            p.iter()
                .map(|(t, r)| format!("{t} °C {r} Ω"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        (None, Curve::SteinhartHart { a, b, c }) => {
            format!("the Steinhart-Hart curve a={a} b={b} c={c}")
        }
        _ => "the sensor curve".into(),
    };
    e.at(
        origin,
        format!("{user}: {what} is not monotonic over {range} ({lo}..{hi} °C): {why}"),
        Some(
            "a reading past the turning point would be taken for a cooler or hotter one; measure points spread over the range you use (e.g. 25 °C, the middle, the top), or use a datasheet table type".into(),
        ),
    );
    false
}

fn sensor_type(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<SensorType> {
    let kind = str_arg(ctx, c, 0, "the sensor type")?;
    if let Some(e) = c.entry(0) {
        let mut words: Vec<String> = Curve::BUILTIN.iter().map(|w| w.to_string()).collect();
        words.extend(["beta", "steinhart-hart", "points"].map(String::from));
        kiseki_kdl::recorder::enumeration(ctx, e, words);
    }
    // For the vocabulary recorder: each kind is checked with its own shape
    // below; the path takes every kind's properties and `point`s.
    kiseki_kdl::recorder::shape(ctx, c, 1, &["r25", "beta", "a", "b", "c"], true);
    if kind != "points" {
        for p in children(c) {
            kiseki_kdl::recorder::unknown_child(ctx, p, "point");
        }
    }
    let off = c.span().offset();
    let mut pts3 = None;
    let num = |ctx: &mut Ctx<'_>, key: &str| -> Option<f64> {
        let e = req(ctx, c, key)?;
        let v = v_finite(ctx, e)?;
        if v <= 0.0 && key != "c" {
            ctx.err(e.span().offset(), format!("`{key}` must be positive"));
            return None;
        }
        Some(v)
    };
    let curve = match kind.as_str() {
        "beta" => {
            shape(ctx, c, 1, &["r25", "beta"], false);
            Curve::Beta {
                r0: num(ctx, "r25")?,
                t0: 25.0,
                beta: num(ctx, "beta")?,
            }
        }
        "steinhart-hart" => {
            shape(ctx, c, 1, &["a", "b", "c"], false);
            Curve::SteinhartHart {
                a: num(ctx, "a")?,
                b: num(ctx, "b")?,
                c: num(ctx, "c")?,
            }
        }
        "points" => {
            shape(ctx, c, 1, &[], true);
            let mut pts = Vec::new();
            for p in children(c) {
                if p.name().value() != "point" {
                    unknown_child(ctx, "sensor-type \"points\"", p, "point");
                    continue;
                }
                shape(ctx, p, 2, &[], false);
                let t = arg(ctx, p, 0, "the temperature (°C)").and_then(|e| v_finite(ctx, e));
                let r = arg(ctx, p, 1, "the resistance (Ω)").and_then(|e| v_finite(ctx, e));
                if let (Some(t), Some(r)) = (t, r) {
                    pts.push((t, r));
                }
            }
            if pts.len() != 3 {
                ctx.err_help(
                    off,
                    format!("`points` needs exactly 3 `point`s, got {}", pts.len()),
                    Some("e.g. `point 25 100000; point 150 1655; point 250 227.8` (°C, Ω), spread over the range you print in"),
                );
                return None;
            }
            pts3 = Some([pts[0], pts[1], pts[2]]);
            match Curve::from_points([pts[0], pts[1], pts[2]]) {
                Ok(c) => c,
                Err(m) => {
                    ctx.err(off, m);
                    return None;
                }
            }
        }
        name => {
            shape(ctx, c, 1, &[], false);
            match Curve::builtin(name) {
                Some(c) => c,
                None => {
                    ctx.err_help(
                        off,
                        format!("unknown sensor type `{name}`"),
                        Some(format!(
                            "{}built in: {}; or \"beta\" r25= beta=, \"steinhart-hart\" a= b= c=, \"points\" {{ point T R; ... }}",
                            did_you_mean(name, Curve::BUILTIN.iter().copied()),
                            Curve::BUILTIN.join(", ")
                        )),
                    );
                    return None;
                }
            }
        }
    };
    Some((kind, curve, pts3))
}

fn control(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<ControlConfig> {
    shape(ctx, c, 1, &[], true);
    let kind = str_arg(
        ctx,
        c,
        0,
        "the control kind (\"bang-bang\", \"model\" or \"pid\")",
    )?;
    if let Some(e) = c.entry(0) {
        kiseki_kdl::recorder::enumeration(
            ctx,
            e,
            vec!["bang-bang".into(), "model".into(), "pid".into()],
        );
    }
    let mut seen = Vec::new();
    match kind.as_str() {
        "bang-bang" => {
            let mut h = 2.0;
            let mut lead = None;
            for k in children(c) {
                if !once(ctx, &mut seen, k) {
                    continue;
                }
                match k.name().value() {
                    "hysteresis" => h = ranged(ctx, k, 0.1, 20.0)?,
                    "lead" => lead = Some(ranged(ctx, k, 0.0, 120.0)?),
                    _ => {
                        unknown_child(ctx, "control \"bang-bang\"", k, BANG_BANG_CHILDREN);
                        // For the vocabulary recorder: the path also takes
                        // the other kinds' children.
                        kiseki_kdl::recorder::unknown_child(ctx, k, MODEL_CHILDREN);
                        kiseki_kdl::recorder::unknown_child(ctx, k, PID_CHILDREN);
                    }
                }
            }
            Some(ControlConfig::BangBang {
                hysteresis: h,
                lead,
            })
        }
        "model" => {
            let (mut g, mut tau, mut dead, mut fl, mut fan, mut resp) =
                (None, None, None, 0.0, None, None);
            let mut ambient = 22.0;
            for k in children(c) {
                if !once(ctx, &mut seen, k) {
                    continue;
                }
                match k.name().value() {
                    "gain" => g = Some(ranged(ctx, k, 1.0, 5000.0)?),
                    "time-constant" => tau = Some(ranged(ctx, k, 1.0, 100_000.0)?),
                    "dead-time" => dead = Some(ranged(ctx, k, 0.0, 600.0)?),
                    "fan-loss" => fl = ranged(ctx, k, 0.0, 10.0)?,
                    "response" => resp = Some(ranged(ctx, k, 1.0, 10_000.0)?),
                    "ambient" => ambient = ranged(ctx, k, -20.0, 100.0)?,
                    "fan" => {
                        shape(ctx, k, 1, &[], false);
                        fan = Some(str_arg(ctx, k, 0, "the fan name")?);
                    }
                    _ => {
                        unknown_child(ctx, "control \"model\"", k, MODEL_CHILDREN);
                        // For the vocabulary recorder, as above.
                        kiseki_kdl::recorder::unknown_child(ctx, k, BANG_BANG_CHILDREN);
                        kiseki_kdl::recorder::unknown_child(ctx, k, PID_CHILDREN);
                    }
                }
            }
            let (Some(gain), Some(time_constant), Some(dead_time)) = (g, tau, dead) else {
                ctx.err_help(
                    c.span().offset(),
                    "control \"model\" needs `gain`, `time-constant` and `dead-time`",
                    Some("`ks heater calibrate <heater> <temp>` measures them and saves them"),
                );
                return None;
            };
            Some(ControlConfig::Model {
                gain,
                time_constant,
                dead_time,
                fan_loss: fl,
                fan,
                response: resp.unwrap_or((time_constant / 20.0).max(3.0 * dead_time)),
                ambient,
            })
        }
        "pid" => {
            let (mut kp, mut ki, mut kd) = (None, None, None);
            for k in children(c) {
                if !once(ctx, &mut seen, k) {
                    continue;
                }
                match k.name().value() {
                    "kp" => kp = Some(ranged_nonzero(ctx, k, 0.0, PID_MAX.0)?),
                    "ki" => ki = Some(ranged_nonzero(ctx, k, 0.0, PID_MAX.1)?),
                    "kd" => kd = Some(ranged(ctx, k, 0.0, PID_MAX.2)?),
                    _ => {
                        unknown_child(ctx, "control \"pid\"", k, PID_CHILDREN);
                        // For the vocabulary recorder, as above.
                        kiseki_kdl::recorder::unknown_child(ctx, k, BANG_BANG_CHILDREN);
                        kiseki_kdl::recorder::unknown_child(ctx, k, MODEL_CHILDREN);
                    }
                }
            }
            let (Some(kp), Some(ki), Some(kd)) = (kp, ki, kd) else {
                ctx.err_help(
                    c.span().offset(),
                    "control \"pid\" needs `kp`, `ki` and `kd`",
                    Some(
                        "`ks heater calibrate <heater> <temp> --pid` measures them and saves them",
                    ),
                );
                return None;
            };
            Some(ControlConfig::Pid { kp, ki, kd })
        }
        k => {
            ctx.err_help(
                c.span().offset(),
                format!("unknown control `{k}`"),
                Some("use \"bang-bang\", \"model\" or \"pid\""),
            );
            None
        }
    }
}

pub(crate) fn heater(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawHeater> {
    let output = req(ctx, node, "output").and_then(|e| parse::reference(ctx, e));
    let sensor = req(ctx, node, "sensor").and_then(|e| parse::reference(ctx, e));
    let mut h = RawHeater {
        name,
        kind: None,
        output,
        sensor,
        sensor_type: None,
        min_temp: 0.0,
        max_temp: None,
        max_target: None,
        max_power: 1.0,
        wattage: DEFAULT_WATTAGE,
        pwm_period_ms: 100,
        control: None,
        runaway: Vec::new(),
        origin: ctx.origin(node.span().offset()),
        spots: Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "kind" => {
                shape(ctx, c, 1, &[], false);
                let s = str_arg(ctx, c, 0, "what the heater heats");
                if let Some(e) = c.entry(0) {
                    let words = HeaterKind::ALL
                        .iter()
                        .map(|k| k.as_str().to_string())
                        .collect();
                    kiseki_kdl::recorder::enumeration(ctx, e, words);
                }
                h.kind = s.as_deref().and_then(HeaterKind::parse);
                if let (Some(s), None) = (&s, h.kind) {
                    ctx.err_help(
                        c.span().offset(),
                        format!("heater `{}`: unknown kind `{s}`", h.name),
                        Some(
                            "use \"bed\", \"hotend\", \"chamber\" or \"other\"; \"hotend\" takes the hotend's safety defaults, the others the bed's",
                        ),
                    );
                }
                ok &= h.kind.is_some();
            }
            "sensor-type" => {
                h.sensor_type = sensor_type(ctx, c);
                ok &= h.sensor_type.is_some();
            }
            "min-temp" => match ranged(ctx, c, -100.0, 100.0) {
                Some(v) => h.min_temp = v,
                None => ok = false,
            },
            "max-temp" => {
                h.max_temp = ranged(ctx, c, 30.0, 500.0);
                ok &= h.max_temp.is_some();
            }
            "max-target" => {
                h.max_target = ranged(ctx, c, 0.0, 500.0);
                ok &= h.max_target.is_some();
            }
            "max-power" => match max_power(ctx, c) {
                Some(v) => h.max_power = v,
                None => ok = false,
            },
            "wattage" => match ranged(ctx, c, 10.0, 5000.0) {
                Some(v) => h.wattage = v,
                None => ok = false,
            },
            "pwm-period-ms" => match ranged(ctx, c, 10.0, 10_000.0) {
                Some(v) => h.pwm_period_ms = v.round() as u16,
                None => ok = false,
            },
            // Moved to the toolhead's extruder: refused by the parse's
            // `refuse_old_extruder`.
            "min-extrude-temp" => ok = false,
            "control" => {
                h.control = control(ctx, c);
                ok &= h.control.is_some();
            }
            "runaway" => {
                shape(ctx, c, 0, &[], true);
                let mut s2 = Vec::new();
                for k in children(c) {
                    if !once(ctx, &mut s2, k) {
                        continue;
                    }
                    let n = k.name().value();
                    let Some(&(_, lo, hi, unit, why)) = RUNAWAY_BOUNDS.iter().find(|b| b.0 == n)
                    else {
                        unknown_child(ctx, "runaway", k, &runaway_children());
                        ok = false;
                        continue;
                    };
                    let Some(v) = child_f64(ctx, k) else {
                        ok = false;
                        continue;
                    };
                    if !(lo..=hi).contains(&v) {
                        ctx.err_help(
                            k.span().offset(),
                            format!(
                                "heater `{}`: runaway `{n}` {v} {unit} is outside {lo}..={hi} {unit}",
                                h.name
                            ),
                            Some(why),
                        );
                        ok = false;
                        continue;
                    }
                    h.runaway
                        .push((n.to_string(), v, ctx.origin(k.span().offset())));
                }
            }
            _ => {
                unknown_child(ctx, "heater", c, HEATER_CHILDREN);
                ok = false;
            }
        }
    }
    if h.sensor_type.is_none() && !seen.iter().any(|s| s == "sensor-type") {
        ctx.err_help(
            ctx.missing_at(node, "sensor-type"),
            format!("heater `{}` needs `sensor-type`", h.name),
            Some(format!("built in: {}", Curve::BUILTIN.join(", "))),
        );
        ok = false;
    }
    if h.max_temp.is_none() && !seen.iter().any(|s| s == "max-temp") {
        ctx.err_help(
            ctx.missing_at(node, "max-temp"),
            format!("heater `{}` needs `max-temp`", h.name),
            Some("the hard limit in °C (the device shuts the heater down at it), e.g. `max-temp 285`"),
        );
        ok = false;
    }
    if h.max_target.is_none() && !seen.iter().any(|s| s == "max-target") {
        let help = match h.max_temp {
            Some(m) => format!(
                "the highest target in °C the host accepts, strictly below `max-temp`; 5 to 10 °C below it, e.g. `max-target {}`",
                m - 10.0
            ),
            None => "the highest target in °C the host accepts, strictly below `max-temp`; 5 to 10 °C below it".to_string(),
        };
        ctx.err_help(
            ctx.missing_at(node, "max-target"),
            format!("heater `{}` needs `max-target`", h.name),
            Some(help),
        );
        ok = false;
    }
    ok.then_some(h)
}

pub(crate) fn fan(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawFan> {
    let output = req(ctx, node, "output").and_then(|e| parse::reference(ctx, e));
    let mut f = RawFan {
        name,
        output,
        max_power: 1.0,
        heater: None,
        on_above: None,
        on_duty: None,
        motors: None,
        cool: None,
        origin: ctx.origin(node.span().offset()),
        spots: Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "max-power" => match max_power(ctx, c) {
                Some(v) => f.max_power = v,
                None => ok = false,
            },
            "heater" => {
                shape(ctx, c, 1, &[], false);
                f.heater = str_arg(ctx, c, 0, "the heater name");
                ok &= f.heater.is_some();
            }
            "on-above" => {
                f.on_above = ranged(ctx, c, 0.0, 500.0);
                ok &= f.on_above.is_some();
            }
            "on-duty" => {
                // 0 would turn the heat-creep backstop off: refused.
                f.on_duty = ranged_nonzero(ctx, c, 0.0, 1.0);
                ok &= f.on_duty.is_some();
            }
            "with-motors" => {
                f.motors = with_motors(ctx, c);
                ok &= f.motors.is_some();
            }
            "cool" => {
                f.cool = cool(ctx, c);
                ok &= f.cool.is_some();
            }
            _ => {
                unknown_child(ctx, "fan", c, FAN_CHILDREN);
                ok = false;
            }
        }
    }
    let rules: Vec<&str> = [
        ("`heater`", f.heater.is_some()),
        ("`with-motors`", f.motors.is_some()),
        ("`cool`", f.cool.is_some()),
    ]
    .iter()
    .filter(|r| r.1)
    .map(|r| r.0)
    .collect();
    if rules.len() > 1 {
        ctx.err_help(
            node.span().offset(),
            format!(
                "fan `{}`: {} cannot both set one fan",
                f.name,
                rules.join(" and ")
            ),
            Some("a fan is manual (M106), heater-linked, motor-linked or temperature-controlled; use two fans for two jobs"),
        );
        ok = false;
    }
    if f.on_duty.is_some() && f.heater.is_none() {
        ctx.err_help(
            node.span().offset(),
            format!("fan `{}`: `on-duty` goes with `heater`", f.name),
            Some("a heater-linked fan held at 60 % of max-power: `heater \"hotend\"; on-above 50; on-duty 0.6`"),
        );
        ok = false;
    }
    // The device link's duty is `on-duty` x `max-power` in 1/65 535 steps:
    // one that rounds to 0 would hold nothing (the device refuses it too).
    if f.heater.is_some() && (f.on_duty.unwrap_or(1.0) * f.max_power * 65_535.0).round() < 1.0 {
        ctx.err_help(
            node.span().offset(),
            format!(
                "fan `{}`: `on-duty` x `max-power` is 0 on the device: the heater link would hold the fan at 0",
                f.name
            ),
            Some("hold a heat-sink fan at a duty that spins it, e.g. `on-duty 1` (the default)"),
        );
        ok = false;
    }
    if f.heater.is_some() != f.on_above.is_some() {
        ctx.err_help(
            node.span().offset(),
            format!("fan `{}`: `heater` and `on-above` go together", f.name),
            Some("a heater-linked fan: `heater \"hotend\"; on-above 50`"),
        );
        ok = false;
    }
    ok.then_some(f)
}

/// `with-motors [{ steppers "x" "y"; duty 1; idle-duty 0; off-delay 30 }]`.
fn with_motors(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<MotorFan> {
    shape(ctx, c, 0, &[], true);
    let mut m = MotorFan {
        steppers: Vec::new(),
        duty: 1.0,
        idle_duty: 0.0,
        off_delay: DEFAULT_MOTOR_FAN_OFF_DELAY_S,
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for k in children(c) {
        if !once(ctx, &mut seen, k) {
            continue;
        }
        match k.name().value() {
            "steppers" => {
                shape(ctx, k, usize::MAX, &[], false);
                for e in args(k) {
                    match v_str(ctx, e) {
                        Some(s) => m.steppers.push(s),
                        None => ok = false,
                    }
                }
                if m.steppers.is_empty() {
                    ctx.err_help(
                        k.span().offset(),
                        "`steppers` needs at least one stepper name",
                        Some("leave `steppers` out to watch every stepper"),
                    );
                    ok = false;
                }
            }
            "duty" => match ranged(ctx, k, 0.0, 1.0) {
                Some(v) => m.duty = v,
                None => ok = false,
            },
            "idle-duty" => match ranged(ctx, k, 0.0, 1.0) {
                Some(v) => m.idle_duty = v,
                None => ok = false,
            },
            "off-delay" => match ranged(ctx, k, 0.0, 3600.0) {
                Some(v) => m.off_delay = v,
                None => ok = false,
            },
            _ => {
                unknown_child(ctx, "with-motors", k, WITH_MOTORS_CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(m)
}

/// `cool "sensor" { target 45; min-temp 35; ... }`.
fn cool(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<RawCool> {
    shape(ctx, c, 1, &[], true);
    let sensor = str_arg(ctx, c, 0, "the temperature sensor (or heater) to keep cool")?;
    let mut target = None;
    let mut r = RawCool {
        sensor,
        target: 0.0,
        min_temp: None,
        min_duty: 0.2,
        max_duty: 1.0,
        hysteresis: 2.0,
        kick: 0.0,
        fault_duty: 1.0,
        max_temp: None,
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for k in children(c) {
        if !once(ctx, &mut seen, k) {
            continue;
        }
        let (lo, hi) = match k.name().value() {
            "target" | "min-temp" | "max-temp" => (-50.0, 300.0),
            "min-duty" | "max-duty" | "fault-duty" => (0.0, 1.0),
            "hysteresis" => (0.1, 50.0),
            "kick" => (0.0, 10.0),
            _ => {
                unknown_child(ctx, "cool", k, COOL_CHILDREN);
                ok = false;
                continue;
            }
        };
        let Some(v) = ranged(ctx, k, lo, hi) else {
            ok = false;
            continue;
        };
        match k.name().value() {
            "target" => target = Some(v),
            "min-temp" => r.min_temp = Some(v),
            "max-temp" => r.max_temp = Some(v),
            "min-duty" => r.min_duty = v,
            "max-duty" => r.max_duty = v,
            "fault-duty" => r.fault_duty = v,
            "hysteresis" => r.hysteresis = v,
            _ => r.kick = v,
        }
    }
    let Some(t) = target else {
        if !seen.iter().any(|s| s == "target") {
            ctx.err_help(
                ctx.missing_at(c, "target"),
                "`cool` needs `target`",
                Some("the temperature in °C to keep the sensor at or below, e.g. `target 45`: the fan runs at `max-duty` from there up"),
            );
        }
        return None;
    };
    r.target = t;
    let min = r.min_temp.unwrap_or(t - 10.0);
    let mut bad = |m: String, help: &str| {
        ctx.err_help(c.span().offset(), m, Some(help.to_string()));
        ok = false;
    };
    if min >= t {
        bad(
            format!("`cool`: min-temp {min} must be below target {t}"),
            "the fan starts at `min-temp` (at `min-duty`) and reaches `max-duty` at `target`",
        );
    }
    if r.min_duty > r.max_duty || r.max_duty <= 0.0 {
        bad(
            format!(
                "`cool`: min-duty {} must not exceed max-duty {}, and max-duty must be above 0",
                r.min_duty, r.max_duty
            ),
            "defaults: min-duty 0.2, max-duty 1",
        );
    }
    if r.max_temp.is_some_and(|m| m <= t) {
        bad(
            format!(
                "`cool`: max-temp {} must be above target {t}",
                r.max_temp.unwrap_or_default()
            ),
            "`max-temp` is the optional limit that stops the machine; leave it out to never stop",
        );
    }
    ok.then_some(r)
}

pub(crate) fn sensor(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawSensor> {
    let sensor = req(ctx, node, "sensor").and_then(|e| parse::reference(ctx, e));
    let mut s = RawSensor {
        name,
        sensor,
        sensor_type: None,
        min_temp: DEFAULT_SENSOR_RANGE_C.0,
        max_temp: DEFAULT_SENSOR_RANGE_C.1,
        origin: ctx.origin(node.span().offset()),
        spots: Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "sensor-type" => {
                s.sensor_type = sensor_type(ctx, c);
                ok &= s.sensor_type.is_some();
            }
            "min-temp" => match ranged(ctx, c, -100.0, 100.0) {
                Some(v) => s.min_temp = v,
                None => ok = false,
            },
            "max-temp" => match ranged(ctx, c, 30.0, 500.0) {
                Some(v) => s.max_temp = v,
                None => ok = false,
            },
            _ => {
                unknown_child(ctx, "temperature-sensor", c, SENSOR_CHILDREN);
                ok = false;
            }
        }
    }
    if s.sensor_type.is_none() && !seen.iter().any(|x| x == "sensor-type") {
        ctx.err_help(
            ctx.missing_at(node, "sensor-type"),
            format!("temperature-sensor `{}` needs `sensor-type`", s.name),
            Some(format!("built in: {}", Curve::BUILTIN.join(", "))),
        );
        ok = false;
    }
    ok.then_some(s)
}

/// The effective pull-up of board thermistor `th` on device `dev`
/// (jumpers applied; an unstated jumper warns).
fn pullup_of(
    dev: &crate::DeviceConfig,
    th: &kiseki_board::model::Thermistor,
    user: &str,
    res: &str,
    origin: &Origin,
    warnings: &mut Vec<kiseki_kdl::Diagnostic>,
) -> f64 {
    let mut pullup = f64::from(th.pullup_ohm);
    for j in &th.jumpers {
        match dev.choices.jumpers.get(&j.name) {
            Some(true) => pullup = f64::from(j.pullup_ohm),
            Some(false) => {}
            None => warnings.push(origin.diag(
                format!(
                    "{user}: jumper `{}` changes the pull-up of `{res}` ({} Ω fitted, {} Ω not); its position is not stated, assuming not fitted",
                    j.name, j.pullup_ohm, th.pullup_ohm
                ),
                Some(format!("state it in the device: `jumper \"{}\" on` or `off`", j.name)),
            )),
        }
    }
    pullup
}

// ------------------------------------------------------------------ resolve

/// A toolhead's heater is of kind hotend (`docs/config.md`, "Toolhead"):
/// each heater named by a toolhead's `heater` (`refs`: heater, where it is
/// named, the toolhead) gets that kind unless it writes one, and a written
/// kind other than `hotend` is refused. A heater named by two toolheads,
/// or a name that is no heater, is refused.
pub(crate) fn toolhead_heaters(
    raw_heaters: &mut [RawHeater],
    refs: &[(&str, &Origin, &str)],
    e: &mut Errs,
) {
    let names: Vec<String> = raw_heaters.iter().map(|h| h.name.clone()).collect();
    for (i, &(name, at, toolhead)) in refs.iter().enumerate() {
        if let Some(&(_, _, first)) = refs[..i].iter().find(|r| r.0 == name) {
            e.at(
                at,
                format!(
                    "toolhead `{toolhead}`: heater `{name}` is already toolhead `{first}`'s heater"
                ),
                Some("a heater belongs to one toolhead; name another heater here".into()),
            );
            continue;
        }
        let Some(h) = raw_heaters.iter_mut().find(|h| h.name == name) else {
            e.at(
                at,
                format!(
                    "toolhead `{toolhead}`: no heater named `{name}`{}",
                    e.found(name, "heater")
                ),
                Some(format!(
                    "{}heaters: {}",
                    kiseki_kdl::did_you_mean(name, names.iter().map(String::as_str)),
                    if names.is_empty() {
                        "none".to_string()
                    } else {
                        names.join(", ")
                    }
                )),
            );
            continue;
        };
        match h.kind {
            // A heater whose name gives it the kind bed or chamber is not
            // made a hotend by a toolhead naming it: that is a slip.
            None if matches!(
                HeaterKind::from_name(name),
                HeaterKind::Bed | HeaterKind::Chamber
            ) =>
            {
                let k = HeaterKind::from_name(name).as_str();
                e.at(
                    at,
                    format!(
                        "toolhead `{toolhead}`: heater `{name}` is the {k} heater (its kind from its name), and a toolhead's heater is a hotend"
                    ),
                    Some(format!(
                        "name the hotend's heater here; if heater `{name}` really melts filament, write `kind \"hotend\"` in it"
                    )),
                );
            }
            None | Some(HeaterKind::Hotend) => h.kind = Some(HeaterKind::Hotend),
            Some(k) => e.at(
                h.spots.at(&["kind"]),
                format!(
                    "heater `{name}` is toolhead `{toolhead}`'s heater, so a hotend, but its kind is \"{}\"",
                    k.as_str()
                ),
                Some(format!(
                    "remove `kind \"{}\"` (a toolhead's heater is a hotend), or name another heater in the toolhead",
                    k.as_str()
                )),
            ),
        }
    }
}

/// Resolve heaters and fans against the devices' boards.
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    raw: (Vec<RawHeater>, Vec<RawFan>, Vec<RawSensor>),
    steppers: &[String],
    e: &mut Errs,
    warnings: &mut Vec<kiseki_kdl::Diagnostic>,
) -> (Vec<HeaterConfig>, Vec<SensorConfig>, Vec<FanConfig>) {
    let (raw_heaters, raw_fans, raw_sensors) = raw;
    let kind_of = |h: &RawHeater| h.kind.unwrap_or_else(|| HeaterKind::from_name(&h.name));
    // At most one bed (user decision 2026-12-14, K-792).
    let mut beds = raw_heaters.iter().filter(|h| kind_of(h) == HeaterKind::Bed);
    if let Some(first) = beds.next() {
        for h in beds {
            e.at(
                &h.origin,
                format!(
                    "heater `{}` is a second bed (kind \"bed\"); heater `{}` is the first",
                    h.name, first.name
                ),
                Some(
                    "a config has at most one heater of kind \"bed\"; give the other one `kind \"other\"` (it keeps the bed's safety defaults)"
                        .into(),
                ),
            );
        }
    }
    let mut heaters = Vec::new();
    for h in raw_heaters {
        let (Some(o), Some(s), Some((st, curve, pts)), Some(max_temp)) =
            (&h.output, &h.sensor, h.sensor_type.clone(), h.max_temp)
        else {
            continue;
        };
        let Some(out) = lookup(devices, find_dev, e, o, "heater") else {
            continue;
        };
        let Some(sen) = lookup(devices, find_dev, e, s, "thermistor") else {
            continue;
        };
        if out.device != sen.device {
            e.at(
                &s.origin,
                format!(
                    "heater `{}`: output and sensor are on different devices (`{}`, `{}`)",
                    h.name, o.device, s.device
                ),
                Some("the device binds every heater to a sensor it reads itself, so its safety checks need no host; use a thermistor on the heater's board".into()),
            );
            continue;
        }
        let board = &devices[out.device].board;
        let user = format!("heater `{}`", h.name);
        for r in [&out, &sen] {
            if let Some(p) = board.resource(&r.name).and_then(|x| x.kind.pin()) {
                claim(e, &h.origin, out.device, p.as_str(), user.clone());
            }
        }
        let Some(ResourceKind::Thermistor(th)) = board.resource(&sen.name).map(|r| &r.kind) else {
            continue;
        };
        let pullup = pullup_of(
            &devices[out.device],
            th,
            &format!("heater `{}`", h.name),
            &sen.name,
            &h.origin,
            warnings,
        );
        let kind = kind_of(&h);
        let bed = kind.bed_like();
        let mut runaway = RunawayConfig::defaults(kind);
        for (k, v, _) in &h.runaway {
            // Parse admits only keys of RUNAWAY_BOUNDS, each with a slot.
            if let Some(slot) = runaway_slot(&mut runaway, k) {
                *slot = *v;
            }
        }
        // Each key's own range, including the device's caps (kiseki-proto,
        // so bring-up never meets a generic `BadLimits`), is checked at
        // parse (RUNAWAY_BOUNDS).
        // The passive ceiling leaves at least one `stuck-rise` below
        // `max-temp`, so the rule can fire before the device's cut-off. An
        // explicit value above that is refused; the default is lowered to it
        // (a heater with a low `max-temp`, e.g. a chamber heater).
        let max_ceiling = max_temp - runaway.stuck_rise;
        if runaway.passive_ceiling > max_ceiling {
            if h.runaway.iter().any(|(k, _, _)| k == "passive-ceiling") {
                e.at(
                    h.spots.at(&["runaway/passive-ceiling", "max-temp", "runaway/stuck-rise"]),
                    format!(
                        "heater `{}`: runaway `passive-ceiling` {} °C is above max-temp {max_temp} - stuck-rise {} = {max_ceiling} °C",
                        h.name, runaway.passive_ceiling, runaway.stuck_rise
                    ),
                    Some("above it the \"stuck on\" rule could not fire before the device's max-temp cut-off; the ceiling is the hottest the surroundings (an enclosure, a heated chamber) can make the heater while it is off".into()),
                );
                continue;
            }
            warnings.push(h.spots.at(&["max-temp", "runaway/stuck-rise"]).diag(
                format!(
                    "heater `{}`: runaway `passive-ceiling` lowered from the default {} °C to max-temp {max_temp} - stuck-rise {} = {max_ceiling} °C",
                    h.name, runaway.passive_ceiling, runaway.stuck_rise
                ),
                Some(format!(
                    "with the heater off, the \"stuck on\" rule faults above {max_ceiling} °C; if its surroundings (a chamber warmed by the bed) can make it that hot, raise `max-temp`"
                )),
            ));
            runaway.passive_ceiling = max_ceiling;
        }
        // Rates the rules demand (K-402 review): "stuck on" never faults
        // a heater warmed from outside slower than 10 °C/min, "not heating"
        // and the device rule never demand more than the default heating
        // rate. Each names the key as set or as the default.
        let named = |key: &str, v: f64, unit: &str| {
            if h.runaway.iter().any(|(k, _, _)| k == key) {
                format!("runaway `{key}` {v} {unit}")
            } else {
                format!("the default runaway `{key}` {v} {unit}")
            }
        };
        let mut rates_ok = true;
        if runaway.stuck_grace > STUCK_MAX_S_PER_C * runaway.stuck_rise + BOUND_EPS {
            e.at(
                h.spots.at(&["runaway/stuck-grace", "runaway/stuck-rise"]),
                format!(
                    "heater `{}`: {} is longer than {STUCK_MAX_S_PER_C} s per °C of {} (a rise of 10 °C/min)",
                    h.name,
                    named("stuck-grace", runaway.stuck_grace, "s"),
                    named("stuck-rise", runaway.stuck_rise, "°C"),
                ),
                Some(format!(
                    "the \"stuck on\" rate rule faults on a rise of `stuck-rise` within `stuck-grace`; slower than 10 °C/min, an idle heater warmed from outside (an enclosure warming up, a nozzle over a heating bed) trips it: {}",
                    use_one_of(vec![
                        suggest(
                            "stuck-grace",
                            false,
                            down01(STUCK_MAX_S_PER_C * runaway.stuck_rise),
                            "s"
                        ),
                        suggest(
                            "stuck-rise",
                            true,
                            up01(runaway.stuck_grace / STUCK_MAX_S_PER_C),
                            "°C"
                        ),
                    ])
                )),
            );
            rates_ok = false;
        }
        if let Some(ControlConfig::Model { dead_time, .. }) = &h.control {
            // The model divergence rule's window (kiseki-thermal monitor).
            let lag_window = 2.0 * dead_time.max(0.1);
            let w = runaway.heating_window.max(lag_window);
            let mspc = if bed {
                MODEL_MAX_S_PER_C.1
            } else {
                MODEL_MAX_S_PER_C.0
            };
            if w > mspc * runaway.stuck_rise + BOUND_EPS {
                // A shorter heating-window helps only if it is the longer
                // term.
                let shorter = if runaway.heating_window > lag_window {
                    suggest(
                        "heating-window",
                        false,
                        down01((mspc * runaway.stuck_rise).max(lag_window)),
                        "s",
                    )
                } else {
                    None
                };
                e.at(
                    h.spots.at(&["runaway/heating-window", "runaway/stuck-rise", "control/dead-time"]),
                    format!(
                        "heater `{}`: the model divergence window {w} s (the longer of `heating-window` and 2 x dead-time) is longer than {mspc} s per °C of {}",
                        h.name,
                        named("stuck-rise", runaway.stuck_rise, "°C"),
                    ),
                    Some(format!(
                        "the rule faults on a measured rise `stuck-rise` above the model's prediction within the window; with a longer window an idle heater warmed from outside, in a room warmer than the model's `ambient`, trips it: {}",
                        use_one_of(vec![
                            suggest("stuck-rise", true, up01(w / mspc), "°C"),
                            shorter
                        ])
                    )),
                );
                rates_ok = false;
            }
        }
        let (lag, spc) = HEATING_WINDOW_BOUND[usize::from(bed)];
        for (rule, (rk, rise), (wk, window)) in [
            (
                "\"not heating\"",
                ("heating-rise", runaway.heating_rise),
                ("heating-window", runaway.heating_window),
            ),
            (
                "the device's runaway rule",
                ("device-rise", runaway.device_rise),
                ("device-window", runaway.device_window),
            ),
        ] {
            let min = heating_min_window(bed, rise);
            if window + BOUND_EPS < min {
                let max_rise = down01(heating_max_rise(bed, window));

                e.at(
                    h.spots.at(&[&format!("runaway/{rk}"), &format!("runaway/{wk}")]),
                    format!(
                        "heater `{}`: {} within {} is too strict: a {} needs at least {} s for that rise ({spc} s per °C, or {lag} s + {} s per °C, whichever is longer)",
                        h.name,
                        named(rk, rise, "°C"),
                        named(wk, window, "s"),
                        match kind {
                            HeaterKind::Bed => "bed",
                            HeaterKind::Hotend => "hotend",
                            HeaterKind::Chamber => "chamber heater",
                            HeaterKind::Other => "heater of kind \"other\"",
                        },
                        up01(min),
                        spc / 2.0,
                    ),
                    Some(format!(
                        "{rule} faults a heater at full power that rises less than `{rk}` within `{wk}`; a healthy heater rises slower close to its target and keeps falling for its sensor lag after switching on: {}{}",
                        use_one_of(vec![
                            suggest(wk, true, up01(min), "s"),
                            suggest(rk, false, max_rise, "°C"),
                        ]),
                        if kind == HeaterKind::Hotend {
                            ""
                        } else {
                            "; if this heater heats a nozzle, set `kind \"hotend\"` (a hotend's limits are tighter)"
                        },
                    )),
                );
                rates_ok = false;
            }
        }
        if !rates_ok {
            continue;
        }
        if max_temp <= h.min_temp + 10.0 {
            e.at(
                h.spots.at(&["max-temp", "min-temp"]),
                format!(
                    "heater `{}`: max-temp {max_temp} must be at least 10 °C above min-temp {}",
                    h.name, h.min_temp
                ),
                None,
            );
            continue;
        }
        let Some(max_target) = h.max_target else {
            continue;
        };
        if max_target >= max_temp {
            e.at(
                h.spots.at(&["max-target", "max-temp"]),
                format!(
                    "heater `{}`: max-target {max_target} must be strictly below max-temp {max_temp}",
                    h.name
                ),
                Some(format!(
                    "max-temp is the hard limit where the device shuts down; try `max-target {}`",
                    max_temp - 10.0
                )),
            );
            continue;
        }
        // "Temperature lost" counts below target - hold-band: at
        // max-target that threshold is above room temperature, or a lost
        // heater never crosses it (K-402).
        if max_target - runaway.hold_band < HOLD_LIVE_ABOVE {
            let fit = max_target - HOLD_LIVE_ABOVE;
            e.at(
                h.spots.at(&["max-target", "runaway/hold-band"]),
                format!(
                    "heater `{}`: max-target {max_target} °C - {} is below {HOLD_LIVE_ABOVE} °C",
                    h.name,
                    named("hold-band", runaway.hold_band, "°C"),
                ),
                Some(if fit >= 2.0 {
                    format!(
                        "below target - hold-band \"temperature lost\" starts counting; a lost heater cools to room temperature, so a threshold below {HOLD_LIVE_ABOVE} °C even at max-target may never be crossed: use `hold-band {fit}` or less"
                    )
                } else {
                    format!(
                        "below target - hold-band \"temperature lost\" starts counting; a lost heater cools to room temperature, so with max-target below {} °C the rule can never count: raise `max-target`",
                        HOLD_LIVE_ABOVE + 2.0
                    )
                }),
            );
            continue;
        }
        if let Some(&ControlConfig::Pid { kp, ki, kd }) = h.control.as_ref()
            && let Err(why) = (PidGains { kp, ki, kd }).check(h.max_power)
        {
            e.at(
                h.spots.at(&["control/kp", "control/ki", "control/kd"]),
                format!("heater `{}`: control \"pid\": {why}", h.name),
                Some("run the PID calibration (`ks heater calibrate <heater> <temp> --pid`); gains in the saved data are those of an earlier one: delete the heater's block there to run without them".into()),
            );
            continue;
        }
        // Bang-bang switches on at target - hysteresis and the reading
        // dips a little further (sensor lag): the band stays outside that.
        let hysteresis = match &h.control {
            Some(ControlConfig::BangBang { hysteresis, .. }) => Some(*hysteresis),
            Some(ControlConfig::Model { .. } | ControlConfig::Pid { .. }) => None,
            None => Some(DEFAULT_HYSTERESIS),
        };
        if let Some(hysteresis) = hysteresis
            && runaway.hold_band < hysteresis + HOLD_HYSTERESIS_MARGIN
        {
            e.at(
                h.spots.at(&["runaway/hold-band", "control/hysteresis"]),
                format!(
                    "heater `{}`: {} is less than the bang-bang hysteresis {hysteresis} °C + {HOLD_HYSTERESIS_MARGIN} °C",
                    h.name,
                    named("hold-band", runaway.hold_band, "°C"),
                ),
                Some(format!(
                    "bang-bang switches on at target - hysteresis and the reading dips a little further by the sensor's lag, so a narrower band makes \"temperature lost\" count on a healthy hold: use `hold-band {}` or more, or a smaller hysteresis",
                    hysteresis + HOLD_HYSTERESIS_MARGIN
                )),
            );
            continue;
        }
        let cfg = HeaterConfig {
            name: h.name.clone(),
            output: out,
            sensor: sen,
            sensor_type: st,
            curve,
            pullup,
            series: f64::from(th.series_ohm),
            min_temp: h.min_temp,
            max_temp,
            max_target,
            max_power: h.max_power,
            wattage: h.wattage,
            pwm_period_ms: h.pwm_period_ms,
            min_extrude_temp: None,
            control: h.control.clone().unwrap_or(ControlConfig::BangBang {
                hysteresis: DEFAULT_HYSTERESIS,
                lead: None,
            }),
            runaway,
            kind,
            origin: h.origin.clone(),
        };
        // One temperature per resistance up to the device's range end
        // (max-temp + 40), as the rising fit is checked (K-603).
        if !monotonic(
            e,
            h.spots.at(&["sensor-type", "max-temp", "min-temp"]),
            &format!("heater `{}`", h.name),
            &cfg.curve,
            pts,
            h.min_temp,
            max_temp + 40.0,
            "min-temp..max-temp + 40 (the device's range end)",
        ) {
            continue;
        }
        // Resolution and range checks on the divider.
        let d = cfg.divider(CHECK_ADC_BITS, CHECK_OVERSAMPLE);
        let full = d.raw_full();
        let hot = d.raw(max_temp);
        let cold = d.raw(h.min_temp);
        let margin = d.raw(max_temp + 40.0);
        // The device's range check runs 40 °C past max-temp and needs that
        // point at least one code hot-ward of max-temp (rounded as the
        // device configuration rounds), or it refuses the heater.
        let hot_ward = if d.rising() {
            margin.round() - hot.round()
        } else {
            hot.round() - margin.round()
        };
        if (hot - cold).abs() < 64.0 || hot_ward < 1.0 || hot <= 0.0 || hot >= full {
            e.at(
                h.spots.at(&["sensor-type", "max-temp", "min-temp"]),
                format!(
                    "heater `{}`: sensor `{}` with a {} Ω pull-up cannot tell {} °C from {max_temp} °C on a {}-bit ADC",
                    h.name, cfg.sensor_type, pullup, h.min_temp, CHECK_ADC_BITS
                ),
                Some("check the sensor type and the board's pull-up (jumpers)".into()),
            );
            continue;
        }
        let jump_raw = d.max_slope(h.min_temp, max_temp) * cfg.runaway.jump;
        if jump_raw > full / f64::from(kiseki_proto::MAX_JUMP_DIVISOR) {
            e.at(
                h.spots.at(&["runaway/jump"]),
                format!(
                    "heater `{}`: runaway `jump` {} °C is more than a quarter of the sensor's full scale at its steepest point (the device refuses it)",
                    h.name, cfg.runaway.jump
                ),
                Some("lower `jump`; 20 °C per 250 ms report is the default".into()),
            );
            continue;
        }
        let res = d.resolution(max_temp);
        if res > RESOLUTION_WARN_C {
            warnings.push(h.spots.at(&["sensor-type", "max-temp"]).diag(
                format!(
                    "heater `{}`: poor resolution near max-temp: {res:.2} °C per ADC code at {max_temp} °C",
                    h.name
                ),
                Some("consider a sensor with a lower resistance at temperature (PT1000) or a smaller pull-up".into()),
            ));
        }
        if let Some(w) = extrapolated(
            &format!("heater `{}`", h.name),
            pts,
            max_temp,
            h.spots.at(&["max-temp", "sensor-type"]),
        ) {
            warnings.push(w);
        }
        if matches!(cfg.curve, Curve::Beta { .. }) && max_temp > 150.0 {
            warnings.push(h.spots.at(&["sensor-type", "max-temp"]).diag(
                format!(
                    "heater `{}`: a beta-only sensor model is exact only near its reference temperatures; expect several °C error at {max_temp} °C",
                    h.name
                ),
                Some("prefer a datasheet table type or `sensor-type \"points\"` with three measured points".into()),
            ));
        }
        heaters.push(cfg);
    }
    let names: Vec<String> = heaters.iter().map(|h| h.name.clone()).collect();
    let mut sensors: Vec<SensorConfig> = Vec::new();
    for s in raw_sensors {
        let (Some(r), Some((st, curve, pts))) = (&s.sensor, s.sensor_type.clone()) else {
            continue;
        };
        if names.contains(&s.name) {
            e.at(
                &s.origin,
                format!(
                    "temperature-sensor `{}`: a heater has this name already",
                    s.name
                ),
                Some("heaters and temperature sensors share one set of names (a `cool` fan names either)".into()),
            );
            continue;
        }
        let Some(sen) = lookup(devices, find_dev, e, r, "thermistor") else {
            continue;
        };
        let board = &devices[sen.device].board;
        let user = format!("temperature-sensor `{}`", s.name);
        if let Some(p) = board.resource(&sen.name).and_then(|x| x.kind.pin()) {
            claim(e, &s.origin, sen.device, p.as_str(), user.clone());
        }
        let Some(ResourceKind::Thermistor(th)) = board.resource(&sen.name).map(|r| &r.kind) else {
            continue;
        };
        let pullup = pullup_of(
            &devices[sen.device],
            th,
            &user,
            &sen.name,
            &s.origin,
            warnings,
        );
        if s.max_temp <= s.min_temp + 10.0 {
            e.at(
                s.spots.at(&["max-temp", "min-temp"]),
                format!(
                    "{user}: max-temp {} must be at least 10 °C above min-temp {}",
                    s.max_temp, s.min_temp
                ),
                None,
            );
            continue;
        }
        let cfg = SensorConfig {
            name: s.name.clone(),
            sensor: sen,
            sensor_type: st,
            curve,
            pullup,
            series: f64::from(th.series_ohm),
            min_temp: s.min_temp,
            max_temp: s.max_temp,
            origin: s.origin.clone(),
        };
        if !monotonic(
            e,
            s.spots.at(&["sensor-type", "max-temp", "min-temp"]),
            &user,
            &cfg.curve,
            pts,
            s.min_temp,
            s.max_temp,
            "min-temp..max-temp",
        ) {
            continue;
        }
        let d = cfg.divider(CHECK_ADC_BITS, CHECK_OVERSAMPLE);
        if (d.raw(s.max_temp) - d.raw(s.min_temp)).abs() < 64.0 {
            e.at(
                s.spots.at(&["sensor-type", "max-temp", "min-temp"]),
                format!(
                    "{user}: sensor `{}` with a {} Ω pull-up cannot tell {} °C from {} °C on a {}-bit ADC",
                    cfg.sensor_type, pullup, s.min_temp, s.max_temp, CHECK_ADC_BITS
                ),
                Some("check the sensor type and the board's pull-up (jumpers)".into()),
            );
            continue;
        }
        if let Some(w) = extrapolated(
            &user,
            pts,
            s.max_temp,
            s.spots.at(&["max-temp", "sensor-type"]),
        ) {
            warnings.push(w);
        }
        sensors.push(cfg);
    }
    let mut fans = Vec::new();
    for f in raw_fans {
        let Some(o) = &f.output else { continue };
        let Some(out) = lookup(devices, find_dev, e, o, "pwm-output") else {
            continue;
        };
        if let Some(p) = devices[out.device]
            .board
            .resource(&out.name)
            .and_then(|x| x.kind.pin())
        {
            claim(
                e,
                &f.origin,
                out.device,
                p.as_str(),
                format!("fan `{}`", f.name),
            );
        }
        let heater = match (&f.heater, f.on_above) {
            (Some(h), Some(t)) => {
                if !names.contains(h) {
                    e.at(
                        f.spots.at(&["heater"]),
                        format!(
                            "fan `{}`: no heater named `{h}`{}",
                            f.name,
                            e.found(h, "heater")
                        ),
                        Some(format!(
                            "{}heaters: {}",
                            did_you_mean(h, names.iter().map(String::as_str)),
                            names.join(", ")
                        )),
                    );
                    continue;
                }
                Some((h.clone(), t))
            }
            _ => None,
        };
        let mut motors = f.motors.clone();
        if let Some(m) = &mut motors {
            if let Some(bad) = m.steppers.iter().find(|s| !steppers.contains(s)) {
                e.at(
                    f.spots.at(&["with-motors"]),
                    format!(
                        "fan `{}`: `with-motors` names stepper `{bad}`, which does not exist",
                        f.name
                    ),
                    Some(format!(
                        "{}steppers: {}",
                        did_you_mean(bad, steppers.iter().map(String::as_str)),
                        steppers.join(", ")
                    )),
                );
                continue;
            }
            if steppers.is_empty() {
                e.at(
                    f.spots.at(&["with-motors"]),
                    format!(
                        "fan `{}`: `with-motors` but the config has no stepper",
                        f.name
                    ),
                    None,
                );
                continue;
            }
            if m.steppers.is_empty() {
                m.steppers = steppers.to_vec();
            }
        }
        let cool = match &f.cool {
            None => None,
            Some(c) => {
                // The reading's plausible range: the sensor's, or the
                // heater's `min-temp`..`max-temp`.
                let range = sensors
                    .iter()
                    .find(|s| s.name == c.sensor)
                    .map(|s| (s.min_temp, s.max_temp))
                    .or_else(|| {
                        heaters
                            .iter()
                            .find(|h| h.name == c.sensor)
                            .map(|h| (h.min_temp, h.max_temp))
                    });
                let Some((lo, hi)) = range else {
                    let all: Vec<&str> = sensors
                        .iter()
                        .map(|s| s.name.as_str())
                        .chain(names.iter().map(String::as_str))
                        .collect();
                    e.at(
                        f.spots.at(&["cool/sensor", "cool"]),
                        format!(
                            "fan `{}`: `cool` names `{}`, which is no temperature-sensor or heater",
                            f.name, c.sensor
                        ),
                        Some(format!(
                            "{}temperature sensors and heaters: {}",
                            did_you_mean(&c.sensor, all.iter().copied()),
                            all.join(", ")
                        )),
                    );
                    continue;
                };
                let min_temp = c.min_temp.unwrap_or(c.target - 10.0);
                let top = c.max_temp.unwrap_or(c.target);
                if min_temp - c.hysteresis <= lo || top >= hi {
                    e.at(
                        f.spots.at(&["cool/min-temp", "cool/max-temp", "cool/target", "cool/hysteresis"]),
                        format!(
                            "fan `{}`: `cool` works between {} and {top} °C, outside what `{}` can report ({lo}..{hi} °C)",
                            f.name,
                            min_temp - c.hysteresis,
                            c.sensor
                        ),
                        Some("a reading outside the sensor's `min-temp`..`max-temp` counts as a sensor fault; widen that range or move the fan's temperatures inside it".into()),
                    );
                    continue;
                }
                Some(CoolFan {
                    sensor: c.sensor.clone(),
                    params: kiseki_thermal::cooling::CoolingParams {
                        target: c.target,
                        min_temp,
                        min_duty: c.min_duty,
                        max_duty: c.max_duty,
                        hysteresis: c.hysteresis,
                        kick: c.kick,
                        fault_duty: c.fault_duty,
                        max_temp: c.max_temp,
                    },
                })
            }
        };
        fans.push(FanConfig {
            name: f.name.clone(),
            output: out,
            max_power: f.max_power,
            on_duty: heater.as_ref().and(f.on_duty).unwrap_or(1.0),
            heater,
            motors,
            cool,
            origin: f.origin.clone(),
        });
    }
    let fan_names: Vec<String> = fans.iter().map(|f| f.name.clone()).collect();
    for h in &heaters {
        if let ControlConfig::Model {
            fan: Some(fname), ..
        } = &h.control
            && !fan_names.contains(fname)
        {
            e.at(
                &h.origin,
                format!(
                    "heater `{}`: control \"model\" names fan `{fname}`, which does not exist",
                    h.name
                ),
                Some(format!("fans: {}", fan_names.join(", "))),
            );
        }
    }
    (heaters, sensors, fans)
}

fn lookup(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    e: &mut Errs,
    r: &Ref,
    ty: &str,
) -> Option<ThermalRef> {
    let di = find_dev(e, r)?;
    let board = &devices[di].board;
    let names: Vec<&str> = board
        .resources
        .iter()
        .filter(|x| x.kind.node_type() == ty)
        .map(|x| x.name.as_str())
        .collect();
    let Some(res) = board.resource(&r.resource) else {
        e.at(
            &r.origin,
            format!(
                "board `{}` has no {ty} `{}`{}",
                board.id,
                r.resource,
                board.found(&r.resource)
            ),
            Some(format!(
                "{}{ty}s on this board: {}",
                did_you_mean(&r.resource, names.iter().copied()),
                names.join(", ")
            )),
        );
        return None;
    };
    if res.kind.node_type() != ty {
        e.at(
            &r.origin,
            format!(
                "`{}:{}` is {}, not a {ty}",
                r.device,
                r.resource,
                kiseki_kdl::a_kind(res.kind.node_type())
            ),
            None,
        );
        return None;
    }
    let index = board.thermal_index(&res.name)?;
    if ty == "pwm-output" && index >= MAX_PWM_OUTPUTS {
        let usable: Vec<&str> = board
            .resources
            .iter()
            .filter(|x| {
                x.kind.node_type() == "pwm-output"
                    && board
                        .thermal_index(&x.name)
                        .is_some_and(|i| i < MAX_PWM_OUTPUTS)
            })
            .map(|x| x.name.as_str())
            .collect();
        e.at(
            &r.origin,
            format!(
                "`{}:{}` is PWM output {index}; the protocol addresses {MAX_PWM_OUTPUTS} per device (0..{})",
                r.device,
                r.resource,
                MAX_PWM_OUTPUTS - 1
            ),
            Some(format!(
                "fans and LEDs share these outputs: {} (more outputs: bean ksk-jf0j)",
                usable.join(", ")
            )),
        );
        return None;
    }
    Some(ThermalRef {
        device: di,
        index,
        name: res.name.clone(),
    })
}

/// Summary lines for heaters and fans.
pub(crate) fn summary(c: &crate::PrinterConfig) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    for h in &c.heaters {
        let d = h.divider(CHECK_ADC_BITS, CHECK_OVERSAMPLE);
        let _ = writeln!(
            s,
            "  heater {}: {}:{} (heater {}), sensor {}:{} (ADC {}) {} on {} Ω pull-up, {}..{} °C, {}, {:.2} °C/code at max-temp",
            h.name,
            c.devices[h.output.device].name,
            h.output.name,
            h.output.index,
            c.devices[h.sensor.device].name,
            h.sensor.name,
            h.sensor.index,
            h.sensor_type,
            h.pullup,
            h.min_temp,
            h.max_temp,
            match &h.control {
                ControlConfig::BangBang { hysteresis, .. } => format!("bang-bang ±{hysteresis} °C"),
                ControlConfig::Model {
                    gain,
                    time_constant,
                    dead_time,
                    ..
                } => {
                    format!("model (gain {gain}, tau {time_constant} s, dead {dead_time} s)")
                }
                ControlConfig::Pid { kp, ki, kd } => format!("pid (kp {kp}, ki {ki}, kd {kd})"),
            },
            d.resolution(h.max_temp)
        );
    }
    for t in &c.sensors {
        let _ = writeln!(
            s,
            "  temperature-sensor {}: {}:{} (ADC {}) {} on {} Ω pull-up, valid {}..{} °C",
            t.name,
            c.devices[t.sensor.device].name,
            t.sensor.name,
            t.sensor.index,
            t.sensor_type,
            t.pullup,
            t.min_temp,
            t.max_temp
        );
    }
    for l in &c.leds {
        let _ = writeln!(
            s,
            "  led {}: {}:{} (PWM output {}), {:.0} % at connect",
            l.name,
            c.devices[l.output.device].name,
            l.output.name,
            l.output.index,
            l.default * 100.0
        );
    }
    for f in &c.fans {
        let _ = writeln!(
            s,
            "  fan {}: {}:{} (fan {}){}{}",
            f.name,
            c.devices[f.output.device].name,
            f.output.name,
            f.output.index,
            if f.max_power < 1.0 {
                format!(", max-power {:.0} %", f.max_power * 100.0)
            } else {
                String::new()
            },
            match (&f.heater, &f.motors, &f.cool) {
                (Some((h, t)), _, _) => format!(
                    ", on with heater {h} above {t} °C{}",
                    if f.on_duty < 1.0 {
                        format!(" at {:.0} % of max-power", f.on_duty * 100.0)
                    } else {
                        String::new()
                    }
                ),
                (_, _, Some(k)) => format!(
                    ", keeps {} at or below {} °C ({:.0} % at {} °C to {:.0} % at {} °C{})",
                    k.sensor,
                    k.params.target,
                    k.params.min_duty * 100.0,
                    k.params.min_temp,
                    k.params.max_duty * 100.0,
                    k.params.target,
                    k.params
                        .max_temp
                        .map_or(String::new(), |m| format!("; machine fault at {m} °C"))
                ),
                (_, Some(m), _) => format!(
                    ", {:.0} % while a stepper is enabled ({}), {:.0} % {} s after the last is released",
                    m.duty * 100.0,
                    m.steppers.join(", "),
                    m.idle_duty * 100.0,
                    m.off_delay
                ),
                _ => String::new(),
            }
        );
    }
    s
}
