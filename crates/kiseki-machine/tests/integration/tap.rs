// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Homing Z by tap end to end on the simulator, in virtual time
//! (`docs/eddy-probe.md` "Tap"): the contact becomes Z 0, and everything
//! that looks like a contact and is none is refused with the nozzle back up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::{SimEddyProbeFault, SimEddyProbeSpec, SimNozzleContact};
use std::time::Duration;

pub(crate) const BED_Z: f64 = 0.37;
pub(crate) const SPOT: (f64, f64) = (117.5, 117.5);

pub(crate) fn cfg(change: impl FnOnce(&mut TapConfig)) -> PrinterConfig {
    let mut c = config("ender3-skr-mini-test-fixture.kdl");
    let mut t = TapConfig::default();
    change(&mut t);
    c.eddy_probe.as_mut().unwrap().tap = Some(t);
    c
}

pub(crate) fn opts() -> SimOptions {
    let mut so = sim_opts([30.0, 25.0, 8.0]);
    so.bed_z = BED_Z;
    so.eddy_probe_spec = Some(SimEddyProbeSpec {
        contact: Some(SimNozzleContact::default()),
        ..Default::default()
    });
    so
}

pub(crate) fn start(cfg: PrinterConfig, so: &SimOptions) -> (SimPrinter, Machine) {
    let (sim, links) = SimPrinter::spawn(&cfg, so).unwrap();
    let mo = MachineOptions {
        tap_seed: Some(7),
        ..Default::default()
    };
    let m = Machine::start(cfg, links, mo).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    (sim, m)
}

pub(crate) fn tap(m: &Machine) -> Result<Vec<HomingReport>, MachineError> {
    m.home_tap(&mut false)
}

/// The Z shown less the nozzle's true height.
pub(crate) fn error(sim: &SimPrinter, m: &Machine) -> f64 {
    m.status().position[2].unwrap() - sim.nozzle_gap().unwrap()
}

/// A tap that has to fail with the machine Ready, every axis homed as before
/// and the nozzle back up. The message, and how far the nozzle was pressed.
fn refused(c: PrinterConfig, so: &SimOptions) -> (String, f64) {
    let (sim, m) = start(c, so);
    m.home(&[Axis::Z]).unwrap();
    let was = error(&sim, &m);
    m.take_motor_events();
    sim.reset_min_nozzle_gap();
    let e = tap(&m).unwrap_err();
    assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
    assert_eq!(m.homed(), [true; 3]);
    assert_eq!(m.take_motor_events(), []);
    // Z 0 is where it was.
    assert!((error(&sim, &m) - was).abs() < 0.006, "{was}");
    assert!(sim.nozzle_gap().unwrap() > 2.0, "{:?}", sim.nozzle_gap());
    (e.to_string(), -sim.min_nozzle_gap())
}

#[test]
fn the_contact_becomes_z_0() {
    for (contact, lo, hi) in [
        (SimNozzleContact::default(), -0.006, 0.006),
        (
            SimNozzleContact {
                share: 0.2,
                knee_mm: 0.05,
            },
            -0.01,
            0.04,
        ),
    ] {
        let mut so = opts();
        so.eddy_probe_spec.as_mut().unwrap().contact = Some(contact);
        let (sim, m) = start(cfg(|_| {}), &so);
        // Z is not homed: by scan first.
        let r = tap(&m).unwrap();
        println!("{contact:?}: {:?}, error {}", r[1].notes, error(&sim, &m));
        assert_eq!(r.len(), 2);
        assert_eq!(m.homed(), [true; 3]);
        assert!((lo..hi).contains(&error(&sim, &m)), "{}", error(&sim, &m));
        assert!(sim.min_nozzle_gap() > -0.25, "{}", sim.min_nozzle_gap());
        // It ends at the start height, over the spot.
        let at = sim.toolhead();
        assert!((at[0] - SPOT.0).hypot(at[1] - SPOT.1) < 0.02, "{at:?}");
        assert!((sim.nozzle_gap().unwrap() - 3.0).abs() < 0.05);
        // Homed: the second run taps at once.
        assert_eq!(tap(&m).unwrap().len(), 1);
    }
}

/// The probe on another device than the Z motors: the host relays the stop,
/// and the readings are placed through two clocks. Losing the probe's device
/// on the way down stops Z by the keepalive.
#[test]
fn a_tap_with_the_probe_on_its_own_device() {
    let relayed = || {
        let mut c = config("ender3-skr-mini-eddy.kdl");
        c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
        c
    };
    let c = relayed();
    let probe = c.eddy_probe.as_ref().unwrap().device;
    assert_ne!(probe, 0);
    let (sim, m) = start(c, &opts());
    tap(&m).unwrap();
    println!("error {}, {}", error(&sim, &m), sim.min_nozzle_gap());
    assert!(error(&sim, &m).abs() < 0.01, "{}", error(&sim, &m));
    assert!(sim.min_nozzle_gap() > -0.2, "{}", sim.min_nozzle_gap());

    let (r, pressed, state) = during(1.0, relayed(), |s, _| s.unplug_device(probe));
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    assert!(matches!(state, State::Faulted(_)), "{state:?}");
    assert!(pressed < -0.5, "went on to {pressed}");
}

/// A sensor that reads wrong by more than any mesh: the tap sets it right,
/// and `adjust` is added.
#[test]
fn a_drifted_sensor_does_not_move_the_tapped_zero() {
    let mut c = cfg(|t| t.adjust = 0.05);
    let map = c.eddy_probe.as_mut().unwrap().calibration.as_mut().unwrap();
    // Heights read 0.1 mm too high.
    map.coeffs[0] += 0.1;
    let (sim, m) = start(c, &opts());
    m.home(&[Axis::Z]).unwrap();
    assert!((error(&sim, &m) - 0.1).abs() < 0.02, "{}", error(&sim, &m));
    tap(&m).unwrap();
    assert!(
        (error(&sim, &m) + 0.05).abs() < 0.008,
        "{}",
        error(&sim, &m)
    );
}

/// A large `adjust` puts Z 0 off the contact. The next tap still expects the
/// contact where it is, and the correction takes no `adjust` for drift.
#[test]
fn a_tap_after_a_tap_knows_a_large_adjust() {
    for adjust in [0.5, -0.5] {
        let (sim, m) = start(cfg(|t| t.adjust = adjust), &opts());
        for run in ["after a homing by scan", "after a tap"] {
            sim.reset_min_nozzle_gap();
            tap(&m).unwrap();
            let (e, low) = (error(&sim, &m), sim.min_nozzle_gap());
            println!("{adjust} {run}: error {e}, pressed {}", -low);
            assert!((e + adjust).abs() < 0.008, "{adjust} {run}: {e}");
            assert!((-0.2..0.0).contains(&low), "{adjust} {run}: {low}");
        }
    }
}

/// All taps of a run touch one point of the disc, and the mesh is zero
/// there on a sloping bed.
#[test]
fn the_mesh_is_zero_at_the_tapped_point() {
    let mut c = cfg(|_| {});
    c.axes[2].homing.as_mut().unwrap().random_distance = 5.0;
    // The coil beside the nozzle: homing by scan puts the coil at SPOT.
    c.eddy_probe.as_mut().unwrap().offset = (15.0, 0.0);
    let spot = (SPOT.0 - 15.0, SPOT.1);
    let mut so = opts();
    so.bed_tilt = [-0.004 * SPOT.0, 0.004, 0.0];
    let (sim, m) = start(c, &so);
    tap(&m).unwrap();
    let at = sim.toolhead();
    let far = (at[0] - spot.0).hypot(at[1] - spot.1);
    assert!((0.1..5.01).contains(&far), "{far}");
    assert!(error(&sim, &m).abs() < 0.01, "{}", error(&sim, &m));
    let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    assert!(
        (mesh.reference.0 - at[0]).abs() < 0.02,
        "{:?}",
        mesh.reference
    );
    assert!(
        (mesh.reference.1 - at[1]).abs() < 0.02,
        "{:?}",
        mesh.reference
    );
    // A scan homing goes back to the config's spot.
    m.home(&[]).unwrap();
    let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    assert_eq!(mesh.reference, spot);
}

/// The trigger fires in free air (a sensitivity below the noise), and play
/// in the Z drive makes the lift look like one off the bed.
#[test]
fn a_trigger_in_free_air_is_refused_with_any_lash() {
    for lash in [0.0, 0.02, 0.05, 0.1] {
        let mut so = opts();
        so.z_lash = lash;
        so.eddy_probe_spec.as_mut().unwrap().noise_hz = 40.0;
        let (why, pressed) = refused(cfg(|t| t.sensitivity = 20.0), &so);
        println!("lash {lash}: {why}, {pressed}");
        assert!(pressed < -0.5, "fired at {pressed}");
        assert!(why.contains("no contact"), "{why}");
        if lash >= 0.05 {
            assert!(why.contains("the descent shows no contact"), "{why}");
        }
    }
}

/// Play up to 0.05 mm does not spoil a real contact; it adds to the height.
#[test]
fn a_contact_is_found_with_lash() {
    let mut so = opts();
    so.z_lash = 0.03;
    let (sim, m) = start(cfg(|_| {}), &so);
    tap(&m).unwrap();
    assert!(error(&sim, &m).abs() < 0.04, "{}", error(&sim, &m));
}

/// The bed is lower under the nozzle than the coil says: the descent ends
/// above it, and slowing down is no contact.
#[test]
fn a_descent_that_ends_above_the_bed_finds_nothing() {
    let mut c = cfg(|_| {});
    let map = c.eddy_probe.as_mut().unwrap().calibration.as_mut().unwrap();
    map.coeffs[0] -= 0.35;
    let (why, pressed) = refused(c, &opts());
    println!("{why}, {pressed}");
    assert!(why.contains("no contact down to"), "{why}");
    assert!((-0.15..-0.05).contains(&pressed), "{pressed}");
}

/// A trigger that never fires: Z stops `max-press` below the bed.
#[test]
fn max_press_bounds_the_descent() {
    let (why, pressed) = refused(cfg(|t| t.sensitivity = 10_000.0), &opts());
    assert!(why.contains("no contact down to"), "{why}");
    assert!((0.2..0.27).contains(&pressed), "{pressed}");
}

/// Each failed tap leaves one line, which tells a descent that never reached
/// the bed from one that pressed and one that the trigger ended.
#[test]
fn a_failed_tap_leaves_its_reason_and_its_descent() {
    let mut above = cfg(|_| {});
    let map = above.eddy_probe.as_mut().unwrap();
    map.calibration.as_mut().unwrap().coeffs[0] -= 0.35;
    let deaf = cfg(|t| t.sensitivity = 10_000.0);
    for (c, pressed) in [(above, false), (deaf, true)] {
        let (sim, m) = start(c, &opts());
        m.home(&[Axis::Z]).unwrap();
        m.take_warnings();
        sim.reset_min_nozzle_gap();
        // By how much the shown Z is off the true height.
        let off = error(&sim, &m);
        tap(&m).unwrap_err();
        let w = m.take_warnings();
        println!("{w:?}");
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].starts_with("homing Z by tap failed: "), "{w:?}");
        assert!(w[0].contains("no contact down to"), "{w:?}");
        assert!(w[0].contains("contact expected at Z"), "{w:?}");
        let low = w[0].split_once("lowest Z").unwrap().1;
        let low: f64 = low.split_once(',').unwrap().0.parse().unwrap();
        let gap = low - off;
        assert!((gap - sim.min_nozzle_gap()).abs() < 0.01, "{gap}: {w:?}");
        assert_eq!(gap < 0.0, pressed, "{w:?}");
        if pressed {
            assert!(w[0].ends_with("the trigger did not fire"), "{w:?}");
        }
        // Another command that taps, too.
        m.probe(&ProbeRequest {
            x: None,
            y: None,
            method: Some(ProbeMethod::Tap),
        })
        .unwrap_err();
        let w = m.take_warnings();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].starts_with("probe failed: "), "{w:?}");
    }
    // A trigger in free air, with the Z at which it fired.
    let mut so = opts();
    so.eddy_probe_spec.as_mut().unwrap().noise_hz = 40.0;
    let (_sim, m) = start(cfg(|t| t.sensitivity = 20.0), &so);
    m.home(&[Axis::Z]).unwrap();
    m.take_warnings();
    tap(&m).unwrap_err();
    let w = m.take_warnings();
    println!("{w:?}");
    assert_eq!(w.len(), 1, "{w:?}");
    let fired = w[0].split_once("the trigger fired at Z").unwrap().1;
    assert!(fired.parse::<f64>().unwrap() > 0.5, "{w:?}");
}

/// Z was not homed before the command, so a tap that fails after its scan
/// leaves it so. X and Y stay homed.
#[test]
fn a_failed_tap_leaves_an_unhomed_z_unhomed() {
    let (_sim, m) = start(cfg(|t| t.sensitivity = 10_000.0), &opts());
    let e = tap(&m).unwrap_err().to_string();
    assert!(e.contains("Z is not homed"), "{e}");
    assert_eq!(m.homed(), [true, true, false]);
}

#[test]
fn refusals_before_anything_moves() {
    let check = |c: PrinterConfig, says: &str| {
        let (sim, m) = start(c, &opts());
        let was = sim.toolhead();
        let mut moved = false;
        let e = m.home_tap(&mut moved).unwrap_err();
        assert!(matches!(e, MachineError::Refused(_)), "{e:?}");
        assert!(e.to_string().contains(says), "{says}: {e}");
        assert!(!moved);
        assert_eq!(sim.toolhead(), was);
        assert_eq!(m.homed(), [true, true, false]);
    };
    let rate = |r: f64, khz: u16| {
        let mut c = cfg(|_| {});
        let p = c.eddy_probe.as_mut().unwrap();
        (p.sample_rate, p.i2c_khz) = (r, khz);
        // The calibration does not depend on the rate here.
        p.calibration.as_mut().unwrap().settings = p.settings();
        c
    };
    // Slower than the nominal poll, not than the longest one.
    check(rate(490.0, 100), "readings are lost");
    check(rate(1500.0, 400), "conversions a second");
    check(cfg(|t| t.sensitivity = 1e9), "`sensitivity`");
    let mut none = cfg(|_| {});
    none.eddy_probe.as_mut().unwrap().tap = None;
    check(none, "`tap` block");
    // A limit below the room's temperature stands for a hot nozzle.
    check(
        cfg(|t| t.max_nozzle_temperature = 10.0),
        "max-nozzle-temperature",
    );

    let (_, m) = start(cfg(|_| {}), &opts());
    m.set_temperature("hotend", 200.0).unwrap();
    let e = tap(&m).unwrap_err();
    assert!(e.to_string().contains("target 200 C"), "{e}");
}

/// Run `then` when the nozzle's gap falls to `gap` during a tap.
fn during(
    gap: f64,
    c: PrinterConfig,
    then: impl FnOnce(&SimPrinter, &Machine) + Send,
) -> (Result<Vec<HomingReport>, MachineError>, f64, State) {
    let (sim, m) = start(c, &opts());
    m.home(&[Axis::Z]).unwrap();
    sim.reset_min_nozzle_gap();
    let r = watched(&sim, &m, gap, then);
    (r, -sim.min_nozzle_gap(), m.state())
}

/// A tap, with `then` run when the nozzle's gap falls to `gap`.
fn watched(
    sim: &SimPrinter,
    m: &Machine,
    gap: f64,
    then: impl FnOnce(&SimPrinter, &Machine) + Send,
) -> Result<Vec<HomingReport>, MachineError> {
    let clock = m.clock().clone();
    std::thread::scope(|s| {
        let watch = clock
            .spawn_scoped(s, "watch", || {
                for _ in 0..60_000 {
                    if sim.nozzle_gap().unwrap() <= gap {
                        then(sim, m);
                        return;
                    }
                    clock.sleep(Duration::from_millis(1));
                }
                panic!("the nozzle never got to {gap}");
            })
            .unwrap();
        let r = tap(m);
        watch.join().unwrap();
        r
    })
}

/// In free air and while pressed: Z goes no lower than `max-press`, and the
/// machine faults.
#[test]
fn an_abort_a_failed_sensor_and_a_silent_one_stop_the_tap() {
    let fault = |f: SimEddyProbeFault| {
        move |s: &SimPrinter, _: &Machine| s.eddy_probe().unwrap().lock().unwrap().fault = f
    };
    for gap in [1.0, -0.01] {
        // Never fires, so the nozzle is pressed for as long as it can be.
        let c = || cfg(|t| t.sensitivity = 10_000.0);
        for (what, r) in [
            ("abort", during(gap, c(), |_, m| m.abort())),
            (
                "emergency stop",
                during(gap, c(), |_, m| m.emergency_stop("test")),
            ),
            ("bus", during(gap, c(), fault(SimEddyProbeFault::Bus))),
            ("host loss", during(gap, c(), |s, _| s.unplug_device(0))),
            ("silent", during(gap, c(), fault(SimEddyProbeFault::Silent))),
        ] {
            let (r, pressed, state) = r;
            assert!(
                matches!(r, Err(MachineError::Faulted(_))),
                "{what} at {gap}: {r:?}"
            );
            assert!(matches!(state, State::Faulted(_)), "{what}: {state:?}");
            println!("{what} at {gap}: {pressed:.3}");
            assert!(pressed < 0.27, "{what} at {gap}: pressed {pressed}");
            // With one device the move runs on to its end, `max-press`.
            if gap > 0.5 && what != "host loss" {
                assert!(pressed < -0.5, "{what}: went on to {pressed}");
            }
        }
    }
}

/// One reading lost on the way down passes the device's time limit, and the
/// step it leaves in the signal can fire the trigger above the bed, the more
/// so with a low `sensitivity`. The tap then gives the right height or none.
/// One tap a run, so that no other tap can hide a wrong one.
fn a_lost_reading(lash: f64) {
    let (mut early, mut good) = (0, 0);
    for (sensitivity, gap) in [
        (800.0, 0.2),
        (800.0, 0.03),
        (150.0, 0.5),
        (150.0, 0.1),
        (150.0, 0.04),
        (150.0, 0.0),
    ] {
        let c = cfg(|t| {
            t.sensitivity = sensitivity;
            (t.samples, t.max_samples) = (1, 1);
        });
        let mut so = opts();
        so.z_lash = lash;
        let (sim, m) = start(c, &so);
        m.home(&[Axis::Z]).unwrap();
        sim.reset_min_nozzle_gap();
        let chip = sim.eddy_probe().unwrap();
        let r = watched(&sim, &m, gap, |_, _| chip.lock().unwrap().lose = 1);
        assert_eq!(chip.lock().unwrap().lose, 0, "no reading was lost");
        let pressed = -sim.min_nozzle_gap();
        println!("lash {lash}, {sensitivity} Hz, lost at {gap}: pressed {pressed:.3}, {r:?}");
        assert!(pressed < 0.27, "{pressed}");
        match r {
            Ok(_) => {
                good += 1;
                assert!(error(&sim, &m).abs() < 0.006, "{}", error(&sim, &m));
            }
            Err(e) => {
                assert!(matches!(e, MachineError::Homing { .. }), "{e:?}");
                assert_eq!(m.homed(), [true; 3]);
                early += u32::from(pressed < 0.0);
            }
        }
    }
    assert!(good > 0 && early > 0, "{good} good, {early} above the bed");
}

#[test]
fn a_reading_lost_on_the_way_down_gives_no_wrong_height() {
    a_lost_reading(0.0);
}

#[test]
fn a_reading_lost_on_the_way_down_gives_no_wrong_height_with_lash() {
    a_lost_reading(0.05);
}
