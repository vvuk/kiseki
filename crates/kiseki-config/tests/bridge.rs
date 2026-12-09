// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The device's `bridge "can" interface=` node (docs/can-bridge-proposal.md,
//! slice 3): validation against the board file and the derived build option.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_board::build_options::OptionKey;
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        ..Default::default()
    }
}

fn write(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bridgecfg-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    for (n, t) in files {
        let p = dir.join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    dir.join(files[0].0)
}

/// A Manta main with `main_body` as its children and an EBB36 tool on can0.
fn manta(main_body: &str) -> String {
    format!(
        "format-version 1\n\
         device \"main\" board=\"btt-manta-m8p-v2.0\" {{\n{main_body}\n}}\n\
         device \"tool\" board=\"btt-ebb36-v1.2\" {{\n    link \"can\" interface=\"can0\" id=\"tool\"\n}}\n"
    )
}

fn view(test: &str, text: &str) -> Result<FirmwareView, Error> {
    PrinterConfig::load_firmware(write(test, &[("p.kdl", text)]), &opts())
}

fn err(test: &str, text: &str) -> String {
    let e = view(test, text).expect_err("expected an error");
    println!("{e}");
    e.to_string()
}

#[test]
fn a_bridge_on_the_manta_derives_the_build_option() {
    let v = view(
        "ok",
        &manta("    link \"usb\" id=\"manta\"\n    bridge \"can\" interface=\"can0\""),
    )
    .unwrap();
    let b = v.devices[0].bridge.as_ref().unwrap();
    assert_eq!((b.link.as_str(), b.interface.as_str()), ("can", "can0"));
    assert_eq!(b.origin.line, 4);
    assert!(v.devices[1].bridge.is_none());
    let d = firmware_options::derive(&v, 0).unwrap();
    let got = d
        .options
        .iter()
        .find(|(k, _, _)| *k == OptionKey::CanBridge);
    let (_, value, from) = got.expect("can-bridge derived");
    assert_eq!(value, "can");
    assert!(
        from.starts_with("bridge \"can\" (") && from.contains("p.kdl:4"),
        "{from}"
    );
    // No build-time bit rate for the bridge (the OS sets it).
    assert!(
        !d.options
            .iter()
            .any(|(k, _, _)| *k == OptionKey::CanBitrate)
    );
    // The option is in the build hash: a bridge image is another image.
    let plain = view("plain", &manta("    link \"usb\" id=\"manta\"")).unwrap();
    assert!(plain.devices[0].bridge.is_none());
    assert_ne!(
        firmware_options::expected_build(&v, 0).hash,
        firmware_options::expected_build(&plain, 0).hash
    );
    assert!(
        firmware_options::expected_build(&v, 0)
            .options
            .contains("can-bridge \"can\""),
        "{:?}",
        firmware_options::expected_build(&v, 0).options
    );
    // The full load keeps it too (the host's bring-up reads it there).
    let full = PrinterConfig::load(
        write(
            "full",
            &[(
                "p.kdl",
                &manta("    link \"usb\" id=\"manta\"\n    bridge \"can\" interface=\"can0\""),
            )],
        ),
        &opts(),
    );
    // A config with devices only does not load in full (no kinematics);
    // the repo's example with a bridge is checked by the machine tests.
    assert!(full.is_err());
}

#[test]
fn bridge_errors() {
    // No interface=, a bitrate=, an unknown link, a link that is not CAN.
    let e = err(
        "noif",
        &manta("    link \"usb\" id=\"m\"\n    bridge \"can\""),
    );
    assert!(e.contains("`bridge` needs `interface=`"), "{e}");
    let e = err(
        "rate",
        &manta("    link \"usb\" id=\"m\"\n    bridge \"can\" interface=\"can0\" bitrate=1000000"),
    );
    assert!(
        e.contains("`bridge` takes no `bitrate=`") && e.contains("the OS sets"),
        "{e}"
    );
    let e = err(
        "nolink",
        &manta("    link \"usb\" id=\"m\"\n    bridge \"cna\" interface=\"can0\""),
    );
    assert!(
        e.contains("has no link `cna` to bridge") && e.contains("did you mean `can`"),
        "{e}"
    );
    let e = err(
        "notcan",
        &manta("    link \"usb\" id=\"m\"\n    bridge \"usb\" interface=\"can0\""),
    );
    assert!(e.contains("link `usb` is not a CAN link"), "{e}");
    // The device itself on CAN: nothing to bridge to.
    let e = err(
        "oncan",
        "format-version 1\ndevice \"tool\" board=\"btt-ebb36-v1.2\" {\n    \
         link \"can\" interface=\"can0\" id=\"tool\"\n    bridge \"can\" interface=\"can1\"\n}\n",
    );
    assert!(
        e.contains("`bridge` needs the device on its USB link"),
        "{e}"
    );
    // Interface names Linux cannot have.
    for bad in ["", "can/0", "a-very-long-name0", "can 0"] {
        let e = err(
            "badif",
            &manta(&format!(
                "    link \"usb\" id=\"m\"\n    bridge \"can\" interface=\"{bad}\""
            )),
        );
        assert!(e.contains("is not a network interface name"), "{bad}: {e}");
    }
    // Twice on one device; two devices on one interface.
    let e = err(
        "twice",
        &manta(
            "    link \"usb\" id=\"m\"\n    bridge \"can\" interface=\"can0\"\n    bridge \"can\" interface=\"can1\"",
        ),
    );
    assert!(e.contains("duplicate `bridge`"), "{e}");
    let e = err(
        "two",
        "format-version 1\n\
         device \"a\" board=\"btt-manta-m8p-v2.0\" {\n    link \"usb\" id=\"a\"\n    bridge \"can\" interface=\"can0\"\n}\n\
         device \"b\" board=\"btt-octopus-v1.1-h723\" {\n    link \"usb\" id=\"b\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    );
    assert!(
        e.contains("device `b` bridges `can0`, already bridged by device `a`"),
        "{e}"
    );
}

#[test]
fn a_can_link_on_the_usb_pins_cannot_be_bridged() {
    // The Manta's board file with its CAN link moved onto the USB pins.
    let board = std::fs::read_to_string(root().join("configs/boards/btt-manta-m8p-v2.0.board.kdl"))
        .unwrap()
        .replace(
            r#"can "FDCAN1" rx="PD0" tx="PD1""#,
            r#"can "FDCAN1" rx="PA11" tx="PA12""#,
        );
    let board = board.as_str();
    let cfg = "format-version 1\ndevice \"main\" board=\"test-overlap\" {\n    \
               link \"usb\" id=\"m\"\n    bridge \"can\" interface=\"can0\"\n}\n";
    let p = write(
        "overlap",
        &[("p.kdl", cfg), ("boards/test-overlap.board.kdl", board)],
    );
    let e = PrinterConfig::load_firmware(p, &opts())
        .expect_err("overlap refused")
        .to_string();
    println!("{e}");
    assert!(
        e.contains("shares PA11, PA12 with its USB link `usb`"),
        "{e}"
    );
}

#[test]
fn the_bridge_firmware_is_for_the_stm32h723_and_h750_only() {
    // The EBB36 (STM32G0) has a USB and a CAN link on distinct pins: the
    // config is valid, the derivation refuses (no G0 bridge firmware).
    let v = view(
        "g0",
        "format-version 1\ndevice \"main\" board=\"btt-ebb36-v1.2\" {\n    \
         link \"usb\" id=\"e\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    )
    .unwrap();
    let e = firmware_options::derive(&v, 0).unwrap_err();
    assert!(
        e.contains("built for the STM32H723 and STM32H750 only"),
        "{e}"
    );
    let b = firmware_options::expected_build(&v, 0);
    assert!(
        b.error
            .is_some_and(|e| e.contains("STM32H723 and STM32H750 only"))
    );
}

/// The Sovol Zero's STM32H750 (ksk-px0s): a bridge on its FDCAN1 link
/// (PB8/PB9) derives the build option and passes the real-start check, by
/// the same rule the firmware build scripts read.
#[test]
fn a_bridge_on_the_h750_is_built() {
    let v = view(
        "h750",
        "format-version 1\ndevice \"main\" board=\"sovol-zero-main\" {\n    \
         link \"usb\" id=\"z\"\n    bridge \"can\" interface=\"can0\"\n}\n",
    )
    .unwrap();
    assert_eq!(
        kiseki_board::build_target::can_bridge_refusal("STM32H750VB"),
        None
    );
    let d = firmware_options::derive(&v, 0).unwrap();
    let got = d
        .options
        .iter()
        .find(|(k, _, _)| *k == OptionKey::CanBridge);
    assert_eq!(got.map(|(_, v, _)| v.as_str()), Some("can"));
    let b = firmware_options::expected_build(&v, 0);
    assert!(b.error.is_none(), "{:?}", b.error);
    assert!(firmware_options::refuse_unbuilt(&v.devices[0]).is_ok());
}

#[test]
fn refuse_unbuilt_passes_a_bridge_on_the_h723_and_a_device_without_one() {
    let v = view(
        "h723",
        &manta("    link \"usb\" id=\"manta\"\n    bridge \"can\" interface=\"can0\""),
    )
    .unwrap();
    assert!(firmware_options::refuse_unbuilt(&v.devices[0]).is_ok());
    assert!(firmware_options::refuse_unbuilt(&v.devices[1]).is_ok());
}

/// ksk-pirk: on an STM32F103 device a USB link with a CAN bridge is
/// refused for the shared packet SRAM (the build scripts' reason); either
/// link alone derives (the build-check fixture board has both links).
#[test]
fn usb_and_can_together_are_refused_on_the_f103() {
    let opts = LoadOptions {
        board_dirs: vec![root().join("fw/test-configs/boards")],
        ..Default::default()
    };
    let cfg = |body: &str| {
        format!(
            "format-version 1\ndevice \"main\" board=\"stm32f103-usb-check\" {{\n{body}\n    \
             firmware {{ status-pin \"PC13\"; }}\n}}\n"
        )
    };
    let load = |test: &str, body: &str| {
        PrinterConfig::load_firmware(write(test, &[("p.kdl", &cfg(body))]), &opts).unwrap()
    };
    let v = load(
        "f103-both",
        "    link \"usb\" id=\"f\"\n    bridge \"can\" interface=\"can0\"",
    );
    let e = firmware_options::derive(&v, 0).unwrap_err();
    assert!(
        e.contains("512-byte packet SRAM") && e.contains("RM0008"),
        "{e}"
    );
    let r = firmware_options::refuse_unbuilt(&v.devices[0]).unwrap_err();
    assert!(
        r.contains("device `main`") && r.contains("packet SRAM"),
        "{r}"
    );
    for (test, body) in [
        ("f103-usb", "    link \"usb\" id=\"f\""),
        ("f103-can", "    link \"can\" interface=\"can0\" id=\"f\""),
    ] {
        let v = load(test, body);
        assert!(firmware_options::derive(&v, 0).is_ok(), "{body}");
    }
}
