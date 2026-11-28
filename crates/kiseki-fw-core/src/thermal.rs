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
//!   knowledge).
//! * **Outputs**: heaters and fans are switched by software
//!   time-proportioning (PWM) at motion-tick resolution: heaters with the
//!   configured period (`HeaterConfig::pwm_period_ms`), fans at
//!   [`FAN_PWM_HZ`]. [`Thermal::set_heater`] / [`Thermal::set_fan`] are called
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
/// Fan software-PWM frequency.
pub const FAN_PWM_HZ: u32 = 100;
/// Most fans fw-core drives.
pub const MAX_FANS: usize = 4;
pub use kiseki_proto::{MAX_RUNAWAY_WINDOW_MS, MAX_STUCK_REPORTS};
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
    /// Heaters (board `heater`s in order), at most [`MAX_WIRE_HEATERS`].
    fn heater_count(&self) -> u8 {
        0
    }
    /// Drive heater `heater` on or off (active level is board knowledge).
    fn set_heater(&mut self, _heater: u8, _on: bool) {}
    /// Fans (board `fan`s in order), at most [`MAX_FANS`].
    fn fan_count(&self) -> u8 {
        0
    }
    /// Drive fan `fan` on or off.
    fn set_fan(&mut self, _fan: u8, _on: bool) {}
    /// The image was built to heat without a hardware watchdog
    /// (`KISEKI_HEAT_WITHOUT_WATCHDOG`, a user override; default `false`).
    fn heat_without_watchdog(&self) -> bool {
        false
    }
    /// Called on [`FaultCode::OverTemp`]: cut heater power by other means
    /// (a bound PS-ON or safety relay output) in case the heater switch
    /// itself is stuck on. Default: nothing (no such output bound yet).
    fn power_cutoff(&mut self) {}
}

#[derive(Debug, Clone, Copy, Default)]
struct Pwm {
    period: u32,
    on: u32,
    phase: u32,
    level: bool,
}

impl Pwm {
    /// Advance by `d` ticks; the new level.
    fn advance(&mut self, d: u32) -> bool {
        if self.period == 0 {
            return false;
        }
        // Normal case (one motion tick, `d` far below the period): one
        // subtraction. The remainder (a software divide on Cortex-M0+) only
        // after a gap longer than a period; same result either way.
        let p = self.phase.wrapping_add(d);
        self.phase = if p < self.period {
            p
        } else if let Some(q) = p.checked_sub(self.period)
            && q < self.period
        {
            q
        } else {
            p.checked_rem(self.period).unwrap_or(0)
        };
        self.phase < self.on
    }

    fn set_duty(&mut self, duty: u16) {
        if duty == 0 {
            // `heaters_off` path: no 64-bit multiply and divide.
            self.on = 0;
            return;
        }
        let on = u64::from(self.period).saturating_mul(u64::from(duty)) / 65_535;
        self.on = u32::try_from(on).unwrap_or(u32::MAX);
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
    fn active(&self) -> bool {
        self.duty > 0
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct FanState {
    duty: u16,
    link: Option<FanLink>,
    forced: bool,
    pwm: Pwm,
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
    fans: [FanState; MAX_FANS],
    acc: [u32; MAX_WIRE_ADC],
    invalid: [bool; MAX_WIRE_ADC],
    samples: u8,
    next_sample: Tick,
    sample_ticks: u32,
    last_pwm: Tick,
    last_raw: [u16; MAX_WIRE_ADC],
    tick_rate: u32,
    /// Heater/fan commands refused (unconfigured, faulted, bad index).
    pub refused: u32,
}

/// A thermal fault to raise: (heater, code, detail).
pub(crate) type ThermalFault = (u8, FaultCode, u32);

impl ThermalCore {
    pub(crate) fn new(now: Tick, tick_rate: u32) -> Self {
        let sample_ticks = tick_rate
            .checked_div(REPORT_HZ * OVERSAMPLE as u32)
            .unwrap_or(1)
            .max(1);
        let fan_period = tick_rate.checked_div(FAN_PWM_HZ).unwrap_or(1).max(1);
        let mut fans = [FanState::default(); MAX_FANS];
        for f in &mut fans {
            f.pwm.period = fan_period;
        }
        Self {
            heaters: [HeaterState::default(); MAX_WIRE_HEATERS],
            fans,
            acc: [0; MAX_WIRE_ADC],
            invalid: [false; MAX_WIRE_ADC],
            samples: 0,
            next_sample: now.wrapping_add(sample_ticks),
            sample_ticks,
            last_pwm: now,
            last_raw: [0; MAX_WIRE_ADC],
            tick_rate,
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
            fans: hal.fan_count().min(MAX_FANS as u8),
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
    /// clear it first). While a heater is configured no limit may be
    /// loosened (`WouldWeaken`); loosening needs `release` first.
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
        if let Some(old) = h.cfg
            && !no_weaker(&old, &c)
        {
            return Err(ThermalError::WouldWeaken);
        }
        let period = u64::from(c.pwm_period_ms).saturating_mul(u64::from(self.tick_rate)) / 1000;
        h.pwm.period = u32::try_from(period.max(1)).unwrap_or(u32::MAX / 2);
        if h.duty > c.max_duty {
            h.duty = c.max_duty;
        }
        h.pwm.set_duty(h.duty);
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

    /// Unconfigure a heater (to configure it with looser limits). Only
    /// while it is off (`Active` otherwise); it is disarmed and refuses
    /// commands until configured again.
    pub(crate) fn release<H: Thermal>(&mut self, hal: &H, heater: u8) -> ThermalResult {
        let n = hal.heater_count().min(MAX_WIRE_HEATERS as u8);
        let h = self
            .heaters
            .get_mut(usize::from(heater))
            .filter(|_| heater < n)
            .ok_or(ThermalError::NoSuchOutput)?;
        if h.active() {
            return Err(ThermalError::Active);
        }
        *h = HeaterState::default();
        Ok(())
    }

    pub(crate) fn fan_config<H: Thermal>(&mut self, hal: &H, c: FanConfig) -> ThermalResult {
        if c.fan >= hal.fan_count().min(MAX_FANS as u8) {
            return Err(ThermalError::NoSuchOutput);
        }
        if let Some(l) = c.link
            && l.channel >= Self::channels(hal)
        {
            return Err(ThermalError::NoSuchChannel);
        }
        if let Some(f) = self.fans.get_mut(usize::from(c.fan)) {
            f.link = c.link;
            if c.link.is_none() {
                f.forced = false;
                f.pwm.set_duty(f.duty);
            }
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
    }

    pub(crate) fn fan_set<H: Thermal>(&mut self, hal: &H, s: FanSet) {
        let n = hal.fan_count().min(MAX_FANS as u8);
        match self.fans.get_mut(usize::from(s.fan)).filter(|_| s.fan < n) {
            Some(f) => {
                f.duty = s.duty;
                if !f.forced {
                    f.pwm.set_duty(s.duty);
                }
            }
            None => self.refused = self.refused.saturating_add(1),
        }
    }

    /// Per poll: deadlines, PWM levels, ADC sampling; at the end of a report
    /// period the safety checks. Returns faults to raise (at most one per
    /// heater per call; deadline expiries are `HeaterDeadline` warnings)
    /// and the report to publish.
    pub(crate) fn run<H: Thermal>(
        &mut self,
        hal: &mut H,
        now: Tick,
        faults: &mut [Option<ThermalFault>; MAX_WIRE_HEATERS + 1],
    ) -> Option<ThermalReport> {
        let nh = usize::from(hal.heater_count()).min(MAX_WIRE_HEATERS);
        let nf = usize::from(hal.fan_count()).min(MAX_FANS);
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
        for (i, f) in self.fans.iter_mut().enumerate().take(nf) {
            let lvl = f.pwm.advance(d);
            if lvl != f.pwm.level || reassert {
                f.pwm.level = lvl;
                hal.set_fan(i as u8, lvl);
            }
        }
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
            match hal.adc_read(ch as u8) {
                Some(v) => {
                    if let Some(a) = self.acc.get_mut(ch) {
                        *a = a.saturating_add(u32::from(v));
                    }
                }
                None => {
                    if let Some(x) = self.invalid.get_mut(ch) {
                        *x = true;
                    }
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
            let inv = self.invalid.get(ch).copied().unwrap_or(true);
            let sum = self.acc.get(ch).copied().unwrap_or(0);
            if let Some(r) = raw.get_mut(ch) {
                *r = if inv {
                    RAW_INVALID
                } else {
                    u16::try_from(sum)
                        .unwrap_or(RAW_INVALID - 1)
                        .min(RAW_INVALID - 1)
                };
            }
        }
        self.acc = [0; MAX_WIRE_ADC];
        self.invalid = [false; MAX_WIRE_ADC];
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
        // Fan links.
        let mut forced_mask = 0u8;
        for (i, f) in self.fans.iter_mut().enumerate().take(nf) {
            let forced = f.link.is_some_and(|l| {
                let r = raw
                    .get(usize::from(l.channel))
                    .copied()
                    .unwrap_or(RAW_INVALID);
                r != RAW_INVALID && hot_or_eq(l.rising, r, l.raw_on)
            });
            if forced != f.forced {
                f.forced = forced;
                f.pwm.set_duty(if forced { u16::MAX } else { f.duty });
            }
            if forced && i < 8 {
                forced_mask |= 1 << i;
            }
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
            fans_forced: forced_mask,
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
    if h.duty > 0 && c.stuck_reports > 0 && prev == Some(r) {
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
        && (old.stuck_reports == 0
            || (new.stuck_reports != 0 && new.stuck_reports <= old.stuck_reports))
        && new.runaway.min_duty <= old.runaway.min_duty
        && new.runaway.window_ms <= old.runaway.window_ms
        && new.runaway.min_rise >= old.runaway.min_rise
        && new.pwm_period_ms == old.pwm_period_ms
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod pwm_tests {
    use super::Pwm;

    /// The subtraction fast path gives exactly the remainder's result.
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
                1 => next(),
                2 => u32::MAX - next() % 4,
                _ => 0,
            };
            let phase = if period == 0 { 0 } else { next() % period };
            let d = match next() % 4 {
                0 => next() % 1000,
                1 => period.wrapping_add(next() % 3),
                _ => next(),
            };
            let on = next();
            let mut p = Pwm {
                period,
                on,
                phase,
                level: false,
            };
            let lvl = p.advance(d);
            let want = if period == 0 {
                phase
            } else {
                phase.wrapping_add(d) % period
            };
            if period != 0 {
                assert_eq!(p.phase, want, "period {period} phase {phase} d {d}");
                assert_eq!(lvl, want < on);
            } else {
                assert!(!lvl);
            }
        }
    }

    #[test]
    fn zero_duty_is_off() {
        let mut p = Pwm {
            period: 160_000,
            on: 5,
            phase: 0,
            level: false,
        };
        p.set_duty(0);
        assert_eq!(p.on, 0);
        p.set_duty(65_535);
        assert_eq!(p.on, 160_000);
    }
}
