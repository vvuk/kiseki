// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Resonance slice 1b on the simulated Ender 3 and Trident (virtual time):
//! the shipped `RINGING_TOWER`, `SHAPER_TOWER` and `RINGING_RESULT` (the
//! same block in both printer configs) as jobs. The tower
//! fits the travel and the limits at every planned move, every band runs
//! at exactly its speed, a band the planner cuts aborts, `RINGING_RESULT`
//! gives the band's speed from the band number alone, and a cancelled,
//! faulted or aborted tower leaves the shapers and heaters as any job does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{Job, JobOptions, JobReport, JobState, JobStatus};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{CapturedMove, Machine, MachineOptions, QueueOptions, Shapers, State};
use kiseki_sim::ChannelFault;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

const ENDER: &str = "ender3-skr-mini-eddy.kdl";
const TRIDENT: &str = "trident-manta-ebb36.kdl";

fn load(name: &str) -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers").join(name),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{name}: {e}")),
    )
}

fn up(cfg: &PrinterConfig, seed: u64) -> (Machine, SimPrinter) {
    let trident = cfg.devices.iter().any(|d| d.name == "tool");
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([100.0, 100.0, 10.0]),
            can_bus: trident,
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// Homed, nothing captured yet.
fn home(m: &Machine) -> Interpreter {
    let mut it = Interpreter::default();
    it.run_line(m, "G28", 1).unwrap();
    m.wait_idle().unwrap();
    m.take_captured_moves();
    it
}

fn job(line: &str) -> Job {
    Job::macro_call(
        line.to_string(),
        JobOptions {
            status_interval: Duration::from_millis(200),
            ..JobOptions::default()
        },
    )
}

fn shaper(kind: ShaperKind, frequency: f64, damping: f64) -> ShaperConfig {
    ShaperConfig {
        kind,
        frequency,
        damping,
    }
}

/// From the console: X `zvd` 33 Hz, Y `zv` 50 Hz, the shapers a tower job
/// must give back.
fn console_shapers(m: &Machine, it: &mut Interpreter) -> Shapers {
    it.run_line(
        m,
        "SET_INPUT_SHAPER AXIS=X TYPE=zvd FREQUENCY=33 DAMPING=0.05",
        2,
    )
    .unwrap();
    it.run_line(m, "SET_INPUT_SHAPER AXIS=Y TYPE=zv FREQUENCY=50", 3)
        .unwrap();
    let s = m.shapers();
    assert_eq!(s.x, Some(shaper(ShaperKind::Zvd, 33.0, 0.05)));
    assert_eq!(s.y, Some(shaper(ShaperKind::Zv, 50.0, 0.1)));
    s
}

/// A console line's output, one entry per line.
fn lines(it: &mut Interpreter, m: &Machine, line: &str) -> Vec<String> {
    it.run_line(m, line, 1)
        .unwrap_or_else(|e| panic!("{line}: {e}"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn heaters_off(m: &Machine) {
    for h in m.temperatures() {
        assert_eq!(h.target, 0.0, "heater {} still on", h.name);
    }
}

/// A short tower for the tests: 4 layers of 0.25 mm per band (the
/// least: 2 notch layers and 2 to measure on), 3 bands, the side at its
/// least for 50 mm/s at 500 mm/s^2 (25 mm) plus 1, one brim loop, the
/// hotend at the lowest extrusion temperature and the bed left alone
/// (heating it is minutes of virtual time).
const SMALL: &str = "BANDS=3 BAND_HEIGHT=1 LAYER=0.25 SIZE=26 BRIM=1 BED=0 HOTEND=185";
/// [`SMALL`] without `BANDS`.
const SMALL_GEOMETRY: &str = "BAND_HEIGHT=1 LAYER=0.25 SIZE=26 BRIM=1 BED=0 HOTEND=185";

/// The numbers `ECHO`ed as `band i: ... V mm/s` by a tower, in order.
fn table(r: &JobReport) -> Vec<f64> {
    r.output
        .iter()
        .filter(|o| o.starts_with("band "))
        .map(|o| {
            let v = o.split(", ").nth(1).unwrap();
            v.strip_suffix(" mm/s").unwrap().parse().unwrap()
        })
        .collect()
}

/// Every planned move inside the axis travel and within the config's
/// kinematics velocity and acceleration (and its own limits); a
/// retraction (extruder only) within the extruder's extrude-only limits.
fn check_limits(cfg: &PrinterConfig, moves: &[CapturedMove]) {
    let k = &cfg.kinematics;
    let x = cfg.extruder.as_ref().unwrap();
    let mut from: Option<[f64; 4]> = None;
    for (i, mv) in moves.iter().enumerate() {
        for (a, axis) in cfg.axes.iter().enumerate().take(3) {
            assert!(
                mv.end[a] >= axis.min - 1e-9 && mv.end[a] <= axis.max + 1e-9,
                "move {i} ends outside the travel of axis {a}: {:?}",
                mv.end
            );
        }
        let only = from.is_some_and(|f| (0..3).all(|j| (mv.end[j] - f[j]).abs() < 1e-9));
        if only {
            assert!(mv.v_max <= x.max_only_velocity + 1e-9, "move {i}: {mv:?}");
            assert!(mv.accel <= x.max_only_accel + 1e-9, "move {i}: {mv:?}");
        } else {
            assert!(mv.v_max <= k.max_velocity + 1e-9, "move {i}: {mv:?}");
            assert!(mv.accel <= k.max_accel + 1e-9, "move {i}: {mv:?}");
        }
        assert!(mv.run_peak <= mv.v_max + 1e-6, "move {i}: {mv:?}");
        assert!(mv.run_accel <= mv.accel + 1e-6, "move {i}: {mv:?}");
        from = Some(mv.end);
    }
    assert!(!moves.is_empty());
}

/// The wall moves of the band layers (layer 2 and up, extruding, flat,
/// longer than 5 mm): each one's cruise limit and its peak are the band's
/// speed `speeds[band - 1]`. Returns how many walls were checked per band.
fn check_band_speeds(
    start: [f64; 4],
    moves: &[CapturedMove],
    layer: f64,
    band_layers: usize,
    speeds: &[f64],
) -> Vec<usize> {
    let mut walls = vec![0; speeds.len()];
    let mut from = start;
    for mv in moves {
        let (dx, dy, dz, de) = (
            mv.end[0] - from[0],
            mv.end[1] - from[1],
            mv.end[2] - from[2],
            mv.end[3] - from[3],
        );
        let len = (dx * dx + dy * dy).sqrt();
        let n = (mv.end[2] / layer).round() as usize; // 1-based layer
        if dz.abs() < 1e-9 && de > 0.0 && len > 5.0 && n >= 2 {
            let band = (n - 2) / band_layers;
            let v = speeds[band];
            assert!(
                (mv.v_max - v).abs() < 1e-6,
                "layer {n} band {}: cruise {} not {v}",
                band + 1,
                mv.v_max
            );
            assert!(
                (mv.run_peak - v).abs() < 1e-6,
                "layer {n} band {}: peak {} not {v}",
                band + 1,
                mv.run_peak
            );
            walls[band] += 1;
        }
        from = mv.end;
    }
    walls
}

/// The `RINGING_RESULT` command line a tower echoes for its own values
/// (at its start; the same line ends its last line), placeholders in
/// `<>` for the axis, the band, the ripples and their length.
fn echoed_line(r: &JobReport) -> String {
    let at_start = r
        .output
        .iter()
        .find_map(|o| o.strip_prefix("to measure it, with these values: "))
        .unwrap_or_else(|| panic!("{:?}", r.output))
        .to_string();
    assert!(
        r.output.last().unwrap().ends_with(&at_start),
        "{:?}",
        r.output
    );
    at_start
}

/// An echoed line with its placeholders filled in.
fn fill(line: &str, axis: &str, band: usize, n: usize, d: &str) -> String {
    line.replace("<X or Y>", axis)
        .replace("<band>", &band.to_string())
        .replace("<ripples>", &n.to_string())
        .replace("<mm>", d)
}

/// The speed `RINGING_RESULT` assumes for a band (from its echo), given
/// the line the tower echoed.
fn result_speed(m: &Machine, it: &mut Interpreter, echoed: &str, band: usize) -> f64 {
    let out = lines(it, m, &fill(echoed, "Y", band, 10, "10"));
    let l = out.iter().find(|o| o.starts_with("Y, measured")).unwrap();
    let v = l
        .split(" ran at ")
        .nth(1)
        .unwrap()
        .split(" mm/s")
        .next()
        .unwrap();
    v.parse().unwrap()
}

/// Ringing tower on one printer: done, the tower's table, every planned
/// move within travel and limits, every band at its speed, and
/// `RINGING_RESULT` assumes the same speeds.
fn ringing_tower(name: &str, args: &str, echo_tail: &str, speeds: &[f64]) -> JobReport {
    let cfg = load(name);
    let (m, sim) = up(&cfg, 3);
    let mut it = home(&m);
    let before = m.shapers();
    let start = m.queued_pose().unwrap();
    let start = [start[0], start[1], start[2], 0.0];
    // Shaping is off while the tower prints.
    let mut shaped = Vec::new();
    let r = job(&format!("RINGING_TOWER {SMALL} {args}")).run(&m, |s: &JobStatus| {
        if s.fraction().is_some_and(|f| f > 0.0 && f < 1.0)
            && m.shapers() != (Shapers { x: None, y: None })
        {
            shaped.push(m.shapers());
        }
    });
    assert!(shaped.is_empty(), "{shaped:?}");
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let moves = m.take_captured_moves();
    check_limits(&cfg, &moves);
    check_on_the_bed(&cfg, &moves, name);
    // The table the tower echoes is the speeds asked.
    assert_eq!(table(&r), speeds, "{:?}", r.output);
    // Every wall of the band layers ran at its band's speed: 4 layers a
    // band, 4 walls a layer, the 2 notch layers' first pieces (shorter
    // than 5 mm) left out: 16 walls a band.
    let walls = check_band_speeds(start, &moves, 0.25, 4, speeds);
    assert!(walls.iter().all(|w| *w == 16), "{walls:?}");
    let a = if name == ENDER { 500.0 } else { 3000.0 };
    assert!(check_constant_speed_window(start, &moves, a, 26.0, 0.25, 4, 2) >= 3 * 2 * 4);
    // The line the tower echoes names the layout, and RINGING_RESULT run
    // from it assumes those speeds.
    let echoed = echoed_line(&r);
    assert_eq!(
        echoed,
        format!("RINGING_RESULT AXIS=<X or Y> BAND=<band> N=<ripples> D=<mm> {echo_tail}")
    );
    for (i, v) in speeds.iter().enumerate() {
        assert_eq!(result_speed(&m, &mut it, &echoed, i + 1), *v);
    }
    // A known spacing on the top band: 10 ripples over 12.5 mm is
    // `speed * 0.8` Hz, whatever the printer's layout.
    let top = speeds.len();
    let out = lines(&mut it, &m, &fill(&echoed, "Y", top, 10, "12.5"));
    let want = format!(": {} Hz", speeds[top - 1] * 10.0 / 12.5);
    assert!(out[0].ends_with(&want), "{want}: {out:?}");
    // The job gave back the shapers in force before it.
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    assert_eq!(m.state(), State::Ready);
    down(m, sim);
    r
}

#[test]
fn ringing_tower_on_the_ender() {
    let r = ringing_tower(ENDER, "", "V_MIN=30 V_MAX=50 BANDS=3", &[30.0, 40.0, 50.0]);
    // 500 mm/s^2: the warning that the tower barely rings, with what to
    // raise.
    let w = r
        .output
        .iter()
        .find(|o| o.starts_with("warning: the tower runs at 500 mm/s^2"))
        .unwrap();
    assert!(w.contains("max-accel") && w.contains("your choice"), "{w}");
    // The notch of the top band at V^2 / 2A = 2.5 mm.
    assert!(
        r.output
            .iter()
            .any(|o| o.starts_with("band 3: Z 2.5 to 3.25 mm, 50 mm/s, notch 2.5 mm")),
        "{:?}",
        r.output
    );
    // Where to measure: Y on the back wall.
    assert!(
        r.output
            .last()
            .unwrap()
            .contains("Measure Y on the back wall"),
        "{:?}",
        r.output
    );
}

#[test]
fn ringing_tower_on_the_trident() {
    let r = ringing_tower(
        TRIDENT,
        "V_MIN=60 V_MAX=120",
        "V_MIN=60 V_MAX=120 BANDS=3",
        &[60.0, 90.0, 120.0],
    );
    // 3000 mm/s^2: no warning.
    assert!(
        !r.output.iter().any(|o| o.starts_with("warning")),
        "{:?}",
        r.output
    );
    assert!(
        r.output
            .iter()
            .any(|o| o.starts_with("band 3: Z 2.5 to 3.25 mm, 120 mm/s, notch 2.4 mm")),
        "{:?}",
        r.output
    );
}

/// The tower with every default on the Ender (side 40, 5 bands of 5 mm,
/// 30 to 50 mm/s, brim 5): accepted, its table, and the moves up to the
/// third layer within the limits (the whole run is about 25 minutes of
/// virtual time, so it is cancelled there).
#[test]
fn default_tower_starts_on_the_ender() {
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 4);
    let _it = home(&m);
    let j = job("RINGING_TOWER BED=0 HOTEND=185");
    let h = j.handle();
    let r = j.run(&m, |s: &JobStatus| {
        if s.fraction().is_some_and(|f| f > 0.0) {
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(table(&r), [30.0, 35.0, 40.0, 45.0, 50.0]);
    check_limits(&cfg, &m.take_captured_moves());
    down(m, sim);
}

/// Defaults on the Trident (side 40, 5 bands of 5 mm, up to 50 mm/s):
/// the table and the first layer's moves within limits.
#[test]
fn default_tower_starts_on_the_trident() {
    let cfg = load(TRIDENT);
    let (m, sim) = up(&cfg, 4);
    let _it = home(&m);
    let j = job("RINGING_TOWER BED=0 HOTEND=185");
    let h = j.handle();
    let r = j.run(&m, |s: &JobStatus| {
        if s.fraction().is_some_and(|f| f > 0.0) {
            h.cancel();
        }
    });
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(table(&r), [30.0, 35.0, 40.0, 45.0, 50.0]);
    assert!(
        r.output
            .iter()
            .any(|o| o.starts_with("band 5: Z 20.4 to 25.2 mm, 50 mm/s")),
        "{:?}",
        r.output
    );
    check_limits(&cfg, &m.take_captured_moves());
    down(m, sim);
}

/// X limited to 45 mm/s on the Ender: band 1 (40 mm/s) prints, band 2
/// (50) is cut on its first X wall and the job aborts with the message;
/// heaters off and the shapers back, as for any failed job.
#[test]
fn a_band_the_planner_cuts_aborts() {
    let mut cfg = load(ENDER);
    cfg.axes[0].max_velocity = 45.0;
    let (m, sim) = up(&cfg, 5);
    let mut it = home(&m);
    let before = console_shapers(&m, &mut it);
    let r = job(&format!(
        "RINGING_TOWER {SMALL_GEOMETRY} BANDS=2 V_MIN=40 V_MAX=50"
    ))
    .run(&m, |_| {});
    let JobState::Failed(why) = &r.status.state else {
        panic!("{:?} {:?}", r.status.state, r.output)
    };
    assert!(
        why.contains("band 2: the planner gives this wall 45 mm/s, not 50 mm/s"),
        "{why}"
    );
    let moves = m.take_captured_moves();
    // Band 1 printed whole (4 layers up to Z 1.25), nothing of band 2's
    // second wall.
    let top = moves.iter().map(|mv| mv.end[2]).fold(0.0, f64::max);
    assert!((top - 1.5).abs() < 1e-6 || top > 1.5, "top {top}");
    assert!(
        moves
            .iter()
            .filter(|mv| (mv.end[2] - 1.5).abs() < 1e-6 && mv.v_max > 44.0)
            .count()
            <= 3,
        "band 2 stopped on its first wall"
    );
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    down(m, sim);
}

/// A speed factor typed on the console mid-tower (`M220` is allowed
/// during a job) aborts the tower at the next wall.
#[test]
fn a_speed_factor_aborts_the_tower() {
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 6);
    let mut it = home(&m);
    let before = console_shapers(&m, &mut it);
    let j = job(&format!("RINGING_TOWER {SMALL}"));
    let h = j.handle();
    let mut sent = false;
    let r = j.run(&m, |s: &JobStatus| {
        if !sent && s.fraction().is_some_and(|f| f > 0.4) {
            sent = true;
            h.inject("M220 S50", Box::new(|r| assert!(r.is_ok(), "{r:?}")));
        }
    });
    assert!(sent);
    let JobState::Failed(why) = &r.status.state else {
        panic!("{:?} {:?}", r.status.state, r.output)
    };
    assert!(
        why.contains("mm/s, so the band would not run at its speed") && why.contains("M220 S100"),
        "{why}"
    );
    // Half the band's speed, in whichever band the factor arrived.
    assert!(
        [30.0, 40.0, 50.0]
            .iter()
            .any(|v| why.contains(&format!("gives this wall {} mm/s, not {v} mm/s", v / 2.0))),
        "{why}"
    );
    // Band 1 ran at 30 mm/s until then.
    let moves = m.take_captured_moves();
    assert!(
        moves
            .iter()
            .any(|mv| (mv.end[2] - 0.5).abs() < 1e-6 && (mv.v_max - 30.0).abs() < 1e-6)
    );
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    down(m, sim);
}

/// Refused before anything moves or heats: outside a job, unhomed, a
/// side too small for V_MAX at the acceleration in force, a tower that
/// does not fit the travel, a speed above the limit in force, too few
/// layers per band, a band layout that is not whole.
#[test]
fn ringing_tower_refusals() {
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 7);
    let mut it = Interpreter::default();
    let refused = |m: &Machine, line: &str, want: &str| {
        let r = job(line).run(m, |_| {});
        let JobState::Failed(why) = &r.status.state else {
            panic!("{line}: {:?}", r.status.state)
        };
        assert!(why.contains(want), "{line}: {why}");
        assert!(m.take_captured_moves().is_empty(), "{line} moved");
        heaters_off(m);
    };
    refused(&m, "RINGING_TOWER", "home all axes first");
    it.run_line(&m, "G28", 1).unwrap();
    m.wait_idle().unwrap();
    m.take_captured_moves();
    // From the console (no job): refused, nothing moves.
    let e = it.run_line(&m, "RINGING_TOWER", 2).unwrap_err().to_string();
    assert!(e.contains("runs only as a print job"), "{e}");
    let e = it
        .run_line(&m, "SHAPER_TOWER FREQ_X=40 FREQ_Y=40", 3)
        .unwrap_err()
        .to_string();
    assert!(e.contains("runs only as a print job"), "{e}");
    assert!(m.take_captured_moves().is_empty());
    refused(
        &m,
        "RINGING_TOWER SIZE=24",
        "SIZE 24 mm is too small for V_MAX 50 mm/s at 500 mm/s^2: the side must be at least V_MAX^2/A + 20 = 25 mm",
    );
    refused(&m, "RINGING_TOWER X=25", "does not fit the bed");
    refused(&m, "RINGING_TOWER Y=210", "does not fit the bed");
    refused(
        &m,
        "RINGING_TOWER V_MAX=60",
        "V_MAX 60 mm/s is above the velocity limit in force, 50 mm/s",
    );
    refused(
        &m,
        "RINGING_TOWER V_MIN=50",
        "V_MIN 50 must be below V_MAX 50",
    );
    refused(
        &m,
        "RINGING_TOWER BAND_HEIGHT=1 LAYER=0.3",
        "at least 4 layers",
    );
    refused(&m, "RINGING_TOWER BANDS=2.5", "whole numbers");
    refused(
        &m,
        "SHAPER_TOWER FREQ_X=6 FREQ_Y=40",
        "a shaper takes 5 to 500 Hz",
    );
    refused(
        &m,
        "SHAPER_TOWER FREQ_X=40 FREQ_Y=40 TYPE=ei",
        "TYPE is zv, mzv or zvd",
    );
    down(m, sim);
}

/// `RINGING_RESULT`: the frequency is the band's speed times the ripples
/// over their length; the config line and the try-it line; refusals.
#[test]
fn ringing_result_lines_and_refusals() {
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 8);
    let mut it = Interpreter::default();
    // Band 5 of the default tower: 50 mm/s; 10 ripples over 12.5 mm: 40 Hz.
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=Y BAND=5 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
    );
    assert_eq!(
        out,
        [
            "Y, measured on a wall parallel to X: band 5 ran at 50 mm/s, 10 ripples over 12.5 mm, spacing 1.25 mm: 40 Hz",
            "config, inside axis \"y\" { }: input-shaper \"mzv\" frequency=40 damping=0.1",
            "to try it without editing the config: SET_INPUT_SHAPER AXIS=Y TYPE=mzv FREQUENCY=40 DAMPING=0.1",
        ]
    );
    // Band 2 of the default tower: 35 mm/s; 7 over 6.1 mm: 40.16 -> 40.2.
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=x BAND=2 N=7 D=6.1 TYPE=zv DAMPING=0.05 V_MIN=30 V_MAX=50 BANDS=5",
    );
    assert_eq!(
        out[0],
        "X, measured on a wall parallel to Y: band 2 ran at 35 mm/s, 7 ripples over 6.1 mm, spacing 0.871 mm: 40.2 Hz"
    );
    assert_eq!(
        out[1],
        "config, inside axis \"x\" { }: input-shaper \"zv\" frequency=40.2 damping=0.05"
    );
    // A band layout that does not divide evenly: rounded to 0.01 mm/s,
    // the same as the tower's table.
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=Y BAND=2 N=10 D=10 V_MIN=30 V_MAX=50 BANDS=4",
    );
    assert!(out[0].contains("band 2 ran at 36.67 mm/s"), "{out:?}");
    // The try-it line runs and sets the shaper.
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=Y BAND=5 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
    );
    let try_it = out[2].split(": ").nth(1).unwrap();
    it.run_line(&m, try_it, 5).unwrap();
    assert_eq!(m.shapers().y, Some(shaper(ShaperKind::Mzv, 40.0, 0.1)));
    // An unusual frequency: a note, still a result.
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=Y BAND=1 N=1 D=3 V_MIN=30 V_MAX=50 BANDS=5",
    );
    assert!(out[1].starts_with("note: 10 Hz is unusual"), "{out:?}");
    // Refusals: a band that does not exist, not whole; N not whole; D
    // zero or negative (the parameter's range); absurd (outside 5 to
    // 500 Hz); a bad axis or type; no band given.
    for (line, want) in [
        (
            "RINGING_RESULT AXIS=Y BAND=6 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
            "band 6 does not exist: the tower has bands 1 to 5",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=4 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=3",
            "band 4 does not exist: the tower has bands 1 to 3",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=0 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
            "BAND",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=1.5 N=10 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
            "band 1.5 does not exist",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=2 N=2.5 D=12.5 V_MIN=30 V_MAX=50 BANDS=5",
            "not whole",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=2 N=10 D=0 V_MIN=30 V_MAX=50 BANDS=5",
            "D",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=2 N=10 D=-3 V_MIN=30 V_MAX=50 BANDS=5",
            "D",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=5 N=100 D=0.5 V_MIN=30 V_MAX=50 BANDS=5",
            "give 10000 Hz, outside the 5 to 500 Hz",
        ),
        (
            "RINGING_RESULT AXIS=Y BAND=1 N=1 D=100 V_MIN=30 V_MAX=50 BANDS=5",
            "give 0.3 Hz, outside the 5 to 500 Hz",
        ),
        (
            "RINGING_RESULT AXIS=Z BAND=1 N=10 D=10 V_MIN=30 V_MAX=50 BANDS=5",
            "AXIS is X or Y, not Z",
        ),
        (
            "RINGING_RESULT AXIS=X BAND=1 N=10 D=10 TYPE=ei V_MIN=30 V_MAX=50 BANDS=5",
            "TYPE is zv, mzv or zvd",
        ),
        (
            "RINGING_RESULT AXIS=X N=10 D=10 V_MIN=30 V_MAX=50 BANDS=5",
            "BAND",
        ),
    ] {
        let e = it.run_line(&m, line, 9).unwrap_err().to_string();
        assert!(e.contains(want), "{line}: {e}");
    }
    down(m, sim);
}

/// `RINGING_RESULT` has no defaults for the tower's layout: a line without
/// `V_MIN`, `V_MAX` or `BANDS` is refused, naming what is missing, on both
/// printers (a Trident tower at 60 to 120 mm/s read with the Ender's
/// 30 to 50 would give a frequency 2.25 times too low).
#[test]
fn ringing_result_needs_the_towers_layout() {
    for name in [ENDER, TRIDENT] {
        let cfg = load(name);
        let (m, sim) = up(&cfg, 14);
        let mut it = Interpreter::default();
        let full = [("V_MIN", "60"), ("V_MAX", "120"), ("BANDS", "5")];
        for missing in 0..3 {
            let rest: Vec<String> = full
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != missing)
                .map(|(_, (k, v))| format!("{k}={v}"))
                .collect();
            let line = format!(
                "RINGING_RESULT AXIS=Y BAND=3 N=10 D=12.5 {}",
                rest.join(" ")
            );
            let e = it.run_line(&m, &line, 1).unwrap_err().to_string();
            assert!(e.contains(full[missing].0), "{line}: {e}");
        }
        let e = it
            .run_line(&m, "RINGING_RESULT AXIS=Y BAND=3 N=10 D=12.5", 2)
            .unwrap_err()
            .to_string();
        assert!(e.contains("V_MIN"), "{e}");
        // With all three it is the tower's 90 mm/s for band 3: 72 Hz.
        let out = lines(
            &mut it,
            &m,
            "RINGING_RESULT AXIS=Y BAND=3 N=10 D=12.5 V_MIN=60 V_MAX=120 BANDS=5",
        );
        assert!(
            out[0].ends_with(
                "band 3 ran at 90 mm/s, 10 ripples over 12.5 mm, spacing 1.25 mm: 72 Hz"
            ),
            "{out:?}"
        );
        down(m, sim);
    }
}

/// The config line `RINGING_RESULT` gives, pasted inside `axis "y"` of
/// both printers' configs, loads and gives that shaper.
#[test]
fn ringing_result_line_loads_in_both_configs() {
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 9);
    let mut it = Interpreter::default();
    let out = lines(
        &mut it,
        &m,
        "RINGING_RESULT AXIS=Y BAND=2 N=7 D=6.1 TYPE=zvd DAMPING=0.07 V_MIN=30 V_MAX=50 BANDS=5",
    );
    let line = out[1].split("}: ").nth(1).unwrap().to_string();
    assert_eq!(line, "input-shaper \"zvd\" frequency=40.2 damping=0.07");
    down(m, sim);
    for name in [ENDER, TRIDENT] {
        let text = std::fs::read_to_string(root().join("configs/printers").join(name)).unwrap();
        let at = text.find("axis \"y\" {").unwrap() + "axis \"y\" {".len();
        let text = format!("{}\n    {line}\n{}", &text[..at], &text[at..]);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("resonance-line-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
        let c = PrinterConfig::load(
            dir.join(name),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            c.axes[1].input_shaper,
            Some(shaper(ShaperKind::Zvd, 40.2, 0.07))
        );
    }
}

/// The shaper tower on one printer: done, the band table, each band's
/// shapers in force while it prints, the walls at SPEED, within the
/// limits; the shapers of before back at the end.
fn shaper_tower(name: &str, args: &str, speed: f64, x: [f64; 3], y: [f64; 3]) {
    let cfg = load(name);
    let (m, sim) = up(&cfg, 10);
    let mut it = home(&m);
    let before = console_shapers(&m, &mut it);
    let start = m.queued_pose().unwrap();
    let start = [start[0], start[1], start[2], 0.0];
    let mut seen: Vec<(f64, Shapers)> = Vec::new();
    let r = job(&format!("SHAPER_TOWER {SMALL} {args}")).run(&m, |s: &JobStatus| {
        if s.fraction().is_some_and(|f| f > 0.0 && f < 1.0) {
            seen.push((s.z.unwrap_or(0.0), m.shapers()));
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    for i in 0..3 {
        let want = format!(
            "band {}: Z {} to {} mm, X {} Hz, Y {} Hz",
            i + 1,
            0.25 * (4 * i + 2) as f64,
            0.25 * (4 * i + 5) as f64,
            x[i],
            y[i]
        );
        assert!(r.output.contains(&want), "{want}: {:?}", r.output);
    }
    // Each band's shapers were in force while its layers printed (status
    // samples taken well inside a band).
    let mut bands_seen = [false; 3];
    for (z, s) in &seen {
        let n = (z / 0.25).round() as usize;
        if !(3..=13).contains(&n) {
            continue;
        }
        // Its second and third layer: the first may start under the
        // previous band's shapers (the change waits for the queue at the
        // band's start), and at the end of its last the next band's are
        // already set.
        let k = (n - 2) % 4;
        if k == 0 || k == 3 {
            continue;
        }
        let b = (n - 2) / 4;
        assert_eq!(s.x, Some(shaper(ShaperKind::Mzv, x[b], 0.1)), "z {z}");
        assert_eq!(s.y, Some(shaper(ShaperKind::Mzv, y[b], 0.1)), "z {z}");
        bands_seen[b] = true;
    }
    assert_eq!(bands_seen, [true; 3], "{seen:?}");
    let moves = m.take_captured_moves();
    check_limits(&cfg, &moves);
    let walls = check_band_speeds(start, &moves, 0.25, 4, &[speed; 3]);
    assert!(walls.iter().all(|w| *w == 16), "{walls:?}");
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    down(m, sim);
}

#[test]
fn shaper_tower_on_the_ender() {
    shaper_tower(
        ENDER,
        "FREQ_X=40 FREQ_Y=35",
        50.0,
        [28.0, 40.0, 52.0],
        [24.5, 35.0, 45.5],
    );
}

#[test]
fn shaper_tower_on_the_trident() {
    shaper_tower(
        TRIDENT,
        "FREQ_X=60 FREQ_Y=45 SPEED=100",
        100.0,
        [42.0, 60.0, 78.0],
        [31.5, 45.0, 58.5],
    );
}

/// Cancelled in its second band: `SHAPER_TOWER` set shapers of its own,
/// `RINGING_TOWER` turned shaping off; both give back the console's, and
/// the heaters are off.
#[test]
fn cancelled_towers_give_back_the_shapers() {
    for (line, changed) in [
        (
            "SHAPER_TOWER FREQ_X=40 FREQ_Y=35",
            Shapers {
                x: Some(shaper(ShaperKind::Mzv, 40.0, 0.1)),
                y: Some(shaper(ShaperKind::Mzv, 35.0, 0.1)),
            },
        ),
        ("RINGING_TOWER", Shapers { x: None, y: None }),
    ] {
        let cfg = load(ENDER);
        let (m, sim) = up(&cfg, 11);
        let mut it = home(&m);
        let before = console_shapers(&m, &mut it);
        let j = job(&format!("{line} {SMALL}"));
        let h = j.handle();
        let mut asked = false;
        let r = j.run(&m, |s: &JobStatus| {
            if !asked && s.fraction().is_some_and(|f| f > 0.4) && m.shapers() == changed {
                asked = true;
                h.cancel();
            }
        });
        assert!(asked, "{line}");
        assert_eq!(
            r.status.state,
            JobState::Cancelled,
            "{line}: {:?}",
            r.output
        );
        assert_eq!(m.state(), State::Ready);
        assert_eq!(m.shapers(), before, "{line}");
        heaters_off(&m);
        down(m, sim);
    }
}

/// Paused mid-tower, then cancelled while paused; and a thermistor fault
/// mid-tower: the shapers of before are back and the heaters off.
#[test]
fn paused_and_faulted_towers_give_back_the_shapers() {
    // Paused, then cancelled.
    let cfg = load(ENDER);
    let (m, sim) = up(&cfg, 12);
    let mut it = home(&m);
    let before = console_shapers(&m, &mut it);
    let j = job(&format!("SHAPER_TOWER FREQ_X=40 FREQ_Y=35 {SMALL}"));
    let h = j.handle();
    let (mut paused, mut cancelled) = (false, false);
    let r = j.run(&m, |s: &JobStatus| {
        if !paused && s.fraction().is_some_and(|f| f > 0.6) {
            paused = true;
            h.pause();
        } else if paused && !cancelled && s.state == JobState::Paused {
            cancelled = true;
            assert_ne!(m.shapers(), before, "the tower's shapers while paused");
            h.cancel();
        }
    });
    assert!(cancelled);
    assert_eq!(r.status.state, JobState::Cancelled, "{:?}", r.output);
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    down(m, sim);

    // A thermistor short mid-tower: the machine faults, the job fails.
    let (m, sim) = up(&cfg, 13);
    let mut it = home(&m);
    let before = console_shapers(&m, &mut it);
    let hc = cfg.heaters.iter().find(|h| h.name == "hotend").unwrap();
    let th = sim.device(hc.output.device).thermal();
    let mut shorted = false;
    let r = job(&format!("RINGING_TOWER {SMALL}")).run(&m, |s: &JobStatus| {
        if !shorted && s.fraction().is_some_and(|f| f > 0.4) {
            shorted = true;
            th.lock().unwrap().channel_fault[usize::from(hc.sensor.index)] =
                Some(ChannelFault::Short);
        }
    });
    assert!(shorted);
    assert!(
        matches!(r.status.state, JobState::Failed(_)),
        "{:?}",
        r.status.state
    );
    assert!(matches!(m.state(), State::Faulted(_)), "{}", m.state());
    assert_eq!(m.shapers(), before);
    heaters_off(&m);
    down(m, sim);
}

/// The tower block, from its BEGIN to its END line, of a printer config.
fn tower_block(name: &str) -> String {
    let text = std::fs::read_to_string(root().join("configs/printers").join(name)).unwrap();
    let a = text.find("// ---- BEGIN resonance towers").unwrap();
    let b = text.find("// ---- END resonance towers ----").unwrap();
    text[a..b].to_string()
}

/// The two printers carry the same macros: the block is the same text in
/// both configs, and both load the same five macros from it.
#[test]
fn both_printers_carry_the_same_tower_block() {
    assert_eq!(tower_block(ENDER), tower_block(TRIDENT));
    for name in [ENDER, TRIDENT] {
        let c = load(name);
        for mac in [
            "RINGING_TOWER",
            "RINGING_RESULT",
            "SHAPER_TOWER",
            "RESONANCE_TOWER_BASE",
            "RESONANCE_TOWER_LAYER",
            "RESONANCE_TOWER_END",
        ] {
            assert!(c.macros.get(mac).is_some(), "{name}: {mac}");
        }
    }
}

/// The band speed formula is the same text in RINGING_TOWER (both of its
/// uses) and RINGING_RESULT, the band index aside; with the outputs
/// compared in the tower tests, the tower and the result cannot assume
/// different speeds for a band.
#[test]
fn the_band_speed_formula_is_written_once_in_meaning() {
    let block = tower_block(ENDER);
    let formulas: Vec<String> = block
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("LET v={round(V_MIN"))
        .map(|l| l.replace("(BAND - 1)", "(i - 1)"))
        .collect();
    assert_eq!(formulas.len(), 3, "{formulas:?}");
    assert!(formulas.iter().all(|f| *f == formulas[0]), "{formulas:?}");
    assert_eq!(
        formulas[0],
        "LET v={round(V_MIN + (V_MAX - V_MIN) * (i - 1) / (BANDS - 1), 2)}"
    );
    // The ranges of the layout are the same in both macros, and the
    // result has no default for any of them (the tower's defaults must not
    // be assumed by a result that was typed without them).
    let c = load(ENDER);
    let tower = c.macros.get("RINGING_TOWER").unwrap();
    let result = c.macros.get("RINGING_RESULT").unwrap();
    for p in ["V_MIN", "V_MAX", "BANDS"] {
        let t = tower.params.iter().find(|x| x.name == p).unwrap();
        let r = result.params.iter().find(|x| x.name == p).unwrap();
        assert!(t.default_text.is_some(), "{p}");
        assert!(r.default_text.is_none() && r.required(), "{p}");
        assert_eq!(
            format!("{:?}{:?}", t.min, t.max),
            format!("{:?}{:?}", r.min, r.max),
            "{p}"
        );
    }
}

/// Every planned move that moves X or Y ends on the bed with 5 mm to
/// spare: the bed is 0 to the axis maximum, and in front of 0 (the
/// Trident's travel reaches Y -65 over the tool docks) is not bed.
fn check_on_the_bed(cfg: &PrinterConfig, moves: &[CapturedMove], what: &str) {
    let mut from: Option<[f64; 4]> = None;
    let mut checked = 0;
    for (i, mv) in moves.iter().enumerate() {
        let moved_xy = from.is_none_or(|f| (0..2).any(|j| (mv.end[j] - f[j]).abs() > 1e-9));
        if moved_xy {
            checked += 1;
            for a in 0..2 {
                assert!(
                    mv.end[a] >= 5.0 - 1e-9 && mv.end[a] <= cfg.axes[a].max - 5.0 + 1e-9,
                    "{what}: move {i} ends off the bed (axis {a}): {:?}",
                    mv.end
                );
            }
        }
        from = Some(mv.end);
    }
    assert!(checked > 20, "{what}: {checked} moves");
}

/// A tower one step beyond the extreme accepted positions (`SMALL`
/// geometry: side 26, one brim loop, so the footprint is 13.45 mm either
/// side of the centre, the prime line 5 mm in front of it and 5 mm of
/// margin) is refused with what to change, before anything moves, on both
/// printers and both towers; among them the Trident's `Y=-20`, which is
/// inside its travel (Y -65 to 300, the tool docks in front of the bed)
/// but not on the bed.
#[test]
fn towers_off_the_bed_are_refused() {
    for name in [ENDER, TRIDENT] {
        let cfg = load(name);
        let (xmax, ymax) = (cfg.axes[0].max, cfg.axes[1].max);
        for (tower, args) in [
            ("RINGING_TOWER", ""),
            ("SHAPER_TOWER", "FREQ_X=40 FREQ_Y=35"),
        ] {
            let (m, sim) = up(&cfg, 16);
            let _it = home(&m);
            for (x, y, side) in [
                (18.4, 100.0, "X low"),
                (xmax - 18.4, 100.0, "X high"),
                (100.0, 23.4, "Y low"),
                (100.0, ymax - 18.4, "Y high"),
                (100.0, -20.0, "Y -20"),
                (100.0, -65.0, "Y -65"),
            ] {
                let r = job(&format!("{tower} {args} {SMALL} X={x} Y={y}")).run(&m, |_| {});
                let JobState::Failed(why) = &r.status.state else {
                    panic!("{name} {tower} {side}: {:?}", r.status.state)
                };
                assert!(
                    why.contains("does not fit the bed") && why.contains("X= and Y="),
                    "{name} {tower} {side}: {why}"
                );
                assert!(m.take_captured_moves().is_empty(), "{side} moved");
                heaters_off(&m);
            }
            down(m, sim);
        }
    }
}

/// A tower at the extreme accepted positions (the four corners, `SMALL`
/// geometry) prints with every move on the bed with 5 mm to spare, on both
/// printers and both towers. Slow list: 16 runs.
#[test]
fn towers_stay_on_the_bed() {
    for name in [ENDER, TRIDENT] {
        let cfg = load(name);
        let (xmax, ymax) = (cfg.axes[0].max, cfg.axes[1].max);
        // Lowest and highest centre: X 18.45 .. xmax - 18.45, Y 23.45 ..
        // ymax - 18.45 (rounded to 0.05 mm inwards).
        let corners = [
            (18.5, 23.5),
            (xmax - 18.5, 23.5),
            (18.5, ymax - 18.5),
            (xmax - 18.5, ymax - 18.5),
        ];
        for (tower, args) in [
            ("RINGING_TOWER", ""),
            ("SHAPER_TOWER", "FREQ_X=40 FREQ_Y=35"),
        ] {
            for (x, y) in corners {
                let (m, sim) = up(&cfg, 15);
                let _it = home(&m);
                let r = job(&format!("{tower} {args} {SMALL} X={x} Y={y}")).run(&m, |_| {});
                assert_eq!(
                    r.status.state,
                    JobState::Done,
                    "{name} {tower} X{x} Y{y}: {:?}",
                    r.output
                );
                check_on_the_bed(
                    &cfg,
                    &m.take_captured_moves(),
                    &format!("{name} {tower} X{x} Y{y}"),
                );
                down(m, sim);
            }
        }
    }
}

/// The wall speeds are constant over the whole counting window: on every
/// layer that has no notch, no stretch below the band's speed reaches
/// into `(V^2/2A, SIZE - V^2/2A)` of a wall (accelerating pieces, a slower
/// corner or a lower acceleration than asked would put the end of the
/// acceleration past the notch). Returns the pieces checked.
fn check_constant_speed_window(
    start: [f64; 4],
    moves: &[CapturedMove],
    a: f64,
    size: f64,
    layer: f64,
    band_layers: usize,
    notch_layers: usize,
) -> usize {
    let mut from = start;
    let mut dir = [0.0f64; 2];
    let mut wall_start = [start[0], start[1]];
    let mut checked = 0;
    for (i, mv) in moves.iter().enumerate() {
        let (dx, dy, dz, de) = (
            mv.end[0] - from[0],
            mv.end[1] - from[1],
            mv.end[2] - from[2],
            mv.end[3] - from[3],
        );
        let len = (dx * dx + dy * dy).sqrt();
        if dz.abs() < 1e-9 && len > 1e-9 {
            let d = [dx / len, dy / len];
            if (d[0] - dir[0]).abs() > 1e-6 || (d[1] - dir[1]).abs() > 1e-6 {
                dir = d;
                wall_start = [from[0], from[1]];
            }
            let n = (mv.end[2] / layer).round() as usize;
            if n >= 2 && de > 0.0 && (n - 2) % band_layers >= notch_layers {
                let v = mv.v_max;
                let dn = v * v / (2.0 * a);
                let off =
                    ((from[0] - wall_start[0]).powi(2) + (from[1] - wall_start[1]).powi(2)).sqrt();
                let exit = moves.get(i + 1).map_or(0.0, |x| x.run_entry);
                let da = (mv.run_peak.powi(2) - mv.run_entry.powi(2)) / (2.0 * mv.run_accel);
                let dd = (mv.run_peak.powi(2) - exit.powi(2)) / (2.0 * mv.run_accel);
                let mut slow = Vec::new();
                if mv.run_entry < mv.run_peak - 1e-9 {
                    slow.push((off, off + da));
                }
                if exit < mv.run_peak - 1e-9 {
                    slow.push((off + len - dd, off + len));
                }
                if (mv.run_peak - v).abs() > 1e-6 {
                    slow.push((off, off + len));
                }
                for (s, e) in slow {
                    let into = (e - dn).min(size - dn - s).min(e - s);
                    assert!(
                        into <= 0.01,
                        "move {i} (Z {}): a stretch at less than {v} mm/s from {s:.3} to {e:.3} mm reaches {into:.3} mm into the window ({dn:.3}, {:.3})",
                        mv.end[2],
                        size - dn
                    );
                }
                checked += 1;
            }
        } else {
            dir = [0.0, 0.0];
        }
        from = mv.end;
    }
    checked
}

/// The whole default tower (side 40, 5 bands of 5 mm, brim 5) to its top:
/// done, every wall at its band's speed over the whole counting window,
/// all five bands, everything on the bed, within the limits. About 12 to
/// 25 s of wall time in a debug build: on the slow list.
fn full_tower(name: &str, args: &str, a: f64, speeds: &[f64]) {
    let cfg = load(name);
    let (m, sim) = up(&cfg, 21);
    let _it = home(&m);
    let start = m.queued_pose().unwrap();
    let start = [start[0], start[1], start[2], 0.0];
    let r = job(&format!("RINGING_TOWER BED=0 HOTEND=185 {args}")).run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(table(&r), speeds);
    let moves = m.take_captured_moves();
    check_limits(&cfg, &moves);
    check_on_the_bed(&cfg, &moves, name);
    let top = moves.iter().map(|mv| mv.end[2]).fold(0.0, f64::max);
    assert!((top - 35.2).abs() < 1e-6, "top {top}");
    // 5 bands x 3 layers without a notch x 4 walls, in at least one piece.
    let pieces = check_constant_speed_window(start, &moves, a, 40.0, 0.2, 25, 2);
    assert!(pieces >= 5 * 3 * 4, "{pieces}");
    // And at the wall level: every band's walls at the band's speed.
    let walls = check_band_speeds(start, &moves, 0.2, 25, speeds);
    assert!(walls.iter().all(|w| *w >= 3 * 4), "{walls:?}");
    down(m, sim);
}

#[test]
fn full_tower_on_the_ender() {
    full_tower(ENDER, "", 500.0, &[30.0, 35.0, 40.0, 45.0, 50.0]);
}

#[test]
fn full_tower_on_the_trident() {
    full_tower(
        TRIDENT,
        "V_MIN=60 V_MAX=120",
        3000.0,
        &[60.0, 75.0, 90.0, 105.0, 120.0],
    );
}
