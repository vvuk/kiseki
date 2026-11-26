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
//! * **Pin `j`** (scheduled toggles, `bullet/pin/toggle`): first every `led`
//!   resource in board order, then the build's spare pins
//!   (`BULLET_SPARE_PINS`) in the order given. Only these harmless outputs are
//!   exposed: `heater` and `fan` are safety-relevant power outputs and
//!   `output` (e.g. `PS-ON`) can switch mains equipment, so none of them is
//!   a plain toggle pin. Spare pins are a device-instance choice and are NOT
//!   covered by the board hash. PROPOSED (docs/decisions.md).

use bullet_board::Target;
use bullet_board::model::{HeaderPinKind, ResourceKind};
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
}

fn sig(s: &bullet_board::model::Signal) -> Sig {
    Sig {
        pin: s.pin.as_str().to_string(),
        active_low: s.active_low,
    }
}

/// Build the tables for a resolved device. `spare` are board references
/// (`"IO.1"`, `"EXP1.3"`) to header signal pins that are not used on-board.
pub fn resources(device: &bullet_board::Device<'_>, spare: &[&str]) -> Result<Resources, String> {
    let board = device.board;
    let mut motors = Vec::new();
    let mut pins = Vec::new();
    for r in &board.resources {
        match &r.kind {
            ResourceKind::Stepper(s) => motors.push(Motor {
                name: r.name.clone(),
                step: sig(&s.step),
                dir: sig(&s.dir),
                enable: sig(&s.enable),
            }),
            ResourceKind::Led(o) => pins.push(OutPin {
                name: r.name.clone(),
                sig: Sig {
                    pin: o.pin.as_str().to_string(),
                    active_low: o.active_low,
                },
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
    if motors.len() > 255 || pins.len() > 255 {
        return Err("more than 255 motors or pins".into());
    }
    Ok(Resources {
        motors,
        pins,
        status_led,
    })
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
    use bullet_board::{Board, DeviceChoices};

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
    }
}
