// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The job runner steps arcs with [`Interpreter::arc_begin`] and
//! [`Interpreter::arc_step`], not through [`Interpreter::execute`] and its
//! motion-drop check. These tests drive those two calls as the runner
//! does, on the simulated Ender 3 in virtual time. In each one a drop is
//! reported to another caller (as a front end's own wait would take it),
//! so the interpreter never sees the error.
use crate::{Interpreter, arc::Centre};
use kiseki_config::{LoadOptions, PrinterConfig, RetractionConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::{Machine, MachineError, MachineOptions};
use std::time::Duration;

fn up(seed: u64) -> (Machine, SimPrinter) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cfg = kiseki_machine::sim::with_model_calibration(
        PrinterConfig::load(
            root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
            &LoadOptions {
                board_dirs: Vec::new(),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    cfg.extruder.as_mut().unwrap().retraction = Some(RetractionConfig {
        length: 2.0,
        speed: 30.0,
        unretract_speed: 20.0,
        unretract_extra_length: 0.25,
        z_hop: 0.4,
    });
    let (sim, links) = SimPrinter::spawn(
        &cfg,
        &SimOptions {
            clock: Some(kiseki_time::World::new(seed)),
            start: Some([30.0, 30.0, 4.0]),
            ..SimOptions::default()
        },
    )
    .unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    m.set_extrusion_guard(std::sync::Arc::new(kiseki_machine::AllowExtrusion));
    m.enable().unwrap();
    (m, sim)
}

fn run(it: &mut Interpreter, m: &Machine, text: &str) {
    it.run(m, text.as_bytes(), |_| {}).unwrap();
}

/// A clean queue stop (an abort during a 30 s dwell queued directly),
/// its error taken by a direct machine call: the interpreter is not told.
fn drop_reported_elsewhere(m: &Machine) {
    let before = m.motion_drops();
    m.queue_dwell(Duration::from_secs(30)).unwrap();
    m.clock().sleep(Duration::from_secs(2));
    m.abort();
    let r = m.wait_idle();
    assert!(matches!(&r, Err(MachineError::Thermal(_))), "{r:?}");
    m.clear_abort_after_command();
    assert_ne!(m.motion_drops(), before);
}

/// A drop just before an arc (after the G10 ran): `arc_begin` forgets the
/// retraction state, so the chords of an absolute-Z arc go to the
/// commanded Z, not Z plus a stale hop, and a later G11 lowers nothing.
#[test]
fn a_drop_before_a_runner_arc_forgets_the_hop() {
    let (m, sim) = up(51);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X50 Y100 F6000\nG10\nM400\n",
    );
    assert!(it.retracted && it.hop == 0.4);
    assert!((sim.toolhead()[2] - 1.4).abs() < 1e-9);
    drop_reported_elsewhere(&m);
    let mut arc = it
        .arc_begin(
            &m,
            [Some(90.0), Some(100.0), Some(2.0)],
            None,
            Some(1200.0),
            Centre::Offset(20.0, 0.0),
            true,
        )
        .unwrap();
    assert!(!it.retracted && it.hop == 0.0);
    while it.arc_step(&m, &mut arc).unwrap() {}
    m.wait_idle().unwrap();
    let p = sim.toolhead();
    assert!((p[2] - 2.0).abs() < 1e-9, "{p:?}");
    run(&mut it, &m, "G11\nM400\n");
    assert!((sim.toolhead()[2] - 2.0).abs() < 1e-9);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// A drop between two chords (the runner serves console lines there):
/// the next chord is computed without the stale hop, the arc still ends
/// at the commanded Z, and a later G11 lowers nothing.
#[test]
fn a_drop_between_runner_chords_forgets_the_hop() {
    let (m, sim) = up(52);
    let mut it = Interpreter::default();
    run(
        &mut it,
        &m,
        "G28\nG1 Z1 F600\nG1 X50 Y100 F6000\nG10\nM400\n",
    );
    let mut arc = it
        .arc_begin(
            &m,
            [Some(90.0), Some(100.0), Some(2.0)],
            None,
            Some(1200.0),
            Centre::Offset(20.0, 0.0),
            true,
        )
        .unwrap();
    // Hopped while the first chords are computed.
    for _ in 0..5 {
        assert!(it.arc_step(&m, &mut arc).unwrap());
    }
    assert_eq!(it.hop, 0.4);
    m.wait_idle().unwrap();
    let z5 = sim.toolhead()[2];
    drop_reported_elsewhere(&m);
    // Every chord queued after the drop, the first one included, is at
    // the unhopped helix height (logical Z 1 -> 2 over n chords).
    let n = arc.chords.len();
    for k in 6..=n {
        let more = it.arc_step(&m, &mut arc).unwrap();
        assert_eq!(more, k < n);
        let z = m.queued_pose().unwrap()[2];
        let want = 1.0 + k as f64 / n as f64;
        assert!((z - want).abs() < 1e-9, "chord {k} Z {z} wanted {want}");
    }
    assert!(!it.retracted && it.hop == 0.0);
    m.wait_idle().unwrap();
    let p = sim.toolhead();
    assert!(z5 > 1.4 && (p[2] - 2.0).abs() < 1e-9, "{z5} {p:?}");
    run(&mut it, &m, "G11\nM400\n");
    assert!((sim.toolhead()[2] - 2.0).abs() < 1e-9);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
