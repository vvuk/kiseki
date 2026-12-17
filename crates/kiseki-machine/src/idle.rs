//! The idle timeout (`machine { idle-timeout }`, default off; user
//! decisions 2026-12-02 and 2026-12-16): once the machine has been idle
//! for the configured time, the motors are released and every heater and
//! free fan (no heater link, no `with-motors` or `cool` rule) is turned
//! off, as `M84` and a job's end do.
//!
//! Idle means no command and no job: no [`BusyHold`] held (front ends hold
//! one for each command they run and for a whole job, paused included; the
//! machine's own long operations, which may run with the machine lock
//! free, hold one themselves: temperature waits, heater calibration,
//! homing, probing, Z tilt, bed mesh, the eddy calibration steps,
//! resonance measurement, accelerometer recording, single moves), no heater
//! calibration running, no machine operation started since the last look
//! ([`Activity::touch`], every operation start and every direct heater,
//! fan or LED set), the print-time queue drained (a dwell included) and
//! nothing streaming. The clock starts when the last of these ended. A
//! heater at its target and an open eddy calibration session with nothing
//! running are idle; the release closes the session as any release does.
//!
//! Checked by the background service loop only (it runs when no
//! operation holds the machine lock), never from inside an operation.
//! See docs/host-architecture.md "Idle timeout".

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::machine::{Inner, State};

/// What the front ends and the machine's own operations tell the idle
/// timer, without the machine lock.
#[derive(Debug, Default)]
pub(crate) struct Activity {
    /// Holds alive ([`BusyHold`]).
    busy: AtomicUsize,
    /// Advances at every activity (a hold taken or dropped, an operation
    /// start, a direct set): the timer restarts when it moved.
    seq: AtomicU64,
    /// Idle releases done ([`crate::Machine::idle_releases`]).
    releases: AtomicU64,
}

impl Activity {
    /// Something acted on the machine now: the idle clock restarts.
    pub(crate) fn touch(&self) {
        self.seq.fetch_add(1, Ordering::SeqCst);
    }

    /// Idle releases done since start.
    pub(crate) fn releases(&self) -> u64 {
        self.releases.load(Ordering::SeqCst)
    }

    fn look(&self) -> (bool, u64) {
        (
            self.busy.load(Ordering::SeqCst) > 0,
            self.seq.load(Ordering::SeqCst),
        )
    }
}

/// The machine is busy while this is held ([`Machine::hold_busy`]): a
/// command running (a temperature wait included) or a job, running or
/// paused. Dropping it ends the activity; the idle clock starts then.
///
/// [`Machine::hold_busy`]: crate::Machine::hold_busy
#[derive(Debug)]
pub struct BusyHold(Arc<Activity>);

impl BusyHold {
    pub(crate) fn new(a: &Arc<Activity>) -> BusyHold {
        a.busy.fetch_add(1, Ordering::SeqCst);
        a.touch();
        BusyHold(a.clone())
    }
}

/// Another hold on the same machine (the machine stays busy until both
/// are dropped).
impl Clone for BusyHold {
    fn clone(&self) -> BusyHold {
        BusyHold::new(&self.0)
    }
}

impl Drop for BusyHold {
    fn drop(&mut self) {
        self.0.touch();
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The idle timer's state (in the machine lock).
#[derive(Debug, Default)]
pub(crate) struct IdleTimer {
    /// [`Activity::seq`] at the last look.
    seen: u64,
    /// Idle since (the first look that found the machine idle after the
    /// last activity); `None` while busy.
    since: Option<Instant>,
    /// The timeout fired in this idle stretch (it fires once per stretch).
    fired: bool,
    /// When the last idle release ran (for the status and the daemon's
    /// event): set only once the motors' release is confirmed.
    pub released_at: Option<Instant>,
    /// What the last idle release could not switch off (heaters whose
    /// zero duty was not sent), for the daemon's event.
    pub release_errors: Vec<String>,
}

impl Inner {
    /// Whether the machine is idle now (see the module doc), as far as the
    /// machine knows: no hold, no activity since the last look, the queue
    /// drained, nothing streaming, in a state the timeout applies to.
    fn idle_now(&self, busy: bool, seq: u64) -> bool {
        if busy
            || seq != self.idle.seen
            || self.engine.running()
            || self.peripherals.calibrating.is_some()
        {
            return false;
        }
        if !matches!(
            self.state,
            State::Connected | State::Configured | State::Ready
        ) {
            return false;
        }
        let q = self.queue.lock();
        q.idle && q.pending.is_empty()
    }

    /// When the idle timeout fires if nothing happens before (`None`: off,
    /// busy, it already fired in this idle stretch, or nothing is on that
    /// it would switch off).
    pub(crate) fn idle_at(&self) -> Option<Instant> {
        let t = self.cfg.machine.idle_timeout?;
        let (busy, seq) = self.activity.look();
        if self.idle.fired || busy || seq != self.idle.seen || !self.idle_anything_on() {
            return None;
        }
        self.idle.since.map(|s| s + t)
    }

    /// One look of the background service loop: start, restart or stop
    /// the idle clock, and release once it ran out.
    pub(crate) fn idle_check(&mut self) {
        let Some(t) = self.cfg.machine.idle_timeout else {
            return;
        };
        let now = self.clock().now();
        let (busy, seq) = self.activity.look();
        let idle = self.idle_now(busy, seq);
        self.idle.seen = seq;
        if !idle {
            self.idle.since = None;
            self.idle.fired = false;
            return;
        }
        let since = *self.idle.since.get_or_insert(now);
        if self.idle.fired || now < since + t {
            return;
        }
        self.idle.fired = true;
        self.idle_release(t);
    }

    /// Something to switch off: motors energised, a heater target, a free
    /// fan running, a calibration session open.
    fn idle_anything_on(&self) -> bool {
        let motors = matches!(self.state, State::Ready)
            || (matches!(self.state, State::Configured)
                && self.peripherals.motor_on.iter().any(|m| m.1));
        motors
            || self.peripherals.heaters.iter().any(|h| h.target > 0.0)
            || self
                .peripherals
                .fans
                .iter()
                .any(|f| free_fan(&f.cfg) && f.duty > 0.0)
            || self
                .eddy_probe
                .as_ref()
                .is_some_and(|p| p.session.is_some())
    }

    /// The release: the calibration session closed, every heater off,
    /// every free fan off, the motors released and homing lost (Ready ->
    /// Configured), as `M84` and a job's end do. A device that does not
    /// confirm its motors' release faults the machine (the heaters are off
    /// by then; the faulted release retries); that release is not recorded
    /// as done (the fault reason names the idle timeout).
    fn idle_release(&mut self, t: Duration) {
        if !self.idle_anything_on() {
            return;
        }
        let now = self.clock().now();
        self.eddy_probe_cal_abort();
        let heat_errs = self.heaters_off_checked();
        for f in &mut self.peripherals.fans {
            if free_fan(&f.cfg) {
                f.duty = 0.0;
            }
        }
        let motors = if matches!(self.state, State::Configured | State::Ready) {
            self.release_all()
        } else {
            Ok(())
        };
        // Whatever the motors' outcome, they may be released: a caller's
        // retraction state starts over.
        self.activity.releases.fetch_add(1, Ordering::SeqCst);
        if let Err((d, e)) = motors {
            self.fault(format!(
                "idle timeout ({t:?}): device `{d}` did not release its motors: {e}"
            ));
            return;
        }
        self.homed = [false; 3];
        if matches!(self.state, State::Ready) {
            self.state = State::Configured;
        }
        note!("machine: idle for {t:?}: motors released, heaters and free fans off");
        for e in &heat_errs {
            note!("machine: idle release: {e}");
        }
        self.idle.release_errors = heat_errs;
        self.idle.released_at = Some(now);
    }
}

/// A fan the user sets (no heater link, no `with-motors` or `cool` rule):
/// the ones a job's end and the idle release turn off.
fn free_fan(f: &kiseki_config::FanConfig) -> bool {
    f.heater.is_none() && f.bound().is_none()
}
