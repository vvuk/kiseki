// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! The example plugin `examples/plugins/lag-compensation`, end to end in
//! virtual time: its own manifest, program and library under the daemon.
//! That it does what it says is measured on the steps of the simulated
//! motor, not on what the plugin or the machine report.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::host_process::{
    self, Rig, beside_the_tests, idle, line, load_on, log, logged, plugin, run, world,
};
use kiseki_api::ext::{
    ExtRestartParams, HostStatus, StageClearParams, StageMotorState, StageState,
};
use kiseki_api::{AccelRecordParams, Call, ErrorCode, HomeParams, JobStartParams, Summary};
use kiseki_config::{LoadOptions, PrinterConfig};
use kiseki_printer::{HostLimits, LocalClient};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Machine motor 0.
const X: usize = 0;
const NAME: &str = "lag_compensation";
/// Seconds.
const LAG: f64 = 0.002;
/// The cruise of [`DIAGONAL`] on each axis, microsteps/s: a speed that does not
/// fall into step with the device's motion ticks, or a mean over many ticks
/// would not be one over every part of a microstep.
const V: f64 = 97.3 * 80.0;

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/lag-compensation")
}

/// The plugin as its README installs it, with `library` as its library, in
/// a printer config with the option `lag` and `more`.
fn config(dir: &Path, library: &str, lag: &str, more: &str) -> PrinterConfig {
    config_on(ENDER, dir, library, lag, more)
}

const ENDER: &str = "ender3-skr-mini-test-fixture.kdl";

/// [`config`] on the printer config `base`.
fn config_on(base: &str, dir: &Path, library: &str, lag: &str, more: &str) -> PrinterConfig {
    let d = dir.join("lag");
    for sub in ["bin", "lib"] {
        std::fs::create_dir_all(d.join(sub)).unwrap();
    }
    std::fs::copy(source().join("plugin.kdl"), d.join("plugin.kdl")).unwrap();
    let program = d.join("bin/lag_compensation");
    let built = beside_the_tests(NAME);
    let built = host_process::program(built, source().join("src/main.rs"));
    let _ = std::fs::remove_file(&program);
    std::os::unix::fs::symlink(built, program).unwrap();
    std::fs::copy(
        host_process::library(library),
        d.join("lib/liblag_compensation.so"),
    )
    .unwrap();
    load_on(
        dir,
        base,
        &format!("plugin \"{NAME}\" path=\"lag\" {{\n    lag \"{lag}\"\n}}\n{more}"),
    )
}

/// The plugin's `src/lib.rs`, built as an example of `kiseki-stage`.
const LIBRARY: &str = NAME;

fn up_with(tag: &str, library: &str, lag: &str) -> (Rig, LocalClient) {
    up_on(ENDER, tag, library, lag, |_| {})
}

/// [`up_with`] on the printer config `base`, changed by `edit`.
fn up_on(
    base: &str,
    tag: &str,
    library: &str,
    lag: &str,
    edit: impl FnOnce(&mut PrinterConfig),
) -> (Rig, LocalClient) {
    let dir = std::env::temp_dir().join(format!("kiseki-lag-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    let mut cfg = config_on(base, &dir, library, lag, "");
    edit(&mut cfg);
    let (mut r, c) = Rig::with(world(), dir, cfg, HostLimits::default());
    r.plugin = NAME;
    r.wait(&c, HostStatus::Ready);
    r.clock.sleep(Duration::from_secs(2));
    (r, c)
}

fn up(tag: &str) -> (Rig, LocalClient) {
    up_with(tag, LIBRARY, "stepper-x=0.002 stepper-y=0.002")
}

/// The stage as the state document has it: what a front end sees.
fn stage(c: &LocalClient) -> StageState {
    let s = c.state().unwrap().ext[NAME]["stages"][0].clone();
    serde_json::from_value(s).unwrap()
}

/// The stage on X.
fn on_x(c: &LocalClient) -> Option<StageMotorState> {
    let s = stage(c);
    assert_eq!(s.error, None, "{s:?}");
    s.motors.into_iter().find(|m| m.motor == "stepper-x")
}

/// The motors that lead: with the stage applied and switched on.
fn leading(c: &LocalClient) -> Vec<String> {
    let on = |m: &StageMotorState| m.muted.is_none() && m.controls["enabled"] > 0.0;
    let m = stage(c).motors.into_iter();
    m.filter(on).map(|m| m.motor).collect()
}

/// The answer to `LAG_STATUS`.
fn lines(c: &LocalClient) -> Vec<String> {
    let out = run(c, "LAG_STATUS").unwrap();
    out.iter().flat_map(|o| o.lines()).map(Into::into).collect()
}

/// The line of X in the answer to `LAG_STATUS`.
fn status(c: &LocalClient) -> String {
    let out = lines(c);
    let x = out.iter().find(|l| l.starts_with("stepper-x: "));
    x.unwrap_or_else(|| panic!("{out:?}")).clone()
}

/// The microsteps that every simulated motor has made.
fn steps(r: &Rig) -> Vec<i64> {
    r.sim.lock().unwrap().as_ref().unwrap().motor_steps()
}

/// Run `text` as a print; how long it took.
fn print(r: &Rig, c: &LocalClient, text: &str) -> Duration {
    std::fs::write(r.dir.join("gcode/job.gcode"), text).unwrap();
    let t = r.clock.now();
    c.call(Call::JobStart(JobStartParams {
        file: "job.gcode".into(),
        run: None,
    }))
    .unwrap();
    idle(c);
    r.clock.elapsed(t)
}

fn last_job(c: &LocalClient) -> String {
    let j = serde_json::to_value(c.state().unwrap().last_job).unwrap();
    j.to_string()
}

/// X and Y together, each at `V` for most of the way.
const DIAGONAL: &str = "G90\nG1 X110 Y200 F8256.1\nG1 X10 Y100\n";

/// How far the simulated motor X runs ahead of Y while both cruise on a
/// diagonal, in seconds of travel: the mean on the way there and on the way
/// back. Y has no lead. The two are told the same positions at the same
/// instants, so the steps they have made say it all.
fn lead(r: &Rig, c: &LocalClient) -> [f64; 2] {
    lead_in(r, c, DIAGONAL)
}

/// [`lead`] in another print that goes there and back, in which the two
/// motors make the same steps.
fn lead_in(r: &Rig, c: &LocalClient, text: &str) -> [f64; 2] {
    const EVERY: Duration = Duration::from_micros(731);
    /// Samples on either side that have to be at the full speed too.
    const AROUND: usize = 40;
    let rest = steps(r);
    std::fs::write(r.dir.join("gcode/job.gcode"), text).unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "job.gcode".into(),
        run: None,
    }))
    .unwrap();
    let mut seen = Vec::new();
    for i in 1..20_000 {
        r.clock.sleep(EVERY);
        let now = steps(r);
        seen.push([0, 1].map(|m| (now[m] - rest[m]) as f64));
        if i % 500 == 0 && c.state().unwrap().summary == Summary::Idle {
            break;
        }
    }
    assert_eq!(seen.last(), Some(&[0.0; 2]), "the end is exact");
    let full = V * EVERY.as_secs_f64() * AROUND as f64;
    let mut ahead = [(0.0, 0u32); 2];
    for w in seen.windows(2 * AROUND + 1) {
        let (a, now, b) = (w[0], w[AROUND], w[2 * AROUND]);
        let cruises = |m: usize| {
            let (before, after) = (now[m] - a[m], b[m] - now[m]);
            (before.abs() - full).abs() < 2.0 && (after - before).abs() < 3.0
        };
        if cruises(0) && cruises(1) {
            let back = b[1] < a[1];
            let sign = if back { -1.0 } else { 1.0 };
            let of = &mut ahead[usize::from(back)];
            *of = (of.0 + sign * (now[0] - now[1]), of.1 + 1);
        }
    }
    ahead.map(|(sum, n)| {
        assert!(n > 500, "{n} samples");
        sum / f64::from(n) / V
    })
}

/// To a tenth of a microstep.
fn near(got: [f64; 2], want: f64) {
    println!("a lag of {want} s: the motor leads by {got:?} s");
    assert!(
        got.iter().all(|g| (g - want).abs() < 0.1 / V),
        "{got:?} s, expected {want}"
    );
}

/// It installs itself, and the motor runs ahead by the lag at a constant
/// speed in either direction, stands where it was told to, and takes no
/// longer.
#[test]
fn the_motor_leads_by_the_lag() {
    let (r, c) = up_with("lead", LIBRARY, "stepper-x=0.002");
    let m = on_x(&c).unwrap();
    assert_eq!((m.muted, m.uses_position), (None, false));
    assert_eq!(
        m.controls,
        [("gain".to_string(), 1.0), ("enabled".to_string(), 1.0)].into()
    );
    near(lead(&r, &c), LAG);
    assert!(
        status(&c).ends_with("lag 0.002 s, gain 1: on, held back in 0.0 % of the motion"),
        "{}",
        status(&c)
    );
    run(&c, "LAG_DISABLE").unwrap();
    assert!(status(&c).ends_with(": disabled"), "{}", status(&c));
    near(lead(&r, &c), 0.0);
    run(&c, "LAG_ENABLE").unwrap();
    run(&c, "LAG_GAIN GAIN=0.5").unwrap();
    near(lead(&r, &c), LAG / 2.0);
    // The gain is still a half.
    run(&c, "LAG_SET MOTOR=stepper-x LAG=0.001").unwrap();
    near(lead(&r, &c), 0.0005);
    run(&c, "LAG_SET MOTOR=stepper-x LAG=0").unwrap();
    assert_eq!(on_x(&c), None);
    assert_eq!(lines(&c), ["no motor has a lag"]);

    // Corners, short moves, and stops: every end is exact.
    run(&c, "LAG_GAIN GAIN=1").unwrap();
    let path =
        "G90\nG1 X50 Y120 F9000\nG1 X50.3 Y120.2\nG1 X49 Y118\nG4 P100\nG1 X90 Y90\nG1 X10 Y100\n";
    let rest = steps(&r);
    let mut took = Vec::new();
    for lag in ["0", "0.002"] {
        for motor in ["stepper-x", "stepper-y"] {
            run(&c, &format!("LAG_SET MOTOR={motor} LAG={lag}")).unwrap();
        }
        took.push(print(&r, &c, path).as_secs_f64());
        assert_eq!(steps(&r), rest);
    }
    println!("the same print without and with a lead: {took:?} s");
    // The daemon's own look at a job's end is every 50 ms.
    assert!((took[0] - took[1]).abs() < 0.06, "{took:?}");
}

/// With the motors released after a new start of the machine it is there
/// before anybody asks, so a print is corrected from its first move, through
/// a homing and a release in its middle. The gain is changed on the way, in
/// the middle of a straight line, without a stop.
#[test]
fn a_print_is_corrected_from_its_first_move_to_its_last() {
    let (r, c) = up("print");
    c.call(Call::SessionReconnect).unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(on_x(&c).unwrap().muted, None);
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    m.motor_offset_trace(X, Some(1 << 18)).unwrap();
    print(
        &r,
        &c,
        "G28 X Y\nG90\nG1 X60 F5838\nG28 X\nG1 X60\nM84\nG28 X\nG1 X60\n\
         LAG_GAIN GAIN=0.5\nG1 X110\n",
    );
    assert!(
        last_job(&c).contains("\"state\":\"done\""),
        "{}",
        last_job(&c)
    );
    let t = m.motor_offset_take_trace(X).unwrap();
    let fast: Vec<_> = t.iter().filter(|s| s.vel.abs() > V - 1.0).collect();
    let lead = |s: &kiseki_machine::TraceSample| s.applied / s.vel;
    // Apart in time, or by the change of the gain, which takes its moment.
    let runs = fast.chunk_by(|a, b| {
        b.at - a.at < Duration::from_millis(100) && (lead(a) - lead(b)).abs() < 1e-6
    });
    let runs = runs.filter(|r| r.len() > 100);
    // In the middle of each cruise, seconds.
    let got: Vec<f64> = runs
        .map(|r| r[r.len() / 2])
        .map(|s| s.applied / s.vel)
        .collect();
    let want = [LAG, LAG, LAG, LAG / 2.0];
    let right = got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6);
    assert!(got.len() == want.len() && right, "{got:?}");
    assert_eq!(logged(&c, "stage lag is off"), 0, "{:#?}", log(&c));
    assert_eq!(on_x(&c).unwrap().violations, 0);
}

/// In a print file `LAG_ENABLE` waits for the motion to end, as `M400` does:
/// the toolhead stands in the middle of a straight line. The commands that
/// only set controls do not stop it. The plugin's documents say so.
#[test]
fn only_a_command_that_places_stages_stops_a_print() {
    let (r, c) = up_with("stop", LIBRARY, "stepper-x=0.002");
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let mut took = Vec::new();
    for (line, runs) in [
        ("M105", 1),
        ("M400", 2),
        ("LAG_ENABLE", 2),
        ("LAG_GAIN GAIN=0.5", 1),
        ("LAG_DISABLE", 1),
        ("LAG_STATUS", 1),
    ] {
        run(&c, "G1 X10 F6000").unwrap();
        run(&c, "M400").unwrap();
        r.clock.sleep(Duration::from_secs(1));
        let before = m.motion_stats().runs;
        let text = format!("G90\nG1 X60 F1200\n{line}\nG1 X110\n");
        took.push(print(&r, &c, &text).as_secs_f64());
        assert_eq!(m.motion_stats().runs - before, runs, "{line}");
        assert!(last_job(&c).contains("\"state\":\"done\""), "{line}");
    }
    println!("the print with each line: {took:?} s");
    assert!(took[1..3].iter().all(|t| t - took[0] > 0.1), "{took:?}");
    // The daemon's own look at a job's end is every 50 ms.
    assert!(
        took[3..].iter().all(|t| (t - took[0]).abs() < 0.06),
        "{took:?}"
    );
}

/// The gain is changed by hand while a file prints, and the status right
/// after a new start of the program says which lag a motor has.
#[test]
fn the_gain_changes_by_hand_during_a_print() {
    let (r, c) = up_with("live", LIBRARY, "stepper-x=0.002");
    run(&c, "LAG_SET MOTOR=stepper-x LAG=0.001").unwrap();
    let m = r.daemon.as_ref().unwrap().handle().machine().unwrap();
    let before = m.motion_stats().runs;
    m.motor_offset_trace(X, Some(1 << 18)).unwrap();
    let there = (0..300).map(|i| 10.5 + f64::from(i) * 0.3);
    let back = there.clone().rev();
    let text: String = there.chain(back).map(|x| format!("G1 X{x}\n")).collect();
    std::fs::write(
        r.dir.join("gcode/job.gcode"),
        format!("G90\nG1 F1200\n{text}"),
    )
    .unwrap();
    c.call(Call::JobStart(JobStartParams {
        file: "job.gcode".into(),
        run: None,
    }))
    .unwrap();
    r.clock.sleep(Duration::from_secs(1));
    let e = run(&c, "LAG_ENABLE").unwrap_err();
    assert!(e.message.contains("not allowed from the console"), "{e:?}");
    let asked = r.clock.now();
    run(&c, "LAG_GAIN GAIN=0.5").unwrap();
    assert!(status(&c).contains("gain 0.5: on"), "{}", status(&c));
    // The loop of the program leaves what the command set.
    r.clock.sleep(Duration::from_millis(1500));
    assert_eq!(on_x(&c).unwrap().controls["gain"], 0.5);
    restart(&r, &c);
    assert!(
        status(&c)
            .ends_with("lag 0.002 s, gain 0.5: on, with a lag of 0.001 s until nothing moves"),
        "{}",
        status(&c)
    );
    idle(&c);
    assert!(last_job(&c).contains("\"state\":\"done\""));
    assert_eq!(m.motion_stats().runs - before, 1, "it never stopped");
    let t = m.motor_offset_take_trace(X).unwrap();
    let lead = |s: &kiseki_machine::TraceSample| s.applied / s.vel;
    let half = t
        .iter()
        .find(|s| s.at > asked && s.vel.abs() > 1000.0 && (lead(s) - 0.0005).abs() < 1e-6);
    let after = half.unwrap().at - asked;
    println!("the lead is halved after {after:?}");
    assert!(after < Duration::from_millis(600), "{after:?}");
}

fn restart(r: &Rig, c: &LocalClient) {
    c.call(Call::ExtRestart(ExtRestartParams {
        plugin: NAME.into(),
    }))
    .unwrap();
    r.clock.sleep(Duration::from_secs(3));
    r.wait(c, HostStatus::Ready);
}

/// The program finds the gain and the switch that were set before it was
/// started again; the lag is the config's.
#[test]
fn a_new_start_of_the_program_goes_on() {
    let (r, c) = up_with("restart", LIBRARY, "stepper-x=0.002");
    run(&c, "LAG_GAIN GAIN=0.5").unwrap();
    run(&c, "LAG_SET MOTOR=stepper-x LAG=0.001").unwrap();
    restart(&r, &c);
    assert!(
        status(&c).contains("lag 0.002 s, gain 0.5: on"),
        "{}",
        status(&c)
    );
    near(lead(&r, &c), LAG / 2.0);
    run(&c, "LAG_DISABLE").unwrap();
    restart(&r, &c);
    assert!(status(&c).ends_with(": disabled"), "{}", status(&c));
    near(lead(&r, &c), 0.0);
    // During a print it waits for its end.
    let _ = c.send(line("G1 X100 F600"));
    r.clock.sleep(Duration::from_millis(500));
    restart(&r, &c);
    assert_eq!(logged(&c, "no lead"), 0, "{:#?}", log(&c));
    assert!(on_x(&c).is_some());
}

/// What `LAG_SET` did is over with a new start of the program, also on a
/// motor that the config gives no lag: the motor and the status agree.
#[test]
fn a_new_start_takes_off_what_the_config_does_not_have() {
    let (r, c) = up_with("union", LIBRARY, "stepper-x=0");
    assert_eq!(lines(&c), ["no motor has a lag"]);
    for motor in ["stepper-x", "stepper-z"] {
        run(&c, &format!("LAG_SET MOTOR={motor} LAG=0.002")).unwrap();
    }
    near(lead(&r, &c), LAG);
    assert_eq!(leading(&c), ["stepper-x", "stepper-z"]);
    restart(&r, &c);
    assert_eq!(lines(&c), ["no motor has a lag"]);
    assert_eq!(stage(&c).motors, []);
    near(lead(&r, &c), 0.0);
    // While something moves the stage from before stays.
    run(&c, "LAG_SET MOTOR=stepper-x LAG=0.001").unwrap();
    let _ = c.send(line("G1 X100 F600"));
    r.clock.sleep(Duration::from_millis(500));
    restart(&r, &c);
    assert_eq!(leading(&c), ["stepper-x"]);
    run(&c, "M400").unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(stage(&c).motors, []);
}

/// A stage that is there already and cannot be replaced goes off, as the
/// status says.
#[test]
fn a_stage_that_cannot_be_replaced_is_off() {
    let (r, c) = up_with("replace", LIBRARY, "stepper-x=0.002");
    let so = r.dir.join("lag/lib/liblag_compensation.so");
    std::fs::remove_file(&so).unwrap();
    restart(&r, &c);
    assert!(stage(&c).error.is_some());
    assert_eq!(leading(&c), [""; 0]);
    assert!(lines(&c)[0].starts_with("stopped: "), "{:?}", lines(&c));
    assert!(status(&c).ends_with(": off"), "{}", status(&c));
    near(lead(&r, &c), 0.0);
    let said = "the lead is off on every motor: ";
    assert_eq!(logged(&c, said), 1, "{:#?}", log(&c));
    std::fs::copy(host_process::library(LIBRARY), so).unwrap();
    restart(&r, &c);
    run(&c, "LAG_ENABLE").unwrap();
    near(lead(&r, &c), LAG);
}

/// On a CoreXY both belts lead or neither. One of them is measured against
/// the other on a move along X. A recording that runs at the start only
/// delays the stage.
#[test]
fn the_belts_of_a_corexy() {
    let base = "corexy-accel-ebb36.kdl";
    let (r, c) = up_on(base, "corexy", LIBRARY, "belt-a=0.002", |_| {});
    let along_x = "G90\nG1 X110 F5838\nG1 X10\n";
    near(lead_in(&r, &c, along_x), LAG);
    run(&c, "LAG_SET MOTOR=belt-b LAG=0.002").unwrap();
    near(lead_in(&r, &c, along_x), 0.0);
    run(&c, "LAG_SET MOTOR=belt-b LAG=0").unwrap();
    // The program starts while its stage cannot be placed.
    let _ = c.send(Call::AccelRecord(AccelRecordParams {
        accel: "toolhead".into(),
        rate: 1600,
        range: 4,
        seconds: 15.0,
    }));
    r.clock.sleep(Duration::from_secs(3));
    let placed = logged(&c, "stage lag is on belt-a");
    restart(&r, &c);
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(logged(&c, "stage lag is on belt-a"), placed, "not yet");
    r.clock.sleep(Duration::from_secs(15));
    assert_eq!(logged(&c, "stage lag is on belt-a"), placed + 1);
    assert_eq!(logged(&c, "the lead is off"), 0, "{:#?}", log(&c));
    assert_eq!(leading(&c), ["belt-a"]);
}

/// What `LAG_DISABLE` switched off stays so over a new machine, and over a
/// new start of the program.
#[test]
fn disabled_stays_disabled() {
    let (r, c) = up("disabled");
    run(&c, "LAG_DISABLE").unwrap();
    c.call(Call::SessionReconnect).unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(stage(&c).motors.len(), 2);
    assert_eq!(leading(&c), [""; 0]);
    restart(&r, &c);
    assert_eq!(leading(&c), [""; 0]);
    run(&c, "LAG_ENABLE").unwrap();
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
    // A fault takes the stages with the machine; nobody has to ask again.
    c.call(Call::Estop).unwrap();
    r.clock.sleep(Duration::from_secs(2));
    c.call(Call::MachineRecover).unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
    assert_eq!(logged(&c, "the lead is off"), 0, "{:#?}", log(&c));
}

/// The printer's owner takes the stage off one motor: no motor leads any more,
/// over a new machine and a new start of the program, until it is asked for.
#[test]
fn a_stage_taken_off_by_hand_stays_off() {
    let (r, c) = up("hand");
    c.call(Call::StageClear(StageClearParams {
        stage: "lag".into(),
        motor: "stepper-x".into(),
        plugin: Some(NAME.into()),
    }))
    .unwrap();
    let off = || {
        r.clock.sleep(Duration::from_secs(5));
        assert_eq!(on_x(&c), None);
        assert_eq!(leading(&c), [""; 0]);
        let out = lines(&c);
        assert!(out[0].contains("stepper-x: its stage was taken off by hand"));
    };
    off();
    c.call(Call::SessionReconnect).unwrap();
    off();
    assert_eq!(logged(&c, "taken off by hand"), 1, "{:#?}", log(&c));
    restart(&r, &c);
    off();
    run(&c, "LAG_ENABLE").unwrap();
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
    c.call(Call::SessionReconnect).unwrap();
    r.clock.sleep(Duration::from_secs(5));
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
}

/// A lag that the motor cannot follow is refused with the largest one that
/// it can, and that one is taken. The limits are the motor's own: Z, which
/// never accelerates like that, takes the longest one.
#[test]
fn a_lag_that_is_too_long_names_one_that_fits() {
    let (_r, c) = up_on(ENDER, "long", LIBRARY, "", |cfg| {
        cfg.kinematics.max_accel = 60_000.0;
        cfg.axes[0].max_accel = 60_000.0;
    });
    let e = run(&c, "LAG_SET MOTOR=stepper-x LAG=0.01").unwrap_err();
    println!("{e:?}");
    let (_, fits) = e.message.split_once("at most ").unwrap();
    let (fits, _) = fits.split_once(" s fits").unwrap();
    assert!((0.001..0.01).contains(&fits.parse::<f64>().unwrap()));
    run(&c, &format!("LAG_SET MOTOR=stepper-x LAG={fits}")).unwrap();
    run(&c, "LAG_SET MOTOR=stepper-z LAG=0.01").unwrap();
    assert_eq!(leading(&c), ["stepper-x", "stepper-z"]);
    let e = run(&c, "LAG_SET MOTOR=stepper-x LAG=1.5").unwrap_err();
    assert!(e.message.contains("seconds: 2 ms is 0.002"), "{e:?}");
}

/// What cannot work is said once in the event log and by every command. One
/// motor that cannot lead keeps the others from it, until it is taken out.
#[test]
fn what_cannot_work_is_said() {
    for (tag, lag, why) in [
        ("syntax", "stepper-x", "write <stepper>=<seconds>"),
        (
            "range",
            "stepper-x=0.5",
            "outside 0 to 0.01. It is in seconds",
        ),
    ] {
        let (_r, c) = up_with(tag, LIBRARY, lag);
        assert_eq!(logged(&c, why), 1, "{:#?}", log(&c));
        let e = run(&c, "LAG_STATUS").unwrap_err();
        assert!(e.message.contains(why), "{e:?}");
    }
    for (tag, lag, why) in [
        (
            "motor",
            "stepper-q=0.001 stepper-x=0.002",
            "the printer has no stepper `stepper-q`; it has stepper-x, stepper-y,",
        ),
        (
            "extruder",
            "extruder=0.001 stepper-x=0.002",
            "the motor turns with the extruder",
        ),
    ] {
        let (r, c) = up_with(tag, LIBRARY, lag);
        r.clock.sleep(Duration::from_secs(10));
        assert_eq!(logged(&c, why), 1, "{:#?}", log(&c));
        let out = lines(&c);
        assert!(
            out[0].starts_with("stopped: ") && out[0].contains(why),
            "{out:?}"
        );
        assert_eq!(leading(&c), [""; 0]);
        // It has tried the other one as well.
        let e = run(&c, "LAG_ENABLE").unwrap_err();
        assert!(e.message.contains(why), "{e:?}");
        assert!(on_x(&c).is_some());
        assert_eq!(leading(&c), [""; 0]);
        // Refused, a set changes nothing.
        let e = run(&c, "LAG_SET MOTOR=stepper-w LAG=0.001").unwrap_err();
        assert!(e.message.contains("has no stepper `stepper-w`"), "{e:?}");
        assert_eq!(lines(&c).len(), 3);
        assert!(run(&c, "LAG_GAIN GAIN=2").is_err());
        assert!(status(&c).contains("lag 0.002 s, gain 1: off"));
        let bad = lag.split('=').next().unwrap();
        run(&c, &format!("LAG_SET MOTOR={bad} LAG=0")).unwrap();
        run(&c, "LAG_ENABLE").unwrap();
        assert_eq!(leading(&c), ["stepper-x"]);
        assert_eq!(lines(&c).len(), 1);
    }
}

/// A motor that has another plugin's stage: the message names it.
#[test]
fn the_motor_of_another_plugin_is_left_alone() {
    let dir = std::env::temp_dir().join(format!("kiseki-lag-second-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("gcode")).unwrap();
    std::fs::create_dir_all(dir.join("other")).unwrap();
    std::fs::copy(host_process::library("test_stage"), dir.join("other/s.so")).unwrap();
    std::fs::write(
        dir.join("other/plugin.kdl"),
        format!(
            "plugin \"tune\" version=\"1\" api=0 license=\"MPL-2.0\"\n\
             extension exec=\"{}\"\nneeds \"motion\" \"stage\"\n\
             option \"start\" type=\"string\" default=\"own-stage\"\n\
             stage \"lead\" kind=\"motor-offset\" lib=\"s.so\"\n",
            plugin().display()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("other/own"), "lead 0.0005").unwrap();
    // X is asked for by a command, once the other has it.
    let more = "plugin \"tune\" path=\"other\"\n";
    let cfg = config(&dir, LIBRARY, "stepper-y=0.002", more);
    let (mut r, c) = Rig::with(world(), dir, cfg, HostLimits::default());
    r.wait(&c, HostStatus::Ready);
    r.plugin = NAME;
    r.wait(&c, HostStatus::Ready);
    // The other one configures once, at its start: the motors must be on.
    c.call(Call::ExtRestart(ExtRestartParams {
        plugin: "tune".into(),
    }))
    .unwrap();
    r.clock.sleep(Duration::from_secs(3));
    assert_eq!(
        logged(&c, "stage lead is on stepper-x"),
        1,
        "{:#?}",
        log(&c)
    );
    let e = run(&c, "LAG_SET MOTOR=stepper-x LAG=0.001").unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(
        e.message.contains("the stage tune/lead is installed there"),
        "{e:?}"
    );
    assert_eq!(lines(&c).len(), 1);
}

/// A stage that breaks its promise (the test library in place of the
/// plugin's own, which cannot) stops the print. The plugin says so once and
/// takes the lead from every motor, over a homing and a new start of the
/// program, until it is asked.
#[test]
fn after_a_violation_every_motor_is_off_until_asked() {
    let (r, c) = up_with(
        "violation",
        "test_stage",
        "stepper-x=0.0005 stepper-y=0.0005",
    );
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
    print(&r, &c, "G1 X60 F6000\nLAG_GAIN GAIN=0.77\nG1 X10\nG1 X60\n");
    assert!(
        last_job(&c).contains("\"state\":\"failed\""),
        "{}",
        last_job(&c)
    );
    let off = || {
        r.clock.sleep(Duration::from_secs(5));
        assert_eq!(on_x(&c).unwrap().muted.as_deref(), Some("violation"));
        assert_eq!(leading(&c), [""; 0]);
        let out = lines(&c);
        assert!(out[0].starts_with("stopped: stepper-x: "), "{out:?}");
        assert!(out[1..].iter().all(|l| l.ends_with(": off")), "{out:?}");
    };
    off();
    let said = "the lead is off on every motor: stepper-x: it broke its limits: ";
    assert_eq!(logged(&c, said), 1, "{:#?}", log(&c));
    run(&c, "LAG_GAIN GAIN=1").unwrap();
    c.call(Call::MachineHome(HomeParams {
        axes: vec!["x".into()],
    }))
    .unwrap();
    off();
    assert_eq!(logged(&c, said), 1);
    restart(&r, &c);
    off();
    run(&c, "LAG_ENABLE").unwrap();
    assert_eq!(on_x(&c).unwrap().muted, None);
    assert_eq!(leading(&c), ["stepper-x", "stepper-y"]);
    assert!(status(&c).contains(": on"), "{}", status(&c));
}

/// The printer config that the README starts loads with the plugin.
#[test]
fn the_example_config_loads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = PrinterConfig::load(
        source().join("sim-printer.kdl"),
        &LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            include_dirs: vec![root.join("configs/printers")],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(cfg.plugins[0].name, NAME);
}
