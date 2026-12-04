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

/// The job part of a telemetry snapshot (as the standalone `kiseki-cli print` filled it before slice 6).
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

pub(crate) fn sensor(t: &kiseki_machine::SensorStatus) -> kiseki_api::SensorState {
    kiseki_api::SensorState {
        name: t.name.clone(),
        temp: t.temp.and_then(finite),
        fault: t.fault.clone(),
    }
}

/// `led`s, then `neopixel` chains.
pub(crate) fn leds(s: &Status) -> Vec<kiseki_api::LedState> {
    let leds = s.leds.iter().map(|l| kiseki_api::LedState {
        name: l.name.clone(),
        kind: "led".into(),
        brightness: Some(l.brightness),
        colors: Vec::new(),
    });
    let pixels = s.neopixels.iter().map(|n| kiseki_api::LedState {
        name: n.name.clone(),
        kind: "neopixel".into(),
        brightness: None,
        colors: n.colors.clone(),
    });
    leds.chain(pixels).collect()
}

/// The `endstops` text of the standalone CLI, one entry per endstop.
pub(crate) fn endstops(v: &[kiseki_machine::EndstopStatus]) -> kiseki_api::EndstopsResult {
    let mut output = Vec::new();
    let endstops = v
        .iter()
        .map(|e| {
            output.push(format!(
                "endstop {} ({}:{}, MCU pull {}{}, board pull {}): {} -> {}",
                e.axis,
                e.device,
                e.input,
                e.pull.as_str(),
                if e.pull_from_config {
                    ""
                } else {
                    " (board default)"
                },
                e.external_pull.as_str(),
                if e.level_high { "high" } else { "low" },
                if e.triggered { "TRIGGERED" } else { "open" }
            ));
            if e.floating {
                output.push("  WARNING: nothing pulls this input (no board resistor, MCU pull none): an open contact floats and this reading means nothing".into());
            }
            kiseki_api::EndstopState {
                axis: e.axis.to_string().to_ascii_lowercase(),
                device: e.device.clone(),
                input: e.input.clone(),
                pull: e.pull.as_str().into(),
                pull_from_config: e.pull_from_config,
                external_pull: e.external_pull.as_str().into(),
                floating: e.floating,
                level_high: e.level_high,
                triggered: e.triggered,
            }
        })
        .collect();
    kiseki_api::EndstopsResult { endstops, output }
}

pub(crate) fn probe_at(
    x: f64,
    y: f64,
    p: &kiseki_machine::PointProbe,
    machine: String,
) -> kiseki_api::ProbeAtResult {
    let text = format!(
        "probe at X{:.3} Y{:.3} (nozzle X{x} Y{y}): z={:.4} mm, samples {}, spread {:.4} mm",
        p.probe.0,
        p.probe.1,
        p.z,
        p.samples
            .iter()
            .map(|v| format!("{v:.4}"))
            .collect::<Vec<_>>()
            .join(" "),
        p.spread
    );
    kiseki_api::ProbeAtResult {
        nozzle: [p.nozzle.0, p.nozzle.1],
        probe: [p.probe.0, p.probe.1],
        z: p.z,
        samples: p.samples.clone(),
        spread: p.spread,
        output: vec![text],
        machine,
    }
}

pub(crate) fn mesh(m: &kiseki_machine::BedMesh, active: bool) -> kiseki_api::MeshState {
    let nx = m.count.0.max(1);
    let mut text: Vec<String> = m.dump().lines().map(String::from).collect();
    text.push(
        if active {
            "in force"
        } else {
            "held, NOT in force (an axis is not homed; homing Z discards it)"
        }
        .into(),
    );
    kiseki_api::MeshState {
        min: [m.min.0, m.min.1],
        max: [m.max.0, m.max.1],
        count: [m.count.0 as u32, m.count.1 as u32],
        z: m.z.chunks(nx).map(<[f64]>::to_vec).collect(),
        reference: [m.reference.0, m.reference.1],
        shift: m.shift,
        fade: [m.fade.0, m.fade.1],
        stats: kiseki_api::MeshStatsState {
            min: m.stats.min,
            max: m.stats.max,
            range: m.stats.range,
            rms_from_plane: m.stats.rms_from_plane,
            mean: m.stats.mean,
        },
        active,
        text,
    }
}

pub(crate) fn calibration(
    heater: &str,
    fan: Option<&str>,
    c: &kiseki_machine::Calibration,
) -> kiseki_api::HeaterCalibrateResult {
    let config_text = c.config_text(fan);
    kiseki_api::HeaterCalibrateResult {
        heater: heater.into(),
        model: kiseki_api::HeaterModel {
            gain: c.model.gain,
            time_constant: c.model.time_constant,
            dead_time: c.model.dead_time,
            fan_loss: c.model.fan_loss,
            ambient: c.model.ambient,
        },
        rms: c.rms,
        seconds: c.seconds,
        samples: c.samples as u64,
        output: vec![format!(
            "done in {:.0} s ({} samples, rms {:.3} °C/s); put this in heater \"{heater}\":\n    {config_text}",
            c.seconds, c.samples, c.rms
        )],
        config_text,
    }
}

/// The live G-code offset as the API gives it.
pub(crate) fn gcode_offset(u: [f64; 3]) -> kiseki_api::GcodeOffsetState {
    kiseki_api::GcodeOffsetState {
        x: u[0],
        y: u[1],
        z: u[2],
    }
}
