// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machine's peripherals: heaters (their control in [`crate::heater`]),
//! fans, temperature sensors, LEDs and addressable LED chains. Device
//! configuration from the printer config at connect, the loop run once per
//! device thermal report, the all-off, status and warnings.

use crate::MachineError;
use crate::heater::{HeaterRt, HeaterRun, HeaterStatus};
use kiseki_config::{FanConfig, PrinterConfig};
use kiseki_host::HostError;
use kiseki_host::trigger::Device;
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use kiseki_thermal::sensor::SensorModel;

/// One fan's state.
#[derive(Debug, Clone, PartialEq)]
pub struct FanStatus {
    /// Config name.
    pub name: String,
    /// Commanded (set) duty, 0..1 of `max-power`; what the fan runs at
    /// is [`FanStatus::actual_duty`].
    pub duty: f64,
    /// Held on by its heater link (host or device) or the device's
    /// cooling backstop.
    pub forced: bool,
    /// The heater its config links it to (`None`: unlinked).
    pub heater: Option<String>,
    /// The duty it is held at least at while `forced`, 0..1 of
    /// `max-power`: the heater link's `on-duty`, 1 for the cooling
    /// backstop.
    pub held_duty: f64,
}

impl FanStatus {
    /// The duty the fan actually runs at, 0..1 of `max-power`: while
    /// `forced`, the set duty or the held duty, whichever is higher.
    pub fn actual_duty(&self) -> f64 {
        if self.forced {
            self.duty.max(self.held_duty)
        } else {
            self.duty
        }
    }
}

/// One temperature sensor's state (`temperature-sensor`).
#[derive(Debug, Clone, PartialEq)]
pub struct SensorStatus {
    /// Config name.
    pub name: String,
    /// Temperature, °C (`None`: no valid reading yet, or a sensor fault).
    pub temp: Option<f64>,
    /// Why there is no reading (a sensor fault), if so.
    pub fault: Option<String>,
}

/// One LED's state (`led`).
#[derive(Debug, Clone, PartialEq)]
pub struct LedStatus {
    /// Config name.
    pub name: String,
    /// Brightness, 0..1.
    pub brightness: f64,
}

/// An `led`: a single-channel light on a PWM output.
pub(crate) struct LedRt {
    pub cfg: kiseki_config::LedConfig,
    pub brightness: f64,
    sent: Option<u16>,
}

pub(crate) struct SensorRt {
    pub cfg: kiseki_config::SensorConfig,
    model: SensorModel,
    pub temp: Option<f64>,
    pub fault: Option<String>,
    /// Device tick of the last report that carried this sensor (any
    /// reading, valid or not): `None` until the first.
    pub reported: Option<Tick>,
    /// Host time of that report (the range wait's freshness).
    pub seen: Option<std::time::Instant>,
}

/// Where a `cool` fan's reading comes from.
#[derive(Clone, Copy)]
enum CoolSource {
    Sensor(usize),
    Heater(usize),
}

/// A `cool` fan's device-side backstop: the device forces the fan to full
/// duty, whatever the host says or whether it is there at all, while the
/// sensor reads at least this far above the target, °C (only when the
/// sensor is on the fan's device). PROPOSED.
///
/// Armed only when the host's own law can reach full duty (`max-duty` and
/// `max-power` both 1): the backstop has no hysteresis and ignores both
/// caps, so with a cap below full it would override the cap and hunt
/// around the threshold. A capped fan has no device backstop (the cap is
/// the user's explicit request); see docs/thermal.md. PROPOSED.
pub const COOL_BACKSTOP_ABOVE_TARGET_C: f64 = 5.0;

/// A `cool` fan waits this long (device time of the fan's reports) for the
/// first report of its sensor's device before it treats the sensor as
/// failed (fault duty and a warning). PROPOSED.
pub const COOL_START_WAIT_S: f64 = 2.0;

/// A source reading that no new report of the sensor's device has refreshed
/// for this long (device time of the fan's reports) counts as no reading:
/// a silent sensor device must not leave a fan on the last value. PROPOSED.
pub const COOL_STALE_S: f64 = 1.0;

/// A fan's duty is sent again this often (device time), whatever was
/// sent before: `PwmSet` has no acknowledgement or read-back, so a lost
/// message or a device that lost its state is repaired within this time.
/// PROPOSED.
pub const FAN_REFRESH_S: f64 = 5.0;

pub(crate) struct FanRt {
    pub cfg: FanConfig,
    pub duty: f64,
    /// Host-side link forced it on.
    pub forced: bool,
    device_forced: bool,
    sent: Option<u16>,
    /// `with-motors`: indices into [`Peripherals::motor_on`] of the steppers
    /// watched.
    motor_idx: Vec<usize>,
    /// `with-motors`: seconds of `off-delay` left (device time).
    off_left: f64,
    /// Device tick of the last report this fan saw.
    last_tick: Option<Tick>,
    /// `cool`: the law's state and the reading's source.
    cool: Option<(kiseki_thermal::cooling::CoolingFan, CoolSource)>,
    /// `cool`: the fan runs at its fault duty for want of a reading.
    cool_fault: bool,
    /// `cool`: device time spent waiting for the source's first report.
    cool_wait: f64,
    /// `cool`: the source's report tick last seen, and device time since
    /// it changed.
    cool_seen: Option<Tick>,
    cool_age: f64,
    /// Device time until the duty is sent again regardless.
    refresh_left: f64,
}

impl FanRt {
    /// The duty it is held at least at while held on, 0..1 of
    /// `max-power`: the heater link's `on-duty`; 1 for the cooling
    /// backstop (`on_duty` is 1 without a heater link).
    fn held_duty(&self) -> f64 {
        self.cfg.on_duty
    }

    /// The device duty to send: the set duty, at least the held duty
    /// while the host-side link holds it on, scaled by `max-power` (a
    /// hard limit on every path).
    fn want(&self) -> u16 {
        let d = if self.forced {
            self.duty.max(self.held_duty())
        } else {
            self.duty
        };
        duty16(d * self.cfg.max_power)
    }
}

/// The machine's peripherals: heaters, fans, sensors, LEDs, LED chains.
pub(crate) struct Peripherals {
    pub heaters: Vec<HeaterRt>,
    pub fans: Vec<FanRt>,
    /// Temperature sensors without a heater.
    pub sensors: Vec<SensorRt>,
    /// LEDs on PWM outputs.
    pub leds: Vec<LedRt>,
    /// Addressable LED chains (`neopixel`).
    pub pixels: Vec<crate::neopixel::PixelRt>,
    /// Warnings raised while running (sensor faults, fans at their fault
    /// duty), oldest first; drained by [`Peripherals::take_warnings`].
    warnings: Vec<String>,
    /// Per stepper (config order): the host enabled its driver and has
    /// not released it since (`with-motors` fans follow it).
    pub motor_on: Vec<(String, bool)>,
    /// Per device: its tick rate (for deadlines).
    rates: Vec<u32>,
    /// An alarm not yet turned into a machine fault.
    pub alarm: Option<String>,
    /// Warnings found at bring-up (e.g. heating without a watchdog).
    pub notices: Vec<String>,
    /// Liveness of the machine's supervising threads: no heater duty is
    /// sent unless they are alive (`None`: nothing to watch).
    pub health: Option<std::sync::Arc<crate::health::Health>>,
    /// Host clock that stamps each report ([`HeaterRt::seen`],
    /// [`SensorRt::seen`]); `None`: no stamps (readings never fresh).
    pub clock: Option<kiseki_time::Clock>,
    /// Advanced by every all-off ([`Peripherals::all_off_checked`]): a queued
    /// target captured under an older generation is not applied. It
    /// restarts at 0 with a new `Peripherals` (a reconnect); that is sound only
    /// because the queue is rebuilt with it and no queued action survives
    /// a restart: if queued actions ever outlive a reconnect, this must
    /// persist across it.
    pub off_gen: u64,
    /// A heater calibration runs (`Machine::calibrate_heater_with`): the
    /// heater it drives and the fan it records with, if any. Marked and
    /// cleared under the machine lock; an output action on either is
    /// refused while set (`docs/dev/09-host.md`, "Typed methods for the
    /// panels").
    pub calibrating: Option<(usize, Option<usize>)>,
    /// Test observation only: every heater report as supervision
    /// processed it, while on ([`crate::Machine::sim_heater_report_trace`]).
    #[cfg(feature = "sim")]
    pub report_trace: Option<Vec<crate::sim::HeaterReportTrace>>,
}

/// Names in config order, comma-separated; `none` for an empty list.
fn name_list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let v: Vec<&str> = names.collect();
    if v.is_empty() {
        "none".into()
    } else {
        v.join(", ")
    }
}

pub(crate) fn duty16(d: f64) -> u16 {
    (d.clamp(0.0, 1.0) * 65_535.0).round() as u16
}

impl Peripherals {
    /// Read every device's thermal resources, check them against the
    /// config and configure every heater and linked fan.
    pub fn connect<L: BlockingLink>(
        cfg: &PrinterConfig,
        devs: &mut [Device<L>],
    ) -> Result<Peripherals, MachineError>
    where
        L::Error: std::fmt::Debug,
    {
        let mut infos: Vec<Option<ThermalInfo>> = vec![None; devs.len()];
        let mut notices = Vec::new();
        let mut need = vec![false; devs.len()];
        for h in &cfg.heaters {
            need[h.output.device] = true;
        }
        for f in &cfg.fans {
            need[f.output.device] = true;
        }
        for t in &cfg.sensors {
            need[t.sensor.device] = true;
        }
        for l in &cfg.leds {
            need[l.output.device] = true;
        }
        for (i, d) in devs.iter_mut().enumerate() {
            if !need[i] {
                continue;
            }
            let info = d.client.thermal_info().map_err(|e| MachineError::Device {
                device: cfg.devices[i].name.clone(),
                source: e,
            })?;
            if info.heat_without_watchdog && !info.watchdog && !cfg.devices[i].heat_without_watchdog
            {
                return Err(MachineError::Refused(format!(
                    "device `{}` runs firmware built with `heat-without-watchdog` and no hardware watchdog: \
                     a hung firmware could leave a heater on. Add `heat-without-watchdog #true` to the device \
                     to accept that, or flash an image built with the watchdog on (`cargo fw build --config <printer config> --device {}` \
                     without `firmware {{ watchdog #false }}`)",
                    cfg.devices[i].name, cfg.devices[i].name
                )));
            }
            if info.heat_without_watchdog && !info.watchdog {
                notices.push(format!(
                    "device `{}` heats without a hardware watchdog (built with `heat-without-watchdog`): \
                     if its firmware hangs, a heater can stay on at full power; stay with the printer while it heats",
                    cfg.devices[i].name
                ));
            }
            infos[i] = Some(info);
        }
        let missing = |dev: usize, what: String| MachineError::MissingResource {
            device: cfg.devices[dev].name.clone(),
            what,
        };
        let mut heaters = Vec::new();
        for h in &cfg.heaters {
            let Some(info) = infos[h.output.device] else {
                continue;
            };
            heaters.push(HeaterRt::connect(h, cfg, info, devs)?);
        }
        let mut sensors = Vec::new();
        for t in &cfg.sensors {
            let dev = t.sensor.device;
            let Some(info) = infos[dev] else { continue };
            if t.sensor.index >= info.adc_channels {
                return Err(missing(
                    dev,
                    format!(
                        "temperature-sensor `{}` uses ADC channel {}; the device has {} channels",
                        t.name, t.sensor.index, info.adc_channels
                    ),
                ));
            }
            sensors.push(SensorRt {
                cfg: t.clone(),
                model: t.model(info.adc_bits, info.oversample),
                temp: None,
                fault: None,
                reported: None,
                seen: None,
            });
        }
        let mut fans = Vec::new();
        for f in &cfg.fans {
            let dev = f.output.device;
            let Some(info) = infos[dev] else { continue };
            if f.output.index >= info.pwm_outputs {
                return Err(missing(
                    dev,
                    format!(
                        "fan `{}` is PWM output {}; the device has {} PWM outputs",
                        f.name, f.output.index, info.pwm_outputs
                    ),
                ));
            }
            // Device-side fallback when the heater's sensor is on the
            // fan's device.
            let link = f.heater.as_ref().and_then(|(hn, t)| {
                let h = heaters.iter().find(|h| h.cfg.name == *hn)?;
                (h.cfg.sensor.device == dev).then(|| FanLink {
                    channel: h.cfg.sensor.index,
                    rising: h.sensor.rising(),
                    raw_on: h.sensor.raw(*t).round() as u16,
                    duty: duty16(f.on_duty * f.max_power),
                })
            });
            let cool = f.cool.as_ref().and_then(|c| {
                let src = sensors
                    .iter()
                    .position(|t| t.cfg.name == c.sensor)
                    .map(CoolSource::Sensor)
                    .or_else(|| {
                        heaters
                            .iter()
                            .position(|h| h.cfg.name == c.sensor)
                            .map(CoolSource::Heater)
                    })?;
                Some((kiseki_thermal::cooling::CoolingFan::new(c.params), src))
            });
            // `cool`: the device's own backstop, full duty a few °C above
            // the target, when it reads the sensor itself.
            let link = link.or_else(|| {
                let (c, src) = cool.as_ref()?;
                let (sd, channel, model) = match *src {
                    CoolSource::Sensor(i) => {
                        let t = &sensors[i];
                        (t.cfg.sensor.device, t.cfg.sensor.index, &t.model)
                    }
                    CoolSource::Heater(i) => {
                        let h = &heaters[i];
                        (h.cfg.sensor.device, h.cfg.sensor.index, &h.sensor)
                    }
                };
                // Only when the host's own law can reach full duty (see
                // `COOL_BACKSTOP_ABOVE_TARGET_C`).
                (sd == dev && c.p.max_duty * f.max_power >= 1.0).then(|| FanLink {
                    channel,
                    rising: model.rising(),
                    raw_on: model
                        .raw(c.p.target + COOL_BACKSTOP_ABOVE_TARGET_C)
                        .round()
                        .clamp(0.0, 65_534.0) as u16,
                    // Full here: `max-power` is 1 for it to be armed.
                    duty: duty16(f.max_power),
                })
            });
            devs[dev]
                .client
                .configure_pwm(&kiseki_proto::PwmConfig {
                    output: f.output.index,
                    // `max-power` is a hard limit on the device too.
                    max_duty: duty16(f.max_power),
                    link,
                })
                .map_err(|e| MachineError::Device {
                    device: cfg.devices[dev].name.clone(),
                    source: e,
                })?;
            fans.push(FanRt {
                cfg: f.clone(),
                duty: 0.0,
                forced: false,
                device_forced: false,
                sent: None,
                motor_idx: f.motors.as_ref().map_or(Vec::new(), |m| {
                    cfg.steppers
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| m.steppers.contains(&s.name))
                        .map(|(i, _)| i)
                        .collect()
                }),
                off_left: 0.0,
                last_tick: None,
                cool,
                cool_fault: false,
                cool_wait: 0.0,
                cool_seen: None,
                cool_age: 0.0,
                refresh_left: FAN_REFRESH_S,
            });
        }
        // LEDs: PWM outputs without a link, at their default
        // brightness from the connect on.
        let mut leds = Vec::new();
        for l in &cfg.leds {
            let dev = l.output.device;
            let Some(info) = infos[dev] else { continue };
            if l.output.index >= info.pwm_outputs {
                return Err(missing(
                    dev,
                    format!(
                        "led `{}` is PWM output {}; the device has {} PWM outputs",
                        l.name, l.output.index, info.pwm_outputs
                    ),
                ));
            }
            let dname = || cfg.devices[dev].name.clone();
            devs[dev]
                .client
                .configure_pwm(&kiseki_proto::PwmConfig {
                    output: l.output.index,
                    max_duty: duty16(l.max_power),
                    link: None,
                })
                .map_err(|e| MachineError::Device {
                    device: dname(),
                    source: e,
                })?;
            let want = duty16(l.default * l.max_power);
            devs[dev]
                .client
                .set_pwm(l.output.index, want)
                .map_err(|e| MachineError::Device {
                    device: dname(),
                    source: e,
                })?;
            leds.push(LedRt {
                cfg: l.clone(),
                brightness: l.default,
                sent: Some(want),
            });
        }
        // Addressable LED chains: the device must drive the chain and
        // hold its frame; then the default colours go out.
        let mut pixels = Vec::new();
        for n in &cfg.neopixels {
            // The loader warned about it.
            if !n.driven {
                pixels.push(crate::neopixel::PixelRt::new(n.clone()));
                continue;
            }
            // Asked of every device that carries a chain, whatever else it
            // has: a chain the device cannot drive is a start-up error,
            // never a silently missing light.
            let dev = n.device;
            let dname = || cfg.devices[dev].name.clone();
            let info = devs[dev].client.led_info().map_err(|e| {
                missing(
                    dev,
                    format!(
                        "neopixel `{}`: the firmware has no addressable LED support ({e}); rebuild with `cargo fw build --config <printer config> --device <name>`, which builds the LED driver when the config has a `neopixel` on the device (fw/README.md)",
                        n.name
                    ),
                )
            })?;
            if n.chain >= info.chains {
                return Err(missing(
                    dev,
                    format!(
                        "neopixel `{}` is chain {} on `{}`; the firmware drives {} (no timer clock for the waveform, or the image was built without it)",
                        n.name, n.chain, n.resource, info.chains
                    ),
                ));
            }
            if n.frame_bytes() > usize::from(info.max_bytes) {
                return Err(missing(
                    dev,
                    format!(
                        "neopixel `{}`: {} LEDs of {} need {} bytes; the device holds {} per frame ({} LEDs)",
                        n.name,
                        n.count,
                        n.order.name(),
                        n.frame_bytes(),
                        info.max_bytes,
                        usize::from(info.max_bytes) / n.order.bytes()
                    ),
                ));
            }
            let mut p = crate::neopixel::PixelRt::new(n.clone());
            let frame = p.frame();
            devs[dev]
                .client
                .led_frame(n.chain, &frame)
                .map_err(|e| MachineError::Device {
                    device: dname(),
                    source: e,
                })?;
            p.sent = true;
            pixels.push(p);
        }
        Ok(Peripherals {
            heaters,
            fans,
            sensors,
            leds,
            pixels,
            warnings: Vec::new(),
            motor_on: cfg
                .steppers
                .iter()
                .map(|s| (s.name.clone(), false))
                .collect(),
            rates: devs.iter().map(|d| d.info.caps.tick_rate_hz).collect(),
            alarm: None,
            notices,
            health: None,
            clock: None,
            off_gen: 0,
            calibrating: None,
            #[cfg(feature = "sim")]
            report_trace: None,
        })
    }

    /// Process every pending report: temperatures, monitor, control and the
    /// outputs. `control`: false while faulted (heaters stay off; readings
    /// and monitoring go on). Returns the first new alarm.
    pub fn process<L: BlockingLink>(
        &mut self,
        devs: &mut [Device<L>],
        control: bool,
    ) -> Option<String>
    where
        L::Error: std::fmt::Debug,
    {
        // No duty without live supervising threads: a dead or stuck thread
        // is an alarm (a machine fault) and every heater gets duty 0.
        let mut new_alarm = if control {
            self.health.as_ref().and_then(|h| h.check().err())
        } else {
            None
        };
        let control = control && new_alarm.is_none();
        let now = self.clock.as_ref().map(|c| c.now());
        for (dev, d) in devs.iter_mut().enumerate() {
            let reports = d.client.take_thermal();
            let rate = f64::from(self.rates.get(dev).copied().unwrap_or(1).max(1));
            for r in reports {
                for h in self
                    .heaters
                    .iter_mut()
                    .filter(|h| h.cfg.output.device == dev)
                {
                    #[cfg(feature = "sim")]
                    let had_alarm = new_alarm.is_some();
                    h.on_report(&r, rate, now, control, &self.fans, &mut new_alarm, d);
                    if let Some(w) = h.take_warning() {
                        note!("machine: warning: {w}");
                        self.warnings.push(w);
                    }
                    #[cfg(feature = "sim")]
                    if let (Some(t), Some(at)) = (self.report_trace.as_mut(), now) {
                        t.push(crate::sim::HeaterReportTrace {
                            heater: h.cfg.name.clone(),
                            at,
                            tick: r.tick,
                            device_time: h.time,
                            applied: h.applied,
                            alarm: if had_alarm { None } else { new_alarm.clone() },
                        });
                    }
                }
                // LEDs: only a send that failed is repeated.
                for l in self.leds.iter_mut() {
                    if l.cfg.output.device == dev && l.sent.is_none() {
                        let want = duty16(l.brightness * l.cfg.max_power);
                        if d.client.set_pwm(l.cfg.output.index, want).is_ok() {
                            l.sent = Some(want);
                        }
                    }
                }
                // Neopixels: only a send that failed is repeated.
                for p in self.pixels.iter_mut() {
                    if p.cfg.device == dev {
                        p.send_to(d);
                    }
                }
                // Temperature sensors: a reading outside the sensor's
                // plausible range is a sensor fault (open or shorted), a
                // warning, never a machine fault.
                for t in self.sensors.iter_mut() {
                    if t.cfg.sensor.device != dev {
                        continue;
                    }
                    let raw = r.raw.get(usize::from(t.cfg.sensor.index)).copied();
                    let temp = raw
                        .filter(|&v| v != RAW_INVALID)
                        .map(|v| t.model.temperature(f64::from(v)));
                    let fault = match temp {
                        None => Some("no conversion (ADC stalled?)".to_string()),
                        Some(v) if !v.is_finite() || v < t.cfg.min_temp => Some(format!(
                            "reads below min-temp {} °C (open or disconnected?)",
                            t.cfg.min_temp
                        )),
                        Some(v) if v > t.cfg.max_temp => Some(format!(
                            "reads above max-temp {} °C (shorted?)",
                            t.cfg.max_temp
                        )),
                        Some(_) => None,
                    };
                    if fault.is_some() != t.fault.is_some() {
                        let w = match &fault {
                            Some(m) => format!("temperature-sensor `{}`: {m}", t.cfg.name),
                            None => format!("temperature-sensor `{}`: reading again", t.cfg.name),
                        };
                        note!("machine: warning: {w}");
                        self.warnings.push(w);
                    }
                    t.temp = if fault.is_some() { None } else { temp };
                    t.fault = fault;
                    t.reported = Some(r.tick);
                    t.seen = now;
                }
                // Fans: device-forced state and host-side links.
                for f in self.fans.iter_mut() {
                    if f.cfg.output.device != dev {
                        continue;
                    }
                    f.device_forced =
                        f.cfg.output.index < 8 && r.outputs_forced & (1 << f.cfg.output.index) != 0;
                    f.forced = f.cfg.heater.as_ref().is_some_and(|(hn, t)| {
                        self.heaters
                            .iter()
                            .find(|h| h.cfg.name == *hn)
                            // No reading, or one below `min-temp` (a failed
                            // sensor): the heater may be hot.
                            .is_some_and(|h| h.temp.is_none_or(|v| v >= *t || v < h.cfg.min_temp))
                    });
                    let dt = match f.last_tick.replace(r.tick) {
                        Some(t) => f64::from(r.tick.wrapping_sub(t)) / rate,
                        None => 0.0,
                    };
                    if let Some(m) = &f.cfg.motors {
                        // Motor-linked: `duty` while a watched stepper is
                        // enabled and for `off-delay` after, else
                        // `idle-duty`.
                        let on = f
                            .motor_idx
                            .iter()
                            .any(|&i| self.motor_on.get(i).is_some_and(|x| x.1));
                        if on {
                            f.off_left = m.off_delay;
                        } else {
                            f.off_left = (f.off_left - dt).max(0.0);
                        }
                        f.duty = if on || f.off_left > 0.0 {
                            m.duty
                        } else {
                            m.idle_duty
                        };
                    }
                    if let Some((law, src)) = &mut f.cool {
                        // Temperature-controlled: the cooling law on the
                        // sensor's reading; no reading: the fault duty and
                        // a warning. Never an alarm for a temperature that
                        // does not fall; only the configured `max-temp`.
                        let (temp, tick) = match *src {
                            CoolSource::Sensor(i) => self
                                .sensors
                                .get(i)
                                .map_or((None, None), |t| (t.temp, t.reported)),
                            CoolSource::Heater(i) => self
                                .heaters
                                .get(i)
                                .map_or((None, None), |h| (h.temp, h.last_tick)),
                        };
                        let step = if dt > 0.0 { dt } else { 0.25 };
                        // A reading is as old as the time since the
                        // source's device last reported.
                        if tick != f.cool_seen {
                            f.cool_seen = tick;
                            f.cool_age = 0.0;
                        } else {
                            f.cool_age += step;
                        }
                        let starting = tick.is_none() && f.cool_wait < COOL_START_WAIT_S;
                        if tick.is_none() {
                            f.cool_wait += step;
                        }
                        let temp = temp.filter(|_| f.cool_age <= COOL_STALE_S);
                        let out = if starting {
                            // The source's device has not reported yet (a
                            // sensor on another device): not started, not
                            // failed. No duty, no warning.
                            kiseki_thermal::cooling::CoolingOutput {
                                duty: 0.0,
                                over_max: false,
                            }
                        } else {
                            law.update(step, temp)
                        };
                        f.duty = out.duty;
                        if !starting && temp.is_none() != f.cool_fault {
                            f.cool_fault = temp.is_none();
                            let w = if f.cool_fault {
                                format!(
                                    "fan `{}`: no reading from `{}`; running at its fault duty {:.0} %",
                                    f.cfg.name,
                                    f.cfg.cool.as_ref().map_or("", |c| c.sensor.as_str()),
                                    law.p.fault_duty * 100.0
                                )
                            } else {
                                format!("fan `{}`: reading again, back to control", f.cfg.name)
                            };
                            note!("machine: warning: {w}");
                            self.warnings.push(w);
                        }
                        if out.over_max && control {
                            new_alarm.get_or_insert(format!(
                                "fan `{}`: `{}` reads {:.1} °C, at or above the fan's max-temp {:.1} °C",
                                f.cfg.name,
                                f.cfg.cool.as_ref().map_or("", |c| c.sensor.as_str()),
                                temp.unwrap_or(f64::NAN),
                                law.p.max_temp.unwrap_or(f64::NAN)
                            ));
                        }
                    }
                    let want = f.want();
                    f.refresh_left -= dt;
                    if f.refresh_left <= 0.0 {
                        f.sent = None;
                    }
                    if f.sent != Some(want) {
                        // Marked sent only when the send went out; a
                        // failed one is repeated at the next report.
                        if d.client.set_pwm(f.cfg.output.index, want).is_ok() {
                            f.sent = Some(want);
                            f.refresh_left = FAN_REFRESH_S;
                        } else {
                            f.refresh_left = 0.0;
                        }
                    }
                }
            }
        }
        // Nobody draining the warnings must not grow them without bound.
        if self.warnings.len() > 64 {
            let excess = self.warnings.len() - 64;
            self.warnings.drain(..excess);
        }
        if let Some(a) = &new_alarm {
            self.alarm.get_or_insert(a.clone());
        }
        new_alarm
    }

    /// Every heater off now (targets 0, duty 0 sent; the device's
    /// deadline is the backstop for a lost message). Send errors are
    /// dropped: [`Peripherals::all_off_checked`] reports them.
    pub fn all_off<L: BlockingLink>(
        &mut self,
        devs: &mut [Device<L>],
        failed: &dyn Fn(usize) -> bool,
    ) where
        L::Error: std::fmt::Debug,
    {
        let _ = self.all_off_checked(devs, failed);
    }

    /// [`Peripherals::all_off`], returning per heater whose zero duty was not
    /// sent `(device, heater name, why)`. Every target is cleared and a
    /// send is attempted on every reachable output whatever an earlier
    /// send did; the off generation advances (queued targets from before
    /// are dropped). A send that went out is not a physical acknowledgement.
    pub fn all_off_checked<L: BlockingLink>(
        &mut self,
        devs: &mut [Device<L>],
        failed: &dyn Fn(usize) -> bool,
    ) -> Vec<(usize, String, String)>
    where
        L::Error: std::fmt::Debug,
    {
        self.off_gen = self.off_gen.wrapping_add(1);
        let mut errs = Vec::new();
        for h in &mut self.heaters {
            h.clear_target();
            // Targets queued before the all-off are no-ops when they
            // come due (off generation): a fresh count, so their tokens
            // (which decrement the orphaned one) no longer count as
            // pending for the queue-time cold-extrusion rule.
            h.queued = crate::heater::QueuedTargets::default();
            let dev = h.cfg.output.device;
            let why = if failed(dev) {
                Some("link failed".to_string())
            } else {
                match devs.get_mut(dev) {
                    Some(d) => d
                        .client
                        .set_heater(h.cfg.output.index, 0, 0)
                        .err()
                        .map(|e| e.to_string()),
                    None => Some("no such device".to_string()),
                }
            };
            if let Some(w) = why {
                errs.push((dev, h.cfg.name.clone(), w));
            }
        }
        errs
    }

    /// A stepper's driver was enabled or released by the host.
    pub fn set_motor(&mut self, stepper: &str, on: bool) {
        if let Some(m) = self.motor_on.iter_mut().find(|m| m.0 == stepper) {
            m.1 = on;
        }
    }

    /// The host is leaving (shutdown, drop): every `with-motors` fan whose
    /// steppers are all released goes to its idle duty now, without the
    /// off-delay (nobody would end it). A fan whose stepper could not be
    /// released keeps running.
    pub fn motor_fans_idle<L: BlockingLink>(
        &mut self,
        devs: &mut [Device<L>],
        failed: &dyn Fn(usize) -> bool,
    ) where
        L::Error: std::fmt::Debug,
    {
        for f in &mut self.fans {
            let Some(m) = &f.cfg.motors else { continue };
            if f.motor_idx
                .iter()
                .any(|&i| self.motor_on.get(i).is_some_and(|x| x.1))
            {
                continue;
            }
            f.off_left = 0.0;
            f.duty = m.idle_duty;
            let want = f.want();
            let dev = f.cfg.output.device;
            if !failed(dev)
                && let Some(d) = devs.get_mut(dev)
                && d.client.set_pwm(f.cfg.output.index, want).is_ok()
            {
                f.sent = Some(want);
            }
        }
    }

    /// Re-arm every heater after a recover: the device disarms them on any
    /// latched fault, host loss or disconnect; only a configuration arms
    /// again (so a stale command cannot reheat). Targets stay 0.
    pub fn rearm<L: BlockingLink>(
        &mut self,
        devs: &mut [Device<L>],
        names: &[String],
    ) -> Result<(), MachineError>
    where
        L::Error: std::fmt::Debug,
    {
        for h in &mut self.heaters {
            let dev = h.cfg.output.device;
            h.rearm(&mut devs[dev]).map_err(|e| MachineError::Device {
                device: names[dev].clone(),
                source: e,
            })?;
        }
        Ok(())
    }

    /// Re-arm heater `i` if the device reports it disarmed (an idle heater
    /// disarmed by a host-loss expiry or a disconnect raises no fault): a
    /// deliberate host action when the user sets a target.
    pub fn rearm_one<L: BlockingLink>(
        &mut self,
        i: usize,
        devs: &mut [Device<L>],
    ) -> Result<(), HostError>
    where
        L::Error: std::fmt::Debug,
    {
        let h = &mut self.heaters[i];
        if h.armed {
            return Ok(());
        }
        let dev = h.cfg.output.device;
        h.rearm(&mut devs[dev])
    }

    /// A print-time heater target (a queued M104/M140 reaching its point):
    /// set it; off is sent at once (fire-and-forget), a new target takes
    /// effect at the next report. Never blocks.
    pub fn apply_target<L: BlockingLink>(
        &mut self,
        i: usize,
        t: f64,
        devs: &mut [Device<L>],
    ) -> Result<(), String>
    where
        L::Error: std::fmt::Debug,
    {
        self.set_target(i, t).map_err(|e| e.to_string())?;
        let h = &self.heaters[i];
        if t == 0.0
            && let Some(d) = devs.get_mut(h.cfg.output.device)
        {
            let _ = d.client.set_heater(h.cfg.output.index, 0, 0);
        }
        Ok(())
    }

    /// A print-time fan speed (a queued M106/M107): set and send it now
    /// unless a heater link forces the fan on. Never blocks.
    pub fn apply_fan<L: BlockingLink>(
        &mut self,
        i: usize,
        duty: f64,
        devs: &mut [Device<L>],
    ) -> Result<(), String>
    where
        L::Error: std::fmt::Debug,
    {
        let f = self.fans.get_mut(i).ok_or("no such fan")?;
        f.duty = duty.clamp(0.0, 1.0);
        let want = f.want();
        if f.sent != Some(want)
            && let Some(d) = devs.get_mut(f.cfg.output.device)
            && d.client.set_pwm(f.cfg.output.index, want).is_ok()
        {
            f.sent = Some(want);
        }
        Ok(())
    }

    /// The cold-extrusion guard (queue time): the extruder's heater
    /// (`heater`, its toolhead's) reads at least its `min-extrude-temp` now.
    pub fn may_extrude(
        &self,
        x: &kiseki_config::ExtruderConfig,
        heater: Option<&str>,
    ) -> Result<(), String> {
        let Some(name) = heater else {
            return Err(
                "the extruder has no heater (name it with `heater` in its toolhead, or set \
                 `allow-cold-extrusion #true` only with the filament unloaded)"
                    .into(),
            );
        };
        let h = self
            .heaters
            .iter()
            .find(|h| h.cfg.name == *name)
            .ok_or_else(|| format!("no heater `{name}`"))?;
        match h.temp {
            Some(t) if t >= x.min_extrude_temp => Ok(()),
            Some(t) => Err(format!(
                "heater `{name}` reads {t:.1} °C, below `min-extrude-temp` {:.0} °C (heat it first: M109)",
                x.min_extrude_temp
            )),
            None => Err(format!("heater `{name}` has no reading yet")),
        }
    }

    /// The cold-extrusion guard at commit time: [`Peripherals::may_extrude`],
    /// and a target lowered from at least `min-extrude-temp` to below it
    /// (M104 S0 included) stops queued extrusion once print time reaches
    /// it, before the reading falls (a heater never heated may sit at a
    /// low `min-extrude-temp` with target 0).
    pub fn may_keep_extruding(
        &self,
        x: &kiseki_config::ExtruderConfig,
        heater: Option<&str>,
    ) -> Result<(), String> {
        self.may_extrude(x, heater)?;
        match self.lowered(x, heater) {
            Some(h) => Err(format!(
                "heater `{}` target {:.1} °C is below `min-extrude-temp` {:.0} °C",
                h.cfg.name, h.target, x.min_extrude_temp
            )),
            None => Ok(()),
        }
    }

    /// The cold-extrusion guard at queue time for a move that feeds
    /// filament (E increases): [`Peripherals::may_extrude`], and the
    /// commit-time target rule of [`Peripherals::may_keep_extruding`]
    /// applied now when no queued target of that heater is still in the
    /// queue (then the target now is the one in force when the move runs;
    /// a queued target ahead of the move leaves the rule to commit time).
    /// Turns the commit-time fault after `M104 S0`, `TURN_OFF_HEATERS` or
    /// a recover into a refusal before anything moves.
    pub fn may_feed(
        &self,
        x: &kiseki_config::ExtruderConfig,
        heater: Option<&str>,
    ) -> Result<(), String> {
        self.may_extrude(x, heater)?;
        match self.lowered(x, heater) {
            Some(h) if !h.queued.any() => Err(format!(
                "heater `{}` target is {:.0} °C, turned down below `min-extrude-temp` {:.0} °C \
                 (set a target again to extrude: M109 S<temp>)",
                h.cfg.name, h.target, x.min_extrude_temp
            )),
            _ => Ok(()),
        }
    }

    /// The extruder's heater when its target was lowered from at least
    /// `min-extrude-temp` to below it (a heater never heated may sit at a
    /// low `min-extrude-temp` with target 0: not lowered).
    fn lowered(
        &self,
        x: &kiseki_config::ExtruderConfig,
        heater: Option<&str>,
    ) -> Option<&HeaterRt> {
        let name = heater?;
        self.heaters.iter().find(|h| {
            h.cfg.name == name
                && h.target < x.min_extrude_temp
                && h.lowered_from.is_some_and(|f| f >= x.min_extrude_temp)
        })
    }

    /// A token counting one queued target of heater `i` until dropped
    /// (see [`Peripherals::may_feed`]).
    pub(crate) fn queued_target(&self, i: usize) -> crate::heater::QueuedTarget {
        self.heaters[i].queued.take()
    }

    /// Heater by name.
    pub fn heater(&self, name: &str) -> Result<usize, MachineError> {
        self.heaters
            .iter()
            .position(|h| h.cfg.name == name)
            .ok_or_else(|| {
                MachineError::Refused(format!(
                    "no heater `{name}` (heaters: {})",
                    name_list(self.heaters.iter().map(|h| h.cfg.name.as_str()))
                ))
            })
    }

    /// Standalone temperature sensor (`temperature-sensor`) by name; the
    /// error lists only the sensors.
    pub fn sensor(&self, name: &str) -> Result<usize, MachineError> {
        self.sensors
            .iter()
            .position(|t| t.cfg.name == name)
            .ok_or_else(|| {
                MachineError::Refused(format!(
                    "no sensor `{name}` (sensors: {})",
                    name_list(self.sensors.iter().map(|t| t.cfg.name.as_str()))
                ))
            })
    }

    /// Check a target against heater `i`'s limits (nothing changes).
    pub fn check_target(&self, i: usize, t: f64) -> Result<(), MachineError> {
        self.heaters[i].check_target(t)
    }

    /// Set a target (0 = off), checked against the heater's limits.
    pub fn set_target(&mut self, i: usize, t: f64) -> Result<(), MachineError> {
        self.check_target(i, t)?;
        self.heaters[i].set_target(t);
        Ok(())
    }

    /// Status of every heater.
    pub fn status(&self) -> Vec<HeaterStatus> {
        self.heaters.iter().map(HeaterRt::status).collect()
    }

    /// Start a run window on every heater (a batch or a job starts).
    pub fn start_window(&mut self) {
        for h in &mut self.heaters {
            h.start_window();
        }
    }

    /// Every heater over the run window.
    pub fn window(&self) -> Vec<HeaterRun> {
        self.heaters.iter().map(HeaterRt::run).collect()
    }

    /// LED by name.
    pub fn led(&self, name: &str) -> Result<usize, MachineError> {
        self.leds
            .iter()
            .position(|l| l.cfg.name == name)
            .ok_or_else(|| {
                MachineError::Refused(format!(
                    "no led `{name}` (leds: {})",
                    self.leds
                        .iter()
                        .map(|l| l.cfg.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })
    }

    /// Set LED `i` to `brightness` (0..1) and send it now (a topic: never
    /// blocks). A send that fails is retried at the next thermal report.
    pub fn apply_led<L: BlockingLink>(
        &mut self,
        i: usize,
        brightness: f64,
        devs: &mut [Device<L>],
    ) -> Result<(), String>
    where
        L::Error: std::fmt::Debug,
    {
        let l = self.leds.get_mut(i).ok_or("no such led")?;
        l.brightness = brightness.clamp(0.0, 1.0);
        let want = duty16(l.brightness * l.cfg.max_power);
        l.sent = None;
        if let Some(d) = devs.get_mut(l.cfg.output.device)
            && d.client.set_pwm(l.cfg.output.index, want).is_ok()
        {
            l.sent = Some(want);
        }
        Ok(())
    }

    /// Status of every LED.
    pub fn led_status(&self) -> Vec<LedStatus> {
        self.leds
            .iter()
            .map(|l| LedStatus {
                name: l.cfg.name.clone(),
                brightness: l.brightness,
            })
            .collect()
    }

    /// Status of every temperature sensor.
    pub fn sensor_status(&self) -> Vec<SensorStatus> {
        self.sensors
            .iter()
            .map(|t| SensorStatus {
                name: t.cfg.name.clone(),
                temp: t.temp,
                fault: t.fault.clone(),
            })
            .collect()
    }

    /// The warnings raised since the last call, oldest first (bounded:
    /// each sensor and fan warns once per change of state).
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// Status of every fan.
    pub fn fan_status(&self) -> Vec<FanStatus> {
        self.fans
            .iter()
            .map(|f| FanStatus {
                name: f.cfg.name.clone(),
                duty: f.duty,
                forced: f.forced || f.device_forced,
                heater: f.cfg.heater.as_ref().map(|(h, _)| h.clone()),
                held_duty: f.held_duty(),
            })
            .collect()
    }
}

#[cfg(test)]
mod fan_status_tests {
    use super::FanStatus;

    #[test]
    fn actual_duty_is_full_while_held_on() {
        let mut f = FanStatus {
            name: "hotend".into(),
            duty: 0.0,
            forced: false,
            heater: Some("extruder".into()),
            held_duty: 1.0,
        };
        assert_eq!(f.actual_duty(), 0.0);
        f.forced = true;
        assert_eq!(f.actual_duty(), 1.0);
        f.duty = 0.3;
        f.forced = false;
        assert_eq!(f.actual_duty(), 0.3);
        // An `on-duty` below 1: held at it, a higher set duty wins.
        f.held_duty = 0.6;
        f.forced = true;
        assert_eq!(f.actual_duty(), 0.6);
        f.duty = 0.8;
        assert_eq!(f.actual_duty(), 0.8);
    }
}
