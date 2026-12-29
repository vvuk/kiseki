// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measuring the tap's `sensitivity`, and saving it and the live Z offset
//! (`docs/eddy-probe.md` "Measuring the sensitivity", "Saving the live
//! offset").

#![allow(clippy::unwrap_used, clippy::panic)]

use crate::tap::{cfg, error, opts, start, tap};
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::{Machine, MachineError, State, TapSensitivity};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn measure(m: &Machine) -> Result<TapSensitivity, MachineError> {
    m.measure_tap_sensitivity(&mut |_| {})
}

/// The probe reads heights `by` mm too high.
fn drifted(by: f64, change: impl FnOnce(&mut TapConfig)) -> PrinterConfig {
    let mut c = cfg(change);
    let map = c.eddy_probe.as_mut().unwrap().calibration.as_mut().unwrap();
    map.coeffs[0] += by;
    c
}

#[test]
fn a_range_is_found_and_the_value_in_it_taps() {
    let (sim, m) = start(cfg(|_| {}), &opts());
    m.home(&[Axis::Z]).unwrap();
    sim.reset_min_nozzle_gap();
    let z = error(&sim, &m);
    let mut events = Vec::new();
    let r = m.measure_tap_sensitivity(&mut |e| events.push(e)).unwrap();
    println!("{r:?}, pressed {}", -sim.min_nozzle_gap());
    assert!(r.found.range.0 < r.found.recommended && r.found.recommended < r.found.range.1);
    assert!(r.found.press.1 > 0.0 && r.found.press.1 < 0.12);
    assert_eq!(r.touches, 5);
    assert!(r.free >= 8, "{}", r.free);
    // The descents went to `max-press` whatever the trigger would have done.
    assert!((0.24..0.27).contains(&-sim.min_nozzle_gap()));
    assert!((r.pressed - 0.25).abs() < 0.02, "{}", r.pressed);
    assert!((sim.nozzle_gap().unwrap() - 3.0).abs() < 0.05);
    // No reference, setting or probed height changed.
    assert_eq!(m.homed(), [true; 3]);
    assert!((error(&sim, &m) - z).abs() < 1e-6);
    assert!(events.windows(2).all(|w| w[1].index == w[0].index + 1));
    assert!(events.iter().all(|e| e.index <= e.total));

    let mut c = cfg(|t| t.sensitivity = r.found.recommended);
    c.axes[2].homing.as_mut().unwrap().random_distance = 0.0;
    let (sim, m) = start(c, &opts());
    tap(&m).unwrap();
    assert!(error(&sim, &m).abs() < 0.01);
}

/// The calculation takes longer than a heater waits for the host (2 s), and
/// than a device does before it takes the host for lost (5 s).
#[test]
fn a_slow_calculation_keeps_the_heater_on() {
    let (_sim, m) = start(cfg(|_| {}), &opts());
    m.home(&[Axis::Z]).unwrap();
    m.set_temperature("bed", 60.0).unwrap();
    m.sim_value_cost(Duration::from_millis(20));
    let clock = m.clock().clone();
    let mut last = clock.now();
    m.measure_tap_sensitivity(&mut |_| last = clock.now())
        .unwrap();
    let took = clock.elapsed(last);
    assert!(took > Duration::from_secs(6), "{took:?}");
    // Whatever the device found meanwhile has arrived.
    clock.sleep(Duration::from_secs(1));
    assert_eq!(m.status().state, State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    let bed = m.temperatures().into_iter().find(|h| h.name == "bed");
    assert_eq!(bed.unwrap().target, 60.0);
}

/// An abort is not left until the calculation is over.
#[test]
fn an_abort_ends_the_calculation() {
    let (_sim, m) = start(cfg(|_| {}), &opts());
    m.home(&[Axis::Z]).unwrap();
    // More than half a minute in all.
    m.sim_value_cost(Duration::from_millis(100));
    let clock = m.clock().clone();
    let t0 = clock.now();
    let last = AtomicU64::new(0);
    let since = || clock.elapsed(t0) - Duration::from_millis(last.load(Ordering::SeqCst));
    let e = std::thread::scope(|s| {
        let watch = clock
            .spawn_scoped(s, "watch", || {
                // No descent takes this long.
                for _ in 0..10_000 {
                    if since() > Duration::from_secs(10) {
                        return m.abort();
                    }
                    clock.sleep(Duration::from_millis(50));
                }
                panic!("the calculation never began");
            })
            .unwrap();
        let r = m.measure_tap_sensitivity(&mut |_| {
            last.store(clock.elapsed(t0).as_millis() as u64, Ordering::SeqCst);
        });
        let took = since();
        watch.join().unwrap();
        assert!(took < Duration::from_millis(10_500), "{took:?}");
        r.unwrap_err()
    });
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(e.to_string().contains("aborted"), "{e}");
}

/// What the coil reads wrongly does not decide how deep a touch goes: the
/// bed is looked for from above, and the touches count from the contact. Nor
/// does the setting measured.
#[test]
fn a_drifted_probe_presses_no_deeper() {
    for (by, hz) in [(0.0, 5000.0), (0.4, 800.0)] {
        let (sim, m) = start(drifted(by, |t| t.sensitivity = hz), &opts());
        m.home(&[Axis::Z]).unwrap();
        sim.reset_min_nozzle_gap();
        let r = measure(&m).unwrap();
        println!("{by}: {:?}, pressed {}", r.found, -sim.min_nozzle_gap());
        assert!(
            -sim.min_nozzle_gap() < 0.27,
            "{by}: {}",
            sim.min_nozzle_gap()
        );
    }
    // The bed lower than `max-press` below the reading is not reached.
    // Drifted after Z was homed, by more than 1 mm: no descent at all.
    for (by, hz, what, press) in [
        (-0.4, 0.0, "no contact down to", 0.0),
        // One gentle touch, and no drift that a tap would take.
        (0.6, 0.0, "above where the coil reads the bed", 0.15),
        (0.0, -14_000.0, "does not follow Z", 0.0),
    ] {
        let (sim, m) = start(drifted(by, |_| {}), &opts());
        m.home(&[Axis::Z]).unwrap();
        crate::eddy_correction::drift(&sim, hz);
        sim.reset_min_nozzle_gap();
        let e = measure(&m).unwrap_err();
        println!("{by} {hz}: {e}, pressed {}", -sim.min_nozzle_gap());
        assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
        assert!(e.to_string().contains(what), "{e}");
        assert!(-sim.min_nozzle_gap() < press, "{}", sim.min_nozzle_gap());
        assert!(sim.nozzle_gap().unwrap() > 1.5);
        assert_eq!(m.homed(), [true; 3]);
    }
}

#[test]
fn it_is_refused_with_nothing_moved() {
    let run = |c: PrinterConfig, homed: &[Axis], what: &str| {
        let (sim, m) = start(c, &opts());
        if !homed.is_empty() {
            m.home(homed).unwrap();
        }
        let before = sim.motor_steps();
        let e = measure(&m).unwrap_err();
        assert!(e.to_string().contains(what), "{what}: {e}");
        assert_eq!(sim.motor_steps(), before);
    };
    run(cfg(|_| {}), &[], "home X, Y and Z first");
    let mut c = cfg(|_| {});
    c.eddy_probe.as_mut().unwrap().tap = None;
    run(c, &[Axis::Z], "needs an `eddy-probe` with a `tap` block");
    run(
        cfg(|t| t.max_nozzle_temperature = 10.0),
        &[Axis::Z],
        "max-nozzle-temperature",
    );
}

/// A printer whose config is a file of its own, so that something can be
/// saved.
fn on_disk(name: &str) -> (std::path::PathBuf, PrinterConfig) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("kiseki-tap-save-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("printer.kdl");
    let text =
        std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap()
            .replace(
                "    home-trigger-height 2 ",
                "    tap { adjust 0.05; }\n    home-trigger-height 2 ",
            );
    std::fs::write(&file, text).unwrap();
    (file.clone(), load(&file))
}

fn load(file: &std::path::Path) -> PrinterConfig {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut c = PrinterConfig::load(
        file,
        &kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap();
    // The simulator's calibration, as the other tests have it.
    c.eddy_probe.as_mut().unwrap().calibration = cfg(|_| {}).eddy_probe.unwrap().calibration;
    c
}

/// The nozzle's height with G-code Z `z` and the live offset `offset`.
fn layer(sim: &SimPrinter, m: &Machine, z: f64, offset: f64) -> f64 {
    m.move_to([None, None, Some(z + offset)], 5.0).unwrap();
    m.wait_idle().unwrap();
    sim.nozzle_gap().unwrap()
}

#[test]
fn a_saved_offset_keeps_the_first_layers_height() {
    let (file, c) = on_disk("offset");
    let (sim, m) = start(c, &opts());
    for offset in [0.08, -0.17] {
        tap(&m).unwrap();
        let before = layer(&sim, &m, 0.3, offset);
        let steps = sim.motor_steps();
        let mesh_zero = m.eddy_probe_session().unwrap();
        let r = m.save_tap_offset(offset).unwrap();
        println!("{r:?}");
        assert!(r.shifted);
        // Nothing moved, and the same G-code Z without the offset is the
        // same height at once.
        assert_eq!(sim.motor_steps(), steps);
        assert!((m.status().position[2].unwrap() - 0.3).abs() < 0.003);
        assert!((layer(&sim, &m, 0.3, 0.0) - before).abs() < 0.003);
        assert_eq!(m.homed(), [true; 3]);
        // The correction counts from the new Z 0 as well.
        let (a, b) = (
            mesh_zero.correction.unwrap().offset(),
            m.eddy_probe_session().unwrap().correction.unwrap().offset(),
        );
        assert!((a - b - offset).abs() < 1e-9);
        // And after homing by tap again.
        tap(&m).unwrap();
        let after = layer(&sim, &m, 0.3, 0.0);
        println!("{offset}: {before} {after}");
        assert!((after - before).abs() < 0.004, "{before} {after}");
        // In the file: what the next start uses.
        let t = load(&file).eddy_probe.unwrap().tap.unwrap();
        assert_eq!(t.adjust, r.adjust.1);
        assert_eq!(t, m.config().eddy_probe.as_ref().unwrap().tap.unwrap());
    }
    // Saving the other setting keeps this one.
    m.save_tap_sensitivity(640.0).unwrap();
    let t = load(&file).eddy_probe.unwrap().tap.unwrap();
    assert_eq!(t.sensitivity, 640.0);
    assert!((t.adjust + 0.04).abs() < 1e-9, "{}", t.adjust);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn an_offset_is_saved_only_after_a_homing_tap() {
    let (file, c) = on_disk("refused");
    let (sim, m) = start(c, &opts());
    let refused = |offset: f64, what: &str| {
        let steps = sim.motor_steps();
        let e = m.save_tap_offset(offset).unwrap_err();
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert!(e.to_string().contains(what), "{what}: {e}");
        assert_eq!(sim.motor_steps(), steps);
        assert!(!kiseki_config::saved_data::path_for(&file).exists());
    };
    refused(0.1, "not last homed by tap");
    m.home(&[Axis::Z]).unwrap();
    refused(0.1, "not last homed by tap");
    tap(&m).unwrap();
    refused(0.0, "no live Z offset");
    refused(f64::NAN, "no live Z offset");
    refused(0.46, "at most 0.5 mm");
    m.home(&[Axis::Z]).unwrap();
    refused(0.1, "not last homed by tap");
    // With the motors released after the print there is no Z to move, but
    // the offset still belongs to that homing.
    tap(&m).unwrap();
    let before = layer(&sim, &m, 0.3, 0.1);
    m.disable().unwrap();
    assert!(!m.save_tap_offset(0.1).unwrap().shifted);
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    tap(&m).unwrap();
    let after = layer(&sim, &m, 0.3, 0.0);
    assert!((after - before).abs() < 0.004, "{before} {after}");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}
