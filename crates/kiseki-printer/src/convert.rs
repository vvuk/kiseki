// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Machine and job values as API types.

use kiseki_api::{DeviceState, FanState, HeaterState, JobStatus, MachineState};
use kiseki_gcode::job::JobState;
use kiseki_machine::{FanStatus, HeaterStatus, State, Status};

/// A finite number, or `None` (JSON has no NaN).
fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

pub(crate) fn machine_state(s: &Status) -> MachineState {
    let (state, reason) = match &s.state {
        State::Disconnected => ("disconnected", None),
        State::Connected => ("connected", None),
        State::Configured => ("configured", None),
        State::Ready => ("ready", None),
        State::Faulted(r) => ("faulted", Some(r.clone())),
        State::Shutdown => ("shutdown", None),
    };
    MachineState {
        state: state.into(),
        reason,
        homed: s.homed,
        position: s.position.map(|p| p.and_then(finite)),
        release_in_s: s.release_in.map(|d| d.as_secs_f64()),
        fault_released: s.fault_released,
        devices: s
            .devices
            .iter()
            .map(|d| DeviceState {
                name: d.name.clone(),
                board: d.board.clone(),
                link_failed: d.link_failed.clone(),
            })
            .collect(),
        lock_hold_max_s: 0.0,
    }
}

pub(crate) fn heater(h: &HeaterStatus) -> HeaterState {
    HeaterState {
        name: h.name.clone(),
        temp: h.temp.and_then(finite),
        target: h.target,
        duty: h.duty,
    }
}

pub(crate) fn fan(f: &FanStatus) -> FanState {
    FanState {
        name: f.name.clone(),
        duty: f.duty,
    }
}

pub(crate) fn job_status(s: &kiseki_gcode::job::JobStatus) -> JobStatus {
    let (state, reason) = match &s.state {
        JobState::Idle => ("idle", None),
        JobState::Running => ("running", None),
        JobState::Pausing => ("pausing", None),
        JobState::Paused => ("paused", None),
        JobState::Cancelling => ("cancelling", None),
        JobState::Done => ("done", None),
        JobState::Cancelled => ("cancelled", None),
        JobState::Failed(r) => ("failed", Some(r.clone())),
    };
    JobStatus {
        name: s.name.clone(),
        state: state.into(),
        reason,
        line: s.done.lines as u64,
        read_line: s.read.lines as u64,
        total_lines: s.total_lines.map(|n| n as u64),
        bytes: s.done.bytes,
        total_bytes: s.total_bytes,
        layer: s.done.layer,
        progress: s.fraction().and_then(finite),
        z_mm: s.z.and_then(finite),
        elapsed_s: s.elapsed.as_secs_f64(),
        paused_s: s.paused.as_secs_f64(),
        remaining_s: s.remaining.map(|r| r.as_secs_f64()),
        waiting: s.waiting.clone(),
    }
}

/// The job part of a telemetry snapshot (as `kiseki-cli print` fills it).
pub(crate) fn job_telemetry(
    s: &kiseki_gcode::job::JobStatus,
) -> kiseki_machine::telemetry::JobSnap {
    kiseki_machine::telemetry::JobSnap {
        name: s.name.clone(),
        state: s.state.to_string(),
        line: s.done.lines as u64,
        total_lines: s.total_lines.map(|t| t as u64),
        layer: s.done.layer,
        progress: s.fraction(),
        z_mm: s.z,
        elapsed_s: s.elapsed.as_secs_f64(),
        paused_s: s.paused.as_secs_f64(),
        remaining_s: s.remaining.map(|r| r.as_secs_f64()),
        waiting: s.waiting.clone(),
    }
}
