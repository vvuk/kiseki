// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device identity at bring-up: CAN devices on one simulated bus found by
//! discovery and their device id, USB device checked by id, mismatches,
//! absent and extra devices.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::Axis;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;

/// The CoreXY example plus a second EBB36 on the same CAN bus.
fn two_can() -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap()
        + "\ndevice \"tool2\" board=\"btt-ebb36-v1.2\" {\n    link \"can\" interface=\"can0\" id=\"corexy-tool-2\"\n}\n";
    config_text("two-can", &text)
}

fn bus_opts() -> SimOptions {
    SimOptions {
        can_bus: true,
        ..sim_opts([150.0, 150.0, 10.0])
    }
}

#[test]
fn corexy_toolhead_found_by_id_on_the_can_bus_and_homes() {
    let cfg = two_can();
    let (sim, links) = SimPrinter::spawn(&cfg, &bus_opts()).unwrap();
    assert!(sim.notes().is_empty(), "{:?}", sim.notes());
    assert!(matches!(links[1], MachineLink::MemCan(_)));
    assert!(matches!(links[2], MachineLink::MemCan(_)));
    assert!(matches!(links[0], MachineLink::Virtual(_)));
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    // Z homes on the toolhead's probe input, over CAN.
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// The CoreXY example with its toolhead chip-suffixed (`corexy-tool-1c5d`)
/// and a second EBB36 whose link is `tool2_link`, using none of its motors
/// (heaters, fans or a probe only): its image leaves its motor unused.
fn suffixed(test: &str, tool2_link: &str) -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "id=\"corexy-tool\"",
            "id=\"corexy-tool-1c5d\" id-suffix=\"chip\"",
        )
        + &format!(
            "\ndevice \"tool2\" board=\"btt-ebb36-v1.2\" {{\n    link \"can\" interface=\"can0\" {tool2_link}\n}}\n"
        );
    config_text(test, &text)
}

/// Two toolheads with one chip-suffixed image (ksk-mxnz): the config
/// derives the same options for both (the image carries the prefix and the
/// suffix flag, never the suffix) except the motors each leaves unused (the
/// second uses no motor, so its image parks its extruder motor, ksk-2056),
/// the simulated devices run them (each appends the suffix of its simulated
/// chip UID), and bring-up finds each under its full id and homes over CAN.
/// The second toolhead's image (an EBB36 with every motor unused) is built
/// by the firmware check block (AGENTS.md).
#[test]
fn chip_suffixed_toolheads_differ_only_in_unused_motors_and_are_found_by_their_full_ids() {
    use kiseki_board::build_options::{BuildOptions, OptionKey};
    let cfg = suffixed("chip-suffix", "id=\"corexy-tool-7572\" id-suffix=\"chip\"");
    let view = cfg.firmware_view();
    // The derived options of device `i`, without `skip`.
    let opts = |i: usize, skip: Option<OptionKey>| {
        let mut o = BuildOptions::empty();
        for (k, v, _) in kiseki_config::firmware_options::derive(&view, i)
            .unwrap()
            .options
        {
            if Some(k) != skip {
                o.set(k, v);
            }
        }
        o
    };
    let (a, b) = (opts(1, None), opts(2, None));
    assert_eq!(a.get(OptionKey::DeviceId), Some("corexy-tool"));
    assert_eq!(a.get(OptionKey::DeviceIdSuffix), Some("chip"));
    assert_eq!(a.get(OptionKey::UnusedMotors), None);
    // The second toolhead uses no motor: its image leaves the EBB36's one
    // motor unused, and that is the only difference between the options
    // files (what `cargo fw` hands the firmware build).
    assert_eq!(b.get(OptionKey::UnusedMotors), Some("E"));
    assert_eq!(a.render(), opts(2, Some(OptionKey::UnusedMotors)).render());
    let (ha, hb) = (cfg.expected_build(1), cfg.expected_build(2));
    assert!(ha.derived && ha.error.is_none(), "{ha:?}");
    assert!(hb.derived && hb.error.is_none(), "{hb:?}");
    assert_ne!(ha.hash, hb.hash);

    let (sim, links) = SimPrinter::spawn(&cfg, &bus_opts()).unwrap();
    assert!(sim.notes().is_empty(), "{:?}", sim.notes());
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y, Axis::Z]).unwrap();
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// A simulated chip-suffixed device reports the id the firmware forms from
/// its UID (the same proto function), and the simulator finds a UID for a
/// configured suffix.
#[test]
fn simulated_chip_suffix_follows_the_uid() {
    let uid = kiseki_sim::sim_uid_for_chip_suffix("t", "1c5d").unwrap();
    let h = kiseki_proto::identity::uid_hash(&uid);
    assert_eq!(kiseki_proto::identity::chip_suffix(h), Some(*b"1c5d"));
    let sc = kiseki_sim::SimConfig {
        device_id: kiseki_proto::DeviceId::new("trident-ebb36").unwrap(),
        chip_suffix: true,
        unique_id: uid,
        ..Default::default()
    };
    assert_eq!(sc.reported_device_id().as_str(), "trident-ebb36-1c5d");
    // Without a chip UID: `-none`, never a hex suffix.
    let none = kiseki_sim::SimConfig {
        unique_id: Vec::new(),
        ..sc
    };
    assert_eq!(none.reported_device_id().as_str(), "trident-ebb36-none");
    assert!(kiseki_sim::sim_uid_for_chip_suffix("t", "1C5D").is_none());
}

/// Two boards on one bus answering with one full id (here: a second board
/// whose image reports the toolhead's chip-suffixed id) is refused at
/// bring-up with the chip-suffix explanation.
#[test]
fn duplicate_chip_suffixed_id_on_the_bus_is_refused_clearly() {
    let cfg = suffixed("chip-suffix-twin", "id=\"corexy-tool-2\"");
    let opts = SimOptions {
        device_id: vec![None, None, Some("corexy-tool-1c5d".into())],
        ..bus_opts()
    };
    let e = match SimPrinter::spawn(&cfg, &opts) {
        Err(e) => e,
        Ok((sim, links)) => {
            let r = Machine::start(cfg.clone(), links, MachineOptions::default());
            sim.stop();
            match r {
                Err(e) => e.to_string(),
                Ok(_) => panic!("bring-up must refuse two boards with one id"),
            }
        }
    };
    println!("{e}");
    assert!(
        e.contains("2 devices on the bus have id `corexy-tool-1c5d`"),
        "{e}"
    );
    assert!(e.contains("same suffix `1c5d`"), "{e}");
}

/// A chip-suffixed board whose chip gives another suffix (another toolhead
/// of the kind, running the same image) is not bound at bring-up: the
/// config's `corexy-tool-1c5d` is not found, and the error names the board
/// found on the bus as `corexy-tool-7572` (ksk-mxnz review finding 4).
/// A chip without a unique id is listed as `corexy-tool-none`.
#[test]
fn chip_suffixed_board_with_another_suffix_is_not_bound() {
    for (chip, found) in [("7572", "corexy-tool-7572"), ("none", "corexy-tool-none")] {
        let cfg = suffixed("chip-suffix-other", "id=\"corexy-tool-2\"");
        let opts = SimOptions {
            chip_suffix: vec![None, Some(chip.into())],
            ..bus_opts()
        };
        let e = match SimPrinter::spawn(&cfg, &opts) {
            Err(e) => e,
            Ok((sim, links)) => {
                let r = Machine::start(cfg.clone(), links, MachineOptions::default());
                sim.stop();
                match r {
                    Err(e) => e.to_string(),
                    Ok(_) => panic!("bring-up must not bind {found} as corexy-tool-1c5d"),
                }
            }
        };
        println!("{e}");
        assert!(e.contains("no device with id `corexy-tool-1c5d`"), "{e}");
        assert!(e.contains(found), "{e}");
    }
}

#[test]
fn configured_id_must_match_the_reported_id() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    // The host's config expects another id for the USB device.
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace("id=\"corexy-main\"", "id=\"other-main\"");
    let host_cfg = config_text("id-mismatch", &text);
    match Machine::connect(host_cfg, links, MachineOptions::default()) {
        Err(e @ MachineError::IdMismatch { .. }) => {
            let msg = e.to_string();
            println!("{msg}");
            assert!(msg.contains("device `main`"));
            assert!(msg.contains("reports id `corexy-main`"));
            assert!(msg.contains("config says `other-main`"));
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// A board renamed in the config (`id=` new, `previous-id=` old) that still
/// answers under the old id: bring-up refuses it (the host never connects to a
/// device under a previous id) and says why, with the rebuild command. The
/// simulator is the device, in virtual time.
#[test]
fn a_device_under_its_previous_id_is_refused_with_an_error() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    // The config renames the USB device; the simulated board still says `corexy-main`.
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "id=\"corexy-main\"",
            "id=\"renamed-main\" previous-id=\"corexy-main\"",
        );
    let host_cfg = config_text("previous-id", &text);
    match Machine::connect(host_cfg, links, MachineOptions::default()) {
        Err(e @ MachineError::PreviousId { .. }) => {
            let msg = e.to_string();
            println!("{msg}");
            assert!(msg.starts_with("ERROR: "), "{msg}");
            assert!(
                msg.contains(
                    "ERROR: a device with the previous id `corexy-main` is present, and device `main` is `renamed-main` now"
                ),
                "{msg}"
            );
            assert!(
                msg.contains("this board has old firmware")
                    && msg.contains("cargo fw build --config <printer config> --device main"),
                "{msg}"
            );
        }
        r => panic!("{r:?}"),
    }
    // An unrelated wrong id stays the plain mismatch.
    sim.stop();
    let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([150.0, 150.0, 10.0])).unwrap();
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "id=\"corexy-main\"",
            "id=\"renamed-main\" previous-id=\"some-older-id\"",
        );
    match Machine::connect(
        config_text("previous-id-2", &text),
        links,
        MachineOptions::default(),
    ) {
        Err(MachineError::IdMismatch { .. }) => {}
        r => panic!("{r:?}"),
    }
    sim.stop();
}

/// On a CAN bus: the configured id is absent, a device under the previous id
/// is on the bus: the error names the previous id.
#[test]
fn absent_can_device_with_its_previous_id_on_the_bus_is_an_error() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &bus_opts()).unwrap();
    drop(links);
    let bus = sim.can_bus().unwrap().clone();
    let clock = sim.clock().clone();
    let open = |n| {
        let (tx, rx) = can_ids(n);
        Ok(kiseki_link::canlink::CanLink::with_clock(
            bus.endpoint(),
            tx,
            rx,
            clock.clone(),
        ))
    };
    let e = devices::open_can_bus(
        &[(1, "tool", "renamed-tool")],
        &[(1, "corexy-tool")],
        "can0",
        &mut bus.endpoint(),
        &clock,
        &bus_opts().discovery,
        false,
        open,
    )
    .err()
    .unwrap();
    let msg = e.to_string();
    println!("{msg}");
    assert!(
        msg.starts_with("ERROR: a device with the previous id `corexy-tool` is present, and device `tool` is `renamed-tool` now"),
        "{msg}"
    );
    assert!(!msg.contains("cannot open"), "{msg}");
    sim.stop();
}

/// The same through the real callers: `SimPrinter::spawn` (its own
/// `previous` list) when the simulated EBB36 still reports the old id, and
/// `devices::can_previous` on a config with a CAN `previous-id=`.
#[test]
fn can_previous_ids_reach_the_bus_open_through_the_callers() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "id=\"corexy-tool\"",
            "id=\"renamed-tool\" previous-id=\"corexy-tool\"",
        );
    let cfg = config_text("can-previous", &text);
    assert_eq!(devices::can_previous(&cfg, "can0"), [(1, "corexy-tool")]);
    assert!(devices::can_previous(&cfg, "can1").is_empty());
    let opts = SimOptions {
        device_id: vec![None, Some("corexy-tool".into())],
        ..bus_opts()
    };
    let e = match SimPrinter::spawn(&cfg, &opts) {
        Ok(_) => panic!("spawn accepted a bus without the configured id"),
        Err(e) => e,
    };
    println!("{e}");
    assert!(
        e.contains("ERROR: a device with the previous id `corexy-tool` is present")
            && e.contains("this board has old firmware"),
        "{e}"
    );
    // Without the previous id in the config: the plain not-found text.
    let plain = config_text(
        "can-no-previous",
        &text.replace(" previous-id=\"corexy-tool\"", ""),
    );
    let e = match SimPrinter::spawn(&plain, &opts) {
        Ok(_) => panic!("spawn accepted a bus without the configured id"),
        Err(e) => e,
    };
    assert!(
        e.contains("no device with id `renamed-tool`") && !e.contains("ERROR"),
        "{e}"
    );
}

#[test]
fn absent_and_extra_can_devices() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (sim, links) = SimPrinter::spawn(&cfg, &bus_opts()).unwrap();
    drop(links);
    let bus = sim.can_bus().unwrap().clone();
    // A device on the bus that the config does not name.
    let extra = kiseki_sim::spawn_can_virtual(
        bus.endpoint(),
        sim.clock(),
        kiseki_sim::SimConfig {
            device_id: kiseki_proto::DeviceId::new("stranger").unwrap(),
            unique_id: b"x".to_vec(),
            link: kiseki_proto::LinkKind::Can,
            ..Default::default()
        },
    );
    let clock = sim.clock().clone();
    let open = |n| {
        let (tx, rx) = can_ids(n);
        Ok(kiseki_link::canlink::CanLink::with_clock(
            bus.endpoint(),
            tx,
            rx,
            clock.clone(),
        ))
    };
    let d = bus_opts().discovery;
    // Configured and present, plus the stranger: listed, ignored.
    let (found, notes) = devices::open_can_bus(
        &[(1, "tool", "corexy-tool")],
        &[],
        "can0",
        &mut bus.endpoint(),
        &clock,
        &d,
        false,
        open,
    )
    .unwrap();
    assert_eq!(found.len(), 1);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("device `stranger`") && n.contains("not in the config")),
        "{notes:?}"
    );
    // Configured but absent: a clear error naming the id and what is there.
    let e = devices::open_can_bus(
        &[(1, "tool", "corexy-tool"), (2, "ghost", "no-such-id")],
        &[],
        "can0",
        &mut bus.endpoint(),
        &clock,
        &d,
        false,
        open,
    )
    .err()
    .unwrap()
    .to_string();
    println!("{e}");
    assert!(e.contains("device `ghost`"), "{e}");
    assert!(e.contains("no device with id `no-such-id`"), "{e}");
    assert!(e.contains("corexy-tool") && e.contains("stranger"), "{e}");
    extra.stop().unwrap();
    sim.stop();
}

#[test]
fn device_locked_out_at_boot_is_refused_naming_the_cause() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let f = kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: kiseki_proto::FaultCode::BootCheck,
        severity: kiseki_proto::Severity::Shutdown,
        tick: 0,
        detail: kiseki_proto::boot_check::detail(kiseki_proto::boot_check::TICK_CLOCK, 64_000),
    };
    let opts = SimOptions {
        // Priorities wrong too, latched first (as at boot): the host names
        // the one the device holds, BootCheck.
        boot_lock_out: vec![
            Vec::new(),
            vec![
                kiseki_proto::Fault {
                    code: kiseki_proto::FaultCode::InterruptPriority,
                    detail: 0,
                    ..f
                },
                f,
            ],
        ],
        ..sim_opts([150.0, 150.0, 10.0])
    };
    let (sim, links) = SimPrinter::spawn(&cfg, &opts).unwrap();
    match Machine::connect(cfg, links, MachineOptions::default()) {
        Err(e @ MachineError::LockedOut { .. }) => {
            let msg = e.to_string();
            println!("{msg}");
            assert!(msg.contains("device `tool`"), "{msg}");
            assert!(msg.contains("locked out until reset"), "{msg}");
            assert!(msg.contains("tick rate wrong"), "{msg}");
        }
        r => panic!("{r:?}"),
    }
    sim.stop();
}
