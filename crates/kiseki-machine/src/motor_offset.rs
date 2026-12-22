// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `motor-offset` stages on the machine: install, clear, controls, status
//! and trace (`crate::offset` has the stage itself;
//! `docs/host-architecture.md`, "Motor-offset stages").
//!
//! A stage changes only while nothing moves and nothing is queued, so every
//! queued move was planned with the reserve of the instance it runs with.

use crate::machine::{Inner, STEP_MARGIN, lock, step_cap};
use crate::offset::{
    EVAL_MAX_RUN, Installed, MotorOffset, OffsetCaller, OffsetChange, OffsetControl, OffsetEvent,
    OffsetGone, OffsetSlot, OffsetStatus, OffsetsGone, SEGMENT_SHARE, Site, TRACE_MAX, Trace,
    TraceSample, WINDOW, check_stage, declared,
};
use crate::queue::{ControlsAt, Item};
use crate::seg_budget::BucketParams;
use crate::{Machine, MachineError, State};
use std::sync::Arc;
use std::time::Duration;

/// Least time the stages have before a run's start: on a slow link the
/// start's own requests need all of the usual lead, and a short interruption
/// inside a stage must not stop the print there either.
const START_ROOM: Duration = Duration::from_millis(70);

/// Events kept until taken; the oldest go first (a front end that takes
/// none, such as a one-shot run).
const EVENTS_KEPT: usize = 64;

impl Inner {
    /// Mute the stages of `motors` that use the position for a change of its
    /// reference ([`Inner::reference_lost`]). One event for all that were applied until
    /// now, none if there was no such stage.
    pub(crate) fn mute_motors(&mut self, motors: &[usize], why: &str) {
        let mut off = motors.to_vec();
        off.retain(|&i| self.offsets[i].mute_reference(why));
        self.offset_event(&off, OffsetChange::Muted(why.into()));
    }

    /// Motor `i`'s stage was muted for a violation.
    pub(crate) fn offset_violated(&mut self, i: usize) {
        let why = self.offsets[i].last_violation().to_string();
        self.offset_event(&[i], OffsetChange::Violation(why));
    }

    /// Controls whose place in the queue has come.
    pub(crate) fn offset_controls_due(&mut self, controls: &[ControlsAt]) {
        for c in controls {
            if let Some(o) = self.offsets.get_mut(c.motor) {
                o.controls_due(c.number, &c.values);
            }
        }
    }

    /// Nothing queued is left, or it is dropped: every stage has the controls
    /// asked for last.
    pub(crate) fn settle_offset_controls(&mut self) {
        for o in &mut self.offsets {
            o.settle_controls();
        }
    }

    /// Keep an event for the stages installed on `motors`: one per owner.
    fn offset_event(&mut self, motors: &[usize], change: OffsetChange) {
        let mut events: Vec<OffsetEvent> = Vec::new();
        for &i in motors {
            let (owner, name) = (self.offsets[i].owner(), &self.motors[i].stepper);
            match events.iter_mut().find(|e| e.owner == owner) {
                Some(e) => e.steppers.push(name.clone()),
                None => events.push(OffsetEvent {
                    owner: owner.to_string(),
                    steppers: vec![name.clone()],
                    change: change.clone(),
                }),
            }
        }
        for e in events {
            if self.offset_events.len() >= EVENTS_KEPT {
                self.offset_events.pop_front();
            }
            self.offset_events.push_back(e);
        }
    }

    /// Whether `by` may change motor `i`'s stage now.
    fn offset_allowed(&self, i: usize, by: &OffsetCaller<'_>) -> Result<(), String> {
        (by.allowed)()?;
        let slot = &self.offsets[i];
        if slot.installed().is_some() && slot.owner() != by.owner {
            return Err(format!(
                "the stage {} is installed there; a motor has one",
                slot.owner()
            ));
        }
        Ok(())
    }

    /// Motor `i`'s reference epoch, with every axis that lost its homing
    /// until now taken into account.
    fn epoch_now(&mut self, i: usize) -> u64 {
        self.note_unhomed();
        self.refs.epoch(i)
    }

    /// The segment budget of a motor with a stage on device `d`: the
    /// planner's for the path, and no more than the motor's even part of
    /// the device's link. With the queue-time guarantee off the planner has
    /// none; a stage is held to the budget of the default guarantee then.
    pub(crate) fn offset_budget(&self, d: usize) -> BucketParams {
        let tq = match self.opts.queue.min_queue_time {
            Duration::ZERO => crate::queue::QueueOptions::default().min_queue_time,
            t => t,
        };
        let depth = self.devs[d].info.caps.queue_depth;
        let mut p = BucketParams::for_depth(depth, tq.as_secs_f64()).unwrap_or(BucketParams {
            burst: 0.0,
            rate: 0.0,
            full: false,
        });
        let on = self.motors.iter().filter(|m| m.device == d).count().max(1);
        p.rate = p.rate.min(self.seg_rate_limits(d).1 / on as f64);
        p
    }

    /// Every motor's stepper name and stage state.
    pub(crate) fn offset_statuses(&self) -> Vec<(String, OffsetStatus)> {
        let of =
            |(i, m): (usize, &crate::machine::Motor)| (m.stepper.clone(), self.offset_status(i));
        self.motors.iter().enumerate().map(of).collect()
    }

    fn offset_status(&self, i: usize) -> OffsetStatus {
        let max_rate = self.offset_site(i).ok().map(|s| s.max_rate());
        self.offsets[i].status(self.offset_available(i), max_rate)
    }

    /// Segments/s the ripple of a stage on motor `i` may need: the share of
    /// the motor's sustained rate, and of the device's link what the other
    /// stages on it leave.
    fn offset_available(&self, i: usize) -> f64 {
        let d = self.motors[i].device;
        let others: f64 = (0..self.motors.len())
            .filter(|&j| j != i && self.motors[j].device == d)
            .map(|j| self.offsets[j].need())
            .sum();
        let link = SEGMENT_SHARE * self.seg_rate_limits(d).1 - others;
        (SEGMENT_SHARE * self.offset_budget(d).rate)
            .min(link)
            .max(0.0)
    }

    /// The most time the stages may take before a run's start. What they are
    /// evaluated for then is `horizon` ahead of the present, and the start
    /// itself is at least the lead away. At least [`START_ROOM`] with any
    /// stage, 0 without.
    pub(crate) fn offset_lead(&self, horizon: Duration) -> Duration {
        let motion = horizon.saturating_sub(self.opts.lead).as_secs_f64();
        let samples: f64 = (0..self.motors.len())
            .filter(|&i| self.offsets[i].applied().is_some())
            .map(|i| self.tick_rate(self.motors[i].device) * motion + WINDOW as f64)
            .sum();
        if samples > 0.0 {
            EVAL_MAX_RUN.mul_f64(samples).max(START_ROOM)
        } else {
            Duration::ZERO
        }
    }

    /// The state lets a stage be installed: Ready, or with the motors
    /// released for one that does not use the position, which goes on over
    /// an enable anyway. A measurement or a recording ends by itself, so it
    /// is no reason to give up.
    fn require_offset_state(
        &self,
        op: &'static str,
        uses_position: bool,
    ) -> Result<(), MachineError> {
        match self.state {
            State::Configured if !uses_position => Ok(()),
            State::Ready if self.measuring || self.recording => self
                .require_ready(op)
                .map_err(|e| MachineError::NotAtRest(e.to_string())),
            _ => self.require_ready(op),
        }
    }

    /// Motor `i`'s stepper name (refused when there is none).
    fn offset_name(&self, i: usize) -> Result<&str, MachineError> {
        self.motors
            .get(i)
            .map(|m| m.stepper.as_str())
            .ok_or_else(|| MachineError::Refused(format!("no motor {i}")))
    }

    /// Whether motor `i` can carry a stage, and what the checks need.
    fn offset_site(&self, i: usize) -> Result<Site, String> {
        if let Some(g) = self
            .cfg
            .motor_groups
            .iter()
            .find(|g| g.members().contains(&i))
        {
            return Err(format!(
                "it is a member of the motor group of {}: a joined group has one step stream, its \
                 members cannot take different offsets; add group=#false to {} to run its motors \
                 independently",
                g.label, g.label
            ));
        }
        let c = self.motor_map(i).c;
        if c[3] != 0.0 {
            return Err("the motor turns with the extruder (not supported)".into());
        }
        let d = self.motors[i].device;
        let period = f64::from(self.devs[d].info.caps.motion_tick_ticks.max(1))
            / self.devs[d].clock.rate.max(1.0);
        let cap = step_cap(self.step_limit(d));
        let capacity = STEP_MARGIN * cap / period;
        let (fastest, _) = self.cfg.motor_limits([c[0], c[1], c[2]], None);
        Ok(Site {
            period,
            tolerance: self
                .opts
                .queue
                .merge_tolerance
                .unwrap_or(self.cfg.devices[d].merge_tolerance),
            cap,
            max_chunk: self.opts.max_segment_ticks,
            capacity,
            v_max: capacity.min(fastest),
            pos: crate::trajectory::raw_f64(self.motors[i].raw),
        })
    }
}

/// What an install is called in a refusal.
const INSTALL: &str = "install a motor-offset stage";

impl Machine {
    /// Install `stage` as the `motor-offset` stage of machine motor `motor`
    /// (`crate::offset`) with its live controls (ranges and values); it
    /// replaces one installed before and ends a mute. It applies from the
    /// next queued move.
    ///
    /// Refused, with nothing changed: while anything moves or is queued
    /// (wait for the queue first; a job may be running), when the machine
    /// is not Ready (a stage that does not use the position is taken with
    /// the motors released too), for a motor of a motor group (also where
    /// its device does not use the group) or one that turns with the extruder, and
    /// when a check fails ([`crate::offset`]: usable bounds, exactly zero
    /// at rest, within `max_offset` and `max_rate` over the control ranges,
    /// a ripple the motor's queue and its device's link sustain).
    pub fn motor_offset_install(
        &self,
        motor: usize,
        stage: Arc<dyn MotorOffset>,
        controls: &[OffsetControl],
    ) -> Result<(), MachineError> {
        self.motor_offset_install_for(OffsetCaller::new(""), motor, None, stage, controls)
    }

    /// [`Self::motor_offset_install`] in the name of `by`'s owner, which the
    /// status and a violation's message give. Refused as well while another
    /// owner's stage is on the motor, and when `by` is not allowed any more
    /// once the checks are done.
    ///
    /// `epoch`: the motor's reference epoch
    /// ([`crate::MotorPosition::reference_epoch`]) from before the stage was
    /// made. Refused when it is another one now or once the checks are done:
    /// a stage made for the old reference would be applied to the new.
    /// `None`: the one at the start of this call. Not looked at for a stage
    /// that does not use the position.
    pub fn motor_offset_install_for(
        &self,
        by: OffsetCaller<'_>,
        motor: usize,
        epoch: Option<u64>,
        stage: Arc<dyn MotorOffset>,
        controls: &[OffsetControl],
    ) -> Result<(), MachineError> {
        self.motor_offset_may_install()?;
        let (name, site, available, now) = {
            let mut g = lock(&self.inner);
            let name = g.offset_name(motor)?.to_string();
            let site = g.offset_site(motor);
            let available = g.offset_available(motor);
            (name, site, available, g.epoch_now(motor))
        };
        let refuse = |e: String| {
            MachineError::Refused(format!("motor-offset stage on stepper `{name}`: {e}"))
        };
        let site = site.map_err(refuse)?;
        let epoch = epoch.unwrap_or(now);
        // Without the machine lock, as the checks: it is the stage's code.
        let bounds = declared(stage.as_ref()).map_err(refuse)?;
        lock(&self.inner).require_offset_state(INSTALL, bounds.uses_position())?;
        let same = |now: u64| match now == epoch || !bounds.uses_position() {
            true => Ok(()),
            false => Err(refuse(
                "the motor's position reference changed meanwhile (it was enabled, released or \
                 homed, or the machine faulted): make the stage again"
                    .into(),
            )),
        };
        same(now)?;
        // Without the machine lock: the checks run the stage's code many
        // thousand times, and heaters need the lock meanwhile.
        let need = check_stage(
            stage.as_ref(),
            &bounds,
            motor as u32,
            controls,
            &site,
            available,
            self.clock(),
        )
        .map_err(refuse)?;
        let mut g = lock(&self.inner);
        g.require_offset_state(INSTALL, bounds.uses_position())?;
        same(g.epoch_now(motor))?;
        // Another stage may have taken link rate meanwhile.
        let available = g.offset_available(motor);
        if need > available {
            return Err(refuse(format!(
                "the ripple needs {need:.0} segments/s, {available:.0} are available"
            )));
        }
        g.offset_allowed(motor, &by).map_err(refuse)?;
        self.at_rest(&g, INSTALL)?;
        let old = g.offsets[motor].install(Installed {
            owner: by.owner.to_string(),
            tag: by.tag.to_string(),
            stage,
            bounds,
            ranges: controls.to_vec(),
            need,
        });
        g.offset_event(&[motor], OffsetChange::On);
        // Its drop is the stage's own code: not while heaters wait.
        drop(g);
        drop(old);
        Ok(())
    }

    /// Whether an install has a chance now: the machine is up and nothing
    /// moves, is measured or recorded. For a caller to ask before it makes
    /// the stage; the install looks again.
    pub fn motor_offset_may_install(&self) -> Result<(), MachineError> {
        self.refuse_if_moving(INSTALL)
            .map_err(|e| MachineError::NotAtRest(e.to_string()))?;
        // What the stage uses is not known yet.
        lock(&self.inner).require_offset_state(INSTALL, false)
    }

    /// Motor `motor`'s [`crate::MotorPosition::reference_epoch`].
    pub fn motor_reference_epoch(&self, motor: usize) -> Result<u64, MachineError> {
        let mut g = lock(&self.inner);
        g.offset_name(motor)?;
        Ok(g.epoch_now(motor))
    }

    /// Remove motor `motor`'s stage. Refused while anything moves or is
    /// queued. Nothing installed: nothing to do, but that a clear in the
    /// owner's place is noted ([`OffsetGone::OnBehalf`]). On a faulted machine this
    /// waits for the queue to be dropped, which follows at once.
    pub fn motor_offset_clear(&self, motor: usize) -> Result<(), MachineError> {
        self.clear_offset(None, motor)
    }

    /// [`Self::motor_offset_clear`] of a stage of `by`'s owner, refused for
    /// another's and when `by` is not allowed any more.
    pub fn motor_offset_clear_for(
        &self,
        by: OffsetCaller<'_>,
        motor: usize,
    ) -> Result<(), MachineError> {
        self.clear_offset(Some(by), motor)
    }

    fn clear_offset(&self, by: Option<OffsetCaller<'_>>, motor: usize) -> Result<(), MachineError> {
        if matches!(self.state(), crate::State::Faulted(_)) {
            self.queue.wait_timeout(Duration::from_secs(1), |s| {
                (s.idle && s.pending.is_empty()).then_some(())
            });
        }
        let mut g = lock(&self.inner);
        let name = g.offset_name(motor)?.to_string();
        if let Some(by) = &by {
            g.offset_allowed(motor, by)
                .map_err(|e| MachineError::Refused(format!("stepper `{name}`: {e}")))?;
        }
        if g.offsets[motor].installed().is_none() {
            // The owner may be about to put it there: it is to know.
            if let Some(b) = by.filter(|b| b.on_behalf.is_some()) {
                g.offsets[motor].note_unwanted(b.owner);
            }
            return Ok(());
        }
        self.at_rest(&g, "clear a motor-offset stage")?;
        let who = by.and_then(|b| b.on_behalf).map(String::from);
        let gone = match who {
            Some(_) => OffsetGone::OnBehalf,
            None => OffsetGone::Owner,
        };
        g.offset_event(&[motor], OffsetChange::Off(who));
        let old = g.offsets[motor].clear(gone);
        // As in an install.
        drop(g);
        drop(old);
        Ok(())
    }

    /// Nothing moves and nothing is queued, under both locks; and a move
    /// another thread planned before now and has not queued yet is planned
    /// again (`shaping_gen`), with the reserve that holds after this.
    fn at_rest(&self, g: &Inner, op: &str) -> Result<(), MachineError> {
        let mut s = self.queue.lock();
        if g.engine.active() || !(s.idle && s.pending.is_empty()) {
            return Err(MachineError::NotAtRest(format!(
                "{op}: motion is queued or running; this runs only at rest: wait for the queue \
                 first (M400)"
            )));
        }
        s.shaping_gen += 1;
        Ok(())
    }

    /// Set the live controls of motor `motor`'s stage (all of them, in
    /// declaration order, each within its declared range), at any time:
    /// applied from the next move committed (one move sees one set), or from
    /// the next one queued ([`OffsetCaller::in_order`]).
    pub fn motor_offset_set_controls(
        &self,
        motor: usize,
        values: &[f64],
    ) -> Result<(), MachineError> {
        let values: Vec<_> = values.iter().copied().map(Some).collect();
        self.set_offset_controls(None, motor, &values)
    }

    /// [`Self::motor_offset_set_controls`] of a stage of `by`'s owner,
    /// refused for another's and when `by` is not allowed any more. A control
    /// without a value stays as it is, also when a change of it is still to
    /// come.
    pub fn motor_offset_set_controls_for(
        &self,
        by: OffsetCaller<'_>,
        motor: usize,
        values: &[Option<f64>],
    ) -> Result<(), MachineError> {
        self.set_offset_controls(Some(by), motor, values)
    }

    fn set_offset_controls(
        &self,
        by: Option<OffsetCaller<'_>>,
        motor: usize,
        values: &[Option<f64>],
    ) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        let name = g.offset_name(motor)?.to_string();
        let refuse = |e: String| MachineError::Refused(format!("stepper `{name}`: {e}"));
        if let Some(by) = &by {
            g.offset_allowed(motor, by).map_err(refuse)?;
        }
        let slot = &mut g.offsets[motor];
        let ranges = &slot
            .installed()
            .ok_or_else(|| refuse("no motor-offset stage is installed".into()))?
            .ranges;
        if values.len() != ranges.len() {
            return Err(refuse(format!(
                "{} control values for {} controls",
                values.len(),
                ranges.len()
            )));
        }
        for (j, (v, r)) in values.iter().zip(ranges).enumerate() {
            if let Some(v) = v
                && !(*v >= r.min && *v <= r.max)
            {
                return Err(refuse(format!(
                    "control {j} value {v} outside {}..{}",
                    r.min, r.max
                )));
            }
        }
        let number = slot.ask(values);
        if by.is_some_and(|b| b.in_order) {
            let mut s = self.queue.lock();
            if !(s.idle && s.pending.is_empty()) {
                let c = ControlsAt {
                    motor,
                    number,
                    values: values.to_vec(),
                };
                match s.pending.back_mut() {
                    Some(Item::Controls(all)) => all.push(c),
                    // Never waits for room: it is no motion.
                    _ => s.pending.push_back(Item::Controls(vec![c])),
                }
                s.kicked = true;
                drop(s);
                drop(g);
                self.queue.notify_all();
                return Ok(());
            }
        }
        slot.controls_due(number, values);
        Ok(())
    }

    /// The machine goes, and its stages with it: an event for those that were
    /// applied until now, with the reason `why`. Changes nothing else.
    /// Returns what the next machine is to be told
    /// ([`Self::motor_offsets_were`]). Once, as the last thing.
    pub fn motor_offsets_gone(&self, why: &str) -> OffsetsGone {
        let mut g = lock(&self.inner);
        let on: Vec<usize> = (0..g.offsets.len())
            .filter(|&i| g.offsets[i].applied().is_some())
            .collect();
        g.offset_event(&on, OffsetChange::Off(Some(why.into())));
        let Inner {
            offsets, motors, ..
        } = &mut *g;
        let of = |(o, m): (&mut OffsetSlot, &crate::machine::Motor)| {
            o.note_gone(OffsetGone::Machine);
            (m.stepper.clone(), std::mem::take(&mut o.gone))
        };
        offsets.iter_mut().zip(motors.iter()).map(of).collect()
    }

    /// What became of the stages of the machine before this one, for
    /// [`OffsetStatus::gone`]. Before anything is installed.
    pub fn motor_offsets_were(&self, gone: OffsetsGone) {
        let mut g = lock(&self.inner);
        for (stepper, gone) in gone {
            if let Some(i) = g.motors.iter().position(|m| m.stepper == stepper) {
                g.offsets[i].gone = gone;
            }
        }
    }

    /// What happened to installed stages since the last call, oldest first
    /// (the last 64), without waiting for the machine lock: `None` when it
    /// is held (the events stay for the next call).
    pub fn try_take_offset_events(&self) -> Option<Vec<OffsetEvent>> {
        Some(self.inner.try_lock()?.offset_events.drain(..).collect())
    }

    /// [`Self::motor_offset_status`] of every motor, with its stepper's name,
    /// in machine order.
    pub fn motor_offsets(&self) -> Vec<(String, OffsetStatus)> {
        lock(&self.inner).offset_statuses()
    }

    /// The state of motor `motor`'s `motor-offset` stage, and the segment
    /// rate one may use there.
    pub fn motor_offset_status(&self, motor: usize) -> Result<OffsetStatus, MachineError> {
        let g = lock(&self.inner);
        g.offset_name(motor)?;
        Ok(g.offset_status(motor))
    }

    /// Record what motor `motor`'s stage is given and returns, keeping at
    /// most `capacity` samples until taken
    /// ([`Machine::motor_offset_take_trace`]); further samples are dropped
    /// and counted, the motion thread never waits. `None` stops recording
    /// and discards what was kept.
    pub fn motor_offset_trace(
        &self,
        motor: usize,
        capacity: Option<usize>,
    ) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        g.offset_name(motor)?;
        g.offsets[motor].trace = capacity.map(|cap| Trace {
            cap: cap.clamp(1, TRACE_MAX),
            buf: std::collections::VecDeque::new(),
        });
        Ok(())
    }

    /// The trace samples recorded for motor `motor` since the last call,
    /// oldest first.
    pub fn motor_offset_take_trace(&self, motor: usize) -> Result<Vec<TraceSample>, MachineError> {
        let mut g = lock(&self.inner);
        g.offset_name(motor)?;
        Ok(g.offsets[motor]
            .trace
            .as_mut()
            .map(|t| t.buf.drain(..).collect())
            .unwrap_or_default())
    }
}

#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::offset::OffsetBounds;
    use kiseki_config::{Axis, LoadOptions, PrinterConfig};

    struct Zero;
    impl MotorOffset for Zero {
        fn bounds(&self) -> OffsetBounds {
            OffsetBounds::new(1.0, 1000.0, &[])
        }
        fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
            out.fill(0.0);
        }
    }

    fn ender() -> (crate::sim::SimPrinter, Machine) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cfg = PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions::default(),
        )
        .unwrap();
        let cfg = crate::sim::with_model_calibration(cfg);
        let so = crate::sim::SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([100.0, 100.0, 10.0]),
            ..Default::default()
        };
        let (sim, links) = crate::sim::SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg, links, Default::default()).unwrap();
        m.enable().unwrap();
        (sim, m)
    }

    /// An item planned before an install or a clear and queued after it is
    /// sent back to be planned again, not queued with the old reserve.
    #[test]
    fn a_change_replans_a_planned_move() {
        let (_sim, m) = ender();
        let planned = || {
            let s = m.queue.lock();
            (s.fault_gen, s.shaping_gen)
        };
        let queue = |(g0, sg): (u64, u64)| {
            let dwell = Item::Action(std::time::Duration::from_millis(10), Box::new(|_| Ok(())));
            m.push(dwell, g0, Some(sg)).unwrap()
        };
        let before = planned();
        m.motor_offset_install(0, Arc::new(Zero), &[]).unwrap();
        assert!(!queue(before), "queued with the reserve of no stage");
        let before = planned();
        m.motor_offset_clear(0).unwrap();
        assert!(!queue(before));
        assert!(queue(planned()));
        m.wait_idle().unwrap();
    }

    /// An axis that is only marked as not homed has lost its reference as
    /// well, with a stage on its motor and without.
    #[test]
    fn an_axis_that_is_not_homed_any_more_has_another_reference() {
        let (_sim, m) = ender();
        let unhome = || lock(&m.inner).homed[0] = false;
        let install = |r: u64| {
            let by = OffsetCaller::new("p/s");
            m.motor_offset_install_for(by, 0, Some(r), Arc::new(Zero), &[])
        };
        m.home(&[Axis::X, Axis::Y]).unwrap();
        let (x, y) = (
            m.motor_reference_epoch(0).unwrap(),
            m.motor_reference_epoch(1).unwrap(),
        );
        unhome();
        let e = install(x).unwrap_err().to_string();
        assert!(e.contains("position reference changed"), "{e}");
        assert_eq!(m.motor_reference_epoch(1).unwrap(), y);
        // Homed again, with a stage: muted when the next run starts.
        m.home(&[Axis::X]).unwrap();
        install(m.motor_reference_epoch(0).unwrap()).unwrap();
        unhome();
        m.queue_move([None, Some(50.0), None], None, 50.0).unwrap();
        m.wait_idle().unwrap();
        let st = m.motor_offset_status(0).unwrap();
        assert_eq!(st.muted.as_deref(), Some("home"));
    }
}
