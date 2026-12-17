// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The printer config's `i2c-bus` node (`docs/config.md`, "I2C buses";
//! ksk-i5di, user decision 2026-12-02: the clock and pull-ups are settings
//! of the bus, applied by the device at run time). Two forms:
//!
//! * a bus on two MCU pins: `i2c-bus "probe" scl="main:EXP1.8"
//!   sda="main:EXP1.6" { speed-khz 100; internal-pull-ups #true }`;
//! * a board `i2c-bus` with its settings overridden child by child:
//!   `i2c-bus "eddy" from="eddy:LDC-I2C-BUS" { speed-khz 100 }` (the wiring is the
//!   board's and is not overridable; a child not written keeps the board
//!   file's value, then the default).
//!
//! Defaults: `speed-khz 400`, `internal-pull-ups #false` (the device's
//! power-on mode). An `eddy-probe` always names a printer bus with
//! `bus="<name>"`, a probe taken from a board (`from=`) too: the printer
//! bus must then be the board probe's bus (user decision 2026-12-08: a
//! device opens a bus only when the config declares it). Each declared bus
//! is its device's `i2c-bus` build option ([`I2cBus::option_value`]); one
//! per device (the firmware drives one I2C bus, the eddy probe's).
//!
//! Node and child names PROPOSED (`docs/decisions.md`).

use crate::eddy_probe::EddyProbeBusConfig;
use crate::{Errs, Origin, Ref, parse};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const CHILDREN: &str = "speed-khz, internal-pull-ups";

/// Default `speed-khz` (I2C fast mode; the device's power-on clock).
pub const DEFAULT_SPEED_KHZ: u16 = kiseki_proto::EDDY_PROBE_I2C_KHZ_FAST;

/// An `i2c-bus` node as written.
#[derive(Clone, Debug)]
pub(crate) struct RawI2cBus {
    pub name: String,
    /// `from="<device>:<board i2c-bus>"`.
    pub from: Option<Ref>,
    pub scl: Option<Ref>,
    pub sda: Option<Ref>,
    pub speed_khz: Option<u16>,
    pub internal_pull_ups: Option<bool>,
    pub origin: Origin,
}

/// Parse an `i2c-bus` node (the node line's properties are checked by the
/// caller's `shape`).
pub(crate) fn i2c_bus(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawI2cBus> {
    let off = node.span().offset();
    let from = prop(node, "from").and_then(|e| parse::reference(ctx, e));
    let scl = prop(node, "scl").and_then(|e| parse::reference(ctx, e));
    let sda = prop(node, "sda").and_then(|e| parse::reference(ctx, e));
    let mut ok = true;
    if prop(node, "from").is_some() {
        if prop(node, "scl").is_some() || prop(node, "sda").is_some() {
            ctx.err_help(
                off,
                format!("i2c-bus `{name}`: `from=` gives the wiring (the board's bus); drop `scl=` and `sda=`"),
                Some("the wiring of a board bus is not overridable; a bus on other pins is `i2c-bus \"<name>\" scl=\"<device>:<pin>\" sda=\"<device>:<pin>\"` without `from=`"),
            );
            ok = false;
        }
    } else if prop(node, "scl").is_none() || prop(node, "sda").is_none() {
        ctx.err_help(
            off,
            format!("i2c-bus `{name}` needs its wiring: both `scl=` and `sda=` pins, or a board bus by `from=\"<device>:<board i2c-bus>\"`"),
            Some("e.g. `i2c-bus \"probe\" scl=\"main:EXP1.8\" sda=\"main:EXP1.6\"` or `i2c-bus \"probe\" from=\"eddy:LDC\"`"),
        );
        ok = false;
    }
    let mut b = RawI2cBus {
        name,
        from,
        scl,
        sda,
        speed_khz: None,
        internal_pull_ups: None,
        origin: ctx.origin(off),
    };
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            ok = false;
            continue;
        }
        match c.name().value() {
            "speed-khz" => match kiseki_board::i2c_speed_khz(ctx, c) {
                Some(v) => b.speed_khz = Some(v),
                None => ok = false,
            },
            "internal-pull-ups" => {
                shape(ctx, c, 1, &[], false);
                match arg(ctx, c, 0, "#true or #false").and_then(|e| v_bool(ctx, e)) {
                    Some(v) => b.internal_pull_ups = Some(v),
                    None => ok = false,
                }
            }
            _ => {
                unknown_child(ctx, "i2c-bus", c, CHILDREN);
                ok = false;
            }
        }
    }
    ok.then_some(b)
}

/// A resolved `i2c-bus`.
#[derive(Clone, Debug, PartialEq)]
pub struct I2cBus {
    /// Its name in the printer config.
    pub name: String,
    /// Index of the device the bus is on.
    pub device: usize,
    /// The wiring.
    pub bus: EddyProbeBusConfig,
    /// `scl=` and `sda=` as written (resource part), for a bus on pins.
    pub pin_refs: Option<(String, String)>,
    /// The board bus it names (`from=`), by device index and bus name.
    pub board_bus: Option<(usize, String)>,
    /// Clock, kHz (100 or 400).
    pub speed_khz: u16,
    /// The MCU's internal pull-ups on SCL and SDA.
    pub internal_pull_ups: bool,
    /// Where the node is.
    pub origin: Origin,
}

impl I2cBus {
    /// The value of the image's `i2c-bus` build option: the board bus's
    /// name, or the two MCU pins, `@<scl>,@<sda>` (however they were
    /// written, so equal wiring gives one image).
    pub fn option_value(&self) -> String {
        match &self.bus {
            EddyProbeBusConfig::Board { name, .. } => name.clone(),
            EddyProbeBusConfig::Pins { scl, sda } => format!("@{scl},@{sda}"),
        }
    }
}

/// A board's `i2c-bus` by name: its wiring and its settings as the board
/// file gives them (defaults where it does not).
pub(crate) fn board_bus(
    b: &kiseki_board::Board,
    name: &str,
) -> Option<(EddyProbeBusConfig, u16, bool)> {
    let i2c: Vec<&kiseki_board::model::Bus> = b
        .buses
        .iter()
        .filter(|x| matches!(x.kind, kiseki_board::model::BusKind::I2c { .. }))
        .collect();
    let pos = i2c.iter().position(|x| x.name == name)?;
    let x = i2c[pos];
    let kiseki_board::model::BusKind::I2c { scl, sda, .. } = &x.kind else {
        return None;
    };
    Some((
        EddyProbeBusConfig::Board {
            name: name.to_string(),
            index: pos as u8,
            scl: scl.as_str().to_string(),
            sda: sda.as_str().to_string(),
        },
        x.speed_khz.unwrap_or(DEFAULT_SPEED_KHZ),
        x.internal_pull_ups.unwrap_or(false),
    ))
}

/// The names of a board's `i2c-bus` nodes.
pub(crate) fn board_bus_names(b: &kiseki_board::Board) -> Vec<&str> {
    b.buses
        .iter()
        .filter(|x| matches!(x.kind, kiseki_board::model::BusKind::I2c { .. }))
        .map(|x| x.name.as_str())
        .collect()
}

/// Resolve the printer's `i2c-bus` nodes against the devices. Names are
/// unique (the layering keeps one node per name); a board bus may be named
/// by at most one printer bus; one bus per device.
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    raw: Vec<RawI2cBus>,
    e: &mut Errs,
) -> Vec<I2cBus> {
    let mut out: Vec<I2cBus> = Vec::new();
    for r in raw {
        let resolved = if let Some(f) = &r.from {
            let Some(d) = find_dev(e, f) else { continue };
            let b = &devices[d].board;
            let Some((bus, khz, pu)) = board_bus(b, &f.resource) else {
                let names = board_bus_names(b);
                e.at(
                    &f.origin,
                    format!(
                        "i2c-bus `{}`: board `{}` has no i2c-bus `{}`{}",
                        r.name,
                        b.id,
                        f.resource,
                        b.found(&f.resource)
                    ),
                    Some(format!(
                        "{}board i2c buses: {}",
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
                .find(|o| o.board_bus.as_ref() == Some(&(d, f.resource.clone())))
            {
                e.at(
                    &f.origin,
                    format!(
                        "i2c-bus `{}`: board bus `{}:{}` is already named by i2c-bus `{}`",
                        r.name, f.device, f.resource, o.name
                    ),
                    Some("one printer `i2c-bus` per board bus".into()),
                );
                continue;
            }
            I2cBus {
                name: r.name.clone(),
                device: d,
                bus,
                pin_refs: None,
                board_bus: Some((d, f.resource.clone())),
                speed_khz: r.speed_khz.unwrap_or(khz),
                internal_pull_ups: r.internal_pull_ups.unwrap_or(pu),
                origin: r.origin.clone(),
            }
        } else {
            let (Some(scl), Some(sda)) = (&r.scl, &r.sda) else {
                continue;
            };
            let (Some(d), Some(d2)) = (find_dev(e, scl), find_dev(e, sda)) else {
                continue;
            };
            if d != d2 {
                e.at(
                    &sda.origin,
                    format!("i2c-bus `{}`: SCL and SDA on different devices", r.name),
                    None,
                );
                continue;
            }
            let b = &devices[d].board;
            let mut pins = Vec::new();
            for (rf, what) in [(scl, "scl"), (sda, "sda")] {
                match b.lookup(&rf.resource) {
                    Ok(t) => match t.pin() {
                        Some(p) => pins.push(p.as_str().to_string()),
                        None => e.at(
                            &rf.origin,
                            format!(
                                "i2c-bus `{}` {what}: `{}` is not a single MCU pin",
                                r.name, rf.resource
                            ),
                            Some(
                                "name a header signal pin (`EXP1.5`) or an MCU pin (`@PB8`)".into(),
                            ),
                        ),
                    },
                    Err(m) => e.at(
                        &rf.origin,
                        format!("i2c-bus `{}` {what}: {m}", r.name),
                        None,
                    ),
                }
            }
            let [s1, s2] = &pins[..] else { continue };
            if s1 == s2 {
                e.at(
                    &sda.origin,
                    format!("i2c-bus `{}`: SCL and SDA are the same pin", r.name),
                    None,
                );
                continue;
            }
            I2cBus {
                name: r.name.clone(),
                device: d,
                bus: EddyProbeBusConfig::Pins {
                    scl: s1.clone(),
                    sda: s2.clone(),
                },
                pin_refs: Some((scl.resource.clone(), sda.resource.clone())),
                board_bus: None,
                speed_khz: r.speed_khz.unwrap_or(DEFAULT_SPEED_KHZ),
                internal_pull_ups: r.internal_pull_ups.unwrap_or(false),
                origin: r.origin.clone(),
            }
        };
        // One wire pair, one description: a bus on the pins of another
        // printer bus or of a board bus (named or not) is refused.
        let (scl, sda) = wires(&resolved.bus);
        if let Some(o) = out
            .iter()
            .find(|o| o.device == resolved.device && wires(&o.bus) == (scl, sda))
        {
            e.at(
                &resolved.origin,
                format!(
                    "i2c-bus `{}` is on the same wires as i2c-bus `{}` (SCL {scl}, SDA {sda})",
                    resolved.name, o.name
                ),
                Some("one `i2c-bus` per wire pair; set the clock and pull-ups on one node".into()),
            );
            continue;
        }
        if let Some(o) = out.iter().find(|o| o.device == resolved.device) {
            e.at(
                &resolved.origin,
                format!(
                    "i2c-bus `{}`: device `{}` already has i2c-bus `{}`; one I2C bus per device is supported (the eddy probe's)",
                    resolved.name, devices[resolved.device].name, o.name
                ),
                Some("one `i2c-bus` per device".into()),
            );
            continue;
        }
        if resolved.board_bus.is_none() {
            let b = &devices[resolved.device].board;
            if let Some(n) = board_bus_names(b)
                .into_iter()
                .find(|n| board_bus(b, n).is_some_and(|(bus, _, _)| wires(&bus) == (scl, sda)))
            {
                e.at(
                    &resolved.origin,
                    format!(
                        "i2c-bus `{}` is on the wires (SCL {scl}, SDA {sda}) of the board's i2c-bus `{n}`",
                        resolved.name
                    ),
                    Some(format!(
                        "name the board bus instead: `i2c-bus \"{}\" from=\"<device>:{n}\"`",
                        resolved.name
                    )),
                );
                continue;
            }
        }
        out.push(resolved);
    }
    out
}

fn wires(b: &EddyProbeBusConfig) -> (&str, &str) {
    match b {
        EddyProbeBusConfig::Board { scl, sda, .. } | EddyProbeBusConfig::Pins { scl, sda } => {
            (scl, sda)
        }
    }
}
