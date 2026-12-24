// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Machine and job values as API types.

use kiseki_api::{DeviceState, FanState, HeaterState, JobStatus, MachineState};
use kiseki_gcode::job::JobState;
use kiseki_machine::{FanStatus, HeaterRun, HeaterStatus, State, Status};

/// A finite number, or `None` (JSON has no NaN).
fn finite(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

/// The word of a machine state in the object model (`machine.state`): the
/// one string per variant, so the schema's enum can be checked against the
/// variants that actually produce it.
pub(crate) fn machine_state_word(state: &State) -> &'static str {
    match state {
        State::Disconnected => "disconnected",
        State::Connected => "connected",
        State::Configured => "configured",
        State::Ready => "ready",
        State::Faulted(_) => "faulted",
        State::Shutdown => "shutdown",
    }
}

pub(crate) fn machine_state(s: &Status) -> MachineState {
    let reason = match &s.state {
        State::Faulted(r) => Some(r.clone()),
        _ => None,
    };
    let state = machine_state_word(&s.state);
    MachineState {
        state: state.into(),
        reason,
        homed: s.homed,
        position: s.position.map(|p| p.and_then(finite)),
        release_in_s: s.release_in.map(|d| d.as_secs_f64()),
        fault_released: s.fault_released,
        idle_timeout_s: s.idle_timeout.map(|d| d.as_secs_f64()),
        idle_release_in_s: s.idle_release_in.map(|d| d.as_secs_f64()),
        devices: s
            .devices
            .iter()
            .map(|d| DeviceState {
                name: d.name.clone(),
                board: d.board.clone(),
                link_failed: d.link_failed.clone(),
                drivers_unreleased: s.unreleased.contains(&d.name),
                image_id: d.image_id.known().map(|_| d.image_id.to_string()),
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
        control: Some(h.control.to_string()),
    }
}

pub(crate) fn fan(f: &FanStatus) -> FanState {
    FanState {
        name: f.name.clone(),
        duty: f.actual_duty(),
        set_duty: f.duty,
        heater: f.heater.clone(),
        forced: f.forced,
    }
}

/// Link counters of the machine's hub.
pub(crate) fn link(l: &kiseki_host::relay::LinkWriteStats) -> kiseki_api::LinkCounters {
    kiseki_api::LinkCounters {
        sent_messages: l.normal_written + l.prio_written,
        sent_bytes: l.normal_bytes,
        received_messages: l.rx_messages,
        received_bytes: l.rx_bytes,
    }
}

/// `a - b`, counter by counter (saturating).
pub(crate) fn link_delta(
    a: &kiseki_api::LinkCounters,
    b: &kiseki_api::LinkCounters,
) -> kiseki_api::LinkCounters {
    kiseki_api::LinkCounters {
        sent_messages: a.sent_messages.saturating_sub(b.sent_messages),
        sent_bytes: a.sent_bytes.saturating_sub(b.sent_bytes),
        received_messages: a.received_messages.saturating_sub(b.received_messages),
        received_bytes: a.received_bytes.saturating_sub(b.received_bytes),
    }
}

/// What a simulator adds to the diagnostics (from [`crate::Links::sim`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct SimDiag {
    /// The simulated toolhead, mm.
    pub toolhead: [f64; 3],
    /// Frames on the simulated CAN bus, if there is one.
    pub can_frames: Option<u64>,
}

/// The `diagnostics` object from a look at the machine.
pub(crate) fn diagnostics(s: &Status, sim: Option<SimDiag>) -> kiseki_api::Diagnostics {
    kiseki_api::Diagnostics {
        devices: s
            .devices
            .iter()
            .map(|d| kiseki_api::DeviceDiagnostics {
                name: d.name.clone(),
                clock_ppm: finite(d.ppm).unwrap_or(0.0),
                clock_uncertainty_us: finite(d.uncertainty.as_secs_f64() * 1e6).unwrap_or(0.0),
                clock_samples: d.samples as u64,
                link: link(&d.link),
            })
            .collect(),
        clock_samples: s.clock_samples,
        heaters: s
            .heaters
            .iter()
            .map(|h| kiseki_api::HeaterDiagnostics {
                name: h.name.clone(),
                c_per_code: h.resolution.and_then(finite),
            })
            .collect(),
        motor_position: s.motor_position.map(|p| p.and_then(finite)),
        mesh: s.mesh_readout.map(|r| kiseki_api::MeshCorrection {
            x: r.x,
            y: r.y,
            logical_z: r.logical_z,
            motor_z: r.motor_z,
            mesh: r.mesh,
            fade: r.fade,
        }),
        motors: s
            .motors
            .iter()
            .map(|m| kiseki_api::MotorDiagnostics {
                stepper: m.stepper.clone(),
                device: m.device.clone(),
                index: m.index,
                usteps: (!matches!(s.state, State::Faulted(_))).then_some(m.usteps),
                mm: m.mm,
            })
            .collect(),
        sim_toolhead: sim.map(|d| d.toolhead),
        can_bus: sim
            .and_then(|d| d.can_frames)
            .map(|frames| kiseki_api::CanBusDiagnostics { frames }),
    }
}

/// The heater hold summary (`HeaterHold`) over the run window: only
/// heaters with a non-zero target in the window and a reading.
pub(crate) fn holds(v: &[HeaterRun]) -> Vec<kiseki_api::HeaterHold> {
    v.iter()
        .filter(|h| h.touched && h.temp.is_some_and(f64::is_finite))
        .map(|h| kiseki_api::HeaterHold {
            name: h.name.clone(),
            target: h.hold.map(|x| x.target),
            min: h.hold.map(|x| x.min),
            max: h.hold.map(|x| x.max),
            samples: h.hold.map_or(0, |x| x.samples),
            earlier: h.earlier,
            settled_now: h.settled_now,
            temp: h.temp.and_then(finite),
            target_now: h.target,
        })
        .collect()
}

pub(crate) fn job_status(s: &kiseki_gcode::job::JobStatus, id: Option<String>) -> JobStatus {
    let reason = match &s.state {
        JobState::Failed(r) => Some(r.clone()),
        _ => None,
    };
    let state = s.state.word();
    JobStatus {
        name: s.name.clone(),
        state: state.into(),
        id,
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
        current_object: None,
        excluded_objects: Vec::new(),
        object_count: 0,
    }
}

/// [`job_status`] with the object fields filled from the job's objects.
pub(crate) fn job_status_objects(
    s: &kiseki_gcode::job::JobStatus,
    objects: &[kiseki_gcode::objects::ObjectView],
    id: Option<String>,
) -> JobStatus {
    let mut j = job_status(s, id);
    j.object_count = objects.len() as u32;
    j.current_object = objects
        .iter()
        .find(|o| o.current)
        .map(|o| o.info.name.clone());
    j.excluded_objects = objects
        .iter()
        .filter(|o| o.excluded)
        .map(|o| o.info.name.clone())
        .collect();
    j
}

/// The job status with the object fields from the cheap summary read.
pub(crate) fn job_status_summary(
    s: &kiseki_gcode::job::JobStatus,
    o: &kiseki_gcode::objects::ObjectSummary,
    id: Option<String>,
) -> JobStatus {
    let mut j = job_status(s, id);
    j.object_count = o.count as u32;
    j.current_object = o.current.clone();
    j.excluded_objects = o.excluded.clone();
    j
}

/// `job.objects`: the views as wire objects.
pub(crate) fn object_states(
    objects: &[kiseki_gcode::objects::ObjectView],
) -> Vec<kiseki_api::ObjectState> {
    objects
        .iter()
        .map(|o| kiseki_api::ObjectState {
            name: o.info.name.clone(),
            center: o.info.center,
            polygon: o.info.polygon.clone(),
            excluded: o.excluded,
            current: o.current,
        })
        .collect()
}

/// The job part of a telemetry snapshot (as the standalone `ks print` filled it before slice 6).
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
                output.push("  warning: nothing pulls this input (no board resistor, MCU pull none): an open contact floats and this reading means nothing".into());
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
        "probe at X{:.3} Y{:.3} (nozzle X{x} Y{y}, {} probe): bed z={:+.4} mm, samples {}, spread {:.4} mm",
        p.probe.0,
        p.probe.1,
        p.kind,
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
        kind: p.kind.as_str().into(),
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
            "held, not in force (an axis is not homed; homing Z discards it)"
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

type Saved = Result<std::path::PathBuf, String>;

/// Where a calibration was saved, or why not, as the API gives them.
fn saved(s: &Saved) -> (Option<String>, Option<String>) {
    match s {
        Ok(f) => (Some(f.display().to_string()), None),
        Err(e) => (None, Some(e.clone())),
    }
}

fn saved_text(heater: &str, s: &Saved) -> String {
    match s {
        Ok(f) => format!(
            "heater \"{heater}\" now runs with this, saved to {}",
            f.display()
        ),
        Err(e) => {
            format!(
                "NOT saved and not in force ({e}); heater \"{heater}\" runs as before. Measured"
            )
        }
    }
}

pub(crate) fn calibration(
    heater: &str,
    c: &kiseki_machine::Calibration,
) -> kiseki_api::HeaterCalibrateResult {
    let config_text = c.config_text();
    let (saved, not_saved) = saved(&c.saved);
    kiseki_api::HeaterCalibrateResult {
        heater: heater.into(),
        model: Some(kiseki_api::HeaterModel {
            gain: c.model.gain,
            time_constant: c.model.time_constant,
            dead_time: c.model.dead_time,
            fan_loss: c.model.fan_loss,
            ambient: c.model.ambient,
        }),
        rms: Some(c.rms),
        pid: None,
        seconds: c.seconds,
        samples: Some(c.samples as u64),
        output: vec![format!(
            "done in {:.0} s ({} samples, rms {:.3} °C/s); {}:\n    {config_text}",
            c.seconds,
            c.samples,
            c.rms,
            saved_text(heater, &c.saved)
        )],
        saved,
        not_saved,
        config_text,
    }
}

pub(crate) fn pid_calibration(
    heater: &str,
    c: &kiseki_machine::PidCalibration,
) -> kiseki_api::HeaterCalibrateResult {
    let gains = |g: &kiseki_machine::PidGains| kiseki_api::HeaterPidGains {
        kp: g.kp,
        ki: g.ki,
        kd: g.kd,
    };
    let (tl, zn) = (c.relay.tyreus_luyben(), c.relay.ziegler_nichols());
    let config_text = kiseki_machine::pid_config_text(&tl);
    let (saved, not_saved) = saved(&c.saved);
    kiseki_api::HeaterCalibrateResult {
        heater: heater.into(),
        model: None,
        rms: None,
        pid: Some(kiseki_api::HeaterPid {
            gains: gains(&tl),
            ziegler_nichols: gains(&zn),
            period: c.relay.period,
            swing: c.relay.swing,
        }),
        seconds: c.seconds,
        samples: None,
        output: vec![
            format!(
                "more aggressive (Ziegler-Nichols: recovers sooner, overshoots more; `ks heater apply {heater} --aggressive` uses them):\n    {}",
                kiseki_machine::pid_config_text(&zn)
            ),
            format!(
                "done in {:.0} s (period {:.1} s, swing {:.1} °C); {}:\n    {config_text}",
                c.seconds,
                c.relay.period,
                c.relay.swing,
                saved_text(heater, &c.saved)
            ),
        ],
        saved,
        not_saved,
        config_text,
    }
}

/// The speed and flow factors as the API gives them (percent).
pub(crate) fn factors(f: kiseki_gcode::Factors) -> kiseki_api::FactorsState {
    kiseki_api::FactorsState {
        speed: f.speed,
        flow: f.flow,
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

/// The X and Y axis limits (`job.objects`).
pub(crate) fn bed(c: &kiseki_config::PrinterConfig) -> kiseki_api::BedRange {
    let a = |i: usize| c.axes.get(i).map_or([0.0, 0.0], |a| [a.min, a.max]);
    kiseki_api::BedRange { x: a(0), y: a(1) }
}

/// The new names of the overridden built-in commands, without the macros.
pub(crate) fn renamed(c: &kiseki_config::PrinterConfig) -> kiseki_config::macros::Macros {
    kiseki_config::macros::Macros {
        list: Vec::new(),
        renamed: c.macros.renamed.clone(),
    }
}

/// `macros.list`: the config's macros and its plugins' commands, by name.
pub(crate) fn macros(c: &kiseki_config::PrinterConfig) -> Vec<kiseki_api::MacroInfo> {
    let params = |ps: &[kiseki_config::macros::ParamDef]| -> Vec<kiseki_api::MacroParamInfo> {
        ps.iter()
            .map(|p| kiseki_api::MacroParamInfo {
                name: p.name.clone(),
                ty: p.ty.name().to_string(),
                default: p.default_text.clone(),
                min: p.min.map(|x| x.text()),
                max: p.max.map(|x| x.text()),
                required: p.required(),
                description: p.description.clone(),
            })
            .collect()
    };
    let mut v: Vec<_> = c
        .macros
        .list
        .iter()
        .map(|m| kiseki_api::MacroInfo {
            name: m.name.clone(),
            description: m.description.clone(),
            visible: m.visible,
            group: m.group.clone(),
            params: params(&m.params),
            plugin: None,
            during_job: false,
        })
        .collect();
    for p in &c.plugins {
        v.extend(p.manifest.commands.iter().map(|m| kiseki_api::MacroInfo {
            name: m.name.clone(),
            description: m.description.clone(),
            visible: m.visible,
            group: m.group.clone(),
            params: params(&m.params),
            plugin: Some(p.name.clone()),
            during_job: m.during_job,
        }));
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn axis_name(a: kiseki_config::Axis) -> String {
    a.name().to_string()
}

/// `resonance.check`'s figures.
pub(crate) fn resonance_check(
    c: &kiseki_machine::MeasureCheck,
) -> kiseki_api::ResonanceCheckResult {
    kiseki_api::ResonanceCheckResult {
        axis: axis_name(c.axis),
        accel: c.accel.clone(),
        device: c.device.clone(),
        sample_rate: c.sample_rate,
        band: [c.band.0, c.band.1],
        max_accel: c.max_accel,
        accel_per_hz: Some(c.accel_per_hz),
        glide_distance: Some(c.glide_distance),
        glide_accel: Some(c.glide_accel),
        peak_velocity: c.peak_velocity,
        travel: [c.travel.0, c.travel.1],
        start: c.start,
        duration_s: c.duration,
        segment_rate: c.segment_rate.0,
        segment_capacity: c.segment_rate.1,
        min_lobe_usteps: c.min_lobe_usteps,
        stream_s: c.stream_seconds,
        chip_id: c.chip_id,
    }
}

fn candidate(c: &kiseki_machine::resonance::Candidate, scv: f64) -> kiseki_api::ResonanceCandidate {
    kiseki_api::ResonanceCandidate {
        shaper: c.shaper.kind.name().to_string(),
        frequency: c.shaper.frequency,
        damping: c.shaper.damping,
        remaining: c.remaining,
        worst: c.worst,
        passes: c.passes,
        length_ms: c.length * 1e3,
        corner_cut_mm: c.corner_cut(scv),
        config_line: kiseki_machine::resonance::shaper_line(&c.shaper),
    }
}

fn pct(v: f64) -> String {
    if v < 0.01 {
        "<1 %".into()
    } else {
        format!("{:.0} %", v * 100.0)
    }
}

/// A finished measurement as the API gives it; `t_s` is when it ended,
/// `scv` the config's square-corner velocity, `date` the config comment's.
pub(crate) fn resonance_result(
    r: &kiseki_machine::MeasureResult,
    t_s: f64,
    scv: f64,
) -> kiseki_api::ResonanceResult {
    let a = &r.result;
    let axis = axis_name(a.axis);
    let candidates: Vec<_> = a.candidates.iter().map(|c| candidate(c, scv)).collect();
    let config_text = a.config_text(None);
    let warning = a.warning();
    // What is known of a predicted vibration. Of an estimate only the worst
    // case is given: the nominal figure is that of an ideal resonance.
    let left = |v: f64, worst: bool| {
        if a.unresolved && !a.by_magnitude {
            "not known".to_string()
        } else if !a.estimate {
            pct(v)
        } else if worst {
            format!("<{}", kiseki_machine::resonance::under(v))
        } else {
            "-".to_string()
        }
    };
    let not_clear = |m: &kiseki_machine::resonance::Mode| {
        m.clarity == kiseki_machine::resonance::Clarity::NotClear
    };
    let mut output = Vec::new();
    for m in &a.modes {
        let damping = if m.damping_unresolved() {
            "at most 0.02".to_string()
        } else {
            format!("{:.3}", m.damping)
        };
        output.push(format!(
            "{}: resonance {:.1} Hz, damping {damping}, peak gain {:.1}{}",
            axis.to_uppercase(),
            m.frequency,
            m.peak_gain,
            if not_clear(m) {
                " (frequency not clear)"
            } else {
                ""
            }
        ));
    }
    output.push(format!(
        "{:<4} {:>8} {:>8} {:>10} {:>10} {:>9} {:>9}",
        "type",
        "Hz",
        "damping",
        "remaining",
        format!("worst ±{:.0}%", a.tolerance * 100.0),
        "length",
        "corner"
    ));
    for (i, c) in candidates.iter().enumerate() {
        output.push(format!(
            "{:<4} {:>8.1} {:>8.2} {:>10} {:>10} {:>6.1} ms {:>6.3} mm{}",
            c.shaper,
            c.frequency,
            c.damping,
            left(c.remaining, false),
            left(c.worst, true),
            c.length_ms,
            c.corner_cut_mm,
            if i == a.suggested {
                "  <- suggested"
            } else {
                ""
            }
        ));
    }
    if a.unresolved && (a.by_magnitude || r.advice.is_none()) {
        output.push(if a.by_magnitude {
            "found from the height of the response alone, which cannot show a sensor that clips or a resonance above the range: the remaining vibration is not certain; check with a test print"
                .into()
        } else {
            a.why_not_clear()
        });
    } else if let Some(w) = &warning {
        output.push(format!("{w} Check with a test print."));
    }
    if a.flagged && !a.unresolved {
        output.push(
            "no shaper reaches the 10 % target: the one with the least worst case is suggested"
                .into(),
        );
    }
    output.extend(r.advice.clone());
    output.push(format!(
        "{} samples, {} lost, {} FIFO overflows, alignment within {:.1} ms, scale {:.2}",
        r.samples, r.lost, r.overflows, r.alignment_ms, a.orientation.scale
    ));
    output.extend(r.timing.lines());
    if a.by_magnitude && r.timing.trusted() {
        output.push(
            "the phase of the response did not fit (sample times that wander do that, and so does a sensor that clips): the resonances are fitted to its height alone"
                .into(),
        );
    }
    output.push(
        if a.unresolved {
            "not in force; as config text:".into()
        } else {
            format!(
                "not in force yet: `resonance apply {axis}` uses the suggested shaper and saves it. As config text:"
            )
        },
    );
    kiseki_api::ResonanceResult {
        axis,
        t_s,
        check: resonance_check(&r.check),
        modes: a
            .modes
            .iter()
            .map(|m| kiseki_api::ResonanceMode {
                frequency: m.frequency,
                damping: m.damping,
                peak_gain: m.peak_gain,
                damping_unresolved: m.damping_unresolved(),
                poorly_resolved: not_clear(m),
            })
            .collect(),
        candidates,
        suggested: a.suggested,
        flagged: a.flagged,
        unresolved: a.unresolved,
        warning,
        tolerance: a.tolerance,
        config_text,
        direction: a.orientation.direction,
        gain: a.orientation.gain,
        scale: a.orientation.scale,
        samples: r.samples as u64,
        lost: r.lost,
        overflows: r.overflows as u64,
        alignment_ms: r.alignment_ms,
        by_magnitude: a.by_magnitude,
        advice: r.advice.clone(),
        plot: resonance_plot(&a.plot),
        output,
    }
}

fn resonance_plot(p: &kiseki_machine::resonance::Plot) -> kiseki_api::ResonancePlot {
    kiseki_api::ResonancePlot {
        frequency: p.frequency.clone(),
        gain: p.gain.clone(),
        coherence: p.coherence.clone(),
        used: p.used.clone(),
        shaped: p.shaped.clone(),
    }
}

/// The response of a sweep without a result.
pub(crate) fn resonance_response(
    p: &kiseki_machine::resonance::Plot,
    r: &kiseki_machine::SweepRecording,
) -> kiseki_api::ResonanceResponse {
    let plot = resonance_plot(p);
    let mut output = kiseki_api::text::resonance_gain_lines(&plot);
    output.extend(r.timing.lines());
    kiseki_api::ResonanceResponse {
        band: [r.check.band.0, r.check.band.1],
        plot,
        output,
    }
}

/// `resonance.data`: rows of a sweep that ended at `t_s`.
pub(crate) fn resonance_data(
    t_s: f64,
    r: &kiseki_machine::SweepRecording,
    p: &kiseki_api::ResonanceDataParams,
) -> kiseki_api::ResonanceDataResult {
    let c = &r.check;
    let mut notes = vec![format!(
        "resonance sweep of {}: {} to {} Hz, {} mm/s² per Hz up to {} mm/s²{}, `{}` on `{}` at {} Hz",
        axis_name(c.axis).to_uppercase(),
        c.band.0,
        c.band.1,
        c.accel_per_hz,
        c.max_accel,
        kiseki_api::text::glide_text(Some(c.glide_distance), Some(c.glide_accel)),
        c.accel,
        c.device,
        c.sample_rate
    )];
    notes.extend(r.timing.lines());
    let round = |v: f64, k: f64| (v * k).round() / k;
    kiseki_api::ResonanceDataResult {
        axis: axis_name(c.axis),
        t_s,
        notes,
        columns: [
            "time_s",
            "commanded_mm_s2",
            "x_mm_s2",
            "y_mm_s2",
            "z_mm_s2",
            "fit_error_ms",
            "clock_error_ms",
        ]
        .map(String::from)
        .to_vec(),
        total: r.samples.len() as u64,
        from: p.from,
        rows: r
            .samples
            .iter()
            .skip(usize::try_from(p.from).unwrap_or(usize::MAX))
            .take(p.count.min(kiseki_api::RESONANCE_DATA_MAX) as usize)
            .map(|s| {
                vec![
                    round(s.t, 1e7),
                    round(s.commanded, 1e2),
                    round(s.accel[0], 1e2),
                    round(s.accel[1], 1e2),
                    round(s.accel[2], 1e2),
                    round(s.fit_ms, 1e4),
                    round(s.clock_ms, 1e4),
                ]
            })
            .collect(),
    }
}

/// `accel.record`'s summary of a recording (`id` given by the daemon).
pub(crate) fn accel_record(
    id: u64,
    r: &kiseki_machine::AccelRecording,
) -> kiseki_api::AccelRecordResult {
    let fit = |f: &kiseki_host::accel::AccelFit| kiseki_api::AccelFitInfo {
        period_ticks: f.period,
        rate_hz: f.rate_hz(r.tick_rate_hz),
        reads: f.reads as u64,
        late: f.late as u64,
        spread_ticks: f.spread,
        error_ticks: f.error,
        error_ms: f.error / r.tick_rate_hz * 1e3,
    };
    let us = |d: std::time::Duration| d.as_secs_f64() * 1e6;
    kiseki_api::AccelRecordResult {
        id,
        accel: r.accel.clone(),
        device: r.device.clone(),
        chip: r.kind.name().to_string(),
        chip_id: r.chip_id,
        rate_hz: r.rate_hz,
        range_g: r.range_g,
        seconds_asked: r.seconds_asked,
        seconds: r.seconds,
        tick_rate_hz: r.tick_rate_hz,
        end: r.end.clone(),
        samples: r.samples.len() as u64,
        reads: r.reads.len() as u64,
        batches: r.batches,
        statuses: r
            .statuses
            .iter()
            .map(|(s, n)| kiseki_api::AccelStatusCount {
                status: s.clone(),
                batches: *n,
            })
            .collect(),
        refused: r.refused,
        gaps: r.gaps.len() as u64,
        lost: r.lost(),
        device_dropped: r.device_dropped(),
        overflows: r.overflows.len() as u64,
        mean_g: r.stats.mean_g,
        rms_g: r.stats.rms_g,
        low_zero_bits: r.stats.low_zero_bits,
        raw_min: r.stats.raw_min,
        raw_max: r.stats.raw_max,
        fit: r.whole.as_ref().map(fit),
        stretches: r
            .stretches
            .iter()
            .map(|s| kiseki_api::AccelStretchInfo {
                from: s.from,
                to: s.to,
                samples: s.samples,
                fit: s.fit.as_ref().map(fit),
            })
            .collect(),
        clocks: r
            .clocks
            .iter()
            .map(|c| kiseki_api::AccelClockInfo {
                device: c.device.clone(),
                accel: c.accel,
                start_us: us(c.start),
                end_us: us(c.end),
                max_us: us(c.max),
                max_at_s: Some(c.max_at_s),
            })
            .collect(),
        align: Some(kiseki_api::AccelAlignInfo {
            bound_ms: r.align.bound_ms,
            fit_ms: r.align.fit_ms,
            clock_ms: r.align.clock_ms,
            motion_ms: r.align.motion_ms,
            motion_device: r.align.motion_device.clone(),
            stretch_from: r.align.stretch_from,
            limit_ms: kiseki_machine::ALIGN_MAX_MS,
        }),
    }
}

/// `accel.data`: rows `from..from + count` of one part of a recording.
pub(crate) fn accel_data(
    id: u64,
    r: &kiseki_machine::AccelRecording,
    p: &kiseki_api::AccelDataParams,
) -> Result<kiseki_api::AccelDataResult, String> {
    let n = p.count.min(kiseki_api::ACCEL_DATA_MAX) as usize;
    let from = usize::try_from(p.from).unwrap_or(usize::MAX);
    let mut out = kiseki_api::AccelDataResult {
        id,
        part: p.part.clone(),
        total: 0,
        from: p.from,
        samples: Vec::new(),
        reads: Vec::new(),
    };
    match p.part.as_str() {
        "samples" => {
            out.total = r.samples.len() as u64;
            out.samples = r
                .samples
                .iter()
                .skip(from)
                .take(n)
                .map(|s| kiseki_api::AccelSampleRow {
                    i: s.index,
                    t: s.tick,
                    x: s.raw[0],
                    y: s.raw[1],
                    z: s.raw[2],
                })
                .collect();
        }
        "reads" => {
            out.total = r.reads.len() as u64;
            out.reads = r
                .reads
                .iter()
                .skip(from)
                .take(n)
                .map(|x| kiseki_api::AccelReadRow {
                    i: x.index,
                    t: x.tick,
                    r: x.residual,
                    late: x.late,
                })
                .collect();
        }
        other => return Err(format!("accel.data: part `{other}`: give samples or reads")),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::machine_state_word;
    use kiseki_api::objects::{self, Kind};
    use kiseki_config::ShaperKind;
    use kiseki_gcode::job::JobState;
    use kiseki_machine::State;
    use std::collections::BTreeSet;

    /// A sweep of a 48 Hz head whose sensor flattens the peak a little: its
    /// frequency is clear, its shape not ideal. `glided`: after a trusted
    /// glide; else the same data are not clear.
    fn imperfect(glided: bool) -> kiseki_machine::MeasureResult {
        use kiseki_machine::resonance::{Options, Recording, analyse};
        const OVER: usize = 16;
        let (w, zeta) = (std::f64::consts::TAU * 48.0, 0.08);
        let h = 1.0 / (1600.0 * OVER as f64);
        let at = |t: f64| {
            let f = 5.0 + 2.0 * t;
            75.0 * f * (std::f64::consts::TAU * (5.0 * t + t * t)).sin()
        };
        let times: Vec<f64> = (0..100_000).map(|i| f64::from(i) / 1600.0).collect();
        let commanded: Vec<f64> = times.iter().map(|t| at(*t)).collect();
        // The head's place and speed against the motors'.
        let (mut x, mut v) = (0.0, 0.0);
        let mut head = Vec::new();
        for t in &times {
            head.push(-w * w * x - 2.0 * zeta * w * v);
            for j in 0..OVER {
                v += (-w * w * x - 2.0 * zeta * w * v - at(t + j as f64 * h)) * h;
                x += v * h;
            }
        }
        let top = 0.7 * head.iter().fold(0.0f64, |m, a| m.max(a.abs()));
        let accel: Vec<[f64; 3]> = head
            .iter()
            .map(|a| [a.clamp(-top, top), 0.0, 9806.65])
            .collect();
        let rec = Recording {
            times: &times,
            accel: &accel,
            commanded: &commanded,
        };
        let opts = Options::new(5.0, 130.0);
        let opts = if glided { opts.glided() } else { opts };
        let result = analyse(kiseki_config::Axis::X, &rec, &opts).unwrap();
        kiseki_machine::MeasureResult {
            check: kiseki_machine::MeasureCheck {
                axis: kiseki_config::Axis::X,
                accel: "a".into(),
                device: "d".into(),
                sample_rate: 1600,
                band: (5.0, 130.0),
                max_accel: 10_000.0,
                accel_per_hz: 75.0,
                glide_distance: 40.0,
                glide_accel: 400.0,
                peak_velocity: 0.0,
                travel: (0.0, 0.0),
                start: 0.0,
                duration: 62.5,
                segment_rate: (0.0, 0.0),
                min_lobe_usteps: 1.0,
                stream_seconds: 70,
                chip_id: None,
            },
            samples: times.len(),
            lost: 0,
            overflows: 0,
            alignment_ms: 0.5,
            timing: kiseki_machine::SweepTiming {
                align: kiseki_machine::AlignBound {
                    bound_ms: 0.5,
                    fit_ms: 0.5,
                    clock_ms: 0.0,
                    motion_ms: 0.0,
                    motion_device: None,
                    stretch_from: None,
                    worst: None,
                },
                device: "d".into(),
                worst: None,
                clock: None,
                motion: None,
                remedy: None,
            },
            result,
            advice: None,
        }
    }

    /// What `ks` prints of the two: of an estimate the worst case as a bound; no figure at all where the frequency is not clear.
    #[test]
    fn a_resonance_result_says_how_sure_it_is() {
        let r = super::resonance_result(&imperfect(true), 0.0, 5.0);
        let text = r.output.join("\n");
        let warning = kiseki_machine::resonance::ESTIMATE;
        assert_eq!(r.warning.as_deref(), Some(warning));
        assert!(!r.unresolved && !r.modes[0].poorly_resolved && r.tolerance == 0.10);
        assert_eq!(r.candidates[r.suggested].shaper, "mzv");
        assert!(text.contains(&format!("{warning} Check with a test print.")));
        // Of an estimate only the worst case, as a bound.
        let c = &r.candidates[r.suggested];
        let n = kiseki_machine::resonance::under(c.worst);
        let row = r
            .output
            .iter()
            .find(|l| l.ends_with("<- suggested"))
            .unwrap();
        let cells: Vec<&str> = row.split_whitespace().collect();
        assert!(text.contains("worst ±10%") && text.contains("resonance apply x"));
        assert_eq!(
            cells[3..6],
            ["-", &format!("<{}", n.split(' ').next().unwrap()), "%"],
            "{row}"
        );
        assert!(!text.contains('~'), "{text}");
        assert!(
            r.config_text
                .contains(&format!("probably under {n}: check"))
        );
        let r = super::resonance_result(&imperfect(false), 0.0, 5.0);
        let text = r.output.join("\n");
        assert!(r.unresolved && r.warning.is_none() && r.modes[0].poorly_resolved);
        assert!(text.contains("(frequency not clear)") && text.contains("not known"));
        assert!(
            text.contains("the resonance frequency is not clear: the strongest peak is near 4")
        );
        assert!(!text.contains("<1 %") && text.contains("not in force; as config text"));
    }

    /// The enum values the schema serves for a field.
    fn values(kind: Kind, path: &str) -> BTreeSet<String> {
        objects::kind_schema(kind)
            .fields
            .iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("{kind:?} has no field {path}"))
            .values
            .clone()
            .unwrap_or_else(|| panic!("{kind:?}.{path} has no enum"))
            .into_iter()
            .collect()
    }

    /// The enum lists in the schema cannot drift from the Rust values that
    /// produce them (review finding 6): every variant of the source enum is
    /// enumerated, and a new variant is a compile error that changes the
    /// set below.
    #[test]
    fn schema_enums_are_the_values_their_fields_produce() {
        let states = [
            State::Disconnected,
            State::Connected,
            State::Configured,
            State::Ready,
            State::Faulted("x".into()),
            State::Shutdown,
        ];
        let machine: BTreeSet<String> = states
            .iter()
            .map(|s| machine_state_word(s).to_string())
            .collect();
        assert_eq!(values(Kind::Machine, "state"), machine);

        let shaper: BTreeSet<String> = ShaperKind::ALL
            .iter()
            .map(|(k, _)| (*k).name().to_string())
            .chain(std::iter::once("none".to_string()))
            .collect();
        assert_eq!(values(Kind::Shaper, "x.type"), shaper);

        let jobs = [
            JobState::Idle,
            JobState::Running,
            JobState::Pausing,
            JobState::Paused,
            JobState::Cancelling,
            JobState::Done,
            JobState::Cancelled,
            JobState::Failed("x".into()),
        ];
        let job: BTreeSet<String> = jobs
            .iter()
            .map(|s| s.word().to_string())
            .chain(std::iter::once("none".to_string()))
            .collect();
        assert_eq!(values(Kind::Job, "state"), job);

        // `last_job`'s status state: the job words plus `interrupted`
        // (never resumed), not `none` (the status is null without a job).
        let report: BTreeSet<String> = jobs
            .iter()
            .map(|s| s.word().to_string())
            .chain(std::iter::once("interrupted".to_string()))
            .collect();
        assert_eq!(values(Kind::JobReport, "status.state"), report);

        let heater: BTreeSet<String> = [
            "bang-bang".to_string(),
            "model".to_string(),
            "pid".to_string(),
            "calibration".to_string(),
        ]
        .into_iter()
        .collect();
        assert_eq!(values(Kind::Heater, "control"), heater);
    }
}
