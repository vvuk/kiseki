// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Triggered moves on a device whose motion ticks run late (K-793): the
//! simulator's `starve_motion` holds the motion interrupt off for part of
//! every period, so the late tick hits the catch-up cap and the steps lag
//! the device clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::MachineError;
use kiseki_machine::sim::SimPrinter;

/// 100 ms periods with the first 40 ms held off (10 MHz device clock):
/// up to 40 ms of lag, caught up within the period, so the device keeps up
/// on average.
fn starve(sim: &SimPrinter, dev: usize, on: bool) {
    let hz = kiseki_sim::SIM_TICK_HZ;
    if on {
        sim.device(dev).starve_motion(hz / 10, hz / 25);
    } else {
        sim.device(dev).starve_motion(0, 0);
    }
}

/// Endstops on the motors' own device: the trigger is stamped with the
/// tick of the position stepped out, so the reference is right although
/// the switch is read while the steps lag the clock by up to 40 ms (2 mm
/// at the 50 mm/s first approach; stamped with the read's own tick the
/// axis was off by about that, K-793).
#[test]
fn local_endstop_reference_is_right_with_late_motion_ticks() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([120.0, 80.0, 3.0]));
    starve(&sim, 0, true);
    let r = m.home(&[Axis::X, Axis::Y]).unwrap();
    starve(&sim, 0, false);
    let host = m.position().toolhead;
    let phys = sim.toolhead();
    for a in [Axis::X, Axis::Y] {
        let i = a.index();
        let err = host[i].unwrap() - phys[i];
        println!("{a}: host {:?} physical {} ({:?})", host[i], phys[i], r[i]);
        assert!(
            err.abs() < 0.02,
            "{a}: host {:?} vs physical {}",
            host[i],
            phys[i]
        );
    }
    // And they stay together over moves.
    m.move_to([Some(60.0), Some(70.0), None], 40.0).unwrap();
    let (host, phys) = (m.position().toolhead, sim.toolhead());
    for i in 0..2 {
        assert!((host[i].unwrap() - phys[i]).abs() < 0.02);
    }
    drop(m);
    sim.stop();
}

/// The Z probe on the toolhead device, the Z motors on the main board: a
/// main board that ran late during the move makes the position at the
/// trigger tick unknown (the trigger tick is the toolhead's, mapped onto
/// the main board's schedule): homing and probing refuse their result
/// with the lag in the message, and work again once the board keeps up.
#[test]
fn remote_probe_refuses_the_reference_after_late_motion_ticks() {
    let cfg = config("trident-manta-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    starve(&sim, 0, true);
    let e = m.home(&[Axis::Z]).unwrap_err();
    println!("{e}");
    assert!(
        matches!(&e, MachineError::Homing { axis: Axis::Z, .. }),
        "{e:?}"
    );
    let t = e.to_string();
    assert!(
        t.contains("device `main` ran late during the move")
            && t.contains("the reference is refused"),
        "{t}"
    );
    // A failed homing leaves nothing homed (as any homing error).
    assert_eq!(m.homed(), [false; 3]);
    starve(&sim, 0, false);
    m.home(&[]).unwrap();
    assert_eq!(m.homed(), [true; 3]);
    let good = m.probe_point(150.0, 150.0).unwrap();
    starve(&sim, 0, true);
    let e = m.probe_point(150.0, 150.0).unwrap_err();
    println!("{e}");
    assert!(matches!(&e, MachineError::Probe(_)), "{e:?}");
    assert!(
        e.to_string().contains("ran late") && e.to_string().contains("probe result is refused"),
        "{e}"
    );
    starve(&sim, 0, false);
    let again = m.probe_point(150.0, 150.0).unwrap();
    assert!((again.z - good.z).abs() < 0.02, "{good:?} vs {again:?}");
    drop(m);
    sim.stop();
}
