// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When a motor's position reference changes
//! (`docs/host-architecture.md`, "Motor references").
//!
//! What a microstep count means for the motor's place, and for its driver's
//! microstep counter, holds only while the motor stays energised and its
//! axis referenced. Every loss goes through [`Inner::reference_lost`]: it
//! mutes the motor's `motor-offset` stage if that uses the position, gives the motor a new epoch
//! ([`crate::MotorPosition::reference_epoch`]) and, for a change others can
//! follow, keeps a [`MotorEvent`]. The last probed height goes with Z's
//! reference ([`crate::Status::last_probe`]).
//!
//! An axis that is only marked unhomed (a failed homing, a guard stop, a
//! failed Z tilt) is found by [`Inner::note_unhomed`], which every look
//! from outside and every run's start makes first: nobody sees the axis
//! unhomed with the old epoch.

use crate::machine::{Inner, lock};
use crate::{Machine, State};
use kiseki_config::Axis;
use kiseki_config::kinematics::KinematicsModel as _;
use std::collections::VecDeque;
use std::time::Instant;

/// Events kept until taken; the oldest go first (a front end that takes
/// none, such as a one-shot run).
const EVENTS_KEPT: usize = 256;

/// What happened to motors ([`MotorEvent`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotorChange {
    /// Energised.
    Enabled,
    /// Released, confirmed by the device.
    Disabled,
    /// An axis was homed, also one that was homed before.
    Homed,
    /// An axis is not homed any more, or its homing failed.
    Unhomed,
    /// The machine faulted: the devices stopped the motors where they were.
    Faulted,
    /// The machine recovered from a fault: the positions are read from the
    /// devices again.
    Recovered,
    /// The driver was set up again.
    DriverSetup,
}

impl MotorChange {
    /// Its name in the API.
    pub fn name(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Homed => "homed",
            Self::Unhomed => "unhomed",
            Self::Faulted => "faulted",
            Self::Recovered => "recovered",
            Self::DriverSetup => "driver-setup",
        }
    }

    /// The reason a muted stage gives.
    fn mutes_as(self) -> &'static str {
        match self {
            Self::Enabled => "enable",
            Self::Disabled => "disable",
            Self::Homed | Self::Unhomed => "home",
            Self::Faulted | Self::Recovered => "fault",
            Self::DriverSetup => "driver setup",
        }
    }
}

/// A motor in a [`MotorEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotorMark {
    /// Stepper name.
    pub stepper: String,
    /// The whole microsteps it stands at; `None` from a fault to the
    /// recover, as the device stopped it at a place the host has not read,
    /// and at the machine's shutdown.
    pub usteps: Option<i64>,
    /// Its epoch from this change on.
    pub reference_epoch: u64,
}

/// Motors whose position reference changed ([`Machine::take_motor_events`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotorEvent {
    /// When.
    pub at: Instant,
    /// What happened.
    pub change: MotorChange,
    /// The axis, for [`MotorChange::Homed`] and [`MotorChange::Unhomed`].
    pub axis: Option<Axis>,
    /// The motors, in config order.
    pub motors: Vec<MotorMark>,
}

/// The motors a change is about.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Which {
    All,
    /// Those that move an axis.
    Axis(Axis),
    One(usize),
}

/// [`Inner::refs`].
#[derive(Debug)]
pub(crate) struct References {
    /// The last epoch given.
    last: u64,
    /// Per motor.
    epoch: Vec<u64>,
    /// The axes last reported as homed: by their homing, or by the last
    /// look of [`Inner::note_unhomed`].
    homed: [bool; 3],
    events: VecDeque<MotorEvent>,
}

impl References {
    /// Every epoch is `above` that.
    pub fn new(motors: usize, above: u64) -> Self {
        let last = above + 1;
        Self {
            last,
            epoch: vec![last; motors],
            homed: [false; 3],
            events: VecDeque::new(),
        }
    }

    pub fn epoch(&self, motor: usize) -> u64 {
        self.epoch.get(motor).copied().unwrap_or(0)
    }

    /// The caller unhomes every axis with a change it has reported.
    pub fn all_unhomed(&mut self) {
        self.homed = [false; 3];
    }
}

impl Inner {
    fn motors_in(&self, which: Which) -> Vec<usize> {
        (0..self.motors.len())
            .filter(|&i| match which {
                Which::All => true,
                Which::Axis(a) => self.motor_map(i).c[a.index()] != 0.0,
                Which::One(m) => m == i,
            })
            .collect()
    }

    /// The position reference of `which` is not what it was: their stages
    /// that use the position are muted and they get a new epoch. The one place for both.
    pub(crate) fn reference_lost(&mut self, which: Which, change: MotorChange) {
        // The old one held until now.
        self.note_history();
        // A probed height belongs to the Z reference it was measured in.
        if match which {
            Which::All => true,
            Which::Axis(a) => a == Axis::Z,
            Which::One(i) => self.kin.motor_axes(i)[Axis::Z.index()],
        } {
            self.last_probe = None;
            // The tapped point and the correction of the eddy probe with
            // it. Only a homing tap sets them, after this.
            self.tapped = None;
            if matches!(change, MotorChange::Homed | MotorChange::Unhomed) {
                self.tap_homed = None;
            }
            if matches!(change, MotorChange::Homed) {
                // Z has been at its endstop.
                self.default_hop_from = None;
            }
        }
        if matches!(change, MotorChange::Homed) {
            for a in Axis::ALL {
                if match which {
                    Which::All => true,
                    Which::Axis(b) => a == b,
                    Which::One(i) => self.kin.motor_axes(i)[a.index()],
                } {
                    self.hop_from[a.index()] = None;
                }
            }
        }
        if let (Which::Axis(a), MotorChange::Homed) = (which, change) {
            // Measured in the reference this one replaces.
            self.back_off_end[a.index()] = None;
        }
        self.refs.last += 1;
        let epoch = self.refs.last;
        let motors = self.motors_in(which);
        for &i in &motors {
            self.refs.epoch[i] = epoch;
        }
        self.mute_motors(&motors, change.mutes_as());
    }

    /// [`Inner::reference_lost`] with its event.
    pub(crate) fn reference_changed(&mut self, which: Which, change: MotorChange) {
        self.reference_lost(which, change);
        let motors = self.motors_in(which);
        let axis = match which {
            Which::Axis(a) => {
                // Now, not at the next look: an axis that is unhomed before
                // it has a change to report, and one reported here has none.
                self.refs.homed[a.index()] = change == MotorChange::Homed;
                Some(a)
            }
            Which::All | Which::One(_) => None,
        };
        self.motor_event(change, axis, &motors);
    }

    /// Keep the event of a change whose [`Inner::reference_lost`] is done.
    pub(crate) fn motor_event(
        &mut self,
        change: MotorChange,
        axis: Option<Axis>,
        motors: &[usize],
    ) {
        if motors.is_empty() {
            return;
        }
        let known = change != MotorChange::Faulted
            && !matches!(self.state, State::Faulted(_) | State::Shutdown);
        let e = MotorEvent {
            at: self.clock().now(),
            change,
            axis,
            motors: motors
                .iter()
                .map(|&i| MotorMark {
                    stepper: self.motors[i].stepper.clone(),
                    usteps: known.then(|| self.motors[i].usteps()),
                    reference_epoch: self.refs.epoch(i),
                })
                .collect(),
        };
        let q = &mut self.refs.events;
        if q.len() >= EVENTS_KEPT {
            q.pop_front();
        }
        q.push_back(e);
    }

    /// Report every axis that was reported as homed and is not now, and keep
    /// the history up to this moment.
    pub(crate) fn note_unhomed(&mut self) {
        let was = std::mem::replace(&mut self.refs.homed, self.homed);
        for a in Axis::ALL {
            if was[a.index()] && !self.homed[a.index()] {
                self.reference_changed(Which::Axis(a), MotorChange::Unhomed);
            }
        }
        self.note_history();
    }
}

impl Machine {
    /// What happened to the motors' position references since the last call,
    /// oldest first (the last 256).
    pub fn take_motor_events(&self) -> Vec<MotorEvent> {
        let mut g = lock(&self.inner);
        g.note_unhomed();
        g.refs.events.drain(..).collect()
    }

    /// [`Machine::take_motor_events`] for callers on several threads: `f`
    /// gets the events under the machine lock, so what it keeps is in their
    /// order whoever calls. It must be short and take no lock that is held
    /// across a wait. Without `wait` nothing happens while the machine lock
    /// is held (the events stay for the next call).
    pub fn hand_over_motor_events(&self, wait: bool, f: impl FnOnce(Vec<MotorEvent>)) {
        let g = if wait {
            Some(lock(&self.inner))
        } else {
            self.inner.try_lock()
        };
        if let Some(mut g) = g {
            g.note_unhomed();
            f(g.refs.events.drain(..).collect());
        }
    }
}
