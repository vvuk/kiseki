// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-6kxy: bring-up and enable with a slow up-link (device -> host): the
//! two-device CoreXY simulator printer (USB mainboard plus the EBB36 CAN
//! toolhead) with the slow link on either device or both, and the single
//! board Ender 3. Enable's first move (`align`) sends two segment requests
//! per motor one after the other, each waiting a round trip; its start
//! lead assumed 2 ms per request until a move had measured more, so a
//! 20 ms up-link underran the hold segments (`QueueUnderrun`, "segment 1
//! rejected: Faulted"). Symmetric 20/20 ms links failed the same way (no
//! clock-offset bias there) and a 1 s lead fixed the asymmetric 40 ms case,
//! so the lead was the cause, not the bias. The lead now counts at least
//! each device's measured round trip per request.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

fn bring_up_with(config: &str, up_ms: &[u64], then_home: bool) -> Result<(), String> {
    let text = std::fs::read_to_string(root().join(config)).unwrap();
    let cfg = config_text(&format!("slow-uplink-{up_ms:?}-{then_home}"), &text);
    let mut so = sim_opts([100.0, 150.0, 10.0]);
    so.delay_up = up_ms.iter().map(|&ms| Duration::from_millis(ms)).collect();
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default())
        .map_err(|e| format!("start: {e}"))?;
    let r = m
        .enable()
        .map_err(|e| format!("enable: {e} ({:?})", m.state()));
    let r = r.and_then(|()| match m.state() {
        State::Ready => Ok(()),
        s => Err(format!("after enable: {s:?}")),
    });
    // And it stays up for a moment (a late underrun would latch here).
    let r = r.and_then(|()| {
        m.clock().sleep(Duration::from_secs(2));
        match m.state() {
            State::Ready => Ok(()),
            s => Err(format!("2 s after enable: {s:?}")),
        }
    });
    // Homing and a move over the slow links (relayed stops, the
    // continuous queue's start lead).
    let r = r.and_then(|()| {
        if !then_home {
            return Ok(());
        }
        m.home(&[Axis::X, Axis::Y])
            .map_err(|e| format!("home: {e}"))?;
        m.move_to([Some(50.0), Some(60.0), None], 6000.0)
            .map_err(|e| format!("move: {e}"))?;
        match m.state() {
            State::Ready => Ok(()),
            s => Err(format!("after the move: {s:?}")),
        }
    });
    let _ = m.shutdown();
    drop(m);
    sim.stop();
    r
}

/// The bean's table: [main, tool] up-link delays in ms; 20 and 40 ms on
/// either device and on both (all failed before the fix but the first
/// three); the slow ones then home X/Y and move.
#[test]
fn two_devices_enable_with_a_slow_uplink_on_either() {
    let mut bad = Vec::new();
    for (a, b) in [
        (6, 6),
        (0, 0),
        (3, 12),
        (6, 20),
        (6, 40),
        (20, 6),
        (40, 6),
        (20, 20),
        (40, 40),
    ] {
        let home = a >= 20 || b >= 20;
        let r = bring_up_with("configs/sim/corexy-4z-ebb36.kdl", &[a, b], home);
        println!("up-link main {a} ms, tool {b} ms: {r:?}");
        if let Err(e) = r {
            bad.push(format!("[{a},{b}]: {e}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// One board: the same underrun (20 ms: "segment 1 rejected: Faulted";
/// 40 ms: "StartInPast") before the fix.
#[test]
fn single_board_enables_with_a_slow_uplink() {
    for ms in [20, 40] {
        let r = bring_up_with(
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            &[ms],
            false,
        );
        println!("up-link {ms} ms: {r:?}");
        assert_eq!(r, Ok(()), "{ms} ms");
    }
}

/// Bring-up and enable on a fast link, then the up-link slows to 40 ms
/// one second before homing (review of ksk-6kxy, finding 4): the start
/// lead follows a recent round trip (the median of the newest 5 clock
/// samples, 0.5 s at the 100 ms clock interval), not only the least one in
/// the clock model's 64-sample window, so homing and a move still start in
/// time. With the least one both printers faulted here ("segments reached
/// the devices after the start time", "enqueue rejected: Faulted") until
/// the window had rolled over (about 5 s). Within the first half second,
/// and while slow and fast samples mix in the window, the clock model's
/// quality check may refuse the homing instead ("clock model too poor"):
/// fail safe (`docs/host-architecture.md`).
#[test]
fn uplink_slowing_after_enable_still_homes() {
    let mut bad = Vec::new();
    for (config, before, after) in [
        (
            "configs/printers/ender3-skr-mini-test-fixture.kdl",
            vec![1u64],
            40u64,
        ),
        ("configs/sim/corexy-4z-ebb36.kdl", vec![6, 6], 40),
    ] {
        let text = std::fs::read_to_string(root().join(config)).unwrap();
        let cfg = config_text(&format!("slowing-{}-{after}", before.len()), &text);
        let mut so = sim_opts([100.0, 150.0, 10.0]);
        so.delay_up = before.iter().map(|&ms| Duration::from_millis(ms)).collect();
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
        let r = m
            .enable()
            .map_err(|e| format!("enable: {e}"))
            .and_then(|()| {
                for i in 0..before.len() {
                    if let Some((_, up)) = sim.delay(i) {
                        up.set(Duration::from_millis(after));
                    }
                }
                m.clock().sleep(Duration::from_secs(1));
                m.home(&[Axis::X, Axis::Y])
                    .map_err(|e| format!("home: {e}"))?;
                m.move_to([Some(50.0), Some(60.0), None], 6000.0)
                    .map_err(|e| format!("move: {e}"))?;
                match m.state() {
                    State::Ready => Ok(()),
                    s => Err(format!("after the move: {s:?}")),
                }
            });
        println!("{config}: up-link {before:?} -> {after} ms: {r:?}");
        if let Err(e) = r {
            bad.push(format!("{config} {before:?} -> {after}: {e}"));
        }
        let _ = m.shutdown();
        drop(m);
        sim.stop();
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
