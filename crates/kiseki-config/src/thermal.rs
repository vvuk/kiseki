// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `heater` and `fan` nodes (docs/config.md, "Heaters and fans"):
//! parsing, resolution against the board files and validation, including
//! the sensor-resolution warnings.

use crate::{Errs, Origin, Ref, parse};
use kiseki_board::model::ResourceKind;
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;
use kiseki_thermal::sensor::{Curve, Divider};

/// ADC resolution assumed for config-time checks (the device reports its
/// own at bring-up, which the machine uses).
pub const CHECK_ADC_BITS: u8 = 12;
/// Conversions per report assumed for config-time checks.
pub const CHECK_OVERSAMPLE: u8 = 16;
/// Warn when one ADC code is worth more than this many °C at `max-temp`.
pub const RESOLUTION_WARN_C: f64 = 1.0;

const HEATER_CHILDREN: &str = "sensor-type, min-temp, max-temp, max-target, max-power, pwm-period-ms, \
     min-extrude-temp, control, runaway";
const FAN_CHILDREN: &str = "max-power, heater, on-above, on-duty, with-motors, cool";
const COOL_CHILDREN: &str =
    "target, min-temp, min-duty, max-duty, hysteresis, kick, fault-duty, max-temp";
const SENSOR_CHILDREN: &str = "sensor-type, min-temp, max-temp";
const LED_CHILDREN: &str = "default, max-power";
const WITH_MOTORS_CHILDREN: &str = "steppers, duty, idle-duty, off-delay";
const RUNAWAY_CHILDREN: &str = "heating-window, heating-rise, hold-band, hold-time, stuck-rise, \
     stuck-grace, passive-ceiling, device-window, device-rise, jump, stuck-time";
/// Shortest `stuck-grace` accepted, s: it is also the rate rule's window,
/// and a window of a few samples never sees a rise (review of ksk-mxbp).
pub const MIN_STUCK_GRACE: f64 = 10.0;

/// How a heater is controlled.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlConfig {
    /// Bang-bang with hysteresis (°C, half band).
    BangBang {
        /// Half band, °C.
        hysteresis: f64,
        /// Predictive switch-off horizon, s: off once `temp + rate x lead`
        /// reaches `target + hysteresis` (`None`: 0 for a bed, else 5 s).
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
    /// Device stuck-reading time, s (0 = off).
    pub stuck_time: f64,
}

impl RunawayConfig {
    fn defaults(bed: bool) -> Self {
        let m = if bed {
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
    /// Time-proportioning period, ms.
    pub pwm_period_ms: u16,
    /// Extrusion allowed from this temperature (extruder heaters).
    pub min_extrude_temp: Option<f64>,
    /// Control.
    pub control: ControlConfig,
    /// Runaway numbers.
    pub runaway: RunawayConfig,
    /// Defaults were those of a bed (`max-temp` <= 150 °C).
    pub bed: bool,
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
    output: Option<Ref>,
    sensor: Option<Ref>,
    sensor_type: Option<SensorType>,
    min_temp: f64,
    max_temp: Option<f64>,
    max_target: Option<f64>,
    max_power: f64,
    pwm_period_ms: u16,
    min_extrude_temp: Option<f64>,
    control: Option<ControlConfig>,
    runaway: Vec<(String, f64, Origin)>,
    origin: Origin,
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
/// own error dominates; docs/thermal.md "Sensor curves").
fn extrapolated(
    user: &str,
    top: Option<f64>,
    max_temp: f64,
    origin: &Origin,
) -> Option<kiseki_kdl::Diagnostic> {
    let top = top.filter(|&t| max_temp > t)?;
    Some(origin.diag(
        format!(
            "{user}: max-temp {max_temp} °C is {} °C above the highest point ({top} °C); readings there are extrapolated",
            max_temp - top
        ),
        Some("check the readings against a reference thermometer up there before printing that hot, or add a point near max-temp".into()),
    ))
}

/// A parsed `sensor-type`: its name, the curve, and for `points` the
/// highest point's temperature (above it the curve is extrapolated).
type SensorType = (String, Curve, Option<f64>);

fn sensor_type(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<SensorType> {
    let kind = str_arg(ctx, c, 0, "the sensor type")?;
    let off = c.span().offset();
    let mut top = None;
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
            top = pts.iter().map(|p| p.0).reduce(f64::max);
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
    Some((kind, curve, top))
}

fn control(ctx: &mut Ctx<'_>, c: &KdlNode) -> Option<ControlConfig> {
    shape(ctx, c, 1, &[], true);
    let kind = str_arg(ctx, c, 0, "the control kind (\"bang-bang\" or \"model\")")?;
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
                    _ => unknown_child(ctx, "control \"bang-bang\"", k, "hysteresis, lead"),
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
                    _ => unknown_child(
                        ctx,
                        "control \"model\"",
                        k,
                        "gain, time-constant, dead-time, fan-loss, fan, response, ambient",
                    ),
                }
            }
            let (Some(gain), Some(time_constant), Some(dead_time)) = (g, tau, dead) else {
                ctx.err_help(
                    c.span().offset(),
                    "control \"model\" needs `gain`, `time-constant` and `dead-time`",
                    Some("run the heater calibration (`calibrate <heater> <temp>`) and copy its result here"),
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
        k => {
            ctx.err_help(
                c.span().offset(),
                format!("unknown control `{k}`"),
                Some("use \"bang-bang\" or \"model\""),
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
        output,
        sensor,
        sensor_type: None,
        min_temp: 0.0,
        max_temp: None,
        max_target: None,
        max_power: 1.0,
        pwm_period_ms: 100,
        min_extrude_temp: None,
        control: None,
        runaway: Vec::new(),
        origin: ctx.origin(node.span().offset()),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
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
            "pwm-period-ms" => match ranged(ctx, c, 10.0, 10_000.0) {
                Some(v) => h.pwm_period_ms = v.round() as u16,
                None => ok = false,
            },
            "min-extrude-temp" => {
                h.min_extrude_temp = ranged(ctx, c, 0.0, 500.0);
                ok &= h.min_extrude_temp.is_some();
            }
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
                    if !RUNAWAY_CHILDREN.split(", ").any(|x| x == n) {
                        unknown_child(ctx, "runaway", k, RUNAWAY_CHILDREN);
                        ok = false;
                        continue;
                    }
                    match ranged(ctx, k, 0.0, 3600.0) {
                        Some(v) => {
                            h.runaway
                                .push((n.to_string(), v, ctx.origin(k.span().offset())))
                        }
                        None => ok = false,
                    }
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
            node.span().offset(),
            format!("heater `{}` needs `sensor-type`", h.name),
            Some(format!("built in: {}", Curve::BUILTIN.join(", "))),
        );
        ok = false;
    }
    if h.max_temp.is_none() && !seen.iter().any(|s| s == "max-temp") {
        ctx.err_help(
            node.span().offset(),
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
            node.span().offset(),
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
                c.span().offset(),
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
            node.span().offset(),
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
    let mut heaters = Vec::new();
    for h in raw_heaters {
        let (Some(o), Some(s), Some((st, curve, top)), Some(max_temp)) =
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
        let bed = max_temp <= 150.0;
        let mut runaway = RunawayConfig::defaults(bed);
        for (k, v, _) in &h.runaway {
            let slot = match k.as_str() {
                "heating-window" => &mut runaway.heating_window,
                "heating-rise" => &mut runaway.heating_rise,
                "hold-band" => &mut runaway.hold_band,
                "hold-time" => &mut runaway.hold_time,
                "stuck-rise" => &mut runaway.stuck_rise,
                "stuck-grace" => &mut runaway.stuck_grace,
                "passive-ceiling" => &mut runaway.passive_ceiling,
                "device-window" => &mut runaway.device_window,
                "device-rise" => &mut runaway.device_rise,
                "jump" => &mut runaway.jump,
                _ => &mut runaway.stuck_time,
            };
            *slot = *v;
        }
        // The device's caps (kiseki-proto), checked here so bring-up never
        // meets a generic `BadLimits`.
        let max_window = f64::from(kiseki_proto::MAX_RUNAWAY_WINDOW_MS) / 1000.0;
        let max_stuck = f64::from(kiseki_proto::MAX_STUCK_REPORTS) / 4.0;
        if !(1.0..=max_window).contains(&runaway.device_window)
            || runaway.device_rise <= 0.0
            || runaway.jump <= 0.0
            || runaway.heating_window <= 0.0
            || !(runaway.stuck_time > 0.0 && runaway.stuck_time <= max_stuck)
        {
            e.at(
                &h.origin,
                format!(
                    "heater `{}`: runaway `device-window` must be 1..={max_window} s, `stuck-time` above 0 and at most {max_stuck} s (it cannot be off), `device-rise`, `jump` and `heating-window` positive",
                    h.name
                ),
                Some("these are the device's own limits; it refuses anything else".into()),
            );
            continue;
        }
        if runaway.stuck_grace < MIN_STUCK_GRACE {
            e.at(
                &h.origin,
                format!(
                    "heater `{}`: runaway `stuck-grace` {} s is below {MIN_STUCK_GRACE} s",
                    h.name, runaway.stuck_grace
                ),
                Some(format!(
                    "`stuck-grace` is also the window of the \"stuck on\" rate rule; a shorter window never sees a rise of `stuck-rise`, which would switch the rule off; use at least `stuck-grace {MIN_STUCK_GRACE}`"
                )),
            );
            continue;
        }
        // The passive ceiling leaves at least one `stuck-rise` below
        // `max-temp`, so the rule can fire before the device's cut-off. An
        // explicit value above that is refused; the default is lowered to it
        // (a heater with a low `max-temp`, e.g. a chamber heater).
        let max_ceiling = max_temp - runaway.stuck_rise;
        if runaway.passive_ceiling > max_ceiling {
            if h.runaway.iter().any(|(k, _, _)| k == "passive-ceiling") {
                e.at(
                    &h.origin,
                    format!(
                        "heater `{}`: runaway `passive-ceiling` {} °C is above max-temp {max_temp} - stuck-rise {} = {max_ceiling} °C",
                        h.name, runaway.passive_ceiling, runaway.stuck_rise
                    ),
                    Some("above it the \"stuck on\" rule could not fire before the device's max-temp cut-off; the ceiling is the hottest the surroundings (an enclosure, a heated chamber) can make the heater while it is off".into()),
                );
                continue;
            }
            warnings.push(h.origin.diag(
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
        if max_temp <= h.min_temp + 10.0 {
            e.at(
                &h.origin,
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
                &h.origin,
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
            pwm_period_ms: h.pwm_period_ms,
            min_extrude_temp: h.min_extrude_temp,
            control: h.control.clone().unwrap_or(ControlConfig::BangBang {
                hysteresis: 2.0,
                lead: None,
            }),
            runaway,
            bed,
            origin: h.origin.clone(),
        };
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
                &h.origin,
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
                &h.origin,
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
            warnings.push(h.origin.diag(
                format!(
                    "heater `{}`: poor resolution near max-temp: {res:.2} °C per ADC code at {max_temp} °C (sensor `{}`, {} Ω pull-up, {}-bit ADC)",
                    h.name, cfg.sensor_type, pullup, CHECK_ADC_BITS
                ),
                Some("readings and control get coarse up there; a sensor with a lower resistance at temperature (PT1000) or a smaller pull-up resolves better".into()),
            ));
        }
        if let Some(w) = extrapolated(&format!("heater `{}`", h.name), top, max_temp, &h.origin) {
            warnings.push(w);
        }
        if matches!(cfg.curve, Curve::Beta { .. }) && max_temp > 150.0 {
            warnings.push(h.origin.diag(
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
        let (Some(r), Some((st, curve, top))) = (&s.sensor, s.sensor_type.clone()) else {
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
                &s.origin,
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
        let d = cfg.divider(CHECK_ADC_BITS, CHECK_OVERSAMPLE);
        if (d.raw(s.max_temp) - d.raw(s.min_temp)).abs() < 64.0 {
            e.at(
                &s.origin,
                format!(
                    "{user}: sensor `{}` with a {} Ω pull-up cannot tell {} °C from {} °C on a {}-bit ADC",
                    cfg.sensor_type, pullup, s.min_temp, s.max_temp, CHECK_ADC_BITS
                ),
                Some("check the sensor type and the board's pull-up (jumpers)".into()),
            );
            continue;
        }
        if let Some(w) = extrapolated(&user, top, s.max_temp, &s.origin) {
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
                        &f.origin,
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
                    &f.origin,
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
                    &f.origin,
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
                        &f.origin,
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
                        &f.origin,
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
