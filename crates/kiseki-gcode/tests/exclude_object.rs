// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Exclude object (`docs/exclude-object-proposal.md`) on the simulated
//! Ender 3 config, in virtual time. Each file runs twice in identical
//! worlds, once as printed and once with an object excluded, and after
//! every line outside a dropped stretch the two runs are compared: the
//! queued X/Y/Z, the G-code E and the retraction state are equal, and the
//! machine E differs by exactly the plastic the skipped lines would have
//! deposited (so every retract, unretract and wipe was replayed). The
//! committed moves of the excluded run never extrude inside the object's
//! outline after the moves both runs share, and every travel across it
//! runs above the height being printed.
//!
//! Files: reduced OrcaSlicer output (`configs/printers/orca-exclude-object*.gcode`:
//! by layer, with arcs, by object) and synthetic files (absolute and
//! relative E, relative X/Y/Z, firmware retraction, the retraction
//! brackets outside the markers).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig, RetractionConfig};
use kiseki_gcode::Interpreter;
use kiseki_gcode::job::{InjectError, Job, JobOptions, JobState, JobStatus};
use kiseki_gcode::objects::{NO_LABELS, ObjectCell};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineOptions, QueueOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(retraction: Option<RetractionConfig>) -> PrinterConfig {
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    cfg.extruder.as_mut().unwrap().retraction = retraction;
    cfg
}

/// Retract 1 mm, hop 0.4 mm.
fn firmware() -> Option<RetractionConfig> {
    Some(RetractionConfig {
        length: 1.0,
        speed: 30.0,
        unretract_speed: 20.0,
        unretract_extra_length: 0.0,
        z_hop: 0.4,
    })
}

/// Enabled, capturing committed moves, cold extrusion allowed (the
/// files' heater waits are left out to keep the runs short).
fn up(cfg: &PrinterConfig) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([100.0, 100.0, 10.0]),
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
    m.set_extrusion_guard(Arc::new(kiseki_machine::AllowExtrusion));
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// A shipped test file without its heater waits, dwells and motor release
/// (shorter runs).
fn orca(name: &str) -> String {
    std::fs::read_to_string(root().join("configs/printers").join(name))
        .unwrap()
        .lines()
        .filter(|l| {
            !(l.starts_with("M109")
                || l.starts_with("M190")
                || l.starts_with("M84")
                || l.starts_with("G4 "))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

const LEFT: &str = "left_cube.stl_id_0_copy_0";
const MIDDLE: &str = "middle.stl_id_1_copy_0";
const RIGHT: &str = "right.stl_id_2_copy_0";

/// What a run did, line by line.
struct Trace {
    /// Queued pose after each line (machine frame).
    pose: Vec<[f64; 4]>,
    /// G-code E after each line.
    e: Vec<f64>,
    /// A dropped stretch is open after the line.
    open: Vec<bool>,
    /// Retracted, hop after each line.
    retracted: Vec<(bool, f64)>,
    /// End poses of the committed moves, in order.
    moves: Vec<[f64; 4]>,
    /// Output lines.
    out: Vec<String>,
    /// A stretch was still open after the last line.
    open_at_eof: bool,
    /// Queued pose at the end, after the end of the file closed an open
    /// stretch (as the job runner does).
    end_pose: [f64; 4],
    /// The objects at the end.
    objects: Vec<kiseki_gcode::objects::ObjectView>,
    /// The interpreter at the end.
    it: Interpreter,
}

/// Run `text` line by line through an interpreter that has an object
/// table; before line index `k` of each `(k, name)`, exclude `name`.
fn trace(cfg: &PrinterConfig, text: &str, plan: &[(usize, &str)]) -> Trace {
    let (m, sim) = up(cfg);
    let cell = ObjectCell::default();
    let mut it = Interpreter {
        objects: Some(cell.clone()),
        in_job: true,
        ..Interpreter::default()
    };
    let mut t = Trace {
        pose: Vec::new(),
        e: Vec::new(),
        open: Vec::new(),
        retracted: Vec::new(),
        moves: Vec::new(),
        out: Vec::new(),
        open_at_eof: false,
        end_pose: [0.0; 4],
        objects: Vec::new(),
        it: Interpreter::default(),
    };
    for (i, l) in text.lines().enumerate() {
        for (k, n) in plan {
            if *k == i {
                cell.exclude(n).unwrap();
            }
        }
        match it.run_line(&m, l, i + 1) {
            Ok(Some(o)) => t.out.push(o),
            Ok(None) => {}
            Err(e) => panic!("line {}: {l}: {e}", i + 1),
        }
        t.pose.push(m.queued_pose().unwrap_or_default());
        t.e.push(it.e);
        t.open.push(it.stretch.is_some());
        t.retracted.push((it.retracted, it.hop));
    }
    t.open_at_eof = it.stretch.is_some();
    it.end_stretch(&m).unwrap();
    assert!(it.stretch.is_none());
    t.end_pose = m.queued_pose().unwrap_or_default();
    m.wait_idle().unwrap();
    t.moves = m.take_captured_moves().iter().map(|c| c.end).collect();
    t.objects = cell.views();
    t.it = it;
    down(m, sim);
    t
}

/// The excluded objects' boxes (outline bounds), inset by 0.3 mm.
fn boxes(t: &Trace) -> Vec<[f64; 4]> {
    t.objects
        .iter()
        .filter(|o| o.excluded)
        .map(|o| {
            let p = &o.info.polygon;
            assert!(!p.is_empty(), "{} has an outline", o.info.name);
            let f = |i: usize, max: bool| {
                p.iter()
                    .map(|q| q[i])
                    .fold(if max { f64::MIN } else { f64::MAX }, |a, b| {
                        if max { a.max(b) } else { a.min(b) }
                    })
            };
            [
                f(0, false) + 0.3,
                f(0, true) - 0.3,
                f(1, false) + 0.3,
                f(1, true) - 0.3,
            ]
        })
        .collect()
}

fn in_box(b: &[f64; 4], x: f64, y: f64) -> bool {
    x > b[0] && x < b[1] && y > b[2] && y < b[3]
}

/// Extruding moves (index) that pass inside one of `bx`.
fn extrusion_inside(moves: &[[f64; 4]], bx: &[[f64; 4]], from: usize) -> Vec<usize> {
    let mut v = Vec::new();
    for j in from.max(1)..moves.len() {
        let (a, b) = (moves[j - 1], moves[j]);
        if b[3] - a[3] <= 1e-9 || ((b[0] - a[0]).abs() < 1e-9 && (b[1] - a[1]).abs() < 1e-9) {
            continue;
        }
        if (0..=20).any(|k| {
            let s = f64::from(k) / 20.0;
            let (x, y) = (a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1]));
            bx.iter().any(|q| in_box(q, x, y))
        }) {
            v.push(j);
        }
    }
    v
}

/// From move `from` on: nothing extrudes inside an excluded box, and
/// every X/Y move across one runs above the height last printed.
fn check_geometry(moves: &[[f64; 4]], bx: &[[f64; 4]], from: usize) {
    let mut print_z = 0.0f64;
    for j in 1..moves.len() {
        let (a, b) = (moves[j - 1], moves[j]);
        let xy = (b[0] - a[0]).abs() > 1e-9 || (b[1] - a[1]).abs() > 1e-9;
        let extruding = b[3] - a[3] > 1e-9 && xy;
        let inside = xy
            && (0..=20).any(|k| {
                let s = f64::from(k) / 20.0;
                let (x, y) = (a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1]));
                bx.iter().any(|q| in_box(q, x, y))
            });
        if j >= from && inside {
            assert!(
                !extruding,
                "move {j} extrudes inside an excluded object: {a:?} -> {b:?}"
            );
            assert!(
                a[2].min(b[2]) > print_z + 0.05,
                "move {j} crosses an excluded object at Z {} (printing at {print_z}): {a:?} -> {b:?}",
                a[2].min(b[2])
            );
        }
        if extruding {
            print_z = b[2];
        }
    }
}

/// Whether a line is a G0-G3 that names X, Y or Z.
fn moves_xyz(l: &str) -> bool {
    let l = l.split(';').next().unwrap_or("").trim();
    let mut w = l.split_whitespace();
    let Some(c) = w.next() else { return false };
    matches!(c.to_ascii_uppercase().as_str(), "G0" | "G1" | "G2" | "G3")
        && w.any(|x| x.starts_with(['X', 'Y', 'Z', 'x', 'y', 'z']))
}

/// For each line: inside an object excluded by then (by the markers).
fn inside(text: &str, plan: &[(usize, &str)]) -> Vec<bool> {
    let mut cur: Option<String> = None;
    text.lines()
        .enumerate()
        .map(|(i, l)| {
            let t = l.trim();
            if let Some(r) = t.strip_prefix("EXCLUDE_OBJECT_START NAME=") {
                cur = Some(r.split_whitespace().next().unwrap_or("").to_string());
            } else if t.starts_with("EXCLUDE_OBJECT_END") {
                cur = None;
            }
            cur.as_deref()
                .is_some_and(|c| plan.iter().any(|(k, n)| *k <= i && *n == c))
        })
        .collect()
}

/// Run `text` plain and with `plan`; compare them (module docs). Returns
/// both traces.
fn compare(cfg: &PrinterConfig, text: &str, plan: &[(usize, &str)]) -> (Trace, Trace) {
    let r = trace(cfg, text, &[]);
    let x = trace(cfg, text, plan);
    let lines: Vec<&str> = text.lines().collect();
    let ins = inside(text, plan);
    let mut dep = 0.0;
    let mut compared_after = 0;
    for i in 0..lines.len() {
        let d = r.e[i] - if i > 0 { r.e[i - 1] } else { 0.0 };
        if ins[i] && d > 0.0 && moves_xyz(lines[i]) {
            dep += d;
        }
        // The G-code E is tracked on every line.
        assert!(
            (x.e[i] - r.e[i]).abs() < 1e-9,
            "line {}: E {} vs {}",
            i + 1,
            x.e[i],
            r.e[i]
        );
        if x.open[i] {
            continue;
        }
        for a in 0..3 {
            assert!(
                (x.pose[i][a] - r.pose[i][a]).abs() < 1e-6,
                "line {} `{}`: axis {a}: {:?} vs {:?}",
                i + 1,
                lines[i],
                x.pose[i],
                r.pose[i]
            );
        }
        assert!(
            (x.pose[i][3] - (r.pose[i][3] - dep)).abs() < 1e-6,
            "line {} `{}`: machine E {} vs {} - deposited {dep}",
            i + 1,
            lines[i],
            x.pose[i][3],
            r.pose[i][3]
        );
        assert_eq!(x.retracted[i].0, r.retracted[i].0, "line {}", i + 1);
        assert!(
            (x.retracted[i].1 - r.retracted[i].1).abs() < 1e-12,
            "line {}",
            i + 1
        );
        if dep > 0.0 {
            compared_after += 1;
        }
    }
    assert!(dep > 0.0, "something was skipped");
    assert!(compared_after > 0, "lines after a stretch were compared");
    // The end of the file, after the job runner's end-of-file step: the
    // same Z and filament as the plain run (an open stretch is closed
    // with its retraction and Z rise, review finding 1); X/Y the same
    // unless the toolhead waits beside a skipped object at the end.
    let (rp, xp) = (r.end_pose, x.end_pose);
    let axes = if x.open_at_eof { 2..3 } else { 0..3 };
    for a in axes {
        assert!(
            (xp[a] - rp[a]).abs() < 1e-6,
            "end: axis {a}: {xp:?} vs {rp:?} (stretch open at the end: {})",
            x.open_at_eof
        );
    }
    assert!(
        (xp[3] - (rp[3] - dep)).abs() < 1e-6,
        "end: machine E {} vs {} - deposited {dep}",
        xp[3],
        rp[3]
    );
    // Geometry: after the moves both runs share.
    let bx = boxes(&x);
    let shared = x
        .moves
        .iter()
        .zip(&r.moves)
        .take_while(|(a, b)| a == b)
        .count();
    check_geometry(&x.moves, &bx, shared);
    let ref_inside = extrusion_inside(&r.moves, &bx, 0).len();
    let ex_inside = extrusion_inside(&x.moves, &bx, 0).len();
    assert!(
        ref_inside > 0 && ex_inside < ref_inside,
        "{ex_inside} vs {ref_inside}"
    );
    (r, x)
}

/// The line index after the last `EXCLUDE_OBJECT_DEFINE`.
fn after_defines(text: &str) -> usize {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("EXCLUDE_OBJECT_DEFINE"))
        .map(|(i, _)| i + 1)
        .last()
        .unwrap()
}

/// The index of the `n`-th (0-based) line equal to `line`.
fn nth(text: &str, line: &str, n: usize) -> usize {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == line)
        .nth(n)
        .unwrap()
        .0
}

// ------------------------------------------------------------------ synthetic

#[derive(Clone, Copy, Default)]
struct Synth {
    /// M82 (else M83).
    abs_e: bool,
    /// G91 for the object moves (E relative too).
    rel_xyz: bool,
    /// G10/G11 instead of E moves.
    firmware: bool,
    /// The deretraction before START (else after it).
    unretract_outside: bool,
    /// The retraction after END (else before it). Both outside: the
    /// misplaced brackets of PrusaSlicer 2.7.2 (proposal S2).
    retract_outside: bool,
    /// A `G92 E0` and a fan change inside each object block.
    extras: bool,
    /// An E-only retraction in the end code, before its Z lift.
    end_retract: bool,
}

const OBJECTS: [(&str, f64, f64); 3] = [("a", 60.0, 60.0), ("b", 90.0, 60.0), ("c", 120.0, 60.0)];

struct Gen {
    s: Synth,
    out: String,
    pos: [f64; 3],
    e: f64,
}

impl Gen {
    fn line(&mut self, l: &str) {
        self.out.push_str(l);
        self.out.push('\n');
    }

    /// A G1 to absolute X/Y/Z (written absolute or relative) with an E
    /// delta.
    fn mv(&mut self, x: Option<f64>, y: Option<f64>, z: Option<f64>, de: Option<f64>, f: f64) {
        let mut l = String::from("G1");
        for (i, (v, n)) in [(x, 'X'), (y, 'Y'), (z, 'Z')].into_iter().enumerate() {
            if let Some(v) = v {
                let w = if self.s.rel_xyz { v - self.pos[i] } else { v };
                l += &format!(" {n}{w:.3}");
                self.pos[i] = v;
            }
        }
        if let Some(d) = de {
            if self.s.abs_e && !self.s.rel_xyz {
                self.e += d;
                l += &format!(" E{:.5}", self.e);
            } else {
                l += &format!(" E{d:.5}");
            }
        }
        l += &format!(" F{f}");
        self.line(&l);
    }

    fn retract(&mut self) {
        if self.s.firmware {
            self.line("G10");
        } else {
            let (x, y) = (self.pos[0] + 1.0, self.pos[1]);
            self.mv(Some(x), Some(y), None, Some(-0.3), 3000.0); // wipe
            self.mv(None, None, None, Some(-0.7), 2400.0);
        }
    }

    fn unretract(&mut self) {
        if self.s.firmware {
            self.line("G11");
        } else {
            self.mv(None, None, None, Some(1.0), 2400.0);
        }
    }
}

fn synth(s: Synth) -> String {
    let mut g = Gen {
        s,
        out: String::new(),
        pos: [0.0; 3],
        e: 0.0,
    };
    g.line("G28");
    g.line("G90");
    g.line(if s.abs_e { "M82" } else { "M83" });
    for (n, x, y) in OBJECTS {
        g.line(&format!(
            "EXCLUDE_OBJECT_DEFINE NAME={n} CENTER={},{} POLYGON=[[{},{}],[{},{}],[{},{}],[{},{}]]",
            x + 5.0,
            y + 5.0,
            x - 0.5,
            y - 0.5,
            x + 10.5,
            y - 0.5,
            x + 10.5,
            y + 10.5,
            x - 0.5,
            y + 10.5
        ));
    }
    g.line("G1 Z5 F600");
    g.line("G1 X20 Y20 F9000");
    g.pos = [20.0, 20.0, 5.0];
    if !s.firmware {
        // The retraction after a slicer's purge line: the first
        // deretraction fills it (a push with nothing retracted before it
        // is plastic, not a deretraction).
        g.mv(None, None, None, Some(-1.0), 2400.0);
    }
    if s.rel_xyz {
        g.line("G91");
    }
    for layer in 0..3 {
        let z = 0.2 * f64::from(layer + 1);
        g.line("G92 E0");
        g.e = 0.0;
        for (n, x, y) in OBJECTS {
            g.mv(None, None, Some(z + 0.4), None, 6000.0);
            g.mv(Some(x), Some(y), None, None, 9000.0);
            if s.unretract_outside {
                g.unretract();
            }
            g.line(&format!("EXCLUDE_OBJECT_START NAME={n}"));
            g.mv(None, None, Some(z), None, 600.0);
            if !s.unretract_outside {
                g.unretract();
            }
            if s.extras {
                g.line("M106 S128");
                if s.abs_e && !s.rel_xyz {
                    g.line("G92 E0");
                    g.e = 0.0;
                }
            }
            for (dx, dy) in [(10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)] {
                g.mv(Some(x + dx), Some(y + dy), None, Some(0.4), 1800.0);
            }
            g.mv(Some(x + 2.0), Some(y + 2.0), None, None, 9000.0);
            for (dx, dy) in [(8.0, 2.0), (8.0, 8.0), (2.0, 8.0), (2.0, 2.0)] {
                g.mv(Some(x + dx), Some(y + dy), None, Some(0.25), 1800.0);
            }
            if !s.retract_outside {
                g.retract();
            }
            g.line(&format!("EXCLUDE_OBJECT_END NAME={n}"));
            if s.retract_outside {
                g.retract();
            }
        }
    }
    if s.rel_xyz {
        g.line("G90");
    }
    if s.end_retract {
        assert!(!s.rel_xyz);
        g.mv(None, None, None, Some(-2.0), 2400.0);
    }
    g.line("G1 Z10 F600");
    g.line("M107");
    g.out
}

// ------------------------------------------------------------------ tests

/// OrcaSlicer by layer: the middle object (whose blocks hold the layer
/// change) excluded before it starts.
#[test]
fn orca_by_layer_excluded_object_extrudes_nothing() {
    let text = orca("orca-exclude-object.gcode");
    let (r, x) = compare(&config(None), &text, &[(after_defines(&text), MIDDLE)]);
    assert!(
        x.out.iter().any(|o| o.contains("skipping `middle")),
        "{:?}",
        x.out
    );
    assert_eq!(x.it.e, r.it.e);
    assert_eq!(x.objects.len(), 3);
    assert!(
        x.objects
            .iter()
            .all(|o| o.info.polygon.len() == 4 && o.info.center.is_some())
    );
}

/// The first object of each layer (right) excluded: the rejoin is folded
/// into the travel to the next object.
#[test]
fn orca_by_layer_first_object_excluded() {
    let text = orca("orca-exclude-object.gcode");
    compare(&config(None), &text, &[(after_defines(&text), RIGHT)]);
}

/// Arc fitting: the G2 lines inside the excluded object queue no chords;
/// positions and E are exact after them.
#[test]
fn orca_arcs_in_excluded_object() {
    let text = orca("orca-exclude-object-arcs.gcode");
    assert!(text.lines().filter(|l| l.starts_with("G2 ")).count() >= 3);
    let k = after_defines(&text);
    let (_, x) = compare(&config(None), &text, &[(k, RIGHT)]);
    // The job runner steps arcs on its own path (chord by chord, between
    // pause and console checks): run as a job, with the request as a file
    // line where the trace excluded, its committed moves are those of the
    // run compared line by line above.
    let cfg = config(None);
    let (m, sim) = up(&cfg);
    let mut lines: Vec<&str> = text.lines().collect();
    let req = format!("EXCLUDE_OBJECT NAME={RIGHT}");
    lines.insert(k, &req);
    let job: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let r = Job::from_text("arcs.gcode", job, JobOptions::default()).run(&m, |_| {});
    let moves: Vec<[f64; 4]> = m.take_captured_moves().iter().map(|c| c.end).collect();
    down(m, sim);
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert_eq!(r.interpreter.e, x.it.e);
    assert_eq!(moves.len(), x.moves.len());
    for (a, b) in moves.iter().zip(&x.moves) {
        for i in 0..4 {
            assert!((a[i] - b[i]).abs() < 1e-9, "{a:?} vs {b:?}");
        }
    }
}

/// As above, the left object (its arc in the second layer).
#[test]
fn orca_arcs_in_excluded_object_left() {
    let text = orca("orca-exclude-object-arcs.gcode");
    compare(&config(None), &text, &[(after_defines(&text), LEFT)]);
}

/// Sequential printing: every block of the middle object is skipped,
/// and the retractions do not add up across its blocks.
#[test]
fn orca_by_object() {
    let text = orca("orca-exclude-object-by-object.gcode");
    compare(&config(None), &text, &[(after_defines(&text), MIDDLE)]);
}

/// Mid-object: the left object is excluded part way through its first
/// block; the lines already queued print, the rest is skipped.
#[test]
fn mid_object_exclusion() {
    let text = orca("orca-exclude-object.gcode");
    let start = nth(&text, &format!("EXCLUDE_OBJECT_START NAME={LEFT}"), 0);
    compare(&config(None), &text, &[(start + 15, LEFT)]);
}

/// Absolute E (M82, G92 E0 per layer), relative E, relative X/Y/Z.
#[test]
fn positions_exact_after_stretch_absolute_e() {
    let text = synth(Synth {
        abs_e: true,
        extras: true,
        ..Synth::default()
    });
    compare(&config(None), &text, &[(after_defines(&text), "b")]);
}

#[test]
fn positions_exact_after_stretch_relative_e_and_relative_xyz() {
    let text = synth(Synth::default());
    compare(&config(None), &text, &[(after_defines(&text), "b")]);
    let text = synth(Synth {
        rel_xyz: true,
        ..Synth::default()
    });
    compare(&config(None), &text, &[(after_defines(&text), "a")]);
}

/// The retraction brackets on either side of the markers: both outside
/// (S2's layout), only the deretraction outside (the stretch ends
/// retracted: the balance is replayed as a retraction before the travel),
/// only the retraction outside (replayed as a deretraction after it).
/// With two of three objects excluded too: no retraction adds up.
#[test]
fn retraction_balance_with_brackets_outside() {
    for (abs_e, unretract_outside, retract_outside) in [
        (false, true, true),
        (true, true, true),
        (false, true, false),
        (true, false, true),
    ] {
        let text = synth(Synth {
            abs_e,
            unretract_outside,
            retract_outside,
            ..Synth::default()
        });
        let (r, x) = compare(&config(None), &text, &[(after_defines(&text), "b")]);
        assert_eq!(x.it.e, r.it.e);
        compare(
            &config(None),
            &text,
            &[(after_defines(&text), "a"), (after_defines(&text), "c")],
        );
    }
}

/// G10/G11 with a z-hop inside and across the stretch: the hop and the
/// retraction state are reconciled at the rejoin.
#[test]
fn firmware_retraction_in_stretch() {
    for (unretract_outside, retract_outside) in
        [(false, false), (true, true), (true, false), (false, true)]
    {
        let text = synth(Synth {
            firmware: true,
            unretract_outside,
            retract_outside,
            ..Synth::default()
        });
        compare(&config(firmware()), &text, &[(after_defines(&text), "b")]);
    }
}

/// Fan and G92 inside the excluded object still run.
#[test]
fn heater_and_fan_inside_stretch_run() {
    let text = synth(Synth {
        abs_e: true,
        extras: true,
        ..Synth::default()
    })
    .replace("M107\n", "");
    // Only the excluded object sets the fan: change it in a and c.
    let text = text.replacen("M106 S128", "M106 S0", 1);
    let cfg = config(None);
    let (m, sim) = up(&cfg);
    let cell = ObjectCell::default();
    let mut it = Interpreter {
        objects: Some(cell.clone()),
        ..Interpreter::default()
    };
    let mut fans = Vec::new();
    let mut seen_start_b = false;
    for (i, l) in text.lines().enumerate() {
        if l.starts_with("EXCLUDE_OBJECT_START") && !cell.views().is_empty() && !seen_start_b {
            cell.exclude("b").unwrap();
            seen_start_b = true;
        }
        it.run_line(&m, l, i + 1).unwrap();
        if l == "EXCLUDE_OBJECT_END NAME=b" && fans.is_empty() {
            it.run_line(&m, "M400", 0).unwrap();
            fans = m.fans();
        }
    }
    let part = fans.iter().find(|f| f.name == "part").unwrap();
    assert!((part.duty - 128.0 / 255.0).abs() < 1e-3, "{fans:?}");
    m.wait_idle().unwrap();
    down(m, sim);
}

/// A G92 X and a G-code offset change inside a stretch: the frame and the
/// target rule are exact after the rejoin (reference: the same lines with
/// nothing excluded).
#[test]
fn g92_and_offset_in_stretch() {
    let base = synth(Synth::default());
    // Inside b's first block, after its first perimeter move: shift the
    // frame by G92 and adjust the G-code offset.
    let at = nth(&base, "EXCLUDE_OBJECT_START NAME=b", 0);
    let mut lines: Vec<String> = base.lines().map(String::from).collect();
    lines.insert(at + 4, "SET_GCODE_OFFSET Z_ADJUST=0.05".into());
    lines.insert(at + 5, "G92 X0 Y0".into());
    // From here on the file's frame is shifted: write the rest of the X/Y
    // words in the new frame (subtract the point the G92 named).
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    // b's first perimeter move ends at X100 Y60.
    let (gx, gy) = (100.0, 60.0);
    let shifted: String = text
        .lines()
        .enumerate()
        .map(|(i, l)| {
            if i <= at + 5 || !l.starts_with("G1") {
                return format!("{l}\n");
            }
            let w: Vec<String> = l
                .split_whitespace()
                .map(|w| {
                    if let Some(v) = w.strip_prefix('X') {
                        format!("X{:.6}", v.parse::<f64>().unwrap() - gx)
                    } else if let Some(v) = w.strip_prefix('Y') {
                        format!("Y{:.6}", v.parse::<f64>().unwrap() - gy)
                    } else {
                        w.to_string()
                    }
                })
                .collect();
            format!("{}\n", w.join(" "))
        })
        .collect();
    let (r, x) = compare(&config(None), &shifted, &[(after_defines(&shifted), "b")]);
    assert_eq!(x.it.offset, r.it.offset);
    assert_eq!(x.it.offset_applied, r.it.offset_applied);
}

/// The rejoin's shape on a plain file: a travel after END is folded (one
/// X/Y move from where the toolhead waits to its target, after a Z rise),
/// an extruding line after END gets a separate travel first.
#[test]
fn rejoin_shape() {
    let cfg = config(None);
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X50 Y10 E1\nG1 Z2\nG1 X50 Y50 E1\nG4 P500\nM114\n\
                EXCLUDE_OBJECT_END NAME=a\nG1 Z3 F600\nG1 E-0.5 F1200\nG1 X80 Y80 F9000\nG1 Z1\nG1 E0.5\nG1 X90 Y80 E1\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X60 Y60 E1\nEXCLUDE_OBJECT_END\n\
                EXCLUDE_OBJECT_START NAME=b\nG1 X100 Y80 E1\nEXCLUDE_OBJECT_END\n";
    let x = trace(&cfg, text, &[(7, "a")]);
    // M114 inside the stretch reports the file's position.
    assert!(
        x.out
            .iter()
            .any(|o| o == "X:50.0000 Y:50.0000 Z:2.0000 E:2.0000"),
        "{:?}",
        x.out
    );
    let m = &x.moves;
    // X10 Y10 Z1 (waiting), the retraction read after END (-0.5 mm),
    // Z up to 3 (the Z line read after END), then straight to X80 Y80:
    // the Z and E lines after END join the stretch, so the toolhead never
    // goes to the skipped object's last X/Y.
    let k = m
        .iter()
        .position(|p| (p[0] - 80.0).abs() < 1e-9 && (p[1] - 80.0).abs() < 1e-9)
        .unwrap();
    let e0 = m[k - 3][3];
    assert_eq!(
        [m[k - 3][0], m[k - 3][1], m[k - 3][2]],
        [10.0, 10.0, 1.0],
        "{m:?}"
    );
    assert!(
        (m[k - 2][3] - (e0 - 0.5)).abs() < 1e-9 && (m[k - 2][2] - 1.0).abs() < 1e-9,
        "{m:?}"
    );
    assert!(
        (m[k - 1][0] - 10.0).abs() < 1e-9 && (m[k - 1][2] - 3.0).abs() < 1e-9,
        "{m:?}"
    );
    assert!(
        (m[k][2] - 3.0).abs() < 1e-9 && (m[k][3] - (e0 - 0.5)).abs() < 1e-9,
        "{m:?}"
    );
    // The second stretch ends at an extruding line: travel to X60 Y60
    // (the file's position), then the line.
    let j = m.iter().position(|p| (p[0] - 100.0).abs() < 1e-9).unwrap();
    assert!(
        (m[j - 1][0] - 60.0).abs() < 1e-9 && (m[j - 1][1] - 60.0).abs() < 1e-9,
        "{m:?}"
    );
    assert!(
        (m[j - 1][3] - m[j - 2][3]).abs() < 1e-12,
        "the travel extrudes nothing"
    );
    assert!(m[j][3] > m[j - 1][3]);
}

/// The request rules: unknown name, the last object, idempotent repeat,
/// no labels, no job, after the job.
#[test]
fn request_rules() {
    let cfg = config(None);
    let (m, sim) = up(&cfg);
    // Outside a job: markers are a note, the request is refused.
    let mut console = Interpreter::default();
    let o = console
        .run_line(&m, "EXCLUDE_OBJECT_START NAME=a", 1)
        .unwrap()
        .unwrap();
    assert!(o.contains("only used by a print job"), "{o}");
    assert_eq!(console.run_line(&m, "EXCLUDE_OBJECT_END", 2).unwrap(), None);
    let e = console
        .run_line(&m, "EXCLUDE_OBJECT NAME=a", 3)
        .unwrap_err()
        .to_string();
    assert!(e.contains("no job"), "{e}");
    // In a job.
    let text = "G28\nEXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT NAME=a\nEXCLUDE_OBJECT NAME=a\nEXCLUDE_OBJECT\n";
    let j = Job::from_text("t.gcode", text.into(), JobOptions::default());
    let h = j.handle();
    assert_eq!(h.exclude_object("a"), Err("no job".into()));
    let r = j.run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.output.iter().any(|o| o == "exclude-object: `a` excluded"));
    assert!(
        r.output
            .iter()
            .any(|o| o == "exclude-object: `a` was already excluded")
    );
    assert!(
        r.output.iter().any(|o| o == "a [excluded]\nb"),
        "{:?}",
        r.output
    );
    assert!(
        r.output.iter().any(|o| o == "excluded objects: a"),
        "{:?}",
        r.output
    );
    assert!(r.objects[0].excluded && !r.objects[1].excluded);
    assert!(r.interpreter.objects.is_none());
    assert_eq!(h.exclude_object("b"), Err("no job".into()));
    // The last object, an unknown name: the line fails the job.
    for (line, want) in [
        ("EXCLUDE_OBJECT NAME=b", "last object still printing"),
        (
            "EXCLUDE_OBJECT NAME=zz",
            "no object `zz` in this job (objects: a, b)",
        ),
    ] {
        let text = format!(
            "EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\nEXCLUDE_OBJECT NAME=a\n{line}\n"
        );
        let r = Job::from_text("t.gcode", text, JobOptions::default()).run(&m, |_| {});
        match &r.status.state {
            JobState::Failed(e) => assert!(e.contains(want), "{e}"),
            s => panic!("{s:?}"),
        }
    }
    // No labels.
    let r = Job::from_text(
        "t.gcode",
        "EXCLUDE_OBJECT NAME=a\n".into(),
        JobOptions::default(),
    )
    .run(&m, |_| {});
    assert!(matches!(&r.status.state, JobState::Failed(e) if e.contains(NO_LABELS)));
    down(m, sim);
}

/// Malformed markers are notes; the job finishes as without them.
#[test]
fn markers_never_stop_a_print() {
    let cfg = config(None);
    let (m, sim) = up(&cfg);
    let text = "G28\nG1 Z1 F600\nEXCLUDE_OBJECT_DEFINE\nEXCLUDE_OBJECT_DEFINE NAME=a CENTER=1 POLYGON=[[1,2]] COLOR=red\n\
                EXCLUDE_OBJECT_DEFINE NAME=\"b\nEXCLUDE_OBJECT_START\nEXCLUDE_OBJECT_START NAME=a\n\
                G1 X20 Y20 F6000\nEXCLUDE_OBJECT_END NAME=other\nEXCLUDE_OBJECT_START NAME=c junk\n\
                EXCLUDE_OBJECT_END\nG1 X30 Y30\n";
    let j = Job::from_text("t.gcode", text.into(), JobOptions::default());
    let r = j.run(&m, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let all = r.output.join("\n");
    println!("{all}");
    for want in [
        "EXCLUDE_OBJECT_DEFINE without NAME skipped",
        "CENTER `1` not read",
        "POLYGON not read",
        "parameter `COLOR` ignored",
        "EXCLUDE_OBJECT_DEFINE not read (unterminated",
        "EXCLUDE_OBJECT_START without NAME skipped",
        "EXCLUDE_OBJECT_END NAME=other while `a` is current",
        "word `junk` ignored",
    ] {
        assert!(all.contains(want), "{want}");
    }
    let names: Vec<&str> = r.objects.iter().map(|o| o.info.name.as_str()).collect();
    assert_eq!(names, ["a", "c"]);
    assert!(r.objects[0].info.polygon.is_empty() && r.objects[0].info.center.is_none());
    down(m, sim);
}

/// A file with no labels runs as before: the same committed moves with
/// and without the object table.
#[test]
fn a_file_without_labels_behaves_as_before() {
    let text: String = synth(Synth::default())
        .lines()
        .filter(|l| !l.starts_with("EXCLUDE_OBJECT"))
        .map(|l| format!("{l}\n"))
        .collect();
    let cfg = config(None);
    let with = trace(&cfg, &text, &[]);
    let (m, sim) = up(&cfg);
    let mut it = Interpreter::default();
    it.run(&m, text.as_bytes(), |_| {}).unwrap();
    let without: Vec<[f64; 4]> = m.take_captured_moves().iter().map(|c| c.end).collect();
    down(m, sim);
    assert_eq!(with.moves, without);
    assert!(with.objects.is_empty() && with.out.is_empty());
}

/// Pause inside an object, exclude it while paused, resume: nothing of it
/// prints after the pause, the job ends where the plain run ends.
#[test]
fn pause_exclude_resume() {
    let text = synth(Synth {
        abs_e: true,
        ..Synth::default()
    });
    let cfg = config(None);
    let run = |exclude: bool| {
        let (m, sim) = up(&cfg);
        let j = Job::from_text(
            "t.gcode",
            text.clone(),
            JobOptions {
                status_interval: Duration::from_millis(20),
                ..JobOptions::default()
            },
        );
        let h = j.handle();
        let moves = Arc::new(Mutex::new(Vec::<[f64; 4]>::new()));
        let mut at = None;
        let mut asked = false;
        let r = j.run(&m, |s: &JobStatus| {
            moves
                .lock()
                .unwrap()
                .extend(m.take_captured_moves().iter().map(|c| c.end));
            if !exclude {
                return;
            }
            let cur = h
                .objects()
                .iter()
                .find(|o| o.current)
                .map(|o| o.info.name.clone());
            if !asked
                && s.state == JobState::Running
                && cur.as_deref() == Some("b")
                && s.read.lines > 60
            {
                asked = true;
                h.pause();
            }
            if s.state == JobState::Paused && at.is_none() {
                assert_eq!(h.exclude_object("b"), Ok(true));
                at = Some(moves.lock().unwrap().len());
                h.resume();
            }
        });
        moves
            .lock()
            .unwrap()
            .extend(m.take_captured_moves().iter().map(|c| c.end));
        let pose = m.queued_pose().unwrap();
        down(m, sim);
        let mv = moves.lock().unwrap().clone();
        (r, mv, at, pose)
    };
    let (plain, pm, _, ppose) = run(false);
    let (ex, xm, at, xpose) = run(true);
    assert_eq!(ex.status.state, JobState::Done, "{:?}", ex.output);
    let at = at.expect("paused inside b");
    assert!(ex.output.iter().any(|o| o == "excluded objects: b"));
    let bx = [[90.3, 99.7, 60.3, 69.7]];
    assert!(extrusion_inside(&xm, &bx, at).is_empty());
    check_geometry(&xm, &bx, at);
    assert!(
        !extrusion_inside(&xm, &bx, 0).is_empty(),
        "b printed before the pause"
    );
    assert!(extrusion_inside(&xm, &bx, 0).len() < extrusion_inside(&pm, &bx, 0).len());
    assert_eq!(ex.interpreter.e, plain.interpreter.e);
    for a in 0..3 {
        assert!((xpose[a] - ppose[a]).abs() < 1e-9);
    }
    assert!(xpose[3] < ppose[3]);
}

/// A job excluded mid-object from another thread's handle (here the
/// status callback) takes effect at a line not yet read; the console form
/// works through `inject`; the markers are refused from the console.
#[test]
fn mid_object_from_the_handle_and_the_console() {
    let text = orca("orca-exclude-object.gcode");
    let cfg = config(None);
    let (m, sim) = up(&cfg);
    let j = Job::from_text(
        "orca.gcode",
        text,
        JobOptions {
            status_interval: Duration::from_millis(20),
            ..JobOptions::default()
        },
    );
    let h = j.handle();
    let replies = Arc::new(Mutex::new(Vec::new()));
    let mut asked = false;
    let r = j.run(&m, |s: &JobStatus| {
        let cur = h
            .objects()
            .iter()
            .find(|o| o.current)
            .map(|o| o.info.name.clone());
        if !asked && s.state == JobState::Running && cur.as_deref() == Some(LEFT) {
            asked = true;
            assert_eq!(h.exclude_object(LEFT), Ok(true));
            for l in [
                format!("EXCLUDE_OBJECT NAME={RIGHT}"),
                format!("EXCLUDE_OBJECT NAME={MIDDLE}"),
                "EXCLUDE_OBJECT".to_string(),
                format!("EXCLUDE_OBJECT_START NAME={MIDDLE}"),
            ] {
                let rp = replies.clone();
                h.inject(l, Box::new(move |r| rp.lock().unwrap().push(r)));
            }
        }
    });
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    let rp = replies.lock().unwrap().clone();
    assert_eq!(rp.len(), 4, "{rp:?}");
    assert_eq!(
        rp[0],
        Ok(vec![format!("exclude-object: `{RIGHT}` excluded")])
    );
    assert!(
        matches!(&rp[1], Err(InjectError::Failed(e)) if e.contains("last object still printing")),
        "{rp:?}"
    );
    assert!(
        matches!(&rp[2], Ok(v) if v[0].contains("[excluded]")),
        "{rp:?}"
    );
    assert!(
        matches!(&rp[3], Err(InjectError::Refused(e)) if e.contains("object label")),
        "{rp:?}"
    );
    assert!(
        r.output
            .iter()
            .any(|o| o == &format!("excluded objects: {LEFT}, {RIGHT}")),
        "{:?}",
        r.output
    );
    down(m, sim);
}

/// Moves a macro yields inside an excluded object are skipped too.
#[test]
fn macro_moves_inside_an_excluded_object() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("exclude-object-macro");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("top.kdl"),
        "format-version 1\ninclude \"ender3-skr-mini-test-fixture.kdl\"\n\
         gcode-macro \"PART_B\" {\n    gcode \"\"\"\n        EXCLUDE_OBJECT_START NAME=b\n        \
         G1 X95 Y65 E2 F1800\n        EXCLUDE_OBJECT_END NAME=b\n        \"\"\"\n}\n",
    )
    .unwrap();
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            dir.join("top.kdl"),
            &LoadOptions {
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs/printers")],
            },
        )
        .unwrap_or_else(|e| panic!("{e}")),
    );
    cfg.extruder.as_mut().unwrap().retraction = None;
    let text = "G28\nM83\nG1 Z1 F600\nEXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT NAME=b\nG1 X60 Y60 F6000\nPART_B\nG1 X30 Y30 F6000\n";
    let x = trace(&cfg, text, &[]);
    assert!(
        x.out.iter().any(|o| o.contains("skipping `b`")),
        "{:?}",
        x.out
    );
    // E never moved: the only extrusion was inside b.
    assert!(x.moves.iter().all(|p| p[3].abs() < 1e-12), "{:?}", x.moves);
    assert!((x.pose.last().unwrap()[0] - 30.0).abs() < 1e-9);
}

/// The stretch starts retracted (G10 before START) and the file is
/// unretracted when it ends (G11 inside, a travel after END without a
/// retraction): the rejoin lowers the hop and pushes the filament back
/// after the travel, as the file expects.
#[test]
fn firmware_rejoin_unretracts() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[40,0],[60,0],[60,20],[40,20]]\n\
                EXCLUDE_OBJECT_DEFINE NAME=b POLYGON=[[85,75],[95,75],[95,85],[85,85]]\n\
                G10\nEXCLUDE_OBJECT_START NAME=a\nG11\nG1 X55 Y10 E1 F1800\nEXCLUDE_OBJECT_END NAME=a\n\
                G1 X80 Y80 F9000\nEXCLUDE_OBJECT_START NAME=b\nG1 X90 Y80 E1\nEXCLUDE_OBJECT_END NAME=b\n";
    let (r, x) = compare(&config(firmware()), text, &[(7, "a")]);
    assert!(!x.it.retracted && x.it.hop == 0.0);
    assert_eq!(
        x.retracted,
        r.retracted
            .iter()
            .zip(&x.open)
            .map(|(a, o)| if *o { (true, 0.4) } else { *a })
            .collect::<Vec<_>>()
    );
}

/// A command that needs the machine consistent (here `G28 Z`) inside a
/// stretch: the toolhead first goes to the file's position, then the
/// command runs; a file that ends while dropping ends where the toolhead
/// waits (no travel).
#[test]
fn left_first_command_and_a_file_ending_while_dropping() {
    let cfg = config(None);
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X50 Y40 E1\nG28 Z\nG1 X60 Y40 E1\nG1 X70 Y40 E1\n";
    let x = trace(&cfg, text, &[(7, "a")]);
    let m = &x.moves;
    // The travel to X50 Y40 (the file's position) before the homing.
    assert!(
        m.iter()
            .any(|p| (p[0] - 50.0).abs() < 1e-9 && (p[1] - 40.0).abs() < 1e-9),
        "{m:?}"
    );
    // Nothing after it: the last two lines were dropped (the toolhead
    // stays where homing Z left it) and the file ended inside the object.
    let last = x.pose.last().unwrap();
    assert!(
        (last[0] - 60.0).abs() > 1.0 && (last[0] - 70.0).abs() > 1.0,
        "{last:?}"
    );
    assert!(x.open_at_eof);
    assert!(
        m.iter().all(|p| p[3].abs() < 1e-12),
        "nothing extruded: {m:?}"
    );
    // The same file as a job ends Done.
    let (mm, sim) = up(&cfg);
    let j = Job::from_text(
        "t.gcode",
        text.replace(
            "EXCLUDE_OBJECT_START",
            "EXCLUDE_OBJECT NAME=a\nEXCLUDE_OBJECT_START",
        ),
        JobOptions::default(),
    );
    let r = j.run(&mm, |_| {});
    assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
    assert!(r.interpreter.stretch.is_none());
    down(mm, sim);
}

/// The last object of every layer excluded, with a Z-only end (`G1 Z10`)
/// and an E-only retraction after its last END: the end of the file keeps
/// both, so the excluded run ends at the plain run's Z with its filament
/// retracted as the file expects (review finding 1). Firmware retraction
/// after the END too.
#[test]
fn eof_park_after_the_last_object_excluded() {
    for s in [
        Synth::default(),
        Synth {
            end_retract: true,
            ..Synth::default()
        },
        Synth {
            abs_e: true,
            end_retract: true,
            ..Synth::default()
        },
    ] {
        let text = synth(s);
        let (r, x) = compare(&config(None), &text, &[(after_defines(&text), "c")]);
        assert!(x.open_at_eof);
        assert!((r.end_pose[2] - 10.0).abs() < 1e-9, "{:?}", r.end_pose);
    }
    let text = synth(Synth {
        firmware: true,
        retract_outside: true,
        ..Synth::default()
    });
    let (r, x) = compare(&config(firmware()), &text, &[(after_defines(&text), "c")]);
    assert!(x.open_at_eof);
    assert_eq!((x.it.retracted, x.it.hop), (r.it.retracted, r.it.hop));
    assert!(x.it.retracted);
    // As a job: the runner's end-of-file step.
    let text = synth(Synth {
        end_retract: true,
        ..Synth::default()
    });
    let cfg = config(None);
    let run = |exclude: bool| {
        let (m, sim) = up(&cfg);
        let t = if exclude {
            text.replacen("G1 Z5 F600", "EXCLUDE_OBJECT NAME=c\nG1 Z5 F600", 1)
        } else {
            text.clone()
        };
        let r = Job::from_text("t.gcode", t, JobOptions::default()).run(&m, |_| {});
        let p = m.queued_pose().unwrap();
        down(m, sim);
        (r, p)
    };
    let (a, pa) = run(false);
    let (b, pb) = run(true);
    assert_eq!(b.status.state, JobState::Done, "{:?}", b.output);
    assert!(
        (pa[2] - 10.0).abs() < 1e-9 && (pb[2] - 10.0).abs() < 1e-9,
        "{pa:?} {pb:?}"
    );
    assert_eq!(a.interpreter.e, b.interpreter.e);
}

/// Deretractions that push more than the retraction pulled ("extra length
/// on restart") inside an excluded object do not add up into one push at
/// the rejoin: the replay is the change of retraction depth, bounded by
/// one retraction (review finding 2).
#[test]
fn restart_extra_length_does_not_add_up() {
    let mut t = String::from(
        "G28\nG90\nM83\nEXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
         G1 Z0.2 F600\nG1 X10 Y10 F6000\nEXCLUDE_OBJECT_START NAME=b\n",
    );
    for k in 0..40 {
        let x = 60.0 + f64::from(k % 10);
        t += &format!("G1 X{x} Y60 F9000\nG1 E0.9 F2400\nG1 X{x} Y70 E0.5 F1800\nG1 E-0.8 F2400\n");
    }
    t += "EXCLUDE_OBJECT_END NAME=b\nEXCLUDE_OBJECT_START NAME=a\nG1 X20 Y20 F9000\n\
          G1 E0.9 F2400\nG1 X30 Y20 E0.5 F1800\nEXCLUDE_OBJECT_END NAME=a\n";
    let x = trace(&config(None), &t, &[(5, "b")]);
    let (mut push, mut pull) = (0.0f64, 0.0f64);
    let mut ends = Vec::new();
    for w in x.moves.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a[..3] == b[..3] {
            push = push.max(b[3] - a[3]);
            pull = pull.max(a[3] - b[3]);
            ends.push(b[3] - a[3]);
        }
    }
    // a's own deretraction (0.9) is the largest push; the rejoin replays
    // the one retraction the file left open (0.8).
    assert!((push - 0.9).abs() < 1e-9, "{push} {ends:?}");
    assert!((pull - 0.8).abs() < 1e-9, "{pull} {ends:?}");
    // The same with a shortfall (0.7 back after 0.8 out): no growing
    // retraction either; the extrusion between fills it.
    let short = t.replace("G1 E0.9 F2400\nG1 X", "G1 E0.7 F2400\nG1 X");
    let x = trace(&config(None), &short, &[(5, "b")]);
    let mut pull = 0.0f64;
    for w in x.moves.windows(2) {
        if w[0][..3] == w[1][..3] {
            pull = pull.max(w[0][3] - w[1][3]);
        }
    }
    assert!((pull - 0.8).abs() < 1e-9, "{pull}");
}

/// `M84` straight after the last END: the toolhead stays where it waits,
/// nothing lowers it or drives it over the skipped object first (review
/// finding 3).
#[test]
fn motors_released_after_the_last_object_excluded() {
    let text = synth(Synth::default()).replace("G1 Z10 F600\n", "M84\n");
    let x = trace(&config(None), &text, &[(after_defines(&text), "c")]);
    // c's last block starts at X120 Y60, reached at Z 1.0 (layer 0.6 +
    // 0.4) before its START; nothing after.
    let last = x.moves.last().unwrap();
    assert!(
        (last[0] - 120.0).abs() < 1e-9
            && (last[1] - 60.0).abs() < 1e-9
            && (last[2] - 1.0).abs() < 1e-9,
        "{:?}",
        &x.moves[x.moves.len().saturating_sub(4)..]
    );
    assert!(!x.open_at_eof);
}

/// `G28` (every axis) inside a stretch: no travel to the skipped object's
/// position first; homing moves the toolhead itself.
#[test]
fn full_homing_in_a_stretch_does_not_travel_first() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X50 Y40 Z3 E1\nG28\nG1 X60 Y40 E1\n\
                EXCLUDE_OBJECT_END\nEXCLUDE_OBJECT_START NAME=b\nG1 X70 Y70 F6000\n";
    let x = trace(&config(None), text, &[(7, "a")]);
    assert!(
        !x.moves
            .iter()
            .any(|p| (p[0] - 50.0).abs() < 1e-9 && (p[1] - 40.0).abs() < 1e-9),
        "{:?}",
        x.moves
    );
    // Z went up to the file's Z (3) before the homing.
    assert!(
        x.moves
            .iter()
            .any(|p| (p[0] - 10.0).abs() < 1e-9 && (p[2] - 3.0).abs() < 1e-9),
        "{:?}",
        x.moves
    );
    assert!(x.moves.iter().all(|p| p[3].abs() < 1e-12));
}

// ------------------------------------------------- retraction-correction off

/// The config with `exclude-object { retraction-correction #false }`.
fn no_correction(mut cfg: PrinterConfig) -> PrinterConfig {
    cfg.exclude_object.retraction_correction = false;
    cfg
}

/// Moves with no X/Y/Z change from the one before: the E-only moves
/// (retractions, deretractions and the rejoin's replay).
fn e_only(moves: &[[f64; 4]]) -> usize {
    moves
        .windows(2)
        .filter(|w| (0..3).all(|a| (w[0][a] - w[1][a]).abs() < 1e-9) && w[0][3] != w[1][3])
        .count()
}

/// Run `text` plain, excluded with the replay (the default) and excluded
/// with it off. With it off: every line leaves the same G-code E, X/Y/Z
/// and retraction state as the plain run (X/Y/Z as the replaying run),
/// the same stretches open, the same end pose in X/Y/Z, the machine E
/// ends `delta` mm ahead of the replaying run, and exactly the replay
/// moves are missing (`delta == 0`: none).
fn off_vs_on(cfg: &PrinterConfig, text: &str, plan: &[(usize, &str)], delta: f64) {
    let r = trace(cfg, text, &[]);
    let on = trace(cfg, text, plan);
    let off = trace(&no_correction(cfg.clone()), text, plan);
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        assert!((off.e[i] - r.e[i]).abs() < 1e-9, "line {}: E", i + 1);
        assert_eq!(off.open[i], on.open[i], "line {}", i + 1);
        // `M84` leaves the toolhead beside a skipped object (no travel);
        // the end check below covers what follows.
        if line.trim() == "M84" {
            break;
        }
        if off.open[i] {
            continue;
        }
        for a in 0..3 {
            assert!(
                (off.pose[i][a] - r.pose[i][a]).abs() < 1e-6,
                "line {} `{}`: axis {a}: {:?} vs {:?}",
                i + 1,
                line,
                off.pose[i],
                r.pose[i]
            );
        }
        assert_eq!(off.retracted[i].0, r.retracted[i].0, "line {}", i + 1);
        assert!(
            (off.retracted[i].1 - r.retracted[i].1).abs() < 1e-12,
            "line {}",
            i + 1
        );
    }
    assert_eq!((off.it.retracted, off.it.hop), (r.it.retracted, r.it.hop));
    assert!((off.it.e - r.it.e).abs() < 1e-9);
    for a in 0..3 {
        assert!(
            (off.end_pose[a] - on.end_pose[a]).abs() < 1e-6,
            "end axis {a}: {:?} vs {:?}",
            off.end_pose,
            on.end_pose
        );
    }
    assert!(
        (off.end_pose[3] - on.end_pose[3] - delta).abs() < 1e-6,
        "machine E {} vs {} + {delta}",
        off.end_pose[3],
        on.end_pose[3]
    );
    if delta == 0.0 {
        assert_eq!(e_only(&off.moves), e_only(&on.moves));
        assert_eq!(off.moves, on.moves);
    } else {
        assert!(
            e_only(&off.moves) < e_only(&on.moves),
            "{} vs {}",
            e_only(&off.moves),
            e_only(&on.moves)
        );
    }
}

/// A retraction inside the excluded object and the deretraction outside
/// (before its START), in either E mode: no replayed retraction; the next
/// deretraction pushes one retraction too many, once per layer. When the
/// retraction is after END (its wipe moves X, so it runs for real) the
/// stretch is balanced and nothing is missing.
#[test]
fn off_retract_inside_deretract_outside() {
    for (abs_e, retract_outside, delta) in [
        (false, false, 3.0),
        (true, false, 3.0),
        (false, true, 0.0),
        (true, true, 0.0),
    ] {
        let text = synth(Synth {
            abs_e,
            unretract_outside: true,
            retract_outside,
            ..Synth::default()
        });
        off_vs_on(&config(None), &text, &[(after_defines(&text), "b")], delta);
    }
}

/// The reverse: the retraction outside (before START) and the
/// deretraction inside. The push is not replayed; the machine stays
/// retracted by one mm.
#[test]
fn off_retract_outside_deretract_inside() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[40,0],[60,0],[60,20],[40,20]]\n\
                EXCLUDE_OBJECT_DEFINE NAME=b POLYGON=[[85,75],[95,75],[95,85],[85,85]]\n\
                G1 E-1 F2400\nEXCLUDE_OBJECT_START NAME=a\nG1 E1 F2400\nG1 X55 Y10 E1 F1800\n\
                EXCLUDE_OBJECT_END NAME=a\n\
                G1 X80 Y80 F9000\nEXCLUDE_OBJECT_START NAME=b\nG1 X90 Y80 E1\nEXCLUDE_OBJECT_END NAME=b\n";
    off_vs_on(&config(None), text, &[(7, "a")], -1.0);
}

/// A balanced stretch has nothing to replay: the run is identical.
#[test]
fn off_balanced_stretch_is_identical() {
    let text = synth(Synth::default());
    off_vs_on(&config(None), &text, &[(after_defines(&text), "b")], 0.0);
}

/// The end of the file (an E-only retraction after the last END) and
/// `M84` straight after it: the retract side is not replayed there
/// either.
#[test]
fn off_end_of_file_and_motor_release() {
    let text = synth(Synth {
        end_retract: true,
        ..Synth::default()
    });
    // Layers 0 and 1: balanced; the end: the 2 mm retraction is after the
    // last END, outside the object's markers: it still runs.
    off_vs_on(&config(None), &text, &[(after_defines(&text), "c")], 0.0);
    let text = synth(Synth {
        unretract_outside: true,
        ..Synth::default()
    });
    off_vs_on(&config(None), &text, &[(after_defines(&text), "c")], 3.0);
    let text = synth(Synth {
        unretract_outside: true,
        ..Synth::default()
    })
    .replace("G1 Z10 F600\n", "M84\n");
    off_vs_on(&config(None), &text, &[(after_defines(&text), "c")], 3.0);
}

/// `G10` inside the stretch and `G11` outside (and the reverse, and a
/// z-hop): the firmware-retraction state is modal state, reconciled with
/// the correction off; its E and hop moves run.
#[test]
fn off_firmware_retraction_still_reconciles() {
    for (unretract_outside, retract_outside) in
        [(false, false), (true, true), (true, false), (false, true)]
    {
        let text = synth(Synth {
            firmware: true,
            unretract_outside,
            retract_outside,
            ..Synth::default()
        });
        off_vs_on(
            &config(firmware()),
            &text,
            &[(after_defines(&text), "b")],
            0.0,
        );
    }
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[40,0],[60,0],[60,20],[40,20]]\n\
                EXCLUDE_OBJECT_DEFINE NAME=b POLYGON=[[85,75],[95,75],[95,85],[85,85]]\n\
                G11\nEXCLUDE_OBJECT_START NAME=a\nG10\nG1 X55 Y10 F1800\nEXCLUDE_OBJECT_END NAME=a\n\
                G1 X80 Y80 F9000\nEXCLUDE_OBJECT_START NAME=b\nG1 X90 Y80 E1\nEXCLUDE_OBJECT_END NAME=b\n";
    off_vs_on(&config(firmware()), text, &[(7, "a")], 0.0);
    // The file's G11 after the stretch still unretracts.
    let x = trace(
        &no_correction(config(firmware())),
        &format!("{text}G11\n"),
        &[(7, "a")],
    );
    assert!(!x.it.retracted && x.it.hop == 0.0);
}

/// The layout of the S2 "brackets outside the markers" without a wipe: the
/// retraction is an E-only move after END (absorbed into the open stretch),
/// the deretraction before the next START. With the correction off only
/// the excluded object's own E is dropped, so this retraction still
/// replays and the run equals the default: machine E 2.2 = plain 5.2 less
/// the 3 mm of `a`'s plastic (review finding 1).
#[test]
fn off_retraction_after_end_still_replays() {
    let mut t = String::from(
        "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
         EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\nG1 E-0.8 F2400\n",
    );
    for _ in 0..3 {
        t += "G1 X50 Y40 F9000\nG1 E0.8 F2400\nEXCLUDE_OBJECT_START NAME=a\nG1 X60 Y40 E1 F1800\n\
              EXCLUDE_OBJECT_END NAME=a\nG1 E-0.8 F2400\n\
              G1 X80 Y80 F9000\nG1 E0.8 F2400\nEXCLUDE_OBJECT_START NAME=b\nG1 X90 Y80 E1 F1800\n\
              EXCLUDE_OBJECT_END NAME=b\nG1 E-0.8 F2400\n";
    }
    let r = trace(&config(None), &t, &[]);
    let on = trace(&config(None), &t, &[(7, "a")]);
    let off = trace(&no_correction(config(None)), &t, &[(7, "a")]);
    assert!((r.end_pose[3] - 5.2).abs() < 1e-9, "{:?}", r.end_pose);
    assert!((on.end_pose[3] - 2.2).abs() < 1e-9, "{:?}", on.end_pose);
    assert!((off.end_pose[3] - 2.2).abs() < 1e-9, "{:?}", off.end_pose);
    assert_eq!(off.moves, on.moves);
    off_vs_on(&config(None), &t, &[(7, "a")], 0.0);
}

/// An E-only prime after END (the deretraction outside, absorbed) also
/// replays; the retraction inside the object does not.
#[test]
fn off_prime_after_end_still_replays() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X55 Y10 E1 F1800\nG1 E-1 F2400\n\
                EXCLUDE_OBJECT_END NAME=a\nG1 E1 F2400\n\
                G1 X80 Y80 F9000\nEXCLUDE_OBJECT_START NAME=b\nG1 X90 Y80 E1\nEXCLUDE_OBJECT_END NAME=b\n";
    // Inside: -1 (dropped, 1 mm ahead of the default); after END: +1
    // replayed. Net machine E: default pushes 0, off pushes +1.
    let on = trace(&config(None), text, &[(7, "a")]);
    let off = trace(&no_correction(config(None)), text, &[(7, "a")]);
    assert!((off.end_pose[3] - on.end_pose[3] - 1.0).abs() < 1e-9);
    // The replayed prime is a real queued E move.
    assert!(e_only(&off.moves) > 0);
}

/// Exclusion in the middle of the object, the file ends before the object
/// does: everything the object did after the exclusion is dropped.
#[test]
fn off_mid_object_to_end_of_file() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X55 Y10 E1 F1800\nG1 E-0.8 F2400\n";
    off_vs_on(&config(None), text, &[(9, "a")], 0.8);
}

/// Two excluded objects back to back, a retraction between them (after the
/// first END, before the second START): the one inside the second object
/// is dropped, the one between them replays. Two layers.
#[test]
fn off_back_to_back_with_retraction_between() {
    let mut t = String::from(
        "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
         EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\nEXCLUDE_OBJECT_DEFINE NAME=c\n",
    );
    for _ in 0..2 {
        t += "G1 X50 Y40 F9000\nEXCLUDE_OBJECT_START NAME=a\nG1 X60 Y40 E1 F1800\nEXCLUDE_OBJECT_END NAME=a\n\
              G1 E-0.8 F2400\n\
              EXCLUDE_OBJECT_START NAME=b\nG1 X70 Y40 E1 F1800\nG1 E-0.5 F2400\nEXCLUDE_OBJECT_END NAME=b\n\
              G1 X80 Y80 F9000\nG1 E0.8 F2400\nEXCLUDE_OBJECT_START NAME=c\nG1 X90 Y80 E1\nEXCLUDE_OBJECT_END NAME=c\n";
    }
    let on = trace(&config(None), &t, &[(8, "a"), (8, "b")]);
    let off = trace(&no_correction(config(None)), &t, &[(8, "a"), (8, "b")]);
    // Inside b: the 0.8 mm refill of the retraction made between the
    // objects (which replays: -0.8 there) and its own 0.5 mm pull-back,
    // net 0.3 mm less pushed, per layer, are dropped.
    assert!(
        (off.end_pose[3] - on.end_pose[3] + 0.6).abs() < 1e-9,
        "{:?} {:?}",
        off.end_pose,
        on.end_pose
    );
}

/// `G28` of every axis inside a stretch, the retraction inside the object.
#[test]
fn off_park_exit() {
    let text = "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
                EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
                EXCLUDE_OBJECT_START NAME=a\nG1 X50 Y40 E1 F1800\nG1 E-1.5 F2400\nG28\nEXCLUDE_OBJECT_END NAME=a\n";
    let on = trace(&config(None), text, &[(7, "a")]);
    let off = trace(&no_correction(config(None)), text, &[(7, "a")]);
    assert!(e_only(&off.moves) < e_only(&on.moves));
    assert!((on.it.e - off.it.e).abs() < 1e-12);
}

/// An arc ends the stretch (both directions of the dropped E).
#[test]
fn off_arc_exit() {
    for (pre, inside, delta) in [
        ("", "G1 E-0.8 F2400\n", 0.8),
        ("G1 E-0.8 F2400\n", "G1 E0.8 F2400\n", -0.8),
    ] {
        let text = format!(
            "G28\nG90\nM83\nG1 Z1 F600\nG1 X10 Y10 F6000\n\
             EXCLUDE_OBJECT_DEFINE NAME=a\nEXCLUDE_OBJECT_DEFINE NAME=b\n\
             {pre}EXCLUDE_OBJECT_START NAME=a\nG1 X50 Y40 E1 F1800\n{inside}EXCLUDE_OBJECT_END NAME=a\n\
             G2 X60 Y40 I5 J0 E0.5 F1800\nG1 E0.8 F2400\nG1 X70 Y40 E1\n"
        );
        let k = if pre.is_empty() { 7 } else { 8 };
        let r = trace(&config(None), &text, &[]);
        let on = trace(&config(None), &text, &[(k, "a")]);
        let off = trace(&no_correction(config(None)), &text, &[(k, "a")]);
        assert!(
            (off.end_pose[3] - on.end_pose[3] - delta).abs() < 1e-9,
            "{delta}"
        );
        assert!((off.it.e - r.it.e).abs() < 1e-12);
    }
}
