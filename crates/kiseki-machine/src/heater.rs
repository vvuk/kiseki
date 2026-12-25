// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Heaters in the machine: device configuration from the printer config,
//! the control step (once per device thermal report), host-side runaway
//! monitoring, targets, status and run-window hold statistics. Owned and
//! driven by `crate::peripherals::Peripherals`.
//!
//! The device does the safety it can without temperatures
//! (`kiseki-fw-core::thermal`); this layer converts raw readings with the
//! sensor model, runs the controller and sends every output as a duty with
//! a deadline [`HOLD`] after the report it answers (device tick), so the
//! heater stops on its own when this loop stops.

use crate::MachineError;
use crate::peripherals::{FanRt, duty16};
use kiseki_config::{ControlConfig, HeaterConfig, PrinterConfig};
use kiseki_host::HostError;
use kiseki_host::trigger::Device;
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use kiseki_thermal::control::{BangBang, ControlInput, Controller, ModelController};
use kiseki_thermal::model::{Sample, ThermalModel};
use kiseki_thermal::monitor::{Alarm, Monitor, MonitorParams, melt_duty};
use kiseki_thermal::pid::{Pid, PidGains};
use kiseki_thermal::sensor::Divider;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The number of a heater's queued targets still in the queue: a
/// [`QueuedTarget`] is taken when one is queued and travels inside the
/// queued action, so the count drops when the action has run or is
/// dropped with the queue (stop, fault), whichever happens. An all-off
/// and the end of a calibration do not drop the queue: they give the
/// heater a fresh counter instead (the targets queued before are no-ops
/// when due), see `Peripherals::all_off_checked` and
/// `Machine::calibration_end`.
#[derive(Debug, Default, Clone)]
pub(crate) struct QueuedTargets(Arc<AtomicUsize>);

impl QueuedTargets {
    /// One more queued target until the returned token is dropped.
    pub(crate) fn take(&self) -> QueuedTarget {
        self.0.fetch_add(1, Ordering::SeqCst);
        QueuedTarget(self.0.clone())
    }

    /// Whether `t` was taken from this counter, not from one it replaced.
    pub(crate) fn counts(&self, t: &QueuedTarget) -> bool {
        Arc::ptr_eq(&self.0, &t.0)
    }

    /// Whether any queued target is still in the queue.
    pub(crate) fn any(&self) -> bool {
        self.0.load(Ordering::SeqCst) > 0
    }
}

/// One queued target in the queue (see [`QueuedTargets`]).
#[derive(Debug)]
pub(crate) struct QueuedTarget(Arc<AtomicUsize>);

impl Drop for QueuedTarget {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Deadline of a heater command after the report it answers. PROPOSED:
/// eight report periods, well below the device cap
/// (`HEATER_MAX_HOLD_MS`, 3 s) and the 5 s host-loss timeout.
pub const HOLD: std::time::Duration = std::time::Duration::from_secs(2);

/// Default predictive switch-off horizon of a hotend's bang-bang, s
/// (beds: 0). PROPOSED.
pub const DEFAULT_LEAD_S: f64 = 5.0;

/// One heater's state, for status output.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaterStatus {
    /// Config name.
    pub name: String,
    /// Temperature, °C (`None`: no valid reading yet, or sensor fault).
    pub temp: Option<f64>,
    /// Target, °C (0 = off).
    pub target: f64,
    /// Duty the device applies now, 0..1.
    pub duty: f64,
    /// Resolution at the current temperature, °C per ADC code.
    pub resolution: Option<f64>,
    /// Controller name.
    pub control: &'static str,
    /// How well the current target is held (the last target's when the
    /// heater is off or not settled yet); `None` before any target settled.
    pub hold: Option<HoldStats>,
}

/// Deviation of the readings from a target once settled (the first reading
/// within [`HOLD_SETTLED`] of it), until the target changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldStats {
    /// The target, °C.
    pub target: f64,
    /// Lowest reading minus the target, °C.
    pub min: f64,
    /// Highest reading minus the target, °C.
    pub max: f64,
    /// Readings counted.
    pub samples: u64,
}

/// One heater over a run window (a batch or a job, from
/// [`crate::Machine::start_heater_window`]): only readings taken inside the
/// window count.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaterRun {
    /// Config name.
    pub name: String,
    /// A non-zero target was set at some time in the window.
    pub touched: bool,
    /// The last target that settled in the window, with only the
    /// window's readings (a target settled before the window counts from
    /// the window's first reading).
    pub hold: Option<HoldStats>,
    /// Targets that settled in the window before `hold`'s.
    pub earlier: u64,
    /// The target at the end of the window settled in it (`hold` is its).
    pub settled_now: bool,
    /// Temperature now, °C.
    pub temp: Option<f64>,
    /// Target now, °C.
    pub target: f64,
}

/// A target counts as reached (hold statistics start) within this, °C.
pub const HOLD_SETTLED: f64 = 1.0;

impl HeaterRt {
    /// Duty the device applies now, 0..1 (telemetry).
    pub(crate) fn duty_now(&self) -> f64 {
        self.applied
    }
}

pub(crate) struct HeaterRt {
    pub cfg: HeaterConfig,
    /// The device configuration sent at connect (re-sent to re-arm).
    device_cfg: kiseki_proto::HeaterConfig,
    pub divider: Divider,
    controller: Box<dyn Controller>,
    model: Option<ThermalModel>,
    model_fan: Option<usize>,
    monitor: Monitor,
    /// Filament fed since the last report, mm³ (a toolhead's heater).
    pub fed: f64,
    pub target: f64,
    pub temp: Option<f64>,
    /// Host time of the last report of this heater's device (the range
    /// wait's freshness): `None` until the first.
    pub seen: Option<std::time::Instant>,
    pub(crate) applied: f64,
    /// The device reports this heater armed (last report).
    pub armed: bool,
    /// Reports still to skip for the disarm rule after a re-arm (a report
    /// sent before the configuration may arrive after it).
    rearm_grace: u8,
    /// The highest target this heater was lowered from since it last
    /// rose (the commit-time cold-extrusion rule: lowered from at least
    /// `min-extrude-temp` to below it).
    pub lowered_from: Option<f64>,
    /// Queued targets (M104/M140 in a stream) not yet applied or dropped
    /// (the queue-time cold-extrusion rule: with none, the target now is
    /// the target in force when a move queued now runs).
    pub(crate) queued: QueuedTargets,
    pub last_tick: Option<Tick>,
    /// Seconds of device time since the first report.
    pub time: f64,
    /// Calibration: a fixed duty instead of the controller.
    pub manual: Option<f64>,
    /// Calibration: samples recorded per report.
    pub record: Option<Vec<Sample>>,
    /// Calibration: the fan whose duty is recorded (index into fans).
    pub record_fan: Option<usize>,
    /// Hold statistics of the current target (once settled), and of the
    /// previous one.
    hold: Option<HoldStats>,
    prev_hold: Option<HoldStats>,
    /// Run window: the current target's hold over the window's readings,
    /// the last closed one, the number closed, and whether a non-zero
    /// target was set in the window.
    run_cur: Option<HoldStats>,
    run_last: Option<HoldStats>,
    run_closed: u64,
    run_touched: bool,
}

impl HeaterRt {
    fn track(&mut self, temp: f64) {
        if self.target <= 0.0 {
            return;
        }
        let d = temp - self.target;
        match &mut self.hold {
            Some(h) => {
                h.min = h.min.min(d);
                h.max = h.max.max(d);
                h.samples += 1;
            }
            None if d.abs() <= HOLD_SETTLED => {
                self.hold = Some(HoldStats {
                    target: self.target,
                    min: d,
                    max: d,
                    samples: 1,
                });
            }
            None => {}
        }
        if self.hold.is_some() {
            match &mut self.run_cur {
                Some(h) => {
                    h.min = h.min.min(d);
                    h.max = h.max.max(d);
                    h.samples += 1;
                }
                None => {
                    self.run_cur = Some(HoldStats {
                        target: self.target,
                        min: d,
                        max: d,
                        samples: 1,
                    })
                }
            }
        }
    }

    fn target_changed(&mut self) {
        if let Some(h) = self.hold.take() {
            self.prev_hold = Some(h);
        }
        if let Some(h) = self.run_cur.take() {
            self.run_last = Some(h);
            self.run_closed += 1;
        }
        if self.target > 0.0 {
            self.run_touched = true;
        }
    }

    pub(crate) fn start_window(&mut self) {
        self.run_cur = None;
        self.run_last = None;
        self.run_closed = 0;
        self.run_touched = self.target > 0.0;
    }

    pub(crate) fn run(&self) -> HeaterRun {
        let (hold, earlier) = match self.run_cur {
            Some(h) => (Some(h), self.run_closed),
            None => (self.run_last, self.run_closed.saturating_sub(1)),
        };
        HeaterRun {
            name: self.cfg.name.clone(),
            touched: self.run_touched,
            hold,
            earlier,
            settled_now: self.run_cur.is_some(),
            temp: self.temp,
            target: self.target,
        }
    }
}

impl HeaterRt {
    /// Check heater `h` against its device's thermal resources, send its
    /// device configuration and build its runtime state.
    pub(crate) fn connect<L: BlockingLink>(
        h: &HeaterConfig,
        cfg: &PrinterConfig,
        info: ThermalInfo,
        devs: &mut [Device<L>],
    ) -> Result<HeaterRt, MachineError>
    where
        L::Error: std::fmt::Debug,
    {
        let dev = h.output.device;
        let missing = |dev: usize, what: String| MachineError::MissingResource {
            device: cfg.devices[dev].name.clone(),
            what,
        };
        if h.output.index >= info.heaters || h.sensor.index >= info.adc_channels {
            return Err(missing(
                dev,
                format!(
                    "heater `{}` uses heater {} and ADC channel {}; the device has {} heaters and {} channels",
                    h.name, h.output.index, h.sensor.index, info.heaters, info.adc_channels
                ),
            ));
        }
        let divider = h.divider(info.adc_bits, info.oversample);
        let per_s = f64::from(devs[dev].info.caps.tick_rate_hz.max(1))
            / f64::from(info.report_ticks.max(1));
        let dc = device_config(h, &divider, per_s);
        devs[dev]
            .client
            .configure_heater(&dc)
            .map_err(|e| MachineError::Device {
                device: cfg.devices[dev].name.clone(),
                source: e,
            })?;
        let (controller, model, model_fan) = controller_of(h, cfg);
        let monitor = Monitor::new(monitor_params(h));
        Ok(HeaterRt {
            cfg: h.clone(),
            device_cfg: dc,
            divider,
            controller,
            model,
            model_fan,
            monitor,
            fed: 0.0,
            target: 0.0,
            temp: None,
            seen: None,
            applied: 0.0,
            last_tick: None,
            time: 0.0,
            manual: None,
            record: None,
            record_fan: None,
            hold: None,
            prev_hold: None,
            run_cur: None,
            run_last: None,
            run_closed: 0,
            run_touched: false,
            armed: true,
            rearm_grace: 0,
            lowered_from: None,
            queued: QueuedTargets::default(),
        })
    }

    /// One report of this heater's device: reading, hold statistics,
    /// calibration record, runaway monitor, control and the duty sent
    /// with its deadline. `control`: false while faulted (duty 0). The
    /// first new alarm goes into `new_alarm`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_report<L: BlockingLink>(
        &mut self,
        r: &ThermalReport,
        rate: f64,
        now: Option<std::time::Instant>,
        control: bool,
        fans: &[FanRt],
        new_alarm: &mut Option<String>,
        d: &mut Device<L>,
    ) where
        L::Error: std::fmt::Debug,
    {
        let h = self;
        let raw = r.raw.get(usize::from(h.cfg.sensor.index)).copied();
        let dt = match h.last_tick {
            Some(t) => f64::from(r.tick.wrapping_sub(t)) / rate,
            None => 0.0,
        };
        h.last_tick = Some(r.tick);
        h.seen = now;
        h.time += dt;
        h.armed = h.cfg.output.index < 8 && r.armed & (1 << h.cfg.output.index) != 0;
        if h.rearm_grace > 0 {
            h.rearm_grace -= 1;
        } else if control && !h.armed && (h.target > 0.0 || h.manual.is_some_and(|m| m > 0.0)) {
            // The device dropped the heater (host-loss expiry,
            // disconnect, a one-shot liveness fault) while the
            // host wants heat: fault now, not at "not heating".
            new_alarm.get_or_insert(format!(
                "heater `{}`: disarmed by the device while heating (target {:.1} °C)",
                h.cfg.name, h.target
            ));
            h.target = 0.0;
            h.manual = None;
        }
        h.applied = f64::from(
            r.duty
                .get(usize::from(h.cfg.output.index))
                .copied()
                .unwrap_or(0),
        ) / 65_535.0;
        // Taken with every report, whether a model uses it or not: what piles
        // up would read as one burst later.
        let flow = if dt > 0.0 {
            std::mem::take(&mut h.fed) / dt
        } else {
            0.0
        };
        h.temp = raw
            .filter(|&v| v != RAW_INVALID)
            .map(|v| h.divider.temperature(f64::from(v)));
        let fan = h
            .model_fan
            .and_then(|i| fans.get(i))
            .map_or(0.0, |f| if f.forced { 1.0 } else { f.duty });
        let Some(temp) = h.temp else {
            return;
        };
        h.track(temp);
        if let Some(rec) = h.record.as_mut() {
            let rf = h
                .record_fan
                .and_then(|i| fans.get(i))
                .map_or(fan, |f| if f.forced { 1.0 } else { f.duty });
            rec.push(Sample {
                t: h.time,
                temp,
                u: h.applied,
                fan: rf,
            });
        }
        h.monitor.melt = h
            .model
            .as_ref()
            .map_or(0.0, |m| melt_duty(flow, temp, m.ambient, h.cfg.wattage));
        // A calibration replaces the model: the old one, which may be wrong
        // or know nothing of the fan, does not judge it.
        let model = h.model.as_ref().filter(|_| h.record.is_none());
        if let Some(a) = h.monitor.update(
            h.time,
            temp,
            h.target,
            h.applied,
            h.cfg.max_power,
            fan,
            model,
        ) {
            new_alarm.get_or_insert(format!("heater `{}`: {a}", h.cfg.name));
            if matches!(a, Alarm::StuckOn { .. }) {
                h.target = 0.0;
            }
        }
        let duty = if !control {
            0.0
        } else if let Some(m) = h.manual {
            m.clamp(0.0, h.cfg.max_power)
        } else if h.target > 0.0 {
            h.controller.update(&ControlInput {
                dt: if dt > 0.0 { dt } else { 0.25 },
                temp,
                target: h.target,
                fan,
                max_power: h.cfg.max_power,
            })
        } else {
            0.0
        };
        let duty = if duty.is_finite() && h.controller.healthy() {
            duty
        } else {
            new_alarm.get_or_insert(format!("heater `{}`: {}", h.cfg.name, Alarm::NotFinite));
            h.target = 0.0;
            0.0
        };
        let until = r.tick.wrapping_add((HOLD.as_secs_f64() * rate) as u32);
        let _ = d.client.set_heater(h.cfg.output.index, duty16(duty), until);
    }

    /// What the runaway monitor found that is no fault.
    pub(crate) fn take_warning(&mut self) -> Option<String> {
        let w = self.monitor.warning.take()?;
        Some(format!("heater `{}`: {w}", self.cfg.name))
    }

    /// Target 0, calibration duty dropped, controller and monitor reset
    /// (the all-off; the caller sends the zero duty).
    pub(crate) fn clear_target(&mut self) {
        // Record the drop like [`Self::set_target`] does, so the commit-time
        // cold-extrusion guard stops queued extruding moves after an
        // all-off (`TURN_OFF_HEATERS`), exactly as it does after `M104 S0`
        // (audit finding 4). Fault/shutdown all-offs clear the queue
        // anyway, so the extra state cannot make them stricter.
        if self.target > 0.0 {
            self.lowered_from = Some(
                self.lowered_from
                    .map_or(self.target, |f| f.max(self.target)),
            );
        }
        self.target = 0.0;
        self.manual = None;
        self.controller.reset();
        self.monitor.target_changed();
        self.target_changed();
    }

    /// Run `control` from now on, with the heater off: the controller, the
    /// model the monitor and the feed-forward use and the model's fan are
    /// built as at [`Self::connect`]. The monitor stays, with what it has
    /// seen of this heater: its numbers do not come from the control.
    pub(crate) fn set_control(&mut self, control: ControlConfig, cfg: &PrinterConfig) {
        self.clear_target();
        self.fed = 0.0;
        self.cfg.control = control;
        (self.controller, self.model, self.model_fan) = controller_of(&self.cfg, cfg);
    }

    /// Send the device configuration again (re-arm); the disarm rule skips
    /// the next [`REARM_GRACE`] reports.
    pub(crate) fn rearm<L: BlockingLink>(&mut self, d: &mut Device<L>) -> Result<(), HostError>
    where
        L::Error: std::fmt::Debug,
    {
        d.client.configure_heater(&self.device_cfg)?;
        self.armed = true;
        self.rearm_grace = REARM_GRACE;
        Ok(())
    }

    /// Check a target against this heater's limits (nothing changes).
    pub(crate) fn check_target(&self, t: f64) -> Result<(), MachineError> {
        let h = self;
        if !t.is_finite() || t < 0.0 {
            return Err(MachineError::Refused(format!(
                "target {t} °C: not a temperature"
            )));
        }
        let max = h.cfg.max_target;
        if t > max {
            return Err(MachineError::Refused(format!(
                "heater `{}`: target {t} °C is above max-target {max} °C",
                h.cfg.name
            )));
        }
        Ok(())
    }

    /// Set an already checked target (0 = off).
    pub(crate) fn set_target(&mut self, t: f64) {
        let h = self;
        if t != h.target {
            if h.target == 0.0 {
                h.controller.reset();
            }
            h.lowered_from = if t < h.target {
                Some(h.lowered_from.map_or(h.target, |f| f.max(h.target)))
            } else if h.lowered_from.is_some_and(|f| t >= f) {
                None
            } else {
                h.lowered_from
            };
            h.target = t;
            h.monitor.target_changed();
            h.target_changed();
        }
    }

    /// This heater's status.
    pub(crate) fn status(&self) -> HeaterStatus {
        let h = self;
        HeaterStatus {
            name: h.cfg.name.clone(),
            temp: h.temp,
            target: h.target,
            duty: h.applied,
            resolution: h.temp.map(|t| h.divider.resolution(t)),
            control: if h.manual.is_some() {
                "calibration"
            } else {
                h.controller.name()
            },
            hold: h.hold.or(h.prev_hold),
        }
    }
}

/// What runs heater `h`'s `control`: the controller, its model and that
/// model's fan (an index into the config's fans).
fn controller_of(
    h: &HeaterConfig,
    cfg: &PrinterConfig,
) -> (Box<dyn Controller>, Option<ThermalModel>, Option<usize>) {
    let (controller, model, fan_name): (Box<dyn Controller>, _, _) = match &h.control {
        ControlConfig::BangBang { hysteresis, lead } => {
            let lead = lead.unwrap_or(default_lead(h));
            (Box::new(BangBang::with_lead(*hysteresis, lead)), None, None)
        }
        ControlConfig::Model {
            gain,
            time_constant,
            dead_time,
            fan_loss,
            fan,
            response,
            ambient,
        } => {
            let m = ThermalModel {
                gain: *gain,
                time_constant: *time_constant,
                dead_time: *dead_time,
                fan_loss: *fan_loss,
                ambient: *ambient,
            };
            (
                Box::new(ModelController::new(m, *response)),
                Some(m),
                fan.clone(),
            )
        }
        ControlConfig::Pid { kp, ki, kd } => {
            let gains = PidGains {
                kp: *kp,
                ki: *ki,
                kd: *kd,
            };
            (Box::new(Pid::new(gains)), None, None)
        }
    };
    let model_fan = fan_name.and_then(|n: String| cfg.fans.iter().position(|f| f.name == n));
    (controller, model, model_fan)
}

/// Reports skipped by the disarm rule after a re-arm (reports queued
/// before the configuration reply still show the heater disarmed).
const REARM_GRACE: u8 = 2;

/// A bang-bang controller's `lead` when the config sets none: 0 for a
/// bed-like kind, [`DEFAULT_LEAD_S`] for a `hotend` (by kind, K-792).
fn default_lead(h: &HeaterConfig) -> f64 {
    if h.kind.bed_like() {
        0.0
    } else {
        DEFAULT_LEAD_S
    }
}

/// The host's runaway rules of heater `h`: its config's `runaway` values
/// over the base of its kind (the bed's for a bed-like kind, K-792).
pub(crate) fn monitor_params(h: &HeaterConfig) -> MonitorParams {
    let r = &h.runaway;
    let base = if h.kind.bed_like() {
        MonitorParams::bed()
    } else {
        MonitorParams::hotend()
    };
    MonitorParams {
        heating_window: r.heating_window,
        heating_rise: r.heating_rise,
        heating_duty: 0.9,
        hold_band: r.hold_band,
        hold_time: r.hold_time,
        stuck_rise: r.stuck_rise,
        stuck_grace: r.stuck_grace,
        passive_ceiling: r.passive_ceiling,
        ..base
    }
}

/// The device-side configuration of heater `h`: every limit converted to
/// raw units with its divider (PROPOSED numbers in docs/thermal.md).
pub(crate) fn device_config(
    h: &HeaterConfig,
    d: &Divider,
    reports_per_s: f64,
) -> kiseki_proto::HeaterConfig {
    let r = |t: f64| d.raw(t);
    let clamp16 = |v: f64| v.round().clamp(0.0, 65_534.0) as u16;
    let (cold, hot, beyond) = (r(h.min_temp), r(h.max_temp), r(h.max_temp + 40.0));
    let rising = d.rising();
    // Valid range: the cold limit at min-temp, the hot side 40 °C past
    // max-temp (a reading between max-temp and there is OverTemp, beyond
    // it a shorted/open sensor).
    let (raw_min, raw_max) = if rising {
        (clamp16(cold), clamp16(beyond))
    } else {
        (clamp16(beyond), clamp16(cold))
    };
    let rw = &h.runaway;
    let jump = d.max_slope(h.min_temp, h.max_temp) * rw.jump;
    let rise = d.min_slope(h.min_temp, h.max_temp) * rw.device_rise;
    kiseki_proto::HeaterConfig {
        heater: h.output.index,
        channel: h.sensor.index,
        rising,
        raw_min,
        raw_max,
        raw_hot: clamp16(hot),
        max_duty: duty16(h.max_power),
        pwm_period_ms: h.pwm_period_ms,
        max_jump: clamp16(jump.max(f64::from(d.oversample))),
        // Within the device's cap whatever its report rate (the config
        // bounds `stuck-time` at 4 reports/s, fw-core's rate).
        stuck_reports: (rw.stuck_time * reports_per_s)
            .round()
            .clamp(1.0, f64::from(kiseki_proto::MAX_STUCK_REPORTS)) as u16,
        runaway: RunawayRule {
            min_duty: duty16(0.9 * h.max_power).max(1),
            window_ms: (rw.device_window * 1000.0).round() as u32,
            // At least one ADC code: below that the rule would see noise.
            min_rise: clamp16(rise.max(f64::from(d.oversample))),
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A queued target counts until its token drops (run or dropped).
    #[test]
    fn queued_targets_count_until_dropped() {
        let q = QueuedTargets::default();
        assert!(!q.any());
        let a = q.take();
        let b = q.clone().take();
        assert!(q.any());
        drop(a);
        assert!(q.any());
        assert!(q.counts(&b) && !QueuedTargets::default().counts(&b));
        drop(b);
        assert!(!q.any());
    }

    /// A rising sensor (the Sovol Zero's hotend) gets its range the other
    /// way round from an NTC: raw_min = raw(min-temp), raw_hot =
    /// raw(max-temp), raw_max = raw(max-temp + 40), strictly in that order,
    /// so the device accepts it and an open (full scale) or a short (0)
    /// reading falls outside (K-601 review, finding 6).
    #[test]
    fn device_config_orders_a_rising_sensors_range() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let cfg =
            kiseki_config::PrinterConfig::load(root.join("configs/printers/sovol-zero.kdl"), &o)
                .unwrap();
        for (name, rising) in [("hotend", true), ("bed", false)] {
            let h = cfg.heaters.iter().find(|h| h.name == name).unwrap();
            let d = h.divider(12, 16);
            let c = device_config(h, &d, 4.0);
            assert_eq!(c.rising, rising, "{name}");
            assert!(
                c.raw_min < c.raw_hot && c.raw_hot < c.raw_max,
                "{name}: {c:?}"
            );
            let r = |t: f64| d.raw(t).round() as u16;
            let (cold, beyond) = if rising {
                (c.raw_min, c.raw_max)
            } else {
                (c.raw_max, c.raw_min)
            };
            assert_eq!(
                (cold, c.raw_hot, beyond),
                (r(h.min_temp), r(h.max_temp), r(h.max_temp + 40.0)),
                "{name}"
            );
            // Open and short are out of range on both sides.
            assert!(u32::from(c.raw_max) < 16 * 4095, "{name}: {c:?}");
            assert!(c.raw_min > 0, "{name}: {c:?}");
        }
    }

    /// K-792: the host monitor's base (the rules the config does not set,
    /// e.g. the fall rule) and the bang-bang default lead follow the
    /// heater's kind, not its name or `max-temp`.
    #[test]
    fn monitor_base_and_default_lead_follow_the_kind() {
        use kiseki_config::HeaterKind;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let cfg =
            kiseki_config::PrinterConfig::load(root.join("configs/printers/sovol-zero.kdl"), &o)
                .unwrap();
        let base = |p: MonitorParams| (p.fall_grace, p.fall_drop, p.hold_window, p.hold_ratio);
        let (bed, hot) = (MonitorParams::bed(), MonitorParams::hotend());
        assert_ne!(base(bed), base(hot));
        let from = |name: &str| cfg.heaters.iter().find(|h| h.name == name).unwrap().clone();
        // A hot heater (the hotend's own config) of kind `other`: the bed's.
        let mut h = from("hotend");
        h.kind = HeaterKind::Other;
        h.max_temp = 300.0;
        assert_eq!(base(monitor_params(&h)), base(bed));
        assert_eq!(default_lead(&h), 0.0);
        // A cool heater named `bed` of kind `hotend`: the hotend's.
        let mut h = from("bed");
        h.kind = HeaterKind::Hotend;
        h.max_temp = 120.0;
        assert_eq!(base(monitor_params(&h)), base(hot));
        assert_eq!(default_lead(&h), DEFAULT_LEAD_S);
        // The config's own values are kept over the base.
        let p = monitor_params(&h);
        assert_eq!(
            (p.heating_window, p.stuck_grace),
            (h.runaway.heating_window, h.runaway.stuck_grace)
        );
    }

    /// `stuck-time`'s upper end is the device cap at 4 reports/s; a
    /// device reporting a little faster (a tick rate not divisible by 64)
    /// still gets a count the device accepts (K-402 review, finding 8).
    #[test]
    fn stuck_reports_stay_within_the_device_cap() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let cfg =
            kiseki_config::PrinterConfig::load(root.join("configs/printers/sovol-zero.kdl"), &o)
                .unwrap();
        let mut h = cfg.heaters[0].clone();
        let d = h.divider(12, 16);
        h.runaway.stuck_time = kiseki_proto::MAX_STUCK_REPORTS as f64 / 4.0;
        assert_eq!(
            device_config(&h, &d, 4.0).stuck_reports,
            kiseki_proto::MAX_STUCK_REPORTS
        );
        // 10 kHz ticks: 156 ticks per sample, 4.006 reports/s.
        assert_eq!(
            device_config(&h, &d, 10_000.0 / (156.0 * 16.0)).stuck_reports,
            kiseki_proto::MAX_STUCK_REPORTS
        );
        h.runaway.stuck_time = 10.0;
        assert_eq!(device_config(&h, &d, 4.0).stuck_reports, 40);
    }
}
