// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware options of an RP2040 device (`firmware_options::derive`):
//! derived as on the STM32 (user decision 4, 2026-12-16), the ones the
//! RP2040 image cannot have refused; the SKR Pico simulated printer; the
//! Eddy USB's build hash after the change.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_board::build_options::{BuildOptions, OptionKey};
use kiseki_config::firmware_options::{derive, expected_build};
use kiseki_config::*;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opts() -> LoadOptions {
    LoadOptions {
        board_dirs: vec![root().join("configs/boards")],
        include_dirs: vec![root().join("configs/printers"), root().join("configs/sim")],
        ..Default::default()
    }
}

fn write(test: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rp2040-{test}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.kdl"), text).unwrap();
    dir.join("p.kdl")
}

/// The SKR Pico sim printer with `extra` (top-level nodes, merged) on top.
fn pico(test: &str, extra: &str) -> PathBuf {
    write(
        test,
        &format!("format-version 1\ninclude \"cartesian-skr-pico.kdl\"\n{extra}\n"),
    )
}

/// Both loads of `p` succeed; device 0's derived options as (key, value).
fn derived(p: &Path) -> Vec<(OptionKey, String)> {
    let full = PrinterConfig::load(p, &opts()).unwrap();
    let view = PrinterConfig::load_firmware(p, &opts()).unwrap();
    let a = derive(&view, 0).unwrap();
    assert_eq!(a, derive(&full.firmware_view(), 0).unwrap());
    a.options.into_iter().map(|(k, v, _)| (k, v)).collect()
}

/// `derive` of device 0 refuses `p`; its message.
fn refused(p: &Path) -> String {
    let view = PrinterConfig::load_firmware(p, &opts()).unwrap();
    let e = derive(&view, 0).unwrap_err();
    let b = expected_build(&view, 0);
    assert!(!b.derived && b.error.is_some(), "{b:?}");
    e
}

fn get(o: &[(OptionKey, String)], k: OptionKey) -> Option<&str> {
    o.iter().find(|(x, _)| *x == k).map(|(_, v)| v.as_str())
}

/// The shipped simulated printer: the options a plain config derives, as
/// on an STM32 device (link, id, the neopixel, the log default).
#[test]
fn the_skr_pico_printer_derives_its_options() {
    let o = derived(&root().join("configs/sim/cartesian-skr-pico.kdl"));
    let keys: Vec<(OptionKey, &str)> = o.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(
        keys,
        [
            (OptionKey::Link, "usb"),
            (OptionKey::DeviceId, "skr-pico"),
            (OptionKey::Neopixel, "board"),
            (OptionKey::Log, "on"),
        ]
    );
    // The bench machine config is the same printer with its own id.
    let o = derived(&root().join("configs/machines/skr-pico-bench.kdl"));
    assert_eq!(get(&o, OptionKey::DeviceId), Some("pico-bench"));
}

/// Every RP2040 option of proposal section 4.8 that the config takes:
/// derived exactly as on the STM32.
#[test]
fn rp2040_options_accepted() {
    let p = pico(
        "accepted",
        r#"device "main" {
    heat-without-watchdog #true
    firmware {
        watchdog #false
        step-output "burst"
        unused-motors "E"
        hardware-pwm #false
        log #false
    }
}
remove stepper "extruder"
toolhead "t0" { remove extruder; }
"#,
    );
    let o = derived(&p);
    for (k, v) in [
        (OptionKey::Watchdog, "off"),
        (OptionKey::StepOutput, "burst"),
        (OptionKey::UnusedMotors, "E"),
        (OptionKey::HardwarePwm, "off"),
        (OptionKey::HeatWithoutWatchdog, "1"),
        (OptionKey::Neopixel, "board"),
        (OptionKey::Log, "off"),
    ] {
        assert_eq!(get(&o, k), Some(v), "{k:?}: {o:?}");
    }
    // Without a neopixel on the device: `neopixel "off"`, as on the STM32.
    let p = pico("no-neopixel", "remove neopixel \"status\"");
    assert_eq!(get(&derived(&p), OptionKey::Neopixel), Some("off"));
}

/// `step-output "precise-pio"`: taken on an RP2040 (it enters the build
/// hash as any option), refused on an STM32.
#[test]
fn precise_pio_rp2040_only() {
    let p = pico(
        "precise-pio",
        r#"device "main" { firmware { step-output "precise-pio"; } }"#,
    );
    assert_eq!(
        get(&derived(&p), OptionKey::StepOutput),
        Some("precise-pio")
    );
    let burst = pico("burst-default", "");
    let hash = |p: &Path| {
        PrinterConfig::load(p, &opts())
            .unwrap()
            .expected_build(0)
            .hash
    };
    assert_ne!(hash(&p), hash(&burst));
    // On an STM32 board: refused, naming the chip.
    let stm = write(
        "precise-pio-stm32",
        "format-version 1\ninclude \"ender3-skr-mini-eddy.kdl\"\ndevice \"main\" { firmware { step-output \"precise-pio\"; } }\n",
    );
    let e = refused(&stm);
    assert!(e.contains("is built for the RP2040 only"), "{e}");
}

/// `step-output "precise-pio"` on a board the PIO program cannot drive:
/// an active-low STEP pin on any of the board's steppers, or more than
/// four steppers on the board (one PIO0 state machine per board stepper,
/// used or not, so a fifth is refused even when no stepper of the config
/// uses it). Refused by the config, so `ks-printer check`, `cargo fw plan`
/// and the build agree; `burst` on the same boards is taken.
#[test]
fn precise_pio_refuses_a_board_it_cannot_drive() {
    let real =
        std::fs::read_to_string(root().join("configs/boards/btt-skr-pico-v1.0.board.kdl")).unwrap();
    // Active-low STEP on stepper X.
    let low = real.replacen("step \"GPIO11\" ", "step \"GPIO11\" active-low=#true ", 1);
    assert_ne!(low, real);
    // A fifth stepper on the fans' pins (the config's fans removed).
    let mut five: String = real
        .lines()
        .filter(|l| !l.starts_with("pwm-output \"FAN"))
        .collect::<Vec<_>>()
        .join("\n");
    five.push_str(
        "\nstepper \"E1\" connector=\"E1\" {\n    step \"GPIO17\"\n    dir \"GPIO18\"\n    enable \"GPIO20\" active-low=#true\n}\n",
    );
    let no_fans = "remove fan \"part\"\nremove fan \"hotend-fan\"\nremove fan \"controller\"\n";
    for (test, board, extra, want) in [
        (
            "pio-active-low",
            &low,
            "",
            "board btt-skr-pico-v1.0 has an active-low STEP pin (stepper `X`), which the PIO \
             program does not drive",
        ),
        (
            "pio-five",
            &five,
            no_fans,
            "board btt-skr-pico-v1.0 has 5 steppers, more than 4 (one PIO0 state machine each, \
             used or not)",
        ),
    ] {
        // The changed board shadows the real one (board directories are
        // searched in order).
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rp2040-{test}-board"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("btt-skr-pico-v1.0.board.kdl"), board).unwrap();
        let mut o = opts();
        o.board_dirs.insert(0, dir);
        for (out, fw) in [("precise-pio", true), ("burst", false)] {
            let p = pico(
                &format!("{test}-{out}"),
                &format!("{extra}device \"main\" {{ firmware {{ step-output \"{out}\"; }} }}"),
            );
            let view = PrinterConfig::load_firmware(&p, &o).unwrap();
            let r = derive(&view, 0);
            if fw {
                let e = r.unwrap_err();
                assert!(
                    e.contains(want) && e.contains("device `main`: `step-output \"precise-pio\"`"),
                    "{test}: {e}"
                );
                let b = expected_build(&view, 0);
                assert!(!b.derived && b.error.is_some(), "{test}: {b:?}");
            } else {
                assert!(r.is_ok(), "{test} with burst: {r:?}");
            }
        }
    }
}

/// The options an RP2040 image cannot have: refused with the reason.
#[test]
fn rp2040_options_refused() {
    for (test, fw, want) in [
        ("tick-in-ram", "tick-in-ram #true", "`tick-in-ram` ("),
        (
            "tick-in-ram-off",
            "tick-in-ram #false",
            "always runs from SRAM",
        ),
        ("status-pin", "status-pin \"PI.4\"", "`status-pin` ("),
        ("spare-pins", "spare-pins \"SERVOS.3\"", "`spare-pins` ("),
        (
            "precise-dma",
            "step-output \"precise-dma\"",
            "`step-output \"precise-dma\"`",
        ),
        (
            "precise-ring",
            "step-output \"precise-ring\"",
            "is built for the STM32 only; an RP2040 image has `step-output \"burst\"` or `\"precise-pio\"`",
        ),
    ] {
        let p = pico(test, &format!("device \"main\" {{ firmware {{ {fw}; }} }}"));
        let e = refused(&p);
        assert!(
            e.contains(want) && e.contains("device `main`"),
            "{test}: {e}"
        );
    }
    // An SPI bus: the board has none to name (and the RP2040 image none
    // to open: `an_accelerometer_on_an_h723_or_rp2040_device_is_refused`).
    let p = pico(
        "spi",
        r#"spi-bus "s" sck="main:@GPIO0" miso="main:@GPIO1" mosi="main:@GPIO29""#,
    );
    let e = PrinterConfig::load_firmware(&p, &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("spi-bus `s`"), "{e}");
}

/// `stepper-mirror` on an RP2040: only GPIO0, GPIO1 and GPIO29 (decision
/// 5); the option is derived as on the STM32.
#[test]
fn rp2040_stepper_mirror_pins() {
    let p = pico(
        "mirror",
        r#"stepper-mirror {
    motion-tick "main:SERVOS.3"
    stepper "stepper-x" step="main:PI.5" dir="main:PI.4"
}"#,
    );
    let o = derived(&p);
    assert!(get(&o, OptionKey::StepMirror).is_some(), "{o:?}");
    let p = pico(
        "mirror-bad",
        r#"stepper-mirror { stepper "stepper-x" step="main:PROBE.2"; }"#,
    );
    let e = PrinterConfig::load(&p, &opts()).unwrap_err().to_string();
    assert!(
        e.contains("is an RP2040: GPIO22 cannot be a mirror pin")
            && e.contains("GPIO0, GPIO1, GPIO29 only"),
        "{e}"
    );
}

/// The Mellow Fly SHT36 V3 alone, with `extra`.
fn sht36(test: &str, extra: &str) -> PathBuf {
    write(
        test,
        &format!(
            "format-version 1\ndevice \"main\" board=\"mellow-fly-sht36-v3\" {{ link \"usb\" id=\"sht36\"; }}\n{extra}\n"
        ),
    )
}

/// The SHT36 V3's GPIO0, GPIO1 and GPIO29 are on no header: chips on the
/// board drive GPIO29 (the LDC1612) and GPIO1 (the transceiver).
#[test]
fn rp2040_mirrors_need_a_header_pin() {
    for pin in ["GPIO0", "GPIO1", "GPIO29"] {
        let p = sht36(
            "mirror-sht36",
            &format!("stepper-mirror {{ motion-tick \"main:@{pin}\"; }}"),
        );
        let e = PrinterConfig::load_firmware(&p, &opts())
            .unwrap_err()
            .to_string();
        assert!(
            e.contains(&format!("is an RP2040: {pin} cannot be a mirror pin"))
                && e.contains("only on those board mellow-fly-sht36-v3 has on a header"),
            "{e}"
        );
    }
}

/// A heater or a temperature sensor on the MAX31865: refused by both
/// loads, so by `cargo fw plan` and `build` too; on a thermistor taken.
#[test]
fn an_rp2040_reads_no_rtd() {
    let heater = |sensor: &str| {
        format!(
            r#"heater "hotend" output="main:HE0" sensor="main:{sensor}" {{
    sensor-type "pt1000"
    max-temp 275
    max-target 260
    min-temp 0
    control "bang-bang" {{ hysteresis 2; }}
}}"#
        )
    };
    let probe = r#"temperature-sensor "chamber" sensor="main:PT100" { sensor-type "pt1000"; min-temp 0; max-temp 100; }"#;
    for (extra, want) in [
        (
            heater("PT100"),
            "heater `hotend`: `main:PT100` is an rtd input",
        ),
        (
            probe.to_string(),
            "temperature-sensor `chamber`: `main:PT100` is an rtd input",
        ),
    ] {
        let p = sht36("rtd", &extra);
        let e = PrinterConfig::load_firmware(&p, &opts())
            .unwrap_err()
            .to_string();
        assert!(e.contains(want) && e.contains("cannot read it"), "{e}");
        let e = PrinterConfig::load(&p, &opts()).unwrap_err().to_string();
        assert!(e.contains("not a thermistor"), "{e}");
    }
    // Nothing else of the node is read: placeholders stay buildable.
    for extra in [
        heater("TH0"),
        heater("TH0").replace("275", "\"PLACEHOLDER\""),
        r#"heater "hotend" output="main:HE0" sensor="PLACEHOLDER""#.to_string(),
    ] {
        let p = sht36("rtd-thermistor", &extra);
        PrinterConfig::load_firmware(&p, &opts()).unwrap();
    }
}

/// The Eddy USB's build hash changes once: `neopixel "off"` now enters
/// it, as on every STM32 device (user decision 4, 2026-12-16; hwtest 438
/// reflashes the Eddy). Both values pinned: the old one is what an Eddy
/// flashed before this change reports, refused by bring-up.
#[test]
fn the_eddy_usb_build_hash_changes_once() {
    let p = root().join("configs/printers/ender3-skr-mini-eddy.kdl");
    let cfg = PrinterConfig::load(&p, &opts()).unwrap();
    let i = cfg.devices.iter().position(|d| d.name == "eddy").unwrap();
    let want = cfg.expected_build(i);
    assert!(want.derived, "{want:?}");
    assert!(
        want.options.contains("neopixel \"off\""),
        "{}",
        want.options
    );
    // The options before: the same without the neopixel term.
    let derived = derive(&cfg.firmware_view(), i).unwrap();
    let mut before = BuildOptions::empty();
    for (k, v, _) in &derived.options {
        if *k != OptionKey::Neopixel {
            before.set(*k, v.clone());
        }
    }
    let old = before.image_build_hash(want.base, &[]);
    assert_ne!(old, want.hash);
    // Only the config half differs: the must-match word is the same.
    assert_eq!(old >> 32, want.hash >> 32);
    assert_eq!(
        (old, want.hash),
        (0x01a4_1440_12d1_698e, 0x01a4_1440_bf9d_460e),
        "{old:#018x} {:#018x}",
        want.hash
    );
}

/// The SHT36 V3 on its CAN link: the image's options. The LED chain stays
/// in them as the config says it; the build warns that it is not driven.
#[test]
fn an_rp2040_on_can() {
    let p = write(
        "can",
        "format-version 1\ndevice \"main\" board=\"mellow-fly-sht36-v3\" {\n\
         link \"can\" interface=\"can0\" id=\"sht36\" bitrate=500000; }\n\
         neopixel \"led\" output=\"main:RGB\" { count 1; }\n",
    );
    let view = PrinterConfig::load_firmware(&p, &opts()).unwrap();
    let o: Vec<(OptionKey, String)> = derive(&view, 0)
        .unwrap()
        .options
        .into_iter()
        .map(|(k, v, _)| (k, v))
        .collect();
    assert_eq!(get(&o, OptionKey::Link), Some("can"));
    assert_eq!(get(&o, OptionKey::CanBitrate), Some("500000"));
    assert_eq!(get(&o, OptionKey::Neopixel), Some("board"));
}
