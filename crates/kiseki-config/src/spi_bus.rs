// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printer config's `spi-bus` node (`docs/config.md`, "SPI buses";
//! user decision 2026-12-08: a device's firmware opens an SPI bus only
//! when the printer config declares it, and each declared bus is its own
//! build option). It mirrors the printer `i2c-bus`. Two forms:
//!
//! * a board `spi-bus` by name: `spi-bus "drivers" from="main:SPI1"` (the
//!   wiring is the board's, hardware SPI or bit-banged as the board file
//!   says);
//! * three MCU pins, bit-banged: `spi-bus "drivers" sck="main:@PA5"
//!   miso="main:@PA6" mosi="main:@PA7"`.
//!
//! A TMC5160 (soldered, `driver bus="drivers"`, or a module in a socket,
//! `driver "tmc5160" sense-ohm=0.075 bus="drivers"`) names the bus it is
//! on. The device firmware drives an SPI bus for SPI stepper drivers only,
//! so a printer bus must be on the wires of the board's driver SPI bus
//! (the `spi-bus` its TMC5160 and socket entries name). Unlike an
//! `i2c-bus`, the pin form may be on a board bus's wires: it then means
//! the same wires bit-banged instead of the board's hardware SPI.

use crate::{Errs, Origin, Ref, parse};
use kiseki_board::model::{BusKind, DriverKind, ResourceKind};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

/// An `spi-bus` node as written.
#[derive(Clone, Debug)]
pub(crate) struct RawSpiBus {
    pub name: String,
    /// `from="<device>:<board spi-bus>"`.
    pub from: Option<Ref>,
    /// `sck=`, `miso=`, `mosi=`.
    pub pins: [Option<Ref>; 3],
    pub origin: Origin,
}

const PIN_KEYS: [&str; 3] = ["sck", "miso", "mosi"];

/// Parse an `spi-bus` node (the node line's properties are checked by the
/// caller's `shape`; it takes no children).
pub(crate) fn spi_bus(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawSpiBus> {
    let off = node.span().offset();
    let from = prop(node, "from").and_then(|e| parse::reference(ctx, e));
    let pins = PIN_KEYS.map(|k| prop(node, k).and_then(|e| parse::reference(ctx, e)));
    let written = PIN_KEYS.map(|k| prop(node, k).is_some());
    if prop(node, "from").is_some() {
        if written.iter().any(|w| *w) {
            ctx.err_help(
                off,
                format!("spi-bus `{name}`: `from=` gives the wiring (the board's bus); drop `sck=`, `miso=` and `mosi=`"),
                Some("a board bus's wiring is not overridable; the same wires bit-banged are `spi-bus \"<name>\" sck= miso= mosi=` without `from=`"),
            );
            return None;
        }
    } else if !written.iter().all(|w| *w) {
        ctx.err_help(
            off,
            format!("spi-bus `{name}` needs its wiring: `sck=`, `miso=` and `mosi=` pins (bit-banged), or a board bus by `from=\"<device>:<board spi-bus>\"`"),
            Some("e.g. `spi-bus \"drivers\" from=\"main:SPI1\"`"),
        );
        return None;
    }
    if !children(node).is_empty() {
        ctx.err(off, format!("spi-bus `{name}` takes no children"));
        return None;
    }
    Some(RawSpiBus {
        name,
        from,
        pins,
        origin: ctx.origin(off),
    })
}

/// A resolved printer `spi-bus`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpiBusConfig {
    /// Its name in the printer config.
    pub name: String,
    /// Index of the device it is on.
    pub device: usize,
    /// The board `spi-bus` it names (`from=`); `None`: pins, bit-banged.
    pub board_bus: Option<String>,
    /// MCU pins: SCK, MISO, MOSI.
    pub pins: [String; 3],
    /// `sck=`, `miso=`, `mosi=` as written (resource part), for the pin
    /// form.
    pub pin_refs: Option<[String; 3]>,
    /// Where the node is.
    pub origin: Origin,
}

impl SpiBusConfig {
    /// The value of the image's `spi-bus` build option: the board bus's
    /// name, or the three MCU pins, `@<sck>,@<miso>,@<mosi>` (however they
    /// were written, so equal wiring gives one image).
    pub fn option_value(&self) -> String {
        match &self.board_bus {
            Some(b) => b.clone(),
            None => self
                .pins
                .iter()
                .map(|p| format!("@{p}"))
                .collect::<Vec<_>>()
                .join(","),
        }
    }
}

/// A board's `spi-bus` by name: its MCU pins (SCK, MISO, MOSI).
fn board_bus(b: &kiseki_board::Board, name: &str) -> Option<[String; 3]> {
    match b.bus("spi-bus", name).map(|x| &x.kind) {
        Some(BusKind::Spi {
            sck, miso, mosi, ..
        }) => Some([
            sck.as_str().to_string(),
            miso.as_str().to_string(),
            mosi.as_str().to_string(),
        ]),
        _ => None,
    }
}

/// The names of a board's `spi-bus` nodes.
fn board_bus_names(b: &kiseki_board::Board) -> Vec<&str> {
    b.buses
        .iter()
        .filter(|x| matches!(x.kind, BusKind::Spi { .. }))
        .map(|x| x.name.as_str())
        .collect()
}

/// The board `spi-bus` its SPI drivers are on (a soldered TMC5160's or a
/// socket's `spi-bus`), by name, with its pins.
pub fn driver_bus(b: &kiseki_board::Board) -> Option<(String, [String; 3])> {
    b.resources.iter().find_map(|r| match &r.kind {
        ResourceKind::Stepper(s) => {
            let d = s.driver.as_ref()?;
            let sp = d.spi.as_ref()?;
            matches!(d.kind, DriverKind::Tmc5160 | DriverKind::Socket)
                .then(|| board_bus(b, &sp.bus).map(|p| (sp.bus.clone(), p)))
                .flatten()
        }
        _ => None,
    })
}

/// Resolve the printer's `spi-bus` nodes against the devices: the board
/// bus or the pins, one printer bus per board bus and per wire set, one
/// per device (one driver SPI bus per image), and on the wires of the
/// board's driver SPI bus.
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    raw: Vec<RawSpiBus>,
    e: &mut Errs,
) -> Vec<SpiBusConfig> {
    let mut out: Vec<SpiBusConfig> = Vec::new();
    for r in raw {
        let resolved = if let Some(f) = &r.from {
            let Some(d) = find_dev(e, f) else { continue };
            let b = &devices[d].board;
            let Some(pins) = board_bus(b, &f.resource) else {
                let names = board_bus_names(b);
                e.at(
                    &f.origin,
                    format!(
                        "spi-bus `{}`: board `{}` has no spi-bus `{}`{}",
                        r.name,
                        b.id,
                        f.resource,
                        b.found(&f.resource)
                    ),
                    Some(format!(
                        "{}board spi buses: {}",
                        did_you_mean(&f.resource, names.iter().copied()),
                        if names.is_empty() {
                            "none".to_string()
                        } else {
                            names.join(", ")
                        }
                    )),
                );
                continue;
            };
            if let Some(o) = out
                .iter()
                .find(|o| o.device == d && o.board_bus.as_deref() == Some(f.resource.as_str()))
            {
                e.at(
                    &f.origin,
                    format!(
                        "spi-bus `{}`: board bus `{}:{}` is already named by spi-bus `{}`",
                        r.name, f.device, f.resource, o.name
                    ),
                    Some("one printer `spi-bus` per board bus".into()),
                );
                continue;
            }
            SpiBusConfig {
                name: r.name.clone(),
                device: d,
                board_bus: Some(f.resource.clone()),
                pins,
                pin_refs: None,
                origin: r.origin.clone(),
            }
        } else {
            let [Some(sck), Some(miso), Some(mosi)] = &r.pins else {
                continue;
            };
            let refs = [sck, miso, mosi];
            let mut dev = None;
            let mut ok = true;
            for rf in refs {
                let Some(d) = find_dev(e, rf) else {
                    ok = false;
                    continue;
                };
                if dev.is_some_and(|x| x != d) {
                    e.at(
                        &rf.origin,
                        format!("spi-bus `{}`: its pins are on different devices", r.name),
                        None,
                    );
                    ok = false;
                }
                dev = Some(d);
            }
            let (true, Some(d)) = (ok, dev) else { continue };
            let b = &devices[d].board;
            let mut pins = Vec::new();
            for (rf, what) in refs.iter().zip(PIN_KEYS) {
                match b.lookup(&rf.resource) {
                    Ok(t) => match t.pin() {
                        Some(p) => pins.push(p.as_str().to_string()),
                        None => e.at(
                            &rf.origin,
                            format!(
                                "spi-bus `{}` {what}: `{}` is not a single MCU pin",
                                r.name, rf.resource
                            ),
                            Some("name a header signal pin or an MCU pin (`@PA5`)".into()),
                        ),
                    },
                    Err(m) => e.at(
                        &rf.origin,
                        format!("spi-bus `{}` {what}: {m}", r.name),
                        None,
                    ),
                }
            }
            let Ok(pins) = <[String; 3]>::try_from(pins) else {
                continue;
            };
            if pins[0] == pins[1] || pins[1] == pins[2] || pins[0] == pins[2] {
                e.at(
                    &r.origin,
                    format!(
                        "spi-bus `{}`: SCK, MISO and MOSI must be three pins",
                        r.name
                    ),
                    None,
                );
                continue;
            }
            SpiBusConfig {
                name: r.name.clone(),
                device: d,
                board_bus: None,
                pins,
                pin_refs: Some(refs.map(|x| x.resource.clone())),
                origin: r.origin.clone(),
            }
        };
        let dev_name = &devices[resolved.device].name;
        if let Some(o) = out.iter().find(|o| o.device == resolved.device) {
            let same = o.pins == resolved.pins;
            e.at(
                &resolved.origin,
                if same {
                    format!(
                        "spi-bus `{}` is on the same wires as spi-bus `{}` (SCK {}, MISO {}, MOSI {})",
                        resolved.name, o.name, o.pins[0], o.pins[1], o.pins[2]
                    )
                } else {
                    format!(
                        "spi-bus `{}`: device `{dev_name}` already has spi-bus `{}`; one SPI bus per device is supported (the board's driver SPI bus)",
                        resolved.name, o.name
                    )
                },
                Some("one `spi-bus` per device".into()),
            );
            continue;
        }
        // The firmware drives an SPI bus for SPI stepper drivers only.
        let b = &devices[resolved.device].board;
        match driver_bus(b) {
            Some((_, pins)) if pins == resolved.pins => {}
            Some((name, pins)) => {
                e.at(
                    &resolved.origin,
                    format!(
                        "spi-bus `{}` (SCK {}, MISO {}, MOSI {}) is not the bus of board `{}`'s SPI drivers: they are on its spi-bus `{name}` (SCK {}, MISO {}, MOSI {})",
                        resolved.name,
                        resolved.pins[0],
                        resolved.pins[1],
                        resolved.pins[2],
                        b.id,
                        pins[0],
                        pins[1],
                        pins[2]
                    ),
                    Some(format!(
                        "the device firmware drives an SPI bus for TMC5160 drivers only: `spi-bus \"{}\" from=\"{dev_name}:{name}\"`",
                        resolved.name
                    )),
                );
                continue;
            }
            None => {
                e.at(
                    &resolved.origin,
                    format!(
                        "spi-bus `{}`: board `{}` has no SPI stepper driver or socket on an SPI bus; the device firmware drives an SPI bus for those only",
                        resolved.name, b.id
                    ),
                    None,
                );
                continue;
            }
        }
        out.push(resolved);
    }
    out
}
