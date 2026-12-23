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
//!:
//!
//! | script line | what the shim does |
//! |---|---|
//! | `PAUSE` | `job.pause` |
//! | `RESUME` | `job.resume` |
//! | `CANCEL_PRINT` | `job.cancel` |
//! | `M112` | `estop`, at once: nothing else of the script runs |
//! | `RESTART` | `config.reload` |
//! | `FIRMWARE_RESTART` | `machine.recover`, then `session.reconnect` |
//! | `SDCARD_PRINT_FILE FILENAME="x"` | `job.start` (what Moonraker's `printer.print.start` sends) |
//! | `SDCARD_RESET_FILE`, `CLEAR_PAUSE` | nothing: answered `ok` (no such state here) |
//! | `EXCLUDE_OBJECT NAME="x"` | `job.exclude_object` |
//! | `G28` | `machine.enable` **when the motors are released**, then the line itself |
//!
//! Two Klipper commands are **refused** with a message naming what to
//! send instead, because Kiseki has no such thing and the daemon's own
//! refusal ("unknown command") would not say why:
//!
//! | script line | why |
//! |---|---|
//! | `BED_MESH_PROFILE SAVE=/LOAD=/REMOVE=` | Kiseki holds one mesh and keeps no named profiles: `BED_MESH_CALIBRATE` measures it and `BED_MESH_CLEAR` drops it. `LOAD=default` is accepted and does nothing (the mesh in hand *is* `default`) |
//! | `EXCLUDE_OBJECT RESET=`/`CURRENT=` | Kiseki cannot put an excluded object back, and has no "exclude whatever is printing now" form: name the object |
//!
//! `EXCLUDE_OBJECT` with no parameters, and the `EXCLUDE_OBJECT_DEFINE`,
//! `_START` and `_END` markers, are Kiseki G-code of their own and go
//! through unchanged (the markers belong in a file; sent by hand they do
//! what the daemon says they do).
//!
//! The last one is Klipper's own behaviour (its `G28` enables the
//! steppers it homes). The daemon's own homing now enables released
//! motors first too, so the shim's enable is redundant; it is kept as
//! harmless.
//!
//! The enable is only sent when the machine is `configured` (the motors
//! are released): a `G28` sent while the printer is live energises
//! nothing extra. A `G28` that then fails for its own reason (a bad
//! parameter, a guard's refusal) leaves the motors on: the enable came
//! first.
//! Kiseki's `machine.enable` has no per-axis form, so it enables every
//! motor where Klipper's `G28` would enable only the ones it homes, and
//! a home that fails leaves them energised until `M84`, the front end's
//! "motors off" or the printer config's `idle-timeout` (off by default)
//! releases them.

/// The Klipper commands this shim translates itself, with the one line
/// of help `printer.gcode.help` and the `gcode` object carry for them.
/// Kiseki's own G-code is not in this list: the daemon publishes no
/// catalogue of it, and inventing one here would go stale (the user
/// guide has it).
pub const TRANSLATED: &[(&str, &str)] = &[
    ("PAUSE", "pause the running print (Kiseki's job.pause)"),
    ("RESUME", "resume the paused print (Kiseki's job.resume)"),
    (
        "CANCEL_PRINT",
        "cancel the running print (Kiseki's job.cancel)",
    ),
    (
        "SDCARD_PRINT_FILE",
        "start printing a file of the G-code store (Kiseki's job.start)",
    ),
    ("SDCARD_RESET_FILE", "accepted and does nothing in Kiseki"),
    ("CLEAR_PAUSE", "accepted and does nothing in Kiseki"),
    (
        "RESTART",
        "load the printer config again (Kiseki's config.reload)",
    ),
    (
        "FIRMWARE_RESTART",
        "clear a fault and bring the session up again (machine.recover, session.reconnect)",
    ),
    (
        "EXCLUDE_OBJECT",
        "EXCLUDE_OBJECT NAME=<name>: stop printing one object of the running job",
    ),
];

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
    /// `job.exclude_object` with this object name.
    Exclude(String),
    /// Accepted and does nothing.
    Nothing,
    /// Refused here, with this reason: Kiseki has no such thing and the
    /// daemon's own "unknown command" would not say what to send
    /// instead.
    Refuse(String),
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
    let needle = format!("{}=", key.to_ascii_uppercase());
    // The key starts a token: `FILENAME=` is not `NAME=`.
    let at = upper
        .match_indices(&needle)
        .map(|(i, _)| i)
        .find(|&i| i > 0 && matches!(upper.as_bytes()[i - 1], b' ' | b'\t'))?;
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
        _ if kiseki_api::is_m112(line) => Step::Estop,
        "RESTART" => Step::Restart,
        "FIRMWARE_RESTART" => Step::FirmwareRestart,
        "SDCARD_PRINT_FILE" => match param(line, "FILENAME") {
            Some(f) if !f.is_empty() => Step::Print(f),
            _ => Step::Line(line.to_string()),
        },
        "SDCARD_RESET_FILE" | "CLEAR_PAUSE" => Step::Nothing,
        "G28" => Step::Home(line.to_string()),
        "EXCLUDE_OBJECT" => exclude_step(line),
        "BED_MESH_PROFILE" => mesh_profile_step(line),
        _ => Step::Line(line.to_string()),
    }
}

/// `EXCLUDE_OBJECT`: the `NAME=` form is the typed method, Klipper's
/// `RESET=`/`CURRENT=` forms are refused, and the bare form is Kiseki's
/// own G-code (it prints the table).
fn exclude_step(line: &str) -> Step {
    if let Some(name) = param(line, "NAME").filter(|n| !n.is_empty()) {
        return Step::Exclude(name);
    }
    for key in ["RESET", "CURRENT"] {
        if param(line, key).is_some() {
            return Step::Refuse(format!(
                "EXCLUDE_OBJECT {key}= is Klipper's; Kiseki cannot undo an exclusion and has no \
                 current-object form. Send EXCLUDE_OBJECT NAME=<name>, or EXCLUDE_OBJECT alone \
                 for the table"
            ));
        }
    }
    Step::Line(line.to_string())
}

/// `BED_MESH_PROFILE`: Kiseki keeps no named profiles.
fn mesh_profile_step(line: &str) -> Step {
    // Saving and removing are refused whatever else the line carries;
    // only a bare `LOAD=default` is accepted.
    if param(line, "SAVE").is_none()
        && param(line, "REMOVE").is_none()
        && let Some(load) = param(line, "LOAD")
        && load.eq_ignore_ascii_case(crate::view::MESH_PROFILE)
    {
        // The mesh in hand is `default`; loading it changes nothing.
        return Step::Nothing;
    }
    Step::Refuse(
        "Kiseki holds one bed mesh and keeps no named profiles: BED_MESH_CALIBRATE measures it \
         and BED_MESH_CLEAR drops it"
            .into(),
    )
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

/// The daemon calls one step makes, in order (empty: nothing to do;
/// `Err`: refused here, with the reason to answer).
/// `motors_released`: the machine is `configured`, so a home must enable
/// the motors first.
///
/// `job`: the id of the job whose object list the client read, sent with
/// an exclusion so that the daemon refuses it once the job has changed.
pub fn calls_of(
    step: &Step,
    motors_released: bool,
    job: Option<&str>,
) -> Result<Vec<kiseki_api::Call>, String> {
    use kiseki_api::{Call, ExcludeObjectParams, GcodeRunParams, JobStartParams};
    Ok(match step {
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
        // The name is passed as the file wrote it (the front end took it
        // from `exclude_object.objects`, which is `job.objects`), with
        // the id of the job that list was read for: the daemon refuses
        // the exclusion once another job runs.
        Step::Exclude(name) => vec![Call::JobExcludeObject(ExcludeObjectParams {
            name: name.clone(),
            job: job.map(str::to_string),
        })],
        Step::Nothing => Vec::new(),
        Step::Refuse(why) => return Err(why.clone()),
    })
}

/// Every call a script makes, in order. A script with an `M112` anywhere is
/// the emergency stop alone: it does not wait for the lines before it.
pub fn calls(
    script: &str,
    motors_released: bool,
    job: Option<&str>,
) -> Result<Vec<kiseki_api::Call>, String> {
    let steps = steps(script);
    if steps.contains(&Step::Estop) {
        return Ok(vec![kiseki_api::Call::Estop]);
    }
    let mut out = Vec::new();
    for step in steps {
        out.extend(calls_of(&step, motors_released, job)?);
    }
    Ok(out)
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
        for l in ["M112", "m112 ; now", "M112;now", "N3 M112*36"] {
            assert_eq!(step(l), Step::Estop, "{l}");
        }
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
        let calls = calls(
            "M105\nPAUSE\nSDCARD_RESET_FILE\nFIRMWARE_RESTART\n",
            false,
            None,
        )
        .expect("nothing refused");
        // `SDCARD_RESET_FILE` makes no call at all; the restart makes two.
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert_eq!(calls[0].method(), "gcode.run");
        assert_eq!(calls[1], Call::JobPause);
        assert_eq!(calls[2], Call::MachineRecover);
        assert_eq!(calls[3], Call::SessionReconnect);
        assert_eq!(calls_of(&Step::Nothing, false, None), Ok(Vec::new()));
        assert_eq!(
            calls_of(&Step::Print("a.gcode".into()), false, None).unwrap()[0].method(),
            "job.start"
        );
        assert_eq!(
            super::calls(
                "G28\nBED_MESH_PROFILE SAVE=a\nm112 ; stop\nM105",
                false,
                None
            ),
            Ok(vec![Call::Estop])
        );
        assert_eq!(
            calls_of(&Step::Restart, false, None).unwrap()[0],
            Call::ConfigReload
        );
    }

    /// `EXCLUDE_OBJECT NAME=` is the typed method; the other Klipper
    /// forms are refused here with what to send instead, and the bare
    /// form (and the markers) go through as Kiseki's own G-code.
    #[test]
    fn excluding_an_object_becomes_the_typed_call() {
        use kiseki_api::Call;
        assert_eq!(
            step(r#"EXCLUDE_OBJECT NAME="cube a""#),
            Step::Exclude("cube a".into())
        );
        assert_eq!(
            step("exclude_object name=cube_b"),
            Step::Exclude("cube_b".into()),
            "the command and the key are matched in any case"
        );
        let excluded = calls("EXCLUDE_OBJECT NAME=cube_b\n", false, Some("j7")).expect("accepted");
        assert_eq!(
            excluded[0],
            Call::JobExcludeObject(kiseki_api::ExcludeObjectParams {
                name: "cube_b".into(),
                job: Some("j7".into()),
            }),
            "the id of the job the list was read for goes with it"
        );
        // Bare, and the markers: Kiseki's own G-code.
        assert_eq!(step("EXCLUDE_OBJECT"), Step::Line("EXCLUDE_OBJECT".into()));
        assert_eq!(
            step("EXCLUDE_OBJECT_START NAME=a"),
            Step::Line("EXCLUDE_OBJECT_START NAME=a".into())
        );
        // Klipper's other forms.
        for line in ["EXCLUDE_OBJECT RESET=1", "EXCLUDE_OBJECT CURRENT=1"] {
            let why = calls(&format!("{line}\n"), false, None).expect_err("refused");
            assert!(why.contains("EXCLUDE_OBJECT NAME="), "{why}");
        }
    }

    /// A key is matched as a whole token, not as the end of another.
    #[test]
    fn a_parameter_key_is_not_matched_as_a_substring() {
        assert_eq!(
            step("EXCLUDE_OBJECT FILENAME=cube_a"),
            Step::Line("EXCLUDE_OBJECT FILENAME=cube_a".into())
        );
        assert_eq!(
            step("SDCARD_PRINT_FILE XFILENAME=a"),
            Step::Line("SDCARD_PRINT_FILE XFILENAME=a".into())
        );
        assert_eq!(param("X NAME=a FILENAME=b", "NAME").as_deref(), Some("a"));
        assert_eq!(param("X FILENAME=b NAME=a", "NAME").as_deref(), Some("a"));
        assert!(
            calls("BED_MESH_PROFILE PRELOAD=default\n", false, None).is_err(),
            "PRELOAD= is not LOAD="
        );
    }

    /// A save or remove on a line that also loads `default` is still
    /// refused, never answered `ok` and dropped.
    #[test]
    fn a_mesh_profile_save_is_never_silently_dropped() {
        for line in [
            "BED_MESH_PROFILE SAVE=mine LOAD=default",
            "BED_MESH_PROFILE LOAD=default REMOVE=mine",
        ] {
            assert!(matches!(step(line), Step::Refuse(_)), "{line}");
        }
    }

    /// Kiseki keeps no mesh profiles: loading `default` does nothing and
    /// anything else is refused with what to send instead.
    #[test]
    fn bed_mesh_profiles_are_answered_honestly() {
        assert_eq!(step("BED_MESH_PROFILE LOAD=default"), Step::Nothing);
        assert_eq!(step("BED_MESH_PROFILE LOAD=\"default\""), Step::Nothing);
        for line in [
            "BED_MESH_PROFILE SAVE=mine",
            "BED_MESH_PROFILE LOAD=mine",
            "BED_MESH_PROFILE REMOVE=mine",
            "BED_MESH_PROFILE",
        ] {
            let why = calls(&format!("{line}\n"), false, None).expect_err("refused");
            assert!(why.contains("BED_MESH_CALIBRATE"), "{line}: {why}");
        }
        // The commands Kiseki does have go through.
        assert_eq!(step("BED_MESH_CLEAR"), Step::Line("BED_MESH_CLEAR".into()));
        assert_eq!(
            step("BED_MESH_CALIBRATE"),
            Step::Line("BED_MESH_CALIBRATE".into())
        );
    }

    /// Homing enables the motors only when they are released: a `G28`
    /// that fails for its own reason must not energise them first
    /// (review finding 8).
    #[test]
    fn homing_enables_the_motors_only_when_they_are_released() {
        use kiseki_api::Call;
        let released = calls_of(&Step::Home("G28 Z".into()), true, None).unwrap();
        assert_eq!(
            released[0],
            Call::MachineEnable,
            "with the motors released, homing enables them first"
        );
        assert_eq!(released[1].method(), "gcode.run");
        let live = calls_of(&Step::Home("G28 Z".into()), false, None).unwrap();
        assert_eq!(live.len(), 1, "nothing is energised: {live:?}");
        assert_eq!(live[0].method(), "gcode.run");
        // A whole script keeps the rule.
        let script = calls("G90\nG28\n", false, None).unwrap();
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
