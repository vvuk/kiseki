// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `printer.gcode.script`: a script into the steps the shim takes. Pure:
//! text in, a list of steps out.
//!
//! Most lines are Kiseki G-code and go to the daemon's `gcode.run`, one
//! after the other, stopping at the first error. A handful of Klipper
//! commands are not G-code in Kiseki at all but typed API methods; the
//! front ends send them, so they are intercepted here
//! (`docs/moonraker-shim-proposal.md` section 7):
//!
//! | script line | what the shim does |
//! |---|---|
//! | `PAUSE` | `job.pause` |
//! | `RESUME` | `job.resume` |
//! | `CANCEL_PRINT` | `job.cancel` |
//! | `M112` | `estop` |
//! | `RESTART` | `config.reload` |
//! | `FIRMWARE_RESTART` | `machine.recover`, then `session.reconnect` |
//! | `SDCARD_PRINT_FILE FILENAME="x"` | `job.start` (what Moonraker's `printer.print.start` sends) |
//! | `SDCARD_RESET_FILE`, `CLEAR_PAUSE` | nothing: answered `ok` (no such state here) |
//! | `G28` | `machine.enable` **when the motors are released**, then the line itself |
//!
//! The last one is Klipper's own behaviour (its `G28` enables the
//! steppers it homes) and Kiseki's is not: the daemon refuses to home
//! with the motors released, and no front end has a button that enables
//! them. Without this a user could not home from Fluidd after an idle
//! release at all.
//!
//! The enable is only sent when the machine is `configured` (the motors
//! are released): a `G28` sent while the printer is live energises
//! nothing extra, and one that fails for its own reason (a bad
//! parameter, a guard's refusal) does not energise the motors first.
//! Kiseki's `machine.enable` has no per-axis form, so it enables every
//! motor where Klipper's `G28` would enable only the ones it homes, and
//! a home that fails leaves them energised (Kiseki has no idle release;
//! `M84` or the front end's "motors off" releases them).

/// One step of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A G-code line for `gcode.run`.
    Line(String),
    /// `job.pause`.
    Pause,
    /// `job.resume`.
    Resume,
    /// `job.cancel`.
    Cancel,
    /// `estop`.
    Estop,
    /// `config.reload`.
    Restart,
    /// `machine.recover` and `session.reconnect`.
    FirmwareRestart,
    /// `job.start` with this file.
    Print(String),
    /// Home: enable the motors first, then the line as it stands.
    Home(String),
    /// Accepted and does nothing.
    Nothing,
}

/// The command word of a line (upper case, without parameters).
fn word(line: &str) -> String {
    line.split([' ', '\t'])
        .next()
        .unwrap_or("")
        .to_ascii_uppercase()
}

/// The value of `KEY=` in a line, with `"` or `'` quotes taken off.
pub fn param(line: &str, key: &str) -> Option<String> {
    let upper = line.to_ascii_uppercase();
    let at = upper.find(&format!("{}=", key.to_ascii_uppercase()))?;
    let rest = line.get(at + key.len() + 1..)?.trim_start();
    let mut chars = rest.chars();
    match chars.next() {
        Some(q @ ('"' | '\'')) => {
            let text: String = chars.take_while(|c| *c != q).collect();
            Some(text)
        }
        Some(_) => Some(
            rest.split([' ', '\t'])
                .next()
                .unwrap_or("")
                .trim()
                .to_string(),
        ),
        None => None,
    }
}

/// One line into its step.
pub fn step(line: &str) -> Step {
    let line = line.trim();
    match word(line).as_str() {
        "PAUSE" => Step::Pause,
        "RESUME" => Step::Resume,
        "CANCEL_PRINT" => Step::Cancel,
        "M112" => Step::Estop,
        "RESTART" => Step::Restart,
        "FIRMWARE_RESTART" => Step::FirmwareRestart,
        "SDCARD_PRINT_FILE" => match param(line, "FILENAME") {
            Some(f) if !f.is_empty() => Step::Print(f),
            _ => Step::Line(line.to_string()),
        },
        "SDCARD_RESET_FILE" | "CLEAR_PAUSE" => Step::Nothing,
        "G28" => Step::Home(line.to_string()),
        _ => Step::Line(line.to_string()),
    }
}

/// A script into its steps: lines in order, empty ones dropped.
pub fn steps(script: &str) -> Vec<Step> {
    script
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(step)
        .collect()
}

/// The daemon calls one step makes, in order (empty: nothing to do).
/// `motors_released`: the machine is `configured`, so a home must enable
/// the motors first.
pub fn calls_of(step: &Step, motors_released: bool) -> Vec<kiseki_api::Call> {
    use kiseki_api::{Call, GcodeRunParams, JobStartParams};
    match step {
        Step::Line(line) => vec![Call::GcodeRun(GcodeRunParams { line: line.clone() })],
        Step::Pause => vec![Call::JobPause],
        Step::Resume => vec![Call::JobResume],
        Step::Cancel => vec![Call::JobCancel],
        Step::Estop => vec![Call::Estop],
        Step::Restart => vec![Call::ConfigReload],
        // A fault must be cleared before a session can come up again, and
        // the session is what `FIRMWARE_RESTART` is for.
        Step::FirmwareRestart => vec![Call::MachineRecover, Call::SessionReconnect],
        Step::Print(file) => vec![Call::JobStart(JobStartParams {
            file: file.clone(),
            run: None,
        })],
        Step::Home(line) => {
            let run = Call::GcodeRun(GcodeRunParams { line: line.clone() });
            if motors_released {
                vec![Call::MachineEnable, run]
            } else {
                vec![run]
            }
        }
        Step::Nothing => Vec::new(),
    }
}

/// Every call a script makes, in order.
pub fn calls(script: &str, motors_released: bool) -> Vec<kiseki_api::Call> {
    steps(script)
        .iter()
        .flat_map(|s| calls_of(s, motors_released))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_gcode_goes_through_line_by_line() {
        assert_eq!(
            steps("G90\n G1 X10 F600 \n\nM105\n"),
            vec![
                Step::Line("G90".into()),
                Step::Line("G1 X10 F600".into()),
                Step::Line("M105".into()),
            ]
        );
        assert!(steps("   \n\n").is_empty());
    }

    #[test]
    fn the_klipper_commands_become_typed_calls() {
        assert_eq!(step("PAUSE"), Step::Pause);
        assert_eq!(step("resume"), Step::Resume);
        assert_eq!(step(" Cancel_Print "), Step::Cancel);
        assert_eq!(step("M112"), Step::Estop);
        assert_eq!(step("RESTART"), Step::Restart);
        assert_eq!(step("FIRMWARE_RESTART"), Step::FirmwareRestart);
        assert_eq!(step("SDCARD_RESET_FILE"), Step::Nothing);
        assert_eq!(step("CLEAR_PAUSE"), Step::Nothing);
        assert_eq!(step("G28 X Y"), Step::Home("G28 X Y".into()));
    }

    #[test]
    fn a_print_command_carries_its_file_name() {
        assert_eq!(
            step(r#"SDCARD_PRINT_FILE FILENAME="a b.gcode""#),
            Step::Print("a b.gcode".into())
        );
        assert_eq!(
            step("SDCARD_PRINT_FILE FILENAME=plain.gcode"),
            Step::Print("plain.gcode".into())
        );
        // Without a file name it is not an intercept: let the daemon
        // answer (an unknown command).
        assert_eq!(
            step("SDCARD_PRINT_FILE"),
            Step::Line("SDCARD_PRINT_FILE".into())
        );
    }

    #[test]
    fn a_command_that_only_starts_like_one_is_not_intercepted() {
        assert_eq!(step("PAUSE_X"), Step::Line("PAUSE_X".into()));
        assert_eq!(step("M1120"), Step::Line("M1120".into()));
        assert_eq!(step("; PAUSE"), Step::Line("; PAUSE".into()));
    }

    #[test]
    fn a_script_becomes_the_calls_it_makes() {
        use kiseki_api::Call;
        let calls = calls("M105\nPAUSE\nSDCARD_RESET_FILE\nFIRMWARE_RESTART\n", false);
        // `SDCARD_RESET_FILE` makes no call at all; the restart makes two.
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert_eq!(calls[0].method(), "gcode.run");
        assert_eq!(calls[1], Call::JobPause);
        assert_eq!(calls[2], Call::MachineRecover);
        assert_eq!(calls[3], Call::SessionReconnect);
        assert_eq!(calls_of(&Step::Nothing, false), Vec::new());
        assert_eq!(
            calls_of(&Step::Print("a.gcode".into()), false)[0].method(),
            "job.start"
        );
        assert_eq!(calls_of(&Step::Estop, false)[0], Call::Estop);
        assert_eq!(calls_of(&Step::Restart, false)[0], Call::ConfigReload);
    }

    /// Homing enables the motors only when they are released: a `G28`
    /// that fails for its own reason must not energise them first
    /// (review finding 8).
    #[test]
    fn homing_enables_the_motors_only_when_they_are_released() {
        use kiseki_api::Call;
        let released = calls_of(&Step::Home("G28 Z".into()), true);
        assert_eq!(
            released[0],
            Call::MachineEnable,
            "with the motors released, homing enables them first"
        );
        assert_eq!(released[1].method(), "gcode.run");
        let live = calls_of(&Step::Home("G28 Z".into()), false);
        assert_eq!(live.len(), 1, "nothing is energised: {live:?}");
        assert_eq!(live[0].method(), "gcode.run");
        // A whole script keeps the rule.
        let script = calls("G90\nG28\n", false);
        assert!(
            script.iter().all(|c| *c != Call::MachineEnable),
            "{script:?}"
        );
    }

    #[test]
    fn parameters_are_read_with_and_without_quotes() {
        assert_eq!(param("A FILE='x y'", "file"), Some("x y".into()));
        assert_eq!(param("A FILE=x", "FILE"), Some("x".into()));
        assert_eq!(
            param("A B=1 FILE=x.gcode C=2", "FILE"),
            Some("x.gcode".into())
        );
        assert_eq!(param("A B=1", "FILE"), None);
    }
}
