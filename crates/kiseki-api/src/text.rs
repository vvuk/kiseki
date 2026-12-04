// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Plain-text renderings of API values for terminals: the one-shot
//! `kiseki-printer run` progress line and `kiseki-cli` (status, temps,
//! job lines, events, batches; `docs/binaries-proposal.md` section 2,
//! "Progress output", and section 6). Pure formatting, no I/O.

use crate::{BatchFailure, BatchStats, Event, HeaterState, JobStatus, Level, StateDoc};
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
/// same fields in the same order as the standalone `kiseki-cli print`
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
        o += &format!(" (heating {w})");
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
    v
}

/// One line per job status for `kiseki-cli` (`print` follow, `status`):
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
        let _ = write!(s, ", waiting for {w}");
    }
    if let Some(r) = &j.reason {
        let _ = write!(s, " ({r})");
    }
    s
}

/// `heater NAME: T / TARGET °C` and `sensor NAME: T °C` lines: the
/// heaters and the temperature sensors without a heater (`kiseki-cli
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

/// The `kiseki-cli status` text: summary, config errors, last error,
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
        let _ = writeln!(s);
        let axis = |i: usize| match m.position[i] {
            Some(v) => format!("{v:.3}"),
            None => "not homed".into(),
        };
        let _ = writeln!(s, "position X {} Y {} Z {}", axis(0), axis(1), axis(2));
        for dev in &m.devices {
            match &dev.link_failed {
                None => {
                    let _ = writeln!(s, "device {} ({}): connected", dev.name, dev.board);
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
        let _ = writeln!(s, "fan {}: {:.0} %", f.name, f.duty * 100.0);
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

/// A `log` line: sequence number, daemon time, level, text.
pub fn log_line(e: &Event) -> String {
    format!(
        "{:>5} {:>10.3} {:<5} {}",
        e.seq,
        e.t_s,
        level_word(e.level),
        e.message
    )
}

/// An event as it arrives in a live session (`kiseki-cli console`,
/// `heater calibrate`): progress lines as `[name] text`, others as
/// `[level] text`.
pub fn event_line(e: &Event) -> String {
    match &e.progress {
        Some(p) => format!("[{p}] {}", e.message),
        None => format!("[{}] {}", level_word(e.level), e.message),
    }
}

/// The line a batch stopped on: `line N `TEXT`: message`.
pub fn batch_failure_line(f: &BatchFailure) -> String {
    format!("line {} `{}`: {}", f.line, f.text, f.error.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> JobStatus {
        JobStatus {
            name: "cube.gcode".into(),
            state: "running".into(),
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
        s.waiting = Some("bed".into());
        assert_eq!(job_line(&s, &[]), "running line 120 1:02:05 (heating bed)");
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
}
