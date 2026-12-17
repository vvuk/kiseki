// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Firmware retraction (`G10`/`G11`, `retraction` in the extruder) on the
//! simulated Ender 3 config, in virtual time: machine E and Z after each
//! command, idempotence, absolute and relative E, the z-hop with absolute
//! and relative Z moves, G92 and the G-code offset, where the state is
//! cleared, refusals (cold, over the Z limit, not configured), and a job
//! that ends with the same filament as its explicit-retraction twin.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{LoadOptions, PrinterConfig, RetractionConfig};
use kiseki_gcode::job::{Job, JobOptions, JobState};
use kiseki_gcode::{GcodeError, Interpreter};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineError, MachineOptions};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Retract 2 mm at 30 mm/s, unretract at 20 mm/s with 0.25 mm extra,
/// hop `hop` mm.
fn settings(hop: f64) -> RetractionConfig {
    RetractionConfig {
        length: 2.0,
        speed: 30.0,
        unretract_speed: 20.0,
        unretract_extra_length: 0.25,
        z_hop: hop,
    }
}

fn shipped() -> PrinterConfig {
    kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    )
}

fn config(r: Option<RetractionConfig>) -> PrinterConfig {
    let mut cfg = shipped();
    cfg.extruder.as_mut().unwrap().retraction = r;
    cfg
}

/// Enabled machine; `allow`: the cold-extrusion guard always passes.
fn up(cfg: &PrinterConfig, seed: u64, allow: bool) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(
        cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    if allow {
        m.set_extrusion_guard(std::sync::Arc::new(kiseki_machine::AllowExtrusion));
    }
    m.enable().unwrap();
    (m, sim)
}

fn down(m: Machine, sim: SimPrinter) {
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

fn run(it: &mut Interpreter, m: &Machine, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    it.run(m, text.as_bytes(), |s| out.push(s.to_string()))
        .unwrap();
    out
}

fn m114(it: &mut Interpreter, m: &Machine) -> String {
    run(it, m, "M114\n").pop().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Queued Z and E, machine frame.
fn ze(m: &Machine) -> (f64, f64) {
    let q = m.queued_pose().unwrap();
    (q[2], q[3])
}

/// After M400: the simulated E motor and the toolhead Z agree with the
/// queued pose.
fn physical(m: &Machine, sim: &SimPrinter) {
    let q = m.queued_pose().unwrap();
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    let espm = m.config().steppers[ei].steps_per_mm();
    assert_eq!(sim.motor_steps()[ei], (q[3] * espm).round() as i64, "{q:?}");
    assert!((sim.toolhead()[2] - q[2]).abs() < 1e-9, "{q:?}");
}

#[test]
fn absolute_e_with_hop_and_idempotence() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 11, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM82\nG92 E0\nG1 X30 E1\n",
    );
    let (_, e0) = ze(&m);
    run(&mut it, &m, "G10\nM400\n");
    let (z, e) = ze(&m);
    assert!(close(z, 1.4) && close(e, e0 - 2.0), "{z} {e}");
    physical(&m, &sim);
    assert!(it.retracted && close(it.hop, 0.4));
    // The G-code position is unchanged.
    assert_eq!(m114(&mut it, &m), "X:30.0000 Y:20.0000 Z:1.0000 E:1.0000");
    // A second G10 does nothing.
    let moves = it.moves;
    run(&mut it, &m, "G10\nM400\n");
    assert_eq!(it.moves, moves);
    assert_eq!(ze(&m), (z, e));
    run(&mut it, &m, "G11\nM400\n");
    let (z, e) = ze(&m);
    assert!(close(z, 1.0) && close(e, e0 + 0.25), "{z} {e}");
    physical(&m, &sim);
    assert!(!it.retracted && it.hop == 0.0);
    // A second G11 does nothing.
    let moves = it.moves;
    run(&mut it, &m, "G11\nM400\n");
    assert_eq!(it.moves, moves);
    assert_eq!(ze(&m), (z, e));
    // Absolute E goes on from the G-code E.
    run(&mut it, &m, "G1 X40 E2\nM400\n");
    let (_, e) = ze(&m);
    assert!(close(e, e0 + 1.25), "{e}");
    assert!(close(it.e, 2.0));
    physical(&m, &sim);
    assert_eq!(m114(&mut it, &m), "X:40.0000 Y:20.0000 Z:1.0000 E:2.0000");
    down(m, sim);
}

#[test]
fn relative_e_without_hop() {
    let cfg = config(Some(settings(0.0)));
    let (m, sim) = up(&cfg, 12, true);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM83\n");
    let (z0, e0) = ze(&m);
    run(
        &mut it,
        &m,
        "G1 X30 E1\nG10\nG1 X40\nG11\nG1 X50 E1\nG91\nG10\nG1 X5\nG11\nG90\nM400\n",
    );
    let (z, e) = ze(&m);
    // 1 - 2 + 2.25 + 1 - 2 + 2.25.
    assert!(close(e, e0 + 2.5), "{e}");
    assert!(close(z, z0), "{z}");
    assert!(close(it.e, 2.0), "{}", it.e);
    physical(&m, &sim);
    assert_eq!(m114(&mut it, &m), "X:55.0000 Y:20.0000 Z:1.0000 E:2.0000");
    down(m, sim);
}

/// While hopped an absolute Z move keeps the hop, a relative one adds to
/// it; M114 and G92 leave the hop out; G92 E keeps the retraction.
#[test]
fn z_moves_and_g92_while_hopped() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 13, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM82\nG92 E0\n",
    );
    let (_, e0) = ze(&m);
    run(&mut it, &m, "G10\nG1 Z2\nM400\n");
    assert!(close(ze(&m).0, 2.4));
    assert_eq!(m114(&mut it, &m), "X:20.0000 Y:20.0000 Z:2.0000 E:0.0000");
    run(&mut it, &m, "G91\nG1 Z0.5\nG90\nM400\n");
    assert!(close(ze(&m).0, 2.9));
    assert_eq!(m114(&mut it, &m), "X:20.0000 Y:20.0000 Z:2.5000 E:0.0000");
    run(&mut it, &m, "G92 Z5 E7\n");
    assert_eq!(m114(&mut it, &m), "X:20.0000 Y:20.0000 Z:5.0000 E:7.0000");
    assert!(it.retracted, "G92 E keeps the retraction");
    run(&mut it, &m, "G11\nM400\n");
    let (z, e) = ze(&m);
    assert!(close(z, 2.5) && close(e, e0 + 0.25), "{z} {e}");
    assert_eq!(m114(&mut it, &m), "X:20.0000 Y:20.0000 Z:5.0000 E:7.0000");
    run(&mut it, &m, "G1 Z6\nM400\n");
    assert!(close(ze(&m).0, 3.5));
    physical(&m, &sim);
    down(m, sim);
}

/// The live G-code offset and the hop add up; M114 shows neither.
#[test]
fn hop_with_the_gcode_offset() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 14, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nSET_GCODE_OFFSET Z=0.1\nG1 X25\nM400\n",
    );
    assert!(close(ze(&m).0, 1.1));
    run(&mut it, &m, "G10\nM400\n");
    assert!(close(ze(&m).0, 1.5));
    let s = m114(&mut it, &m);
    assert!(s.starts_with("X:25.0000 Y:20.0000 Z:1.0000"), "{s}");
    run(&mut it, &m, "G1 X30 Z1\nG11\nM400\n");
    assert!(close(ze(&m).0, 1.1), "{:?}", ze(&m));
    physical(&m, &sim);
    down(m, sim);
}

/// G28 Z forgets the hop (not the retraction); M84 forgets both.
#[test]
fn homing_and_release_clear_the_state() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 15, true);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 Z5 F600\nG1 X20 Y20 F6000\n");
    let (_, e0) = ze(&m);
    run(&mut it, &m, "G10\nG28 Z\nM400\n");
    assert!(it.retracted && it.hop == 0.0);
    let (zh, _) = ze(&m);
    run(&mut it, &m, "G11\nM400\n");
    let (z, e) = ze(&m);
    assert!(close(z, zh), "no lowering after homing: {z} vs {zh}");
    // Homing puts the queued E on the motor's step grid.
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    let step = 1.0 / m.config().steppers[ei].steps_per_mm();
    assert!((e - (e0 + 0.25)).abs() <= step, "{e}");
    // G28 X keeps the hop.
    run(&mut it, &m, "G10\nG28 X\nM400\n");
    assert!(it.retracted && close(it.hop, 0.4));
    run(&mut it, &m, "M84\n");
    assert!(!it.retracted && it.hop == 0.0);
    down(m, sim);
}

/// An idle release (`machine { idle-timeout }`) forgets the retraction
/// and the hop as `M84` does: the next command starts over.
#[test]
fn an_idle_release_clears_the_state_as_m84_does() {
    let mut cfg = config(Some(settings(0.4)));
    cfg.machine.idle_timeout = Some(std::time::Duration::from_secs(2));
    let (m, sim) = up(&cfg, 17, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z5 F600\nG1 X20 Y20 F6000\nG10\nM400\n",
    );
    assert!(it.retracted && close(it.hop, 0.4));
    m.clock().sleep(std::time::Duration::from_millis(2_200));
    assert!(m.status().idle_released_at.is_some());
    assert_eq!(m.state(), kiseki_machine::State::Configured);
    m114(&mut it, &m);
    assert!(
        !it.retracted && it.hop == 0.0,
        "{} {}",
        it.retracted,
        it.hop
    );
    down(m, sim);
}

/// A hop over the Z limit is refused after the retract: retracted, no
/// hop, G11 then only unretracts. A hop with Z unhomed is refused before
/// anything moves.
#[test]
fn hop_is_limit_checked_and_needs_z_homed() {
    let mut cfg = config(Some(settings(0.4)));
    cfg.axes[2].max = 6.0;
    let (m, sim) = up(&cfg, 16, true);
    let mut it = Interpreter::default();
    match it.run_line(&m, "G10", 1) {
        Err(GcodeError::Machine {
            source: MachineError::NotHomed { axes },
            ..
        }) => assert_eq!(axes, "Z"),
        r => panic!("{r:?}"),
    }
    assert!(!it.retracted);
    run(&mut it, &m, "G28\nG1 Z5.8 F600\nG1 X20 Y20 F6000\nM400\n");
    let (_, e0) = ze(&m);
    let r = it.run_line(&m, "G10", 2);
    assert!(matches!(r, Err(GcodeError::Machine { .. })), "{r:?}");
    run(&mut it, &m, "M400\n");
    let (z, e) = ze(&m);
    assert!(close(z, 5.8) && close(e, e0 - 2.0), "{z} {e}");
    assert!(it.retracted && it.hop == 0.0);
    run(&mut it, &m, "G11\nM400\n");
    let (z, e) = ze(&m);
    assert!(close(z, 5.8) && close(e, e0 + 0.25), "{z} {e}");
    physical(&m, &sim);
    down(m, sim);
}

/// The cold-extrusion guard refuses G10 like any extrude-only move.
#[test]
fn cold_retract_is_refused() {
    let cfg = config(Some(settings(0.0)));
    let (m, sim) = up(&cfg, 17, false);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 Z1 F600\nM400\n");
    let (z0, e0) = ze(&m);
    let why = match it.run_line(&m, "G10", 3) {
        Err(GcodeError::Machine { source, .. }) => source.to_string(),
        r => panic!("{r:?}"),
    };
    assert!(
        why.contains("cold extrusion") || why.contains("min-extrude"),
        "{why}"
    );
    assert!(!it.retracted);
    assert_eq!(ze(&m), (z0, e0));
    // Not retracted: G11 is a no-op, nothing to refuse.
    run(&mut it, &m, "G11\nM400\n");
    assert_eq!(ze(&m), (z0, e0));
    down(m, sim);
}

/// Without `retraction` G10 and G11 are refused, naming the setting.
#[test]
fn unconfigured_retraction_is_refused() {
    let cfg = config(None);
    let (m, sim) = up(&cfg, 18, true);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\n");
    for (n, l) in ["G10", "G11"].iter().enumerate() {
        match it.run_line(&m, l, n + 1) {
            Err(GcodeError::Machine {
                source: MachineError::Refused(why),
                ..
            }) => assert!(
                why.contains(l) && why.contains("not configured") && why.contains("retraction"),
                "{why}"
            ),
            r => panic!("{l}: {r:?}"),
        }
    }
    down(m, sim);
}

/// The shipped test-fixture config has a `retraction` block.
#[test]
fn shipped_fixture_config_has_retraction() {
    let r = shipped().extruder.unwrap().retraction.unwrap();
    assert_eq!(
        r,
        RetractionConfig {
            length: 5.0,
            speed: 35.0,
            unretract_speed: 35.0,
            unretract_extra_length: 0.0,
            z_hop: 0.0,
        }
    );
}

/// A two-layer job with G10/G11 (hop, a layer change while hopped, ends
/// retracted) moves the same filament as its twin with explicit G1 E
/// retractions; hops are not layers; the job end forgets the retraction.
#[test]
fn job_with_g10_g11_matches_explicit_retractions() {
    let body = |retract: &str, unretract: &str| -> String {
        format!(
            "G28\nG1 Z0.3 F600\nG1 X20 Y20 F6000\nM83\n\
             G1 X60 E2 F1800\n{retract}\nG1 X20 Y60 F6000\n{unretract}\n\
             G1 X60 Y60 E2 F1800\n{retract}\nG1 Z0.6 F600\nG1 X20 Y20 F6000\n{unretract}\n\
             G1 X60 E2 F1800\n{retract}\nM400\n"
        )
    };
    let fw = body("G10", "G11");
    let explicit = body("G1 E-2 F1800", "G1 E2.25 F1200");
    let mut res = Vec::new();
    for (seed, text) in [(21, fw), (22, explicit)] {
        let cfg = config(Some(settings(0.4)));
        let (m, sim) = up(&cfg, seed, true);
        let r = Job::from_text("t.gcode", text, JobOptions::default()).run(&m, |_| {});
        assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
        assert_eq!(r.status.done.layer, Some(2), "{:?}", r.status);
        assert!(!r.interpreter.retracted && r.interpreter.hop == 0.0);
        let q = m.queued_pose().unwrap();
        physical(&m, &sim);
        res.push(q);
        down(m, sim);
    }
    // 3 x 2 - 3 x 2 + 2 x 2.25.
    assert!(close(res[0][3], 4.5), "{:?}", res[0]);
    assert!(close(res[0][3], res[1][3]), "{res:?}");
    // The job ended retracted, hopped: Z 0.6 + 0.4 (left where it was).
    assert!(close(res[0][2], 1.0), "{:?}", res[0]);
    assert!(close(res[1][2], 0.6), "{:?}", res[1]);
}

/// Extruder motor steps and toolhead Z of the simulated printer.
fn motors(m: &Machine, sim: &SimPrinter) -> (i64, f64) {
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    (sim.motor_steps()[ei], sim.toolhead()[2])
}

/// The Z of M114.
fn m114_z(it: &mut Interpreter, m: &Machine) -> f64 {
    let s = m114(it, m);
    let z = s.split_whitespace().find_map(|w| w.strip_prefix("Z:"));
    z.unwrap().parse().unwrap()
}

/// Review finding 1: a queued `G10` dropped by a clean queue stop (an
/// abort during an idle dwell; the machine stays Ready) is forgotten, so
/// the next `G11` neither lowers Z by a hop that never ran nor pushes
/// filament that was never pulled back. `via_interpreter`: the stop is
/// reported to the interpreter's next command (`M400`); otherwise it is
/// taken by a direct machine call (as a front end's own wait would) and
/// the interpreter never sees the error.
fn dropped_g10(seed: u64, via_interpreter: bool) {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, seed, true);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM400\n");
    let (e0, z0) = motors(&m, &sim);
    assert!((z0 - 1.0).abs() < 1e-9, "{z0}");
    let mz0 = m114_z(&mut it, &m);
    it.run_line(&m, "G4 P30000", 1).unwrap();
    it.run_line(&m, "G10", 2).unwrap();
    assert!(it.retracted && it.hop == 0.4);
    m.clock().sleep(std::time::Duration::from_secs(2));
    m.abort();
    if via_interpreter {
        let r = it.run_line(&m, "M400", 3);
        assert!(
            matches!(&r, Err(GcodeError::Machine { source: MachineError::Thermal(s), .. }) if s.contains("dropped")),
            "{r:?}"
        );
    } else {
        let r = m.wait_idle();
        assert!(matches!(&r, Err(MachineError::Thermal(_))), "{r:?}");
    }
    m.clear_abort_after_command();
    // Nothing of the G10 ran; M114 shows the real Z (after a stop the
    // queued pose is read back from the motors: within a microstep).
    assert_eq!(motors(&m, &sim), (e0, z0));
    let z = m114_z(&mut it, &m);
    assert!((z - mz0).abs() < 0.0025, "{z} {mz0}");
    assert!(!it.retracted && it.hop == 0.0);
    run(&mut it, &m, "G11\nM400\n");
    let (e1, z1) = motors(&m, &sim);
    assert!(z1 >= z0 - 1e-9, "G11 lowered Z from {z0} to {z1}");
    assert!(e1 <= e0, "G11 pushed filament: {e0} -> {e1}");
    // The frame is intact: G1 Z goes where it says, and G10/G11 work again.
    run(&mut it, &m, "G1 Z2 F600\nG10\nG11\nM400\n");
    let (e2, z2) = motors(&m, &sim);
    assert!((z2 - 2.0).abs() < 1e-9, "{z2}");
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    let espm = m.config().steppers[ei].steps_per_mm();
    assert_eq!(e2 - e1, (0.25 * espm).round() as i64);
    physical(&m, &sim);
    down(m, sim);
}

#[test]
fn dropped_g10_is_forgotten_reported_to_the_interpreter() {
    dropped_g10(38, true);
}

#[test]
fn dropped_g10_is_forgotten_reported_elsewhere() {
    dropped_g10(39, false);
}

/// The other direction: a queued `G11` dropped by a clean queue stop
/// leaves the filament retracted and Z hopped. The state is forgotten
/// too (fail safe: Z is above the logical Z, a later G11 does nothing);
/// the next absolute `G1 Z` goes to the commanded height.
#[test]
fn dropped_g11_never_lowers_later() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 40, true);
    let mut it = Interpreter::default();
    run(&mut it, &m, "G28\nG1 Z1 F600\nG1 X20 Y20 F6000\nM400\n");
    let mz0 = m114_z(&mut it, &m);
    run(&mut it, &m, "G10\nM400\n");
    let (e0, z0) = motors(&m, &sim);
    assert!((z0 - 1.4).abs() < 1e-9, "{z0}");
    it.run_line(&m, "G4 P30000", 1).unwrap();
    it.run_line(&m, "G11", 2).unwrap();
    m.clock().sleep(std::time::Duration::from_secs(2));
    m.abort();
    assert!(it.run_line(&m, "M400", 3).is_err());
    m.clear_abort_after_command();
    assert_eq!(motors(&m, &sim), (e0, z0));
    assert!(!it.retracted && it.hop == 0.0);
    // M114 shows where the nozzle is (the forgotten hop included).
    let z = m114_z(&mut it, &m);
    assert!((z - (mz0 + 0.4)).abs() < 0.0025, "{z} {mz0}");
    run(&mut it, &m, "G11\nM400\n");
    assert_eq!(motors(&m, &sim), (e0, z0));
    run(&mut it, &m, "G1 Z1 F600\nM400\n");
    assert!((motors(&m, &sim).1 - 1.0).abs() < 1e-9);
    down(m, sim);
}

/// Review finding 3: a Z valid unhopped but over the limit while hopped is
/// refused (nothing queued, state unchanged) with an error naming the
/// commanded Z, the hop and the resulting machine Z.
#[test]
fn z_limit_while_hopped_names_the_hop() {
    let mut cfg = config(Some(settings(0.4)));
    cfg.axes[2].max = 6.0;
    let (m, sim) = up(&cfg, 41, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z5 F600\nG1 X20 Y20 F6000\nG10\nM400\n",
    );
    let before = ze(&m);
    for (n, l, want) in [
        (
            1,
            "G1 Z5.8",
            "machine Z 6.200 with the 0.4 mm z-hop of G10 included",
        ),
        (
            2,
            "G91\nG1 Z0.8",
            "machine Z 6.200 with the 0.4 mm z-hop of G10 included",
        ),
    ] {
        let mut lines = l.lines().collect::<Vec<_>>();
        let last = lines.pop().unwrap();
        for x in lines {
            it.run_line(&m, x, n).unwrap();
        }
        match it.run_line(&m, last, n) {
            Err(GcodeError::Machine {
                source: MachineError::Refused(why),
                ..
            }) => assert!(
                why.contains(want) && why.contains("0..6") && why.contains("G11"),
                "{why}"
            ),
            r => panic!("{l}: {r:?}"),
        }
        assert_eq!(ze(&m), before);
        assert!(it.retracted && it.hop == 0.4);
    }
    // K-428: the hop is named only when it is the cause. Below the
    // minimum, or over the maximum even without the hop, the refusal is
    // the plain limit error; under a G92 offset the machine Z is given
    // with the hop included (not as G-code Z plus the hop).
    run(&mut it, &m, "G90\n");
    for l in ["G1 Z-1", "G1 Z10"] {
        match it.run_line(&m, l, 3) {
            Err(GcodeError::Machine {
                source: e @ MachineError::OutOfLimits { .. },
                ..
            }) => assert!(!e.to_string().contains("hop"), "{l}: {e}"),
            r => panic!("{l}: {r:?}"),
        }
        assert_eq!(ze(&m), before, "{l}");
    }
    // G-code Z 4 is machine Z 5.4 (the hopped height) after G92 Z4.
    run(&mut it, &m, "G92 Z4\n");
    match it.run_line(&m, "G1 Z4.7", 4) {
        Err(GcodeError::Machine {
            source: MachineError::Refused(why),
            ..
        }) => assert!(
            why.contains("machine Z 6.100 with the 0.4 mm z-hop of G10 included")
                && why.contains("0..6"),
            "{why}"
        ),
        r => panic!("G92: {r:?}"),
    }
    assert_eq!(ze(&m), before);
    run(&mut it, &m, "G92 Z5\n");
    // Without the hop the same Z is fine.
    run(&mut it, &m, "G90\nG11\nG1 Z5.8 F600\nM400\n");
    assert!(close(ze(&m).0, 5.8));
    down(m, sim);
}

/// Review finding 2: `G10`/`G11` are known commands, so neither `warn` nor
/// `ignore=G10,G11` skips them; without a `retraction` block a job stops
/// at the first one with an error that says both ways out.
#[test]
fn unconfigured_retraction_stops_a_job_under_every_policy() {
    let cfg = config(None);
    for (seed, pol) in [
        (42, kiseki_gcode::UnknownPolicy::Warn),
        (
            43,
            kiseki_gcode::UnknownPolicy::Ignore(vec!["G10".into(), "G11".into()]),
        ),
    ] {
        let (m, sim) = up(&cfg, seed, true);
        let o = JobOptions {
            unknown: pol.clone(),
            ..JobOptions::default()
        };
        let r = Job::from_text("t.gcode", "G28\nG1 Z1 F600\nG10\nG11\n".into(), o).run(&m, |_| {});
        match &r.status.state {
            JobState::Failed(why) => assert!(
                why.contains("line 3")
                    && why.contains("G10")
                    && why.contains("add `retraction")
                    && why.contains("turn firmware retraction off in the slicer")
                    && why.contains("ignore="),
                "{pol:?}: {why}"
            ),
            s => panic!("{pol:?}: {s:?}"),
        }
        down(m, sim);
    }
}

/// Swept fraction of a half circle around `c` from `s` to `p`.
fn half_turn_fraction(c: [f64; 2], s: [f64; 2], p: [f64; 2], cw: bool) -> f64 {
    let (a, b) = ([s[0] - c[0], s[1] - c[1]], [p[0] - c[0], p[1] - c[1]]);
    let ang = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
    let mut swept = if cw { -ang } else { ang };
    if swept < 0.0 {
        swept += std::f64::consts::TAU;
    }
    swept / std::f64::consts::PI
}

/// One half-circle arc of radius 20 around `c` from `s` to `e`, while
/// the toolhead runs it: every sample away from both ends has the Z of
/// `z(fraction)` (machine frame; within a Z step and the chord's
/// straightness), and the arc ends at `z(1)`. Returns the number of
/// mid-arc samples.
fn follow_arc(
    m: &Machine,
    sim: &SimPrinter,
    (c, s, e, cw): ([f64; 2], [f64; 2], [f64; 2], bool),
    z: &dyn Fn(f64) -> f64,
) -> usize {
    let mut mid = 0;
    for _ in 0..20_000 {
        let p = sim.toolhead();
        let xy = [p[0], p[1]];
        let d = |q: [f64; 2]| (q[0] - xy[0]).hypot(q[1] - xy[1]);
        if d(e) < 1e-6 && (p[2] - z(1.0)).abs() < 1e-9 {
            m.wait_idle().unwrap();
            return mid;
        }
        if d(s) > 2.0 && d(e) > 2.0 {
            let want = z(half_turn_fraction(c, s, xy, cw));
            assert!(
                (p[2] - want).abs() < 0.01,
                "{p:?}: Z {} wanted {want}",
                p[2]
            );
            mid += 1;
        }
        m.clock().sleep(std::time::Duration::from_millis(20));
    }
    panic!("the arc never ended at Z {}: {:?}", z(1.0), sim.toolhead());
}

/// G2 and G3 while hopped, from the console, each without Z, with an
/// absolute Z and with a relative Z (a helix): without Z the arc stays at
/// the hopped height; with Z it ends at the commanded Z plus the hop and
/// runs on the hopped helix in between (sampled mid-arc on the simulated
/// toolhead). M114 shows the logical Z throughout, and G11 then lowers by
/// exactly the hop.
#[test]
fn arcs_while_hopped_from_the_console() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 53, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X50 Y100 F6000\nG10\nM400\n",
    );
    assert!((sim.toolhead()[2] - 1.4).abs() < 1e-9);
    let (c, l, r) = ([70.0, 100.0], [50.0, 100.0], [90.0, 100.0]);
    // (lines, clockwise, logical Z from, to)
    let cases: [(&[&str], bool, f64, f64); 6] = [
        (&["G2 X90 Y100 I20 J0 F300"], true, 1.0, 1.0),
        (&["G3 X50 Y100 I-20 J0 Z2"], false, 1.0, 2.0),
        (&["G91", "G2 X40 Y0 I20 J0 Z0.5", "G90"], true, 2.0, 2.5),
        (&["G3 X50 Y100 I-20 J0"], false, 2.5, 2.5),
        (&["G2 X90 Y100 I20 J0 Z1.5"], true, 2.5, 1.5),
        (&["G91", "G3 X-40 Y0 I-20 J0 Z0.5", "G90"], false, 1.5, 2.0),
    ];
    let mut at = l;
    for (n, (lines, cw, z0, z1)) in cases.into_iter().enumerate() {
        let to = if at == l { r } else { l };
        for line in lines {
            it.run_line(&m, line, n + 1).unwrap();
        }
        let mid = follow_arc(&m, &sim, (c, at, to, cw), &|f| z0 + (z1 - z0) * f + 0.4);
        assert!(mid > 20, "{lines:?}: {mid} samples");
        assert_eq!(
            m114(&mut it, &m),
            format!("X:{:.4} Y:100.0000 Z:{z1:.4} E:0.0000", to[0]),
            "{lines:?}"
        );
        assert!(it.retracted && it.hop == 0.4);
        at = to;
    }
    run(&mut it, &m, "G11\nM400\n");
    assert!(
        (sim.toolhead()[2] - 2.0).abs() < 1e-9,
        "{:?}",
        sim.toolhead()
    );
    assert!(m114(&mut it, &m).contains("Z:2.0000"));
    physical(&m, &sim);
    down(m, sim);
}

/// A job with travel arcs while hopped (no Z, absolute Z, relative Z) and
/// extruding arcs between G10/G11: the chords the job runner steps carry
/// the hop (the queued Z on every status callback during an arc is on the
/// hopped helix), and the filament and final Z equal the same job with
/// explicit G1 E retractions.
#[test]
fn arcs_in_a_job_while_hopped_match_explicit_retractions() {
    let body = |r: &str, u: &str| -> String {
        format!(
            "G28\nG1 Z1 F600\nG1 X50 Y100 F6000\nM83\nG1 X50 Y90 E1 F1800\nG1 X50 Y100 E1\n\
             {r}\nG2 X90 Y100 I20 J0 F1200\nG3 X50 Y100 I-20 J0 Z2\nG91\nG2 X40 Y0 I20 J0 Z0.5\nG90\n\
             {u}\nG3 X50 Y100 I-20 J0 E3\n{r}\nG2 X90 Y100 I20 J0 Z1.5\n{u}\nG1 X90 Y90 E1\nM400\n"
        )
    };
    let (c, l, rt) = ([70.0, 100.0], [50.0, 100.0], [90.0, 100.0]);
    // line -> (start, end, clockwise, logical Z from, to)
    let arcs = [
        (8, (l, rt, true, 1.0, 1.0)),
        (9, (rt, l, false, 1.0, 2.0)),
        (11, (l, rt, true, 2.0, 2.5)),
        (16, (l, rt, true, 2.5, 1.5)),
    ];
    let mut res = Vec::new();
    for (seed, text, hop) in [
        (54, body("G10", "G11"), 0.4),
        (55, body("G1 E-2 F1800", "G1 E2.25 F1200"), 0.0),
    ] {
        let cfg = config(Some(settings(0.4)));
        let (m, sim) = up(&cfg, seed, true);
        let o = JobOptions {
            status_interval: std::time::Duration::from_millis(10),
            ..JobOptions::default()
        };
        let mut seen = [0usize; 4];
        let r = Job::from_text("t.gcode", text, o).run(&m, |s| {
            let Some(k) = arcs.iter().position(|a| a.0 == s.read.lines) else {
                return;
            };
            let (s0, e0, cw, z0, z1) = arcs[k].1;
            let q = m.queued_pose().unwrap();
            let xy = [q[0], q[1]];
            let d = |p: [f64; 2]| (p[0] - xy[0]).hypot(p[1] - xy[1]);
            if d(s0) > 0.5 && d(e0) > 0.5 {
                let f = half_turn_fraction(c, s0, xy, cw);
                let want = z0 + (z1 - z0) * f + hop;
                // The queued chord ends lie on the helix (chord ends only).
                assert!(
                    (q[2] - want).abs() < 1e-6,
                    "line {}: {q:?} wanted Z {want}",
                    s.read.lines
                );
                seen[k] += 1;
            }
        });
        assert_eq!(r.status.state, JobState::Done, "{:?}", r.output);
        assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
        assert!(!r.interpreter.retracted && r.interpreter.hop == 0.0);
        physical(&m, &sim);
        res.push(m.queued_pose().unwrap());
        down(m, sim);
    }
    // 1 + 1 - 2 + 2.25 + 3 - 2 + 2.25 + 1.
    assert!(close(res[0][3], 6.5), "{:?}", res[0]);
    assert!(close(res[0][3], res[1][3]), "{res:?}");
    assert!(close(res[0][2], 1.5) && close(res[1][2], 1.5), "{res:?}");
}

/// An arc that is inside the Z limit unhopped but outside it with the hop
/// is refused before any chord is queued (nothing moves, F, E, the move
/// count and the state are unchanged), with the hop named, for an
/// absolute and a relative Z; without Z, and after G11, it runs.
#[test]
fn hopped_arc_over_the_z_limit_is_refused_before_anything_is_queued() {
    let mut cfg = config(Some(settings(0.4)));
    cfg.axes[2].max = 6.0;
    let (m, sim) = up(&cfg, 56, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z5 F600\nG1 X50 Y100 F6000\nG10\nM400\n",
    );
    let before = (m.queued_pose().unwrap(), it.moves, it.feed, it.e);
    for (n, l, want) in [
        (
            1,
            "G2 X90 Y100 I20 J0 Z5.8 F300",
            "machine Z 6.200 with the 0.4 mm z-hop of G10 included",
        ),
        (
            2,
            "G91\nG3 X40 Y0 I20 J0 Z0.8 F300",
            "machine Z 6.200 with the 0.4 mm z-hop of G10 included",
        ),
    ] {
        let mut lines = l.lines().collect::<Vec<_>>();
        let last = lines.pop().unwrap();
        for x in lines {
            it.run_line(&m, x, n).unwrap();
        }
        match it.run_line(&m, last, n) {
            Err(GcodeError::Machine {
                source: MachineError::Refused(why),
                ..
            }) => assert!(
                why.contains(want) && why.contains("0..6") && why.contains("G11"),
                "{why}"
            ),
            r => panic!("{l}: {r:?}"),
        }
        run(&mut it, &m, "M400\n");
        assert_eq!(
            (m.queued_pose().unwrap(), it.moves, it.feed, it.e),
            before,
            "{l}"
        );
        assert!(it.retracted && it.hop == 0.4);
    }
    // Without Z the arc stays at the hopped height; after G11 the same Z is fine.
    run(&mut it, &m, "G90\nG2 X90 Y100 I20 J0 F3000\nM400\n");
    assert!(close(ze(&m).0, 5.4));
    run(&mut it, &m, "G11\nG2 X50 Y100 I-20 J0 Z5.8\nM400\n");
    assert!(close(ze(&m).0, 5.8));
    physical(&m, &sim);
    down(m, sim);
}

/// An abort while the chords of an arc run, after a G10 with a hop: the
/// machine faults and the queued motion is dropped. Once recovered
/// (directly, not with M999, which clears the state itself), the next
/// command finds the drop: G11 neither lowers Z nor pushes filament.
#[test]
fn abort_during_an_arc_after_g10_then_g11_does_nothing() {
    let cfg = config(Some(settings(0.4)));
    let (m, sim) = up(&cfg, 57, true);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X50 Y100 F6000\nG10\nM400\n",
    );
    // The arc's chords block the caller until most of it has run: the
    // abort comes from another thread, 3 s into the 12 s arc.
    let clk = m.clock().clone();
    let m = std::sync::Arc::new(m);
    let aborter = {
        let (m, clk2) = (m.clone(), clk.clone());
        clk.spawn("aborter", move || {
            clk2.sleep(std::time::Duration::from_secs(3));
            m.abort();
        })
        .unwrap()
    };
    let r = it.run_line(&m, "G2 X90 Y100 I20 J0 Z2 F300", 1);
    aborter.join().unwrap();
    assert!(r.is_err(), "{r:?}");
    let stop = sim.toolhead();
    assert!(
        stop[0] > 52.0 && stop[0] < 88.0 && stop[2] > 1.4,
        "{stop:?}"
    );
    m.clear_abort_after_command();
    m.recover().unwrap();
    m.enable().unwrap();
    let at = motors(&m, &sim);
    run(&mut it, &m, "G11\nM400\n");
    assert!(!it.retracted && it.hop == 0.0);
    assert_eq!(motors(&m, &sim), at, "G11 moved after the dropped arc");
    let m = std::sync::Arc::into_inner(m).unwrap();
    down(m, sim);
}
