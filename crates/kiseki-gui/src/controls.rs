// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which controls the screens enable, and why the others are disabled,
//! from the state the daemon last served: the same rules as the web
//! interface's control panels. The daemon stays the authority: an
//! enabled control may still be refused, and the refusal is shown.
#![forbid(unsafe_code)]

use kiseki_api::{StateDoc, Summary};

use crate::msg::Extra;

/// Why each control is disabled (`None`: enabled).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Why {
    /// Jog, home, motors off: idle only.
    pub motion: Option<String>,
    /// Jog of X, Y, Z: also the axis homed.
    pub jog: [Option<String>; 3],
    /// A heater target, a preset.
    pub heat: Option<String>,
    /// All heaters off: idle only, nothing running.
    pub all_off: Option<String>,
    /// The speed and flow factors.
    pub factors: Option<String>,
    /// The Z offset: whenever connected.
    pub offset: Option<String>,
    /// The part fan.
    pub fan: Option<String>,
    /// Pause.
    pub pause: Option<String>,
    /// Resume.
    pub resume: Option<String>,
    /// Cancel.
    pub cancel: Option<String>,
    /// Print a file: a machine, no job.
    pub print: Option<String>,
    /// Delete a file: whenever connected (the daemon refuses the file
    /// being printed).
    pub delete: Option<String>,
    /// Run a macro: a machine, not during a job (printing or paused).
    pub macros: Option<String>,
    /// Reconnect, reload the config: not during a job.
    pub machine: Option<String>,
}

fn s(x: &str) -> Option<String> {
    Some(x.to_string())
}

/// Why there is no machine to act on.
fn no_machine(summary: Summary) -> Option<String> {
    match summary {
        Summary::Idle | Summary::Printing | Summary::Paused => None,
        Summary::Faulted => s("The machine is halted: Recover first."),
        Summary::Connecting => s("The machine is coming up."),
        Summary::NoDevice => s("No device: the machine is not up."),
        Summary::ConfigError => s("The config has errors: no machine."),
        Summary::Shutdown => s("The machine is shut down."),
    }
}

/// The reasons for `doc` (`None`, or `up` false: the connection is not
/// there, every control is disabled for that).
pub fn why(doc: Option<&StateDoc>, extra: &Extra, up: bool) -> Why {
    let Some(doc) = doc.filter(|_| up) else {
        let w = s("Not connected to ks-printer.");
        return Why {
            motion: w.clone(),
            jog: [w.clone(), w.clone(), w.clone()],
            heat: w.clone(),
            all_off: w.clone(),
            factors: w.clone(),
            offset: w.clone(),
            fan: w.clone(),
            pause: w.clone(),
            resume: w.clone(),
            cancel: w.clone(),
            print: w.clone(),
            delete: w.clone(),
            macros: w.clone(),
            machine: w,
        };
    };
    let none = no_machine(doc.summary);
    let in_job = matches!(doc.summary, Summary::Printing | Summary::Paused);
    let motion = none
        .clone()
        .or_else(|| in_job.then(|| "Not during a job.".to_string()));
    let homed = doc.machine.as_ref().map_or([false; 3], |m| m.homed);
    let jog = [0, 1, 2].map(|i| {
        motion.clone().or_else(|| {
            (!homed[i]).then(|| format!("{} is not homed: home it first.", ["X", "Y", "Z"][i]))
        })
    });
    let all_off = match doc.summary {
        Summary::Idle => doc
            .queue
            .running
            .as_ref()
            .map(|r| format!("Only when idle: {r} is running."))
            .or_else(|| {
                doc.eddy
                    .as_ref()
                    .and_then(|e| e.session.as_ref())
                    .map(|_| "Only when idle: eddy calibration open.".into())
            }),
        Summary::Printing | Summary::Paused => s("Only when idle; STOP is the safety stop."),
        Summary::Faulted => s("Halted: every heater is off."),
        _ => s("Only when idle: no machine."),
    };
    let fan = none.clone().or_else(|| match &extra.part_fan {
        None => s("No part fan."),
        Some(f) => f.rule.as_ref().map(|r| format!("Set by its rule ({r}).")),
    });
    let job = doc.job.as_ref().map(|j| j.state.as_str());
    let pause = match job {
        Some("running") => None,
        Some(j) => Some(format!("The job is {j}.")),
        None => s("No job is printing."),
    };
    let resume = match job {
        Some("paused" | "pausing") => None,
        Some(j) => Some(format!("The job is {j}, not paused.")),
        None => s("No job."),
    };
    let cancel = match job {
        Some("cancelling" | "done" | "cancelled" | "failed") => {
            Some(format!("The job is {}.", job.unwrap_or_default()))
        }
        Some(_) => None,
        None => s("No job."),
    };
    let print = none
        .clone()
        .or_else(|| in_job.then(|| "Not during a job.".to_string()));
    // A macro may move the head or heat: not during a job, paused or
    // not (as Move).
    let macros = none
        .clone()
        .or_else(|| in_job.then(|| "Not during a job.".to_string()));
    let machine = in_job.then(|| "Not during a job.".to_string());
    Why {
        print,
        delete: None,
        macros,
        machine,
        motion,
        jog,
        heat: none.clone(),
        all_off,
        factors: none.clone().or_else(|| {
            extra
                .factors
                .is_none()
                .then(|| "ks-printer serves no factors.".into())
        }),
        offset: None,
        fan,
        pause,
        resume,
        cancel,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::msg::PartFan;

    fn fixture(name: &str) -> StateDoc {
        crate::model::read_doc(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../kiseki-tui/tests/fixtures")
                .join(format!("{name}.json")),
        )
        .unwrap()
    }

    fn extra() -> Extra {
        Extra {
            limits: vec![("hotend".into(), Some(260.0))],
            factors: Some((100.0, 100.0)),
            part_fan: Some(PartFan {
                name: "part".into(),
                rule: None,
            }),
            hotend: Some("hotend".into()),
            ..Default::default()
        }
    }

    #[test]
    fn idle_not_homed() {
        let w = why(Some(&fixture("idle")), &extra(), true);
        assert_eq!(w.motion, None);
        assert_eq!(w.jog[0].as_deref(), Some("X is not homed: home it first."));
        assert_eq!(w.heat, None);
        assert_eq!(w.all_off, None);
        assert_eq!(w.cancel.as_deref(), Some("No job."));
    }

    #[test]
    fn printing() {
        let w = why(Some(&fixture("printing")), &extra(), true);
        assert!(w.motion.as_deref().unwrap().starts_with("Not during a job"));
        assert_eq!(w.jog[2], w.motion);
        assert_eq!(w.heat, None);
        assert!(w.all_off.is_some());
        assert_eq!(w.factors, None);
        assert_eq!(w.offset, None);
        assert_eq!(w.fan, None);
        assert_eq!(w.cancel, None);
        assert_eq!(w.pause, None);
        assert!(w.resume.is_some());
        assert_eq!(w.macros.as_deref(), Some("Not during a job."));
        let mut paused = fixture("printing");
        paused.summary = Summary::Paused;
        let w = why(Some(&paused), &extra(), true);
        assert_eq!(w.macros.as_deref(), Some("Not during a job."), "paused too");
    }

    #[test]
    fn halted_and_not_connected() {
        let w = why(Some(&fixture("halted")), &extra(), true);
        assert_eq!(
            w.heat.as_deref(),
            Some("The machine is halted: Recover first.")
        );
        assert_eq!(w.offset, None, "the offset is taken in every state");
        let w = why(Some(&fixture("idle")), &extra(), false);
        assert!(w.offset.is_some() && w.motion.is_some() && w.heat.is_some());
        let mut e = extra();
        e.part_fan = Some(PartFan {
            name: "part".into(),
            rule: Some("cool".into()),
        });
        e.factors = None;
        let w = why(Some(&fixture("printing")), &e, true);
        assert_eq!(w.fan.as_deref(), Some("Set by its rule (cool)."));
        assert!(w.factors.is_some());
    }
}
