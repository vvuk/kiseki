// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate screen's logic, pure over the daemon's state: which long
//! operation runs (whoever started it) and how it is aborted, the eddy
//! probe session's step, why each start is disabled, and the bed mesh as
//! cells of a grid. Nothing here assumes what the daemon will do: a step
//! is the one the daemon's state says, and an operation runs while the
//! daemon says it does.
#![forbid(unsafe_code)]

use kiseki_api::{AbortEffect, AbortResult, MeshState, ResonanceLastResult, StateDoc, Summary};

use crate::msg::Extra;

/// How a running operation is aborted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbortBy {
    /// `machine.abort`.
    Machine,
    /// `eddy.abort`: the eddy session is open and nothing moves.
    EddyEnd,
}

/// A long operation the daemon runs now.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    /// What it is, for people.
    pub label: String,
    /// The abort halts the machine (motion, probing): its label says so.
    pub halts: bool,
    /// How it is aborted.
    pub by: AbortBy,
    /// Abort is offered: a calibration (or homing, an eddy step) that the
    /// daemon aborts, named for what it is. Another client's ordinary
    /// command (a jog, a console line, a recover, a reload) is shown,
    /// with no Abort: it is not this screen's, and a slip must not halt
    /// the machine for it.
    pub abortable: bool,
}

/// This display's names for its own load cell commands.
pub const CELL_READ: &str = "load-cell-read";
/// The delay's measurement.
pub const CELL_DELAY: &str = "load-cell-delay";
/// This display's name for its own homing of Z by tap.
pub const HOME_TAP: &str = "home-tap";
/// The line that homes so.
pub const HOME_TAP_LINE: &str = "HOME_AXIS Z METHOD=tap";

/// What the daemon runs now, from its state and the operation name of
/// the progress events seen while it runs (`op`, kept by the view only
/// while the daemon's running method stays the same). An operation name
/// counts only with its own method (`bed-mesh`, `z-tilt` and `quad-gantry-level` with
/// `gcode.run`): it never names another command.
pub fn running(doc: &StateDoc, op: Option<&str>) -> Option<Running> {
    let method = doc.queue.running.as_deref();
    let run = |label: &str, halts: bool, by: AbortBy, abortable: bool| Running {
        label: label.into(),
        halts,
        by,
        abortable,
    };
    if let Some(s) = doc.eddy.as_ref().and_then(|e| e.session.as_ref()) {
        return Some(if s.step == "sweeping" || method == Some("eddy.accept") {
            run("Eddy probe: sweeping", true, AbortBy::Machine, true)
        } else {
            run("Eddy probe session open", false, AbortBy::EddyEnd, true)
        });
    }
    let method = method?;
    if matches!(doc.summary, Summary::Printing | Summary::Paused) {
        // The job's own command: Cancel ends it, not Abort.
        return None;
    }
    let m = AbortBy::Machine;
    Some(match (method, op) {
        // The daemon ends a fit or a measurement by its own stop (the
        // heater off, the excitation ended): nothing halts.
        ("heater.calibrate", _) => run("Calibrating a heater", false, m, true),
        ("resonance.measure", _) => run("Measuring resonances", false, m, true),
        ("gcode.run", Some("bed-mesh")) => run("Measuring the bed mesh", true, m, true),
        ("gcode.run", Some("z-tilt" | "quad-gantry-level")) => run("Levelling Z", true, m, true),
        // Named by this display's own request: the daemon sends no
        // progress for these.
        ("gcode.run", Some(CELL_READ)) => run("Reading the load cell", false, m, true),
        ("gcode.run", Some(CELL_DELAY)) => run("Measuring the delay", true, m, true),
        ("gcode.run", Some(HOME_TAP)) => run("Homing Z by tap", true, m, true),
        ("eddy.sensitivity", _) => run("Measuring the tap", true, m, true),
        ("machine.home", _) => run("Homing", true, m, true),
        ("eddy.start", _) => run("Starting the eddy probe session", true, m, true),
        ("gcode.run", _) => run("A G-code command is running", true, m, false),
        ("machine.jog", _) => run("A jog is running", true, m, false),
        ("machine.force_move", _) => run("A move is running", true, m, false),
        ("machine.recover", _) => run("Recover is running", false, m, false),
        ("config.reload", _) => run("The config is reloading", false, m, false),
        ("session.reconnect", _) => run("Reconnecting the devices", false, m, false),
        (other, _) => run(&format!("{other} is running"), true, m, false),
    })
}

/// What a `machine.abort` answer says for people: `Err` with why when it
/// did nothing (nothing ran, or what ran cannot be aborted).
pub fn abort_outcome(a: &AbortResult) -> Result<(), String> {
    match a.effect {
        AbortEffect::Signalled => Ok(()),
        AbortEffect::Nothing => Err("nothing was running when it arrived: nothing was done".into()),
        AbortEffect::NotAbortable => Err(format!(
            "{} cannot be aborted (it ends by itself): nothing was done; the stop stops everything",
            a.running.as_deref().unwrap_or("what runs")
        )),
    }
}

/// The shaper of axis `i` (0 X, 1 Y) the daemon would apply now, from
/// its last results, as (kind, frequency); `Err`: why there is none to
/// apply. The daemon refuses the same only when no shaper is named, and
/// the apply sent from here names it: this is the check.
pub fn suggestion(last: &ResonanceLastResult, i: usize) -> Result<(String, f64), String> {
    let (a, n) = if i == 0 {
        (&last.x, "X")
    } else {
        (&last.y, "Y")
    };
    if a.error.is_some() {
        return Err(format!("The last {n} run gave no result: measure again."));
    }
    let Some(r) = &a.result else {
        return Err(if a.cleared {
            format!("The {n} result was cleared: measure again.")
        } else {
            format!("No {n} result to apply.")
        });
    };
    if let Some(advice) = &r.advice {
        return Err(format!("The {n} result is not applied: {advice}"));
    }
    if r.unresolved {
        return Err(format!(
            "The {n} resonance frequency is not clear: not applied. Measure again."
        ));
    }
    r.candidates
        .get(r.suggested)
        .map(|c| (c.shaper.clone(), c.frequency))
        .ok_or_else(|| format!("No {n} result to apply."))
}

/// The check before an apply: the daemon's suggestion `now` must still
/// be `shaper` at `frequency` (exactly: both are the daemon's numbers).
pub fn still_shown(
    now: Result<(String, f64), String>,
    shaper: &str,
    frequency: f64,
    axis: &str,
) -> Result<(), String> {
    match now {
        Ok((s, f)) if s == shaper && f == frequency => Ok(()),
        Ok((s, f)) => Err(format!(
            "the {axis} measurement changed since it was shown (now {} {f:.1} Hz): not applied; look at it again",
            s.to_uppercase()
        )),
        Err(why) => Err(format!(
            "the {axis} measurement changed since it was shown ({}): not applied",
            why.trim_end_matches('.')
        )),
    }
}

/// The eddy probe session's step,
/// from the daemon's `eddy` object and the homing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EddyStep {
    /// 1: X and Y are not homed.
    HomeXy = 1,
    /// 2: start the session.
    Start = 2,
    /// 3: the session is open: lower the nozzle to the bed, accept.
    Lower = 3,
    /// 4: the daemon sweeps and fits (`eddy.accept` runs).
    Sweep = 4,
    /// 5: the calibration is written: home Z with it.
    HomeZ = 5,
    /// Done: calibrated and Z homed.
    Done = 6,
}

/// The step, `None` without an eddy probe.
pub fn eddy_step(doc: &StateDoc) -> Option<EddyStep> {
    let e = doc.eddy.as_ref()?;
    let homed = doc.machine.as_ref().map_or([false; 3], |m| m.homed);
    Some(match &e.session {
        Some(s) if s.step == "sweeping" => EddyStep::Sweep,
        Some(_) => EddyStep::Lower,
        None => match &e.last_result {
            Some(r) if r.ok && e.closed.is_none() => {
                if homed[2] {
                    EddyStep::Done
                } else {
                    EddyStep::HomeZ
                }
            }
            _ if !(homed[0] && homed[1]) => EddyStep::HomeXy,
            _ => EddyStep::Start,
        },
    })
}

/// Why each start on the Calibrate screen is disabled (`None`: enabled).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CalWhy {
    /// Measure the mesh, level Z (X, Y and Z homed).
    pub probe: Option<String>,
    /// Clear the mesh (one is held).
    pub clear: Option<String>,
    /// Measure a resonance on X, on Y (the axis's capability, homed axes).
    pub resonance: [Option<String>; 2],
    /// Apply a shaper (a result).
    pub apply: [Option<String>; 2],
    /// Calibrate the heater chosen, or change its gains (it is off).
    pub heat: Option<String>,
    /// Home, read the load cell: nothing else runs.
    pub idle: Option<String>,
    /// The eddy session's own controls.
    pub eddy: Option<String>,
    /// Abort.
    pub abort: Option<String>,
}

/// The reasons. `up`: connected; `run`: what runs ([`running`]);
/// `results`: why there is no resonance result to apply on X, Y (`None`:
/// there is one, [`suggestion`]); `heater`: the heater chosen, if any, and
/// its target (0: it takes none).
pub fn why(
    doc: Option<&StateDoc>,
    extra: &Extra,
    up: bool,
    run: Option<&Running>,
    results: [Option<String>; 2],
    heater: Option<(&str, f64)>,
) -> CalWhy {
    let s = |x: &str| Some(x.to_string());
    let Some(doc) = doc.filter(|_| up) else {
        let w = s("Not connected to ks-printer.");
        return CalWhy {
            probe: w.clone(),
            clear: w.clone(),
            resonance: [w.clone(), w.clone()],
            apply: [w.clone(), w.clone()],
            heat: w.clone(),
            idle: w.clone(),
            eddy: w.clone(),
            abort: w,
        };
    };
    let in_job = matches!(doc.summary, Summary::Printing | Summary::Paused);
    let base = match doc.summary {
        Summary::Idle => None,
        Summary::Printing | Summary::Paused => s("Not during a job."),
        Summary::Faulted => s("The machine is halted: Recover first."),
        _ => s("No machine: it is not up."),
    }
    .or_else(|| run.map(|r| format!("{}: one at a time.", r.label)));
    let homed = doc.machine.as_ref().map_or([false; 3], |m| m.homed);
    let probe = base
        .clone()
        .or_else(|| (!homed.iter().all(|h| *h)).then(|| "Home X, Y and Z first.".to_string()));
    let clear = base
        .clone()
        .or_else(|| extra.mesh.is_none().then(|| "No mesh is held.".to_string()));
    let resonance = [
        extra.unavailable(|c| &c.resonance_x),
        extra.unavailable(|c| &c.resonance_y),
    ]
    .map(|cap| {
        // The config's reason first, as the daemon and ks-tui say it.
        cap.or_else(|| base.clone())
            .or_else(|| (!(homed[0] && homed[1])).then(|| "Home X and Y first.".to_string()))
    });
    let [rx, ry] = results;
    let apply = [rx, ry].map(|r| base.clone().or(r));
    let heat = base.clone().or_else(|| match heater {
        None => Some("No heater.".to_string()),
        Some((h, t)) if t.is_nan() || t <= 0.0 => Some(format!("{h} takes no target.")),
        // The daemon refuses a heater that is on.
        Some((h, _)) => doc
            .heaters
            .iter()
            .find(|x| x.name == h)
            .filter(|x| x.target > 0.0)
            .map(|_| format!("{h} is on: turn it off first.")),
    });
    // The eddy session's own steps: with its session open nothing else
    // runs, and the session is what they act on.
    let eddy = match doc.summary {
        Summary::Idle => match run {
            Some(r) if r.by != AbortBy::EddyEnd => Some(format!("{}: one at a time.", r.label)),
            _ => None,
        },
        _ => base.clone(),
    };
    let abort = match run {
        _ if in_job => s("Not during a job: Cancel ends a job."),
        None => s("Nothing is running."),
        Some(r) if !r.abortable => Some(format!("{}: not aborted from here.", r.label)),
        Some(_) => None,
    };
    CalWhy {
        probe,
        clear,
        resonance,
        apply,
        heat,
        idle: base,
        eddy,
        abort,
    }
}

/// How far Z is lifted off the bed after a refusal that says the nozzle
/// may rest on it, mm: what the daemon's own message advises.
pub const LIFT_Z: f64 = 2.0;

/// One cell of the mesh grid: its height as text and its colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The height, mm, signed, two decimals.
    pub text: String,
    /// Its colour, `0xRRGGBB`, from the low (blue) to the high (red)
    /// end of the scale ([`scale`]).
    pub rgb: u32,
}

/// The ramp, lowest to highest.
const RAMP: [u32; 5] = [0x5b6ee1, 0x38b2a6, 0xa3cf4f, 0xf0b445, 0xef6b4a];

fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |v: u32, s: u32| f64::from((v >> s) & 0xff);
    let c = |s: u32| ((ch(a, s) + (ch(b, s) - ch(a, s)) * t).round() as u32 & 0xff) << s;
    c(16) | c(8) | c(0)
}

/// A height as shown: two decimals, a sign (the minus sign) unless it
/// rounds to zero.
pub fn height_text(z: f64) -> String {
    if z.abs() < 0.005 {
        return "0.00".into();
    }
    let t = format!("{:+.2}", z);
    t.replacen('-', "\u{2212}", 1)
}

/// The colour scale spans at least this, mm (centred on the mesh's
/// middle): a bed flatter than that is drawn in the middle colours, not
/// blue to red.
pub const MIN_SPAN: f64 = 0.2;

/// The heights the colour ramp runs from (blue) to (red): the mesh's
/// lowest and highest points, widened to [`MIN_SPAN`] around their
/// middle. `widened`: it is wider than the mesh's own range.
pub fn scale(m: &MeshState) -> (f64, f64, bool) {
    let lo =
        m.z.iter()
            .flatten()
            .copied()
            .filter(|z| z.is_finite())
            .fold(f64::INFINITY, f64::min);
    let hi =
        m.z.iter()
            .flatten()
            .copied()
            .filter(|z| z.is_finite())
            .fold(f64::NEG_INFINITY, f64::max);
    if lo > hi {
        return (-MIN_SPAN / 2.0, MIN_SPAN / 2.0, true);
    }
    if hi - lo >= MIN_SPAN {
        return (lo, hi, false);
    }
    let mid = (lo + hi) / 2.0;
    (mid - MIN_SPAN / 2.0, mid + MIN_SPAN / 2.0, true)
}

/// The mesh as `(columns, rows, cells)`, row by row from the back of the
/// bed (the highest Y) to the front, as seen from above.
pub fn cells(m: &MeshState) -> (usize, usize, Vec<Cell>) {
    let rows = m.z.len();
    let cols = m.z.first().map_or(0, Vec::len);
    let (lo, hi, _) = scale(m);
    let span = hi - lo;
    let mut out = Vec::with_capacity(rows * cols);
    for row in m.z.iter().rev() {
        for i in 0..cols {
            let z = row.get(i).copied().unwrap_or(f64::NAN);
            let t = if span > 1e-9 && z.is_finite() {
                ((z - lo) / span).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let k = (t * 4.0).floor().min(3.0);
            let rgb = mix(RAMP[k as usize], RAMP[k as usize + 1], t * 4.0 - k);
            out.push(Cell {
                text: if z.is_finite() {
                    height_text(z)
                } else {
                    "?".into()
                },
                rgb,
            });
        }
    }
    (cols, rows, out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kiseki_api::{AbortEffect, AbortResult, ResonanceLastResult};
    use kiseki_api::{EddyLastResult, EddySessionState, EddyState};

    fn doc() -> StateDoc {
        crate::model::read_doc(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../kiseki-tui/tests/fixtures/idle.json"),
        )
        .unwrap()
    }

    fn eddy() -> EddyState {
        serde_json::from_value(serde_json::json!({
            "name": "eddy", "problem": null, "calibrated": null, "uncalibrated": "never",
            "session": null, "last_reading": null, "last_reading_t_s": null, "sweep": null,
            "last_result": null, "closed": null
        }))
        .unwrap()
    }

    fn homed(d: &mut StateDoc, h: [bool; 3]) {
        d.machine.as_mut().unwrap().homed = h;
    }

    #[test]
    fn the_eddy_step_is_the_daemons() {
        let mut d = doc();
        d.eddy = None;
        assert_eq!(eddy_step(&d), None, "no eddy probe: no flow");
        d.eddy = Some(eddy());
        homed(&mut d, [false; 3]);
        assert_eq!(eddy_step(&d), Some(EddyStep::HomeXy));
        homed(&mut d, [true, true, false]);
        assert_eq!(eddy_step(&d), Some(EddyStep::Start));
        let e = d.eddy.as_mut().unwrap();
        e.session = Some(EddySessionState {
            id: 7,
            started_by: 1,
            step: "open".into(),
        });
        assert_eq!(eddy_step(&d), Some(EddyStep::Lower));
        d.eddy.as_mut().unwrap().session.as_mut().unwrap().step = "sweeping".into();
        assert_eq!(eddy_step(&d), Some(EddyStep::Sweep));
        let e = d.eddy.as_mut().unwrap();
        e.session = None;
        e.last_result = Some(EddyLastResult {
            ok: true,
            message: "ok".into(),
            calibration: None,
        });
        assert_eq!(eddy_step(&d), Some(EddyStep::HomeZ));
        homed(&mut d, [true; 3]);
        assert_eq!(eddy_step(&d), Some(EddyStep::Done));
        // A failed accept: back to the start, not to Home Z.
        d.eddy.as_mut().unwrap().last_result.as_mut().unwrap().ok = false;
        assert_eq!(eddy_step(&d), Some(EddyStep::Start));
    }

    #[test]
    fn what_runs_and_how_it_aborts() {
        let mut d = doc();
        d.eddy = None;
        assert_eq!(running(&d, None), None);
        d.queue.running = Some("gcode.run".into());
        let r = running(&d, Some("bed-mesh")).unwrap();
        assert_eq!(
            (r.label.as_str(), r.halts),
            ("Measuring the bed mesh", true)
        );
        let r = running(&d, None).unwrap();
        assert_eq!(r.label, "A G-code command is running");
        assert!(!r.abortable, "another client's G-code: shown, no Abort");
        d.queue.running = Some("heater.calibrate".into());
        let r = running(&d, None).unwrap();
        assert!(!r.halts && r.by == AbortBy::Machine && r.abortable);
        // Homing: Abort offered, and it says it halts.
        d.queue.running = Some("machine.home".into());
        let r = running(&d, None).unwrap();
        assert_eq!(
            (r.label.as_str(), r.halts, r.abortable),
            ("Homing", true, true)
        );
        // An operation's name counts only with its own method: a stale
        // name never labels the next command.
        for (method, op) in [
            ("gcode.run", "resonance"),
            ("gcode.run", "heater-calibrate"),
            ("machine.recover", "resonance"),
            ("machine.jog", "bed-mesh"),
        ] {
            d.queue.running = Some(method.into());
            let r = running(&d, Some(op)).unwrap();
            assert!(!r.abortable, "{method} with {op}: {r:?}");
            assert!(
                !r.label.contains("resonance")
                    && !r.label.contains("heater")
                    && !r.label.contains("mesh"),
                "{method} with {op}: {r:?}"
            );
        }
        // Ordinary commands of other clients: shown, never offered.
        for m in [
            "machine.jog",
            "machine.recover",
            "config.reload",
            "session.reconnect",
            "machine.force_move",
        ] {
            d.queue.running = Some(m.into());
            let r = running(&d, None).unwrap();
            assert!(!r.abortable, "{m}");
        }
        d.queue.running = Some("gcode.run".into());
        for op in ["z-tilt", "quad-gantry-level"] {
            let r = running(&d, Some(op)).unwrap();
            assert_eq!(
                (r.label.as_str(), r.halts, r.abortable),
                ("Levelling Z", true, true)
            );
        }
        d.queue.running = None;
        d.eddy = Some(eddy());
        d.eddy.as_mut().unwrap().session = Some(EddySessionState {
            id: 1,
            started_by: 1,
            step: "open".into(),
        });
        assert_eq!(running(&d, None).unwrap().by, AbortBy::EddyEnd);
        d.eddy.as_mut().unwrap().session.as_mut().unwrap().step = "sweeping".into();
        let r = running(&d, None).unwrap();
        assert!(r.halts && r.by == AbortBy::Machine);
        // During a job: nothing to abort here.
        d.eddy = None;
        d.queue.running = Some("job.start".into());
        d.summary = Summary::Printing;
        assert_eq!(running(&d, None), None);
    }

    /// The config's reason for an axis comes before the machine's state
    /// (the order the daemon and `ks-tui` use), and Abort is not touched.
    #[test]
    fn the_config_reason_comes_first() {
        use kiseki_api::objects::{CapabilitiesObj, Capability};
        let mut d = doc();
        homed(&mut d, [true; 3]);
        d.summary = Summary::Printing;
        let x = Extra {
            capabilities: Some(CapabilitiesObj {
                resonance_y: Some(Capability {
                    available: false,
                    reason: Some("no accelerometer measures Y".into()),
                }),
                ..CapabilitiesObj::default()
            }),
            ..Extra::default()
        };
        let w = why(Some(&d), &x, true, None, [None, None], None);
        assert_eq!(w.resonance[0].as_deref(), Some("Not during a job."));
        assert_eq!(
            w.resonance[1].as_deref(),
            Some("no accelerometer measures Y")
        );
        assert!(w.abort.unwrap().starts_with("Not during a job"));
    }

    #[test]
    fn the_reasons() {
        let mut d = doc();
        homed(&mut d, [true; 3]);
        let x = Extra::default();
        let none = || [None, None];
        let no = |n: &str| Some(format!("No {n} result to apply."));
        let w = why(Some(&d), &x, true, None, [None, no("Y")], None);
        assert_eq!(w.probe, None);
        assert_eq!(w.clear.as_deref(), Some("No mesh is held."));
        assert_eq!(w.apply[0], None);
        assert_eq!(w.apply[1], no("Y"));
        assert_eq!(w.heat.as_deref(), Some("No heater."));
        assert_eq!(w.abort.as_deref(), Some("Nothing is running."));
        // Every axis must be homed to probe; X and Y to shake.
        for h in [
            [false, true, true],
            [true, false, true],
            [true, true, false],
        ] {
            homed(&mut d, h);
            let w = why(Some(&d), &x, true, None, none(), None);
            assert_eq!(w.probe.as_deref(), Some("Home X, Y and Z first."), "{h:?}");
            assert_eq!(w.resonance[0].is_some(), !(h[0] && h[1]), "{h:?}");
            assert_eq!(w.resonance[1].is_some(), !(h[0] && h[1]), "{h:?}");
        }
        homed(&mut d, [true, true, false]);
        let w = why(Some(&d), &x, true, None, none(), None);
        assert_eq!(w.probe.as_deref(), Some("Home X, Y and Z first."));
        assert_eq!(w.resonance, [None, None]);
        // A heater that takes no target is refused, with why.
        let w = why(Some(&d), &x, true, None, none(), Some(("hotend", 0.0)));
        assert_eq!(w.heat.as_deref(), Some("hotend takes no target."));
        let r = running(
            &{
                let mut d = d.clone();
                d.queue.running = Some("resonance.measure".into());
                d
            },
            None,
        );
        let w = why(Some(&d), &x, true, r.as_ref(), none(), None);
        assert!(w.probe.unwrap().contains("one at a time"));
        assert_eq!(w.abort, None);
        // Another client's jog: no Abort here.
        let r = running(
            &{
                let mut d = d.clone();
                d.queue.running = Some("machine.jog".into());
                d
            },
            None,
        );
        let w = why(Some(&d), &x, true, r.as_ref(), none(), None);
        assert!(w.abort.is_some());
        d.summary = Summary::Printing;
        let w = why(Some(&d), &x, true, None, none(), None);
        assert_eq!(w.probe.as_deref(), Some("Not during a job."));
        assert_eq!(w.clear.as_deref(), Some("Not during a job."));
        assert_eq!(w.eddy.as_deref(), Some("Not during a job."));
        assert!(w.abort.unwrap().starts_with("Not during a job"));
        d.summary = Summary::Faulted;
        let w = why(Some(&d), &x, true, None, none(), None);
        assert_eq!(
            w.clear.as_deref(),
            Some("The machine is halted: Recover first.")
        );
        let w = why(Some(&d), &x, false, None, none(), None);
        assert_eq!(w.heat.as_deref(), Some("Not connected to ks-printer."));
        // A heater that is on cannot be calibrated.
        let mut d = doc();
        d.heaters[0].target = 200.0;
        let h = d.heaters[0].name.clone();
        let w = why(Some(&d), &x, true, None, none(), Some((&h, 215.0)));
        assert_eq!(w.heat, Some(format!("{h} is on: turn it off first.")));
    }

    #[test]
    fn the_mesh_from_above() {
        let m: MeshState = serde_json::from_value(serde_json::json!({
            "min": [0.0, 0.0], "max": [10.0, 10.0], "count": [2, 2],
            "z": [[-0.1, 0.0], [0.05, 0.2]], "reference": [0.0, 0.0], "shift": 0.0,
            "fade": [0.0, 0.0],
            "stats": {"min": -0.1, "max": 0.2, "range": 0.3, "rms_from_plane": 0.0, "mean": 0.0},
            "active": true, "text": []
        }))
        .unwrap();
        let (c, r, v) = cells(&m);
        assert_eq!((c, r), (2, 2));
        // The back row (highest Y) first.
        let t: Vec<&str> = v.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(t, ["+0.05", "+0.20", "\u{2212}0.10", "0.00"]);
        assert_eq!(v[1].rgb, RAMP[4]);
        assert_eq!(v[2].rgb, RAMP[0]);
        assert_eq!(scale(&m), (-0.1, 0.2, false));
    }

    /// A flat bed looks flat: a range far under the scale's least span is
    /// drawn in the middle colour, not blue to red.
    #[test]
    fn a_flat_bed_looks_flat() {
        let m: MeshState = serde_json::from_value(serde_json::json!({
            "min": [0.0, 0.0], "max": [10.0, 10.0], "count": [3, 2],
            "z": [[-0.0001, 0.0, 0.0001], [0.00005, -0.00005, 0.0]],
            "reference": [0.0, 0.0], "shift": 0.0, "fade": [0.0, 0.0],
            "stats": {"min": -0.0001, "max": 0.0001, "range": 0.0002, "rms_from_plane": 0.0, "mean": 0.0},
            "active": true, "text": []
        }))
        .unwrap();
        let (lo, hi, widened) = scale(&m);
        assert!(widened);
        assert!((lo + MIN_SPAN / 2.0).abs() < 1e-12 && (hi - MIN_SPAN / 2.0).abs() < 1e-12);
        let (_, _, v) = cells(&m);
        let mid = RAMP[2];
        let ch = |c: u32, s: u32| i32::try_from((c >> s) & 0xff).unwrap();
        for c in &v {
            for sh in [0, 8, 16] {
                assert!(
                    (ch(c.rgb, sh) - ch(mid, sh)).abs() <= 2,
                    "{:06x} is not the middle colour {mid:06x}",
                    c.rgb
                );
            }
            assert_eq!(c.text, "0.00");
        }
    }

    #[test]
    fn abort_answers_said() {
        let a = |effect, running: Option<&str>| AbortResult {
            running: running.map(str::to_string),
            effect,
        };
        assert_eq!(
            abort_outcome(&a(AbortEffect::Signalled, Some("gcode.run"))),
            Ok(())
        );
        assert!(
            abort_outcome(&a(AbortEffect::Nothing, None))
                .unwrap_err()
                .contains("nothing")
        );
        let e = abort_outcome(&a(AbortEffect::NotAbortable, Some("machine.recover"))).unwrap_err();
        assert!(e.starts_with("machine.recover cannot be aborted"), "{e}");
    }

    #[test]
    fn the_shaper_to_apply_is_the_daemons_latest() {
        let r = |f: f64, error: Option<&str>, unresolved: bool| -> ResonanceLastResult {
            serde_json::from_value(serde_json::json!({
                "x": {"result": {
                    "axis": "x", "t_s": 1.0,
                    "check": {"axis": "x", "accel": "a", "device": "d", "sample_rate": 1600,
                              "band": [5.0, 133.0], "max_accel": 6000.0, "peak_velocity": 80.0,
                              "travel": [-4.0, 4.0], "start": 150.0, "duration_s": 61.0,
                              "segment_rate": 1000.0, "segment_capacity": 64.0,
                              "min_lobe_usteps": 12.0, "stream_s": 70},
                    "modes": [],
                    "candidates": [{"shaper": "zv", "frequency": f, "damping": 0.1, "remaining": 0.05,
                                    "worst": 0.1, "passes": true, "length_ms": 9.0,
                                    "corner_cut_mm": 0.01, "config_line": "x"}],
                    "suggested": 0, "flagged": false, "unresolved": unresolved, "tolerance": 0.05,
                    "config_text": "x", "direction": [1.0, 0.0, 0.0], "gain": 1.0, "scale": 1.0,
                    "samples": 1, "lost": 0, "overflows": 0, "alignment_ms": 0.0,
                    "plot": {"frequency": [], "gain": [], "coherence": [], "used": [], "shaped": []},
                    "output": []}, "error": error, "cleared": false},
                "y": {"result": null, "error": null, "cleared": true}
            }))
            .unwrap()
        };
        assert_eq!(
            suggestion(&r(47.9, None, false), 0),
            Ok(("zv".into(), 47.9))
        );
        assert_eq!(
            suggestion(&r(47.9, None, false), 1),
            Err("The Y result was cleared: measure again.".into())
        );
        assert!(
            suggestion(&r(47.9, Some("lost"), false), 0)
                .unwrap_err()
                .contains("no result")
        );
        assert!(
            suggestion(&r(47.9, None, true), 0)
                .unwrap_err()
                .contains("not clear")
        );
        // The check before an apply: exactly the kind and frequency shown.
        assert_eq!(
            still_shown(suggestion(&r(47.9, None, false), 0), "zv", 47.9, "X"),
            Ok(())
        );
        let e = still_shown(suggestion(&r(48.1, None, false), 0), "zv", 47.9, "X").unwrap_err();
        assert!(
            e.contains("now ZV 48.1 Hz") && e.contains("not applied"),
            "{e}"
        );
        assert!(still_shown(suggestion(&r(47.9, None, false), 0), "mzv", 47.9, "X").is_err());
        assert!(still_shown(suggestion(&r(47.9, Some("e"), false), 0), "zv", 47.9, "X").is_err());
    }
}
