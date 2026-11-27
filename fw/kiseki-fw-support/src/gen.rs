// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Board file -> firmware resource tables (used by `build.rs`).
//!
//! Index rules (the host configures resources by index; names never go over
//! the wire, docs/board-definition.md):
//!
//! * **Motor `i`** is the `i`-th `stepper` resource in resolved board order.
//!   It is fully determined by the board file, so the board hash covers it.
//! * **Pin `j`** (scheduled toggles, `kiseki/pin/schedule`): first every `led`
//!   resource in board order, then the build's spare pins
//!   (`KISEKI_SPARE_PINS`) in the order given. Only these harmless outputs are
//!   exposed: `heater` and `fan` are safety-relevant power outputs and
//!   `output` (e.g. `PS-ON`) can switch mains equipment, so none of them is
//!   a plain toggle pin. Spare pins are a device-instance choice and are NOT
//!   covered by the board hash. PROPOSED (docs/decisions.md).
//! * **Input `k`** (trigger conditions, `Pins::read_input`): every `input`
//!   resource in board order (SKR: 0 X-STOP, 1 Y-STOP, 2 Z-STOP, 3 E0-STOP,
//!   4 PWR-DET, 5 SD-DET). Covered by the board hash. The MCU pull is off for
//!   every one: the board file's `pull` is about external parts and
//!   `"none"` is taken literally. PROPOSED.
//!
//! * **Driver register bus** (`kiseki/driver/reg`): a stepper whose `driver`
//!   is a `tmc2209` with `uart-bus "<bus>" address=N` reports
//!   `DriverInfo { Tmc2209, N }`; all such drivers must share one
//!   `uart-bus` with `mode "single-wire-resistor"` and both TX and RX
//!   (TX joins the driver line through a resistor, RX taps it directly, so
//!   the MCU receives its own transmission). Other modes are refused at
//!   build time until implemented. Covered by the board hash. PROPOSED.
//!
//! Never exposed, but driven by the firmware from boot:
//!
//! * every `heater` and `fan` is **held at its inactive level** (driven
//!   push-pull right after HAL init, kept so for the life of the image);
//! * every `output` (e.g. `PS-ON`, active level unverified, depends on the
//!   attached module) is **explicitly left hi-Z** (input, no pull): driving
//!   it either way could switch a PSU.

use kiseki_board::Target;
use kiseki_board::model::{BusKind, DriverKind, HeaderPinKind, Pin, Pull, ResourceKind, UartMode};
use std::fmt::Write as _;

/// A pin with its active level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sig {
    /// MCU pin name (`"PB13"`), which is also the Embassy peripheral name.
    pub pin: String,
    /// Active low.
    pub active_low: bool,
}

/// One motor (stepper port).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Motor {
    /// Resource name (`"X"`).
    pub name: String,
    /// STEP.
    pub step: Sig,
    /// DIR (active = positive steps).
    pub dir: Sig,
    /// ENABLE (active = driver energised).
    pub enable: Sig,
    /// TMC2209 address on the driver bus, if the driver has one.
    pub driver_address: Option<u8>,
}

/// The single-wire UART shared by the motors' drivers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverBus {
    /// Bus name (`"TMC"`).
    pub name: String,
    /// Peripheral (`"USART4"`).
    pub periph: String,
    /// TX pin.
    pub tx: String,
    /// RX pin.
    pub rx: String,
}

/// One exposed output pin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutPin {
    /// Resource name or spare-pin reference (`"STATUS"`, `"IO.1"`).
    pub name: String,
    /// The pin.
    pub sig: Sig,
}

/// Everything the firmware drives, in index order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resources {
    /// Motors by index.
    pub motors: Vec<Motor>,
    /// Exposed output pins by index.
    pub pins: Vec<OutPin>,
    /// Index in `pins` of the status LED, if the board has one.
    pub status_led: Option<usize>,
    /// Heaters and fans: held at their inactive level, never exposed.
    pub held: Vec<OutPin>,
    /// `output`s: left hi-Z (input, no pull), never driven.
    pub hiz: Vec<OutPin>,
    /// Digital inputs by index.
    pub inputs: Vec<InPin>,
    /// Driver register bus, if any motor has one.
    pub driver_bus: Option<DriverBus>,
}

/// One digital input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InPin {
    /// Resource name (`"X-STOP"`).
    pub name: String,
    /// MCU pin.
    pub pin: String,
    /// Board's external pull (informational; the MCU pull stays off).
    pub pull: Pull,
}

/// A pin as (GPIO port index, A = 0, and pin number), e.g. `PB13` -> (1, 13).
pub fn port_pin(pin: &str) -> Option<(u8, u8)> {
    let rest = pin.strip_prefix('P')?;
    let mut c = rest.chars();
    let port = c.next()?;
    let n: u8 = c.as_str().parse().ok()?;
    if !port.is_ascii_uppercase() || n > 15 {
        return None;
    }
    Some(((port as u8).checked_sub(b'A')?, n))
}

/// Pins the panic handler forces to their safe level: (port, pin, high).
/// Driver enables and STEP inactive, heaters and fans inactive.
pub fn safe_levels(r: &Resources) -> Vec<(u8, u8, bool)> {
    let mut v = Vec::new();
    let mut add = |s: &Sig| {
        if let Some((port, n)) = port_pin(&s.pin) {
            // Inactive level: high when active-low.
            v.push((port, n, s.active_low));
        }
    };
    for m in &r.motors {
        add(&m.enable);
        add(&m.step);
    }
    for h in &r.held {
        add(&h.sig);
    }
    v
}

/// Check a blink pin given by `KISEKI_STATUS_PIN` (boards without `led`):
/// a valid MCU pin not used on-board (heater, fan, output, stepper, bus,
/// link, SWD, any resource).
pub fn status_pin(device: &kiseki_board::Device<'_>, name: &str) -> Result<Sig, String> {
    let pin = Pin::parse(name).ok_or_else(|| format!("status pin `{name}` is not an MCU pin"))?;
    if device.reserved_pins.contains(&pin) {
        return Err(format!("status pin `{name}` is used on-board"));
    }
    Ok(Sig {
        pin: pin.as_str().to_string(),
        active_low: false,
    })
}

fn sig(s: &kiseki_board::model::Signal) -> Sig {
    Sig {
        pin: s.pin.as_str().to_string(),
        active_low: s.active_low,
    }
}

/// Build the tables for a resolved device. `spare` are board references
/// (`"IO.1"`, `"EXP1.3"`) to header signal pins that are not used on-board.
pub fn resources(device: &kiseki_board::Device<'_>, spare: &[&str]) -> Result<Resources, String> {
    let board = device.board;
    let mut motors = Vec::new();
    let mut pins = Vec::new();
    let mut held = Vec::new();
    let mut hiz = Vec::new();
    let mut inputs = Vec::new();
    let mut driver_bus: Option<DriverBus> = None;
    for r in &board.resources {
        match &r.kind {
            ResourceKind::Stepper(s) => {
                let mut driver_address = None;
                if let Some(d) = &s.driver
                    && d.kind == DriverKind::Tmc2209
                    && let Some(u) = &d.uart
                {
                    let bus = driver_uart_bus(board, &u.bus)
                        .map_err(|e| format!("stepper `{}`: {e}", r.name))?;
                    if let Some(b) = &driver_bus
                        && *b != bus
                    {
                        return Err(format!(
                            "stepper `{}`: drivers on two buses (`{}`, `{}`); one driver bus is supported",
                            r.name, b.name, bus.name
                        ));
                    }
                    if u.address > 3 {
                        return Err(format!(
                            "stepper `{}`: TMC2209 address {} above 3",
                            r.name, u.address
                        ));
                    }
                    driver_bus = Some(bus);
                    driver_address = Some(u.address);
                }
                motors.push(Motor {
                    name: r.name.clone(),
                    step: sig(&s.step),
                    dir: sig(&s.dir),
                    enable: sig(&s.enable),
                    driver_address,
                });
            }
            ResourceKind::Led(o) => pins.push(OutPin {
                name: r.name.clone(),
                sig: Sig {
                    pin: o.pin.as_str().to_string(),
                    active_low: o.active_low,
                },
            }),
            ResourceKind::Heater(o) | ResourceKind::Fan(o) => held.push(OutPin {
                name: r.name.clone(),
                sig: Sig {
                    pin: o.pin.as_str().to_string(),
                    active_low: o.active_low,
                },
            }),
            ResourceKind::Output(o) => hiz.push(OutPin {
                name: r.name.clone(),
                sig: Sig {
                    pin: o.pin.as_str().to_string(),
                    active_low: o.active_low,
                },
            }),
            ResourceKind::Input(i) => inputs.push(InPin {
                name: r.name.clone(),
                pin: i.pin.as_str().to_string(),
                pull: i.pull,
            }),
            _ => {}
        }
    }
    let status_led = board
        .status_led()
        .and_then(|(r, _)| pins.iter().position(|p| p.name == r.name));
    for reference in spare {
        let target = board
            .lookup(reference)
            .map_err(|e| format!("spare pin `{reference}`: {e}"))?;
        let pin = match &target {
            Target::HeaderPin { pin, .. } => match &pin.kind {
                HeaderPinKind::Signal { pin, .. } => pin.clone(),
                _ => return Err(format!("spare pin `{reference}` is not a signal pin")),
            },
            _ => {
                return Err(format!(
                    "spare pin `{reference}` must be a header pin (`<header>.<number>`)"
                ));
            }
        };
        if device.reserved_pins.contains(&pin) {
            return Err(format!(
                "spare pin `{reference}` ({}) is used on-board",
                pin.as_str()
            ));
        }
        if pins.iter().any(|p| p.sig.pin == pin.as_str()) {
            return Err(format!(
                "spare pin `{reference}` ({}) is listed twice",
                pin.as_str()
            ));
        }
        pins.push(OutPin {
            name: (*reference).to_string(),
            sig: Sig {
                pin: pin.as_str().to_string(),
                active_low: false,
            },
        });
    }
    if motors.len() > 255 || pins.len() > 255 || inputs.len() > 255 {
        return Err("more than 255 motors or pins".into());
    }
    Ok(Resources {
        motors,
        pins,
        status_led,
        held,
        hiz,
        inputs,
        driver_bus,
    })
}

/// The `uart-bus` named `name`, checked to be usable as a driver bus.
fn driver_uart_bus(board: &kiseki_board::Board, name: &str) -> Result<DriverBus, String> {
    let bus = board
        .buses
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("no uart-bus `{name}`"))?;
    let BusKind::Uart { pins, mode } = &bus.kind else {
        return Err(format!("bus `{name}` is not a uart-bus"));
    };
    if *mode != Some(UartMode::SingleWireResistor) {
        return Err(format!(
            "uart-bus `{name}`: only mode \"single-wire-resistor\" is implemented"
        ));
    }
    let (Some(tx), Some(rx)) = (&pins.tx, &pins.rx) else {
        return Err(format!("uart-bus `{name}`: needs both tx and rx"));
    };
    Ok(DriverBus {
        name: name.to_string(),
        periph: pins.periph.clone(),
        tx: tx.as_str().to_string(),
        rx: rx.as_str().to_string(),
    })
}

/// Interrupt of a USART on the STM32G0 (G0B1/G0C1 vector names in
/// embassy-stm32 / stm32-metapac).
pub fn stm32g0_usart_irq(periph: &str) -> Option<&'static str> {
    match periph {
        "USART1" => Some("USART1"),
        "USART2" => Some("USART2_LPUART2"),
        "USART3" | "USART4" | "USART5" | "USART6" => Some("USART3_4_5_6_LPUART1"),
        _ => None,
    }
}

/// Rust source for `board.rs`: counts, names and macros that move the pins
/// out of Embassy's peripherals into `crate::hal` types. Expects
/// `crate::hal::MotorPins::new(step, step_low, dir, dir_low, enable,
/// enable_low)` and `crate::hal::OutPin::new(pin, active_low)`.
pub fn render(r: &Resources) -> String {
    let mut s = String::new();
    let names = |v: Vec<&str>| {
        v.iter()
            .map(|n| format!("{n:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(
        s,
        "/// Motors (board `stepper`s in order); motor index = position.\n\
         pub const MOTOR_COUNT: usize = {};\n\
         /// Motor names by index (for logs; never on the wire).\n\
         pub const MOTOR_NAMES: [&str; MOTOR_COUNT] = [{}];",
        r.motors.len(),
        names(r.motors.iter().map(|m| m.name.as_str()).collect())
    );
    let _ = writeln!(
        s,
        "/// Exposed output pins (`led`s, then spare pins); pin index = position.\n\
         pub const PIN_COUNT: usize = {};\n\
         /// Pin names by index (for logs; never on the wire).\n\
         pub const PIN_NAMES: [&str; PIN_COUNT] = [{}];\n\
         /// MCU pin of each exposed pin.\n\
         pub const PIN_MCU: [&str; PIN_COUNT] = [{}];\n\
         /// Index of the status LED among the pins.\n\
         pub const STATUS_LED_INDEX: Option<usize> = {:?};",
        r.pins.len(),
        names(r.pins.iter().map(|p| p.name.as_str()).collect()),
        names(r.pins.iter().map(|p| p.sig.pin.as_str()).collect()),
        r.status_led
    );
    let list = |v: Vec<String>| v.join(", ");
    let _ = writeln!(
        s,
        "/// Heaters and fans held inactive (never exposed).\n\
         pub const HELD_NAMES: [&str; {}] = [{}];\n\
         /// Takes the heater and fan pins and drives them inactive.\n\
         macro_rules! hold_power_outputs {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use hold_power_outputs;",
        r.held.len(),
        names(r.held.iter().map(|p| p.name.as_str()).collect()),
        list(
            r.held
                .iter()
                .map(|p| format!(
                    "crate::hal::OutPin::new($p.{}, {})",
                    p.sig.pin, p.sig.active_low
                ))
                .collect()
        )
    );
    let _ = writeln!(
        s,
        "/// `output`s left hi-Z (active level unverified; never driven).\n\
         pub const HIZ_NAMES: [&str; {}] = [{}];\n\
         /// Takes the `output` pins and configures them as inputs without pull.\n\
         macro_rules! hiz_outputs {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use hiz_outputs;",
        r.hiz.len(),
        names(r.hiz.iter().map(|p| p.name.as_str()).collect()),
        list(
            r.hiz
                .iter()
                .map(|p| format!("crate::hal::InPin::new($p.{})", p.sig.pin))
                .collect()
        )
    );
    let _ = writeln!(
        s,
        "/// Digital inputs (board `input`s in order); input index = position.\n\
         pub const INPUT_COUNT: usize = {};\n\
         /// Input names by index (for logs; never on the wire).\n\
         pub const INPUT_NAMES: [&str; INPUT_COUNT] = [{}];\n\
         /// Takes the input pins (MCU pull off).\n\
         macro_rules! inputs {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use inputs;",
        r.inputs.len(),
        names(r.inputs.iter().map(|p| p.name.as_str()).collect()),
        list(
            r.inputs
                .iter()
                .map(|p| format!("crate::hal::InPin::new($p.{})", p.pin))
                .collect()
        )
    );
    let safe = safe_levels(r);
    let _ = writeln!(
        s,
        "/// (port, pin, high) the panic handler forces: enables, STEP, heaters, fans inactive.\n\
         pub const SAFE_LEVELS: [(u8, u8, bool); {}] = [{}];",
        safe.len(),
        list(
            safe.iter()
                .map(|(a, b, c)| format!("({a}, {b}, {c})"))
                .collect()
        )
    );
    let _ = writeln!(
        s,
        "/// TMC2209 address on the driver bus per motor (`None`: no register bus).\n\
         pub const DRIVER_ADDRESS: [Option<u8>; MOTOR_COUNT] = [{}];",
        list(
            r.motors
                .iter()
                .map(|m| format!("{:?}", m.driver_address))
                .collect()
        )
    );
    match &r.driver_bus {
        Some(b) => {
            let _ = writeln!(
                s,
                "/// Driver bus, for the boot log.\n\
                 pub const DRIVER_BUS: &str = \"{} on {} tx {} rx {}\";\n\
                 /// Takes the driver bus peripheral and pins: (uart, rx, tx).\n\
                 macro_rules! driver_uart {{ ($p:ident) => {{ ($p.{}, $p.{}, $p.{}) }}; }}\npub(crate) use driver_uart;",
                b.name, b.periph, b.tx, b.rx, b.periph, b.rx, b.tx
            );
        }
        None => {
            let _ = writeln!(
                s,
                "/// No driver bus.\npub const DRIVER_BUS: &str = \"none\";"
            );
        }
    }
    let motors: Vec<String> = r
        .motors
        .iter()
        .map(|m| {
            format!(
                "crate::hal::MotorPins::new($p.{}, {}, $p.{}, {}, $p.{}, {})",
                m.step.pin,
                m.step.active_low,
                m.dir.pin,
                m.dir.active_low,
                m.enable.pin,
                m.enable.active_low
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "/// Takes the motor pins out of the peripherals.\n\
         macro_rules! motor_pins {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use motor_pins;",
        motors.join(", ")
    );
    let pins: Vec<String> = r
        .pins
        .iter()
        .map(|p| {
            format!(
                "crate::hal::OutPin::new($p.{}, {})",
                p.sig.pin, p.sig.active_low
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "/// Takes the exposed output pins out of the peripherals.\n\
         macro_rules! out_pins {{ ($p:ident) => {{ [{}] }}; }}\npub(crate) use out_pins;",
        pins.join(", ")
    );
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kiseki_board::{Board, DeviceChoices};

    fn skr() -> Board {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../boards/btt-skr-mini-e3-v3.0.board.kdl"
        );
        Board::load(p).unwrap()
    }

    #[test]
    fn skr_motors_in_board_order() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[]).unwrap();
        let names: Vec<&str> = r.motors.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["X", "Y", "Z", "E"]);
        let x = &r.motors[0];
        assert_eq!(
            (
                x.step.pin.as_str(),
                x.dir.pin.as_str(),
                x.enable.pin.as_str()
            ),
            ("PB13", "PB12", "PB14")
        );
        assert!(!x.step.active_low && !x.dir.active_low && x.enable.active_low);
        assert_eq!(r.motors[3].enable.pin, "PD1");
    }

    #[test]
    fn skr_pins_are_only_the_led() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[]).unwrap();
        assert_eq!(r.pins.len(), 1);
        assert_eq!(r.pins[0].name, "STATUS");
        assert_eq!(r.pins[0].sig.pin, "PD8");
        assert_eq!(r.status_led, Some(0));
        // No heater, fan or PS-ON pin is exposed.
        for forbidden in ["PC8", "PC9", "PC6", "PC7", "PB15", "PC13"] {
            assert!(r.pins.iter().all(|p| p.sig.pin != forbidden));
        }
    }

    #[test]
    fn spare_pins_append_and_are_checked() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &["IO.1", "EXP1.3"]).unwrap();
        let p: Vec<(&str, &str)> = r
            .pins
            .iter()
            .map(|p| (p.name.as_str(), p.sig.pin.as_str()))
            .collect();
        assert_eq!(p, [("STATUS", "PD8"), ("IO.1", "PD5"), ("EXP1.3", "PD6")]);
        // Not header pins, power pins, on-board pins, duplicates.
        assert!(resources(&d, &["HE0"]).is_err());
        assert!(resources(&d, &["@PD5"]).is_err());
        assert!(resources(&d, &["EXP1.1"]).is_err());
        assert!(resources(&d, &["SPI1.4"]).is_err()); // PA5, SPI1 bus
        assert!(resources(&d, &["IO.1", "IO.1"]).is_err());
        assert!(resources(&d, &["NOPE.1"]).is_err());
    }

    #[test]
    fn skr_heaters_and_fans_held_inactive() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[]).unwrap();
        let held: Vec<&str> = r.held.iter().map(|p| p.sig.pin.as_str()).collect();
        // Every heater and fan in the board file is held.
        for res in &b.resources {
            if let ResourceKind::Heater(o) | ResourceKind::Fan(o) = &res.kind {
                assert!(held.contains(&o.pin.as_str()), "{}", res.name);
            }
        }
        assert_eq!(held, ["PC9", "PC8", "PC6", "PC7", "PB15"]);
        assert!(r.held.iter().all(|p| !p.sig.active_low));
        let hiz: Vec<&str> = r.hiz.iter().map(|p| p.sig.pin.as_str()).collect();
        assert_eq!(hiz, ["PC13"]);
        // Held pins are in the panic list at their inactive (low) level;
        // enables (active low) are forced high.
        let safe = safe_levels(&r);
        assert!(safe.contains(&(2, 9, false)) && safe.contains(&(1, 15, false)));
        assert!(safe.contains(&(1, 14, true)) && safe.contains(&(3, 1, true)));
        assert!(!safe.iter().any(|&(p, n, _)| (p, n) == (2, 13)));
        let s = render(&r);
        assert!(s.contains(
            "hold_power_outputs { ($p:ident) => { [crate::hal::OutPin::new($p.PC9, false)"
        ));
        assert!(s.contains("hiz_outputs { ($p:ident) => { [crate::hal::InPin::new($p.PC13)] }"));
    }

    #[test]
    fn skr_inputs_in_board_order() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[]).unwrap();
        let v: Vec<(&str, &str)> = r
            .inputs
            .iter()
            .map(|i| (i.name.as_str(), i.pin.as_str()))
            .collect();
        assert_eq!(
            v,
            [
                ("X-STOP", "PC0"),
                ("Y-STOP", "PC1"),
                ("Z-STOP", "PC2"),
                ("E0-STOP", "PC15"),
                ("PWR-DET", "PC12"),
                ("SD-DET", "PC3")
            ]
        );
        assert_eq!(r.inputs[0].pull, Pull::UpExternal);
        assert!(render(&r).contains("pub const INPUT_COUNT: usize = 6;"));
    }

    #[test]
    fn status_pin_checked_like_spare_pins() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        assert_eq!(status_pin(&d, "PD5").unwrap().pin, "PD5");
        // heater, fan, output, stepper, TMC UART, USB, SWD, input, junk
        for bad in [
            "PC8", "PC6", "PC13", "PB13", "PC10", "PA12", "PA13", "PC0", "XX", "PZ99",
        ] {
            assert!(status_pin(&d, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn port_pin_parses() {
        assert_eq!(port_pin("PB13"), Some((1, 13)));
        assert_eq!(port_pin("PA0"), Some((0, 0)));
        assert_eq!(port_pin("PB16"), None);
        assert_eq!(port_pin("B1"), None);
    }

    #[test]
    fn render_mentions_every_pin() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &["IO.1"]).unwrap();
        let s = render(&r);
        assert!(s.contains("pub const MOTOR_COUNT: usize = 4;"));
        assert!(s.contains("[\"X\", \"Y\", \"Z\", \"E\"]"));
        assert!(s.contains("MotorPins::new($p.PB13, false, $p.PB12, false, $p.PB14, true)"));
        assert!(s.contains("OutPin::new($p.PD8, false), crate::hal::OutPin::new($p.PD5, false)"));
        assert!(s.contains("STATUS_LED_INDEX: Option<usize> = Some(0);"));
        assert!(s.contains(
            "DRIVER_ADDRESS: [Option<u8>; MOTOR_COUNT] = [Some(0), Some(2), Some(1), Some(3)];"
        ));
        assert!(s.contains("($p.USART4, $p.PC11, $p.PC10)"));
    }

    #[test]
    fn skr_driver_bus() {
        let b = skr();
        let d = b.resolve(&DeviceChoices::default()).unwrap();
        let r = resources(&d, &[]).unwrap();
        assert_eq!(
            r.driver_bus,
            Some(DriverBus {
                name: "TMC".into(),
                periph: "USART4".into(),
                tx: "PC10".into(),
                rx: "PC11".into(),
            })
        );
        let addrs: Vec<_> = r.motors.iter().map(|m| m.driver_address).collect();
        assert_eq!(addrs, [Some(0), Some(2), Some(1), Some(3)]);
        assert_eq!(stm32g0_usart_irq("USART4"), Some("USART3_4_5_6_LPUART1"));
        assert_eq!(stm32g0_usart_irq("UART9"), None);
    }
}
