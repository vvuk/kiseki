// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! H, the housekeeping core: thermal control (heater and PWM output switching,
//! deadlines, checks, reports), sensor batches, the host-loss watch,
//! credit reporting, the housekeeping rotation and H's fault latch
//! (`docs/firmware-contexts-proposal.md` sections 2 and 3).
//!
//! Reaches the other cores only through its [`HousePort`]: it consumes
//! [`HouseCmd`]s, reads M's and L's words and stop words, and publishes
//! [`crate::shared::HouseWords`]. Requests L forwards here are answered
//! here.

use crate::shared::{
    ACTIVE, ENABLED, G_PINS, HouseMsg, HousePort, STOP_HALT, STOP_HEAT, STOP_MOTION, STOP_RELEASE,
    StopSeen,
};
#[cfg(test)]
use crate::shared::{LinkWords, MotionWords};
use crate::thermal::ThermalCore;
use crate::{
    CHORE_ROTATION, Chore, Clock, MAX_SENSORS, Outbox, Sensors, Thermal, chore_spacing, send_with,
};
use kiseki_proto::*;
use serde::Serialize;

/// What H needs of the board.
pub trait HouseHal: Clock + Sensors + Thermal {}
impl<T: Clock + Sensors + Thermal> HouseHal for T {}

/// Commands from L to H. Requests carry their header: H answers them.
#[derive(Debug, Clone, Copy)]
pub(crate) enum HouseCmd {
    Info(Header),
    HeaterConfig(Header, HeaterConfig),
    HeaterRelease(Header, u8),
    PwmConfig(Header, PwmConfig),
    HeaterSet(HeaterSet),
    PwmSet(PwmSet),
    HostTimeout(Header, HostTimeoutReq),
    Sensor(Header, SensorConfig),
    ClearFault,
}

#[derive(Debug, Clone, Copy, Default)]
struct SensorState {
    interval: u32,
    next: Tick,
    first: Tick,
    fill: usize,
    buf: [u16; SENSOR_BATCH_LEN],
}

impl SensorState {
    /// Not sampling (`Default`, as a constant: K-615).
    const IDLE: Self = Self {
        interval: 0,
        next: 0,
        first: 0,
        fill: 0,
        buf: [0; SENSOR_BATCH_LEN],
    };
}

/// Host-loss watchdog state.
#[derive(Debug, Clone, Copy)]
struct HostWatch {
    timeout: HostTimeout,
    last: Tick,
    silent: u64,
    expired: bool,
    limit_ticks: Option<u64>,
}

pub(crate) fn host_limit_ticks(t: HostTimeout, tick_rate_hz: u32) -> Option<u64> {
    match t {
        HostTimeout::Millis(ms) => {
            Some(u64::from(ms).saturating_mul(u64::from(tick_rate_hz)) / 1000)
        }
        HostTimeout::Off => None,
    }
}

/// The housekeeping core for `M` motors with ring depth `Q`.
#[derive(Debug)]
pub struct HouseCore<const M: usize, const Q: usize> {
    thermal: ThermalCore,
    sensors: [SensorState; MAX_SENSORS],
    host: HostWatch,
    credit_due: [bool; M],
    /// Some `credit_due` may be set (the Credits chore's idle check).
    credit_any: bool,
    fault: Option<Fault>,
    /// `SupervisorLost` raised since the last `ClearFault`.
    supervisor_lost: bool,
    rotation: u8,
    tick_rate_hz: u32,
    motion_tick_ticks: u32,
    watchdog: bool,
    seen_m: StopSeen,
    seen_l: StopSeen,
    /// M's and L's news words for H as last taken in, and commands still
    /// queued after a bounded drain.
    seen_news_m: u32,
    seen_news_l: u32,
    backlog: bool,
    seen_heard: u32,
    seen_kicks: u32,
    seen_kick: [u32; M],
    seen_lost: u32,
    seen_lost_m: [u32; M],
    /// Per motor: Credits handed to L (wrapping); one is in flight while
    /// this differs from L's `credit_done`.
    handed: [u32; M],
}

impl<const M: usize, const Q: usize> HouseCore<M, Q> {
    /// Not inlined, every large field a constant: built straight into the
    /// caller's result, no stack copy (`ctx::split_parts`, K-615).
    #[inline(never)]
    pub(crate) fn new(
        boot: Tick,
        tick_rate_hz: u32,
        motion_tick_ticks: u32,
        watchdog: bool,
    ) -> Self {
        let t = HostTimeout::Millis(HOST_TIMEOUT_DEFAULT_MS);
        Self {
            thermal: ThermalCore::new(boot, tick_rate_hz),
            sensors: const { [SensorState::IDLE; MAX_SENSORS] },
            host: HostWatch {
                timeout: t,
                last: boot,
                silent: 0,
                expired: false,
                limit_ticks: host_limit_ticks(t, tick_rate_hz),
            },
            credit_due: const { [false; M] },
            credit_any: false,
            fault: None,
            supervisor_lost: false,
            rotation: 0,
            tick_rate_hz,
            motion_tick_ticks,
            watchdog,
            seen_m: StopSeen::ZERO,
            seen_l: StopSeen::ZERO,
            seen_news_m: 0,
            seen_news_l: 0,
            backlog: false,
            seen_heard: 0,
            seen_kicks: 0,
            seen_kick: const { [0; M] },
            seen_lost: 0,
            seen_lost_m: const { [0; M] },
            handed: const { [0; M] },
        }
    }

    #[cfg(test)]
    pub(crate) fn host_timeout(&self) -> HostTimeout {
        self.host.timeout
    }
    #[cfg(test)]
    pub(crate) fn host_limit(&self) -> Option<u64> {
        self.host.limit_ticks
    }
    #[cfg(test)]
    pub(crate) fn thermal_refused(&self) -> u32 {
        self.thermal.refused
    }

    fn faulted(&self, p: &HousePort<'_, M, Q>) -> bool {
        self.fault.is_some() || p.mw().latched() || p.lw().latched()
    }

    fn reply<T: Serialize>(
        &self,
        p: &HousePort<'_, M, Q>,
        out: &mut impl Outbox,
        req: &Header,
        key: WireKey,
        body: &T,
    ) {
        let hdr = Header {
            key,
            seq_no: req.seq_no,
        };
        if !send_with(out, &hdr, body) {
            p.hw().count_dropped(p.tok());
        }
    }

    /// The next item of [`CHORE_ROTATION`] (advances the rotation).
    pub(crate) fn next_chore(&mut self) -> Chore {
        const _: () = assert!(CHORE_ROTATION.len() == 8);
        let slot = self.rotation & 7;
        self.rotation = slot.wrapping_add(1) & 7;
        CHORE_ROTATION
            .get(usize::from(slot))
            .copied()
            .unwrap_or(Chore::Board)
    }

    // ------------------------------------------------------------ absorb

    /// Apply what M and L published since the last run: heater-off
    /// requests, host traffic, enqueue acknowledgements, credit events, up
    /// to `max` commands. Cheap when nothing moved (one load per source).
    ///
    /// Nothing-new path (inline): one load each of L's and M's news words
    /// for H, no stores. Everything else is out of line.
    #[inline(always)]
    pub(crate) fn absorb<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        out: &mut impl Outbox,
        max: usize,
    ) {
        let (nl, nm) = (p.lw().news_h(), p.mw().news());
        if nl == self.seen_news_l && nm == self.seen_news_m && !self.backlog {
            return;
        }
        self.absorb_news(hal, p, &mut crate::DynOutbox(out), max, nl, nm);
    }

    #[cfg(test)]
    pub(crate) fn news_dbg(
        &self,
        mw: &MotionWords<M>,
        lw: &LinkWords<M>,
    ) -> (u32, u32, u32, u32, bool) {
        (
            lw.news_h(),
            self.seen_news_l,
            mw.news(),
            self.seen_news_m,
            self.backlog,
        )
    }

    /// Whether [`HouseCore::absorb`] has anything to take in (the same
    /// two loads, without a port; the step-2 test wrapper's settle).
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn has_news(&self, mw: &MotionWords<M>, lw: &LinkWords<M>) -> bool {
        lw.news_h() != self.seen_news_l || mw.news() != self.seen_news_m || self.backlog
    }

    #[inline(never)]
    fn absorb_news<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        out: &mut crate::DynOutbox<'_>,
        max: usize,
        nl: u32,
        nm: u32,
    ) {
        // Pairs with the Release bump of the news words read Relaxed.
        core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
        // Read before the sources below: a later write bumps them again.
        self.seen_news_l = nl;
        self.seen_news_m = nm;
        let bits = self.seen_m.take(p.mw().stop.load()) | self.seen_l.take(p.lw().stop.load());
        if bits & (1 << STOP_HEAT) != 0 {
            self.thermal.heaters_off(hal);
        }
        let (heard, tick) = p.lw().heard();
        if heard != self.seen_heard {
            self.seen_heard = heard;
            self.host.last = tick;
            self.host.silent = 0;
            self.host.expired = false;
            p.hw().set_host_expired(p.tok(), false);
        }
        let lost = p.lw().lost();
        if lost != self.seen_lost {
            self.seen_lost = lost;
            for i in 0..M {
                let k = p.lw().credit_lost(i);
                if let (Some(s), Some(d)) =
                    (self.seen_lost_m.get_mut(i), self.credit_due.get_mut(i))
                    && *s != k
                {
                    *s = k;
                    *d = true;
                    self.credit_any = true;
                }
            }
        }
        let kicks = p.mw().kicks();
        if kicks != self.seen_kicks {
            self.seen_kicks = kicks;
            for i in 0..M {
                let k = p.mw().credit_kick(i);
                if let (Some(s), Some(d)) = (self.seen_kick.get_mut(i), self.credit_due.get_mut(i))
                    && *s != k
                {
                    *s = k;
                    *d = true;
                    self.credit_any = true;
                }
            }
        }
        let mut n = 0;
        while n < max {
            // Taken off the ring only once applied (and answered): L's
            // `ready` then cannot see an empty ring before the reply,
            // whatever the interleaving (two threads, a later second core).
            let Some(c) = p.cmds().peek() else { break };
            self.apply(c, hal, p, out);
            // Its effect published before the command leaves the ring, as
            // M does (`publish_summary`): L reads H's words for the next
            // request once the ring is empty (`LinkCtx::ready`), which on
            // a second core could otherwise see the pop first.
            self.publish_words(p);
            crate::preempt::point(crate::preempt::Point::HPop);
            let _ = p.cmds().pop();
            n = n.saturating_add(1);
        }
        // Commands left over (bounded drain): look again next time.
        self.backlog = !p.cmds().is_empty();
        self.publish_words(p);
    }

    /// H's state words L reads (`heaters_active`, for `host_link_lost`).
    fn publish_words(&self, p: &HousePort<'_, M, Q>) {
        p.hw()
            .set_heaters_active(p.tok(), self.thermal.any_active());
    }

    fn apply<H: HouseHal>(
        &mut self,
        c: HouseCmd,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        out: &mut impl Outbox,
    ) {
        match c {
            HouseCmd::Info(hdr) => {
                let info = self.thermal.info(hal, self.watchdog);
                self.reply(p, out, &hdr, ThermalInfoEp::RESP_ID, &info);
            }
            HouseCmd::HeaterConfig(hdr, r) => {
                let faulted = self.faulted(p);
                let res = self.thermal.configure(hal, r, self.watchdog, faulted);
                self.reply(p, out, &hdr, HeaterConfigEp::RESP_ID, &res);
            }
            HouseCmd::HeaterRelease(hdr, h) => {
                let res = self.thermal.release(hal, h);
                self.reply(p, out, &hdr, HeaterReleaseEp::RESP_ID, &res);
            }
            HouseCmd::PwmConfig(hdr, r) => {
                // After a tick-overrun trip nothing is configured.
                let res = if p.mw().locked_out() {
                    Err(ThermalError::Faulted)
                } else {
                    self.thermal.pwm_config(hal, r)
                };
                self.reply(p, out, &hdr, PwmConfigEp::RESP_ID, &res);
            }
            HouseCmd::HeaterSet(r) => {
                let now = hal.now();
                let faulted = self.faulted(p);
                self.thermal.heater_set(hal, r, now, faulted);
            }
            HouseCmd::PwmSet(r) => {
                if !p.mw().locked_out() {
                    self.thermal.pwm_set(hal, r);
                }
            }
            HouseCmd::HostTimeout(hdr, r) => {
                let res = self.set_host_timeout(r);
                self.reply(p, out, &hdr, HostTimeoutEp::RESP_ID, &res);
            }
            HouseCmd::Sensor(hdr, r) if H::SENSORS => {
                let res = self.configure_sensor(hal, p, r);
                self.reply(p, out, &hdr, ConfigureSensor::RESP_ID, &res);
            }
            // Never constructed without `Sensors::SENSORS` (the link core
            // answers `kiseki/sensor` like an unknown key there).
            HouseCmd::Sensor(..) => {}
            HouseCmd::ClearFault => {
                self.supervisor_lost = false;
                self.fault = None;
                p.hw().set_latched(p.tok(), false);
            }
        }
    }

    fn set_host_timeout(&mut self, r: HostTimeoutReq) -> HostTimeoutResult {
        match r {
            Some(HostTimeout::Millis(ms))
                if !(HOST_TIMEOUT_MIN_MS..=HOST_TIMEOUT_MAX_MS).contains(&ms) =>
            {
                return Err(HostTimeoutError::OutOfRange);
            }
            Some(t) => {
                self.host.timeout = t;
                self.host.limit_ticks = host_limit_ticks(t, self.tick_rate_hz);
                // A lower timeout must not inherit the silence already
                // accumulated under the old one: the interrupt may preempt
                // L right after the set was forwarded, before the end-of-
                // dispatch timer restart reaches H, whose host watch would
                // then trip at once at Shutdown (`HostLost`). The `expired`
                // state stays: an already-expired watch is not cleared.
                self.host.silent = 0;
            }
            None => {}
        }
        Ok(self.host.timeout)
    }

    fn configure_sensor<H: HouseHal>(
        &mut self,
        hal: &H,
        p: &HousePort<'_, M, Q>,
        r: SensorConfig,
    ) -> SensorResult {
        if p.mw().locked_out() {
            return Err(SensorError::Faulted);
        }
        let n = usize::from(hal.sensor_count()).min(MAX_SENSORS);
        let s = self
            .sensors
            .get_mut(usize::from(r.sensor))
            .filter(|_| usize::from(r.sensor) < n);
        let s = s.ok_or(SensorError::NoSuchSensor)?;
        let min_ticks = chore_spacing(Chore::Sensors).saturating_mul(self.motion_tick_ticks);
        if r.interval_ticks != 0 && r.interval_ticks < min_ticks {
            return Err(SensorError::IntervalTooShort { min_ticks });
        }
        let now = hal.now();
        *s = SensorState {
            interval: r.interval_ticks,
            next: now,
            first: now,
            ..SensorState::default()
        };
        Ok(())
    }

    // ------------------------------------------------------------ faults

    /// Latch and act on a fault raised by H; the record goes to L.
    pub(crate) fn raise<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        f: Fault,
    ) {
        if f.severity >= Severity::StopMotion {
            p.hw().stop_req(p.tok(), &[STOP_MOTION]);
            self.thermal.heaters_off(hal);
            if self.fault.is_none() {
                self.fault = Some(f);
            }
            p.hw().set_latched(p.tok(), true);
        }
        if f.severity >= Severity::Shutdown {
            p.hw().stop_req(p.tok(), &[STOP_RELEASE]);
        }
        p.push_fault(f);
        p.hw()
            .set_heaters_active(p.tok(), self.thermal.any_active());
    }

    /// Board code (the motion interrupt's board chore today): the
    /// supervisor stalled. Every heater off and disarmed, `SupervisorLost`
    /// latched once until `ClearFault`.
    pub(crate) fn supervisor_lost<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
    ) {
        if self.supervisor_lost {
            return;
        }
        self.thermal.heaters_off(hal);
        self.supervisor_lost = true;
        let tick = hal.now();
        self.raise(
            hal,
            p,
            Fault {
                source: FaultSource::System,
                code: FaultCode::SupervisorLost,
                severity: Severity::StopMotion,
                tick,
                detail: 0,
            },
        );
    }

    // ------------------------------------------------------------ chores

    /// Run housekeeping item `c` for `now` (absorbing first). `EddyProbeFlush`
    /// and `Board` are not H's (L and board code).
    pub(crate) fn housekeeping<H: HouseHal>(
        &mut self,
        c: Chore,
        now: Tick,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
    ) {
        match c {
            Chore::Thermal => self.run_thermal(hal, p, now),
            Chore::Credits => self.flush_credits(p),
            Chore::HostWatch => self.run_host_watch(hal, p, now),
            Chore::Sensors => self.run_sensors(hal, p, now),
            Chore::EddyProbeFlush | Chore::Board => {}
        }
    }

    pub(crate) fn run_host_watch<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        now: Tick,
    ) {
        let d = u64::from(tick_diff(now, self.host.last).max(0) as u32);
        self.host.last = now;
        self.host.silent = self.host.silent.saturating_add(d);
        let Some(limit) = self.host.limit_ticks else {
            return;
        };
        if self.host.expired || self.host.silent < limit {
            return;
        }
        self.host.expired = true;
        p.hw().set_host_expired(p.tok(), true);
        let busy = (0..M)
            .any(|i| p.mw().status(i) & (ACTIVE | ENABLED) != 0 || p.segs().len(i) != 0)
            || p.mw().groups() & G_PINS != 0
            || self.thermal.any_active();
        p.hw().stop_req(p.tok(), &[STOP_HALT]);
        self.thermal.heaters_off(hal);
        if busy {
            self.raise(
                hal,
                p,
                Fault {
                    source: FaultSource::System,
                    code: FaultCode::HostLost,
                    severity: Severity::Shutdown,
                    tick: now,
                    detail: match self.host.timeout {
                        HostTimeout::Millis(ms) => ms,
                        HostTimeout::Off => 0,
                    },
                },
            );
        }
        p.hw()
            .set_heaters_active(p.tok(), self.thermal.any_active());
    }

    pub(crate) fn flush_credits(&mut self, p: &mut HousePort<'_, M, Q>) {
        if !self.credit_any {
            return;
        }
        let mut left = false;
        for i in 0..M {
            if !self.credit_due.get(i).copied().unwrap_or(false) {
                continue;
            }
            let handed = self.handed.get(i).copied().unwrap_or(0);
            if handed != p.lw().credit_done(i) {
                // The last Credit is not sent yet (deferred link work):
                // L rebuilds it from the state at send time, so a second
                // one now would only repeat it. Still owed; decided once
                // L is done with the first.
                left = true;
                continue;
            }
            if p.mw().credit_kick(i) == p.lw().covered_kick(i) {
                // Owed only for kicks the Credit L sent already covered.
                if let Some(d) = self.credit_due.get_mut(i) {
                    *d = false;
                }
                continue;
            }
            let c = Credit {
                motor: i as u8,
                free: Q.saturating_sub(p.segs().len(i)) as u16,
                completed: p.mw().completed(i),
            };
            // Reported once L sent it (an acknowledgement comes back);
            // L returns a Credit it could not send.
            if p.hand(HouseMsg::Credit(c))
                && let (Some(d), Some(h)) = (self.credit_due.get_mut(i), self.handed.get_mut(i))
            {
                *d = false;
                *h = h.wrapping_add(1);
            } else {
                left = true;
            }
        }
        self.credit_any = left;
    }

    pub(crate) fn run_thermal<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        now: Tick,
    ) {
        if self.thermal.idle(now) {
            return;
        }
        let host_active = p.lw().host_seen() && !self.host.expired;
        let want_report = hal.adc_count() > 0 && host_active;
        let mut faults = [None; MAX_WIRE_HEATERS + 1];
        let report = {
            let mut g = Guarded {
                hal: &mut *hal,
                p,
                seen_m: self.seen_m,
                seen_l: self.seen_l,
            };
            self.thermal.run(&mut g, now, want_report, &mut faults)
        };
        for (heater, code, detail) in faults.into_iter().flatten() {
            let severity = if code == FaultCode::HeaterDeadline {
                Severity::Warning
            } else {
                Severity::StopMotion
            };
            if code == FaultCode::OverTemp {
                hal.power_cutoff();
            }
            if severity >= Severity::StopMotion && self.faulted(p) {
                continue;
            }
            self.raise(
                hal,
                p,
                Fault {
                    source: FaultSource::Heater(heater),
                    code,
                    severity,
                    tick: now,
                    detail,
                },
            );
        }
        if let Some(r) = report {
            let _ = p.hand(HouseMsg::Thermal(r));
        }
        p.hw()
            .set_heaters_active(p.tok(), self.thermal.any_active());
    }

    pub(crate) fn run_sensors<H: HouseHal>(
        &mut self,
        hal: &mut H,
        p: &mut HousePort<'_, M, Q>,
        now: Tick,
    ) {
        // No raw sensors in this image: the chore does nothing (the loop
        // below is compiled out for `Sensors::SENSORS` false).
        if !H::SENSORS {
            return;
        }
        let n = usize::from(hal.sensor_count()).min(MAX_SENSORS);
        for i in 0..n {
            if !self
                .sensors
                .get(i)
                .is_some_and(|s| s.interval != 0 && tick_diff(now, s.next) >= 0)
            {
                continue;
            }
            let Some(s) = self.sensors.get(i).copied() else {
                continue;
            };
            let v = hal.read(i as u8);
            let mut s = s;
            if s.fill == 0 {
                s.first = s.next;
            }
            if let Some(slot) = s.buf.get_mut(s.fill) {
                *slot = v;
            }
            s.fill = s.fill.saturating_add(1);
            s.next = s.next.wrapping_add(s.interval);
            let behind = i32::try_from(s.interval).unwrap_or(i32::MAX);
            if tick_diff(now, s.next) >= behind {
                s.next = now.wrapping_add(s.interval);
                s.fill = 0;
            }
            if s.fill >= SENSOR_BATCH_LEN {
                let b = SensorBatch {
                    sensor: i as u8,
                    first_tick: s.first,
                    interval_ticks: s.interval,
                    samples: s.buf,
                };
                s.fill = 0;
                let _ = p.hand(HouseMsg::Sensor(b));
            }
            if let Some(slot) = self.sensors.get_mut(i) {
                *slot = s;
            }
        }
    }
}

/// H's heater writes, "write, then check": after a write that turns a
/// heater on, a heater-off request from M or L that H has not acted on
/// yet (or the overrun lockout) turns it off again at once. On one core M
/// or L cannot run between the write and the check without the check
/// seeing it; on two cores the window is the few cycles between the two.
struct Guarded<'a, 'b, H, const M: usize, const Q: usize> {
    hal: &'a mut H,
    p: &'a HousePort<'b, M, Q>,
    seen_m: StopSeen,
    seen_l: StopSeen,
}

impl<H: Thermal, const M: usize, const Q: usize> Thermal for Guarded<'_, '_, H, M, Q> {
    fn adc_count(&self) -> u8 {
        self.hal.adc_count()
    }
    fn adc_bits(&self) -> u8 {
        self.hal.adc_bits()
    }
    fn adc_read(&mut self, channel: u8) -> Option<u16> {
        self.hal.adc_read(channel)
    }
    fn heater_count(&self) -> u8 {
        self.hal.heater_count()
    }
    fn set_heater(&mut self, heater: u8, on: bool) {
        self.hal.set_heater(heater, on);
        if on
            && (self.seen_m.moved(self.p.mw().stop.load(), STOP_HEAT)
                || self.seen_l.moved(self.p.lw().stop.load(), STOP_HEAT)
                || self.p.mw().locked_out())
        {
            self.hal.set_heater(heater, false);
        }
    }
    fn pwm_output_count(&self) -> u8 {
        self.hal.pwm_output_count()
    }
    fn set_pwm_output(&mut self, output: u8, on: bool) {
        self.hal.set_pwm_output(output, on);
    }
    fn pwm_output_hw(&self, output: u8) -> bool {
        self.hal.pwm_output_hw(output)
    }
    fn set_pwm_output_duty(&mut self, output: u8, duty: u16) {
        self.hal.set_pwm_output_duty(output, duty);
    }
    fn heat_without_watchdog(&self) -> bool {
        self.hal.heat_without_watchdog()
    }
    fn power_cutoff(&mut self) {
        self.hal.power_cutoff();
    }
}

/// The constant is the derived `Default` (K-615: the constructor uses it so
/// that the core is built in place).
#[cfg(test)]
#[test]
fn sensor_state_idle_is_the_default() {
    extern crate std;
    assert_eq!(
        std::format!("{:?}", SensorState::IDLE),
        std::format!("{:?}", SensorState::default())
    );
}
