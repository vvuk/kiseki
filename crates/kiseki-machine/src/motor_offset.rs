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
    EVAL_MAX_RUN, Installed, MotorOffset, OffsetControl, OffsetStatus, SEGMENT_SHARE, Site,
    TRACE_MAX, Trace, TraceSample, WINDOW, check_stage,
};
use crate::seg_budget::BucketParams;
use crate::{Machine, MachineError};
use kiseki_config::Axis;
use std::sync::Arc;
use std::time::Duration;

/// Least time the stages have before a run's start: on a slow link the
/// start's own requests need all of the usual lead, and a short interruption
/// inside a stage must not stop the print there either.
const START_ROOM: Duration = Duration::from_millis(70);

impl Inner {
    /// A position-reference change (`why`): the stages of the motors that
    /// move `axis` (`None`: of every motor) are not applied until they are
    /// installed again.
    pub(crate) fn mute_offsets(&mut self, axis: Option<Axis>, why: &str) {
        for i in 0..self.offsets.len() {
            if axis.is_none_or(|a| self.motor_map(i).c[a.index()] != 0.0) {
                self.offsets[i].mute(why);
            }
        }
    }

    /// Mute the stages of motors an axis of which was homed when the stage
    /// was installed and is not any more.
    pub(crate) fn mute_unhomed(&mut self) {
        for i in 0..self.offsets.len() {
            let c = self.motor_map(i).c;
            let homed = self.homed;
            if self.offsets[i]
                .installed()
                .is_some_and(|x| (0..3).any(|a| x.homed[a] && c[a] != 0.0 && !homed[a]))
            {
                self.offsets[i].mute("home");
            }
        }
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
        let fastest: f64 = Axis::ALL
            .iter()
            .map(|a| {
                let v = self.cfg.axis(*a).max_velocity;
                c[a.index()].abs() * v.min(self.cfg.kinematics.max_velocity)
            })
            .sum();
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

impl Machine {
    /// Install `stage` as the `motor-offset` stage of machine motor `motor`
    /// (`crate::offset`) with its live controls (ranges and values); it
    /// replaces one installed before and ends a mute. It applies from the
    /// next queued move.
    ///
    /// Refused, with nothing changed: while anything moves or is queued
    /// (wait for the queue first; a job may be running), when the machine
    /// is not Ready, for a motor of a motor group (also where its device
    /// does not use the group) or one that turns with the extruder, and
    /// when a check fails ([`crate::offset`]: usable bounds, exactly zero
    /// at rest, within `max_offset` and `max_rate` over the control ranges,
    /// a ripple the motor's queue and its device's link sustain).
    pub fn motor_offset_install(
        &self,
        motor: usize,
        stage: Arc<dyn MotorOffset>,
        controls: &[OffsetControl],
    ) -> Result<(), MachineError> {
        const OP: &str = "install a motor-offset stage";
        self.refuse_if_moving(OP)?;
        let (name, site, available) = {
            let g = lock(&self.inner);
            g.require_ready(OP)?;
            let name = g.offset_name(motor)?.to_string();
            let site = g.offset_site(motor);
            (name, site, g.offset_available(motor))
        };
        let refuse = |e: String| {
            MachineError::Refused(format!("motor-offset stage on stepper `{name}`: {e}"))
        };
        let site = site.map_err(refuse)?;
        // Without the machine lock: the checks run the stage's code many
        // thousand times, and heaters need the lock meanwhile.
        let (bounds, need) = check_stage(
            stage.as_ref(),
            motor as u32,
            controls,
            &site,
            available,
            self.clock(),
        )
        .map_err(refuse)?;
        let mut g = lock(&self.inner);
        g.require_ready(OP)?;
        // Another stage may have taken link rate meanwhile.
        let available = g.offset_available(motor);
        if need > available {
            return Err(refuse(format!(
                "the ripple needs {need:.0} segments/s, {available:.0} are available"
            )));
        }
        let homed = g.homed;
        self.at_rest(&g, OP)?;
        g.offsets[motor].install(Installed {
            stage,
            bounds,
            ranges: controls.to_vec(),
            need,
            homed,
        });
        Ok(())
    }

    /// Remove motor `motor`'s stage. Refused while anything moves or is
    /// queued. Nothing installed: nothing to do. On a faulted machine this
    /// waits for the queue to be dropped, which follows at once.
    pub fn motor_offset_clear(&self, motor: usize) -> Result<(), MachineError> {
        if matches!(self.state(), crate::State::Faulted(_)) {
            self.queue.wait_timeout(Duration::from_secs(1), |s| {
                (s.idle && s.pending.is_empty()).then_some(())
            });
        }
        let mut g = lock(&self.inner);
        g.offset_name(motor)?;
        self.at_rest(&g, "clear a motor-offset stage")?;
        g.offsets[motor].clear();
        Ok(())
    }

    /// Nothing moves and nothing is queued, under both locks; and a move
    /// another thread planned before now and has not queued yet is planned
    /// again (`shaping_gen`), with the reserve that holds after this.
    fn at_rest(&self, g: &Inner, op: &str) -> Result<(), MachineError> {
        let mut s = self.queue.lock();
        if g.engine.active() || !(s.idle && s.pending.is_empty()) {
            return Err(MachineError::Refused(format!(
                "{op}: motion is queued or running; this runs only at rest: wait for the queue \
                 first (M400)"
            )));
        }
        s.shaping_gen += 1;
        Ok(())
    }

    /// Set the live controls of motor `motor`'s stage (all of them, in
    /// declaration order, each within its declared range), at any time:
    /// applied from the next move committed (one move sees one set).
    pub fn motor_offset_set_controls(
        &self,
        motor: usize,
        values: &[f64],
    ) -> Result<(), MachineError> {
        let mut g = lock(&self.inner);
        let name = g.offset_name(motor)?.to_string();
        let slot = &mut g.offsets[motor];
        let refuse = |e: String| MachineError::Refused(format!("stepper `{name}`: {e}"));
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
            if !(*v >= r.min && *v <= r.max) {
                return Err(refuse(format!(
                    "control {j} value {v} outside {}..{}",
                    r.min, r.max
                )));
            }
        }
        slot.controls = values.to_vec();
        Ok(())
    }

    /// The state of motor `motor`'s `motor-offset` stage, and the segment
    /// rate one may use there.
    pub fn motor_offset_status(&self, motor: usize) -> Result<OffsetStatus, MachineError> {
        let g = lock(&self.inner);
        g.offset_name(motor)?;
        Ok(g.offsets[motor].status(g.offset_available(motor)))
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
    use crate::queue::Item;
    use kiseki_config::{LoadOptions, PrinterConfig};

    struct Zero;
    impl MotorOffset for Zero {
        fn bounds(&self) -> OffsetBounds {
            OffsetBounds::new(1.0, 1000.0, &[])
        }
        fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
            out.fill(0.0);
        }
    }

    /// An item planned before an install or a clear and queued after it is
    /// sent back to be planned again, not queued with the old reserve.
    #[test]
    fn a_change_replans_a_planned_move() {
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
        let (_sim, links) = crate::sim::SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg, links, Default::default()).unwrap();
        m.enable().unwrap();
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
}
