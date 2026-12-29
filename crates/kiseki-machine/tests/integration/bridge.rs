// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A mainboard as the host's CAN interface (`bridge "can"`) in virtual time: bring-up waits for
//! the bridge's interface after the bridging device's link is up, checks
//! that the interface is that device's by its USB strings, names a failed
//! bridging device as the cause of a missing interface, and the toolhead's
//! link is lost when the bridge's interface goes with the mainboard.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_link::owner::UsbStrings;
use kiseki_machine::sim::{SimBridgeNet, SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

/// The Trident with its Manta as the CAN adapter.
fn bridged(test: &str) -> kiseki_config::PrinterConfig {
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replacen(
            "    link \"usb\" id=\"trident-manta\"\n",
            "    link \"usb\" id=\"trident-manta\"\n    bridge \"can\" interface=\"can0\"\n",
            1,
        );
    let cfg = config_text(test, &text);
    assert!(cfg.devices[0].bridge.is_some());
    cfg
}

fn opts(net: SimBridgeNet) -> SimOptions {
    SimOptions {
        can_bus: true,
        bridge_net: net,
        ..sim_opts([150.0, 150.0, 10.0])
    }
}

fn spawn_err(cfg: &kiseki_config::PrinterConfig, so: &SimOptions) -> String {
    match SimPrinter::spawn(cfg, so) {
        Ok(_) => panic!("bring-up was expected to fail"),
        Err(e) => {
            println!("{e}");
            e
        }
    }
}

#[test]
fn the_toolhead_comes_up_through_the_bridge_and_is_lost_with_it() {
    let cfg = bridged("bridge-ok");
    // The interface appears 1.5 s after the Manta's tty (the OS brings it
    // up): bring-up waits for it.
    let so = opts(SimBridgeNet {
        appears_after: Some(Duration::from_millis(1_500)),
        ..SimBridgeNet::default()
    });
    let clock = so.clock.clone().unwrap();
    let t0 = clock.now();
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    assert!(clock.now() - t0 >= Duration::from_millis(1_500));
    assert_eq!(sim.bridging_device(), Some(0));
    assert!(matches!(links[0], MachineLink::Virtual(_)));
    assert!(matches!(links[1], MachineLink::MemCan(_)));
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    // The Manta resets: its tty goes silent and the bridge's interface
    // vanishes; the toolhead's link fails (its sockets were bound to the
    // old interface) and the machine faults with "link lost".
    sim.unplug_device(0);
    clock.sleep(Duration::from_secs(2));
    let st = m.status();
    println!("{:?}", st.state);
    assert!(
        st.devices[1]
            .link_failed
            .as_deref()
            .is_some_and(|e| e.contains("Disconnected")),
        "{:?}",
        st.devices[1]
    );
    let State::Faulted(why) = &st.state else {
        panic!("not faulted: {:?}", st.state);
    };
    assert!(why.contains("tool"), "{why}");
    // A recover cannot bring it back (the Manta is gone too: here it is
    // silent, so the recover times out on it before it reaches the
    // toolhead's "link lost ...: restart the machine"); the existing
    // recovery is a restart: a new bring-up (a new simulated printer).
    let e = m.recover().unwrap_err().to_string();
    println!("{e}");
    let _ = m.shutdown();
    sim.stop();
    let (sim2, links2) = SimPrinter::spawn(&cfg, &opts(SimBridgeNet::default())).unwrap();
    let m2 = Machine::start(cfg.clone(), links2, MachineOptions::default()).unwrap();
    m2.enable().unwrap();
    assert_eq!(m2.state(), State::Ready);
    m2.shutdown().unwrap();
    sim2.stop();
}

#[test]
fn a_missing_interface_names_the_bridging_device_as_the_cause() {
    let cfg = bridged("bridge-cause");
    // The Manta runs an image without the bridge (the plain image's build
    // hash): no interface; the error says why.
    let plain = {
        let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
            .unwrap();
        config_text("bridge-cause-plain", &text)
            .expected_build(0)
            .hash
    };
    assert_ne!(plain, cfg.expected_build(0).hash);
    let so = SimOptions {
        board_hash: vec![Some(plain)],
        ..opts(SimBridgeNet {
            appears_after: None,
            ..SimBridgeNet::default()
        })
    };
    let clock = so.clock.clone().unwrap();
    let t0 = clock.now();
    let e = spawn_err(&cfg, &so);
    assert!(clock.now() - t0 >= kiseki_machine::bridge::BRIDGE_WAIT);
    assert!(
        e.contains("bridging device `main` failed bring-up")
            && e.contains("not built for this config")
            && e.contains("CAN interface `can0` not available")
            && e.contains("`tool`"),
        "{e}"
    );
    // Locked out by its boot check: the bridge stays off the bus (down).
    let lock = kiseki_proto::Fault {
        source: kiseki_proto::FaultSource::System,
        code: kiseki_proto::FaultCode::BootCheck,
        severity: kiseki_proto::Severity::Shutdown,
        tick: 0,
        detail: kiseki_proto::boot_check::detail(kiseki_proto::boot_check::TICK_CLOCK, 64_000),
    };
    let so = SimOptions {
        boot_lock_out: vec![vec![lock]],
        ..opts(SimBridgeNet {
            up: false,
            ..SimBridgeNet::default()
        })
    };
    let e = spawn_err(&cfg, &so);
    assert!(
        e.contains("bridging device `main` failed bring-up")
            && e.contains("locked out until reset"),
        "{e}"
    );
    // The Manta is fine and the interface never appears.
    let e = spawn_err(
        &cfg,
        &opts(SimBridgeNet {
            appears_after: None,
            ..SimBridgeNet::default()
        }),
    );
    assert!(
        e.contains("did not appear within 5 s although `main` answers")
            && e.contains("A mainboard as the CAN adapter"),
        "{e}"
    );
    // Present and down, the Manta fine: the OS setup.
    let e = spawn_err(
        &cfg,
        &opts(SimBridgeNet {
            up: false,
            ..SimBridgeNet::default()
        }),
    );
    assert!(
        e.contains("is present but down") && e.contains("systemd-networkd"),
        "{e}"
    );
}

#[test]
fn an_interface_of_another_usb_device_is_refused_by_its_strings() {
    let cfg = bridged("bridge-foreign");
    // A candleLight (the same VID:PID as a bridge image) named can0.
    let so = opts(SimBridgeNet {
        usb: Some(UsbStrings {
            manufacturer: "bytewerk".into(),
            product: "candleLight USB to CAN adapter".into(),
            serial: "003C00435141".into(),
        }),
        ..SimBridgeNet::default()
    });
    let clock = so.clock.clone().unwrap();
    let t0 = clock.now();
    let e = spawn_err(&cfg, &so);
    assert_eq!(clock.now(), t0, "refused at once, no wait");
    assert!(
        e.contains("belongs to another USB device (manufacturer `bytewerk`")
            && e.contains("serial `003C00435141`")
            && e.contains("not to device `main` (Kiseki device `trident-manta`)"),
        "{e}"
    );
    // Another Kiseki board's bridge.
    let e = spawn_err(
        &cfg,
        &opts(SimBridgeNet {
            usb: Some(UsbStrings {
                manufacturer: "Kiseki".into(),
                product: "Kiseki device".into(),
                serial: "octopus".into(),
            }),
            ..SimBridgeNet::default()
        }),
    );
    assert!(e.contains("serial `octopus`"), "{e}");
}

/// A fake sysfs tree: `can0`, if given, is a netdev of a USB device with
/// these strings and flags (`0x1` up, `0x0` down).
fn fake_sysfs(test: &str, can0: Option<(&str, &str, &str)>) -> std::path::PathBuf {
    fake_sysfs_named(test, "can0", can0)
}

/// [`fake_sysfs`] with the interface named `iface`.
fn fake_sysfs_named(
    test: &str,
    iface: &str,
    can0: Option<(&str, &str, &str)>,
) -> std::path::PathBuf {
    use std::os::unix::fs::symlink;
    let sys = std::env::temp_dir().join(format!("kiseki-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sys);
    std::fs::create_dir_all(sys.join("class/net")).unwrap();
    if let Some((manufacturer, serial, flags)) = can0 {
        let dev = sys.join("devices/pci0000:00/usb1/1-1");
        let intf = dev.join("1-1:1.0");
        let net = intf.join("net").join(iface);
        std::fs::create_dir_all(&net).unwrap();
        for (f, v) in [
            ("idVendor", "1d50"),
            ("manufacturer", manufacturer),
            ("product", "Kiseki device"),
            ("serial", serial),
        ] {
            std::fs::write(dev.join(f), format!("{v}\n")).unwrap();
        }
        std::fs::write(net.join("flags"), format!("{flags}\n")).unwrap();
        symlink("../../../1-1:1.0", net.join("device")).unwrap();
        symlink(
            format!("../../devices/pci0000:00/usb1/1-1/1-1:1.0/net/{iface}"),
            sys.join("class/net").join(iface),
        )
        .unwrap();
    }
    sys
}

/// The real bring-up's gate (`gate_bridged` with the sysfs probe, as
/// `open_links_with` calls it) over a fake sysfs tree, with the Manta's
/// link from a simulated printer for the diagnosis. The rest of the real
/// path (the tty opened first, the socket after the gate) is
/// `the_real_bring_up_opens_the_tty_then_gates_then_opens_the_socket`.
#[test]
fn the_real_gate_reads_sysfs_and_diagnoses_the_bridging_device() {
    use kiseki_machine::bridge::{BRIDGE_WAIT, SysfsNet, gate_bridged};
    let cfg = bridged("bridge-real-gate");
    // No bus: every device on its own link (the bridge node has no effect
    // in the simulator), so the Manta's link is free for the gate.
    let so = SimOptions {
        can_bus: false,
        ..sim_opts([150.0, 150.0, 10.0])
    };
    let clock = so.clock.clone().unwrap();
    let (sim, mut links) = SimPrinter::spawn(&cfg, &so).unwrap();
    assert_eq!(sim.bridging_device(), None);
    let mut manta = Some(links.remove(0));
    // Up and the Manta's: through at once.
    let ok = fake_sysfs(
        "bridge-gate-ok",
        Some(("Kiseki", "trident-manta", "0x1003")),
    );
    let t0 = clock.now();
    gate_bridged(&cfg, "can0", &SysfsNet { sys: ok.clone() }, &clock, |_| {
        panic!("no diagnosis when the interface is fine")
    })
    .unwrap();
    assert_eq!(clock.now(), t0);
    // An interface nothing bridges: no wait, no look.
    gate_bridged(
        &cfg,
        "can9",
        &SysfsNet {
            sys: "/nonexistent".into(),
        },
        &clock,
        |_| panic!("not bridged"),
    )
    .unwrap();
    // A candleLight named can0: refused at once by its strings.
    let foreign = fake_sysfs(
        "bridge-gate-foreign",
        Some(("bytewerk", "003C00435141", "0x1")),
    );
    let e = gate_bridged(
        &cfg,
        "can0",
        &SysfsNet {
            sys: foreign.clone(),
        },
        &clock,
        |_| panic!("no diagnosis of a foreign interface"),
    )
    .unwrap_err()
    .to_string();
    assert_eq!(clock.now(), t0);
    assert!(
        e.contains("belongs to another USB device (manufacturer `bytewerk`")
            && e.contains("`tool`"),
        "{e}"
    );
    // Absent: the whole wait, then the Manta is asked over its link (it
    // answers as the config expects, so the error points at the image).
    let absent = fake_sysfs("bridge-gate-absent", None);
    let e = gate_bridged(
        &cfg,
        "can0",
        &SysfsNet {
            sys: absent.clone(),
        },
        &clock,
        |i| {
            assert_eq!(i, 0, "the bridging device's link");
            manta.take()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(clock.now() - t0 >= BRIDGE_WAIT);
    assert!(
        manta.is_none(),
        "the Manta's link was taken for the diagnosis"
    );
    assert!(
        e.contains("did not appear within 5 s although `main` answers") && e.contains("`tool`"),
        "{e}"
    );
    // Present and down, the bridging link already gone: no diagnosis.
    let down = fake_sysfs(
        "bridge-gate-down",
        Some(("Kiseki", "trident-manta", "0x1002")),
    );
    let e = gate_bridged(&cfg, "can0", &SysfsNet { sys: down.clone() }, &clock, |i| {
        assert_eq!(i, 0, "the bridging device's link");
        manta.take()
    })
    .unwrap_err()
    .to_string();
    assert!(e.contains("is present but down"), "{e}");
    sim.stop();
    for d in [ok, foreign, absent, down] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The real bring-up (`open_links_with`) of a bridged config, with a pty
/// as the Manta's tty (`-if01`, a bridge image's) and a fake sysfs, both
/// through the identity roots: the bridging device's tty is opened before
/// the gate (no tty: its error, before any look at the interface), the
/// gate refuses a foreign interface at once, and only after a passed gate
/// is the CAN socket opened (here on an interface name no host has, so
/// that open fails and no frame reaches a real bus). The absent and down
/// cases wait the whole `BRIDGE_WAIT` in real time on this path; the same
/// gate over the same sysfs probe is tested in virtual time above.
#[cfg(target_os = "linux")]
#[test]
fn the_real_bring_up_opens_the_tty_then_gates_then_opens_the_socket() {
    const IFACE: &str = "kskbrtest9";
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replacen(
            "    link \"usb\" id=\"trident-manta\"\n",
            "    link \"usb\" id=\"trident-manta\"\n    bridge \"can\" interface=\"can0\"\n",
            1,
        )
        .replace("interface=\"can0\"", &format!("interface=\"{IFACE}\""));
    let cfg = config_text("bridge-real-path", &text);
    assert!(cfg.devices[0].bridge.is_some());
    assert!(kiseki_config::firmware_options::refuse_unbuilt(&cfg.devices[0]).is_ok());
    let _locks = kiseki_link::owner::private_lock_dir_for_tests();
    let dir = std::env::temp_dir().join(format!("kiseki-bridge-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let by_id = dir.join("by-id");
    std::fs::create_dir_all(&by_id).unwrap();
    let roots = |sys: &std::path::Path| {
        kiseki_link::owner::set_identity_roots(Some(kiseki_link::owner::IdentityRoots {
            sys: sys.to_path_buf(),
            by_id: by_id.clone(),
        }))
    };
    let open = |cfg: &kiseki_config::PrinterConfig| -> String {
        match open_links_with(cfg, &OpenOptions::default()) {
            Ok(_) => panic!("bring-up was expected to fail"),
            Err(e) => {
                println!("{e}");
                e.to_string()
            }
        }
    };
    let foreign = fake_sysfs_named(
        "bridge-real-foreign",
        IFACE,
        Some(("bytewerk", "003C00435141", "0x1")),
    );
    let ok = fake_sysfs_named(
        "bridge-real-ok",
        IFACE,
        Some(("Kiseki", "trident-manta", "0x1003")),
    );

    // No tty for the Manta: its open fails first, the interface (foreign
    // here) is never looked at.
    roots(&foreign);
    let e = open(&cfg);
    assert!(
        e.contains("`main`") && !e.contains("belongs to another USB device"),
        "{e}"
    );

    // The Manta's tty as a bridge image names it.
    let (_master, slave) = serialport::TTYPort::pair().unwrap();
    let node = serialport::SerialPort::name(&slave).unwrap();
    std::os::unix::fs::symlink(
        &node,
        by_id.join("usb-Kiseki_Kiseki_device_trident-manta-if01"),
    )
    .unwrap();

    // Tty open, interface foreign: refused by the gate at once.
    let e = open(&cfg);
    assert!(
        e.contains("belongs to another USB device (manufacturer `bytewerk`")
            && e.contains("`tool`"),
        "{e}"
    );

    // Tty open, interface the Manta's and up: through the gate; the socket
    // is opened next and fails on this host (no such interface).
    roots(&ok);
    let e = open(&cfg);
    assert!(
        e.contains(&format!("CAN {IFACE}")) && !e.contains("belongs to another USB device"),
        "{e}"
    );
    kiseki_link::owner::set_identity_roots(None);
    for d in [foreign, ok, dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// The Sovol Zero (configs/printers/sovol-zero.kdl): its H750 main board is
/// the CAN interface and the F103 toolhead comes up through it; X homes to
/// min on the toolhead's switch and Y to max on the main board's; Z homes
/// on the toolhead's eddy probe (K-608), the coil first moved to the
/// config's `xy-position` (nozzle at 75, 75); the hotend, whose sensor's
/// resistance rises with temperature, heats to a target and holds it; the
/// extruder, its TMC2209 on the toolhead's PA12 line (K-639), feeds.
#[test]
fn the_sovol_zero_comes_up_through_its_main_board_homes_x_y_heats_and_extrudes() {
    let cfg = kiseki_machine::sim::with_model_calibration(
        kiseki_config::PrinterConfig::load(
            root().join("configs/printers/sovol-zero.kdl"),
            &common::opts(),
        )
        .unwrap(),
    );
    assert!(cfg.devices[0].bridge.is_some());
    let so = opts(SimBridgeNet::default());
    let so = SimOptions {
        start: Some([75.0, 75.0, 20.0]),
        ..so
    };
    let clock = so.clock.clone().unwrap();
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    assert_eq!(sim.bridging_device(), Some(0));
    assert!(matches!(links[1], MachineLink::MemCan(_)));
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);

    m.home(&[kiseki_config::Axis::X, kiseki_config::Axis::Y])
        .unwrap();
    let p = m.position().toolhead;
    // Switches at X -10 (min) and Y 152.5 (max), 3 mm retract.
    assert!((p[0].unwrap() - -7.0).abs() < 0.01, "{p:?}");
    assert!((p[1].unwrap() - 149.5).abs() < 0.01, "{p:?}");
    let phys = sim.toolhead();
    assert!(
        (phys[0] - -7.0).abs() < 0.05 && (phys[1] - 149.5).abs() < 0.05,
        "{phys:?}"
    );
    m.home(&[kiseki_config::Axis::Z]).unwrap();
    let p = m.position().toolhead;
    // The toolhead is the nozzle at (75, 75): the coil (55.2, 74.25) plus
    // the probe offset; Z at the trigger height 2 mm + retract 2 mm.
    assert!((p[0].unwrap() - 75.0).abs() < 0.01, "{p:?}");
    assert!((p[1].unwrap() - 75.0).abs() < 0.01, "{p:?}");
    assert!((p[2].unwrap() - 4.0).abs() < 0.05, "{p:?}");
    assert_eq!(m.state(), State::Ready);

    m.set_temperature("hotend", 200.0).unwrap();
    let mut reached = false;
    for _ in 0..600 {
        clock.sleep(Duration::from_secs(1));
        let t = m.temperatures();
        let h = t.iter().find(|h| h.name == "hotend").unwrap();
        if h.temp.is_some_and(|t| (t - 200.0).abs() < 3.0) {
            reached = true;
            break;
        }
    }
    assert!(reached, "{:?}", m.temperatures());
    clock.sleep(Duration::from_secs(30));
    let t = m.temperatures();
    let h = t.iter().find(|h| h.name == "hotend").unwrap();
    assert!((h.temp.unwrap() - 200.0).abs() < 5.0, "{h:?}");
    assert_eq!(m.state(), State::Ready);

    // The extruder (K-639): its TMC2209 on the toolhead's own line was
    // set up at bring-up (written, enabled), and 10 mm of filament feed
    // through it once the hotend is hot.
    {
        let t = sim.device(1).tmc();
        let t = t.lock().unwrap();
        let c = &t.chips[0];
        assert!(c.ifcnt() > 0 && c.enabled, "extruder TMC2209 not set up");
        assert_ne!((c.raw(0x10) >> 8) & 0x1F, 0, "extruder IRUN");
    }
    let ei = cfg.extruder().unwrap().steppers[0];
    let before = sim.motor_mm()[ei];
    m.queue_move([None, None, None], Some(10.0), 5.0).unwrap();
    m.wait_idle().unwrap();
    let fed = sim.motor_mm()[ei] - before;
    assert!((fed - 10.0).abs() < 0.01, "fed {fed} mm");
    assert_eq!(m.state(), State::Ready);
    m.turn_off_heaters().unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// The Sovol Zero's hotend sensor rises with temperature, the first real
/// user of the rising path through `device_config` and the device's
/// checks (K-601 review, finding 6). At 200 °C each fault is injected on a
/// fresh printer: an open sensor and a shorted one are out of range on the
/// device (`SensorRange`); a heater stuck on is caught by the host, and the
/// device's OverTemp at max-temp calls the power cut-off, the block
/// peaking within max-temp + 25 °C at the default 2 s sensor lag and at
/// 15 s (the overshoot is the lag: the block is hotter than the reading).
/// The cut-off is the simulator's hook: on the STM32 port `power_cutoff`
/// drives nothing (K-36), and a real Zero has no cut-off output, so on
/// the printer a shorted switch heats on to the hotend's own equilibrium
/// (docs/thermal.md, "thermal fuse required"). The heater output is off
/// afterwards in every case.
#[test]
fn the_sovol_zero_rising_hotend_sensor_faults_open_short_and_stuck() {
    for fault in ["open", "short", "stuck"] {
        zero_hotend_fault(fault, 2.0);
    }
}

/// The stuck heater of the test above at a 15 s sensor lag (a test of its
/// own to keep each under the slow list's 10 s).
#[test]
fn the_sovol_zero_rising_hotend_stuck_on_at_a_15_s_sensor_lag() {
    zero_hotend_fault("stuck", 15.0);
}

/// One fault of the tests above on a fresh Sovol Zero at sensor lag `lag`.
fn zero_hotend_fault(fault: &str, lag: f64) {
    let cfg = kiseki_machine::sim::with_model_calibration(
        kiseki_config::PrinterConfig::load(
            root().join("configs/printers/sovol-zero.kdl"),
            &common::opts(),
        )
        .unwrap(),
    );
    let so = SimOptions {
        start: Some([75.0, 75.0, 20.0]),
        plants: vec![(
            "hotend".into(),
            kiseki_thermal::plant::PlantParams {
                sensor_tau: lag,
                ..kiseki_thermal::plant::PlantParams::hotend()
            },
        )],
        ..opts(SimBridgeNet::default())
    };
    let clock = so.clock.clone().unwrap();
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.set_temperature("hotend", 200.0).unwrap();
    let mut reached = false;
    for _ in 0..600 {
        clock.sleep(Duration::from_secs(1));
        let t = m.temperatures();
        let h = t.iter().find(|h| h.name == "hotend").unwrap();
        if h.temp.is_some_and(|t| (t - 200.0).abs() < 3.0) {
            reached = true;
            break;
        }
    }
    assert!(reached, "{fault}: {:?}", m.temperatures());
    // The hotend is the toolhead's (device 1) only heater and channel.
    let th = sim.device(1).thermal();
    {
        let mut g = th.lock().unwrap();
        match fault {
            "open" => g.channel_fault[0] = Some(kiseki_sim::ChannelFault::Open),
            "short" => g.channel_fault[0] = Some(kiseki_sim::ChannelFault::Short),
            _ => g.stuck_on[0] = true,
        }
    }
    let t0 = clock.now();
    let mut peak: f64 = 0.0;
    let why = loop {
        if let State::Faulted(r) = m.state() {
            break r;
        }
        peak = peak.max(th.lock().unwrap().plants[0].block);
        assert!(
            clock.now() - t0 < Duration::from_secs(60),
            "{fault}: no fault"
        );
        clock.sleep(Duration::from_millis(50));
    };
    let dt = clock.now() - t0;
    clock.sleep(Duration::from_secs(2));
    if fault == "stuck" {
        // The shorted switch heats on regardless of the outputs until
        // the device's OverTemp at max-temp calls the power cut-off.
        for _ in 0..300 {
            let g = th.lock().unwrap();
            peak = peak.max(g.plants[0].block);
            if g.power_cut {
                break;
            }
            drop(g);
            clock.sleep(Duration::from_secs(1));
        }
        // Then the block coasts on its stored heat for a while.
        for _ in 0..20 {
            clock.sleep(Duration::from_secs(1));
            peak = peak.max(th.lock().unwrap().plants[0].block);
        }
    }
    let fan = m
        .fans()
        .into_iter()
        .find(|f| f.name == "hotend-fan")
        .unwrap();
    let g = th.lock().unwrap();
    peak = peak.max(g.plants[0].block);
    println!(
        "{fault} (lag {lag} s): fault after {dt:?}, block peak {peak:.1} °C, power cut {}: {why}",
        g.power_cut
    );
    assert!(!g.heater_on[0], "{fault}: heater still on");
    match fault {
        "open" | "short" => {
            assert!(why.contains("SensorRange"), "{fault}: {why}");
            assert!(dt < Duration::from_secs(2), "{fault}: {dt:?}");
            // The block is still hot: its heat-sink fan runs, on the board
            // and in the host's rule, also when the reading is a cold one.
            assert!(g.plants[0].block > 150.0, "{fault}: block cooled");
            assert!(fan.forced, "{fault}: {fan:?}");
            assert!(g.pwm_on[1], "{fault}: hotend fan off");
        }
        _ => {
            assert!(why.contains("stuck on"), "{fault}: {why}");
            assert!(g.power_cut, "{fault}: no power cut");
            assert!(
                peak < 355.0 + 25.0,
                "{fault} (lag {lag} s): block {peak:.1} °C"
            );
        }
    }
    drop(g);
    m.shutdown().unwrap();
    sim.stop();
}
