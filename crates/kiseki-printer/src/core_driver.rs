// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `driver.reg.*` and the motor events (`docs/dev/09-host.md`, "Driver
//! registers and motor events").
//!
//! Both calls run on the actions thread, as `motion.position` does: they
//! wait for the machine lock, and a session, which holds the command
//! thread, must be able to use them. What may be read or written, and that
//! nothing moves, is the machine's own check
//! (`kiseki_machine::Machine::read_driver_register`); whose turn it is, is
//! decided here ([`turn`]).

use super::*;
use kiseki_api::driver::{DriverRegResult, MotorChange, MotorMark, MotorsEvent};
use kiseki_machine::MotorEvent;

/// The machine's motor events between the look that took them and the
/// client: several threads look, and each event goes out once, in the
/// machine's order, after the state that goes with it is published.
#[derive(Debug, Default)]
pub(super) struct MotorQueue {
    waiting: VecDeque<MotorEvent>,
    /// Events taken from machines so far; the newest is the last waiting.
    taken: u64,
}

impl MotorQueue {
    pub fn push(&mut self, events: Vec<MotorEvent>) {
        self.taken += events.len() as u64;
        self.waiting.extend(events);
    }

    /// What a look that starts now is newer than ([`Self::next`]).
    pub fn mark(&self) -> u64 {
        self.taken
    }

    /// The next event, if it was taken before `mark`.
    pub fn next(&mut self, mark: u64) -> Option<MotorEvent> {
        let first = self.taken - self.waiting.len() as u64;
        if first < mark {
            self.waiting.pop_front()
        } else {
            None
        }
    }
}

impl Shared {
    /// Take the events of `m`; [`Self::send_motor_events`] sends them.
    pub(super) fn take_motor_events(&self, m: &Machine, wait: bool) {
        m.hand_over_motor_events(wait, |e| lock(&self.motor_events).push(e));
    }

    /// Send the events taken before `mark`. Not under the queue's lock: the
    /// machine lock waits for that one.
    pub(super) fn send_motor_events(&self, mark: u64) {
        let _order = lock(&self.motor_send);
        loop {
            let e = lock(&self.motor_events).next(mark);
            let Some(e) = e else { return };
            let (text, data) = motors_event(&e);
            self.event_of(Level::Info, text, None, Some(data));
        }
    }
}

/// Whether `c` may use a driver register now: outside a job, unless a
/// session of another client is open; in a job only the plugin command the
/// job itself runs. The caller's own session must have no call left to run.
fn turn(s: &Shared, c: ClientId) -> Result<(), String> {
    // A job.start that is queued or opening its file counts too.
    let job = match s.quick_summary() {
        Summary::Printing => true,
        // A command run while a job is paused is not the job's.
        Summary::Paused => return Err("not while a job is paused".into()),
        _ => false,
    };
    match ext::session_use(s, c) {
        ext::SessionUse::Busy => {
            Err("its session still has calls to run; wait for their answers, and for `idle`".into())
        }
        ext::SessionUse::Command => Ok(()),
        _ if job => Err("not during a job (only from a plugin command the job runs)".into()),
        ext::SessionUse::Other => Err("a session of another client is open".into()),
        ext::SessionUse::Own | ext::SessionUse::None => Ok(()),
    }
}

/// `driver.reg.read` and `driver.reg.write` on the actions thread.
pub(super) fn register(s: &Shared, a: &Action) -> Result<Value, ApiError> {
    let method = a.call.method();
    let state = |why: String| ApiError::state(s.quick_summary(), format!("{method}: {why}"));
    let m = s.machine().ok_or_else(|| state("no machine".into()))?;
    if s.estop_gen.load(Ordering::SeqCst) != a.estop_seq
        || s.recover_gen.load(Ordering::SeqCst) != a.recover_seq
    {
        let why = format!("{method}: overtaken by an emergency stop or a recover");
        return Err(ApiError::new(ErrorCode::Cancelled, why));
    }
    turn(s, a.client).map_err(state)?;
    let r = match &a.call {
        Call::DriverRegRead(p) => m.read_driver_register(&p.motor, p.reg),
        Call::DriverRegWrite(p) => {
            let r = m.write_driver_register(&p.motor, p.reg, p.value);
            if r.is_ok() {
                let (id, v) = (a.client.0, p.value);
                s.event(
                    Level::Info,
                    format!(
                        "{method} by client {id}: {} {:#04x} = {v:#010x}",
                        p.motor, p.reg
                    ),
                );
            }
            r
        }
        _ => return Err(ApiError::new(ErrorCode::BadRequest, method)),
    };
    let r = r.map_err(|e| {
        let mut e = machine_error(&m, &e);
        e.message = format!("{method}: {}", e.message);
        e
    })?;
    to_value(&DriverRegResult {
        value: r.value,
        usteps: r.usteps,
        reference_epoch: r.reference_epoch,
    })
}

/// One of the machine's motor events: its line in the log, and its data.
fn motors_event(e: &MotorEvent) -> (String, MotorsEvent) {
    use kiseki_machine::MotorChange as C;
    let axis = e.axis.map(|a| a.name().to_string());
    let ax = axis.as_deref().unwrap_or_default();
    let names: Vec<&str> = e.motors.iter().map(|m| m.stepper.as_str()).collect();
    let names = names.join(", ");
    let (change, text) = match e.change {
        C::Enabled => (MotorChange::Enabled, format!("motors enabled: {names}")),
        C::Disabled => (MotorChange::Disabled, format!("motors released: {names}")),
        C::Homed => (MotorChange::Homed, format!("{ax} homed")),
        C::Unhomed => (MotorChange::Unhomed, format!("{ax} is not homed any more")),
        C::Faulted => (
            MotorChange::Faulted,
            format!("motors stopped by the fault: {names}"),
        ),
        C::Recovered => (
            MotorChange::Recovered,
            format!("motor positions read again: {names}"),
        ),
        C::DriverSetup => (MotorChange::DriverSetup, format!("drivers set up: {names}")),
    };
    let motors = e
        .motors
        .iter()
        .map(|m| MotorMark {
            name: m.stepper.clone(),
            usteps: m.usteps,
            reference_epoch: m.reference_epoch,
        })
        .collect();
    (
        text,
        MotorsEvent {
            change,
            axis,
            motors,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two callers of `refresh`: the later one publishes and sends first.
    #[test]
    fn events_keep_their_order_and_wait_for_their_state() {
        let at = kiseki_time::World::new(1).now();
        let ev = |axis| MotorEvent {
            at,
            change: kiseki_machine::MotorChange::Homed,
            axis: Some(axis),
            motors: Vec::new(),
        };
        use kiseki_config::Axis::{X, Y, Z};
        let mut q = MotorQueue::default();
        let early = q.mark();
        q.push(vec![ev(X)]);
        let a = q.mark();
        q.push(vec![ev(Y), ev(Z)]);
        let b = q.mark();
        // A look from before the first event sends none.
        assert_eq!(q.next(early), None);
        // The later caller sends what the earlier one took, too.
        let sent: Vec<_> = std::iter::from_fn(|| q.next(b)?.axis).collect();
        assert_eq!(sent, [X, Y, Z]);
        assert_eq!(q.next(a), None);
        q.push(vec![ev(X)]);
        assert_eq!(q.next(b), None);
        assert_eq!(q.next(q.mark()).unwrap().axis, Some(X));
    }
}
