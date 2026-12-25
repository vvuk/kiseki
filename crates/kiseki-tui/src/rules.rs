// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The enable rules of the panels: a port of the web page's
//! `web/src/lib/control/controls.ts` (`stateWhy`, `reasons`, `jogWhy`,
//! `allOffBlocked`, `machineReasons`) with the same reasons, word for
//! word. The daemon stays the authority: an action enabled here may still
//! be refused, and the refusal is shown.

use crate::panel::PanelId;
use kiseki_api::Summary;

/// Why an action is off while a job runs or is paused.
pub const JOB_WHY: &str = "Unavailable while a job is running.";

/// Why the file a job prints cannot be deleted.
pub const JOB_FILE: &str = "The running job prints this file: it cannot be deleted";

/// Whether `why` (a reason of this module) is only the job's state: one
/// runs, or the last one ended (the Job panel shows which). The
/// panels do not spell such a reason out: the key is drawn struck through,
/// a panel the job locks says so in its title ([`locked`]), and the
/// reason is flashed when the key is pressed.
pub fn is_job(why: &str) -> bool {
    why == JOB_WHY || why == JOB_FILE || why.starts_with(NOT_IN_JOB) || why.starts_with(JOB_IS)
}

const NOT_IN_JOB: &str = "Not during a job";
const JOB_IS: &str = "The job is ";

/// Whether a job locks the whole of `panel` now: its title says so.
/// `summary`: `None` while the state is not live.
pub fn locked(panel: PanelId, summary: Option<Summary>) -> bool {
    matches!(summary, Some(Summary::Printing | Summary::Paused))
        && (panel == PanelId::Toolhead || panel.tool())
}

/// Why the TUI cannot act on the printer's state now (`None`: it can):
/// the session is not up, or it is up and its state is not live yet
/// (`stale`: the shell's reason, as `Screen::stale_why`). Every action's
/// reason then; the emergency stop is not gated by it.
pub fn state_why(session_up: bool, stale: Option<&str>) -> Option<String> {
    if !session_up {
        return Some("Not connected".into());
    }
    stale.map(|w| format!("State not live: {w}"))
}

fn no_machine(blocked: Option<&str>, summary: Option<Summary>) -> Option<String> {
    if let Some(b) = blocked {
        return Some(b.to_string());
    }
    Some(
        match summary {
            Some(Summary::Idle | Summary::Printing | Summary::Paused) => return None,
            Some(Summary::Faulted) => {
                "The machine is faulted: Recover first (Machine panel or the banner)"
            }
            Some(Summary::Connecting) => "The machine is coming up",
            Some(Summary::NoDevice) => "No device: the machine is not up",
            Some(Summary::ConfigError) => "The config has errors: no machine",
            Some(Summary::Shutdown) => "The machine is shut down",
            None => "No state yet",
        }
        .to_string(),
    )
}

/// Why each control of the panels is disabled (`None`: enabled).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reasons {
    /// Jog, home: idle only. Jog also needs the axis homed ([`jog_why`]).
    pub moves: Option<String>,
    /// A heater target, a fan: also during a job.
    pub heat: Option<String>,
    /// Speed and flow factors: also during a job.
    pub factors: Option<String>,
    /// The live G-code offset: whenever connected.
    pub offset: Option<String>,
    /// Pause the job.
    pub pause: Option<String>,
    /// Resume it.
    pub resume: Option<String>,
    /// Cancel it.
    pub cancel: Option<String>,
    /// Start a print (idle only).
    pub print: Option<String>,
    /// Run a macro (also during a job, where the daemon's job allow-list
    /// applies to every line it gives).
    pub macro_run: Option<String>,
}

/// The reasons for `summary` and the job's state (`None` or `none`: no
/// job). `blocked`: [`state_why`], every control's reason when set.
pub fn reasons(blocked: Option<&str>, summary: Option<Summary>, job: Option<&str>) -> Reasons {
    let none = no_machine(blocked, summary);
    let in_job = matches!(summary, Some(Summary::Printing | Summary::Paused));
    let job = job.filter(|j| *j != "none");
    let nc = blocked.map(str::to_string);
    Reasons {
        moves: none.clone().or_else(|| in_job.then(|| JOB_WHY.into())),
        heat: none.clone(),
        factors: none.clone(),
        print: none.clone().or_else(|| in_job.then(|| JOB_WHY.into())),
        macro_run: none,
        offset: nc.clone(),
        pause: nc.clone().or_else(|| match job {
            Some("running") => None,
            Some(j) => Some(format!("{JOB_IS}{j}")),
            None => Some("No job is printing".into()),
        }),
        resume: nc.clone().or_else(|| match job {
            Some("paused" | "pausing") => None,
            Some(j) => Some(format!("{JOB_IS}{j}, not paused")),
            None => Some("No job".into()),
        }),
        cancel: nc.or_else(|| match job {
            Some("cancelling" | "done" | "cancelled" | "failed") => {
                job.map(|j| format!("{JOB_IS}{j}"))
            }
            Some(_) => None,
            None => Some("No job".into()),
        }),
    }
}

/// Why a jog of `axis` (0 X, 1 Y, 2 Z) is disabled: the move rule, then
/// the axis must be homed.
pub fn jog_why(r: &Reasons, axis: usize, homed: Option<[bool; 3]>) -> Option<String> {
    if let Some(m) = &r.moves {
        return Some(m.clone());
    }
    let Some(h) = homed else {
        return Some("No toolhead: the printer serves none".into());
    };
    let name = ["X", "Y", "Z"].get(axis).copied().unwrap_or("?");
    (!h.get(axis).copied().unwrap_or(false)).then(|| format!("{name} is not homed: home it first"))
}

/// Why "all heaters off" is disabled (`None`: enabled). A convenience,
/// not a safety stop; the daemon takes it only while idle (user decision
/// 2026-12-07).
pub fn all_off_blocked(
    summary: Option<Summary>,
    running: Option<&str>,
    eddy_session: bool,
) -> Option<String> {
    match summary {
        Some(Summary::Idle) => {}
        Some(Summary::Printing | Summary::Paused) => return Some(JOB_WHY.into()),
        Some(Summary::Faulted) => {
            return Some("The machine is faulted: a fault turns every heater off".into());
        }
        None => return Some("Not connected".into()),
        Some(_) => return Some("Only while the printer is idle: no machine".into()),
    }
    if let Some(r) = running.filter(|r| !r.is_empty()) {
        return Some(format!("Only while the printer is idle: {r} is running"));
    }
    eddy_session
        .then(|| "Only while the printer is idle: an eddy calibration session is open".into())
}

/// Why each Machine action is disabled (`None`: enabled).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MachineReasons {
    /// `machine.recover`.
    pub recover: Option<String>,
    /// `session.reconnect`.
    pub reconnect: Option<String>,
    /// `config.reload`.
    pub reload: Option<String>,
    /// `machine.abort`: the running console or typed command; not during
    /// a job.
    pub abort: Option<String>,
    /// `queue.clear`: commands waiting behind the running one.
    pub clear: Option<String>,
    /// `machine.skip_dwell`.
    pub skip: Option<String>,
}

/// The Machine actions' reasons for `summary` and the queue (`running`:
/// the command running, `pending`: how many wait), as the web page's
/// `machineReasons`.
pub fn machine_reasons(
    blocked: Option<&str>,
    summary: Option<Summary>,
    running: Option<&str>,
    pending: u32,
) -> MachineReasons {
    if let Some(b) = blocked {
        let b = Some(b.to_string());
        return MachineReasons {
            recover: b.clone(),
            reconnect: b.clone(),
            reload: b.clone(),
            abort: b.clone(),
            clear: b.clone(),
            skip: b,
        };
    }
    let s = summary.map_or_else(|| "no state".to_string(), |s| s.to_string());
    let in_job = matches!(summary, Some(Summary::Printing | Summary::Paused));
    let machine = in_job || summary == Some(Summary::Idle);
    let not_job = |ok: bool| {
        if ok {
            None
        } else if in_job {
            Some(format!("{NOT_IN_JOB} ({s}): cancel it first"))
        } else {
            Some(format!("Not while {s}"))
        }
    };
    MachineReasons {
        recover: (!matches!(summary, Some(Summary::Faulted | Summary::Idle)))
            .then(|| format!("Nothing to recover: the printer is {s}")),
        reconnect: not_job(matches!(
            summary,
            Some(Summary::NoDevice | Summary::Idle | Summary::Faulted | Summary::Shutdown)
        )),
        // While connecting too: the reload waits for the bring-up, then runs.
        reload: not_job(matches!(
            summary,
            Some(
                Summary::ConfigError
                    | Summary::NoDevice
                    | Summary::Connecting
                    | Summary::Idle
                    | Summary::Faulted
                    | Summary::Shutdown
            )
        )),
        abort: if in_job {
            Some(format!(
                "{NOT_IN_JOB} ({s}): cancel the job, or the emergency stop"
            ))
        } else if running.is_none_or(str::is_empty) {
            Some("No command is running".into())
        } else {
            None
        },
        clear: if !machine {
            Some(format!("No machine ({s})"))
        } else if pending == 0 {
            Some("No command is waiting".into())
        } else {
            None
        },
        skip: (!machine).then(|| format!("No machine ({s})")),
    }
}

/// Why excluding an object is disabled (`None`: enabled): the state's
/// reason first, then the job's state, then the last object left (the
/// web page's `excludeReasons`; a request in flight is the gate's).
pub fn exclude_why(blocked: Option<&str>, job: Option<&str>, live: usize) -> Option<String> {
    if let Some(b) = blocked {
        return Some(b.to_string());
    }
    match job {
        Some("running" | "pausing" | "paused") => {}
        Some(j) => {
            return Some(format!(
                "The job is {j}: only a running, pausing or paused job takes exclusions"
            ));
        }
        None => return Some("No job".into()),
    }
    (live <= 1).then(|| "It is the last object left: it cannot be excluded".into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The cases of `controls.test.ts`, same reasons.
    #[test]
    fn reasons_follow_the_web_page() {
        let idle = reasons(None, Some(Summary::Idle), None);
        assert_eq!(idle.moves, None);
        assert_eq!(idle.heat, None);
        assert_eq!(idle.pause.as_deref(), Some("No job is printing"));
        assert_eq!(idle.cancel.as_deref(), Some("No job"));
        let p = reasons(None, Some(Summary::Printing), Some("running"));
        assert_eq!(p.moves.as_deref(), Some(JOB_WHY));
        assert_eq!(p.heat, None);
        assert_eq!(p.pause, None);
        assert_eq!(p.resume.as_deref(), Some("The job is running, not paused"));
        assert_eq!(p.cancel, None);
        let q = reasons(None, Some(Summary::Paused), Some("paused"));
        assert_eq!(q.resume, None);
        assert_eq!(q.pause.as_deref(), Some("The job is paused"));
        let f = reasons(None, Some(Summary::Faulted), None);
        assert_eq!(
            f.heat.as_deref(),
            Some("The machine is faulted: Recover first (Machine panel or the banner)")
        );
        assert_eq!(f.offset, None);
        let c = reasons(None, Some(Summary::Printing), Some("cancelling"));
        assert_eq!(c.cancel.as_deref(), Some("The job is cancelling"));
        let nc = reasons(Some("Not connected"), Some(Summary::Idle), None);
        assert_eq!(nc.offset.as_deref(), Some("Not connected"));
        assert_eq!(nc.moves.as_deref(), Some("Not connected"));
        assert_eq!(nc.cancel.as_deref(), Some("Not connected"));
        assert_eq!(
            reasons(None, None, None).heat.as_deref(),
            Some("No state yet")
        );
    }

    #[test]
    fn print_macro_and_exclude() {
        let p = reasons(None, Some(Summary::Printing), Some("running"));
        assert_eq!(p.print.as_deref(), Some(JOB_WHY));
        assert_eq!(p.macro_run, None);
        assert_eq!(reasons(None, Some(Summary::Idle), None).print, None);
        assert_eq!(exclude_why(None, Some("running"), 3), None);
        assert_eq!(
            exclude_why(None, Some("running"), 1).as_deref(),
            Some("It is the last object left: it cannot be excluded")
        );
        assert!(
            exclude_why(None, Some("cancelling"), 3)
                .unwrap()
                .contains("cancelling")
        );
        assert_eq!(
            exclude_why(Some("Not connected"), Some("running"), 3).as_deref(),
            Some("Not connected")
        );
    }

    #[test]
    fn jog_needs_the_axis_homed() {
        let idle = reasons(None, Some(Summary::Idle), None);
        assert_eq!(
            jog_why(&idle, 2, Some([true, true, false])).as_deref(),
            Some("Z is not homed: home it first")
        );
        assert_eq!(jog_why(&idle, 0, Some([true, true, false])), None);
        assert_eq!(
            jog_why(&idle, 0, None).as_deref(),
            Some("No toolhead: the printer serves none")
        );
    }

    /// What a job takes away is not spelled out in the panels; every
    /// other reason is.
    #[test]
    fn a_jobs_reasons_are_told_from_the_others() {
        let r = reasons(None, Some(Summary::Printing), Some("running"));
        let m = machine_reasons(None, Some(Summary::Printing), None, 0);
        for w in [
            r.moves,
            r.print,
            r.resume,
            m.reconnect,
            m.reload,
            m.abort,
            Some(JOB_FILE.into()),
        ] {
            assert!(is_job(&w.clone().unwrap()), "{w:?}");
        }
        let f = reasons(None, Some(Summary::Faulted), None);
        let nc = reasons(Some("Not connected"), None, None);
        for w in [f.moves, f.heat, nc.moves, m.clear, m.recover] {
            assert!(!is_job(&w.clone().unwrap()), "{w:?}");
        }
        assert!(locked(PanelId::Toolhead, Some(Summary::Paused)));
        assert!(locked(PanelId::Mesh, Some(Summary::Printing)));
        assert!(!locked(PanelId::Temps, Some(Summary::Printing)));
        assert!(!locked(PanelId::Toolhead, Some(Summary::Faulted)));
        assert!(!locked(PanelId::Toolhead, None));
    }

    #[test]
    fn all_off_only_while_idle() {
        assert_eq!(all_off_blocked(Some(Summary::Idle), None, false), None);
        assert_eq!(
            all_off_blocked(Some(Summary::Printing), None, false).as_deref(),
            Some(JOB_WHY)
        );
        assert_eq!(
            all_off_blocked(Some(Summary::Idle), Some("gcode.run"), false).as_deref(),
            Some("Only while the printer is idle: gcode.run is running")
        );
        assert_eq!(
            all_off_blocked(Some(Summary::Idle), None, true).as_deref(),
            Some("Only while the printer is idle: an eddy calibration session is open")
        );
        assert_eq!(
            all_off_blocked(None, None, false).as_deref(),
            Some("Not connected")
        );
    }

    #[test]
    fn machine_actions() {
        let m = machine_reasons(None, Some(Summary::Faulted), None, 0);
        assert_eq!(m.recover, None);
        assert_eq!(m.reconnect, None);
        assert_eq!(m.reload, None);
        assert_eq!(m.skip.as_deref(), Some("No machine (faulted)"));
        let m = machine_reasons(None, Some(Summary::Idle), Some("gcode.run"), 2);
        assert_eq!((m.abort, m.clear, m.skip), (None, None, None));
        let m = machine_reasons(None, Some(Summary::Idle), None, 0);
        assert_eq!(m.abort.as_deref(), Some("No command is running"));
        assert_eq!(m.clear.as_deref(), Some("No command is waiting"));
        assert_eq!(
            machine_reasons(None, Some(Summary::ConfigError), None, 0).reload,
            None
        );
        let m = machine_reasons(None, Some(Summary::Connecting), None, 0);
        assert_eq!(m.reload, None);
        assert_eq!(m.reconnect.as_deref(), Some("Not while connecting"));
        let m = machine_reasons(None, Some(Summary::Printing), Some("job"), 0);
        assert_eq!(
            m.abort.as_deref(),
            Some("Not during a job (printing): cancel the job, or the emergency stop")
        );
        assert_eq!(
            m.reload.as_deref(),
            Some("Not during a job (printing): cancel it first")
        );
        let m = machine_reasons(None, Some(Summary::Printing), None, 0);
        assert_eq!(
            m.recover.as_deref(),
            Some("Nothing to recover: the printer is printing")
        );
        assert_eq!(
            m.reconnect.as_deref(),
            Some("Not during a job (printing): cancel it first")
        );
        assert_eq!(
            state_why(true, Some("connecting")).as_deref(),
            Some("State not live: connecting")
        );
        assert_eq!(state_why(false, None).as_deref(), Some("Not connected"));
    }
}
