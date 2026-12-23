// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Plain-text renderings of API values for terminals: the one-shot
//! `ks-printer run` progress line and `ks` (status, temps,
//! job lines, events, batches). Pure formatting, no I/O.

use crate::{
    BatchFailure, BatchStats, Event, HeaterHold, HeaterState, JobStatus, Level, LinkCounters,
    MeshCorrection, StateDoc,
};
use std::fmt::Write;

/// `H:MM:SS` of a number of seconds (negative counts as 0).
pub fn hms(secs: f64) -> String {
    let s = if secs.is_finite() && secs > 0.0 {
        secs as u64
    } else {
        0
    };
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The live job line: state, percent, lines, layer, Z, elapsed, time
/// left, heaters (temperature/target) and the heater a wait is for. The
/// same fields in the same order as the standalone `ks print`
/// line had (removed in slice 6), without its queue figures (not in [`JobStatus`]).
pub fn job_line(s: &JobStatus, heaters: &[HeaterState]) -> String {
    let mut o = s.state.clone();
    if let Some(f) = s.progress {
        o += &format!(" {:5.1}%", f * 100.0);
    }
    match s.total_lines {
        Some(t) => o += &format!(" line {}/{t}", s.line),
        None => o += &format!(" line {}", s.line),
    }
    if let Some(l) = s.layer {
        o += &format!(" layer {l}");
    }
    if let Some(z) = s.z_mm {
        o += &format!(" Z{z:.2}");
    }
    o += &format!(" {}", hms(s.elapsed_s));
    if let Some(r) = s.remaining_s {
        o += &format!(" left ~{}", hms(r));
    }
    for h in heaters {
        let t = h.temp.map_or("--".into(), |t| format!("{t:.0}"));
        o += &format!(" {} {t}/{:.0}", h.name, h.target);
    }
    if let Some(w) = &s.waiting {
        o += &format!(" ({w})");
    }
    if let Some(n) = &s.current_object {
        o += &format!(" [object {n}]");
    }
    o
}

/// The closing line of a job: final state, lines, elapsed and paused
/// time, the machine's state (`None`: no machine).
pub fn job_end_line(s: &JobStatus, machine: Option<&str>) -> String {
    let mut o = format!(
        "job {}: {} lines of {}, {} elapsed ({} paused)",
        s.state,
        s.line,
        s.total_lines.map_or("?".into(), |t| t.to_string()),
        hms(s.elapsed_s),
        hms(s.paused_s)
    );
    if let Some(r) = &s.reason {
        o += &format!(" ({r})");
    }
    if let Some(m) = machine {
        o += &format!("; machine {m}");
    }
    o
}

/// The motion statistics of a `gcode.batch` (`exec --file --stats`):
/// the lines of the standalone `gcode` command's report (moves, dwells,
/// runs, stops, distance, planned time, junction speeds; per device the
/// least queued motion and the segments, bytes and CAN frames with their
/// rates over the batch's machine time).
pub fn batch_stats_lines(st: &BatchStats) -> Vec<String> {
    let secs = st.machine_s.max(1e-9);
    let mut v = vec![format!(
        "motion: {} moves ({} queued), {} dwells, {} runs, {} full stops inside runs; {:.1} mm planned over {:.3} s; junction speed mean {:.1} mm/s, max {:.1} mm/s; {} unknown commands skipped",
        st.moves,
        st.queued_moves,
        st.dwells,
        st.runs,
        st.stops,
        st.distance_mm,
        st.planned_s,
        st.junction_mean,
        st.junction_max,
        st.unknown_skipped
    )];
    for d in &st.devices {
        v.push(format!(
            "  device {}: least queued motion {:.1} ms, {:.3} s below the {:.0} ms guarantee",
            d.name,
            d.least_queued_s * 1e3,
            d.below_guarantee_s,
            st.min_queue_time_s * 1e3
        ));
    }
    for d in &st.devices {
        v.push(format!(
            "  device {}: {} segments ({:.0}/s), {} B ({:.0} B/s), {} classic CAN frames ({:.0}/s, plus one ack frame per segment back)",
            d.name,
            d.segments,
            d.segments as f64 / secs,
            d.bytes,
            d.bytes as f64 / secs,
            d.can_frames,
            d.can_frames as f64 / secs
        ));
    }
    for l in &st.links {
        v.push(format!("  link {}: {}", l.name, link_text(&l.link)));
    }
    if let Some(b) = &st.can_bus {
        let motion = st.planned_s.max(1e-9);
        let mut line = format!(
            "  simulated CAN bus: {} frames, {:.0}/s over the run, {:.0}/s over the planned motion",
            b.frames,
            b.frames as f64 / secs,
            b.frames as f64 / motion
        );
        if let Some(l) = b.load {
            line += &format!(
                " (up to {:.1} % of classic CAN at {} kbit/s)",
                l * 100.0,
                b.bit_rate / 1000
            );
        }
        v.push(line);
    }
    v.extend(st.heaters.iter().map(hold_line));
    v
}

/// The link counters: `sent N messages (B B), received N (B B)`.
pub fn link_text(l: &LinkCounters) -> String {
    format!(
        "sent {} messages ({} B of client messages), received {} ({} B)",
        l.sent_messages, l.sent_bytes, l.received_messages, l.received_bytes
    )
}

/// One heater's hold summary over a run (`exec --file --stats`, a job's
/// end): `heater NAME: held T °C within -a/+b °C over N readings; now T,
/// target T`; a target set during the run that had not settled by the
/// end: `...; target T °C not reached by the end; now T`.
pub fn hold_line(h: &HeaterHold) -> String {
    let mut parts = Vec::new();
    if let (Some(t), Some(lo), Some(hi)) = (h.target, h.min, h.max) {
        let mut held = format!(
            "held {t:.1} °C within {lo:+.1}/{hi:+.1} °C over {} readings",
            h.samples
        );
        if h.earlier > 0 {
            held += &format!(" (after {} earlier settled targets)", h.earlier);
        }
        parts.push(held);
    }
    let now = h.temp.map_or("--".into(), |t| format!("{t:.1} °C"));
    if h.target_now > 0.0 && !h.settled_now {
        parts.push(format!(
            "target {:.1} °C not reached by the end",
            h.target_now
        ));
        parts.push(format!("now {now}"));
    } else {
        parts.push(format!("now {now}, target {:.1} °C", h.target_now));
    }
    format!("  heater {}: {}", h.name, parts.join("; "))
}

/// The bed mesh line: `bed mesh at X Y: logical Z, motor Z, motor - logical = mesh x fade`.
pub fn mesh_line(r: &MeshCorrection) -> String {
    format!(
        "bed mesh at X{:.3} Y{:.3}: logical Z{:.4}, motor Z{:.4}, motor - logical {:+.4} = mesh {:+.4} x fade {:.3}",
        r.x,
        r.y,
        r.logical_z,
        r.motor_z,
        r.motor_z - r.logical_z,
        r.mesh,
        r.fade
    )
}

/// The diagnostics of `ks status --verbose`: motor-frame
/// position, mesh correction, every motor in microsteps, per device the
/// clock figures and link counters, the background clock samples, the
/// simulator's toolhead and CAN bus. Empty without diagnostics.
pub fn diagnostics_text(d: &StateDoc) -> String {
    let mut s = String::new();
    let Some(g) = &d.diagnostics else {
        return s;
    };
    let f = |v: Option<f64>| v.map_or("?".to_string(), |v| format!("{v:.4}"));
    let _ = writeln!(
        s,
        "motor position: X{} Y{} Z{}",
        f(g.motor_position[0]),
        f(g.motor_position[1]),
        f(g.motor_position[2])
    );
    if let Some(m) = &g.mesh {
        let _ = writeln!(s, "  {}", mesh_line(m));
    }
    for m in &g.motors {
        let _ = writeln!(
            s,
            "  stepper {}: {}:{} at {} usteps ({:.4} mm)",
            m.stepper,
            m.device,
            m.index,
            m.usteps.map_or("?".to_string(), |u| u.to_string()),
            m.mm
        );
    }
    for dev in &g.devices {
        let _ = writeln!(
            s,
            "device {}: clock {:+.1} ppm, uncertainty {:.1} us, {} samples; link {}",
            dev.name,
            dev.clock_ppm,
            dev.clock_uncertainty_us,
            dev.clock_samples,
            link_text(&dev.link)
        );
    }
    let _ = writeln!(s, "background clock samples: {}", g.clock_samples);
    if let Some(p) = g.sim_toolhead {
        let _ = writeln!(
            s,
            "simulated toolhead: X{:.4} Y{:.4} Z{:.4}",
            p[0], p[1], p[2]
        );
    }
    if let Some(b) = &g.can_bus {
        let _ = writeln!(s, "simulated CAN bus: {} frames", b.frames);
    }
    s
}

/// The heater details of `ks temps --verbose`: duty, control
/// mode and °C per ADC code of each heater.
pub fn temps_detail_text(d: &StateDoc) -> String {
    let mut s = String::new();
    for h in &d.heaters {
        let _ = write!(s, "  heater {}: duty {:.0} %", h.name, h.duty * 100.0);
        if let Some(c) = &h.control {
            let _ = write!(s, ", {c}");
        }
        let res = d
            .diagnostics
            .as_ref()
            .and_then(|g| g.heaters.iter().find(|x| x.name == h.name))
            .and_then(|x| x.c_per_code);
        if let Some(r) = res {
            let _ = write!(s, ", {r:.2} °C/ADC code here");
        }
        let _ = writeln!(s);
    }
    s
}

/// One line per job status for `ks` (`print` follow, `status`):
/// name, state, percent, line of total, layer, elapsed, time left, the
/// heater waited for, the reason.
pub fn job_summary(j: &JobStatus) -> String {
    let pct = j
        .progress
        .map_or("?".to_string(), |p| format!("{:.1}", p * 100.0));
    let mut s = format!(
        "{} {}: {pct} %, line {} of {}",
        j.name,
        j.state,
        j.line,
        j.total_lines.map_or("?".into(), |t| t.to_string()),
    );
    if let Some(l) = j.layer {
        let _ = write!(s, ", layer {l}");
    }
    let _ = write!(s, ", {:.0} s elapsed", j.elapsed_s);
    if let Some(r) = j.remaining_s {
        let _ = write!(s, ", about {r:.0} s left");
    }
    if let Some(w) = &j.waiting {
        let _ = write!(s, ", {w}");
    }
    if !j.excluded_objects.is_empty() {
        let _ = write!(s, ", excluded: {}", j.excluded_objects.join(", "));
    }
    if let Some(r) = &j.reason {
        let _ = write!(s, " ({r})");
    }
    s
}

/// `heater NAME: T / TARGET °C` and `sensor NAME: T °C` lines: the
/// heaters and the temperature sensors without a heater (`ks
/// temps`, part of `status`).
pub fn temps_text(d: &StateDoc) -> String {
    let mut s = String::new();
    for h in &d.heaters {
        let t = h.temp.map_or("?".into(), |t| format!("{t:.1}"));
        let _ = writeln!(s, "heater {}: {t} / {:.0} °C", h.name, h.target);
    }
    for x in &d.sensors {
        match (&x.temp, &x.fault) {
            (_, Some(f)) => {
                let _ = writeln!(s, "sensor {}: fault ({f})", x.name);
            }
            (Some(t), None) => {
                let _ = writeln!(s, "sensor {}: {t:.1} °C", x.name);
            }
            (None, None) => {
                let _ = writeln!(s, "sensor {}: ? °C", x.name);
            }
        }
    }
    s
}

/// The `ks status` text: summary, config errors, last error,
/// machine state, position, devices, heaters, sensors, fans, LEDs, job,
/// last job, queue.
pub fn status_text(printer: &str, d: &StateDoc) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "printer {printer}: {}", d.summary);
    if !d.config.ok {
        for e in &d.config.errors {
            let _ = writeln!(s, "  config: {e}");
        }
    }
    if let Some(e) = &d.last_error {
        let _ = writeln!(s, "  last error: {e}");
    }
    if let Some(m) = &d.machine {
        let _ = write!(s, "machine {}", m.state);
        if let Some(r) = &m.reason {
            let _ = write!(s, " ({r})");
        }
        if let Some(t) = m.release_in_s {
            let _ = write!(s, "; motors released in {t:.0} s");
        }
        if let Some(t) = m.idle_release_in_s {
            let _ = write!(s, "; idle release in {t:.0} s");
        }
        let _ = writeln!(s);
        let axis = |i: usize| match m.position[i] {
            Some(v) => format!("{v:.3}"),
            None => "not homed".into(),
        };
        let _ = writeln!(s, "position X {} Y {} Z {}", axis(0), axis(1), axis(2));
        let unreleased: Vec<&str> = m
            .devices
            .iter()
            .filter(|d| d.drivers_unreleased)
            .map(|d| d.name.as_str())
            .collect();
        if !unreleased.is_empty() {
            let _ = writeln!(
                s,
                "drivers not yet confirmed released (retried every second): {}",
                unreleased.join(", ")
            );
        }
        for dev in &m.devices {
            // The image the device runs (K-475), when it said.
            let image = dev
                .image_id
                .as_deref()
                .map(|i| format!(", image id {i}"))
                .unwrap_or_default();
            match &dev.link_failed {
                None => {
                    let _ = writeln!(s, "device {} ({}): connected{image}", dev.name, dev.board);
                }
                Some(e) => {
                    let _ = writeln!(
                        s,
                        "device {} ({}): link lost ({e}); `reconnect` once it is back",
                        dev.name, dev.board
                    );
                }
            }
        }
    }
    s.push_str(&temps_text(d));
    for f in &d.fans {
        let _ = writeln!(
            s,
            "fan {}: {:.0} %{}",
            f.name,
            f.duty * 100.0,
            match (f.forced, &f.heater) {
                (true, Some(h)) =>
                    format!("  {h} (held on by heater; set {:.0} %)", f.set_duty * 100.0),
                (true, None) =>
                    format!("  held on by the device (set {:.0} %)", f.set_duty * 100.0),
                _ => String::new(),
            }
        );
    }
    for l in &d.leds {
        match l.brightness {
            Some(b) => {
                let _ = writeln!(s, "led {}: {:.0} %", l.name, b * 100.0);
            }
            None => {
                let lit = l
                    .colors
                    .iter()
                    .filter(|c| c.iter().any(|v| *v > 0.0))
                    .count();
                let _ = write!(
                    s,
                    "{} {}: {} LEDs, {lit} lit",
                    l.kind,
                    l.name,
                    l.colors.len()
                );
                if let Some(c) = l.colors.first() {
                    let _ = write!(
                        s,
                        ", first r {:.2} g {:.2} b {:.2} w {:.2}",
                        c[0], c[1], c[2], c[3]
                    );
                }
                let _ = writeln!(s);
            }
        }
    }
    if let Some(j) = &d.job {
        let _ = writeln!(s, "job {}", job_summary(j));
    }
    if let Some(j) = &d.last_job {
        let _ = writeln!(s, "last job {}", job_summary(&j.status));
    }
    if d.queue.running.is_some() || d.queue.pending > 0 {
        let _ = writeln!(
            s,
            "queue: running {}, {} waiting",
            d.queue.running.as_deref().unwrap_or("nothing"),
            d.queue.pending
        );
    }
    s
}

/// The level as a lower-case word.
pub fn level_word(l: Level) -> &'static str {
    match l {
        Level::Info => "info",
        Level::Warn => "warn",
        Level::Error => "error",
    }
}

/// Escape terminal control characters in text that a client supplied (a
/// G-code line, a console line, a job's output): nothing raw reaches a
/// terminal, so `ESC` sequences and cursor writes cannot be injected. `\n`
/// stays (some output is multi-line by design); every other control
/// character becomes `\xNN` (or `\u{...}`). Already escaped text comes
/// back unchanged. Front ends that write daemon text to a terminal by
/// other paths (`ks`) use it too.
pub fn escape_controls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() && c != '\n' {
            let cp = c as u32;
            if cp <= 0xff {
                out.push_str(&format!("\\x{cp:02x}"));
            } else {
                out.push_str(&format!("\\u{{{cp:x}}}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A `log` line: sequence number, daemon time, level, text.
pub fn log_line(e: &Event) -> String {
    format!(
        "{:>5} {:>10.3} {:<5} {}",
        e.seq,
        e.t_s,
        level_word(e.level),
        escape_controls(&e.message)
    )
}

/// An event as it arrives in a live session (`ks console`,
/// `heater calibrate`): progress lines as `[name] text`, others as
/// `[level] text`.
pub fn event_line(e: &Event) -> String {
    match &e.progress {
        Some(p) => format!("[{p}] {}", escape_controls(&e.message)),
        None => format!("[{}] {}", level_word(e.level), escape_controls(&e.message)),
    }
}

/// The line a batch stopped on: `line N `TEXT`: message`.
pub fn batch_failure_line(f: &BatchFailure) -> String {
    format!(
        "line {} `{}`: {}",
        f.line,
        escape_controls(&f.text),
        escape_controls(&f.error.message)
    )
}

/// A measured response in short: the highest gain per 10 Hz.
pub fn resonance_gain_lines(p: &crate::ResonancePlot) -> Vec<String> {
    let mut v: Vec<(i64, f64, f64)> = Vec::new();
    for (f, g) in p.frequency.iter().zip(&p.gain) {
        let k = (f / 10.0).floor() as i64;
        match v.last_mut() {
            Some(l) if l.0 == k => {
                if *g > l.2 {
                    (l.1, l.2) = (*f, *g);
                }
            }
            _ => v.push((k, *f, *g)),
        }
    }
    let text = |c: &[(i64, f64, f64)]| {
        c.iter()
            .map(|(_, f, g)| format!("{g:.2} at {f:.0}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    v.chunks(8)
        .enumerate()
        .map(|(i, c)| {
            let head = if i == 0 {
                "measured gain, highest per 10 Hz: "
            } else {
                "  "
            };
            format!("{head}{} Hz", text(c))
        })
        .collect()
}

/// The glide of a resonance run, to follow its acceleration; nothing for a
/// daemon that has none.
pub fn glide_text(distance: Option<f64>, accel: Option<f64>) -> String {
    match (distance, accel) {
        (Some(d), Some(a)) if d > 0.0 => format!(", gliding {d} mm at {a} mm/s²"),
        (Some(_), _) => ", no glide".into(),
        _ => String::new(),
    }
}

/// `resonance.check`'s figures as lines for people.
pub fn resonance_check_lines(c: &crate::ResonanceCheckResult) -> Vec<String> {
    vec![
        format!(
            "{}: sweep {:.0} to {:.0} Hz in {:.1} s at {}up to {:.0} mm/s²{}, accelerometer `{}` on `{}` at {} Hz{}",
            c.axis.to_uppercase(),
            c.band[0],
            c.band[1],
            c.duration_s,
            c.accel_per_hz
                .map_or(String::new(), |k| format!("{k} mm/s² per Hz, ")),
            c.max_accel,
            glide_text(c.glide_distance, c.glide_accel),
            c.accel,
            c.device,
            c.sample_rate,
            match c.chip_id {
                Some(id) => format!(" (answered, chip id 0x{id:02x})"),
                None => " (not contacted)".to_string(),
            }
        ),
        format!(
            "travel {:+.2} to {:+.2} mm from {:.2} and peak {:.1} mm/s (a stop at any moment included), {:.0} of {:.0} segments/s, smallest lobe {:.2} microsteps",
            c.travel[0],
            c.travel[1],
            c.start,
            c.peak_velocity,
            c.segment_rate,
            c.segment_capacity,
            c.min_lobe_usteps
        ),
    ]
}

/// The text of a sample-timing fit.
fn accel_fit_text(f: &crate::AccelFitInfo) -> String {
    format!(
        "{:.3} ticks/sample = {:.3} Hz; reads {} used, {} late; spread {:.0} ticks; error {:.0} ticks = {:.3} ms",
        f.period_ticks, f.rate_hz, f.reads, f.late, f.spread_ticks, f.error_ticks, f.error_ms
    )
}

/// `accel.record`'s summary for people: the configuration, the counts, the
/// per-axis figures, the fits and the clock models.
pub fn accel_record_lines(r: &crate::AccelRecordResult) -> Vec<String> {
    let mut out = vec![
        format!(
            "accelerometer `{}` ({}, chip id 0x{:02x}) on `{}`: {} Hz ±{} g, {:.2} s recorded of {} s asked: {}",
            r.accel,
            r.chip,
            r.chip_id,
            r.device,
            r.rate_hz,
            r.range_g,
            r.seconds,
            r.seconds_asked,
            r.end
        ),
        format!(
            "samples {} in {} batches ({}); gaps {} (lost {}, device dropped {}); overflows {}; refused batches {}",
            r.samples,
            r.batches,
            if r.statuses.is_empty() {
                "none".to_string()
            } else {
                r.statuses
                    .iter()
                    .map(|s| format!("{} {}", s.status, s.batches))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            r.gaps,
            r.lost,
            r.device_dropped,
            r.overflows,
            r.refused
        ),
    ];
    for (a, name) in ["X", "Y", "Z"].iter().enumerate() {
        out.push(format!(
            "{name}: mean {:+.4} g, rms {:.4} g, raw {} to {}, low zero bits {}",
            r.mean_g[a], r.rms_g[a], r.raw_min[a], r.raw_max[a], r.low_zero_bits[a]
        ));
    }
    out.push(match &r.fit {
        Some(f) => format!("fit, whole stream: {}", accel_fit_text(f)),
        None => format!(
            "fit, whole stream: none ({} reads: fewer than two usable, or more than 10 % off nominal)",
            r.reads
        ),
    });
    if r.stretches.len() > 1 {
        for s in &r.stretches {
            let to = s.to.map_or("end".to_string(), |t| t.to_string());
            out.push(format!(
                "fit, samples {} to {to} ({}): {}",
                s.from,
                s.samples,
                s.fit.as_ref().map_or("none".to_string(), accel_fit_text)
            ));
        }
    }
    for c in &r.clocks {
        out.push(format!(
            "clock model `{}`{}: uncertainty {:.0} us at the start, {:.0} us at the end, {:.0} us at most{}",
            c.device,
            if c.accel { " (the accelerometer's)" } else { "" },
            c.start_us,
            c.end_us,
            c.max_us,
            c.max_at_s
                .map_or(String::new(), |s| format!(" (after {s:.1} s)"))
        ));
    }
    if let Some(a) = &r.align {
        let which = match (a.stretch_from, r.stretches.len() > 1) {
            (Some(f), true) => format!(", worst sample in the stretch from sample {f}"),
            _ => String::new(),
        };
        let motion = match &a.motion_device {
            Some(d) => format!("{:.3} ms (`{d}`)", a.motion_ms),
            None => format!("{:.3} ms", a.motion_ms),
        };
        out.push(format!(
            "alignment bound (`resonance.measure` leaves the phase out from {} ms): {:.3} ms = timing fit {:.3} ms + clock model `{}` {:.3} ms + motion devices' clock models {motion}{which}",
            a.limit_ms, a.bound_ms, a.fit_ms, r.device, a.clock_ms
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> JobStatus {
        JobStatus {
            name: "cube.gcode".into(),
            state: "running".into(),
            id: Some("i-1".into()),
            reason: None,
            line: 120,
            read_line: 140,
            total_lines: Some(1000),
            bytes: 0,
            total_bytes: None,
            layer: Some(3),
            progress: Some(0.125),
            z_mm: Some(0.6),
            elapsed_s: 3725.0,
            paused_s: 0.0,
            remaining_s: Some(61.0),
            waiting: None,
            current_object: None,
            excluded_objects: Vec::new(),
            object_count: 0,
        }
    }

    #[test]
    fn hms_counts_hours_minutes_seconds() {
        assert_eq!(hms(3725.9), "1:02:05");
        assert_eq!(hms(-1.0), "0:00:00");
        assert_eq!(hms(f64::NAN), "0:00:00");
    }

    #[test]
    fn the_job_line_has_every_field_in_order() {
        let h = HeaterState {
            name: "extruder".into(),
            temp: Some(199.6),
            target: 200.0,
            duty: 0.3,
            control: None,
        };
        assert_eq!(
            job_line(&status(), &[h]),
            "running  12.5% line 120/1000 layer 3 Z0.60 1:02:05 left ~0:01:01 extruder 200/200"
        );
        let mut s = status();
        s.total_lines = None;
        s.progress = None;
        s.layer = None;
        s.z_mm = None;
        s.remaining_s = None;
        s.waiting = Some("heating bed".into());
        assert_eq!(job_line(&s, &[]), "running line 120 1:02:05 (heating bed)");
        s.current_object = Some("cube_1".into());
        s.excluded_objects = vec!["cube_0".into(), "cube_2".into()];
        assert!(job_line(&s, &[]).ends_with("(heating bed) [object cube_1]"));
        assert!(job_summary(&s).contains(", excluded: cube_0, cube_2"));
    }

    #[test]
    fn the_end_line_names_the_reason_and_the_machine() {
        let mut s = status();
        s.state = "failed".into();
        s.reason = Some("line 7: unknown command".into());
        assert_eq!(
            job_end_line(&s, Some("ready")),
            "job failed: 120 lines of 1000, 1:02:05 elapsed (0:00:00 paused) (line 7: unknown command); machine ready"
        );
    }

    #[test]
    fn hold_and_mesh_lines_read_as_the_standalone_ones() {
        let h = crate::HeaterHold {
            name: "hotend".into(),
            target: Some(205.0),
            min: Some(-0.4),
            max: Some(0.6),
            samples: 120,
            earlier: 0,
            settled_now: false,
            temp: Some(204.9),
            target_now: 0.0,
        };
        assert_eq!(
            hold_line(&h),
            "  heater hotend: held 205.0 °C within -0.4/+0.6 °C over 120 readings; now 204.9 °C, target 0.0 °C"
        );
        let never = crate::HeaterHold {
            target: None,
            min: None,
            max: None,
            samples: 0,
            temp: None,
            ..h
        };
        assert_eq!(
            hold_line(&HeaterHold {
                target_now: 80.0,
                temp: Some(59.1),
                ..never.clone()
            }),
            "  heater hotend: target 80.0 °C not reached by the end; now 59.1 °C"
        );
        assert_eq!(
            hold_line(&HeaterHold {
                target_now: 80.0,
                temp: Some(59.1),
                target: Some(60.0),
                min: Some(-1.0),
                max: Some(-0.6),
                samples: 27,
                earlier: 1,
                ..never
            }),
            "  heater hotend: held 60.0 °C within -1.0/-0.6 °C over 27 readings (after 1 earlier settled targets); target 80.0 °C not reached by the end; now 59.1 °C"
        );
        let m = MeshCorrection {
            x: 10.0,
            y: 20.0,
            logical_z: 0.2,
            motor_z: 0.25,
            mesh: 0.1,
            fade: 0.5,
        };
        assert_eq!(
            mesh_line(&m),
            "bed mesh at X10.000 Y20.000: logical Z0.2000, motor Z0.2500, motor - logical +0.0500 = mesh +0.1000 x fade 0.500"
        );
    }

    /// Audit finding 18: client text (G-code lines, console lines) reaches
    /// terminals with control characters escaped; `\n` stays (multi-line).
    #[test]
    fn client_text_control_characters_are_escaped() {
        let e = Event {
            seq: 1,
            t_s: 0.0,
            level: Level::Info,
            message: "ok \u{1b}[2J\nnext".into(),
            progress: None,
            motors: None,
            nozzle_on_bed: false,
        };
        let l = event_line(&e);
        assert!(!l.contains('\u{1b}'), "{l:?}");
        assert!(l.contains("\\x1b"), "{l:?}");
        assert!(l.ends_with("\nnext"), "newline kept: {l:?}");
        let f = BatchFailure {
            line: 3,
            text: "G1 X1 \u{07}".into(),
            error: crate::ApiError::new(crate::ErrorCode::Fault, "boom \u{08}"),
        };
        let b = batch_failure_line(&f);
        assert!(!b.contains('\u{07}') && !b.contains('\u{08}'), "{b:?}");
        assert!(b.contains("\\x07") && b.contains("\\x08"), "{b:?}");
    }
}
