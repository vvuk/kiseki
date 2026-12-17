// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bring-up checks against the config, and the state machine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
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
                "ERROR: device `tool` must be reflashed: it runs firmware that was not built for this config"
            ));
            // Not in the current format (K-622).
            assert!(msg.contains("built by an older firmware"), "{msg}");
            assert!(msg.ends_with(
                "Rebuild and flash the firmware for this device (`cargo fw build --config <printer config> --device tool`)"
            ));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// A sweep bench image (`--set steps-per-tick-limit=25`) reports a build hash of
/// its own: a printer config's bring-up refuses it instead of planning to
/// its hand-set step limit (review of ksk-afus, finding 7).
#[test]
fn steps_per_tick_limit_bench_image_is_refused() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let normal = cfg.expected_build(0).hash;
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    // The hash `build.rs` reports for `--set steps-per-tick-limit=25` (the same
    // function): not the normal build's. A plain bench image (no
    // `steps-per-tick-limit`) has the normal hash and brings up like a normal
    // one (hardware held off: drivers, heaters and fans off).
    let sweep = kiseki_board::build_options::steps_per_tick_limit_hash(normal, 25);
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

/// Slice 4: an image built with
/// no firmware options (a direct build without the
/// `KISEKI_*` variables) is refused with a text that says so and what the
/// config asks for; the whole message, in virtual time.
#[test]
fn generic_image_is_refused_with_what_differs() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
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
                "ERROR: device `main` must be reflashed: it runs firmware that was not built for this config: its image \
                 was built with no firmware options (an older hand build in `fw/`; \
                 `cargo fw` always states some), and the config asks for "
            ));
            assert!(msg.contains("i2c-bus"), "{msg}");
            assert!(msg.ends_with(
                ". Rebuild and flash the firmware for this device \
                 (`cargo fw build --config <printer config> --device main`)"
            ));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// An image from before the options were hashed (the base hash) is named so.
#[test]
fn image_from_before_the_option_hash_is_named() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(cfg.expected_build(0).base)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    match Machine::connect(cfg.clone(), links, MachineOptions::default()) {
        Err(e @ MachineError::BoardMismatch { .. }) => {
            assert!(
                e.to_string().contains("predates build-option checking"),
                "{e}"
            );
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// The bring-up error for a device reporting `got` instead of the config's
/// build (device 0 of the Ender 3 fixture).
fn mismatch_text(got: u64) -> String {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(got)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let r = Machine::connect(cfg, links, MachineOptions::default());
    sim.stop();
    match r {
        Err(e @ MachineError::BoardMismatch { .. }) => e.to_string(),
        r => panic!("{r:?}"),
    }
}

/// An image with other options (only the config hash differs, K-622): both
/// hashes are named, and that the word matches.
#[test]
fn other_options_name_both_hashes() {
    let b = config("ender3-skr-mini-test-fixture.kdl").expected_build(0);
    let got = b.hash ^ 0x0000_0000_0000_4444;
    let m = mismatch_text(got);
    assert!(m.contains(&format!("{got:#018x}")), "{m}");
    assert!(m.contains(&format!("{:#018x}", b.hash)), "{m}");
    assert!(
        m.contains("the CPU, flash, bootloader, board and link match and the config hash differs"),
        "{m}"
    );
}

/// An image for another CPU, bootloader and link (K-622): the message
/// decodes both words and looks the board up among the config's board
/// directory.
#[test]
fn another_cpu_is_decoded() {
    use kiseki_board::build_word::{LinkCode, Word, board_name_hash, join};
    let other = Word {
        board: board_name_hash(4, "sovol-zero-main"),
        cpu: 4,
        variant: 2,
        bootloader: 6,
        link: LinkCode::Can,
    };
    let m = mismatch_text(join(other.encode(), 7));
    assert!(
        m.contains(
            "must be reflashed: it runs firmware that was not built for this config: the CPU, \
             flash size, bootloader, board, link kind differ: the config's build is STM32G0B1 \
             (512 KiB flash), bootloader at 8 KiB, USB, board btt-skr-mini-e3-v3.0; the device \
             runs STM32H750 (128 KiB flash), bootloader at 128 KiB, CAN, board probably \
             sovol-zero-main"
        ),
        "{m}"
    );
}

/// Review finding 7: every device is identified and checked before ANY
/// device has a fault cleared or a host timeout armed. Device 0 holds a
/// lock-out fault (an injected tick overrun); device 1 (the toolhead) is
/// refused. A lock-out ends bring-up before `on_fault` under either order,
/// so here the error tells the orders apart: `BoardMismatch` for `tool`,
/// not `LockedOut` for `main`. The case with a fault that does not lock
/// out is `a_refused_later_device_leaves_an_ordinary_fault_uncleared`.
#[test]
fn a_refused_later_device_leaves_earlier_ones_untouched() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let latch = |bad: Option<u64>| {
        let mut so = sim_opts([150.0, 150.0, 10.0]);
        so.board_hash = vec![None, bad];
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        // Device 0 holds a latched fault (an injected tick overrun).
        sim.device(0).inject_tick_overrun();
        sim.clock().sleep(std::time::Duration::from_secs(1));
        let mut cleared = Vec::new();
        let r = Machine::connect_with(
            cfg.clone(),
            links,
            MachineOptions::default(),
            &mut |c: &ClearedFault| cleared.push((c.device.clone(), c.fault.code)),
        );
        let ok = r.is_ok();
        let err = r.err();
        sim.stop();
        (ok, err, cleared)
    };
    let (ok, err, cleared) = latch(None);
    assert!(
        !ok && (cleared.iter().any(|(d, _)| d == "main")
            || matches!(&err, Some(MachineError::LockedOut { device, .. }) if device == "main")),
        "control: device main is touched at bring-up: {err:?} {cleared:?}"
    );
    let (ok, err, cleared) = latch(Some(0x0123_4567_89ab_cdef));
    assert!(!ok);
    match err {
        Some(MachineError::BoardMismatch { device, .. }) => assert_eq!(device, "tool"),
        e => panic!("{e:?}"),
    }
    assert!(
        cleared.is_empty(),
        "nothing cleared on any device: {cleared:?}"
    );
}

/// ksk-ozdo: device 0 holds an ordinary latched fault (no lock-out), so
/// `on_fault` is reached in pass 2 when bring-up goes on: the control case
/// reports it; with device 1 refused, nothing is cleared on device 0 and
/// the fault stays on the board for the next bring-up that passes pass 1
///.
#[test]
fn a_refused_later_device_leaves_an_ordinary_fault_uncleared() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let held = kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::Motor(0),
        code: kiseki_proto::FaultCode::QueueUnderrun,
        severity: kiseki_proto::Severity::StopMotion,
        tick: 0,
        detail: 3,
    };
    let run = |bad: Option<u64>| {
        let mut so = sim_opts([150.0, 150.0, 10.0]);
        so.board_hash = vec![None, bad];
        so.boot_fault = vec![vec![held]];
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let mut cleared = Vec::new();
        let r = Machine::connect_with(
            cfg.clone(),
            links,
            MachineOptions::default(),
            &mut |c: &ClearedFault| cleared.push((c.device.clone(), c.fault.code)),
        );
        let err = r.as_ref().err().map(ToString::to_string);
        let ok = r.is_ok();
        drop(r);
        sim.stop();
        (ok, err, cleared)
    };
    let (ok, err, cleared) = run(None);
    assert!(ok, "{err:?}");
    assert!(
        cleared.contains(&("main".to_string(), held.code)),
        "control: the held fault is cleared and reported: {cleared:?}"
    );
    let (ok, err, cleared) = run(Some(0x0123_4567_89ab_cdef));
    assert!(!ok);
    assert!(err.unwrap().contains("device `tool`"));
    assert!(cleared.is_empty(), "nothing cleared: {cleared:?}");
}

/// ksk-qung (d): a board left with every driver enabled by a host that
/// died, then identified every 2 s by a host that refuses it (identify and
/// describe only), releases at its 5 s host-loss timeout. The next accepted
/// bring-up reports the `HostLost` it latched as a fault held from a
/// previous session (cleared, not a lock-out; the daemon does not latch
/// `HostLost`) and brings the board up normally.
#[test]
fn an_accepted_bring_up_after_a_refusal_reports_host_lost() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (sim, mut links) = SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 10.0])).unwrap();
    let MachineLink::Virtual(link) = links.remove(0) else {
        panic!("a virtual link")
    };
    let mut c = kiseki_host::Client::new(link);
    let caps = c.identify().unwrap().caps;
    kiseki_host::tmc2209::setup_all(&mut c, &kiseki_host::tmc2209::Settings::new(0.11, 0.5))
        .unwrap();
    for m in 0..caps.motors {
        assert!(c.enable_motor(m, true).unwrap().enabled);
    }
    let clk = sim.clock().clone();
    let last = clk.now();
    let mut released = None;
    while clk.elapsed(last) < std::time::Duration::from_secs(12) {
        c.identify().unwrap();
        for _ in 0..200 {
            clk.sleep(std::time::Duration::from_millis(10));
            if released.is_none() && !sim.device(0).outputs().enabled.iter().any(|e| *e) {
                released = Some(clk.elapsed(last));
            }
        }
    }
    let released = released.expect("released");
    println!("released {released:?} after the dead host's last message");
    assert!(
        released <= std::time::Duration::from_millis(5_100),
        "{released:?}"
    );
    let link = c.into_link();
    let mut cleared = Vec::new();
    let m = Machine::connect_with(
        cfg.clone(),
        vec![MachineLink::Virtual(link)],
        MachineOptions::default(),
        &mut |f: &ClearedFault| cleared.push(f.clone()),
    )
    .unwrap();
    assert_eq!(cleared.len(), 1, "{cleared:?}");
    assert_eq!(cleared[0].fault.code, kiseki_proto::FaultCode::HostLost);
    assert!(cleared[0].latched);
    assert_eq!(m.state(), State::Connected);
    m.configure().unwrap();
    m.enable().unwrap();
    drop(m);
    sim.stop();
}

/// The escape hatch (`MachineOptions::allow_firmware_mismatch`, the CLI's
/// `--allow-firmware-mismatch`): a hash mismatch becomes a prominent
/// warning naming the device and both hashes, and bring-up goes on.
#[test]
fn allow_firmware_mismatch_warns_and_continues() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let b = cfg.expected_build(0);
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(0x1111_2222_3333_4444)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let opts = MachineOptions {
        allow_firmware_mismatch: true,
        ..MachineOptions::default()
    };
    let m = Machine::connect(cfg.clone(), links, opts).unwrap();
    let w = m
        .warnings()
        .iter()
        .find(|w| {
            w.starts_with("WARNING: device `main` runs firmware that was NOT built for this config")
        })
        .unwrap_or_else(|| panic!("{:?}", m.warnings()));
    assert!(w.contains("0x1111222233334444"), "{w}");
    assert!(w.contains(&format!("{:#018x}", b.hash)), "{w}");
    assert!(w.contains("--allow-firmware-mismatch"), "{w}");
    drop(m);
    sim.stop();
}

/// The escape hatch is about the build hash only: the link kind check stays.
#[test]
fn allow_firmware_mismatch_keeps_the_other_checks() {
    // A config whose device id is wrong still fails with the flag: the
    // simulator names itself by the config, so rename the config's id.
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let mut so = sim_opts([100.0, 100.0, 10.0]);
    so.board_hash = vec![Some(0x1111_2222_3333_4444)];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let mut other = cfg.clone();
    other.devices[0].link.device_id = Some("someone-else".into());
    let opts = MachineOptions {
        allow_firmware_mismatch: true,
        ..MachineOptions::default()
    };
    match Machine::connect(other, links, opts) {
        Err(MachineError::IdMismatch { .. }) => {}
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// A UART device that does not answer: silence is also what a rate other
/// than the image's gives, so the error says to check `baud=`.
#[test]
fn a_silent_uart_device_points_at_the_baud_rate() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        kiseki_config::PrinterConfig::load(
            root().join("configs/printers/sovol-sv06-ace.kdl"),
            &opts(),
        )
        .unwrap(),
    );
    let main = cfg.devices.iter().position(|d| d.name == "main").unwrap();
    let (sim, mut links) = SimPrinter::spawn(&cfg, &sim_opts([60.0, 80.0, 20.0])).unwrap();
    let (h, _far) = kiseki_link::vlink::link_pair(sim.clock(), 255, 9);
    links[main] = MachineLink::Virtual(h);
    match Machine::connect(cfg, links, MachineOptions::default()) {
        Err(e @ MachineError::NoAnswer { .. }) => {
            let t = e.to_string();
            assert!(t.contains("device `main` does not answer"), "{t}");
            assert!(t.contains("`baud=250000` (`uart-baud`)"), "{t}");
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// The rate a UART port reports against the config's: close is fine, a
/// percent off is a note, past 2 % a refusal (and an unreadable rate a
/// note).
#[test]
fn a_uart_ports_reported_rate_is_checked() {
    assert_eq!(check_port_baud("main", 250_000, Some(250_000)), Ok(None));
    assert_eq!(
        check_port_baud("main", 1_000_000, Some(1_005_000)),
        Ok(None)
    );
    let n = check_port_baud("main", 1_000_000, Some(1_015_000))
        .unwrap()
        .unwrap();
    assert!(n.contains("1.5 % off"), "{n}");
    let e = check_port_baud("main", 1_000_000, Some(1_043_478)).unwrap_err();
    assert!(e.contains("not the 1000000 of `baud=`"), "{e}");
    assert!(check_port_baud("main", 250_000, None).unwrap().is_some());
}
