// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The daemon's part of a flash job (`setup.flash.start`): one job at a
//! time, run on the command thread so that nothing else touches a device
//! while it runs (no bring-up retry, no reload, no job).
//!
//! 1. **Intake** ([`intake_start`]): the slot is taken under the `live`
//!    lock unless a job prints or starts, a config file is being written
//!    or a flash job runs; a heater with a target or above
//!    [`setup_flash::HEATER_LIMIT_C`] in the last published look refuses
//!    it. From then on nothing else is queued (`busy`), no output action
//!    is taken, no config file is written, no job starts. The request
//!    waits in the command queue (phase `queued`).
//! 2. **Checking** (command thread): the device is matched against the
//!    config on disk ([`setup_flash::resolve`]), the heaters read from the
//!    machine itself, and the tool's dry run run again: its plan must be
//!    the one the user confirmed (`conflict` otherwise).
//! 3. **Ending the session** as `config.reload` does (calibration ended,
//!    every device halted, heaters off, motors released, the links
//!    closed). Every device must confirm it (each heater's
//!    zero duty sent, each motor's release answered); one that does not
//!    stops the flash, unless its link has failed and it is the device
//!    being flashed or carries no motor ([`session_end_refusal`]). Then the
//!    daemon gives up its locks on every device
//!    ([`crate::DeviceLocks::release`]): `ks-fw` claims the board itself.
//! 4. **Flashing**: under the `flash` lock, a cancel, an emergency stop
//!    or the daemon's stop taken until now ends the job `cancelled`;
//!    otherwise the phase becomes `flashing`, and from then on a cancel is
//!    refused and an emergency stop is told that the tool runs on. The
//!    record is written, the daemon's stop looked at once more (a stopping
//!    daemon starts no tool), then `ks-fw flash ... --yes` starts as a child;
//!    the request is answered with the job. Watched until it ends
//!    ([`setup_flash::watch`]).
//! 5. **Bringing up**: the config on disk is applied (`config.reload`'s
//!    path; the same config is brought up again when unchanged or broken)
//!    and the device's build compared. The
//!    bring-up claims the devices again.
//!
//! Cancel ([`intake_cancel`]) is taken in phases 1 to 3 only; an
//! emergency stop or a daemon shutdown before the tool starts cancels the
//! job the same way, and the shutdown kills a dry run that runs. Once the
//! tool runs the daemon does not stop it but at its time limit. A daemon
//! that stops leaves it alone: under the shipped systemd unit the stop
//! ends it too (the flash is interrupted); where it survives, the next
//! start follows it ([`adopt`]).

use super::*;
use crate::setup_flash::{self, Found, LogTail, Proc, Record, Watched};
use kiseki_api::setup::SetupCall;
use kiseki_api::setup_flash::{FlashBoard, FlashJob, FlashPhase, FlashStartParams, FlashState};

/// How long a flash waits for the ended session's links to let go of
/// their device locks.
const LOCK_RELEASE_LIMIT: Duration = Duration::from_secs(5);

/// Why the heaters of a running session forbid a flash, if they do: a
/// target, a reading above [`setup_flash::HEATER_LIMIT_C`], or no reading
/// at all (a sensor fault or none yet: it cannot be told cool). With no
/// session there are no readings, and the check is not made: the daemon
/// drives no heater, Kiseki firmware turns its heaters off when it loses
/// the host, and the flash touches only the device it resets.
pub(super) fn heaters_refusal(heaters: &[kiseki_machine::HeaterStatus]) -> Option<String> {
    for h in heaters {
        if h.target > 0.0 {
            return Some(format!(
                "heater `{}` has a target of {:.0} C: turn it off first (a flash resets the board)",
                h.name, h.target
            ));
        }
        match h.temp {
            Some(t) if t.is_finite() => {
                if t > setup_flash::HEATER_LIMIT_C {
                    return Some(format!(
                        "heater `{}` reads {t:.0} C, above {:.0} C: let it cool first",
                        h.name,
                        setup_flash::HEATER_LIMIT_C
                    ));
                }
            }
            _ => {
                return Some(format!(
                    "heater `{}` has no reading: the daemon cannot tell that it is cool (wait for \
                     a reading; with a broken sensor, flash by hand)",
                    h.name
                ));
            }
        }
    }
    None
}

/// Why the session's end forbids the flash of `flashed`, if it does
/// (`None`: no report, the machine had already been shut down). Every
/// device must have confirmed the end. One that did not is accepted only
/// when its link has failed (nothing can be sent to it; it acts on its own
/// rules, `docs/thermal.md`: heaters off at once on link loss or within
/// 2.25 s by their command deadline, drivers released at its host-loss
/// timeout) **and** it is the device being flashed (the flash resets it)
/// or it carries no motor (what is left on it, fans and LEDs, holds no
/// heat or force). A device whose link works but did not answer, and an
/// unreachable device with motors (its drivers stay enabled until its
/// host-loss timeout, which a config may turn off), refuse.
///
/// Only a running session is asked. After such a refusal the bring-up may
/// fail on the same device, and a second flash then finds no session and
/// goes ahead: the device out of reach acts on its own rules as above, the
/// flash does not touch it, and `ks-fw` checks the drivers of the board it
/// flashes.
pub(super) fn session_end_refusal(
    ends: Option<&[kiseki_machine::DeviceEnd]>,
    flashed: &str,
) -> Option<String> {
    let Some(ends) = ends else {
        return Some(
            "the machine had already been shut down, so no device's confirmation was seen".into(),
        );
    };
    let mut why = Vec::new();
    for d in ends.iter().filter(|d| !d.confirmed()) {
        match &d.link_failed {
            None => why.push(format!(
                "device `{}` did not confirm it ({})",
                d.device,
                d.unconfirmed.join("; ")
            )),
            Some(_) if d.device == flashed || d.motors == 0 => {}
            Some(l) => why.push(format!(
                "device `{}` is out of reach (link failed: {l}) and carries {} motor{}, whose drivers \
                 stay enabled until its own host-loss timeout",
                d.device,
                d.motors,
                if d.motors == 1 { "" } else { "s" }
            )),
        }
    }
    (!why.is_empty()).then(|| why.join("; "))
}

fn refuse(s: &Shared, c: ClientId, id: u64, e: ApiError) {
    s.respond(c, Some(id), Err(e));
}

/// `setup.flash.start` at the intake: take the slot and queue it.
pub(super) fn intake_start(s: &Arc<Shared>, c: ClientId, id: u64, p: FlashStartParams) {
    if s.setup.is_none() {
        return refuse(
            s,
            c,
            id,
            ApiError::new(
                ErrorCode::Unavailable,
                "setup.flash.start: this daemon has no config file",
            ),
        );
    }
    if p.device.is_empty() || p.device.len() > 64 || p.plan_hash.len() > 64 {
        return refuse(
            s,
            c,
            id,
            ApiError::new(
                ErrorCode::BadRequest,
                "setup.flash.start: a device name and a plan_hash of at most 64 characters",
            ),
        );
    }
    // A tool that could not be stopped, or a record that names no process,
    // still holds the board (and the bring-up).
    if let Some(why) = s.flash_hold() {
        return refuse(
            s,
            c,
            id,
            ApiError::new(ErrorCode::Busy, format!("setup.flash.start: {why}")),
        );
    }
    let summary = s.quick_summary();
    let heaters = lock(&s.published)
        .snap
        .as_ref()
        .map(|x| x.status.heaters.clone())
        .unwrap_or_default();
    let estop_seq;
    {
        let mut l = lock(&s.live);
        if l.flash_busy {
            drop(l);
            let what = lock(&s.flash)
                .current(s.clock.now())
                .map_or_else(String::new, |j| format!(" ({} of `{}`)", j.id, j.device));
            return refuse(
                s,
                c,
                id,
                ApiError::new(
                    ErrorCode::Busy,
                    format!("a flash job runs{what}: one at a time"),
                ),
            );
        }
        if l.starting || l.job.is_some() {
            drop(l);
            return refuse(
                s,
                c,
                id,
                ApiError::state(
                    summary,
                    format!("setup.flash.start: not while {summary}: a flash resets the board"),
                ),
            );
        }
        if s.config_writing.load(Ordering::SeqCst) {
            drop(l);
            return refuse(
                s,
                c,
                id,
                ApiError::state(
                    summary,
                    "a config file is being written; start the flash again in a moment",
                ),
            );
        }
        if s.images_importing.load(Ordering::SeqCst) {
            drop(l);
            return refuse(
                s,
                c,
                id,
                ApiError::new(
                    ErrorCode::Busy,
                    "firmware images are being imported; start the flash again in a moment",
                ),
            );
        }
        // The published look is checked only while a session is up; the
        // command thread checks the machine itself again.
        if l.machine.is_some()
            && let Some(why) = heaters_refusal(&heaters)
        {
            drop(l);
            return refuse(
                s,
                c,
                id,
                ApiError::new(ErrorCode::Refused, format!("setup.flash.start: {why}")),
            );
        }
        l.flash_busy = true;
        estop_seq = l.estop_seq;
    }
    let job = lock(&s.flash).begin(&p.device, "", s.clock.now());
    let full = {
        let mut q = s.queue.lock();
        if q.items.len() >= QUEUE_BOUND {
            true
        } else {
            q.items.push_back(Queued {
                client: c,
                id,
                call: Call::Setup(SetupCall::FlashStart(p)),
                estop_seq,
            });
            false
        }
    };
    if full {
        lock(&s.flash).end(
            FlashState::Refused,
            FlashBoard::Untouched,
            "the command queue is full".into(),
            None,
            s.clock.now(),
        );
        lock(&s.live).flash_busy = false;
        return refuse(
            s,
            c,
            id,
            ApiError::new(
                ErrorCode::Busy,
                format!("the command queue is full ({QUEUE_BOUND})"),
            ),
        );
    }
    s.event(
        Level::Info,
        format!(
            "{}: flash of `{}` requested by client {}",
            job.id, job.device, c.0
        ),
    );
    s.queue.notify_all();
    s.kick();
}

/// `setup.flash.cancel`: taken while the job has not started its tool.
pub(super) fn intake_cancel(s: &Arc<Shared>, c: ClientId, id: u64, job_id: &str) {
    let now = s.clock.now();
    let r = {
        let mut f = lock(&s.flash);
        match f.current(now) {
            Some(j) if j.id == job_id && !j.state.ended() => {
                if j.phase.cancellable() && !f.cancel {
                    f.cancel = true;
                    f.phase(j.phase);
                    Ok(f.current(now))
                } else if f.cancel {
                    Err(ApiError::new(
                        ErrorCode::Refused,
                        format!("{job_id}: a cancel was already asked"),
                    ))
                } else {
                    Err(ApiError::new(
                        ErrorCode::Refused,
                        format!(
                            "{job_id}: not cancelled: ks-fw is starting or running (stopping it could leave \
                             the board half written); it ends by itself or at its time limit"
                        ),
                    ))
                }
            }
            _ => Err(ApiError::new(
                ErrorCode::NotFound,
                format!(
                    "no running flash job `{}`",
                    job_id.chars().take(64).collect::<String>()
                ),
            )),
        }
    };
    match r {
        Ok(j) => {
            s.event(
                Level::Info,
                format!("{job_id}: cancel asked by client {}", c.0),
            );
            s.queue.notify_all();
            s.respond_ok(c, id, &j);
        }
        Err(e) => refuse(s, c, id, e),
    }
}

/// Queued commands dropped unanswered by the command thread (an
/// emergency stop, `queue.clear`, the shutdown): a flash among them ends
/// cancelled and frees its slot.
pub(super) fn dropped(s: &Shared, dropped: &[Queued], why: &str) {
    if dropped
        .iter()
        .any(|q| matches!(q.call, Call::Setup(SetupCall::FlashStart(_))))
    {
        s.flash_end(
            FlashState::Cancelled,
            FlashBoard::Untouched,
            format!("cancelled before ks-fw started: {why}"),
            None,
        );
    }
}

impl Shared {
    /// Why a bring-up must wait: a flash an earlier daemon run started
    /// still runs (its tool holds the board), or a tool the daemon could
    /// not stop still lives.
    pub(super) fn flash_hold(&self) -> Option<String> {
        let mut f = lock(&self.flash);
        if let Some((pid, ticks)) = f.stuck {
            if setup_flash::alive(pid, ticks) {
                return Some(format!(
                    "ks-fw (pid {pid}) could not be stopped and still runs: the session comes up after it \
                     ends (if it does not, restart the printer's computer)"
                ));
            }
            // It has ended: its record goes, and the hold with it.
            f.stuck = None;
            if let Some(setup) = &self.setup {
                let dir = setup.data_dir().join(setup_flash::FLASH_DIR);
                let _ = std::fs::remove_file(setup_flash::record_path(&dir));
            }
        }
        if let Some(p) = f.held_by.clone() {
            if p.exists() {
                return Some(format!(
                    "a flash record ({}) names no process and the daemon cannot look for one: ks-fw may \
                     still run. The session comes up once the record is gone: remove it when no ks-fw runs \
                     (or restart the printer's computer)",
                    p.display()
                ));
            }
            f.held_by = None;
        }
        let j = f.job.as_ref()?;
        (j.adopted && !j.state.ended()).then(|| {
            format!(
                "`{}` is being flashed ({}, started before the daemon restarted): the session comes up after it",
                j.device, j.id
            )
        })
    }

    /// What an emergency stop means for the flash job, said in its event
    /// and in the job's log; `None` without a running job. Called after
    /// the latch: a job not yet `flashing` then sees the stop when it
    /// decides to start the tool, and ends cancelled.
    pub(super) fn flash_estop_note(&self, by: &str) -> Option<String> {
        let mut f = lock(&self.flash);
        let j = f.job.clone().filter(|j| !j.state.ended())?;
        let note = match j.phase {
            FlashPhase::Flashing => format!(
                "{} of `{}`: ks-fw runs on (an emergency stop does not stop it: that could leave the board \
                 half written); the session comes back halted",
                j.id, j.device
            ),
            FlashPhase::BringingUp | FlashPhase::Done => format!(
                "{} of `{}`: ks-fw is not running; the session comes back halted",
                j.id, j.device
            ),
            _ => format!("{} of `{}`: cancelled before ks-fw starts", j.id, j.device),
        };
        f.push_line(&format!("(the daemon: emergency stop by {by}: {note})"));
        Some(note)
    }

    /// Run the test hook for `at`, if one is set.
    fn run_flash_hook(&self, at: crate::core::FlashHookAt) {
        let h = lock(&self.flash_hooks)
            .iter()
            .find(|(a, _)| *a == at)
            .map(|(_, f)| f.clone());
        if let Some(h) = h {
            h();
        }
    }

    fn flash_phase(&self, p: FlashPhase) {
        lock(&self.flash).phase(p);
        self.kick();
    }

    /// The job ends: its slot is free again.
    fn flash_end(
        &self,
        state: FlashState,
        board: FlashBoard,
        message: String,
        exit: Option<i32>,
    ) -> Option<FlashJob> {
        let now = self.clock.now();
        let j = {
            let mut f = lock(&self.flash);
            f.end(state, board, message, exit, now);
            f.current(now)
        };
        lock(&self.live).flash_busy = false;
        if let Some(j) = &j {
            let level = match j.state {
                FlashState::Ok | FlashState::Cancelled => Level::Info,
                FlashState::Refused => Level::Warn,
                _ => Level::Error,
            };
            self.event(
                level,
                format!(
                    "{}: flash of `{}` {}: {}",
                    j.id,
                    j.device,
                    match j.state {
                        FlashState::Ok => "done",
                        FlashState::Refused => "refused",
                        FlashState::Cancelled => "cancelled",
                        FlashState::Bootloader => "left the board in its bootloader",
                        FlashState::Timeout => "stopped at its time limit",
                        FlashState::Unknown => "ended",
                        _ => "failed",
                    },
                    j.message.as_deref().unwrap_or("")
                ),
            );
        }
        self.kick();
        j
    }

    /// Cancelled before its tool ran: by `setup.flash.cancel`, an
    /// emergency stop or the shutdown.
    fn flash_cancelled(&self, estop_seq: u64) -> Option<&'static str> {
        Self::cancelled_in(
            &lock(&self.flash),
            || self.estopped_since(estop_seq),
            &self.stopping,
        )
    }

    fn cancelled_in(
        f: &setup_flash::Jobs,
        estopped: impl FnOnce() -> bool,
        stopping: &AtomicBool,
    ) -> Option<&'static str> {
        if f.cancel {
            Some("cancelled (setup.flash.cancel) before ks-fw started")
        } else if estopped() {
            Some("cancelled by an emergency stop before ks-fw started")
        } else if stopping.load(Ordering::SeqCst) {
            Some("the daemon is shutting down")
        } else {
            None
        }
    }

    /// The decision to start the tool, under the `flash` lock: a cancel,
    /// an emergency stop (its sequence is read under `live`, taken inside)
    /// or the daemon's stop taken until now wins (`Err`); otherwise the
    /// phase becomes `flashing` before the lock is released, so a cancel
    /// after this is refused and an emergency stop is told the tool runs.
    fn flash_commit(&self, estop_seq: u64) -> Result<(), &'static str> {
        let mut f = lock(&self.flash);
        if let Some(why) = Self::cancelled_in(&f, || self.estopped_since(estop_seq), &self.stopping)
        {
            return Err(why);
        }
        f.phase(FlashPhase::Flashing);
        Ok(())
    }
}

impl CommandThread {
    /// `setup.flash.start` on the command thread (the slot was taken at
    /// the intake).
    pub(super) fn flash_start(
        &mut self,
        client: ClientId,
        id: u64,
        p: FlashStartParams,
        estop_seq: u64,
    ) {
        let s = self.s.clone();
        // Ended before the tool ran: nothing was sent to the board.
        let end = |state: FlashState, e: ApiError| {
            s.flash_end(state, FlashBoard::Untouched, e.message.clone(), None);
            s.respond(client, Some(id), Err(e));
        };
        let Some(setup) = s.setup.clone() else {
            return end(
                FlashState::Refused,
                ApiError::new(ErrorCode::Unavailable, "no config file"),
            );
        };
        s.flash_phase(FlashPhase::Checking);
        if let Some(why) = s.flash_cancelled(estop_seq) {
            return end(
                FlashState::Cancelled,
                ApiError::new(ErrorCode::Cancelled, why),
            );
        }
        let (_, d, method) = match setup_flash::resolve(&setup, &p.device) {
            Ok(r) => r,
            Err(e) => return end(FlashState::Refused, e),
        };
        if let Some(j) = &mut lock(&s.flash).job {
            j.device = d.name.clone();
            j.method = method.clone();
        }
        // The machine itself, not the published look.
        if let Some(m) = s.machine() {
            let st = m.status();
            let busy = {
                let l = lock(&s.live);
                l.job.is_some() || l.starting
            };
            if busy {
                return end(
                    FlashState::Refused,
                    ApiError::state(
                        s.quick_summary(),
                        "setup.flash.start: a job started meanwhile",
                    ),
                );
            }
            if let Some(why) = heaters_refusal(&st.heaters) {
                return end(
                    FlashState::Refused,
                    ApiError::new(ErrorCode::Refused, format!("setup.flash.start: {why}")),
                );
            }
        }
        // The plan the user confirmed must still be the tool's. A daemon
        // stop kills the dry run at once.
        let stopping = || s.stopping.load(Ordering::SeqCst);
        match setup_flash::plan(&setup, &d.name, &s.clock, &stopping) {
            Err(e) if e.code == ErrorCode::Cancelled => return end(FlashState::Cancelled, e),
            Err(e) => return end(FlashState::Refused, e),
            Ok(pl) if !pl.ok => {
                return end(
                    FlashState::Refused,
                    ApiError::new(
                        ErrorCode::Refused,
                        format!(
                            "ks-fw's dry run failed (exit status {}): check again",
                            pl.exit.map_or("none".into(), |c| c.to_string())
                        ),
                    ),
                );
            }
            Ok(pl) if pl.plan_hash != p.plan_hash => {
                return end(
                    FlashState::Refused,
                    ApiError::new(
                        ErrorCode::Conflict,
                        "the plan changed since it was shown (the config, the image or the tool): check again",
                    ),
                );
            }
            Ok(_) => {}
        }
        if let Some(why) = s.flash_cancelled(estop_seq) {
            return end(
                FlashState::Cancelled,
                ApiError::new(ErrorCode::Cancelled, why),
            );
        }
        s.run_flash_hook(crate::core::FlashHookAt::SessionEnd);
        // The session ends as for a reload: an output action taken before
        // this is dropped, not set on the next machine.
        s.flash_phase(FlashPhase::EndingSession);
        s.recover_gen.fetch_add(1, Ordering::SeqCst);
        self.end_calibration(&format!("flash of `{}`", d.name));
        let teardown = if lock(&s.live).machine.is_some() {
            session_end_refusal(self.end_session_checked().as_deref(), &d.name)
        } else {
            None
        };
        lock(&s.live).last_error = Some(format!(
            "`{}` is being flashed from the Setup page: the session is down until the flash ends",
            d.name
        ));
        s.refresh(true, None);
        // A device that did not confirm the session's end: no flash
        // ([`session_end_refusal`] says which may be out of reach).
        if let Some(e) = teardown {
            s.flash_phase(FlashPhase::BringingUp);
            self.after_flash();
            return end(
                FlashState::Refused,
                ApiError::new(
                    ErrorCode::Refused,
                    format!(
                        "the session's end was not confirmed: {e}. ks-fw was not started, nothing was \
                         touched; check that device's link and power and try again, or flash by hand"
                    ),
                ),
            );
        }
        // ks-fw is another process and claims the board itself. The bring-up
        // after the flash takes the locks again.
        if let Some(Err(held)) = self
            .locks
            .as_ref()
            .map(|l| l.release(&s.clock, LOCK_RELEASE_LIMIT))
        {
            s.flash_phase(FlashPhase::BringingUp);
            self.after_flash();
            return end(
                FlashState::Refused,
                ApiError::new(
                    ErrorCode::Refused,
                    format!(
                        "the daemon could not let go of its devices (still locked: {}). ks-fw was not \
                         started, nothing was touched; try again, or stop the daemon and flash by hand",
                        held.join(", ")
                    ),
                ),
            );
        }
        s.run_flash_hook(crate::core::FlashHookAt::Commit);
        // The decision: from here on the tool starts, and a cancel or an
        // emergency stop is told so.
        if let Err(why) = s.flash_commit(estop_seq) {
            s.flash_phase(FlashPhase::BringingUp);
            self.after_flash();
            return end(
                FlashState::Cancelled,
                ApiError::new(ErrorCode::Cancelled, why),
            );
        }
        let host = setup.fw_host().cloned().unwrap_or_default();
        let job_id = lock(&s.flash)
            .job
            .as_ref()
            .map(|j| j.id.clone())
            .unwrap_or_default();
        let started_ms = setup_flash::wall_ms();
        let mut record = Record {
            id: job_id.clone(),
            device: d.name.clone(),
            method: method.clone(),
            pid: None,
            ticks: None,
            boot: setup_flash::boot_id(),
            started_ms,
            daemon_stopped: false,
            stuck: false,
        };
        // The record goes first: a daemon that stops from here on leaves
        // one, and the next start reports the flash whatever became of it.
        let started = setup_flash::flash_dir(&setup).and_then(|dir| {
            let tool = host
                .tool
                .clone()
                .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "the daemon has no ks-fw"))?;
            setup_flash::write_record(&dir, &record).map_err(|e| {
                ApiError::new(
                    ErrorCode::Io,
                    format!(
                        "the flash record could not be written ({e}): ks-fw was not started, so that a \
                         daemon restart cannot lose a flash"
                    ),
                )
            })?;
            s.run_flash_hook(crate::core::FlashHookAt::Spawn);
            // A daemon that is stopping starts no tool: under the shipped
            // unit, a ks-fw born after the stop's SIGTERM would never get
            // it, and run on until the unit's SIGKILL.
            if s.stopping.load(Ordering::SeqCst) {
                let _ = std::fs::remove_file(setup_flash::record_path(&dir));
                return Err(ApiError::new(
                    ErrorCode::Cancelled,
                    "the daemon is shutting down: ks-fw was not started",
                ));
            }
            let args = setup_flash::args(&setup, &d, false);
            let log = setup_flash::log_path(&dir);
            let child =
                setup_flash::spawn_job(&tool, &args, host.data.as_deref(), &log, Some(&job_id))
                    .map_err(|e| {
                        let _ = std::fs::remove_file(setup_flash::record_path(&dir));
                        ApiError::new(ErrorCode::Io, format!("{}: {e}", tool.display()))
                    })?;
            let shown: Vec<String> = std::iter::once(tool.display().to_string())
                .chain(args.iter().map(|a| a.to_string_lossy().into_owned()))
                .collect();
            Ok((dir, log, child, shown.join(" ")))
        });
        let (dir, log, child, shown) = match started {
            Ok(x) => x,
            Err(e) => {
                s.flash_phase(FlashPhase::BringingUp);
                self.after_flash();
                let state = if e.code == ErrorCode::Cancelled {
                    FlashState::Cancelled
                } else {
                    FlashState::Failed
                };
                return end(state, e);
            }
        };
        let pid = child.id();
        record.pid = Some(pid);
        record.ticks = setup_flash::start_ticks(pid);
        if record.ticks.is_none() {
            s.event(
                Level::Warn,
                format!(
                    "{job_id}: the start time of ks-fw (pid {pid}) could not be read: a daemon restart during the \
                     flash looks for it by its job id"
                ),
            );
        }
        if let Err(e) = setup_flash::write_record(&dir, &record) {
            s.event(
                Level::Warn,
                format!(
                    "{job_id}: the flash record could not be completed ({e}): a daemon restart during the flash \
                     looks for ks-fw by its job id"
                ),
            );
        }
        let job = {
            let mut f = lock(&s.flash);
            f.push_line(&format!("$ {shown}"));
            f.current(s.clock.now())
        };
        s.event(
            Level::Info,
            format!("{job_id}: ks-fw flash of `{}` started (pid {pid})", d.name),
        );
        s.respond(client, Some(id), to_value(&job));
        s.kick();
        #[cfg(feature = "test-hooks")]
        let deaf = s.flash_deaf.load(Ordering::SeqCst);
        #[cfg(not(feature = "test-hooks"))]
        let deaf = false;
        let mut proc = match (deaf, record.ticks) {
            #[cfg(feature = "test-hooks")]
            (true, Some(ticks)) => {
                // The child is left unreaped: a zombie reads as ended.
                drop(child);
                Proc::Deaf { pid, ticks }
            }
            _ => Proc::Own(child),
        };
        let mut tail = LogTail::new(log);
        let w = setup_flash::watch(
            &mut proc,
            &mut tail,
            &s.flash,
            &s.clock,
            host.flash.time_limit,
            host.flash.kill_grace,
            &stopping,
        );
        let last = lock(&s.flash).last_lines(8);
        let (state, board, mut message) = setup_flash::outcome(w, false, &last);
        if w == Watched::Detached {
            record.daemon_stopped = true;
            let _ = setup_flash::write_record(&dir, &record);
            {
                let mut f = lock(&s.flash);
                f.push_line(&format!("(the daemon: {message})"));
                if let Some(j) = &mut f.job {
                    j.message = Some(message.clone());
                }
            }
            s.event(Level::Warn, format!("{job_id}: {message}"));
            return;
        }
        let stuck = if w == Watched::Unstoppable {
            proc.ticks().map(|t| (pid, t))
        } else {
            None
        };
        if let Some((_, t)) = stuck {
            // The record stays while it lives: a daemon restart holds the
            // bring-up for it too.
            record.ticks = Some(t);
            record.stuck = true;
            if let Err(e) = setup_flash::write_record(&dir, &record) {
                s.event(
                    Level::Warn,
                    format!(
                        "{job_id}: the flash record could not be marked ({e}): a daemon restart will not hold \
                         the session for ks-fw (pid {pid})"
                    ),
                );
            }
            lock(&s.flash).stuck = stuck;
        } else {
            let _ = std::fs::remove_file(setup_flash::record_path(&dir));
        }
        let exit = match w {
            Watched::Exited(c) | Watched::TimedOut(c) => c,
            Watched::Unstoppable | Watched::Detached => None,
        };
        if state == FlashState::Ok
            && let Some(f) = &host.flash.on_flashed
        {
            f(&d.name);
        }
        s.flash_phase(FlashPhase::BringingUp);
        self.after_flash();
        let (matches, running) = after_status(&setup, &s, &d.name);
        match (state, matches) {
            (FlashState::Ok, Some(false)) => message.push_str(
                " The session came up, but the device reports another build than the config needs: check again.",
            ),
            (FlashState::Ok, None) => message.push_str(
                " The session did not come up (the daemon's last error says why).",
            ),
            _ => {}
        }
        if let Some(j) = &mut lock(&s.flash).job {
            j.matches = matches;
            j.running = running;
        }
        s.flash_end(state, board, message, exit);
        s.refresh(true, None);
    }

    /// After a flash (or a cancel past the session's end): the config on
    /// disk is applied, which brings the session up; the same config is
    /// brought up again when the file is unchanged or does not load.
    fn after_flash(&mut self) {
        if self.s.stopping.load(Ordering::SeqCst) {
            return;
        }
        lock(&self.s.live).last_error = None;
        let reloaded = self.loader.is_some()
            && self
                .reload()
                .ok()
                .and_then(|v| serde_json::from_value::<ReloadResult>(v).ok())
                .is_some_and(|r| r.outcome == ReloadOutcome::Reloaded);
        if !reloaded && self.cfg.is_some() && lock(&self.s.live).machine.is_none() {
            self.bring_up(false);
        }
        self.s.refresh(true, None);
    }
}

/// After the job: whether the device runs the build the config needs, and
/// the build it reported.
fn after_status(
    setup: &crate::setup::Setup,
    s: &Shared,
    device: &str,
) -> (Option<bool>, Option<String>) {
    crate::setup_firmware::status(setup, &s.fw_observed())
        .devices
        .into_iter()
        .find(|x| x.name == device)
        .map_or((None, None), |x| (x.matches, x.running))
}

/// At the daemon's start: a flash an earlier run left running is followed
/// (the bring-up waits for it, its time limit counted from the tool's own
/// start on the computer's uptime); one that ended meanwhile, never
/// started, or whose record does not read is reported; a tool that could
/// not be stopped, or a record that names no process when none can be
/// looked for, holds the bring-up. Returns the thread that follows it.
pub(super) fn adopt(s: &Arc<Shared>) -> Option<Joiner<()>> {
    let setup = s.setup.clone()?;
    let dir = setup.data_dir().join(setup_flash::FLASH_DIR);
    let (r, ended) = match setup_flash::adopt(&dir) {
        Found::None => return None,
        Found::Running(r) => (r, None),
        Found::Ended(r, why) => (r, Some(why)),
        Found::Unknown(r, why) => {
            let now = s.clock.now();
            let path = setup_flash::record_path(&dir);
            let mut f = lock(&s.flash);
            f.begin(&r.device, &r.method, now);
            if let Some(j) = &mut f.job {
                j.id = r.id.clone();
                j.adopted = true;
            }
            f.push_line("(the daemon restarted as it was starting ks-fw)");
            f.held_by = Some(path.clone());
            f.end(
                FlashState::Unknown,
                FlashBoard::Unknown,
                format!(
                    "{why}. The session stays down until {} is removed: remove it once no ks-fw runs. Until \
                     the firmware status says otherwise, treat the board as holding a partial image.",
                    path.display()
                ),
                None,
                now,
            );
            drop(f);
            s.event(
                Level::Warn,
                format!("{}: a flash of `{}` may still run ({why})", r.id, r.device),
            );
            return None;
        }
        Found::Unreadable(why) => {
            s.event(
                Level::Warn,
                format!(
                    "a flash record was left by an earlier daemon run but does not read ({why}): a flash may \
                     have been interrupted; check the firmware status, and flash again by hand if a device \
                     does not come up"
                ),
            );
            let _ = std::fs::remove_file(setup_flash::record_path(&dir));
            return None;
        }
    };
    let now = s.clock.now();
    {
        let mut f = lock(&s.flash);
        f.begin(&r.device, &r.method, now);
        if let Some(j) = &mut f.job {
            j.id = r.id.clone();
            j.adopted = true;
        }
        f.phase(FlashPhase::Flashing);
        f.push_line(&match r.pid {
            Some(pid) => format!("(the daemon restarted while this flash ran; ks-fw pid {pid})"),
            None => "(the daemon restarted as it was starting ks-fw)".to_string(),
        });
    }
    let mut tail = LogTail::new(setup_flash::log_path(&dir));
    if let Some(why) = ended {
        if r.pid.is_some() {
            tail.finish(&s.flash);
        }
        let _ = std::fs::remove_file(setup_flash::record_path(&dir));
        let mut f = lock(&s.flash);
        let last = f.last_lines(8);
        let (_, board, _) = setup_flash::outcome(Watched::Exited(None), true, &last);
        let partial = if board == FlashBoard::Unknown {
            " Until they say otherwise, treat the board as holding a partial image."
        } else {
            ""
        };
        f.end(
            FlashState::Unknown,
            board,
            format!(
                "{why}. How it ended is not known here: the log shows what ks-fw printed, and the firmware \
                 status shows what the device runs now.{partial}"
            ),
            None,
            now,
        );
        drop(f);
        s.event(
            Level::Warn,
            format!(
                "{}: a flash of `{}` was interrupted or ended while the daemon was stopped ({why}); see its log",
                r.id, r.device
            ),
        );
        return None;
    }
    // Running: the record names it (pid and start ticks, this boot).
    let (pid, ticks) = (r.pid.unwrap_or_default(), r.ticks.unwrap_or_default());
    // How long it has run, from its own start on the uptime clock; when
    // that cannot be read, it gets its whole limit from now.
    let ran = setup_flash::ran_for(ticks);
    {
        let mut f = lock(&s.flash);
        if let Some(ran) = ran {
            f.started = now.checked_sub(ran).or(Some(now));
        }
        if r.stuck {
            // A tool an earlier run could not stop: the bring-up waits
            // while it lives ([`Shared::flash_hold`]), the job is over.
            f.stuck = Some((pid, ticks));
            f.end(
                FlashState::Timeout,
                FlashBoard::Unknown,
                format!(
                    "ks-fw (pid {pid}) did not end within its time limit, nor after SIGTERM and SIGKILL, \
                     before the daemon restarted: the printer session stays down while it lives. If it does \
                     not end, restart the printer's computer. Until the firmware status says otherwise, \
                     treat the board as holding a partial image."
                ),
                None,
                now,
            );
        }
    }
    if r.stuck {
        s.event(
            Level::Warn,
            format!(
                "{}: ks-fw (pid {pid}) of a flash of `{}` could not be stopped and still runs: the session \
                 comes up after it ends",
                r.id, r.device
            ),
        );
        return None;
    }
    lock(&s.live).flash_busy = true;
    s.event(
        Level::Warn,
        format!(
            "{}: a flash of `{}` started before the daemon restarted still runs (pid {pid}): the session comes \
             up after it",
            r.id, r.device
        ),
    );
    let sh = s.clone();
    s.clock
        .spawn("daemon-flash", move || {
            let limit = setup.fw_host().map(|h| h.flash.clone()).unwrap_or_default();
            let mut proc = Proc::Adopted { pid, ticks };
            let stopping = || sh.stopping.load(Ordering::SeqCst);
            let w = setup_flash::watch(
                &mut proc,
                &mut tail,
                &sh.flash,
                &sh.clock,
                limit.time_limit.saturating_sub(ran.unwrap_or_default()),
                limit.kill_grace,
                &stopping,
            );
            if w == Watched::Detached {
                let mut rec = r.clone();
                rec.daemon_stopped = true;
                let _ = setup_flash::write_record(&dir, &rec);
                return;
            }
            if w == Watched::Unstoppable {
                let mut rec = r.clone();
                rec.stuck = true;
                let _ = setup_flash::write_record(&dir, &rec);
                lock(&sh.flash).stuck = Some((pid, ticks));
            } else {
                let _ = std::fs::remove_file(setup_flash::record_path(&dir));
            }
            let last = lock(&sh.flash).last_lines(8);
            let (state, board, message) = setup_flash::outcome(w, true, &last);
            sh.flash_end(state, board, message, None);
            // The bring-up retry opens the devices now.
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{heaters_refusal, session_end_refusal};
    use kiseki_machine::{DeviceEnd, HeaterStatus};

    fn end(device: &str, link_failed: bool, motors: usize, unconfirmed: &[&str]) -> DeviceEnd {
        DeviceEnd {
            device: device.into(),
            link_failed: link_failed.then(|| "far end closed".into()),
            motors,
            unconfirmed: unconfirmed.iter().map(|s| s.to_string()).collect(),
            release_error: None,
        }
    }

    /// Every device must confirm the session's end. One that did not is
    /// let through only when its link failed and it is the device being
    /// flashed or carries no motor; a device whose link works but did not
    /// answer refuses, whatever another device's link did.
    #[test]
    fn a_session_end_refuses_unless_every_device_confirmed_or_is_harmlessly_gone() {
        let ok = |d: &str| end(d, false, 2, &[]);
        assert_eq!(
            session_end_refusal(Some(&[ok("main"), ok("tool")]), "main"),
            None
        );
        // Gone, and it is the device being flashed: the flash resets it.
        assert_eq!(
            session_end_refusal(Some(&[end("main", true, 5, &[]), ok("tool")]), "main"),
            None
        );
        // Gone, carrying no motor: nothing left holds heat or force.
        assert_eq!(
            session_end_refusal(Some(&[ok("main"), end("probe", true, 0, &[])]), "main"),
            None
        );
        // Gone with motors, not the one flashed: its drivers stay enabled.
        let r =
            session_end_refusal(Some(&[ok("main"), end("tool", true, 1, &[])]), "main").unwrap();
        assert!(
            r.contains("`tool` is out of reach") && r.contains("1 motor,"),
            "{r}"
        );
        // Reachable but silent, the flashed device or another.
        let silent = end(
            "main",
            false,
            5,
            &["motor `z`: release not confirmed (timeout)"],
        );
        let r = session_end_refusal(Some(&[silent]), "main").unwrap();
        assert!(r.contains("`main` did not confirm it (motor `z`"), "{r}");
        let heater = end(
            "tool",
            false,
            0,
            &["heater `hotend`: zero duty not sent (timeout)"],
        );
        let r = session_end_refusal(Some(&[ok("main"), heater]), "main").unwrap();
        assert!(r.contains("`tool` did not confirm"), "{r}");
        // A failed link earlier in the list does not hide a silent device.
        let r = session_end_refusal(
            Some(&[
                end("tool", true, 0, &[]),
                end(
                    "main",
                    false,
                    5,
                    &["motor `x`: release not confirmed (timeout)"],
                ),
            ]),
            "tool",
        )
        .unwrap();
        assert!(r.contains("`main` did not confirm"), "{r}");
        assert!(!r.contains("`tool`"), "{r}");
        // No report (the machine had already been shut down): refused.
        assert!(session_end_refusal(None, "main").is_some());
    }

    fn h(name: &str, temp: Option<f64>, target: f64) -> HeaterStatus {
        HeaterStatus {
            name: name.into(),
            temp,
            target,
            duty: 0.0,
            resolution: None,
            control: "pid",
            hold: None,
        }
    }

    /// In a running session every heater must read cool with no target: a
    /// heater with no reading (a sensor fault, none yet, NaN) cannot be
    /// told cool and refuses.
    #[test]
    fn a_heater_with_no_reading_refuses_a_flash() {
        assert_eq!(heaters_refusal(&[h("bed", Some(24.0), 0.0)]), None);
        for t in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            let r = heaters_refusal(&[h("bed", Some(24.0), 0.0), h("hotend", t, 0.0)]).unwrap();
            assert!(r.contains("`hotend` has no reading"), "{t:?}: {r}");
            assert!(r.contains("cannot tell that it is cool"), "{r}");
        }
        assert!(
            heaters_refusal(&[h("hotend", Some(51.0), 0.0)])
                .unwrap()
                .contains("above 50 C")
        );
        assert!(
            heaters_refusal(&[h("hotend", Some(20.0), 200.0)])
                .unwrap()
                .contains("has a target")
        );
    }
}
