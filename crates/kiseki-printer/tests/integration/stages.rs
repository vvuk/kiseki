// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! Motion stages of a plugin, end to end in virtual time: the daemon loads
//! real shared libraries (the examples of `kiseki-stage`) and the plugin's
//! real process (`test-plugin/main.rs`) configures and controls them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::host_process::{
    Rig, again, idle, kill, library, line, load, log, logged, plugin, ready, restart, run, world,
};
use kiseki_api::ext::{
    HostStatus, StageClearParams, StageConfigureParams, StageGone, StageGoneBy, StageMotorState,
    StageSetParams, StageState,
};
use kiseki_api::{ApiError, Call, ErrorCode, HomeParams, JobStartParams, Summary};
use kiseki_config::PrinterConfig;
use kiseki_machine::TraceSample;
use kiseki_printer::{HostLimits, LocalClient};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// Machine motor 0.
const X: usize = 0;
pub(crate) const NEEDS: &str = "needs \"motion\" \"stage\"";

/// The plugin `tune` with the stages `lead` and `other`, both from
/// `stage.so` in its directory.
pub(crate) fn config(dir: &Path, start: &str, needs: &str) -> PrinterConfig {
    let d = dir.join("tune");
    std::fs::create_dir_all(d.join("bin")).unwrap();
    let _ = std::fs::remove_file(d.join("bin/tune"));
    std::os::unix::fs::symlink(plugin(), d.join("bin/tune")).unwrap();
    let stages = match needs == NEEDS {
        true => {
            r#"stage "lead" kind="motor-offset" lib="stage.so" {
    control "gain" default=1.0 min=0.0 max=1.5
}
stage "other" kind="motor-offset" lib="stage.so""#
        }
        false => "",
    };
    std::fs::write(
        d.join("plugin.kdl"),
        format!(
            r#"plugin "tune" version="1.0" api=0 license="MPL-2.0"
extension exec="bin/tune"
{needs}
command "TUNE" {{
    param "N" type="number" default=3 min=0 max=1000
    param "MODE" type="string" default="moves"
}}
command "STAGE" {{
    param "DO" type="string" default="state"
    param "NAME" type="string" default="lead"
    param "MOTOR" type="string" default="stepper-x"
    param "TEXT" type="string" default="lead 0.0005"
    param "CONTROL" type="string" default="gain"
    param "GAIN" type="number" default=-1
}}
command "STILL" during-job=#true {{
    param "DO" type="string" default="gain"
    param "N" type="number" default=1
}}
option "start" type="string" default="ok"
{stages}
"#
        ),
    )
    .unwrap();
    load(
        dir,
        &format!("plugin \"tune\" path=\"tune\" {{\n    start \"{start}\"\n}}\n{MACRO}"),
    )
}

/// Forty still commands of 0.09 s in one line.
const MACRO: &str = r#"gcode-macro "MANY" {
    gcode """
        LET i=0
        WHILE {i < 40}
          STILL DO=sleep N=0.09
          LET i={i + 1}
        END
        """
}
"#;

pub(crate) fn install(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("tune")).unwrap();
    // In place, as `cp` does.
    std::fs::write(
        dir.join("tune/stage.so"),
        std::fs::read(library(name)).unwrap(),
    )
    .unwrap();
}

pub(crate) fn up_with(
    tag: &str,
    start: &str,
    needs: &str,
    lib: Option<&str>,
) -> (Rig, LocalClient) {
    let dir = std::env::temp_dir().join(format!("kiseki-stage-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    if let Some(l) = lib {
        install(&dir, l);
    }
    let cfg = config(&dir, start, needs);
    let (r, c) = Rig::with(world(), dir, cfg, HostLimits::default());
    r.wait(&c, HostStatus::Ready);
    (r, c)
}

pub(crate) fn up(tag: &str) -> (Rig, LocalClient) {
    up_with(tag, "ok", NEEDS, Some("test_stage"))
}

/// Run a `STAGE` line; the stages as the plugin reads them right after.
fn stages(c: &LocalClient, args: &str) -> Vec<StageState> {
    let out = run(c, &format!("STAGE {args}")).unwrap();
    serde_json::from_str(&out[0]).unwrap()
}

/// The stage `lead` on X.
pub(crate) fn lead(c: &LocalClient, args: &str) -> Option<StageMotorState> {
    let s = stages(c, args).remove(0);
    assert_eq!(s.error, None);
    s.motors.into_iter().find(|m| m.motor == "stepper-x")
}

fn refused(c: &LocalClient, args: &str) -> ApiError {
    let e = run(c, &format!("STAGE {args}")).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    e
}

/// The offsets that are applied to X during `f`, with the velocities.
pub(crate) fn traced(r: &Rig, f: impl FnOnce()) -> Vec<TraceSample> {
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    m.motor_offset_trace(X, Some(1 << 18)).unwrap();
    f();
    let t = m.motor_offset_take_trace(X).unwrap();
    m.motor_offset_trace(X, None).unwrap();
    t
}

/// The most that is applied, in seconds of travel.
fn seconds(t: &[TraceSample]) -> f64 {
    let v = t.iter().map(|s| s.vel.abs()).fold(1.0, f64::max);
    t.iter().map(|s| s.applied.abs()).fold(0.0, f64::max) / v
}

pub(crate) fn job(r: &Rig, c: &LocalClient, text: &str) {
    std::fs::write(r.dir.join("gcode/job.gcode"), text).unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "job.gcode".into(),
        run: None,
    }))
    .unwrap();
}

/// The last job as JSON text.
pub(crate) fn last_job(c: &LocalClient) -> String {
    serde_json::to_value(c.state().unwrap().last_job)
        .unwrap()
        .to_string()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02 * b
}

#[test]
fn a_plugin_configures_controls_and_clears_its_stage() {
    let (r, c) = up("drive");
    let s = stages(&c, "");
    assert_eq!((s.len(), s[0].name.as_str()), (2, "lead"));
    assert!(s.iter().all(|s| s.error.is_none() && s.motors.is_empty()));

    let m = lead(&c, "DO=configure").unwrap();
    assert_eq!((m.muted.clone(), m.held_back), (None, None));
    assert_eq!(m.tag, "lead 0.0005");
    assert_eq!(m.controls, [("gain".to_string(), 1.0)].into());
    let t = traced(&r, || drop(run(&c, "G1 X60 F6000").unwrap()));
    assert!(near(seconds(&t), 0.0005), "{}", seconds(&t));
    let m = lead(&c, "").unwrap();
    assert_eq!((m.held_back, m.violations), (Some(0.0), 0));

    // A control, on the motor and on every motor.
    lead(&c, "DO=set GAIN=0.5").unwrap();
    let t = traced(&r, || drop(run(&c, "G1 X10 F6000").unwrap()));
    assert!(near(seconds(&t), 0.00025), "{}", seconds(&t));
    stages(&c, "DO=configure MOTOR=stepper-y");
    stages(&c, "DO=set MOTOR=all GAIN=0.25");
    r.clock.sleep(Duration::from_secs(1));
    let s = stages(&c, "").remove(0);
    let gains: Vec<_> = s.motors.iter().map(|m| m.controls["gain"]).collect();
    assert_eq!(gains, [0.25, 0.25]);
    // New parameters keep it, unless it is given.
    let m = lead(&c, "DO=configure TEXT=\"lead 0.001\"").unwrap();
    assert_eq!(m.controls["gain"], 0.25);
    let m = lead(&c, "DO=configure TEXT=\"lead 0.001\" GAIN=1").unwrap();
    assert_eq!(m.controls["gain"], 1.0);

    // The other stage finds the motor taken, and cannot take it off.
    let e = refused(&c, "DO=configure NAME=other");
    assert!(e.message.contains("the stage tune/lead is installed there"));
    let e = refused(&c, "DO=clear NAME=other");
    assert!(e.message.contains("stepper-x has the stage tune/lead"));

    // The state document and the object model have the same.
    let d = c.state().unwrap();
    let doc: Vec<StageState> = serde_json::from_value(d.ext["tune"]["stages"].clone()).unwrap();
    assert_eq!(doc, stages(&c, ""));

    assert_eq!(lead(&c, "DO=clear"), None);
    assert_eq!(lead(&c, "DO=clear"), None);
    let t = traced(&r, || drop(run(&c, "G1 X60 F6000").unwrap()));
    assert!(t.is_empty());

    // Nobody else configures or controls it.
    for call in [
        Call::StageConfigure(StageConfigureParams::default()),
        Call::StageSet(StageSetParams {
            stage: "lead".into(),
            motor: None,
            controls: [("gain".to_string(), 0.5)].into(),
        }),
    ] {
        assert_eq!(c.call(call).unwrap_err().code, ErrorCode::Forbidden);
    }
}

/// The plugin is given up while a print runs with its stage. The printer's
/// owner pauses the print, takes the stage off, and the print goes on.
#[test]
fn the_owner_takes_off_the_stage_of_a_plugin_that_is_gone() {
    let (r, c) = up("gone");
    lead(&c, "DO=configure TEXT=\"speed 0.0005\"").unwrap();
    // Another plugin cannot: here the plugin gives another one's name.
    let e = run(&c, "STAGE DO=clear-of TEXT=other").unwrap_err();
    assert!(e.message.contains("only its own stages"), "{e:?}");
    stages(&c, "DO=clear-of TEXT=tune MOTOR=stepper-y");
    again(&r, &c, "exit");
    r.wait(&c, HostStatus::Failed);

    let clear = |plugin: Option<&str>, stage: &str, motor: &str| {
        c.call(Call::StageClear(StageClearParams {
            stage: stage.into(),
            motor: motor.into(),
            plugin: plugin.map(String::from),
        }))
    };
    let on = || c.state().unwrap().ext["tune"]["stages"][0]["motors"].to_string();
    let t = traced(&r, || {
        job(&r, &c, &"G1 X60 F6000\nG1 X10\n".repeat(30));
        r.clock.sleep(Duration::from_secs(5));
        let e = clear(Some("tune"), "lead", "stepper-x").unwrap_err();
        assert_eq!(e.code, ErrorCode::Busy);
        assert!(e.message.contains("wait for the queue first"), "{e:?}");
        c.call(Call::JobPause).unwrap();
        r.clock.sleep(Duration::from_secs(10));
        assert_eq!(c.state().unwrap().summary, Summary::Paused);
    });
    assert!(near(seconds(&t), 0.0005), "{}", seconds(&t));
    for (plugin, stage, motor, why) in [
        (None, "lead", "stepper-x", "`plugin` is missing"),
        (Some("tone"), "lead", "stepper-x", "no plugin `tone`"),
        (Some("tune"), "led", "stepper-x", "declares no stage `led`"),
        (Some("tune"), "lead", "z9", "no stepper `z9`"),
        (
            Some("tune"),
            "other",
            "stepper-x",
            "has the stage tune/lead",
        ),
    ] {
        let e = clear(plugin, stage, motor).unwrap_err();
        assert!(e.message.contains(why), "{e:?}");
        assert!(on().contains("stepper-x"));
    }
    clear(Some("tune"), "lead", "stepper-x").unwrap();
    // The answer follows the state; a second time there is nothing to do.
    assert_eq!(on(), "[]");
    clear(Some("tune"), "lead", "stepper-x").unwrap();
    let t = traced(&r, || {
        c.call(Call::JobResume).unwrap();
        idle(&c);
    });
    assert!(t.is_empty());
    let last = last_job(&c);
    assert!(last.contains("\"state\":\"done\""), "{last}");
    r.clock.sleep(Duration::from_secs(1));
    let l = log(&c);
    let off: Vec<_> = l.iter().filter(|l| l.contains("is taken off")).collect();
    let who = "plugin tune: stage lead is taken off stepper-x (by client ";
    assert!(off.len() == 1 && off[0].contains(who), "{l:#?}");
}

/// Who took a stage off a motor last: the plugin, a client, or the end of
/// the machine. A client's word stays over a new machine and a new process,
/// also while there is no machine, until the plugin configures the stage
/// again.
#[test]
fn the_state_says_why_a_motor_has_no_stage_any_more() {
    let (r, c) = up("why");
    let gone = |c: &LocalClient| -> Vec<(String, StageGoneBy)> {
        let s = c.state().unwrap().ext["tune"]["stages"].clone();
        let s: Vec<StageState> = serde_json::from_value(s).unwrap();
        assert!(s[1].gone.is_empty(), "the other stage never was there");
        let of = |g: &StageGone| (g.motor.clone(), g.by);
        s[0].gone.iter().map(of).collect()
    };
    let is = |by: StageGoneBy| vec![("stepper-x".to_string(), by)];
    assert_eq!(gone(&c), []);
    lead(&c, "DO=configure").unwrap();
    assert_eq!(gone(&c), []);
    assert_eq!(lead(&c, "DO=clear"), None);
    assert_eq!(gone(&c), is(StageGoneBy::Plugin));
    lead(&c, "DO=configure").unwrap();
    assert_eq!(gone(&c), []);
    let reconnect = || {
        c.call(Call::SessionReconnect).unwrap();
        r.clock.sleep(Duration::from_secs(3));
        ready(&c);
    };
    reconnect();
    assert_eq!(gone(&c), is(StageGoneBy::Machine));
    let clear = || {
        c.call(Call::StageClear(StageClearParams {
            stage: "lead".into(),
            motor: "stepper-x".into(),
            plugin: Some("tune".into()),
        }))
        .unwrap();
    };
    // It is not there now, but the plugin may be about to put it back.
    clear();
    assert_eq!(gone(&c), is(StageGoneBy::Client));
    lead(&c, "DO=configure").unwrap();
    assert_eq!(gone(&c), []);
    clear();
    assert_eq!(gone(&c), is(StageGoneBy::Client));
    // Nothing is there: the plugin itself took nothing off.
    lead(&c, "DO=clear");
    reconnect();
    reconnect();
    again(&r, &c, "ok");
    assert_eq!(gone(&c), is(StageGoneBy::Client));
    lead(&c, "DO=configure").unwrap();
    assert_eq!(gone(&c), []);
}

#[test]
fn refusals_say_why() {
    let (r, c) = up("refuse");
    for (args, why) in [
        ("DO=configure NAME=none", "declares no stage `none`"),
        ("DO=configure MOTOR=z9", "no stepper `z9`"),
        (
            "DO=configure CONTROL=x GAIN=1",
            "no control `x` (its controls are: gain)",
        ),
        (
            "DO=configure GAIN=1.6",
            "control `gain`: 1.6 is outside 0 to 1.5",
        ),
        // The stage's own words.
        ("DO=configure TEXT=\"moon\"", "no such table: `moon`"),
        ("DO=configure TEXT=\"\"", "no such table: ``"),
        (
            "DO=configure TEXT=\"panic-in-create\"",
            "panic: the test asked for it",
        ),
        (
            "DO=configure TEXT=\"panic\"",
            "panic: in eval, as the test asked",
        ),
        // The test plugin's tag is the text.
        (
            &format!("DO=configure TEXT=\"lead 0.{}5\"", "0".repeat(60)),
            "a tag of 68 bytes, at most 64",
        ),
        // More than the motor's queue and link give.
        ("DO=configure TEXT=\"ripple 1 6 8000\"", "segments/s, "),
        ("DO=configure-moving", "wait for the queue first"),
        ("DO=set GAIN=1", "stage lead is not on stepper-x"),
        ("DO=set MOTOR=all GAIN=1", "stage lead is not on any motor"),
    ] {
        let e = refused(&c, args);
        assert!(e.message.contains(why), "{args}: {e:?}");
        assert_eq!(c.state().unwrap().summary, Summary::Idle, "{args}");
    }
    let e = refused(&c, "DO=configure TEXT=\"ripple 1 6 8000\"");
    assert!(
        e.message.contains("needs") && e.message.contains("are available"),
        "{e:?}"
    );
    lead(&c, "DO=configure").unwrap();
    let e = refused(&c, "DO=set GAIN=2");
    assert!(e.message.contains("outside 0 to 1.5"), "{e:?}");
    // Bytes that are missing or wrong fail the call, not the plugin.
    let out = run(&c, "STAGE DO=broken").unwrap();
    assert!(
        out[0].contains("its bytes were not the next message"),
        "{out:?}"
    );
    assert!(out[0].contains("9 bytes were announced, 3 came"), "{out:?}");
    lead(&c, "DO=configure").unwrap();
    // The motor's segment rate is there before anything is installed.
    let d = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    assert!(d.motor_offset_status(X).unwrap().available > 0.0);
}

/// While anything moves the daemon does not even make the instance: a
/// program may ask again and again during a long print.
#[test]
fn nothing_is_made_while_anything_moves() {
    let (r, c) = up("made");
    let slow = r.dir.join("slow");
    // Nobody waits for it, should it be made.
    std::fs::write(slow.with_extension("go"), "").unwrap();
    let text = format!("wait {} 0.0005", slow.display());
    let e = run(&c, &format!("STAGE DO=configure-moving TEXT=\"{text}\"")).unwrap_err();
    assert!(e.message.contains("wait for the queue first"), "{e:?}");
    assert!(!slow.with_extension("in").exists(), "it was made");
    run(&c, &format!("STAGE TEXT=\"{text}\" DO=configure")).unwrap();
    assert!(slow.with_extension("in").exists());
}

/// What the state of the machine refuses has the code for that: it is worth
/// another try once the state is another one.
#[test]
fn a_stage_that_the_state_refuses_says_so() {
    let (r, c) = up("state");
    c.call(Call::MachineDisable).unwrap();
    own(&r, &c, "lead 0.0005");
    r.wait(&c, HostStatus::Ready);
    r.clock.sleep(Duration::from_secs(3));
    let own: Vec<_> = log(&c)
        .into_iter()
        .filter(|l| l.contains("own `"))
        .collect();
    assert!(own.len() == 1 && own[0].contains("code: State"), "{own:#?}");
}

/// Parameters that were measured before a homing are refused, although
/// nothing changes from the call on and no stage was there to be muted.
#[test]
fn parameters_of_an_old_reference_are_refused() {
    let (_r, c) = up("epoch");
    let e = refused(&c, "DO=configure-measured GAIN=0");
    assert!(
        e.message
            .contains("is not the one the parameters were made for"),
        "{e:?}"
    );
    assert_eq!(lead(&c, ""), None);
    assert_eq!(lead(&c, "DO=configure-measured").unwrap().muted, None);
}

/// X to 60 and on to 110 at 20 mm/s, with `line` in between.
fn passing(line: &str) -> String {
    format!("G90\nG1 X60 F1200\n{line}\nG1 X110\n")
}

/// Run [`passing`] from X 10: how many runs of motion it took, how long, and
/// what the stage was given.
pub(crate) fn pass(r: &Rig, c: &LocalClient, line: &str) -> (u64, f64, Vec<TraceSample>) {
    run(c, "G1 X10 F6000").unwrap();
    run(c, "M400").unwrap();
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let (runs, t) = (m.motion_stats().runs, r.clock.now());
    let trace = traced(r, || {
        job(r, c, &passing(line));
        idle(c);
    });
    let last = last_job(c);
    assert!(last.contains("\"state\":\"done\""), "{line}: {last}");
    let took = r.clock.elapsed(t).as_secs_f64();
    (m.motion_stats().runs - runs, took, trace)
}

/// The gains (of a lead of 0.0005 s) along the trace, each with the time and
/// the motor's position at its first sample, in mm.
pub(crate) fn gains(t: &[TraceSample]) -> Vec<(f64, std::time::Instant, f64)> {
    let mut out: Vec<(f64, std::time::Instant, f64)> = Vec::new();
    for s in t.iter().filter(|s| s.vel.abs() > 1000.0) {
        let g = (s.offset / s.vel / 0.0005 * 1e4).round() / 1e4;
        if out.last().is_none_or(|l| l.0 != g) {
            out.push((g, s.at, s.pos / 80.0));
        }
    }
    out
}

/// A command that promises not to move changes a control in the middle of a
/// straight line of a print, and the motion does not stop. In the file its
/// change holds from exactly the move behind its line, from the console from
/// the next move that is handed to the motors.
#[test]
fn a_still_command_acts_during_a_print_without_a_stop() {
    let (r, c) = up("still");
    lead(&c, "DO=configure").unwrap();
    let (runs, plain, t) = pass(&r, &c, "M105");
    assert_eq!((runs, gains(&t).len()), (1, 1));
    let start = t[0].pos / 80.0;
    let (runs, took, t) = pass(&r, &c, "STILL N=0.5");
    let g = gains(&t);
    println!("in the file: {g:?}, the print {took} s, with M105 {plain} s");
    assert_eq!(runs, 1);
    assert!((took - plain).abs() < 0.06);
    assert_eq!(g.iter().map(|g| g.0).collect::<Vec<_>>(), [1.0, 0.5]);
    let along = g[1].2 - start;
    assert!(
        (along.abs() - 50.0).abs() < 0.02,
        "changed after {along} mm"
    );
    // Two in a row, and one that stops it.
    let (runs, _, t) = pass(&r, &c, "STILL N=0.6\nSTILL N=0.7");
    assert_eq!((runs, gains(&t)[1].0), (1, 0.7));
    let (runs, _, _) = pass(&r, &c, "STAGE DO=set GAIN=1");
    assert_eq!(runs, 2);

    // From the console, over short moves.
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    run(&c, "G1 X10 F6000").unwrap();
    run(&c, "M400").unwrap();
    let before = m.motion_stats().runs;
    let mut asked = None;
    let text: String = (0..400)
        .map(|i| format!("G1 X{}\n", 11.0 + f64::from(i) * 0.25))
        .collect();
    let t = traced(&r, || {
        job(&r, &c, &format!("G90\nG1 F1200\n{text}"));
        r.clock.sleep(Duration::from_secs(3));
        asked = Some(r.clock.now());
        assert_eq!(run(&c, "STILL N=0.25").unwrap(), ["done"]);
        idle(&c);
    });
    let g = gains(&t);
    let after = g[1].1 - asked.unwrap();
    println!("from the console after {after:?}");
    assert_eq!((g.len(), g[1].0), (2, 0.25));
    assert!(after < Duration::from_millis(600), "{after:?}");
    assert_eq!(m.motion_stats().runs - before, 1);
}

/// The least that is queued ahead of the motors while a print of short moves
/// at 20 mm/s runs over `line`, which it reads after about 2 s.
fn least_ahead(r: &Rig, c: &LocalClient, line: &str) -> f64 {
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let moves = |from: i32, n: i32| -> String {
        let one = |i: i32| format!("G1 X{}\n", 10.0 + f64::from(from + i) * 0.2);
        (0..n).map(one).collect()
    };
    let text = format!(
        "G90\nG1 F1200\n{}{line}\n{}",
        moves(1, 400),
        moves(401, 100)
    );
    run(c, "G1 X10 F6000").unwrap();
    run(c, "M400").unwrap();
    let runs = m.motion_stats().runs;
    job(r, c, &text);
    r.clock.sleep(Duration::from_secs(1));
    let mut least = f64::INFINITY;
    for _ in 0..200 {
        r.clock.sleep(Duration::from_millis(10));
        least = least.min(m.queue_health().ahead.as_secs_f64());
    }
    idle(c);
    let last = last_job(c);
    assert!(last.contains("\"state\":\"done\""), "{line}: {last}");
    assert_eq!(
        m.motion_stats().runs - runs,
        1,
        "{line}: the motion stopped"
    );
    least
}

/// How many plugin commands a job was reported to have gone on without.
pub(crate) fn skipped_in(last_job: &str) -> usize {
    let Some((_, n)) = last_job.split_once("the print went on without them: STILL ") else {
        return 0;
    };
    let n: String = n.chars().take_while(char::is_ascii_digit).collect();
    n.parse().unwrap()
}

/// A still command that takes long, or never answers, does not stop the
/// print: its line is given up, and so is every other one until the program
/// is done with it.
#[test]
fn a_slow_still_command_does_not_stop_a_print() {
    let (r, c) = up("slow");
    lead(&c, "DO=configure").unwrap();
    for (line, skipped) in [
        ("M105", 0),
        ("STILL DO=gain N=0.5", 0),
        ("STILL DO=sleep N=0.5", 0),
        ("STILL DO=sleep N=30", 1),
        ("STILL DO=deaf N=5\nSTILL N=0.7\nSTILL N=0.8", 3),
    ] {
        let least = least_ahead(&r, &c, line);
        println!("{line:?}: at least {least:.3} s ahead");
        assert!(least > 0.5, "{line}: {least}");
        assert_eq!(skipped_in(&last_job(&c)), skipped, "{line}: {:#?}", log(&c));
    }
    // One long move alone is known, and it waits for a moment to begin: begun
    // at once it would be planned to its stop.
    let (_, plain, _) = pass(&r, &c, "M105");
    let (runs, took, _) = pass(&r, &c, "STILL DO=sleep N=30");
    println!("behind one long move: {took} s, with M105 {plain} s");
    assert_eq!(runs, 1);
    assert!(took - plain < 0.16, "{took} {plain}");
    assert!(last_job(&c).contains("STILL: no answer within 0.10 s"));
    assert_eq!(logged(&c, "STILL: no answer within 1.00 s"), 2);
    // Held to its promise to the end.
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(logged(&c, "late Err(Cancelled("), 1, "{:#?}", log(&c));
    assert_eq!(lead(&c, "").unwrap().controls["gain"], 0.5);
    let out = run(&c, "STILL DO=sleep N=5").unwrap();
    assert_eq!(out, ["done"], "with no job it has its time");
    run(&c, "STILL N=0.9").unwrap();
    assert_eq!(lead(&c, "").unwrap().controls["gain"], 0.9);
}

/// What it promised is enforced: in a print, paused, and with no job.
#[test]
fn a_still_command_can_do_nothing_else() {
    let (r, c) = up("promise");
    lead(&c, "DO=configure").unwrap();
    let want = |out: Vec<String>| {
        let (last, rest) = out.split_last().unwrap();
        assert_eq!(last, "motion.position: Ok(())");
        for l in rest {
            let forbidden = ["move:", "home:", "idle:", "G", "M"];
            let code = match forbidden.iter().any(|f| l.starts_with(f)) {
                true => "Forbidden",
                false => "Busy",
            };
            assert!(l.ends_with(&format!(": {code}")), "{l}");
        }
        assert_eq!(rest.len(), 18);
    };
    let tried = || {
        let out = run(&c, "STILL DO=try").unwrap();
        want(out.iter().flat_map(|o| o.lines()).map(Into::into).collect());
    };
    tried();
    job(&r, &c, &"G1 X60 F6000\nG1 X10\n".repeat(20));
    r.clock.sleep(Duration::from_secs(3));
    tried();
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    c.call(Call::JobPause).unwrap();
    r.clock.sleep(Duration::from_secs(5));
    tried();
    assert_eq!(c.state().unwrap().summary, Summary::Paused);
    // Other commands of the plugin stay refused; its errors come through.
    let e = run(&c, "STAGE").unwrap_err();
    assert!(e.message.contains("not allowed from the console"), "{e:?}");
    let e = run(&c, "STILL DO=gain N=9").unwrap_err();
    assert!(e.message.contains("outside 0 to 1.5"), "{e:?}");
    assert!(run(&c, "STILL N=x").is_err());
    c.call(Call::JobResume).unwrap();
    idle(&c);
    assert!(last_job(&c).contains("\"state\":\"done\""));
    // In a file an error of the command fails its line, as any does.
    job(&r, &c, "G1 X20\nSTILL N=9\nG1 X60\n");
    idle(&c);
    assert!(
        last_job(&c).contains("outside 0 to 1.5"),
        "{}",
        last_job(&c)
    );
}

/// The word in the manifest is what allows it.
#[test]
fn a_plugin_that_does_not_need_stages_has_none() {
    let (_r, c) = up_with("needs", "ok", "needs \"motion\"", None);
    let e = run(&c, "STAGE DO=configure").unwrap_err();
    assert!(e.message.contains("does not say needs \"stage\""), "{e:?}");
    assert!(!c.state().unwrap().ext.contains_key("tune"));
}

/// A print whose start homes and then calls the plugin, with a control
/// changed on the way; then one whose stage breaks its promise.
#[test]
fn a_print_configures_its_stage_and_a_violation_stops_it() {
    let (r, c) = up("print");
    let text = "G28 X\nG90\nG1 X10 F6000\nSTAGE DO=configure\nG1 X60 F6000\nG1 X10\n\
                STAGE DO=set GAIN=0.5\nG1 X60\nG1 X10\n";
    let t = traced(&r, || {
        job(&r, &c, text);
        idle(&c);
    });
    let last = last_job(&c);
    assert!(
        last.contains("\"state\":\"done\""),
        "{last}\n{:#?}",
        log(&c)
    );
    // Ahead by 0.5 ms and then by half of it.
    let full = |t: &[TraceSample]| {
        let mut v: Vec<_> = t.iter().filter(|s| s.vel.abs() > 7900.0).collect();
        v.sort_by_key(|s| s.at);
        (v[0].applied.abs(), v[v.len() - 1].applied.abs())
    };
    let (a, b) = full(&t);
    assert!(near(a, 4.0) && near(b, 2.0), "{a} {b}");

    let text = "G28 X\nG1 X10 F6000\nSTAGE DO=configure\nG1 X60 F6000\n\
                STAGE DO=set GAIN=0.77\nG1 X10\nG1 X60\nG1 X10\n";
    job(&r, &c, text);
    idle(&c);
    let last = last_job(&c);
    let why = "motor-offset stage tune/lead of stepper `stepper-x`: ";
    assert!(last.contains(why) && last.contains("at the trap"), "{last}");
    let m = lead(&c, "").unwrap();
    assert_eq!((m.muted.as_deref(), m.violations), (Some("violation"), 1));
    assert!(m.last_violation.unwrap().contains("at the trap"));
    // It is off, and comes back when it is configured.
    let t = traced(&r, || drop(run(&c, "G1 X30 F6000").unwrap()));
    assert!(t.is_empty());
    let m = lead(&c, "DO=configure GAIN=1").unwrap();
    assert_eq!(m.muted, None);
    let t = traced(&r, || drop(run(&c, "G1 X60 F6000").unwrap()));
    assert!(near(seconds(&t), 0.0005));
}

/// The stage is the machine's: it works on without its plugin's process,
/// until the motor's position reference changes, and the next process
/// finds it.
#[test]
fn a_stage_outlives_its_extension() {
    let (r, c) = up("orphan");
    lead(&c, "DO=configure").unwrap();
    let pid = r.host(&c)["pid"].as_u64().unwrap();
    let long = c.send(line("G1 X150 F600"));
    r.clock.sleep(Duration::from_secs(1));
    kill(u32::try_from(pid).unwrap());
    let t = traced(&r, || {
        c.wait(Some(long), Duration::from_secs(60)).unwrap();
        run(&c, "M400").unwrap();
    });
    assert!(near(seconds(&t), 0.0005), "{}", seconds(&t));
    assert_eq!(logged(&c, "started again in 1 s"), 1);
    r.wait(&c, HostStatus::Ready);
    let m = lead(&c, "").unwrap();
    assert_eq!((m.muted, m.tag.as_str()), (None, "lead 0.0005"));
    c.call(Call::MachineHome(HomeParams {
        axes: vec!["x".into()],
    }))
    .unwrap();
    assert_eq!(lead(&c, "").unwrap().muted.as_deref(), Some("home"));

    // One that looks after its stage itself, outside any command.
    again(&r, &c, "keep-stage");
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(
        logged(&c, "kept, it was Some(\"home\")"),
        1,
        "{:#?}",
        log(&c)
    );
    assert_eq!(lead(&c, "").unwrap().muted, None);
    c.call(Call::MachineDisable).unwrap();
    ready(&c);
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(lead(&c, "").unwrap().muted, None);
}

/// A library that cannot be used is said where a person looks; the config
/// loads, the plugin's commands work, and nothing is installed.
#[test]
fn a_library_that_is_no_stage() {
    for (tag, lib, why) in [
        (
            "abi",
            Some("test_stage_wrong_abi"),
            "built for stage ABI 99, this daemon has 1",
        ),
        (
            "symbol",
            Some("test_stage_no_symbol"),
            "does not export `kiseki_stage_motor_offset_v1`",
        ),
        ("missing", None, "No such file"),
    ] {
        let (r, c) = up_with(tag, "ok", NEEDS, lib);
        let s = stages(&c, "");
        let e = s[0].error.as_ref().unwrap();
        assert!(e.contains("tune/stage.so: ") && e.contains(why), "{e}");
        assert_eq!(logged(&c, "stage lead is not loaded: "), 1);
        let e = refused(&c, "DO=configure");
        assert!(e.message.contains(why), "{e:?}");
        assert_eq!(run(&c, "TUNE").unwrap(), ["3 moves"]);
        // Put in place, it is loaded when the extension starts.
        install(&r.dir, "test_stage");
        restart(&c).unwrap();
        r.clock.sleep(Duration::from_secs(1));
        r.wait(&c, HostStatus::Ready);
        lead(&c, "DO=configure").unwrap();
    }
}

/// With an instance in use: its file is overwritten, the extension
/// restarted, the config reloaded, and at last the daemon ends during a
/// print.
#[test]
fn reloads_and_a_shutdown_with_a_stage_in_use() {
    let (r, c) = up("reload");
    lead(&c, "DO=configure").unwrap();
    install(&r.dir, "test_stage_no_symbol");
    let moves = || {
        drop(
            run(&c, "G1 X60 F6000\n")
                .and_then(|_| run(&c, "G1 X10"))
                .unwrap(),
        )
    };
    assert!(near(seconds(&traced(&r, moves)), 0.0005));
    // The new file is what a restart loads; the old instance runs on.
    restart(&c).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    r.wait(&c, HostStatus::Ready);
    let s = stages(&c, "").remove(0);
    assert!(s.error.unwrap().contains("does not export"));
    assert_eq!(s.motors[0].muted, None);
    assert!(near(seconds(&traced(&r, moves)), 0.0005));
    // The same config: nothing changes.
    install(&r.dir, "test_stage");
    c.call(Call::ConfigReload).unwrap();
    assert_eq!(stages(&c, "")[0].motors.len(), 1);
    // Another: the machine is a new one, and the library is loaded again.
    *r.next.lock().unwrap() = config(&r.dir, "again", NEEDS);
    c.call(Call::ConfigReload).unwrap();
    ready(&c);
    r.wait(&c, HostStatus::Ready);
    assert_eq!(lead(&c, ""), None);
    lead(&c, "DO=configure").unwrap();
    assert!(near(seconds(&traced(&r, moves)), 0.0005));
    job(&r, &c, &"G1 X60 F1200\nG1 X10\n".repeat(50));
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(c.state().unwrap().summary, Summary::Printing);
    drop(c);
    drop(r);
}

/// A print that homes after its start runs on without the correction. The
/// log says so, once.
#[test]
fn the_log_says_when_a_print_goes_on_without_its_stage() {
    let dir = std::env::temp_dir().join(format!("kiseki-stage-macro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    install(&dir, "test_stage");
    config(&dir, "ok", NEEDS);
    let cfg = load(
        &dir,
        r#"plugin "tune" path="tune"
gcode-macro "START_PRINT" {
    gcode """
        G28 X
        G1 X10 F6000
        STAGE DO=configure
        """
}
"#,
    );
    let (r, c) = Rig::with(world(), dir, cfg, HostLimits::default());
    r.wait(&c, HostStatus::Ready);
    let t = traced(&r, || {
        job(
            &r,
            &c,
            "START_PRINT\nG1 X60 F6000\nG28 X\nG1 X60\nG28 X\nG1 X10\n",
        );
        idle(&c);
    });
    assert!(near(seconds(&t), 0.0005), "{}", seconds(&t));
    assert!(last_job(&c).contains("\"state\":\"done\""));
    r.clock.sleep(Duration::from_secs(1));
    let said = || -> Vec<String> {
        let l = log(&c).into_iter();
        let l = l.filter(|l| l.contains("plugin tune: stage lead is "));
        l.map(|l| l.split_once("lead is ").unwrap().1.to_string())
            .collect()
    };
    let off = "off on stepper-x (home): it is not applied until it is configured again";
    assert_eq!(said(), ["on stepper-x", off]);
    // The last word is right too when the plugin follows at once, and at
    // the end of the session.
    lead(&c, "DO=configure").unwrap();
    c.call(Call::SessionReconnect).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    let off = "off on stepper-x (disable): it is not applied until it is configured again";
    assert_eq!(said()[2..], ["on stepper-x", off]);
}

/// A stage that says that it does not use the position corrects a print to
/// its end, through a homing and a release in its middle, and the log has
/// nothing to say. The state shows which kind it is.
#[test]
fn a_print_goes_on_with_a_stage_that_does_not_use_the_position() {
    let (r, c) = up("speed");
    let text = "G28 X\nG90\nG1 X10 F6000\nSTAGE DO=configure TEXT=\"speed 0.0005\"\n\
                G1 X60 F6000\nG28 X\nG1 X60\nM84\nG28 X\nG1 X60\n";
    let t = traced(&r, || {
        job(&r, &c, text);
        idle(&c);
    });
    let last = last_job(&c);
    assert!(last.contains("\"state\":\"done\""), "{last}");
    // Three moves to X60, each corrected at its full speed.
    let fast: Vec<_> = t.iter().filter(|s| s.vel > 7990.0).collect();
    let runs = fast.chunk_by(|a, b| (b.at - a.at) < Duration::from_millis(100));
    assert_eq!(runs.count(), 3);
    assert!(fast.iter().filter(|s| near(s.applied, 4.0)).count() * 10 > fast.len() * 9);
    let m = lead(&c, "").unwrap();
    assert_eq!((m.uses_position, m.muted, m.violations), (false, None, 0));
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(logged(&c, "plugin tune: stage lead is on stepper-x"), 1);
    assert_eq!(logged(&c, "stage lead is off"), 0, "{:#?}", log(&c));
    assert_eq!(logged(&c, "stage lead is taken off"), 0, "{:#?}", log(&c));
    // A reference that the plugin names is compared all the same.
    let e = refused(&c, "DO=configure-measured GAIN=0 TEXT=\"speed 0.0005\"");
    let why = "is not the one the parameters were made for";
    assert!(e.message.contains(why), "{e:?}");
    // The other kind in its place is muted again.
    assert!(lead(&c, "DO=configure").unwrap().uses_position);
    run(&c, "G28 X").unwrap();
    assert_eq!(lead(&c, "").unwrap().muted.as_deref(), Some("home"));
    // It goes with the machine, and the log says that too.
    lead(&c, "DO=configure TEXT=\"speed 0.0005\"").unwrap();
    c.call(Call::SessionReconnect).unwrap();
    r.clock.sleep(Duration::from_secs(1));
    let l = log(&c);
    let last = l.iter().rfind(|l| l.contains("stage lead is "));
    let off = "plugin tune: stage lead is taken off stepper-x (the session ended)";
    assert!(last.is_some_and(|l| l.contains(off)), "{l:#?}");
}

/// A plugin command that ignores what its wait returned takes the stop's
/// only message: the job fails all the same.
#[test]
fn a_violation_that_a_plugin_ignores_fails_the_job() {
    let (r, c) = up("swallow");
    let text = "G28 X\nG90\nG1 X10 F6000\nSTAGE DO=configure\nG1 X60 F6000\n\
                STAGE DO=set GAIN=0.77\nG1 X10\nSTAGE DO=ignore\nG1 Y50\nG1 Y60\n";
    job(&r, &c, text);
    idle(&c);
    let last = last_job(&c);
    assert!(last.contains("\"state\":\"failed\""), "{last}");
    assert!(last.contains("at the trap"), "{last}");
    r.clock.sleep(Duration::from_secs(1));
    assert_eq!(
        logged(
            &c,
            "Warn plugin tune: stage lead is off on stepper-x (violation: "
        ),
        1,
        "{:#?}",
        log(&c)
    );
}

/// On a real clock, as a library that does not return from `create` holds up
/// a virtual one; the motors are released. The test plugin configures at its
/// start with what [`own`] gives it.
fn up_real(tag: &str) -> (Rig, LocalClient) {
    let real = kiseki_time::Clock::real();
    let dir = std::env::temp_dir().join(format!("kiseki-stage-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    install(&dir, "test_stage");
    let cfg = config(&dir, "ok", NEEDS);
    let (r, c) = Rig::with(real, dir, cfg, HostLimits::default());
    r.wait(&c, HostStatus::Ready);
    (r, c)
}

/// Enable the motors for the first time. The simulated devices' clocks are
/// measured on the real one: on a busy computer that takes more than one
/// try. Any other refusal fails the test.
fn enable_real(r: &Rig, c: &LocalClient) {
    for _ in 0..20 {
        match c.call(Call::MachineEnable) {
            Ok(_) => return,
            Err(e) if e.message.contains("clock model too poor") => {
                r.clock.sleep(Duration::from_millis(200));
            }
            Err(e) => panic!("{e:?}\n{}", log(c).join("\n")),
        }
    }
    panic!("no good clock model:\n{}", log(c).join("\n"));
}

fn own(r: &Rig, c: &LocalClient, text: &str) {
    std::fs::write(r.dir.join("tune/own"), text).unwrap();
    again(r, c, "own-stage");
}

fn wait_until(r: &Rig, c: &LocalClient, what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        r.clock.sleep(Duration::from_millis(50));
    }
    panic!("never {what}:\n{}", log(c).join("\n"));
}

/// The motors are enabled while the library makes the instance, before the
/// machine has even heard of it.
#[test]
fn a_reference_that_changes_while_a_stage_is_made_refuses_it() {
    let (r, c) = up_real("reference");
    let slow = r.dir.join("slow");
    own(&r, &c, &format!("wait {} 0.0005", slow.display()));
    let made = slow.with_extension("in");
    wait_until(&r, &c, "in create", || made.exists());
    enable_real(&r, &c);
    std::fs::write(slow.with_extension("go"), "").unwrap();
    wait_until(&r, &c, "refused", || {
        logged(&c, "position reference changed meanwhile") == 1
    });
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    assert!(!m.motor_offset_status(X).unwrap().installed);
}

/// A process that is replaced may still have a call at work: its stage does
/// not take the place of its successor's.
#[test]
fn a_process_that_was_replaced_installs_nothing() {
    let (r, c) = up_real("replaced");
    enable_real(&r, &c);
    let slow = r.dir.join("slow");
    let file = |end: &str| slow.with_extension(end);
    own(&r, &c, &format!("wait {} 0.0005", slow.display()));
    wait_until(&r, &c, "in create", || file("in").exists());
    own(&r, &c, "lead 0.001");
    wait_until(&r, &c, "on", || logged(&c, "own `lead 0.001`: Ok") == 1);
    std::fs::write(file("go"), "").unwrap();
    // Its instance is dropped, and not the one that is in force.
    wait_until(&r, &c, "refused", || file("gone").exists());
    r.clock.sleep(Duration::from_millis(300));
    assert_eq!(logged(&c, "stage lead is on stepper-x"), 1);
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let st = m.motor_offset_status(X).unwrap();
    assert_eq!((st.installed, st.muted), (true, None));
}

/// A stage whose drop does not end before the daemon has answered others.
struct Clingy {
    clock: kiseki_time::Clock,
    dropping: mpsc::Sender<()>,
    answered: std::sync::Mutex<mpsc::Receiver<()>>,
    held_up: mpsc::Sender<bool>,
}

/// Wait in virtual time for a message.
fn got<T>(clock: &kiseki_time::Clock, from: &mpsc::Receiver<T>) -> Option<T> {
    (0..1000).find_map(|_| {
        clock.sleep(Duration::from_millis(20));
        from.try_recv().ok()
    })
}

impl kiseki_machine::MotorOffset for Clingy {
    fn bounds(&self) -> kiseki_machine::OffsetBounds {
        kiseki_machine::OffsetBounds::new(1.0, 1000.0, &[])
    }
    fn eval(&self, _: u32, _: &[f64], _: &[f64], _: &[f64], out: &mut [f64]) {
        out.fill(0.0);
    }
}

impl Drop for Clingy {
    fn drop(&mut self) {
        let _ = self.dropping.send(());
        let r = self.answered.lock().unwrap();
        let _ = self.held_up.send(got(&self.clock, &r).is_none());
    }
}

/// The drop of an instance that goes with its machine holds no lock of the
/// daemon's: at a reconnect, a reload with changes and the shutdown.
#[test]
fn a_stage_that_goes_with_its_machine_holds_nobody_up() {
    let (mut r, c) = up("clingy");
    let handle = r.daemon.as_ref().unwrap().handle();
    for how in ["reconnect", "reload", "shutdown"] {
        idle(&c);
        c.call(Call::MachineEnable).unwrap();
        let ((dropping, begun), (answer, answered)) = (mpsc::channel(), mpsc::channel());
        let (held_up, result) = mpsc::channel();
        let s = Clingy {
            clock: r.clock.clone(),
            dropping,
            answered: std::sync::Mutex::new(answered),
            held_up,
        };
        let m = handle.machine().unwrap();
        m.motor_offset_install(X, std::sync::Arc::new(s), &[])
            .unwrap();
        drop(m);
        let (mut call, mut ends) = (None, None);
        match how {
            "reconnect" => call = Some(c.send(Call::SessionReconnect)),
            "reload" => {
                *r.next.lock().unwrap() = config(&r.dir, "again", NEEDS);
                call = Some(c.send(Call::ConfigReload));
            }
            _ => {
                let d = r.daemon.take().unwrap();
                ends = Some(r.clock.spawn("shutdown", move || d.shutdown()).unwrap());
            }
        }
        got(&r.clock, &begun).expect(how);
        // What everybody needs: the state, and the daemon's own look.
        if ends.is_none() {
            log(&c);
            c.state().unwrap();
        }
        assert!(handle.machine().is_none());
        answer.send(()).unwrap();
        assert_eq!(got(&r.clock, &result), Some(false), "{how}");
        if let Some(id) = call {
            let r = c.wait(Some(id), Duration::from_secs(20)).unwrap();
            r.into_result().unwrap();
        }
        if let Some(t) = ends {
            t.join().unwrap();
        }
    }
}
