// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of the RP2040 board rules (PWM slices, PIO-driven neopixels) and
//! of the BigTreeTech SKR Pico V1.0 board file.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::model::{BusKind, HeaderPinKind, HwPwm, LinkKind, Pull, ResourceKind, UartMode};
use crate::{Board, Diagnostic, Error, Target};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

fn boards_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/boards")
}

fn load_text(text: &str) -> Result<Board, Error> {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "kiseki-board-rp-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("t.board.kdl"), text).unwrap();
    Board::load(d.join("t.board.kdl"))
}

fn errors(text: &str) -> Vec<Diagnostic> {
    match load_text(text) {
        Ok(_) => panic!("expected an error:\n{text}"),
        Err(e) => e.0,
    }
}

fn has(errs: &[Diagnostic], needle: &str) -> bool {
    errs.iter().any(|d| d.message.contains(needle))
}

/// A small RP2040 board; `{OUT}` is replaced by the resources under test.
const RP: &str = r#"
format-version 1
board { name "RP test"; vendor "T"; revision "1"; }
mcu "RP2040" { hse-hz 12_000_000; bootloader "none"; flash-kib 2048; }
link "usb" { usb dp="USB_DP" dm="USB_DM"; }
{OUT}
"#;

fn rp(out: &str) -> String {
    RP.replace("{OUT}", out)
}

fn pwm_of(b: &Board, name: &str) -> HwPwm {
    match &b.resource(name).unwrap().kind {
        ResourceKind::PwmOutput(p) => p.pwm.clone().unwrap(),
        k => panic!("{name}: {k:?}"),
    }
}

/// The slice formula of RP2040 datasheet 2.19.2, Table 280: GPIO n is
/// slice (n / 2) mod 8, channel A for an even n.
#[test]
fn rp2040_slice_of_every_gpio() {
    use crate::timers::{parse_slice, rp2040_slice};
    for n in 0u8..=29 {
        let (s, c) = rp2040_slice(&format!("GPIO{n}")).unwrap();
        assert_eq!(s, (n / 2) % 8, "GPIO{n}");
        assert_eq!(c, if n % 2 == 0 { 1 } else { 2 }, "GPIO{n}");
    }
    // Spot checks against the table itself: GPIO16 is PWM0 A, GPIO29 PWM6 B.
    assert_eq!(rp2040_slice("GPIO16"), Some((0, 1)));
    assert_eq!(rp2040_slice("GPIO29"), Some((6, 2)));
    for bad in ["GPIO30", "PA0", "USB_DP", "GPIO"] {
        assert_eq!(rp2040_slice(bad), None, "{bad}");
    }
    assert_eq!(parse_slice("PWM0_A"), Some((0, 1)));
    assert_eq!(parse_slice("PWM7_B"), Some((7, 2)));
    for bad in [
        "PWM8_A", "PWM1_C", "PWM1A", "PWM_A", "PWM01_A", "pwm1_a", "TIM1_CH1",
    ] {
        assert_eq!(parse_slice(bad), None, "{bad}");
    }
}

#[test]
fn rp2040_pwm_slice_channels() {
    let b = load_text(&rp(r#"
pwm-output "F1" pin="GPIO17" active-low=#false pwm="PWM0_B"
pwm-output "F2" pin="GPIO18" active-low=#false pwm="PWM1_A" pwm-hz=25000
pwm-output "F3" pin="GPIO19" active-low=#false pwm="PWM1_B" pwm-hz=25000
"#))
    .unwrap();
    let f1 = pwm_of(&b, "F1");
    assert_eq!((f1.timer, f1.channel, f1.slice), (0, 2, true));
    assert_eq!(f1.hz, HwPwm::DEFAULT_HZ);
    assert_eq!(f1.name(), "PWM0_B");
    assert_eq!(pwm_of(&b, "F2").name(), "PWM1_A");

    // The wrong slice or channel for the pin names the right one.
    let e = errors(&rp(
        r#"pwm-output "F" pin="GPIO17" active-low=#false pwm="PWM0_A""#,
    ));
    assert!(
        has(&e, "pin GPIO17 has no PWM0_A; its PWM channel is PWM0_B"),
        "{e:?}"
    );
    let e = errors(&rp(
        r#"pwm-output "F" pin="GPIO20" active-low=#false pwm="PWM3_A""#,
    ));
    assert!(has(&e, "its PWM channel is PWM2_A"), "{e:?}");
    // GPIO0 and GPIO16 share PWM0 A: one pwm-output per channel.
    let e = errors(&rp(r#"
pwm-output "A" pin="GPIO0" active-low=#false pwm="PWM0_A"
pwm-output "B" pin="GPIO16" active-low=#false pwm="PWM0_A"
"#));
    assert!(
        has(&e, "PWM0_A is already the PWM channel of pwm-output `A`"),
        "{e:?}"
    );
    // One frequency per slice.
    let e = errors(&rp(r#"
pwm-output "A" pin="GPIO18" active-low=#false pwm="PWM1_A" pwm-hz=100
pwm-output "B" pin="GPIO19" active-low=#false pwm="PWM1_B" pwm-hz=200
"#));
    assert!(
        has(
            &e,
            "on PWM slice 1, which pwm-output `A` runs at 100 Hz (one frequency per slice)"
        ),
        "{e:?}"
    );
    // An STM32 timer channel on an RP2040 is refused with the slice name.
    let e = errors(&rp(
        r#"pwm-output "F" pin="GPIO17" active-low=#false pwm="TIM3_CH1""#,
    ));
    assert!(has(&e, "the RP2040 has no timer channels"), "{e:?}");
    assert!(has(&e, r#"`pwm="PWM0_B"`"#), "{e:?}");
    // A heater never takes hardware PWM, on any chip.
    let e = errors(&rp(
        r#"heater "H" pin="GPIO21" active-low=#false pwm="PWM2_B""#,
    ));
    assert!(has(&e, "`heater` takes no `pwm=`"), "{e:?}");
    // Not a channel name at all.
    let e = errors(&rp(
        r#"pwm-output "F" pin="GPIO17" active-low=#false pwm="PWM0_C""#,
    ));
    assert!(
        has(&e, "is not a timer channel or a PWM slice channel"),
        "{e:?}"
    );
}

/// A slice channel on an STM32 board is refused; the STM32 boards'
/// timer channels and hashes are unchanged (`existing_board_hashes_are_pinned`).
#[test]
fn a_pwm_slice_on_an_stm32_is_refused() {
    let skr = std::fs::read_to_string(boards_dir().join("btt-skr-mini-e3-v3.0.board.kdl")).unwrap();
    let text = skr.replace(r#"pwm="TIM15_CH2""#, r#"pwm="PWM2_A""#);
    assert_ne!(text, skr);
    let e = errors(&text);
    assert!(
        has(
            &e,
            "`PWM2_A` is an RP2040 PWM slice channel; STM32G0B1RE has timer channels"
        ),
        "{e:?}"
    );
}

/// An RP2040 drives a neopixel line from PIO: no `timer=` needed, and one
/// given is refused.
#[test]
fn rp2040_neopixel_takes_no_timer() {
    let b = load_text(&rp(r#"neopixel "RGB" pin="GPIO24""#)).unwrap();
    assert!(matches!(
        &b.resource("RGB").unwrap().kind,
        ResourceKind::Neopixel { pin, timer: None } if pin.as_str() == "GPIO24"
    ));
    let e = errors(&rp(r#"neopixel "RGB" pin="GPIO24" timer="TIM1_CH1""#));
    assert!(
        has(&e, "an RP2040 drives an addressable LED line from PIO"),
        "{e:?}"
    );
}

/// The SKR Pico V1.0 board file: every pin, bus and object as read from
/// the vendor schematic.
#[test]
fn skr_pico_board_facts() {
    let b = Board::load(boards_dir().join("btt-skr-pico-v1.0.board.kdl")).unwrap();
    assert_eq!(b.id, "btt-skr-pico-v1.0");
    assert_eq!(b.info.placeholder, None);
    assert!(!b.info.simulated);
    assert_eq!(b.mcu.chip, "RP2040");
    assert_eq!(b.mcu.hse_hz, Some(12_000_000));
    assert_eq!(b.mcu.flash_kib, 2048);
    assert_eq!(b.mcu.app_offset(), 0);
    assert_eq!(b.links.len(), 1);
    assert_eq!(b.links[0].name, "usb");
    assert_eq!(b.status_led(), None);

    // The drivers' UART: UART1 on GPIO8/GPIO9, TX through 1 kOhm.
    assert_eq!(b.buses.len(), 1);
    match &b.buses[0].kind {
        BusKind::Uart { pins, mode, .. } => {
            assert_eq!(b.buses[0].name, "TMC-UART-BUS");
            assert_eq!(pins.periph, "UART1");
            assert_eq!(pins.tx.as_ref().unwrap().as_str(), "GPIO8");
            assert_eq!(pins.rx.as_ref().unwrap().as_str(), "GPIO9");
            assert_eq!(*mode, Some(UartMode::SingleWireResistor));
        }
        k => panic!("{k:?}"),
    }

    // Steppers in board order: (name, STEP, DIR, EN, address, DIAG, jumper, connector).
    let want = [
        ("X", "GPIO11", "GPIO10", "GPIO12", 0, "GPIO4", "X-DIAG", "X"),
        ("Y", "GPIO6", "GPIO5", "GPIO7", 2, "GPIO3", "Y-DIAG", "Y"),
        (
            "Z", "GPIO19", "GPIO28", "GPIO2", 1, "GPIO25", "Z-DIAG", "Z1",
        ),
        (
            "E", "GPIO14", "GPIO13", "GPIO15", 3, "GPIO16", "E0-DIAG", "E",
        ),
    ];
    let steppers: Vec<_> = b.steppers().collect();
    assert_eq!(steppers.len(), 4);
    for ((r, s), (name, step, dir, en, addr, diag, jumper, conn)) in steppers.iter().zip(want) {
        assert_eq!(r.name, name);
        assert_eq!(s.connector, conn);
        assert_eq!(s.step.pin.as_str(), step, "{name}");
        assert!(!s.step.active_low);
        assert_eq!(s.dir.pin.as_str(), dir, "{name}");
        assert_eq!(s.enable.pin.as_str(), en, "{name}");
        assert!(s.enable.active_low, "{name}");
        let d = s.driver.as_ref().unwrap();
        assert_eq!(d.kind, crate::model::DriverKind::Tmc2209);
        let u = d.uart.as_ref().unwrap();
        assert_eq!(
            (u.bus.as_str(), u.address),
            ("TMC-UART-BUS", addr),
            "{name}"
        );
        assert_eq!(d.sense_ohm, Some(0.11));
        let g = d.diag.as_ref().unwrap();
        assert_eq!(g.pin.as_str(), diag, "{name}");
        assert_eq!(g.jumper.as_deref(), Some(jumper), "{name}");
    }
    assert_eq!(steppers[2].1.also_connectors, ["Z2"]);

    // Power outputs: heaters on plain pins, fans on their PWM slices.
    for (name, pin, heater) in [
        ("HB", "GPIO21", true),
        ("HE", "GPIO23", true),
        ("FAN1", "GPIO17", false),
        ("FAN2", "GPIO18", false),
        ("FAN3", "GPIO20", false),
    ] {
        let (o, is_heater) = match &b.resource(name).unwrap().kind {
            ResourceKind::Heater(o) => (o, true),
            ResourceKind::PwmOutput(o) => (o, false),
            k => panic!("{name}: {k:?}"),
        };
        assert_eq!(is_heater, heater, "{name}");
        assert_eq!(o.pin.as_str(), pin, "{name}");
        assert!(!o.active_low, "{name}");
        assert_eq!(o.connector.as_deref(), Some(name), "{name}");
        assert_eq!(o.pwm.is_none(), heater, "{name}");
    }
    assert_eq!(pwm_of(&b, "FAN1").name(), "PWM0_B");
    assert_eq!(pwm_of(&b, "FAN2").name(), "PWM1_A");
    assert_eq!(pwm_of(&b, "FAN3").name(), "PWM2_A");

    // Thermistors: board order TH0 then THB (ADC channel 0 = TH0 on AIN1).
    let therms: Vec<(&str, &str, u32)> = b
        .resources
        .iter()
        .filter_map(|r| match &r.kind {
            ResourceKind::Thermistor(t) => Some((r.name.as_str(), t.pin.as_str(), t.pullup_ohm)),
            _ => None,
        })
        .collect();
    assert_eq!(therms, [("TH0", "GPIO27", 4700), ("THB", "GPIO26", 4700)]);

    // Endstop inputs, buffered: external pull-up, no MCU pull.
    let inputs: Vec<(&str, &str)> = b
        .inputs()
        .map(|(r, i)| {
            assert_eq!(i.external_pull, Pull::Up, "{}", r.name);
            assert_eq!(i.pull, Pull::None, "{}", r.name);
            (r.name.as_str(), i.pin.as_str())
        })
        .collect();
    assert_eq!(
        inputs,
        [
            ("X-STOP", "GPIO4"),
            ("Y-STOP", "GPIO3"),
            ("Z-STOP", "GPIO25"),
            ("E0-STOP", "GPIO16")
        ]
    );

    // The RGB line: PIO-driven, no timer.
    assert!(matches!(
        &b.resource("RGB").unwrap().kind,
        ResourceKind::Neopixel { pin, timer: None } if pin.as_str() == "GPIO24"
    ));

    // Headers.
    let sig = |r: &str| match b.lookup(r).unwrap() {
        Target::HeaderPin { pin: p, .. } => match &p.kind {
            HeaderPinKind::Signal { pin, pull, .. } => (pin.as_str().to_string(), *pull),
            k => panic!("{r}: {k:?}"),
        },
        t => panic!("{r}: {t:?}"),
    };
    assert_eq!(sig("PROBE.2"), ("GPIO22".into(), Pull::Up));
    assert_eq!(sig("SERVOS.3"), ("GPIO29".into(), Pull::None));
    assert_eq!(sig("LASER.1"), ("GPIO20".into(), Pull::None));
    assert_eq!(sig("PI.4"), ("GPIO1".into(), Pull::None));
    assert_eq!(sig("PI.5"), ("GPIO0".into(), Pull::None));
    assert!(b.lookup("PROBE.1").unwrap().pin().is_none());
    assert!(b.lookup("SERVOS.2").unwrap().pin().is_none());

    // DIAG jumpers to the endstop inputs.
    let jumpers: Vec<(&str, &str, &str)> = b
        .jumpers
        .iter()
        .map(|j| (j.name.as_str(), j.connects.as_str(), j.to.as_str()))
        .collect();
    assert_eq!(
        jumpers,
        [
            ("X-DIAG", "X.diag", "X-STOP"),
            ("Y-DIAG", "Y.diag", "Y-STOP"),
            ("Z-DIAG", "Z.diag", "Z-STOP"),
            ("E0-DIAG", "E.diag", "E0-STOP")
        ]
    );
    // Nothing else: every resource is one of the above.
    assert_eq!(
        b.resources.len(),
        4 + 5 + 2 + 4 + 1 + 4,
        "{:#?}",
        b.resources
    );
    assert!(b.eddy_probes.is_empty());
}

/// A CAN link on an RP2040: the firmware's controller on PIO1, on any two
/// GPIOs; nothing else, and an STM32 has no PIO.
#[test]
fn rp2040_can_link() {
    let can = |s: &str| rp(&format!("link \"can\" {{ can {s}; }}"));
    let b = load_text(&can(r#""PIO1" rx="GPIO1" tx="GPIO0""#)).unwrap();
    assert_eq!(b.links.len(), 2);
    for periph in ["PIO0", "PIO2", "FDCAN1", "pio1"] {
        let e = errors(&can(&format!(r#""{periph}" rx="GPIO1" tx="GPIO0""#)));
        assert!(has(&e, "is no CAN controller of the RP2040"), "{e:?}");
    }
    let e = errors(&can(r#""PIO1" rx="USB_DM" tx="GPIO0""#));
    assert!(has(&e, "`USB_DM` cannot carry CAN"), "{e:?}");
    let stm = std::fs::read_to_string(boards_dir().join("btt-ebb36-v1.2.board.kdl"))
        .unwrap()
        .replace("can \"FDCAN2\"", "can \"PIO1\"");
    assert!(stm.contains("can \"PIO1\""));
    let e = errors(&stm);
    assert!(
        has(&e, "`PIO1` is no CAN controller of the STM32G0B1"),
        "{e:?}"
    );
}

/// The SHT36 V3: USB first (the default), CAN on GPIO1 and GPIO0.
#[test]
fn the_sht36_v3_has_both_links() {
    let b = Board::load(boards_dir().join("mellow-fly-sht36-v3.board.kdl")).unwrap();
    let links: Vec<&str> = b.links.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(links, ["usb", "can"]);
    match &b.links[1].kind {
        LinkKind::Can { periph, rx, tx } => {
            assert_eq!(
                (periph.as_str(), rx.as_str(), tx.as_str()),
                ("PIO1", "GPIO1", "GPIO0")
            );
        }
        k => panic!("{k:?}"),
    }
}
