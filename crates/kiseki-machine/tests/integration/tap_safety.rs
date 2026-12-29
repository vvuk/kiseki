// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How far a tap may press the nozzle into the bed, and what is left when it
//! is cut short, on the simulator in virtual time (`docs/eddy-probe.md`
//! "Tap"): a coil that freezes, a signal that stands still above the bed,
//! play and a soft bed while the sensitivity is measured, and a nozzle left
//! on the bed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::eddy_correction::drift;
use crate::tap::{cfg, error, opts, start, tap};
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::{SimEddyProbeFault, SimNozzleContact};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// `max-press` and what a fit may be off.
const PRESS: f64 = 0.26;

/// The three ways to a tap.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    Homing,
    Probe,
    Sensitivity,
}
const ALL: [By; 3] = [By::Homing, By::Probe, By::Sensitivity];

impl By {
    fn run(self, m: &Machine) -> Result<(), MachineError> {
        match self {
            Self::Homing => tap(m).map(|_| ()),
            Self::Probe => probe(m).map(|_| ()),
            Self::Sensitivity => m.measure_tap_sensitivity(&mut |_| {}).map(|_| ()),
        }
    }
}

fn probe(m: &Machine) -> Result<PointProbe, MachineError> {
    m.probe(&ProbeRequest {
        x: None,
        y: None,
        method: Some(ProbeMethod::Tap),
    })
}

fn freeze(sim: &SimPrinter) {
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Stuck;
}

/// The probe reads heights `by` mm too high.
fn misread(by: f64) -> PrinterConfig {
    let mut c = cfg(|_| {});
    let map = c.eddy_probe.as_mut().unwrap().calibration.as_mut().unwrap();
    map.coeffs[0] += by;
    c
}

/// Homed by scan, with the deepest press counted from here.
fn homed(c: PrinterConfig, change: impl FnOnce(&mut SimOptions)) -> (SimPrinter, Machine) {
    let mut so = opts();
    change(&mut so);
    let (sim, m) = start(c, &so);
    m.home(&[Axis::Z]).unwrap();
    sim.reset_min_nozzle_gap();
    (sim, m)
}

/// Run `f`, and `then` once `when` holds for the nozzle's gap.
pub(crate) fn on<R>(
    sim: &SimPrinter,
    m: &Machine,
    mut when: impl FnMut(f64) -> bool + Send,
    then: impl FnOnce(&SimPrinter, &Machine) + Send,
    f: impl FnOnce() -> R,
) -> R {
    let clock = m.clock().clone();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = clock
            .spawn_scoped(s, "watch", || {
                for _ in 0..600_000 {
                    if when(sim.nozzle_gap().unwrap()) {
                        then(sim, m);
                        return true;
                    }
                    if done.load(Ordering::SeqCst) {
                        return false;
                    }
                    clock.sleep(Duration::from_millis(1));
                }
                false
            })
            .unwrap();
        let r = f();
        done.store(true, Ordering::SeqCst);
        assert!(watch.join().unwrap(), "it never happened");
        r
    })
}

/// A coil that froze at any height before the command: nothing is touched.
fn frozen_before(by: By) {
    for z in [1.6, 2.0, 2.5, 3.0, 3.3, 3.5, 3.9, 4.5] {
        let (sim, m) = homed(cfg(|_| {}), |_| {});
        m.move_to([None, None, Some(z)], 5.0).unwrap();
        m.wait_idle().unwrap();
        freeze(&sim);
        m.clock().sleep(Duration::from_millis(50));
        sim.reset_min_nozzle_gap();
        let e = by.run(&m).unwrap_err().to_string();
        let gap = sim.min_nozzle_gap();
        println!("{by:?} frozen at {z}: least gap {gap:.3}, {e}");
        assert!(e.contains("does not follow Z"), "{by:?} {z}: {e}");
        assert!(gap > 1.4, "{by:?} {z}: down to {gap}");
    }
}

#[test]
fn a_frozen_coil_stops_a_homing_tap_above_the_bed() {
    frozen_before(By::Homing);
}

#[test]
fn a_frozen_coil_stops_a_probing_tap_above_the_bed() {
    frozen_before(By::Probe);
}

#[test]
fn a_frozen_coil_stops_the_sensitivity_above_the_bed() {
    frozen_before(By::Sensitivity);
}

/// It freezes during the run, at the first time the nozzle gets that low:
/// before the proof nothing is touched, after it `max-press` bounds it.
#[test]
fn a_coil_that_freezes_during_a_run_presses_no_deeper_than_max_press() {
    for by in ALL {
        for gap in [2.9, 2.5, 2.4, 2.0, 1.0, 0.2, 0.0, -0.04] {
            let (sim, m) = homed(cfg(|_| {}), |_| {});
            m.move_to([None, None, Some(3.4)], 5.0).unwrap();
            m.wait_idle().unwrap();
            let r = on(&sim, &m, |g| g <= gap, |s, _| freeze(s), || by.run(&m));
            let pressed = -sim.min_nozzle_gap();
            println!(
                "{by:?} frozen at {gap}: pressed {pressed:.3}, {:?}",
                r.as_ref().err()
            );
            assert!(r.is_err(), "{by:?} {gap}");
            assert!(pressed < PRESS, "{by:?} {gap}: pressed {pressed}");
        }
    }
}

/// Frozen on the way up from a touch in a mesh. After the last touch of a
/// point the next point is not touched; before it the next tap of the same
/// point ends at `max-press`.
#[test]
fn a_coil_that_freezes_between_two_touches_of_a_mesh() {
    for (touches, gap, most) in [(6, 2.95, 0.1), (6, 2.6, 0.1), (4, 2.6, PRESS)] {
        let (sim, m) = homed(cfg(|_| {}), |_| {});
        tap(&m).unwrap();
        sim.reset_min_nozzle_gap();
        let (mut n, mut was) = (0, 9.0);
        let when = move |g: f64| {
            n += usize::from(was > 0.0 && g <= 0.0);
            was = g;
            n >= touches && g >= gap
        };
        let area = Some(((60.0, 60.0), (100.0, 100.0)));
        let r = on(
            &sim,
            &m,
            when,
            |s, _| freeze(s),
            || m.bed_mesh_calibrate_with(area, Some(MeshMethod::Tap), &mut |_| {}),
        );
        let pressed = -sim.min_nozzle_gap();
        let e = r.unwrap_err();
        println!("after touch {touches} at {gap}: pressed {pressed:.3}, {e}");
        assert!(pressed < most, "{pressed}");
        assert_eq!(m.homed(), [true; 3]);
        assert!(sim.nozzle_gap().unwrap() > 2.0);
    }
}

/// The coil's signal stands still over `wide` mm from `from` above the bed.
fn band(sim: &SimPrinter, from: f64, wide: f64) {
    let chip = sim.eddy_probe().unwrap();
    let mut chip = chip.lock().unwrap();
    let real = chip.height.take().unwrap();
    chip.height = Some(std::sync::Arc::new(move || {
        let h = real();
        if h >= from && h <= from + wide {
            from + wide
        } else {
            h
        }
    }));
}

/// What looks like the bed but lies higher than drift explains is refused:
/// 0.5 mm in general, 0.2 mm with a correction in force. Lower, it cannot be
/// told from a drifted coil.
#[test]
fn a_false_contact_is_refused_unless_drift_explains_it() {
    const SAYS: &str = "above where the coil reads the bed";
    for (corrected, from, passes) in [
        (false, 0.4, false),
        (false, 0.3, true),
        (true, 0.4, false),
        (true, 0.2, false),
        (true, 0.1, false),
        (true, 0.05, true),
    ] {
        let (sim, m) = homed(cfg(|_| {}), |_| {});
        if corrected {
            tap(&m).unwrap();
        }
        band(&sim, from, 0.12);
        let r = probe(&m);
        println!("corrected {corrected}, from {from}: {r:?}");
        match r {
            Ok(p) => assert!(passes && (p.z - from - 0.12).abs() < 0.01, "{from}: {p:?}"),
            Err(e) => assert!(!passes && e.to_string().contains(SAYS), "{from}: {e}"),
        }
    }
    let (sim, m) = homed(cfg(|_| {}), |_| {});
    band(&sim, 0.4, 0.12);
    let e = tap(&m).unwrap_err().to_string();
    assert!(e.contains(SAYS), "{e}");
    assert_eq!(m.homed(), [true; 3]);
}

/// A second homing tap finds what the coil drifted since the first, also
/// more than a correction in force would leave.
#[test]
fn a_homing_tap_takes_a_drift_since_the_last_one() {
    let (sim, m) = homed(cfg(|_| {}), |_| {});
    tap(&m).unwrap();
    drift(&sim, -3500.0);
    tap(&m).unwrap();
    assert!(error(&sim, &m).abs() < 0.01, "{}", error(&sim, &m));
}

/// A coil that drifted to read the bed too high by more than about 0.1 mm:
/// the first tap does not reach a contact, and says why.
#[test]
fn a_drift_that_reads_the_bed_too_high_is_named() {
    for (hz, works) in [(1000.0, true), (1500.0, false), (2500.0, false)] {
        let (sim, m) = start(cfg(|_| {}), &opts());
        drift(&sim, hz);
        let r = tap(&m);
        assert_eq!(r.is_ok(), works, "{hz}: {r:?}");
        if let Err(e) = r {
            let e = e.to_string();
            for part in [
                "no contact down to",
                "`max-press` to 0.5 mm",
                "ks eddy start",
            ] {
                assert!(e.contains(part), "{part}: {e}");
            }
        }
    }
}

/// Play in the Z drive and a bed that gives way, with a coil that reads the
/// bed too low: the search stops at the first signs, not at its lowest end.
#[test]
fn the_search_for_the_bed_ends_at_an_unclear_touch() {
    for by in [0.0, 0.6] {
        for lash in [0.07, 0.1] {
            let (sim, m) = homed(misread(by), |so| so.z_lash = lash);
            let e = By::Sensitivity.run(&m).unwrap_err().to_string();
            let pressed = -sim.min_nozzle_gap();
            println!("lash {lash}, misread {by}: pressed {pressed:.3}, {e}");
            assert!(e.contains("play in the Z drive"), "{e}");
            assert!(pressed < 0.0, "pressed {pressed}");
        }
        let (sim, m) = homed(misread(by), |so| {
            so.eddy_probe_spec.as_mut().unwrap().contact = Some(SimNozzleContact {
                share: 0.85,
                knee_mm: 0.05,
            });
        });
        let e = By::Sensitivity.run(&m).unwrap_err().to_string();
        let pressed = -sim.min_nozzle_gap();
        println!("soft, misread {by}: pressed {pressed:.3}, {e}");
        assert!(e.contains("gives way"), "{e}");
        assert!(pressed < 0.25, "pressed {pressed}");
    }
}

/// A bed that yields a little at every touch: found out as soon as the
/// contacts lie too far apart, not after the last.
#[test]
fn touches_that_creep_down_end_the_measurement() {
    let (sim, m) = homed(cfg(|_| {}), |_| {});
    let (mut found, mut touches) = (false, 0);
    let e = m
        .measure_tap_sensitivity(&mut |_| {
            // Descents that pressed: the one that found the bed, and the
            // touches after it.
            let pressed = sim.min_nozzle_gap() < -0.01;
            if pressed && found {
                touches += 1;
                sim.set_bed_tilt([0.015 * f64::from(touches), 0.0, 0.0]);
            }
            found |= pressed;
            sim.reset_min_nozzle_gap();
        })
        .unwrap_err()
        .to_string();
    println!("{touches} touches: {e}");
    assert!(e.contains("the contacts of 3 touches"), "{e}");
}

/// A trigger that never fires: the tap presses to its planned end, fails and
/// goes back up. Nothing was cut short, so no error says that the nozzle may
/// be on the bed.
#[test]
fn a_tap_that_fails_and_lifts_does_not_say_the_nozzle_is_on_the_bed() {
    // The sensitivity's measurement does not use the configured one.
    for by in [By::Homing, By::Probe] {
        let (sim, m) = homed(cfg(|t| t.sensitivity = 10_000.0), |_| {});
        let e = by.run(&m).unwrap_err().to_string();
        let (pressed, gap) = (-sim.min_nozzle_gap(), sim.nozzle_gap().unwrap());
        println!("{by:?}: pressed {pressed:.3}, now {gap:.3} above, {e}");
        assert!(pressed > 0.0, "{by:?}: it never touched");
        assert!(gap > 1.0, "{by:?}: not lifted, {gap}");
        assert!(!e.contains("may be on the bed"), "{by:?}: {e}");
    }
}

/// How far the toolhead goes in X and Y while the nozzle is on the bed,
/// during `f`, and how far Z had gone up when X or Y began to move.
fn dragged<R>(sim: &SimPrinter, m: &Machine, f: impl FnOnce() -> R) -> (R, f64, f64) {
    let clock = m.clock().clone();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = clock
            .spawn_scoped(s, "watch", || {
                let from = sim.toolhead();
                let (mut far, mut up) = (0.0f64, None);
                for _ in 0..600_000 {
                    if done.load(Ordering::SeqCst) {
                        break;
                    }
                    let t = sim.toolhead();
                    let off = (t[0] - from[0]).hypot(t[1] - from[1]);
                    if sim.nozzle_gap().unwrap() < 0.0 {
                        far = far.max(off);
                    }
                    if off > 0.0 {
                        up.get_or_insert(t[2] - from[2]);
                    }
                    clock.sleep(Duration::from_millis(5));
                }
                (far, up.expect("X and Y moved"))
            })
            .unwrap();
        let r = f();
        done.store(true, Ordering::SeqCst);
        let (far, up) = watch.join().unwrap();
        (r, far, up)
    })
}

type Stop = (&'static str, fn(&Machine));

/// A tap cut short with the nozzle on the bed, a recover, and all axes
/// homed: the default hop of Z comes before X and Y, also with the motors
/// released meanwhile.
fn left_on_the_bed(by: By) {
    let stops: [Stop; 2] = [
        ("abort", |m| m.abort()),
        ("emergency stop", |m| m.emergency_stop("test")),
    ];
    for (what, stop) in stops {
        for released in [false, true] {
            let never = cfg(|t| t.sensitivity = 10_000.0);
            let (sim, m) = homed(never, |_| {});
            let r = on(&sim, &m, |g| g <= -0.1, |_, m| stop(m), || by.run(&m));
            let e = r.unwrap_err().to_string();
            println!("{by:?} {what}: {e}");
            assert!(
                e.contains("home all axes, which lifts it first (with a Z `hop` of 0"),
                "{e}"
            );
            m.recover().unwrap();
            if released {
                m.disable().unwrap();
            }
            m.enable().unwrap();
            assert!(sim.nozzle_gap().unwrap() < -0.05);
            let (r, far, up) = dragged(&sim, &m, || m.home(&[]));
            r.unwrap();
            println!("  dragged {far} mm, Z up {up} mm before X and Y");
            assert_eq!(far, 0.0, "dragged");
            assert!(up > 4.99, "{up}");
        }
    }
}

#[test]
fn a_nozzle_left_on_the_bed_by_a_homing_tap_is_not_dragged() {
    left_on_the_bed(By::Homing);
}

#[test]
fn a_nozzle_left_on_the_bed_by_a_probing_tap_is_not_dragged() {
    left_on_the_bed(By::Probe);
}

#[test]
fn a_nozzle_left_on_the_bed_by_the_sensitivity_is_not_dragged() {
    left_on_the_bed(By::Sensitivity);
}

/// The probe on the printer's one board, or on a board of its own.
fn board(own: bool) -> PrinterConfig {
    let plain = cfg(|_| {});
    if !own {
        return plain;
    }
    let mut c = crate::common::config("ender3-skr-mini-eddy.kdl");
    c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
    c.bed_mesh = plain.bed_mesh;
    c
}

/// Something goes wrong at the third touch of a mesh or of the sensitivity's
/// measurement, just above the bed, in contact and on the way up: an error,
/// nothing moves afterwards, and no press deeper than `max-press`.
fn trouble(own: bool, mesh: bool, some: std::ops::Range<usize>) {
    type Do = fn(&SimPrinter, &Machine);
    let ways: [(&str, Do); 6] = [
        ("abort", |_, m| m.abort()),
        ("emergency stop", |_, m| m.emergency_stop("test")),
        ("bus", |s, _| {
            s.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Bus;
        }),
        ("silent", |s, _| {
            s.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Silent;
        }),
        ("motors' board lost", |s, _| s.unplug_device(0)),
        ("probe's board lost", |s, m| {
            s.unplug_device(m.config().eddy_probe.as_ref().unwrap().device);
        }),
    ];
    for (what, act) in ways.into_iter().skip(some.start).take(some.len()) {
        // With a board of its own once: every case is a whole run.
        let cases = [(-0.03, false), (-0.03, true), (0.05, false)];
        for (gap, up) in cases.into_iter().take(if own { 1 } else { 3 }) {
            let (sim, m) = homed(board(own), |_| {});
            let (mut touches, mut was, mut low) = (0, 9.0, false);
            let when = move |g: f64| {
                touches += u32::from(was > 0.0 && g <= 0.0);
                let rising = g > was;
                was = g;
                low |= touches >= 3 && g < -0.035;
                match (up, gap > 0.0) {
                    (true, _) => low && rising && g >= gap,
                    (_, true) => touches >= 2 && !rising && g <= gap,
                    _ => touches >= 3 && g <= gap,
                }
            };
            let r = on(&sim, &m, when, act, || {
                if mesh {
                    let area = Some(((60.0, 60.0), (100.0, 100.0)));
                    m.bed_mesh_calibrate_with(area, Some(MeshMethod::Tap), &mut |_| {})
                        .map(|_| ())
                } else {
                    By::Sensitivity.run(&m)
                }
            });
            let at = sim.toolhead();
            m.clock().sleep(Duration::from_secs(1));
            let pressed = -sim.min_nozzle_gap();
            let e = r.expect_err(what).to_string();
            println!("{what} at {gap}, up {up}: pressed {pressed:.3}, {e}");
            assert_eq!(sim.toolhead(), at, "{what}: it moves on");
            assert!(pressed < PRESS, "{what}: pressed {pressed}");
            // Whatever left the nozzle down says what to do.
            if sim.nozzle_gap().unwrap() < 0.0 {
                assert!(e.contains("home all axes"), "{what}: {e}");
            }
        }
    }
}

#[test]
fn trouble_in_a_mesh_ends_it() {
    trouble(false, true, 0..5);
}

#[test]
fn trouble_in_a_mesh_with_the_probe_on_its_own_board_ends_it() {
    trouble(true, true, 3..6);
}

#[test]
fn trouble_in_the_sensitivity_ends_it() {
    trouble(false, false, 2..5);
}

#[test]
fn trouble_in_the_sensitivity_with_the_probe_on_its_own_board_ends_it() {
    trouble(true, false, 3..6);
}

/// Delay on the link that makes the clock model too poor for a move.
pub(crate) fn jitter(sim: &SimPrinter, ms: u64) {
    for (a, b) in (0..8).map_while(|d| sim.jitter(d)) {
        a.set(Duration::from_millis(ms));
        b.set(Duration::from_millis(ms));
    }
}

/// `run` with a link that turns bad `from` mm above the bed: the lift is
/// refused with the machine Ready. Nothing stays homed, so X cannot drag the
/// nozzle, and homing all axes lifts it first.
pub(crate) fn cannot_lift(
    what: &str,
    sim: &SimPrinter,
    m: &Machine,
    from: f64,
    run: impl FnOnce(&Machine) -> Result<(), MachineError>,
) {
    let r = on(sim, m, |g| g < from, |s, _| jitter(s, 12), || run(m));
    let e = r.unwrap_err().to_string();
    println!("{what}: {e}");
    assert_eq!(m.state(), State::Ready, "{what}");
    assert_eq!(e.matches("may be on the bed").count(), 1, "{what}: {e}");
    assert!(!e.contains("stay"), "{what}: {e}");
    assert!(sim.nozzle_gap().unwrap() < -0.1, "{what}");
    assert_eq!(m.homed(), [false; 3], "{what}");
    jitter(sim, 0);
    m.clock().sleep(Duration::from_secs(5));
    let steps = sim.motor_steps();
    m.move_to([Some(60.0), None, None], 100.0).unwrap_err();
    assert_eq!(sim.motor_steps(), steps, "{what}");
    let (r, far, up) = dragged(sim, m, || m.home(&[]));
    r.unwrap();
    assert_eq!(far, 0.0, "{what}: dragged");
    assert!(
        up > 0.99 * m.config().axis(Axis::Z).homing.as_ref().unwrap().hop,
        "{what}: {up}"
    );
}

/// The trigger never fires, and the pressed Z is inside the limits: they do
/// not stop X.
pub(crate) fn deaf(c: &mut PrinterConfig) {
    let tap = c.eddy_probe.as_mut().unwrap().tap.as_mut().unwrap();
    tap.sensitivity = 10_000.0;
    c.axes[2].min = -1.0;
}

#[test]
fn a_tap_that_could_not_lift_keeps_no_axis_homed() {
    for z_homed in [true, false] {
        let mut c = cfg(|_| {});
        deaf(&mut c);
        let (sim, m) = start(c, &opts());
        if z_homed {
            m.home(&[Axis::Z]).unwrap();
        }
        cannot_lift("homing", &sim, &m, 0.3, |m| tap(m).map(|_| ()));
    }
    let mut c = cfg(|_| {});
    deaf(&mut c);
    let (sim, m) = homed(c, |_| {});
    cannot_lift("probe", &sim, &m, 0.3, |m| By::Probe.run(m));
}
