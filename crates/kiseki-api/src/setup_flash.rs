// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Flashing a device from the daemon: `setup.flash.plan` (the tool's own
//! dry run), `setup.flash.start` (the flash as a job: the session ends,
//! `ks-fw flash` runs as a child, the session comes back),
//! `setup.flash.job` (the job and its log, read from a line number on) and
//! `setup.flash.cancel` (only before the tool runs). One job at a time;
//! the job does not depend on the client that started it
//! (`docs/user/05-flashing.md`, "Flashing from the Setup page").

use serde::{Deserialize, Serialize};

/// The most log lines a job keeps (the oldest go first).
pub const FLASH_LOG_LINES: usize = 2000;

/// The longest log line kept, in bytes (longer ones are cut).
pub const FLASH_LOG_LINE: usize = 400;

/// `setup.flash.plan` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashPlanParams {
    /// A device of the printer config on disk.
    pub device: String,
}

/// `setup.flash.plan`'s result: what `ks-fw flash --dry-run` printed for
/// the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashPlan {
    /// The device.
    pub device: String,
    /// The method the tool chooses (`katapult-usb`, ...).
    pub method: String,
    /// The tool's output (standard output, then standard error), at most
    /// 64 KiB.
    pub plan: String,
    /// The dry run's exit status (`null`: it did not end by itself).
    pub exit: Option<i32>,
    /// The dry run succeeded: a start with `plan_hash` may go ahead.
    pub ok: bool,
    /// Identifies this plan: `setup.flash.start` is refused (`conflict`)
    /// when the tool's plan differs at the start.
    pub plan_hash: String,
}

/// `setup.flash.start` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashStartParams {
    /// A device of the printer config on disk.
    pub device: String,
    /// The `plan_hash` of the plan the user confirmed.
    pub plan_hash: String,
}

/// `setup.flash.job` parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashJobParams {
    /// The first log line wanted (the `next` of an earlier answer); `0` or
    /// absent: every line kept.
    #[serde(default)]
    pub since: u64,
}

/// `setup.flash.cancel` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashCancelParams {
    /// The job's id.
    pub job_id: String,
}

/// How a flash job stands. What it left the board in is
/// [`FlashJob::board`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashState {
    /// Accepted; the tool has not ended yet.
    Running,
    /// The tool flashed and checked the board (exit 0).
    Ok,
    /// The tool refused (exit 2), or the daemon refused at the start (then
    /// the job never ran the tool). Nothing was written; whether the board
    /// was reset first is [`FlashJob::board`].
    Refused,
    /// The tool failed (exit 1, another status, or ended by a signal): the
    /// exit status does not say how far it got; its log does.
    Failed,
    /// The tool left the board waiting in its bootloader (exit 3), possibly
    /// with a partial image: flash it again by hand with the command the
    /// log gives.
    Bootloader,
    /// The tool did not end within the time limit and was stopped (or
    /// could not be stopped).
    Timeout,
    /// Cancelled before the tool started.
    Cancelled,
    /// The daemon stopped or restarted while the tool ran: how it ended is
    /// not known to this daemon (its log and the device's firmware status
    /// tell).
    Unknown,
}

/// What an ended job left the board in, as far as the daemon can tell
/// (`docs/user/05-flashing.md`, "Flashing from the Setup page").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashBoard {
    /// Nothing was sent to the board: it runs what it ran before.
    Untouched,
    /// The board was asked to enter its bootloader, but nothing was
    /// written: its old image is intact. It may wait in its bootloader.
    NotWritten,
    /// The write started: the board waits in its bootloader and may hold a
    /// partial image.
    Partial,
    /// Not known how far the tool got: treat the board as holding a
    /// partial image until its log or the firmware status says otherwise.
    Unknown,
    /// Written, verified, and the board came back with the new build.
    Flashed,
}

impl FlashState {
    /// Whether the job has ended.
    pub fn ended(self) -> bool {
        self != FlashState::Running
    }
}

/// Where a running flash job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashPhase {
    /// Waiting for the daemon's command thread (behind a running
    /// command). Cancel: the job ends, nothing was done.
    Queued,
    /// The printer's state and the tool's plan are checked again. Cancel:
    /// the job ends before the session is touched.
    Checking,
    /// The device session ends (heaters off, motors released, devices
    /// closed). Cancel: the tool is not started and the session comes back.
    EndingSession,
    /// `ks-fw flash` runs. No cancel: it ends by itself or at the time
    /// limit.
    Flashing,
    /// The config is applied again and the devices are opened. No cancel.
    BringingUp,
    /// Ended.
    Done,
}

impl FlashPhase {
    /// Whether `setup.flash.cancel` is taken in this phase.
    pub fn cancellable(self) -> bool {
        matches!(
            self,
            FlashPhase::Queued | FlashPhase::Checking | FlashPhase::EndingSession
        )
    }
}

/// A flash job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlashJob {
    /// `flash-<run>-N`: `<run>` names the daemon run, N counts from 1 in
    /// it, so an id is never used twice (an adopted job keeps its own).
    pub id: String,
    /// The device.
    pub device: String,
    /// The method the tool chose for it.
    pub method: String,
    /// How it stands.
    pub state: FlashState,
    /// Where it is.
    pub phase: FlashPhase,
    /// `setup.flash.cancel` is taken now.
    pub cancellable: bool,
    /// Seconds since it was accepted (until it ended).
    pub elapsed_s: f64,
    /// The tool's exit status, when it ended by itself and this daemon
    /// saw it.
    pub exit: Option<i32>,
    /// What happened, one or two sentences, when it has ended (or why
    /// it waits).
    pub message: Option<String>,
    /// Started by an earlier run of the daemon (which stopped while the
    /// tool ran).
    pub adopted: bool,
    /// After the job: the device runs the build the config needs
    /// (`null`: not known, such as when the session did not come up).
    pub matches: Option<bool>,
    /// After the job: the build hash the device reported, if known.
    pub running: Option<String>,
    /// Once ended: what it left the board in (`null` while running).
    #[serde(default)]
    pub board: Option<FlashBoard>,
}

/// `setup.flash.job`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlashJobResult {
    /// The running job, or the last one; `null` when there was none since
    /// the daemon started.
    pub job: Option<FlashJob>,
    /// Log lines from `since` on (at most [`FLASH_LOG_LINES`]).
    pub lines: Vec<String>,
    /// The number of the line after the last one: the next `since`.
    pub next: u64,
    /// Lines before `lines` that are no longer kept (the buffer is
    /// bounded), counted from `since`; `0` when `since` is past `next`.
    pub dropped: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_round_trips() {
        let j = FlashJob {
            id: "flash-1".into(),
            device: "main".into(),
            method: "katapult-usb".into(),
            state: FlashState::Running,
            phase: FlashPhase::EndingSession,
            cancellable: true,
            elapsed_s: 1.5,
            exit: None,
            message: None,
            adopted: false,
            matches: None,
            running: None,
            board: Some(FlashBoard::NotWritten),
        };
        let v = serde_json::to_value(&j).unwrap();
        assert_eq!(v["state"], "running");
        assert_eq!(v["phase"], "ending-session");
        assert_eq!(v["board"], "not-written");
        assert_eq!(serde_json::from_value::<FlashJob>(v).unwrap(), j);
        assert!(FlashPhase::Checking.cancellable());
        assert!(!FlashPhase::Flashing.cancellable());
        assert!(!FlashPhase::BringingUp.cancellable());
        assert!(FlashState::Bootloader.ended() && !FlashState::Running.ended());
    }
}
