// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bring-up checks against the config, and the state machine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;

#[test]
fn board_hash_mismatch_says_reflash() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let mut so = sim_opts([150.0, 150.0, 10.0]);
    so.board_hash = vec![None, Some(0x0123_4567_89ab_cdef)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            let msg = e.to_string();
            println!("{msg}");
            assert!(msg.contains("device `tool`"));
            assert!(msg.contains("0x0123456789abcdef"));
            assert!(msg.contains("btt-ebb36-v1.2"));
            assert!(msg.starts_with(
                "ERROR: device `tool` runs firmware that was not built for this config"
            ));
            assert!(msg.ends_with(
                "Rebuild and flash the firmware for this device (`cargo build-fw <printer config> --device tool`)"
            ));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// A sweep bench image (`KISEKI_BURST_LIMIT=25`) reports a build hash of
/// its own: a printer config's bring-up refuses it instead of planning to
/// its hand-set step limit (review of ksk-afus, finding 7).
#[test]
fn burst_limit_bench_image_is_refused() {
    let cfg = config("ender3-skr-mini.kdl");
    let normal = cfg.expected_build(0).hash;
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    // The hash `build.rs` reports for `KISEKI_BURST_LIMIT=25` (the same
    // function): not the normal build's. A plain bench image (no
    // `KISEKI_BURST_LIMIT`) has the normal hash and brings up like a normal
    // one (hardware held off: drivers, heaters and fans off).
    let sweep = kiseki_fw_support::step::burst_limit_hash(normal, 25);
    assert_ne!(sweep, normal);
    so.board_hash = vec![Some(sweep)];
    so.max_steps_per_tick = Some(25);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            assert!(
                e.to_string().contains("Rebuild and flash the firmware"),
                "{e}"
            );
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

#[test]
fn missing_device_does_not_answer() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, mut links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    // Device `tool` unplugged: its link leads nowhere (the far end stays
    // open but nothing answers).
    let (h, _far) = kiseki_link::vlink::link_pair(sim.clock(), 255, 9);
    links[1] = MachineLink::Virtual(h);
    let t0 = sim.clock().now();
    match Machine::connect(cfg, links, MachineOptions::default()) {
        Err(e @ MachineError::NoAnswer { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("device `tool` does not answer"));
        }
        r => panic!("{r:?}"),
    }
    let took = sim.clock().elapsed(t0);
    println!("NoAnswer after {took:?}");
    // Device `main` connects first (drain, identify, 24 clock samples 2 ms
    // apart: about 85 ms); then `tool`: the 20 ms input drain and one
    // 500 ms request timeout.
    assert!(took >= std::time::Duration::from_millis(520), "{took:?}");
    assert!(took <= std::time::Duration::from_millis(650), "{took:?}");
    sim.stop();
}

#[test]
fn driver_not_answering_fails_setup() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    // Stepper z-rear-right is main motor 4 (Z2).
    sim.device(0).tmc().lock().unwrap().chips[4].fault = kiseki_sim::TmcFault::NoReply;
    let m = Machine::connect(cfg, links, MachineOptions::default()).unwrap();
    assert_eq!(m.state(), State::Connected);
    match m.configure() {
        Err(e @ MachineError::DriverSetup { .. }) => {
            println!("{e}");
            assert!(e.to_string().contains("stepper `z-rear-right`"));
        }
        r => panic!("{r:?}"),
    }
    assert_eq!(m.state(), State::Connected);
    // Not configured: enable is refused by the machine (and the device
    // would refuse it too).
    assert!(matches!(m.enable(), Err(MachineError::State { .. })));
    sim.device(0).tmc().lock().unwrap().chips[4].fault = kiseki_sim::TmcFault::None;
    m.configure().unwrap();
    m.enable().unwrap();
    // Registers as the config says: z2's run current 0.6 A, x's SpreadCycle.
    let t = sim.device(0).tmc();
    let t = t.lock().unwrap();
    assert_ne!(
        t.chips[0].raw(kiseki_host::tmc2209::reg::GCONF) & (1 << 2),
        0,
        "x SpreadCycle"
    );
    assert_eq!(
        t.chips[2].raw(kiseki_host::tmc2209::reg::GCONF) & (1 << 2),
        0,
        "z StealthChop"
    );
    drop(t);
    assert!(sim.device(0).outputs().enabled.iter().take(6).all(|e| *e));
    // Unused motor E (index 6) stays released and unconfigured.
    assert!(!sim.device(0).outputs().enabled[6]);
    m.shutdown().unwrap();
    assert!(sim.device(0).outputs().enabled.iter().all(|e| !e));
    assert!(matches!(m.enable(), Err(MachineError::State { .. })));
    drop(m);
    sim.stop();
}

#[test]
fn background_service_keeps_clocks_fresh() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    let m = Machine::start(cfg, links, MachineOptions::default()).unwrap();
    let before = m.status().clock_samples;
    m.clock().sleep(std::time::Duration::from_millis(1000));
    let st = m.status();
    // About one sample per device per 100 ms.
    let n = st.clock_samples - before;
    assert!((10..=25).contains(&n), "{n} samples in 1 s");
    for d in &st.devices {
        assert!(
            d.uncertainty < std::time::Duration::from_millis(5) && d.samples >= 30, // usually < 250 us; slow round-trip bursts lift it (seen ~1 ms), the move policy re-syncs then
            "{d:?}"
        );
        assert!(d.link_failed.is_none());
    }
    println!("{st:#?}");
    drop(m);
    sim.stop();
}

/// Slice 4 (`docs/firmware-build-proposal.md` section 6): an image built with
/// no firmware options (a generic-board build, a direct build without the
/// `KISEKI_*` variables) is refused with a text that says so and what the
/// config asks for; the whole message, in virtual time.
#[test]
fn generic_image_is_refused_with_what_differs() {
    let cfg = config("ender3-skr-mini.kdl");
    let b = cfg.expected_build(0);
    assert!(b.derived);
    assert_ne!(b.hash, b.no_options);
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(b.no_options)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            let msg = e.to_string();
            println!("{msg}");
            assert!(msg.starts_with(
                "ERROR: device `main` runs firmware that was not built for this config: its image \
                 was built with no firmware options (a generic-board build, or a direct build \
                 without the `KISEKI_*` variables), and the config asks for "
            ));
            assert!(msg.contains("eddy-probe"), "{msg}");
            assert!(msg.ends_with(
                ". Rebuild and flash the firmware for this device \
                 (`cargo build-fw <printer config> --device main`)"
            ));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// An image from before the options were hashed (the base hash) is named so.
#[test]
fn image_from_before_the_option_hash_is_named() {
    let cfg = config("ender3-skr-mini.kdl");
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(cfg.expected_build(0).base)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            assert!(
                e.to_string().contains("from before the firmware options"),
                "{e}"
            );
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// An image with some other hash: both hashes are named.
#[test]
fn other_options_name_both_hashes() {
    let cfg = config("ender3-skr-mini.kdl");
    let b = cfg.expected_build(0);
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(0x1111_2222_3333_4444)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            let m = e.to_string();
            assert!(m.contains("0x1111222233334444"), "{m}");
            assert!(m.contains(&format!("{:#018x}", b.hash)), "{m}");
            assert!(m.contains("with other options"), "{m}");
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// A simulated device reports the hash its config implies, so a plain
/// bring-up (no override) succeeds for every device of a multi-device config.
#[test]
fn simulated_devices_report_the_config_hash() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 10.0]));
    drop(m);
    sim.stop();
}
