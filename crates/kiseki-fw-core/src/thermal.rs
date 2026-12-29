// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Thermal I/O and device-side thermal safety (HAL-independent).
//!
//! * **ADC sampling**: every channel is read [`OVERSAMPLE`] times per
//!   report period (every `tick_rate / (REPORT_HZ * OVERSAMPLE)` device
//!   ticks, 15.625 ms) through [`Thermal::adc_read`] (the board's latest
//!   conversion, a register or atomic read); the sum is the channel's raw
//!   value. Every [`REPORT_HZ`]-th of a second the device checks every
//!   configured heater's limits on the sums and publishes a
//!   [`ThermalReport`] (raw values only: conversion to temperature is host
//!   knowledge). A channel that converts at its own pace
//!   ([`Thermal::adc_paced`], an RTD converter) reports the mean of the
//!   readings taken in the period instead of the sum, or a fault value (0
//!   or full scale) if there was one.
//! * **Outputs**: heaters and PWM outputs are switched by software
//!   time-proportioning (PWM) at motion-tick resolution: heaters with the
//!   configured period (`HeaterConfig::pwm_period_ms`), PWM outputs at
//!   [`PWM_OUTPUT_HZ`]. [`Thermal::set_heater`] / [`Thermal::set_pwm_output`] are
//!   called
//!   only on a level change.
//! * **Safety** (does not depend on the host, the link or the control
//!   algorithm): a heater drives only after [`HeaterConfig`] bound it to a
//!   channel and raw limits; every command carries a deadline (at most
//!   [`HEATER_MAX_HOLD_MS`]) after which the output goes to 0; limits are
//!   checked on every report (range, hot limit, jump, stuck, runaway) and a
//!   violation latches a `StopMotion` fault with a specific code (all
//!   heaters off; the device refuses heater commands until `ClearFault`);
//!   any latched fault of `StopMotion` or worse, the host-loss timeout and
//!   a link disconnect turn every heater off.
use kiseki_proto::*;

/// Conversions summed per channel per report. 16 x 4095 = 65 520 fits a
/// `u16` for a 12-bit ADC.
pub const OVERSAMPLE: u8 = 16;
/// Reports (and safety checks) per second.
pub const REPORT_HZ: u32 = 4;
/// Software-PWM frequency of the PWM outputs.
pub const PWM_OUTPUT_HZ: u32 = 100;
/// Most PWM outputs fw-core drives.
pub const MAX_PWM_OUTPUTS: usize = 4;
pub use kiseki_proto::{MAX_RUNAWAY_WINDOW_MS, MAX_STUCK_REPORTS};
/// Full scale of a paced channel's reading: an ADC channel's sum at full
/// scale.
const PACED_FULL: u16 = 65_520;
/// In [`ThermalCore::got`]: the period had a fault value, which `acc` holds.
const GOT_FAULT: u8 = u8::MAX;
/// Consecutive reports without a conversion before `SensorStale`.
const STALE_REPORTS: u8 = 2;

/// Thermal I/O of a board. Every method has a default for boards without
/// thermal resources.
pub trait Thermal {
    /// ADC channels (board `thermistor`s in order), at most [`MAX_WIRE_ADC`].
    fn adc_count(&self) -> u8 {
        0
    }
    /// ADC resolution in bits (<= 12 so that [`OVERSAMPLE`] sums fit).
    fn adc_bits(&self) -> u8 {
        12
    }
    /// Latest conversion of `channel` (0..2^bits), `None` if there is no
    /// conversion newer than the previous call (stalled ADC) or it failed.
    /// Called from the motion-tick path: must be a cheap read.
    fn adc_read(&mut self, _channel: u8) -> Option<u16> {
        None
    }
    /// Channel `channel` delivers whole report values (the scale of the
    /// [`OVERSAMPLE`] sum) at its own pace, slower than it is polled: an RTD
    /// converter. Its report is the rounded mean of the readings taken in
    /// the period, missing only when there was none; a 0 or a full scale
    /// (65 520) among them, which stand for a sensor fault, is the whole
    /// report. Must not change while
    /// the device runs. Default: no, an ADC channel, which has a new
    /// conversion at every poll.
    fn adc_paced(&self, _channel: u8) -> bool {
        false
    }
    /// Heaters (board `heater`s in order), at most [`MAX_WIRE_HEATERS`].
    fn heater_count(&self) -> u8 {
        0
    }
    /// Drive heater `heater` on or off (active level is board knowledge).
    fn set_heater(&mut self, _heater: u8, _on: bool) {}
    /// PWM outputs (board `pwm-output`s in order), at most
    /// [`MAX_PWM_OUTPUTS`].
    fn pwm_output_count(&self) -> u8 {
        0
    }
    /// Drive PWM output `output` on or off (software PWM).
    fn set_pwm_output(&mut self, _output: u8, _on: bool) {}
    /// PWM output `output` is driven by a hardware timer: fw-core hands
    /// it the duty ([`Thermal::set_pwm_output_duty`]) instead of switching it by
    /// software PWM. Must not change while the device runs. Default: no.
    fn pwm_output_hw(&self, _output: u8) -> bool {
        false
    }
    /// Hardware-PWM output `output`: apply `duty` (0..=65 535, the wire's scale;
    /// 0 = inactive level, 65 535 = always active). Called on every change
    /// and re-asserted at every ADC sample, like the software levels.
    fn set_pwm_output_duty(&mut self, _output: u8, _duty: u16) {}
    /// The image was built to heat without a hardware watchdog
    /// (`heat-without-watchdog`, a user override; default `false`).
    fn heat_without_watchdog(&self) -> bool {
        false
    }
    /// Called on [`FaultCode::OverTemp`]: cut heater power by other means
    /// (a bound PS-ON or safety relay output) in case the heater switch
    /// itself is stuck on. Default: nothing (no such output bound yet).
    fn power_cutoff(&mut self) {}
}

/// Software PWM sampled at the thermal chore's rate (every few motion
/// ticks), with the remainder carried across periods: `carry` is the
/// on-time owed (ticks; on-time requested minus on-time delivered), so the
/// delivered duty equals the requested one on average with an error that
/// stays within one sample interval and never accumulates, whatever the
/// ratio of period to sample interval (ksk-2v2n review 1).
#[derive(Debug, Clone, Copy, Default)]
struct Pwm {
    period: u32,
    on: u32,
    phase: u32,
    /// The pin level the caller drives (written by the caller).
    level: bool,
    /// The level the last `advance` returned (held since then).
    driven: bool,
    /// On-time owed, ticks; bounded to +-2 periods.
    carry: i64,
}

impl Pwm {
    /// Off, nothing driven (`Default`, as a constant: K-615).
    const OFF: Self = Self {
        period: 0,
        on: 0,
        phase: 0,
        level: false,
        driven: false,
        carry: 0,
    };

    /// Advance by `d` ticks (the time the previous level was held); the
    /// new level, held until the next call (assumed about `d` later).
    fn advance(&mut self, d: u32) -> bool {
        if self.period == 0 || self.on == 0 {
            self.driven = false;
            self.carry = 0;
            return false;
        }
        // Normal case (`d` far below the period): one subtraction. The
        // remainder (a software divide on Cortex-M0+) only after a gap
        // longer than a period; same phase either way.
        let p = self.phase.wrapping_add(d);
        let (phase, wrapped) = if p < self.period && p >= self.phase {
            (p, false)
        } else if let Some(q) = p.checked_sub(self.period)
            && q < self.period
            && p >= self.phase
        {
            (q, true)
        } else {
            (
                u64::from(self.phase)
                    .wrapping_add(u64::from(d))
                    .checked_rem(u64::from(self.period))
                    .and_then(|r| u32::try_from(r).ok())
                    .unwrap_or(0),
                true,
            )
        };
        self.phase = phase;
        if self.on >= self.period {
            self.driven = true;
            self.carry = 0;
            return true;
        }
        // Bound (a gap or a duty change cannot build up a debt or a
        // credit of more than two periods); normal operation stays within
        // `on` plus two intervals, far inside it.
        let bound = i64::from(self.period).saturating_mul(2);
        if self.driven {
            self.carry = self.carry.saturating_sub(i64::from(d));
        }
        if wrapped {
            // A new period owes `on` more (several periods after a long
            // gap count as one: nothing to catch up on).
            self.carry = self.carry.saturating_add(i64::from(self.on));
        }
        self.carry = self.carry.clamp(bound.saturating_neg(), bound);
        // On while at least half of the next interval is owed: the error
        // of each decision is at most half an interval, and it is carried.
        self.driven = self.carry.saturating_mul(2) >= i64::from(d).max(1);
        self.driven
    }

    fn set_duty(&mut self, duty: u16) {
        if duty == 0 {
            // `heaters_off` path: no 64-bit multiply and divide.
            self.on = 0;
            self.carry = 0;
            return;
        }
        let on = u64::from(self.period).saturating_mul(u64::from(duty)) / 65_535;
        let on = u32::try_from(on).unwrap_or(u32::MAX);
        if on != self.on && self.period > 0 {
            // The rest of the current period owes the new duty's share of
            // it (instead of waiting for the next period to start).
            let left = u64::from(self.period.saturating_sub(self.phase));
            let (up, diff) = if on > self.on {
                (true, on.saturating_sub(self.on))
            } else {
                (false, self.on.saturating_sub(on))
            };
            let share = u64::from(diff)
                .saturating_mul(left)
                .checked_div(u64::from(self.period))
                .and_then(|x| i64::try_from(x).ok())
                .unwrap_or(0);
            let share = if up { share } else { share.saturating_neg() };
            self.carry = self.carry.saturating_add(share).clamp(
                i64::from(self.period).saturating_mul(-2),
                i64::from(self.period).saturating_mul(2),
            );
        }
        self.on = on;
    }

    /// A new period length: starts a fresh period.
    fn set_period(&mut self, period: u32) {
        if period != self.period {
            self.period = period;
            self.phase = 0;
            self.carry = 0;
            self.on = 0;
        }
    }

    /// Nothing to drive: off and owing nothing.
    fn quiet(&self) -> bool {
        self.on == 0 && !self.level
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct HeaterState {
    cfg: Option<HeaterConfig>,
    /// Applied duty (0 = off).
    duty: u16,
    until: Tick,
    pwm: Pwm,
    /// Runaway window: (reference reading, reports since).
    window: Option<(u16, u32)>,
    window_reports: u32,
    prev: Option<u16>,
    stuck: u16,
    stale: u8,
    /// Armed: configured with no fault latched since. Cleared by every
    /// latched fault, host loss and disconnect (`heaters_off`); only a
    /// (re)configuration arms again, so a stale command arriving after a
    /// `ClearFault` cannot turn the heater on.
    armed: bool,
}

impl HeaterState {
    /// Unconfigured (`Default`, as a constant: K-615).
    const OFF: Self = Self {
        cfg: None,
        duty: 0,
        until: 0,
        pwm: Pwm::OFF,
        window: None,
        window_reports: 0,
        prev: None,
        stuck: 0,
        stale: 0,
        armed: false,
    };

    fn active(&self) -> bool {
        self.duty > 0
    }
}

/// Not `Default`: an unconfigured output has no cap (`max_duty` full);
/// [`PwmOutputState::OFF`] is the one initial value.
#[derive(Debug, Clone, Copy)]
struct PwmOutputState {
    /// Commanded duty, as sent (the cap applies in [`Self::effective`]).
    duty: u16,
    /// Cap on every duty of the output ([`PwmConfig::max_duty`]).
    max_duty: u16,
    link: Option<FanLink>,
    forced: bool,
    pwm: Pwm,
    /// Hardware PWM: the duty last handed to `set_pwm_output_duty`.
    hw_out: u16,
}

impl PwmOutputState {
    /// Unconfigured, no cap (a constant: K-615).
    const OFF: Self = Self {
        duty: 0,
        max_duty: u16::MAX,
        link: None,
        forced: false,
        pwm: Pwm::OFF,
        hw_out: 0,
    };

    /// The duty the output should run at: forced on by its fan link, at
    /// least the link's duty; never above `max_duty`.
    fn effective(&self) -> u16 {
        match self.link {
            Some(l) if self.forced => self.duty.max(l.duty),
            _ => self.duty,
        }
        .min(self.max_duty)
    }
}

/// `a` is at or hot-ward of `b`.
fn hot_or_eq(rising: bool, a: u16, b: u16) -> bool {
    if rising { a >= b } else { a <= b }
}

/// `a` moved at least `d` from `b` in the hot direction.
fn moved_hot(rising: bool, a: u16, b: u16, d: u16) -> bool {
    if rising {
        a >= b.saturating_add(d)
    } else {
        a <= b.saturating_sub(d)
    }
}

/// Thermal state of a device.
#[derive(Debug, Clone)]
pub(crate) struct ThermalCore {
    heaters: [HeaterState; MAX_WIRE_HEATERS],
    outputs: [PwmOutputState; MAX_PWM_OUTPUTS],
    acc: [u32; MAX_WIRE_ADC],
    /// Readings in `acc`; [`GOT_FAULT`]: a paced channel's fault value.
    got: [u8; MAX_WIRE_ADC],
    samples: u8,
    next_sample: Tick,
    sample_ticks: u32,
    last_pwm: Tick,
    last_raw: [u16; MAX_WIRE_ADC],
    tick_rate: u32,
    /// Every heater and PWM output off and owing nothing (no command since the
    /// last full run found them so): between ADC samples `run` has
    /// nothing to do. Cleared by every command that can drive an output.
    quiet: bool,
    /// Heater/PWM output commands refused (unconfigured, faulted, bad index).
    pub refused: u32,
}

/// A thermal fault to raise: (heater, code, detail).
pub(crate) type ThermalFault = (u8, FaultCode, u32);

impl ThermalCore {
    /// Not inlined, every large field a constant: built straight into the
    /// caller's result, no stack copy (`ctx::split_parts`, K-615).
    #[inline(never)]
    pub(crate) fn new(now: Tick, tick_rate: u32) -> Self {
        let sample_ticks = tick_rate
            .checked_div(REPORT_HZ * OVERSAMPLE as u32)
            .unwrap_or(1)
            .max(1);
        let out_period = tick_rate.checked_div(PWM_OUTPUT_HZ).unwrap_or(1).max(1);
        Self {
            heaters: const { [HeaterState::OFF; MAX_WIRE_HEATERS] },
            outputs: [PwmOutputState {
                pwm: Pwm {
                    period: out_period,
                    ..Pwm::OFF
                },
                ..PwmOutputState::OFF
            }; MAX_PWM_OUTPUTS],
            acc: const { [0; MAX_WIRE_ADC] },
            got: const { [0; MAX_WIRE_ADC] },
            samples: 0,
            next_sample: now.wrapping_add(sample_ticks),
            sample_ticks,
            last_pwm: now,
            last_raw: const { [0; MAX_WIRE_ADC] },
            tick_rate,
            quiet: false,
            refused: 0,
        }
    }

    /// ADC channels usable: none if the ADC is wider than 12 bits (16
    /// conversions of more than 12 bits do not fit the `u16` raw sum).
    fn channels<H: Thermal>(hal: &H) -> u8 {
        if hal.adc_bits() > 12 {
            0
        } else {
            hal.adc_count().min(MAX_WIRE_ADC as u8)
        }
    }

    pub(crate) fn info<H: Thermal>(&self, hal: &H, watchdog: bool) -> ThermalInfo {
        let mut configured = 0u8;
        for (i, h) in self.heaters.iter().enumerate() {
            if h.cfg.is_some() && i < 8 {
                configured |= 1 << i;
            }
        }
        ThermalInfo {
            adc_channels: Self::channels(hal),
            adc_bits: hal.adc_bits(),
            oversample: OVERSAMPLE,
            heaters: hal.heater_count().min(MAX_WIRE_HEATERS as u8),
            pwm_outputs: hal.pwm_output_count().min(MAX_PWM_OUTPUTS as u8),
            report_ticks: self.sample_ticks.saturating_mul(u32::from(OVERSAMPLE)),
            configured,
            watchdog,
            heat_without_watchdog: hal.heat_without_watchdog(),
        }
    }

    /// Any heater driving now.
    pub(crate) fn any_active(&self) -> bool {
        self.heaters.iter().any(HeaterState::active)
    }

    /// Every heater off now and disarmed (fault, host loss, disconnect,
    /// bootloader entry, supervisor lost): a heater needs a fresh
    /// configuration before any command drives it again.
    pub(crate) fn heaters_off<H: Thermal>(&mut self, hal: &mut H) {
        for (i, h) in self.heaters.iter_mut().enumerate() {
            h.armed = false;
            h.duty = 0;
            h.pwm.set_duty(0);
            h.window = None;
            h.stuck = 0;
            if h.pwm.level {
                h.pwm.level = false;
                hal.set_heater(i as u8, false);
            }
        }
    }

    fn adc_full<H: Thermal>(hal: &H) -> u32 {
        let bits = u32::from(hal.adc_bits().min(16));
        (1u32 << bits)
            .saturating_sub(1)
            .saturating_mul(u32::from(OVERSAMPLE))
    }

    /// Configure (and arm) a heater. `watchdog`: a hardware watchdog runs
    /// (no heating without one); `faulted`: a fault is latched (refused:
    /// clear it first). A heater that is off takes the new configuration
    /// in place of the old one (state reset first); while a heater is on
    /// no limit may be loosened (`WouldWeaken`).
    pub(crate) fn configure<H: Thermal>(
        &mut self,
        hal: &H,
        c: HeaterConfig,
        watchdog: bool,
        faulted: bool,
    ) -> ThermalResult {
        if c.heater >= hal.heater_count().min(MAX_WIRE_HEATERS as u8) {
            return Err(ThermalError::NoSuchOutput);
        }
        if !watchdog && !hal.heat_without_watchdog() {
            return Err(ThermalError::NoWatchdog);
        }
        if faulted {
            return Err(ThermalError::Faulted);
        }
        if c.channel >= Self::channels(hal) {
            return Err(ThermalError::NoSuchChannel);
        }
        let full = Self::adc_full(hal);
        let ok = c.raw_min < c.raw_hot
            && c.raw_hot < c.raw_max
            && u32::from(c.raw_max) <= full
            && (10..=10_000).contains(&c.pwm_period_ms)
            && c.max_jump >= 1
            && u32::from(c.max_jump) <= full / kiseki_proto::MAX_JUMP_DIVISOR
            && (1..=MAX_STUCK_REPORTS).contains(&c.stuck_reports)
            && (1_000..=MAX_RUNAWAY_WINDOW_MS).contains(&c.runaway.window_ms)
            && c.runaway.min_rise >= 1
            && c.runaway.min_duty >= 1
            && c.runaway.min_duty <= c.max_duty.max(1);
        if !ok {
            return Err(ThermalError::BadLimits);
        }
        let Some(h) = self.heaters.get_mut(usize::from(c.heater)) else {
            return Err(ThermalError::NoSuchOutput);
        };
        if h.active() {
            // On: the new limits may only tighten the running ones; duty,
            // window and checks carry on.
            if let Some(old) = h.cfg
                && !no_weaker(&old, &c)
            {
                return Err(ThermalError::WouldWeaken);
            }
        } else {
            // Off: the new configuration replaces the old one outright
            // (K-628), as if the heater had never been configured: fresh
            // runaway, jump, stuck and stale state. The pin level the
            // PWM last wrote is kept, so the next `run` drives the pin
            // to the level of duty 0 if it is not there yet.
            let level = h.pwm.level;
            *h = HeaterState::OFF;
            h.pwm.level = level;
        }
        let period = u64::from(c.pwm_period_ms).saturating_mul(u64::from(self.tick_rate)) / 1000;
        h.pwm
            .set_period(u32::try_from(period.max(1)).unwrap_or(u32::MAX / 2));
        if h.duty > c.max_duty {
            h.duty = c.max_duty;
        }
        h.pwm.set_duty(h.duty);
        self.quiet = false;
        h.window_reports = c
            .runaway
            .window_ms
            .saturating_mul(REPORT_HZ)
            .div_ceil(1000)
            .max(1);
        if h.cfg.is_none_or(|o| o.channel != c.channel) {
            h.prev = None;
        }
        h.cfg = Some(c);
        h.armed = true;
        Ok(())
    }

    pub(crate) fn pwm_config<H: Thermal>(&mut self, hal: &H, c: PwmConfig) -> ThermalResult {
        if c.output >= hal.pwm_output_count().min(MAX_PWM_OUTPUTS as u8) {
            return Err(ThermalError::NoSuchOutput);
        }
        if let Some(l) = c.link
            && l.channel >= Self::channels(hal)
        {
            return Err(ThermalError::NoSuchChannel);
        }
        // A link that would hold the output at 0 holds nothing: refused.
        if c.link.is_some_and(|l| l.duty.min(c.max_duty) == 0) {
            return Err(ThermalError::BadLimits);
        }
        self.quiet = false;
        if let Some(f) = self.outputs.get_mut(usize::from(c.output)) {
            f.max_duty = c.max_duty;
            f.link = c.link;
            if c.link.is_none() {
                f.forced = false;
            }
            f.pwm.set_duty(f.effective());
        }
        Ok(())
    }

    /// A heater command. `faulted`: a fault is latched (refused).
    pub(crate) fn heater_set<H: Thermal>(
        &mut self,
        hal: &H,
        s: HeaterSet,
        now: Tick,
        faulted: bool,
    ) {
        let n = hal.heater_count().min(MAX_WIRE_HEATERS as u8);
        let max_hold = u32::try_from(
            u64::from(HEATER_MAX_HOLD_MS).saturating_mul(u64::from(self.tick_rate)) / 1000,
        )
        .unwrap_or(i32::MAX as u32)
        .min(i32::MAX as u32);
        let Some(h) = self
            .heaters
            .get_mut(usize::from(s.heater))
            .filter(|_| s.heater < n)
        else {
            self.refused = self.refused.saturating_add(1);
            return;
        };
        let Some(c) = h.cfg else {
            self.refused = self.refused.saturating_add(1);
            return;
        };
        if faulted || !h.armed {
            self.refused = self.refused.saturating_add(1);
            return;
        }
        let left = tick_diff(s.until, now);
        if left <= 0 || s.duty == 0 {
            h.duty = 0;
        } else {
            h.duty = s.duty.min(c.max_duty);
            h.until = if left as u32 > max_hold {
                now.wrapping_add(max_hold)
            } else {
                s.until
            };
        }
        if h.duty == 0 {
            h.window = None;
        }
        h.pwm.set_duty(h.duty);
        self.quiet = false;
    }

    pub(crate) fn pwm_set<H: Thermal>(&mut self, hal: &H, s: PwmSet) {
        let n = hal.pwm_output_count().min(MAX_PWM_OUTPUTS as u8);
        match self
            .outputs
            .get_mut(usize::from(s.output))
            .filter(|_| s.output < n)
        {
            Some(f) => {
                self.quiet = false;
                f.duty = s.duty;
                f.pwm.set_duty(f.effective());
            }
            None => self.refused = self.refused.saturating_add(1),
        }
    }

    /// Nothing to do at `now` (every output quiet, no ADC sample due):
    /// keeps the PWM clock current and returns `true`; the caller skips
    /// [`ThermalCore::run`]. The common case with nothing configured or
    /// everything off: two compares and a store.
    pub(crate) fn idle(&mut self, now: Tick) -> bool {
        if self.quiet && tick_diff(now, self.next_sample) < 0 {
            self.last_pwm = now;
            true
        } else {
            false
        }
    }

    /// Per poll: deadlines, PWM levels, ADC sampling; at the end of a report
    /// period the safety checks. Returns faults to raise (at most one per
    /// heater per call; deadline expiries are `HeaterDeadline` warnings)
    /// and, if `want_report` (a host is listening), the report to publish.
    pub(crate) fn run<H: Thermal>(
        &mut self,
        hal: &mut H,
        now: Tick,
        want_report: bool,
        faults: &mut [Option<ThermalFault>; MAX_WIRE_HEATERS + 1],
    ) -> Option<ThermalReport> {
        let nh = usize::from(hal.heater_count()).min(MAX_WIRE_HEATERS);
        let nf = usize::from(hal.pwm_output_count()).min(MAX_PWM_OUTPUTS);
        // Deadlines.
        for (i, h) in self.heaters.iter_mut().enumerate().take(nh) {
            if h.duty > 0 && tick_diff(now, h.until) >= 0 {
                h.duty = 0;
                h.pwm.set_duty(0);
                h.window = None;
                if let Some(slot) = faults.get_mut(i) {
                    *slot = Some((i as u8, FaultCode::HeaterDeadline, 0));
                }
            }
        }
        // PWM.
        let d = tick_diff(now, self.last_pwm).max(0) as u32;
        self.last_pwm = now;
        // Levels are written on every change and re-asserted at every ADC
        // sample (every 15.6 ms): a pin that something else forced (the
        // supervisor's safe levels after a motion stall) can never
        // silently stay different from what the device intends.
        let reassert = tick_diff(now, self.next_sample) >= 0;
        for (i, h) in self.heaters.iter_mut().enumerate().take(nh) {
            let lvl = h.pwm.advance(d);
            if lvl != h.pwm.level || reassert {
                h.pwm.level = lvl;
                hal.set_heater(i as u8, lvl);
            }
        }
        let mut outputs_quiet = true;
        for (i, f) in self.outputs.iter_mut().enumerate().take(nf) {
            if hal.pwm_output_hw(i as u8) {
                // Hardware PWM: the timer keeps the duty; only a change
                // (and the periodic re-assertion) is written.
                let duty = f.effective();
                if duty != f.hw_out || reassert {
                    f.hw_out = duty;
                    hal.set_pwm_output_duty(i as u8, duty);
                }
                continue;
            }
            let lvl = f.pwm.advance(d);
            if lvl != f.pwm.level || reassert {
                f.pwm.level = lvl;
                hal.set_pwm_output(i as u8, lvl);
            }
            outputs_quiet &= f.pwm.quiet();
        }
        self.quiet = outputs_quiet
            && self
                .heaters
                .iter()
                .take(nh)
                .all(|h| h.duty == 0 && h.pwm.quiet());
        // ADC sampling.
        if tick_diff(now, self.next_sample) < 0 {
            return None;
        }
        self.next_sample = self.next_sample.wrapping_add(self.sample_ticks);
        if tick_diff(now, self.next_sample) >= 0 {
            // Fell behind: no burst.
            self.next_sample = now.wrapping_add(self.sample_ticks);
        }
        let nc = usize::from(Self::channels(hal));
        for ch in 0..nc {
            if let Some(v) = hal.adc_read(ch as u8)
                && let (Some(a), Some(n)) = (self.acc.get_mut(ch), self.got.get_mut(ch))
            {
                if (v == 0 || v >= PACED_FULL) && hal.adc_paced(ch as u8) {
                    *a = u32::from(v);
                    *n = GOT_FAULT;
                } else if *n != GOT_FAULT {
                    *a = a.saturating_add(u32::from(v));
                    *n = n.saturating_add(1);
                }
            }
        }
        self.samples = self.samples.saturating_add(1);
        if self.samples < OVERSAMPLE {
            return None;
        }
        self.samples = 0;
        let mut raw = [0u16; MAX_WIRE_ADC];
        for ch in 0..nc {
            let got = self.got.get(ch).copied().unwrap_or(0);
            let sum = self.acc.get(ch).copied().unwrap_or(0);
            let value = if got == GOT_FAULT {
                Some(sum)
            } else if hal.adc_paced(ch as u8) {
                // The rounded mean of what came; `None` for no reading.
                let n = u32::from(got);
                sum.saturating_add(n / 2).checked_div(n)
            } else {
                // One missing conversion makes the sum meaningless.
                (got == OVERSAMPLE).then_some(sum)
            };
            if let Some(r) = raw.get_mut(ch) {
                *r = value.map_or(RAW_INVALID, |v| {
                    u16::try_from(v)
                        .unwrap_or(RAW_INVALID - 1)
                        .min(RAW_INVALID - 1)
                });
            }
        }
        self.acc = [0; MAX_WIRE_ADC];
        self.got = [0; MAX_WIRE_ADC];
        self.last_raw = raw;
        // Safety checks.
        for (i, h) in self.heaters.iter_mut().enumerate().take(nh) {
            let Some(c) = h.cfg else { continue };
            let r = raw
                .get(usize::from(c.channel))
                .copied()
                .unwrap_or(RAW_INVALID);
            let f = check(h, &c, r);
            if let Some((code, detail)) = f
                && let Some(slot) = faults.get_mut(i)
            {
                *slot = Some((i as u8, code, detail));
            }
        }
        // Fan links (device-side hold at the link's duty). A reading that
        // is missing or outside its heater's valid range says nothing about
        // the heater, which may be hot: the fan runs. An open NTC and a
        // shorted RTD both read cold.
        let mut forced_mask = 0u8;
        for (i, f) in self.outputs.iter_mut().enumerate().take(nf) {
            let forced = f.link.is_some_and(|l| {
                let r = raw
                    .get(usize::from(l.channel))
                    .copied()
                    .unwrap_or(RAW_INVALID);
                r == RAW_INVALID
                    || hot_or_eq(l.rising, r, l.raw_on)
                    || self
                        .heaters
                        .iter()
                        .filter_map(|h| h.cfg.as_ref())
                        .any(|c| c.channel == l.channel && (r < c.raw_min || r > c.raw_max))
            });
            if forced != f.forced {
                f.forced = forced;
                f.pwm.set_duty(f.effective());
                self.quiet = false;
            }
            if forced && i < 8 {
                forced_mask |= 1 << i;
            }
        }
        if !want_report {
            // No host listening: the checks above ran; nothing to assemble.
            return None;
        }
        let mut duty = [0u16; MAX_WIRE_HEATERS];
        for (d, h) in duty.iter_mut().zip(self.heaters.iter()) {
            *d = h.duty;
        }
        let mut armed = 0u8;
        for (i, h) in self.heaters.iter().enumerate().take(8) {
            if h.armed {
                armed |= 1 << i;
            }
        }
        Some(ThermalReport {
            tick: now,
            raw,
            duty,
            outputs_forced: forced_mask,
            armed,
        })
    }
}

/// One heater's checks on its report value `r`.
fn check(h: &mut HeaterState, c: &HeaterConfig, r: u16) -> Option<(FaultCode, u32)> {
    if r == RAW_INVALID {
        h.stale = h.stale.saturating_add(1);
        return (h.stale >= STALE_REPORTS).then_some((FaultCode::SensorStale, 0));
    }
    h.stale = 0;
    let prev = h.prev.replace(r);
    if r < c.raw_min || r > c.raw_max {
        let above = if r > c.raw_max { 1u32 << 31 } else { 0 };
        return Some((FaultCode::SensorRange, u32::from(r) | above));
    }
    if hot_or_eq(c.rising, r, c.raw_hot) {
        return Some((FaultCode::OverTemp, u32::from(r)));
    }
    if let Some(p) = prev
        && r.abs_diff(p) > c.max_jump
    {
        return Some((FaultCode::SensorJump, (u32::from(p) << 16) | u32::from(r)));
    }
    if h.duty > 0 && prev == Some(r) {
        h.stuck = h.stuck.saturating_add(1);
        if h.stuck >= c.stuck_reports {
            return Some((FaultCode::SensorStuck, u32::from(r)));
        }
    } else {
        h.stuck = 0;
    }
    if h.duty > 0 && h.duty >= c.runaway.min_duty {
        match h.window {
            None => h.window = Some((r, 0)),
            Some((reference, n)) => {
                if moved_hot(c.rising, r, reference, c.runaway.min_rise) {
                    h.window = Some((r, 0));
                } else {
                    let n = n.saturating_add(1);
                    h.window = Some((reference, n));
                    if n >= h.window_reports {
                        return Some((FaultCode::HeatingStalled, u32::from(r)));
                    }
                }
            }
        }
    } else {
        h.window = None;
    }
    None
}

/// `new` weakens no limit of `old`.
fn no_weaker(old: &HeaterConfig, new: &HeaterConfig) -> bool {
    let hot_ok = if old.rising {
        new.raw_hot <= old.raw_hot
    } else {
        new.raw_hot >= old.raw_hot
    };
    new.channel == old.channel
        && new.rising == old.rising
        && hot_ok
        && new.raw_min >= old.raw_min
        && new.raw_max <= old.raw_max
        && new.max_duty <= old.max_duty
        && new.max_jump <= old.max_jump
        && new.stuck_reports <= old.stuck_reports
        && new.runaway.min_duty <= old.runaway.min_duty
        && new.runaway.window_ms <= old.runaway.window_ms
        && new.runaway.min_rise >= old.runaway.min_rise
        && new.pwm_period_ms == old.pwm_period_ms
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod pwm_tests {
    use super::Pwm;

    /// The constants are the derived `Default`s (K-615: the constructor
    /// uses them so that the core is built in place).
    #[test]
    fn off_constants_are_the_defaults() {
        extern crate std;
        use std::format;
        assert_eq!(format!("{:?}", Pwm::OFF), format!("{:?}", Pwm::default()));
        assert_eq!(
            format!("{:?}", super::HeaterState::OFF),
            format!("{:?}", super::HeaterState::default())
        );
    }

    fn pwm(period: u32, phase: u32, on: u32) -> Pwm {
        Pwm {
            period,
            on,
            phase,
            ..Pwm::default()
        }
    }

    /// The subtraction fast path gives exactly the remainder's phase.
    #[test]
    fn advance_matches_the_remainder() {
        let mut x: u32 = 0x1234_5678;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..200_000 {
            let period = match next() % 4 {
                0 => next() % 2000 + 1,
                1 => next().max(1),
                _ => u32::MAX - next() % 4,
            };
            let phase = next() % period;
            let d = match next() % 4 {
                0 => next() % 1000,
                1 => period.wrapping_add(next() % 3),
                _ => next(),
            };
            let mut p = pwm(period, phase, 1);
            p.advance(d);
            let want = ((u64::from(phase) + u64::from(d)) % u64::from(period)) as u32;
            assert_eq!(p.phase, want, "period {period} phase {phase} d {d}");
        }
        let mut p = pwm(0, 0, 5);
        assert!(!p.advance(7));
    }

    #[test]
    fn zero_duty_is_off() {
        let mut p = pwm(160_000, 0, 5);
        p.set_duty(0);
        assert_eq!(p.on, 0);
        assert!(!p.advance(1600));
        p.set_duty(65_535);
        assert_eq!(p.on, 160_000);
        assert!(p.advance(1600));
    }

    /// Delivered on-time over `periods` periods at sample interval `d`,
    /// starting from a fresh period.
    fn delivered(period: u32, d: u32, duty: u16, periods: u64) -> (u64, u64) {
        let mut p = Pwm::default();
        p.set_period(period);
        p.set_duty(duty);
        let total = u64::from(period) * periods;
        let mut t = 0u64;
        let mut on = 0u64;
        let mut level = p.advance(0);
        while t + u64::from(d) <= total {
            if level {
                on += u64::from(d);
            }
            t += u64::from(d);
            level = p.advance(d);
        }
        (on, t)
    }

    /// The average duty is the requested one: the error stays within one
    /// sample interval over any number of periods (no same-sign bias),
    /// for periods that are and are not multiples of the interval.
    #[test]
    fn average_duty_is_exact_over_many_periods() {
        // SKR-like: 8 MHz device ticks, thermal every 4 x 400 ticks.
        let d = 1600;
        let periods = [
            80_000,    // PWM output 100 Hz: exactly 50 intervals
            80_123,    // not a multiple
            81_599,    // just below a multiple
            800_000,   // heater 100 ms: 500 intervals
            1_234_567, // awkward heater period
            1_601,     // barely more than one interval
            4_000,     // 2.5 intervals
        ];
        let duties = [1u16, 655, 1310, 12_345, 32_768, 40_000, 64_880, 65_534];
        for &period in &periods {
            for &duty in &duties {
                for n in [1u64, 37, 400] {
                    let (on, t) = delivered(period, d, duty, n);
                    let want = t as f64 * f64::from(duty) / 65_535.0;
                    let err = on as f64 - want;
                    // Rounding of `on` per period (< 1 tick each) plus the
                    // carry left at the end (within two intervals).
                    assert!(
                        err.abs() <= 2.0 * f64::from(d) + n as f64,
                        "period {period} duty {duty} periods {n}: on {on} want {want:.0}"
                    );
                }
            }
        }
    }

    /// The old scheme (on while `phase < on`) had a fixed bias when the
    /// period is a multiple of the interval; the carried one does not
    /// drift: the error after 400 periods is no larger than after 37.
    #[test]
    fn no_accumulating_bias() {
        let d = 1600;
        for duty in [1000u16, 20_001, 33_333, 50_000] {
            let (on1, t1) = delivered(80_000, d, duty, 37);
            let (on2, t2) = delivered(80_000, d, duty, 4000);
            let e1 = on1 as f64 - t1 as f64 * f64::from(duty) / 65_535.0;
            let e2 = on2 as f64 - t2 as f64 * f64::from(duty) / 65_535.0;
            assert!(
                e2.abs() <= 2.0 * f64::from(d) + 4000.0,
                "duty {duty}: {e1} {e2}"
            );
        }
    }

    /// A duty change mid-period takes effect at once (owes its share of
    /// the rest of the period), not at the next period.
    #[test]
    fn duty_change_acts_in_the_current_period() {
        let mut p = Pwm::default();
        p.set_period(80_000);
        p.set_duty(0);
        for _ in 0..25 {
            assert!(!p.advance(1600));
        }
        p.set_duty(65_535 / 2);
        assert!(p.advance(1600));
    }
}
