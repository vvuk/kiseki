// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `motor-offset` motion stages: a per-motor position offset added to the
//! shaped trajectory of the print path, fitted into segments by the host
//! (`docs/proposals/plugin-interface-proposal.md` 5.2 and 5.3;
//! `docs/host-architecture.md`, "Motor-offset stages").
//!
//! ```text
//! lookahead -> shaping (IS, PA) -> [motor-offset] -> greedy cubic fit -> WireSegment
//! ```
//!
//! A stage is a [`MotorOffset`]: an immutable, pure function of a motor's
//! commanded position and velocity (and a few live control values) giving
//! an offset in microsteps. What the offset is for is the stage's
//! business. The host owns the rest: where the stage applies (the print
//! path only), when it changes (at rest with an empty queue only), the
//! step rate kept free for it, the fit, how much of the motor's segment
//! budget it gets, and what happens when a stage breaks its promise.
//!
//! # Units and signs
//!
//! * `pos`: the motor's commanded (shaped) position in microsteps, in the
//!   device's units: whole microstep `n` is `[n, n + 1)`, its middle
//!   `n + 1/2` ([`crate::trajectory::MotorMap`]). It is the position the
//!   motor would have without the stage, not the corrected one.
//! * `vel`: the motor's commanded velocity, microsteps per second of print
//!   time (the derivative of `pos`), signed like `pos`.
//!   A stage that declares that it does not use it
//!   ([`MotorOffset::uses_position`]) is always given 0 ([`call`]).
//! * `out`: the offset in microsteps, **added** to `pos`.
//! * `motor`: the machine motor index (the order of `stepper` nodes in the
//!   printer config).
//! * `controls`: the live control values, in declaration order
//!   ([`OffsetControl`]), always within the declared ranges.
//!
//! # The applied offset
//!
//! The offset on the wire follows the stage's output at
//! [`OffsetBounds::max_rate`] at most ([`OffsetGen::fill`]). The planner
//! keeps that rate free, so nothing a stage returns can take a motor past
//! its step limit: an output that jumps (a term in the velocity, at a
//! corner) is reached a little later. The same rule takes the offset to
//! zero after a violation, at a stop, and before the end of a run.
//!
//! # Held back
//!
//! The planner budgets the path alone and slows no move for a stage. The
//! generator counts the segments it really makes against the motor's
//! budget ([`Bucket`]); when that runs low the offset is led to zero, and
//! back once the budget has recovered. The print goes on uncorrected
//! meanwhile. It is counted ([`OffsetStatus::held_back`]) and marked in the
//! trace, and is no violation.

use crate::seg_budget::BucketParams;
use crate::trajectory::{FitLimits, Fitter};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// What a stage is made of, as its author sees it.
pub use kiseki_stage::{Band, MAX_BANDS, MAX_CONTROLS, MotorOffset, OffsetBounds};

/// The share of a motor's sustained segment rate, and of its device's
/// link rate, a stage's ripple may take; more is refused at install.
/// PROPOSED.
pub const SEGMENT_SHARE: f64 = 0.75;

/// The share of a motor's step rate [`OffsetBounds::max_rate`] may take.
pub const RATE_SHARE: f64 = 0.5;

/// Longest time `max_offset` may take to go to zero at `max_rate`, s: what
/// a run's end may have to wait ([`crate::trajectory::DeviceGen`]).
pub const SETTLE_MAX_S: f64 = 0.1;

/// Fewest motion ticks per ripple at a band's top speed.
pub const MIN_TICKS_PER_RIPPLE: f64 = 4.0;

/// Most trace samples a recorder keeps: 26 s at 10 kHz, 15 MB.
pub const TRACE_MAX: usize = 1 << 18;

/// Most time a call to [`MotorOffset::eval`] may take per sample, measured
/// at install on the host that runs it. PROPOSED.
pub const EVAL_MAX: Duration = Duration::from_micros(1);

/// Most time per sample the stages may take on average while printing: a
/// guard for the processor, ten times what an install allows, not a promise
/// kept to the microsecond ([`EvalTime`]).
pub(crate) const EVAL_MAX_RUN: Duration = Duration::from_micros(10);

/// A speed at which a stage is too slow is timed again at least so many
/// times and for at least so long. Beyond the last, a second try at that speed
/// is enough ([`check_time`]).
const TIMING_TRIES: u32 = 5;
const TIMING_SPAN: Duration = Duration::from_millis(200);
const TIMING_MAX: Duration = Duration::from_secs(2);

/// Most samples [`check_output`] gives the stage at speed, over all control
/// sets, and most the trial fits of [`check_stage`] do: at [`EVAL_MAX`] an
/// install takes about 2 s.
const OUTPUT_SAMPLES: usize = 1_000_000;
const TRIAL_SAMPLES: usize = 500_000;

/// Samples evaluated in one call to the stage. The budget is looked at
/// once per call, so this is also how far a stage can overdraw it: at a
/// segment per sample, half of what a full-depth queue holds.
pub(crate) const WINDOW: u64 = 64;

/// A stage is held back when its motor's bucket falls below the first
/// share of the burst, until it is above the second.
const HOLD_BELOW: f64 = 0.35;
const HOLD_UNTIL: f64 = 0.95;

/// Speeds tried per band at install.
const BAND_SPEEDS: usize = 6;

/// A live control of a stage: its range and its value at install.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetControl {
    /// Smallest value.
    pub min: f64,
    /// Largest value.
    pub max: f64,
    /// Value at install.
    pub value: f64,
}

/// One sample the stage was given and what became of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TraceSample {
    /// The instant the device runs the sample (print time on the host
    /// clock).
    pub at: std::time::Instant,
    /// Commanded position, microsteps (a stage that does not use the
    /// position was given 0 in its place).
    pub pos: f64,
    /// Commanded velocity, microsteps/s.
    pub vel: f64,
    /// What the stage returned, microsteps.
    pub offset: f64,
    /// The offset applied, microsteps (it follows `offset` at `max_rate`).
    pub applied: f64,
    /// The host held the stage back here: `applied` goes to zero instead of
    /// following `offset`.
    pub held_back: bool,
}

/// The state of a motor's stage ([`crate::Machine::motor_offset_status`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OffsetStatus {
    /// An instance is installed (applied unless muted).
    pub installed: bool,
    /// Whose it is ([`crate::Machine::motor_offset_install_for`]); empty:
    /// nobody's in particular.
    pub owner: String,
    /// [`OffsetCaller::tag`] of the install; empty: none, or no stage.
    pub tag: String,
    /// The owners whose stage was on the motor and is not any more, with who
    /// took it off; also from machines before this one
    /// ([`crate::Machine::motor_offsets_were`]). An install removes its
    /// owner's.
    pub gone: Vec<(String, OffsetGone)>,
    /// It uses the motor's position, so a change of the position reference
    /// mutes it ([`MotorOffset::uses_position`]); `false` without a stage.
    pub uses_position: bool,
    /// Why the installed instance is not applied (a position-reference
    /// change: "enable", "disable", "home", "fault", "driver setup"; or
    /// "violation"); `None`: applied.
    pub muted: Option<String>,
    /// The control values asked for last. They are in force from the move
    /// that the call said.
    pub controls: Vec<f64>,
    /// Segments/s a stage on this motor may need at most, now (what an
    /// install compares with).
    pub available: f64,
    /// The largest [`OffsetBounds::max_rate`] an install accepts on this
    /// motor, microsteps/s; `None`: the motor takes no stage.
    pub max_rate: Option<f64>,
    /// Samples evaluated since install.
    pub evaluations: u64,
    /// Samples since install at which the applied offset was behind the
    /// stage's output because of `max_rate`.
    pub rate_limited: u64,
    /// Samples since install at which the offset was led to zero because
    /// the path left the motor's queue no room for it. Compare with
    /// `evaluations`: the share of the motion that is not corrected.
    pub held_back: u64,
    /// Times since install the offset was switched off for that.
    pub switched: u64,
    /// Segments sent since install in runs with the stage applied.
    pub segments: u64,
    /// Segments the same motion would have taken without the stage.
    pub base_segments: u64,
    /// Violations of this owner's stages on the motor since the machine
    /// started; another owner's install starts at 0.
    pub violations: u64,
    /// The last violation's message.
    pub last_violation: Option<String>,
    /// Trace samples dropped because the recorder was full.
    pub trace_dropped: u64,
}

/// Who took a stage off a motor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffsetGone {
    /// Its owner.
    Owner,
    /// Somebody in the owner's place ([`OffsetCaller::on_behalf`]), also when
    /// the stage was not there at that moment.
    OnBehalf,
    /// Nobody: it went with its machine.
    Machine,
}

/// [`OffsetStatus::gone`] by stepper, to carry over to the next machine.
pub type OffsetsGone = Vec<(String, Vec<(String, OffsetGone)>)>;

/// Who asks for a change of a motor's stage.
#[derive(Clone, Copy)]
pub struct OffsetCaller<'a> {
    /// See [`OffsetStatus::owner`].
    pub owner: &'a str,
    /// Who asks in the owner's place: the reason that
    /// [`OffsetChange::Off`] gives.
    pub on_behalf: Option<&'a str>,
    /// What an install puts there, in the owner's words, for the status.
    pub tag: &'a str,
    /// For a change of controls: it holds from the first move queued after
    /// the call. Else from the next move committed, before those that are
    /// queued already.
    pub in_order: bool,
    /// Asked under the machine lock right before the change; an error
    /// refuses it. The checks of an install, and the wait for the lock, take
    /// long enough for a caller to be replaced by its successor.
    pub allowed: &'a dyn Fn() -> Result<(), String>,
}

impl<'a> OffsetCaller<'a> {
    /// One that is always allowed.
    pub fn new(owner: &'a str) -> Self {
        Self {
            owner,
            on_behalf: None,
            tag: "",
            in_order: false,
            allowed: &|| Ok(()),
        }
    }
}

/// What happened to installed stages ([`crate::Machine::try_take_offset_events`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetEvent {
    /// Whose stage it is.
    pub owner: String,
    /// The steppers, in config order.
    pub steppers: Vec<String>,
    /// What happened.
    pub change: OffsetChange,
}

/// See [`OffsetEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OffsetChange {
    /// Installed: it is applied from now on.
    On,
    /// Taken off; the reason, unless its owner did it.
    Off(Option<String>),
    /// Applied until now, not any more: the reason, as in
    /// [`OffsetStatus::muted`].
    Muted(String),
    /// The same after a violation: what it did.
    Violation(String),
}

/// An installed instance.
#[derive(Clone)]
pub(crate) struct Installed {
    /// See [`OffsetStatus::owner`].
    pub owner: String,
    pub tag: String,
    pub stage: Arc<dyn MotorOffset>,
    pub bounds: OffsetBounds,
    pub ranges: Vec<OffsetControl>,
    /// Segments/s its ripple needs at most.
    pub need: f64,
}

/// The bounded trace recorder of a motor.
#[derive(Debug, Clone, Default)]
pub(crate) struct Trace {
    pub cap: usize,
    pub buf: VecDeque<TraceSample>,
}

/// Per machine motor: the stage, its controls and its counters (in the
/// machine's `Inner`).
#[derive(Clone, Default)]
pub(crate) struct OffsetSlot {
    inst: Option<Installed>,
    muted: Option<String>,
    /// In force for the next move committed.
    pub controls: Vec<f64>,
    /// Asked for last, and how many times one asked.
    asked: Vec<f64>,
    asks: u64,
    /// For each control the number of the ask whose value is in force.
    in_force: Vec<u64>,
    evaluations: u64,
    rate_limited: u64,
    held_back: u64,
    switched: u64,
    segments: u64,
    base_segments: u64,
    violations: u64,
    last_violation: Option<String>,
    /// Whose violations those are.
    counted: String,
    /// See [`OffsetStatus::gone`].
    pub gone: Vec<(String, OffsetGone)>,
    pub trace: Option<Trace>,
    trace_dropped: u64,
}

impl OffsetSlot {
    /// Put `inst` in force. The caller made sure that nothing moves and
    /// nothing is queued. Returns the one before: its drop is the stage's
    /// own code and may take long, so not under the machine lock.
    #[must_use]
    pub fn install(&mut self, inst: Installed) -> Option<Installed> {
        let values: Vec<f64> = inst.ranges.iter().map(|c| c.value).collect();
        self.set_controls(values);
        if self.counted != inst.owner {
            self.counted.clone_from(&inst.owner);
            self.violations = 0;
            self.last_violation = None;
        }
        self.gone.retain(|g| g.0 != inst.owner);
        let old = self.inst.replace(inst);
        self.muted = None;
        self.evaluations = 0;
        self.rate_limited = 0;
        self.held_back = 0;
        self.switched = 0;
        self.segments = 0;
        self.base_segments = 0;
        old
    }

    /// Remove the instance (same condition as [`Self::install`]) and
    /// return it. `by`: see [`OffsetStatus::gone`].
    #[must_use]
    pub fn clear(&mut self, by: OffsetGone) -> Option<Installed> {
        self.note_gone(by);
        self.muted = None;
        self.set_controls(Vec::new());
        self.inst.take()
    }

    /// Other controls altogether, in force from here on.
    fn set_controls(&mut self, values: Vec<f64>) {
        self.in_force = vec![self.asks; values.len()];
        self.controls.clone_from(&values);
        self.asked = values;
    }

    /// Somebody wants the values given for some of the controls; the number
    /// says which ask it was.
    pub fn ask(&mut self, values: &[Option<f64>]) -> u64 {
        for (a, v) in self.asked.iter_mut().zip(values) {
            *a = v.unwrap_or(*a);
        }
        self.asks += 1;
        self.asks
    }

    /// The values of ask `number` are due: one is ignored when a later ask for
    /// the same control was in force before.
    pub fn controls_due(&mut self, number: u64, values: &[Option<f64>]) {
        let slots = self.controls.iter_mut().zip(&mut self.in_force);
        for ((now, last), v) in slots.zip(values) {
            if let Some(v) = v.filter(|_| number > *last) {
                (*now, *last) = (v, number);
            }
        }
    }

    /// Every ask is in force from here on.
    pub fn settle_controls(&mut self) {
        self.in_force.fill(self.asks);
        self.controls.clone_from(&self.asked);
    }

    /// The instance, if any, is about to go.
    pub fn note_gone(&mut self, by: OffsetGone) {
        if let Some(i) = &self.inst {
            // An install has removed what was there of this owner.
            self.gone.push((i.owner.clone(), by));
        }
    }

    /// Somebody in `owner`'s place does not want its stage here, and it is not
    /// here now.
    pub fn note_unwanted(&mut self, owner: &str) {
        self.gone.retain(|g| g.0 != owner);
        self.gone.push((owner.to_string(), OffsetGone::OnBehalf));
    }

    pub fn installed(&self) -> Option<&Installed> {
        self.inst.as_ref()
    }

    /// See [`OffsetStatus::owner`].
    pub fn owner(&self) -> &str {
        self.inst.as_ref().map_or("", |i| &i.owner)
    }

    /// See [`OffsetStatus::last_violation`].
    pub fn last_violation(&self) -> &str {
        self.last_violation.as_deref().unwrap_or_default()
    }

    /// The instance to plan for and to apply (`None`: none, or muted).
    pub fn applied(&self) -> Option<&Installed> {
        self.inst.as_ref().filter(|_| self.muted.is_none())
    }

    /// Microsteps/s the planner keeps free.
    pub fn rate_reserve(&self) -> f64 {
        self.applied().map_or(0.0, |i| i.bounds.max_rate)
    }

    /// Segments/s its ripple may take.
    pub fn need(&self) -> f64 {
        self.applied().map_or(0.0, |i| i.need)
    }

    /// [`Self::mute`] for a change of the motor's position reference, which
    /// a stage that does not use the position does not notice.
    pub fn mute_reference(&mut self, why: &str) -> bool {
        let uses = |i: &Installed| i.bounds.uses_position();
        self.inst.as_ref().is_some_and(uses) && self.mute(why)
    }

    /// Not applied from the next run on, until installed again. The first
    /// reason since the install is kept. Whether it was applied until now.
    pub fn mute(&mut self, why: &str) -> bool {
        let was = self.applied().is_some();
        if was {
            self.muted = Some(why.to_string());
        }
        was
    }

    /// Before the stage is evaluated: the trace room.
    pub fn prepare(&self, og: &mut OffsetGen) {
        og.trace = self.trace.as_ref().map(|t| {
            let mut buf = og.trace.take().map(|x| x.1).unwrap_or_default();
            buf.clear();
            (t.cap.saturating_sub(t.buf.len()), buf)
        });
    }

    /// After the stage was evaluated: counters and trace; a violation mutes
    /// the stage and is returned as the queue's stop message.
    pub fn harvest(
        &mut self,
        og: &mut OffsetGen,
        epoch: std::time::Instant,
        stepper: &str,
    ) -> Option<String> {
        self.evaluations += std::mem::take(&mut og.evaluations);
        self.rate_limited += std::mem::take(&mut og.rate_limited);
        self.held_back += std::mem::take(&mut og.held_back);
        self.switched += std::mem::take(&mut og.switched);
        self.segments += std::mem::take(&mut og.segments);
        self.trace_dropped += std::mem::take(&mut og.trace_dropped);
        if let (Some(t), Some((_, buf))) = (self.trace.as_mut(), og.trace.as_mut()) {
            // `prepare` gave no more room than there is.
            t.buf.extend(buf.drain(..).map(|s| TraceSample {
                at: crate::queue::at_pt(epoch, s.pt),
                pos: s.pos,
                vel: s.vel,
                offset: s.offset,
                applied: s.applied,
                held_back: s.held_back,
            }));
        }
        let why = og.violation.take()?;
        self.violations += 1;
        self.last_violation = Some(why.clone());
        let _ = self.mute("violation");
        let owner = match self.owner() {
            "" => String::new(),
            o => format!("{o} "),
        };
        Some(format!(
            "motor-offset stage {owner}of stepper `{stepper}`: {why}; the stage is off until it \
             is installed again"
        ))
    }

    /// Count `n` segments the motion of a staged motor takes by itself.
    pub fn count_base(&mut self, n: u64) {
        self.base_segments += n;
    }

    /// The status, `available` and `max_rate` as the machine computed them.
    pub fn status(&self, available: f64, max_rate: Option<f64>) -> OffsetStatus {
        OffsetStatus {
            installed: self.inst.is_some(),
            owner: self.owner().to_string(),
            gone: self.gone.clone(),
            tag: self.inst.as_ref().map_or("", |i| &i.tag).to_string(),
            uses_position: self.inst.as_ref().is_some_and(|i| i.bounds.uses_position()),
            muted: self.muted.clone(),
            controls: self.asked.clone(),
            available,
            max_rate,
            evaluations: self.evaluations,
            rate_limited: self.rate_limited,
            held_back: self.held_back,
            switched: self.switched,
            segments: self.segments,
            base_segments: self.base_segments,
            violations: self.violations,
            last_violation: self.last_violation.clone(),
            trace_dropped: self.trace_dropped,
        }
    }
}

/// What the install checks need to know of the motor.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Site {
    /// Seconds per motion tick.
    pub period: f64,
    /// Merge tolerance, microsteps.
    pub tolerance: f64,
    /// Step limit, microsteps per motion tick.
    pub cap: f64,
    /// Longest segment, samples.
    pub max_chunk: u32,
    /// The motor's step rate the planner allows, microsteps/s.
    pub capacity: f64,
    /// The fastest the config lets the motor run, microsteps/s.
    pub v_max: f64,
    /// Where the motor stands, microsteps.
    pub pos: f64,
}

impl Site {
    /// The largest `max_rate` a stage may declare here, microsteps/s.
    pub fn max_rate(&self) -> f64 {
        RATE_SHARE * self.capacity
    }
}

/// Every control set the checks run: the given values, and the corners of
/// the control box (with more than four controls: all at their minimum,
/// all at their maximum, and each alone at its extremes).
fn control_sets(controls: &[OffsetControl]) -> Vec<Vec<f64>> {
    let n = controls.len();
    let values: Vec<f64> = controls.iter().map(|c| c.value).collect();
    let mut sets = vec![values.clone()];
    if n == 0 {
        return sets;
    }
    if n <= 4 {
        for mask in 0..(1usize << n) {
            let corner = |(i, c): (usize, &OffsetControl)| {
                if mask >> i & 1 == 1 { c.max } else { c.min }
            };
            sets.push(controls.iter().enumerate().map(corner).collect());
        }
    } else {
        sets.push(controls.iter().map(|c| c.min).collect());
        sets.push(controls.iter().map(|c| c.max).collect());
        for (i, c) in controls.iter().enumerate() {
            for x in [c.min, c.max] {
                let mut v = values.clone();
                v[i] = x;
                sets.push(v);
            }
        }
    }
    sets
}

/// The declared numbers are usable.
fn check_bounds(b: &OffsetBounds, controls: &[OffsetControl], site: &Site) -> Result<(), String> {
    if b.flags & !kiseki_stage::abi::NO_POSITION != 0 {
        return Err(format!(
            "it asks for something this Kiseki does not have (flags {:#x}): a newer Kiseki is needed",
            b.flags
        ));
    }
    if !(b.max_offset.is_finite() && b.max_offset >= 0.0) {
        return Err(format!(
            "max_offset {} is not a finite value >= 0",
            b.max_offset
        ));
    }
    if !(b.max_rate.is_finite() && b.max_rate > 0.0) {
        return Err(format!("max_rate {} is not a finite value > 0", b.max_rate));
    }
    if b.max_rate > site.max_rate() {
        return Err(format!(
            "max_rate {:.0} microsteps/s is more than {:.0} % of the motor's step rate {:.0}",
            b.max_rate,
            RATE_SHARE * 100.0,
            site.capacity
        ));
    }
    if b.max_offset > b.max_rate * SETTLE_MAX_S {
        return Err(format!(
            "max_offset {} takes {:.2} s to go to zero at max_rate {}, more than {SETTLE_MAX_S} s",
            b.max_offset,
            b.max_offset / b.max_rate,
            b.max_rate
        ));
    }
    if b.n_bands as usize > MAX_BANDS {
        return Err(format!("{} speed bands, at most {MAX_BANDS}", b.n_bands));
    }
    let mut below = 0.0;
    for (i, band) in b.bands().iter().enumerate() {
        if !(band.max_speed.is_finite() && band.max_speed > below) {
            return Err(format!(
                "band {i}: max_speed {} is not above {below}, the top of the band before",
                band.max_speed
            ));
        }
        if !(band.ripple.is_finite() && band.ripple > 0.0) {
            return Err(format!(
                "band {i}: ripple {} is not a finite value > 0",
                band.ripple
            ));
        }
        let top = band.max_speed.min(site.v_max);
        if below < site.v_max && band.ripple < MIN_TICKS_PER_RIPPLE * top * site.period {
            return Err(format!(
                "band {i}: a ripple of {} microsteps at {top:.0} microsteps/s is shorter than \
                 {MIN_TICKS_PER_RIPPLE:.0} motion ticks",
                band.ripple
            ));
        }
        below = band.max_speed;
    }
    if controls.len() > MAX_CONTROLS {
        return Err(format!(
            "{} controls, at most {MAX_CONTROLS}",
            controls.len()
        ));
    }
    for (i, c) in controls.iter().enumerate() {
        if !(c.min.is_finite() && c.max.is_finite() && c.min <= c.max) {
            return Err(format!(
                "control {i}: range {}..{} is not usable",
                c.min, c.max
            ));
        }
        if !(c.value >= c.min && c.value <= c.max) {
            return Err(format!(
                "control {i}: value {} outside {}..{}",
                c.value, c.min, c.max
            ));
        }
    }
    Ok(())
}

/// The stage is fast enough ([`EVAL_MAX`]) at every speed tried, called as
/// while printing: from 2 % of the motor's speed to all of it, and in the
/// middle of each band. One round of eight calls within the limit is enough
/// for a speed: others may have been interrupted, or have found the
/// processor clocked down. A round over the limit ends there, and the speed
/// is tried again, [`TIMING_TRIES`] times at least and for
/// [`TIMING_SPAN`]: one long stall uses up the time, not the tries. After
/// [`TIMING_MAX`] two tries are enough to refuse, so stalls at other speeds
/// before do not count against this one; the check of a stage that is too
/// slow ends then, with two calls at the most beyond.
fn check_time(
    stage: &dyn MotorOffset,
    motor: u32,
    b: &OffsetBounds,
    sets: &[Vec<f64>],
    site: &Site,
    clock: &kiseki_time::Clock,
) -> Result<(), String> {
    const CALLS: usize = 8;
    let n = WINDOW as usize;
    let mut speeds: Vec<f64> = [0.02, 0.05, 0.1, 0.25, 0.5, 0.75, 1.0]
        .iter()
        .map(|x| x * site.v_max)
        .collect();
    let mut below = 0.0;
    for band in b.bands() {
        speeds.push(((below + band.max_speed) / 2.0).min(site.v_max));
        below = band.max_speed;
    }
    let mut out = vec![0.0; n];
    let may = EVAL_MAX * (CALLS * n) as u32;
    let began = clock.now();
    // The time of one round, and the calls made in it.
    let mut round = |i: usize, speed: f64| -> Result<(Duration, usize), String> {
        let mut took = Duration::ZERO;
        for j in 0..CALLS {
            let v = if j % 2 == 0 { speed } else { -speed };
            let at = site.pos + v * site.period * (j * n) as f64;
            let pos: Vec<f64> = (0..n).map(|k| at + v * site.period * k as f64).collect();
            let vel = vec![v; n];
            let set = &sets[(i * CALLS + j) % sets.len()];
            let t = clock.now();
            call(stage, b, motor, set, &pos, &vel, &mut out)?;
            took += clock.elapsed(t);
            if took > may {
                return Ok((took, j + 1));
            }
        }
        Ok((took, CALLS))
    };
    for (i, &speed) in speeds.iter().enumerate() {
        // Microseconds per sample, the quickest round's.
        let mut best = f64::INFINITY;
        for tries in 1.. {
            let (took, calls) = round(i, speed)?;
            if took <= may {
                break;
            }
            best = best.min(took.as_secs_f64() / (calls * n) as f64 * 1e6);
            let spent = clock.elapsed(began);
            if (tries >= 2 && spent >= TIMING_MAX)
                || (tries >= TIMING_TRIES && spent >= TIMING_SPAN)
            {
                return Err(format!(
                    "it takes {best:.2} us per sample at {speed:.0} microsteps/s on this host, \
                     more than the {:.0} us it may take",
                    EVAL_MAX.as_secs_f64() * 1e6
                ));
            }
        }
    }
    Ok(())
}

/// The output is exactly zero at rest at every position of a grid, and
/// within `max_offset` at 192 velocities up to the motor's step rate, with
/// every control set. One control set tries every position at each
/// velocity; with more of them each takes every n-th, shifted from one
/// velocity and set to the next, within [`OUTPUT_SAMPLES`].
fn check_output(
    stage: &dyn MotorOffset,
    motor: u32,
    b: &OffsetBounds,
    sets: &[Vec<f64>],
    site: &Site,
) -> Result<(), String> {
    // Positions: fractional steps around 0, a band of +-64k microsteps at
    // a step of 10 pi (every phase of a periodic stage comes by), and far
    // out both ways.
    let mut pos: Vec<f64> = (0..512)
        .map(|i| -64.0 + f64::from(i) * 0.25 + 0.0625)
        .collect();
    pos.extend((0..4096).map(|i| -65536.0 + f64::from(i) * 10.0 * std::f64::consts::PI));
    for i in 0..64 {
        let x = 1.37e3 * f64::from(i) * f64::from(i);
        pos.extend([x, -x]);
    }
    let zero = vec![0.0; pos.len()];
    let mut out = vec![0.0; pos.len()];
    // Velocities: 96 per sign, geometric from 0.01 microsteps/s.
    let ratio = (site.capacity / 0.01).max(1.0).powf(1.0 / 95.0);
    let vels: Vec<f64> = (0..96)
        .map(|i| 0.01 * ratio.powi(i))
        .flat_map(|v| [v, -v])
        .collect();
    let all = pos.len() * vels.len() * sets.len();
    let stride = all.div_ceil(OUTPUT_SAMPLES).max(1);
    for (i, set) in sets.iter().enumerate() {
        call(stage, b, motor, set, &pos, &zero, &mut out)?;
        if let Some((p, o)) = pos.iter().zip(&out).find(|(_, o)| **o != 0.0) {
            return Err(format!(
                "not zero at rest: offset {o} at position {p} with velocity 0 (controls {set:?})"
            ));
        }
        for (j, &v) in vels.iter().enumerate() {
            let pos: Vec<f64> = pos
                .iter()
                .skip((i + j) % stride)
                .step_by(stride)
                .copied()
                .collect();
            let vel = vec![v; pos.len()];
            let out = &mut out[..pos.len()];
            call(stage, b, motor, set, &pos, &vel, out)?;
            for (p, o) in pos.iter().zip(out.iter()) {
                if !o.is_finite() || o.abs() > b.max_offset {
                    return Err(format!(
                        "offset {o} at position {p}, velocity {v} is outside max_offset {} \
                         (controls {set:?})",
                        b.max_offset
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Fit the stage's output at the constant motor velocity `v` over
/// `travel` microsteps from `start` (at most `most` samples), as the print
/// path would: (segments completed, segments per second).
fn trial(
    stage: &dyn MotorOffset,
    motor: u32,
    set: &[f64],
    b: &OffsetBounds,
    site: &Site,
    (v, start, travel): (f64, f64, f64),
    most: usize,
) -> Result<(u64, f64), String> {
    let n = (travel / (v.abs() * site.period)).clamp(64.0, most.max(64) as f64) as usize;
    let pos: Vec<f64> = (0..=n)
        .map(|k| start + v * site.period * k as f64)
        .collect();
    let vel = vec![v; pos.len()];
    let mut out = vec![0.0; pos.len()];
    call(stage, b, motor, set, &pos, &vel, &mut out)?;
    let step = b.max_rate * site.period;
    for (o, p) in out.windows(2).zip(&pos) {
        let d = (o[1] - o[0]).abs();
        if !d.is_finite() || o[1].abs() > b.max_offset {
            return Err(format!(
                "offset {} at position {p}, velocity {v:.1} is outside max_offset {}",
                o[1], b.max_offset
            ));
        }
        if d > step * (1.0 + 1e-6) + 1e-9 {
            return Err(format!(
                "the offset changes at {:.0} microsteps/s at position {p}, velocity {v:.1}, more \
                 than max_rate {:.0} (controls {set:?})",
                d / site.period,
                b.max_rate
            ));
        }
    }
    let lim = FitLimits::new(site.tolerance, site.max_chunk, site.cap);
    let mut f = Fitter::default();
    let mut p = pos[0] + out[0];
    f.start(0, p);
    f.extend(pos.iter().zip(&out).skip(1).map(|(p, o)| p + o));
    let (mut segs, mut samples) = (0u64, 0u64);
    while let Some(s) = f.next_segment(p, &lim) {
        p = s.end;
        segs += 1;
        samples += s.n;
    }
    let rate = if segs == 0 {
        0.0
    } else {
        segs as f64 / (samples as f64 * site.period)
    };
    Ok((segs, rate))
}

/// What a stage declares, its flags included; a panic is an error.
pub(crate) fn declared(stage: &dyn MotorOffset) -> Result<OffsetBounds, String> {
    crate::contain::contain(|| kiseki_stage::declared(stage))
        .map_err(|p| format!("the stage panicked: {p}"))
}

/// Check a stage that declared `b` before it is installed and measure what
/// its ripple costs. `available`: segments/s it may need. Returns the
/// segments/s its ripple needs. Errors name what failed; a ripple
/// that costs too much names need and available of every band.
pub(crate) fn check_stage(
    stage: &dyn MotorOffset,
    b: &OffsetBounds,
    motor: u32,
    controls: &[OffsetControl],
    site: &Site,
    available: f64,
    clock: &kiseki_time::Clock,
) -> Result<f64, String> {
    check_bounds(b, controls, site)?;
    let sets = control_sets(controls);
    // First: the other checks call the stage a million times.
    check_time(stage, motor, b, &sets, site, clock)?;
    check_output(stage, motor, b, &sets, site)?;
    // With the reserve kept free the motor runs no faster.
    let v_max = site.v_max.min(site.capacity - b.max_rate);
    // Speeds, directions and starts, in every band and above the last.
    let trials = (b.bands().len() + 1) * BAND_SPEEDS * 3 * sets.len();
    let most_samples = (TRIAL_SAMPLES / trials).min(32768);
    let worst = |v: f64, travel: f64| -> Result<(u64, f64), String> {
        let mut w = (0u64, 0.0f64);
        for set in &sets {
            for at in [(v, site.pos), (-v, site.pos), (v, 0.37)] {
                let (n, r) = trial(
                    stage,
                    motor,
                    set,
                    b,
                    site,
                    (at.0, at.1, travel),
                    most_samples,
                )?;
                w = (w.0.max(n), w.1.max(r));
            }
        }
        Ok(w)
    };
    let mut needs: Vec<(Band, f64)> = Vec::new();
    let (mut lo, mut most) = (0.0, 0.0f64);
    for band in b.bands() {
        if lo >= v_max {
            break;
        }
        let hi = band.max_speed.min(v_max);
        let mut need = 0.0f64;
        for j in 1..=BAND_SPEEDS {
            let v = lo + (hi - lo) * j as f64 / BAND_SPEEDS as f64;
            let r = worst(v, 64.0 * band.ripple)?.1;
            need = need.max(r);
            most = most.max(r);
        }
        needs.push((*band, need));
        lo = band.max_speed;
    }
    // Above the last band (without bands: everywhere) one segment follows
    // the offset at a constant speed.
    if lo < v_max {
        for j in 1..=BAND_SPEEDS {
            let v = lo + (v_max - lo) * j as f64 / BAND_SPEEDS as f64;
            if worst(v, 0.2 * v)?.0 > 2 {
                return Err(format!(
                    "the offset ripples at {v:.0} microsteps/s, above the stage's last speed band \
                     ({lo:.0})"
                ));
            }
        }
    }
    if needs.iter().any(|(_, n)| *n > available) {
        let list: Vec<String> = needs
            .iter()
            .map(|(b, n)| {
                format!(
                    "up to {:.0} microsteps/s (ripple {} microsteps) it needs {n:.0} segments/s, \
                     {available:.0} are available",
                    b.max_speed, b.ripple
                )
            })
            .collect();
        return Err(format!(
            "the ripple needs too many segments: {}; leave out what does not fit at speed",
            list.join("; ")
        ));
    }
    Ok(most)
}

/// One call to the stage; a panic is an error and stays here. The one way to
/// a stage's `eval`: a stage that declared (`b`) that it does not use the
/// position gets 0 for it here. That withholds the position; that the stage is
/// pure, and does not add up the velocity instead, stays its author's promise.
pub(crate) fn call(
    stage: &dyn MotorOffset,
    b: &OffsetBounds,
    motor: u32,
    controls: &[f64],
    pos: &[f64],
    vel: &[f64],
    out: &mut [f64],
) -> Result<(), String> {
    static NO_POS: [f64; WINDOW as usize] = [0.0; WINDOW as usize];
    let eval = || {
        if b.uses_position() {
            return stage.eval(motor, controls, pos, vel, out);
        }
        let parts = vel.chunks(NO_POS.len());
        for (vel, out) in parts.zip(out.chunks_mut(NO_POS.len())) {
            stage.eval(motor, controls, &NO_POS[..vel.len()], vel, out);
        }
    };
    crate::contain::contain(eval).map_err(|p| format!("the stage panicked: {p}"))
}

/// A trace sample inside a run.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RawTrace {
    /// Print time, s.
    pt: f64,
    pos: f64,
    vel: f64,
    offset: f64,
    applied: f64,
    held_back: bool,
}

/// The segments a motor with a stage has made, against its budget: a token
/// bucket over print time, refilled at the motor's sustained rate
/// ([`BucketParams`], the planner's own for the path). The planner makes
/// sure that the path alone fits; what the bucket has beyond that is the
/// stage's.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bucket {
    p: BucketParams,
    tokens: f64,
    /// The stage is held back.
    held: bool,
}

impl Bucket {
    pub fn new(p: BucketParams) -> Self {
        Self {
            p,
            tokens: p.burst,
            held: false,
        }
    }

    /// `dt` s of print time took `n` segments. Whether the stage is held
    /// back from now on when it was not before.
    fn spend(&mut self, dt: f64, n: u64) -> bool {
        self.tokens = (self.tokens + self.p.rate * dt - n as f64).min(self.p.burst);
        let was = self.held;
        if self.tokens < HOLD_BELOW * self.p.burst {
            self.held = true;
        } else if self.tokens > HOLD_UNTIL * self.p.burst {
            self.held = false;
        }
        self.held && !was
    }
}

/// The time a run's stages take, and whether it makes the motion late. One
/// for all of them, as one thread evaluates them all.
///
/// Stages are evaluated [`Pace::horizon`] ahead of print time and segments
/// are due [`Pace::close`] ahead. What is evaluated later than that is late;
/// the stages are the cause when their own time is the larger part of the
/// delay. A pass of the motion thread evaluates what came due since the
/// pass before began, so the delay built up in these two. Before a run
/// starts it is the start that must not be late. The stage that took the
/// most time is stopped, and none is called again in that run: the queue
/// stops, and the time left is for that.
///
/// Apart from this the stages may not take [`EVAL_MAX_RUN`] per sample for
/// long, which would leave the processor to nothing else.
#[derive(Debug, Clone)]
pub(crate) struct EvalTime {
    pace: Pace,
    /// The run has started.
    started: bool,
    /// Per motor: the time its stage took in the pass before and in this.
    took: Vec<(u32, [Duration; 2])>,
    /// The last call.
    last: Duration,
    /// Over [`EVAL_MAX_RUN`] by so much.
    over: Duration,
    /// The stage to stop, and why.
    slow: Option<(u32, String)>,
}

/// The instants a run's stages have to keep.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    /// When the run was set up, when its first segments must be ready, and
    /// its print time 0.
    pub opened: std::time::Instant,
    pub start_by: std::time::Instant,
    pub epoch: std::time::Instant,
    /// How far ahead of print time stages are evaluated, and segments are
    /// due.
    pub horizon: Duration,
    pub close: Duration,
}

impl EvalTime {
    /// Most time over [`EVAL_MAX_RUN`].
    const OVER: Duration = Duration::from_millis(250);

    pub fn new(pace: Pace) -> Self {
        Self {
            pace,
            started: false,
            took: Vec::new(),
            last: Duration::ZERO,
            over: Duration::ZERO,
            slow: None,
        }
    }

    /// A pass of the motion thread begins. The passes before the run's
    /// start count as one.
    pub fn pass(&mut self, started: bool) {
        if started {
            self.started = true;
            for (_, t) in &mut self.took {
                *t = [t[1], Duration::ZERO];
            }
        }
    }

    /// The stage of `motor` took `t` for `n` samples, the last at print
    /// time `to`; it is `now`.
    fn took(&mut self, motor: u32, t: Duration, n: usize, to: f64, now: std::time::Instant) {
        if self.slow.is_some() {
            return;
        }
        match self.took.iter_mut().find(|x| x.0 == motor) {
            Some(x) => x.1[1] += t,
            None => self.took.push((motor, [Duration::ZERO, t])),
        }
        let sum = |x: &(u32, [Duration; 2])| x.1[0] + x.1[1];
        let own: Duration = self.took.iter().map(sum).sum();
        let worst = self
            .took
            .iter()
            .max_by_key(|x| sum(x))
            .map_or(motor, |x| x.0);
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let p = &self.pace;
        // What the next call may take: two slow calls are a slow stage, one
        // may be an interruption.
        let next = t.min(std::mem::replace(&mut self.last, t));
        if !self.started {
            if now + next > p.start_by && own * 2 > now.saturating_duration_since(p.opened) {
                self.slow = Some((
                    worst,
                    format!(
                        "too slow: the stages took {:.1} ms before the start of a run; with \
                         another call that is more than the {:.1} ms there are for them",
                        ms(own),
                        ms(p.start_by.saturating_duration_since(p.opened))
                    ),
                ));
            }
        } else {
            let ahead = to - crate::queue::pt(p.epoch, now);
            let delay = p.horizon.as_secs_f64() - ahead;
            if ahead < p.close.as_secs_f64() && own.as_secs_f64() * 2.0 > delay {
                self.slow = Some((
                    worst,
                    format!(
                        "too slow: the stages took {:.1} ms and are {:.1} ms ahead of the motors, \
                         less than the {:.1} ms they have to be",
                        ms(own),
                        ahead * 1e3,
                        ms(p.close)
                    ),
                ));
            }
        }
        let may = EVAL_MAX_RUN.saturating_mul(n as u32);
        self.over = (self.over + t).saturating_sub(may);
        if self.slow.is_none() && t > may && self.over > Self::OVER {
            self.slow = Some((
                motor,
                format!(
                    "too slow: {:.1} us per sample, and the stages have taken more than the {:.0} \
                     us allowed while printing for some time",
                    t.as_secs_f64() / n.max(1) as f64 * 1e6,
                    EVAL_MAX_RUN.as_secs_f64() * 1e6
                ),
            ));
        }
    }

    /// The stage to stop for its time, and why.
    pub fn slow(&self) -> Option<(u32, &str)> {
        self.slow.as_ref().map(|(m, w)| (*m, w.as_str()))
    }
}

/// A motor's stage inside a run's segment generator
/// ([`crate::trajectory::MotorGen`]).
#[derive(Clone)]
pub(crate) struct OffsetGen {
    stage: Arc<dyn MotorOffset>,
    motor: u32,
    bounds: OffsetBounds,
    clock: kiseki_time::Clock,
    /// The stage broke its promise: the offset goes to zero and the stage
    /// is not called again.
    retired: bool,
    /// The offset applied at the last sample, microsteps.
    pub off: f64,
    /// The commanded position at the last sample, microsteps.
    last_pos: Option<f64>,
    bucket: Bucket,
    evaluations: u64,
    rate_limited: u64,
    held_back: u64,
    switched: u64,
    segments: u64,
    /// Samples evaluated and held back in this run.
    run: (u64, u64),
    violation: Option<String>,
    /// Trace samples for the queue, and how many more it takes (`None`: no
    /// recorder).
    trace: Option<(usize, Vec<RawTrace>)>,
    trace_dropped: u64,
    pos: Vec<f64>,
    vel: Vec<f64>,
    out: Vec<f64>,
}

impl std::fmt::Debug for OffsetGen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OffsetGen")
            .field("motor", &self.motor)
            .field("bounds", &self.bounds)
            .field("retired", &self.retired)
            .field("off", &self.off)
            .finish_non_exhaustive()
    }
}

/// The samples of one call to [`OffsetGen::fill`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    /// First sample and the one after the last.
    pub from: u64,
    pub to: u64,
    /// Print time of sample `from`, and seconds per sample.
    pub t0: f64,
    pub period: f64,
    /// The offset must be zero at this sample and after it (the end of a
    /// run), as far as `max_rate` allows.
    pub zero_at: Option<u64>,
    /// Step limit, microsteps per sample.
    pub cap: f64,
}

impl OffsetGen {
    pub fn new(
        inst: &Installed,
        motor: u32,
        budget: BucketParams,
        clock: kiseki_time::Clock,
    ) -> Self {
        Self {
            stage: inst.stage.clone(),
            motor,
            bounds: inst.bounds,
            clock,
            retired: false,
            off: 0.0,
            last_pos: None,
            bucket: Bucket::new(budget),
            evaluations: 0,
            rate_limited: 0,
            held_back: 0,
            switched: 0,
            segments: 0,
            run: (0, 0),
            violation: None,
            trace: None,
            trace_dropped: 0,
            pos: Vec::new(),
            vel: Vec::new(),
            out: Vec::new(),
        }
    }

    /// The stage still changes positions.
    pub fn engaged(&self) -> bool {
        !self.retired || self.off != 0.0
    }

    /// Samples the offset applied now takes to reach zero.
    pub fn settle_samples(&self, period: f64) -> u64 {
        (self.off.abs() / (self.bounds.max_rate * period)).ceil() as u64 + 1
    }

    pub fn violate(&mut self, why: String) {
        if !self.retired {
            self.retired = true;
            self.violation = Some(why);
        }
    }

    /// Append the samples of `s` to `y`: the base trajectory (`base(k)` is
    /// position and velocity, microsteps/s, at sample `k`) plus the
    /// applied offset, which moves from its last value towards the stage's
    /// output, or towards zero while it is held back, by at most `max_rate`
    /// per second.
    pub fn fill(
        &mut self,
        s: Span,
        controls: &[f64],
        base: impl Fn(u64) -> (f64, f64),
        y: &mut Vec<f64>,
        time: &mut EvalTime,
    ) {
        self.pos.clear();
        self.vel.clear();
        for k in s.from..s.to {
            let (p, v) = base(k);
            self.pos.push(p);
            self.vel.push(v);
        }
        let n = self.pos.len();
        self.out.clear();
        self.out.resize(n, 0.0);
        // Samples whose output may be used.
        let mut good = 0;
        let ending = s.zero_at.is_some_and(|z| z <= s.from);
        if !self.retired && !ending && time.slow.is_none() {
            self.evaluations += n as u64;
            self.run.0 += n as u64;
            let t = self.clock.now();
            let r = call(
                self.stage.as_ref(),
                &self.bounds,
                self.motor,
                controls,
                &self.pos,
                &self.vel,
                &mut self.out,
            );
            let now = self.clock.now();
            let to = s.t0 + n as f64 * s.period;
            time.took(self.motor, now.saturating_duration_since(t), n, to, now);
            let max = self.bounds.max_offset;
            match r {
                Err(e) => self.violate(e),
                Ok(()) => {
                    good = self
                        .out
                        .iter()
                        .position(|o| !o.is_finite() || o.abs() > max)
                        .unwrap_or(n);
                    if good < n {
                        self.violate(format!(
                            "offset {} microsteps at position {:.3}, velocity {:.1} is outside \
                             the stage's max_offset {max}",
                            self.out[good], self.pos[good], self.vel[good]
                        ));
                    }
                }
            }
        }
        let held = self.bucket.held;
        if held {
            self.held_back += good as u64;
            self.run.1 += good as u64;
        }
        let step = self.bounds.max_rate * s.period;
        for j in 0..n {
            let mut want = if j < good && !held { self.out[j] } else { 0.0 };
            if let Some(z) = s.zero_at {
                let left = step * z.saturating_sub(s.from + j as u64) as f64;
                want = want.clamp(-left, left);
            }
            let d = want - self.off;
            // The margin: rounding must not leave a rest where the limit
            // and the wanted value go to zero together.
            let next = if d.abs() > step * (1.0 + 1e-9) {
                self.rate_limited += u64::from(j < good && !held);
                self.off + step.copysign(d)
            } else {
                want
            };
            let moved = self.last_pos.map_or(0.0, |p| self.pos[j] - p);
            self.last_pos = Some(self.pos[j]);
            if (moved + next - self.off).abs() > s.cap && moved.abs() <= s.cap {
                // The planner keeps `max_rate` free, so this is a bug; the
                // offset waits, and the motor loses no step.
                self.violate(format!(
                    "no room below the step limit at position {:.3}, velocity {:.1}",
                    self.pos[j], self.vel[j]
                ));
            } else {
                self.off = next;
            }
            if j < good
                && let Some((room, buf)) = &mut self.trace
            {
                if *room == 0 {
                    self.trace_dropped += 1;
                } else {
                    *room -= 1;
                    buf.push(RawTrace {
                        pt: s.t0 + j as f64 * s.period,
                        pos: self.pos[j],
                        vel: self.vel[j],
                        offset: self.out[j],
                        applied: self.off,
                        held_back: held,
                    });
                }
            }
            y.push(self.pos[j] + self.off);
        }
    }

    /// Count `n` segments made for `dt` s of motion.
    pub fn spend(&mut self, dt: f64, n: u64) {
        self.segments += n;
        self.switched += u64::from(self.bucket.spend(dt, n));
    }

    /// The share of this run's samples at which the stage was held back,
    /// when that is worth a line in the log: a tenth of the run, and half a
    /// second at least.
    pub fn held_share(&self, period: f64) -> Option<f64> {
        let (all, held) = self.run;
        let share = held as f64 / all.max(1) as f64;
        (share >= 0.1 && held as f64 * period >= 0.5).then_some(share)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(depth: u16) -> Bucket {
        Bucket::new(BucketParams::for_depth(depth, 0.1).unwrap())
    }

    /// The bucket holds a stage back when it runs low and not before, and
    /// lets it go once it is nearly full again.
    #[test]
    fn the_bucket_holds_back_and_lets_go() {
        let mut b = bucket(127);
        // Under the rate: never.
        assert!((0..10_000).all(|_| !b.spend(0.0064, 3)));
        // 10 per window against a refill of 3.7: low after two windows.
        let n = (0..100).position(|_| b.spend(0.0064, 10)).unwrap();
        assert!((1..4).contains(&n), "{n}");
        assert!(b.held && !b.spend(0.0064, 10), "switched once");
        let n = (0..100).position(|_| {
            b.spend(0.0064, 1);
            !b.held
        });
        assert!((3..12).contains(&n.unwrap()), "{n:?}");
    }

    fn times(started: bool) -> (EvalTime, std::time::Instant) {
        let ms = Duration::from_millis;
        let opened = kiseki_time::Clock::real().now();
        let epoch = opened + ms(100);
        let mut t = EvalTime::new(Pace {
            opened,
            start_by: epoch - ms(40),
            epoch,
            horizon: ms(250),
            close: ms(150),
        });
        t.pass(started);
        (t, epoch)
    }

    /// In a run: a stage is slow when the motion is late and the stages'
    /// time is the larger part of the delay; the one that took most is named.
    #[test]
    fn a_stage_is_slow_only_when_it_makes_the_motion_late() {
        let ms = Duration::from_millis;
        let (mut t, epoch) = times(true);
        // 90 ms in three calls, at print time 1 s: 160 ms ahead.
        for k in 1..=3 {
            t.took(0, ms(30), 64, 1.25, epoch + ms(1000 + 30 * k));
        }
        assert!(t.slow().is_none());
        // Late by the pass after, but the thread was elsewhere.
        t.pass(true);
        t.took(1, ms(1), 64, 1.25, epoch + ms(1300));
        assert!(t.slow().is_none());
        // The same delay again, the stages' own.
        t.pass(true);
        t.took(0, ms(90), 64, 2.25, epoch + ms(2090));
        t.took(1, ms(15), 64, 2.25, epoch + ms(2105));
        let (motor, why) = t.slow().unwrap();
        assert!(
            motor == 0 && why.contains("145.0 ms ahead"),
            "{motor} {why}"
        );
    }

    /// Before a run's start: only what uses up the time for them.
    #[test]
    fn a_stage_is_slow_at_the_start_when_the_lead_is_used_up() {
        let ms = Duration::from_millis;
        let (mut t, epoch) = times(false);
        t.took(0, ms(30), 64, 0.0064, epoch - ms(70));
        t.took(0, ms(4), 64, 0.0128, epoch - ms(66));
        t.took(0, ms(21), 64, 0.0192, epoch - ms(45));
        assert!(t.slow().is_none());
        t.took(0, ms(6), 64, 0.0256, epoch - ms(39));
        assert!(t.slow().unwrap().1.contains("60.0 ms there are for them"));
        // The next call would be too late.
        let (mut t, epoch) = times(false);
        t.took(0, ms(25), 64, 0.0064, epoch - ms(75));
        assert!(t.slow().is_none());
        t.took(0, ms(25), 64, 0.0128, epoch - ms(50));
        assert!(t.slow().is_some());
        let (mut t, epoch) = times(false);
        t.took(0, ms(6), 64, 0.0064, epoch - ms(20));
        assert!(t.slow().is_none(), "something else took the time");
    }

    /// The guard for the processor: 9 us per sample pass for ever, 20 us are
    /// stopped after a few seconds of motion.
    #[test]
    fn the_stages_do_not_take_the_processor() {
        for (us, stopped) in [(9u64, false), (20, true)] {
            let (mut t, epoch) = times(true);
            let mut n = 0u64;
            while n < 10_000 && t.slow().is_none() {
                t.pass(true);
                n += 1;
                let now = Duration::from_micros(6400 * n);
                let to = now.as_secs_f64() + 0.24;
                t.took(0, Duration::from_micros(us * 64), 64, to, epoch + now);
            }
            assert_eq!(t.slow().is_some(), stopped, "{us}");
            assert!(!stopped || (300..1000).contains(&n), "{n}");
        }
    }

    /// Were the planner's reserve missing, the offset would wait and the
    /// stage be stopped, not the motor driven past its step limit.
    #[test]
    fn the_offset_never_takes_a_motor_past_the_step_limit() {
        struct One;
        impl MotorOffset for One {
            fn bounds(&self) -> OffsetBounds {
                OffsetBounds::new(5.0, 2000.0, &[])
            }
            fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
                out.fill(5.0);
            }
        }
        let inst = Installed {
            owner: String::new(),
            tag: String::new(),
            stage: Arc::new(One),
            bounds: One.bounds(),
            ranges: Vec::new(),
            need: 0.0,
        };
        for (v, stopped) in [(0.7, false), (0.9, true)] {
            let p = BucketParams::for_depth(127, 0.1).unwrap();
            let mut og = OffsetGen::new(&inst, 0, p, kiseki_time::Clock::real());
            let span = Span {
                from: 1,
                to: 65,
                t0: 0.0,
                period: 1e-4,
                zero_at: None,
                cap: 1.0,
            };
            let mut y = vec![0.0];
            let base = |k: u64| (v * k as f64, v * 1e4);
            og.fill(span, &[], base, &mut y, &mut times(true).0);
            // The first sample has no step to compare with.
            for w in y[1..].windows(2) {
                assert!((w[1] - w[0]).abs() <= 1.0 + 1e-9, "{w:?}");
            }
            assert_eq!(og.violation.is_some(), stopped, "{v}");
        }
    }
}
