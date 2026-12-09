// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The print-time queue over a bounded device transmit path
//! (`kiseki_sim::SimTx`, review round 4 of ksk-t9n3, minor 5): four
//! motors stream continuously over the firmware's path without a lost
//! reply; over a path that drops replies the queue fails loudly, naming
//! the lost replies, instead of stalling.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;

fn run(tx: kiseki_sim::SimTx) -> Result<(), MachineError> {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let so = kiseki_machine::sim::SimOptions {
        tx: Some(tx),
        ..sim_opts([100.0, 100.0, 20.0])
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    // The hotend stays cold (the guard has its own tests).
    m.set_extrusion_guard(std::sync::Arc::new(AllowExtrusion));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([None, None, Some(5.0)], 5.0).unwrap();
    // X, Y, Z and E move in every queued move: four streams on one device.
    let mut e = 0.0;
    for i in 0..60 {
        let x = 30.0 + 150.0 * ((i % 2) as f64);
        let y = 30.0 + 2.0 * i as f64;
        let z = 5.0 + 0.01 * i as f64;
        e += 2.0;
        m.queue_move([Some(x), Some(y), Some(z)], Some(e), 150.0)?;
    }
    m.wait_idle()?;
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host");
    Ok(())
}

#[test]
fn four_motors_stream_over_the_firmware_transmit_path() {
    run(kiseki_sim::SimTx::FIRMWARE).unwrap();
}

#[test]
fn dropped_replies_fail_the_queue_with_the_cause() {
    // The transmit path before ksk-t9n3 (no reply reserve, no waiting),
    // narrowed to two slots so the queue's request bursts overflow it.
    let old = kiseki_sim::SimTx {
        slots: 2,
        per_tick: 1,
        reply_reserve: 0,
        backpressure: false,
        can_bit_rate: 0,
    };
    let e = run(old).expect_err("replies were dropped");
    let s = format!("{e}");
    assert!(s.contains("stream request replies (firmware bug"), "{s}");
}
