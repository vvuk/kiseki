// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the Calibrate screen says of a result, pure: each text in full
//! and in short. The page shows the full one where it fits whole, else
//! the short one (`Body` in `ui/calibrate.slint`), so no line is cut.
#![forbid(unsafe_code)]

use kiseki_api::{HeaterGains, HeaterLast, HeaterPidGains};

/// A text in full and in short.
pub type Texts = (String, String);

fn same(s: String) -> Texts {
    (s.clone(), s)
}

/// A number with four significant digits, without an exponent.
pub fn sig(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let places = (3 - v.abs().log10().floor() as i32).clamp(0, 8) as usize;
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn gains(g: &HeaterPidGains) -> String {
    format!("P {}, I {}, D {}", sig(g.kp), sig(g.ki), sig(g.kd))
}

/// The set of gains a PID result can be changed to: the one not in use.
/// `None`: there is nothing to choose (a model, a failed or cleared run,
/// a result that is not saved).
pub fn other_gains(l: &HeaterLast) -> Option<HeaterGains> {
    let r = l.result.as_ref().filter(|_| l.error.is_none())?;
    r.pid.as_ref()?;
    r.saved.as_ref()?;
    Some(match l.gains {
        Some(HeaterGains::Aggressive) => HeaterGains::Standard,
        _ => HeaterGains::Aggressive,
    })
}

/// The config text of a result that is not saved, so it is not lost.
pub fn unsaved_config(l: &HeaterLast) -> Option<&str> {
    let r = l.result.as_ref().filter(|_| l.error.is_none())?;
    r.saved.is_none().then_some(r.config_text.as_str())
}

/// A temperature as a question names it: whole degrees, or one decimal
/// where it is not whole (a heater's limit), so it is what is sent.
pub fn degrees(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{v:.0}°")
    } else {
        format!("{v:.1}°")
    }
}

/// A name where there is room for ten characters.
pub fn short_name(n: &str) -> String {
    if n.chars().count() <= 10 {
        n.into()
    } else {
        n.chars().take(9).chain(['…']).collect()
    }
}

/// A heater's last calibration. `no_pid`: this display asked for PID and
/// this result is what the daemon answered, a model.
pub fn heater_result(l: &HeaterLast, no_pid: bool) -> Texts {
    if let Some(e) = &l.error {
        return same(format!(
            "No result: {}. The control before it stays in use.",
            e.trim_end_matches('.')
        ));
    }
    let Some(r) = &l.result else {
        return same(if l.cleared {
            "Cleared by a reload or reconnect. What was saved stays saved.".into()
        } else {
            "Not calibrated yet.".into()
        });
    };
    let (mut full, mut short) = match (&r.saved, &r.not_saved) {
        (Some(file), _) => (
            format!("Saved and in use.\nFile: {file}"),
            "Saved and in use.".to_string(),
        ),
        (None, Some(why)) => same(format!(
            "Not saved and not in use: {}.",
            why.trim_end_matches('.')
        )),
        (None, None) => same("This ks-printer does not save it.".into()),
    };
    if no_pid {
        let old = "\nThis ks-printer has no PID method: it ran Model.";
        full.push_str(old);
        short.push_str(old);
    }
    if let Some(m) = &r.model {
        full.push_str(&format!(
            "\nGain {:.1} °C, time constant {:.1} s, dead time {:.1} s",
            m.gain, m.time_constant, m.dead_time
        ));
        if m.fan_loss != 0.0 {
            full.push_str(&format!(", fan loss {:.0} %", m.fan_loss * 100.0));
        }
        if let Some(rms) = r.rms {
            full.push_str(&format!(", {rms:.3} °C/s rms"));
        }
        full.push('.');
        // Not saved: the reason first; the config text has the figures.
        if r.not_saved.is_none() {
            short.push_str(&format!(
                "\nGain {:.0} °C, time constant {:.0} s, dead time {:.1} s.",
                m.gain, m.time_constant, m.dead_time
            ));
        }
    }
    if let Some(p) = &r.pid {
        let (name, g) = if l.gains == Some(HeaterGains::Aggressive) {
            ("Aggressive", &p.ziegler_nichols)
        } else {
            ("Standard", &p.gains)
        };
        full.push_str(&format!(
            "\n{name} gains: {}.\nSwing {:.1}° every {:.1} s.",
            gains(g),
            p.swing,
            p.period
        ));
        if other_gains(l) == Some(HeaterGains::Aggressive) {
            full.push_str(" The aggressive gains recover sooner and overshoot more.");
        }
        if r.not_saved.is_none() {
            short.push_str(&format!("\n{name}: {}.", gains(g)));
            // The choice offered beside it matters more than the swing.
            if other_gains(l) == Some(HeaterGains::Aggressive) {
                short.push_str("\nAggressive recovers sooner, overshoots more.");
            } else {
                short.push_str(&format!("\nSwing {:.1}°, {:.1} s.", p.swing, p.period));
            }
        }
    }
    (full, short)
}

/// The text between `from` and the next `to` (or the line's end).
fn between<'a>(l: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let r = &l[l.find(from)? + from.len()..];
    Some(r.split(to).next().unwrap_or(r).trim())
}

fn split(output: &[String]) -> Vec<&str> {
    output
        .iter()
        .flat_map(|l| l.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// The mean of a `LOAD_CELL_READ`, counts.
pub fn cell_mean(output: &[String]) -> Option<f64> {
    split(output)
        .iter()
        .find(|l| l.starts_with("raw:"))
        .and_then(|l| between(l, "mean ", ","))
        .and_then(|m| m.parse().ok())
}

/// A `LOAD_CELL_READ` that shows no working load cell: readings failed,
/// or none was good.
pub fn cell_bad(output: &[String]) -> bool {
    let failed = split(output)
        .iter()
        .find_map(|l| between(l, "SPS configured, ", " failed"))
        .and_then(|n| n.parse::<u64>().ok());
    failed != Some(0) || cell_mean(output).is_none()
}

/// A `LOAD_CELL_READ`'s output; `before`: the mean of the reading before
/// it (a press shows as the difference). In short: the readings that
/// failed, the mean and the spread. Lines not understood are shown as
/// they came.
pub fn cell_read(output: &[String], before: Option<f64>) -> Texts {
    let lines = split(output);
    let mut full = lines.join("\n");
    let change = cell_mean(output).zip(before).map(|(now, b)| now - b);
    if let Some(c) = change {
        full.push_str(&format!("\nmean changed by {c:+.0} since the last read"));
    }
    let short = (|| {
        let first = lines.iter().find(|l| l.starts_with("load cell"))?;
        let failed: u64 = between(first, "SPS configured, ", " failed")?
            .parse()
            .ok()?;
        let mut s = if failed == 0 {
            "No failed readings.".to_string()
        } else {
            let kinds = lines
                .iter()
                .find_map(|l| l.strip_prefix("failed: "))?
                .split(", ")
                .filter(|k| !k.ends_with(" 0"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Failed: {kinds}.")
        };
        match (
            cell_mean(output),
            lines.iter().find(|l| l.contains("spread ")),
        ) {
            (Some(mean), Some(raw)) => {
                s.push_str(&format!("\nMean {mean:.0}"));
                if let Some(c) = change {
                    s.push_str(&format!(" ({c:+.0})"));
                }
                s.push_str(&format!(", spread {}.", between(raw, "spread ", "\n")?));
            }
            _ => s.push_str("\nNo good reading."),
        }
        Some(s)
    })();
    let short = short.unwrap_or_else(|| full.clone());
    (full, short)
}

/// A `LOAD_CELL_CALIBRATE_DELAY`'s output. In short: the old and the new
/// delay.
pub fn cell_delay(output: &[String]) -> Texts {
    let lines = split(output);
    let full = lines.join("\n");
    let short = lines
        .iter()
        .find_map(|l| between(l, "sample-delay ", ","))
        .map(|d| format!("Delay {}, saved and in use.", d.replace("->", "\u{2192}")));
    let short = short.unwrap_or_else(|| full.clone());
    (full, short)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn last(v: serde_json::Value) -> HeaterLast {
        serde_json::from_value(v).unwrap()
    }

    fn pid(gains: &str, saved: serde_json::Value, not_saved: serde_json::Value) -> HeaterLast {
        last(
            json!({"heater": "hotend", "gains": gains, "error": null, "cleared": false,
            "result": {"heater": "hotend", "seconds": 134.0, "output": [],
                "pid": {"gains": {"kp": 0.16731, "ki": 0.0068614, "kd": 0.294},
                        "ziegler_nichols": {"kp": 0.2208, "ki": 0.039847, "kd": 0.306},
                        "period": 11.1, "swing": 3.5},
                "config_text": "control \"pid\" { kp 0.1673; }",
                "saved": saved, "not_saved": not_saved}}),
        )
    }

    #[test]
    fn a_pid_result_and_its_other_gains() {
        let l = pid("standard", json!("/etc/k/p.saved-data.kdl"), json!(null));
        assert_eq!(other_gains(&l), Some(HeaterGains::Aggressive));
        let (full, short) = heater_result(&l, false);
        assert!(full.contains("/etc/k/p.saved-data.kdl"), "{full}");
        assert_eq!(
            short,
            "Saved and in use.\nStandard: P 0.1673, I 0.006861, D 0.294.\n\
             Aggressive recovers sooner, overshoots more."
        );
        let l = pid("aggressive", json!("/f"), json!(null));
        assert_eq!(other_gains(&l), Some(HeaterGains::Standard));
        assert!(heater_result(&l, false).1.contains("Aggressive: P 0.2208"));
    }

    /// Not saved: the reason, the config text, and no gains to choose.
    #[test]
    fn a_result_not_saved_says_why_and_keeps_its_config() {
        let l = pid("standard", json!(null), json!("the disk is full"));
        assert_eq!(other_gains(&l), None);
        assert_eq!(unsaved_config(&l), Some("control \"pid\" { kp 0.1673; }"));
        assert!(
            heater_result(&l, false)
                .1
                .starts_with("Not saved and not in use: the disk is full.")
        );
    }

    #[test]
    fn a_failed_a_cleared_and_an_older_daemons_run() {
        let mut l = pid("standard", json!("/f"), json!(null));
        l.error = Some("aborted".into());
        assert!(
            heater_result(&l, false)
                .0
                .starts_with("No result: aborted.")
        );
        assert_eq!((other_gains(&l), unsaved_config(&l)), (None, None));
        let l = last(json!({"heater": "bed", "result": null, "error": null, "cleared": true}));
        assert!(heater_result(&l, false).0.starts_with("Cleared"));
        let l = last(
            json!({"heater": "bed", "error": null, "result": {"heater": "bed", "seconds": 1.0,
            "model": {"gain": 100.0, "time_constant": 200.0, "dead_time": 3.0, "fan_loss": 0.0,
                      "ambient": 22.0}, "config_text": "control", "output": []}}),
        );
        let t = heater_result(&l, true).1;
        assert!(
            t.contains("does not save it") && t.contains("it ran Model"),
            "{t}"
        );
        assert_eq!(unsaved_config(&l), Some("control"));
    }

    fn read(mean: &str, failed: &str) -> Vec<String> {
        vec![format!(
            "load cell `nozzle`: 800 readings in 10.0 s, 80 SPS configured, {failed} failed, 0 dropped\n\
             interval of good readings: mean 12.501 ms, 80.0 readings/s, min 12.002 ms, max 13.001 ms\n\
             raw: mean {mean}, std dev 177.9, min -200300, max -199706, spread 594 counts\n\
             drift: +12.4 counts/min\n\
             failed: no-data-ready {failed}, dout-stuck-low 0, saturated-high 0, saturated-low 0, stuck 0"
        )]
    }

    #[test]
    fn a_load_cell_reading_in_short() {
        let r = read("-200025.3", "0");
        assert_eq!(cell_mean(&r), Some(-200025.3));
        assert!(!cell_bad(&r) && cell_bad(&read("-200025.3", "3")));
        assert!(cell_bad(&["load cell `n`: 8 readings".into()]));
        assert_eq!(
            cell_read(&r, None).1,
            "No failed readings.\nMean -200025, spread 594 counts."
        );
        let (full, short) = cell_read(&read("-198025.3", "3"), Some(-200025.3));
        assert_eq!(
            short,
            "Failed: no-data-ready 3.\nMean -198025 (+2000), spread 594 counts."
        );
        assert!(full.contains("mean changed by +2000"));
        // Not understood: as it came.
        let odd = vec!["something else".to_string()];
        assert_eq!(cell_read(&odd, None).1, "something else");
    }

    #[test]
    fn the_delay_in_short() {
        let o = vec![
            "load cell `nozzle` sample delay:\nat 1 mm/s: 5 touches\n\
             delay error +18.90 +- 0.29 ms (+1.51 conversion periods): sample-delay 6.25 ms -> \
             25.15 ms, saved to p.saved-data.kdl and in force\nZ is no longer homed"
                .to_string(),
        ];
        assert_eq!(
            cell_delay(&o).1,
            "Delay 6.25 ms \u{2192} 25.15 ms, saved and in use."
        );
    }

    #[test]
    fn a_target_is_named_as_it_is_sent() {
        assert_eq!(
            (degrees(215.0), degrees(214.6)),
            ("215°".into(), "214.6°".into())
        );
        assert_eq!(short_name("hotend"), "hotend");
        assert_eq!(short_name("chamber heater"), "chamber h…");
    }

    #[test]
    fn four_digits() {
        assert_eq!(sig(0.0068614), "0.006861");
        assert_eq!(sig(0.294), "0.294");
        assert_eq!(sig(12345.6), "12346");
        assert_eq!(sig(0.0), "0");
    }
}
