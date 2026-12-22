// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A board as one device instance uses it: the chosen link, overrides and
//! jumper positions (see "Choosing a link" in docs/board-definition.md).
//!
//! Parsing the printer config is not done here; callers fill
//! [`DeviceChoices`] themselves.

use crate::Board;
use crate::model::*;
use kdl::KdlValue;
use std::collections::{BTreeMap, BTreeSet};

/// Per-device-instance choices on top of a board file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceChoices {
    /// Link name; `None` means the first link listed in the board file.
    pub link: Option<String>,
    /// Bootloader override.
    pub bootloader: Option<Bootloader>,
    /// Flash size override in KiB.
    pub flash_kib: Option<u32>,
    /// Jumper positions by jumper name (`true` = fitted).
    pub jumpers: BTreeMap<String, bool>,
}

/// A board resolved for one device instance.
#[derive(Clone, Debug)]
pub struct Device<'a> {
    /// The board.
    pub board: &'a Board,
    /// The chosen link.
    pub link: &'a Link,
    /// The MCU with overrides applied.
    pub mcu: Mcu,
    /// Jumper positions given by the instance.
    pub jumpers: BTreeMap<String, bool>,
    /// MCU pins used on-board with this link chosen: SWD, the chosen link,
    /// dedicated buses and every non-header resource pin. Pins of links that
    /// were not chosen are not in the set.
    pub reserved_pins: BTreeSet<Pin>,
}

impl Board {
    /// Applies device-instance choices.
    pub fn resolve(&self, choices: &DeviceChoices) -> Result<Device<'_>, String> {
        let link = match &choices.link {
            None => self.links.first().ok_or("board has no link")?,
            Some(n) => self.links.iter().find(|l| &l.name == n).ok_or_else(|| {
                let names: Vec<&str> = self.links.iter().map(|l| l.name.as_str()).collect();
                format!(
                    "board {} has no link `{n}` (links: {})",
                    self.id,
                    names.join(", ")
                )
            })?,
        };
        let mut mcu = self.mcu.clone();
        if let Some(b) = &choices.bootloader {
            mcu.bootloader = b.clone();
        }
        if let Some(f) = choices.flash_kib {
            mcu.flash_kib = f;
        }
        crate::check_flash(&mcu)?;
        for j in choices.jumpers.keys() {
            if !self.jumper_names().any(|n| n == j) {
                return Err(format!("board {} has no jumper `{j}`", self.id));
            }
        }
        let mut reserved = BTreeSet::new();
        for (pin, owner, _) in self.pin_users() {
            match owner {
                PinOwner::Link(n) if n != link.name => {}
                _ => {
                    reserved.insert(pin);
                }
            }
        }
        Ok(Device {
            board: self,
            link,
            mcu,
            jumpers: choices.jumpers.clone(),
            reserved_pins: reserved,
        })
    }

    /// Every jumper name: top-level `jumper` nodes, link terminations and
    /// thermistor pull-up jumpers.
    pub fn jumper_names(&self) -> impl Iterator<Item = &str> {
        let top = self.jumpers.iter().map(|j| j.name.as_str());
        let term = self
            .links
            .iter()
            .filter_map(|l| l.termination_jumper.as_deref());
        let th = self.resources.iter().flat_map(|r| match &r.kind {
            ResourceKind::Thermistor(t) => t.jumpers.iter().map(|j| j.name.as_str()).collect(),
            _ => Vec::new(),
        });
        top.chain(term).chain(th)
    }

    /// On-board pin uses (headers excluded), with whether they belong to a
    /// link and what uses them (for messages).
    pub(crate) fn pin_users(&self) -> Vec<(Pin, PinOwner<'_>, String)> {
        let mut v = Vec::new();
        if let Some(s) = &self.mcu.swd {
            v.push((s.swdio.clone(), PinOwner::Other, "SWDIO".to_string()));
            v.push((s.swclk.clone(), PinOwner::Other, "SWCLK".to_string()));
        }
        for l in &self.links {
            let pins: Vec<&Pin> = match &l.kind {
                LinkKind::Usb { dp, dm } => vec![dp, dm],
                LinkKind::Can { rx, tx, .. } => vec![rx, tx],
                LinkKind::Uart(u) => u.tx.iter().chain(u.rx.iter()).collect(),
                LinkKind::Process => vec![],
            };
            for p in pins {
                v.push((
                    p.clone(),
                    PinOwner::Link(&l.name),
                    format!("link `{}`", l.name),
                ));
            }
        }
        for b in &self.buses {
            let pins: Vec<&Pin> = match &b.kind {
                BusKind::Uart { pins, .. } => pins.tx.iter().chain(pins.rx.iter()).collect(),
                BusKind::Spi {
                    sck, miso, mosi, ..
                } => vec![sck, miso, mosi],
                BusKind::Spidev { .. } => vec![],
                BusKind::I2c { scl, sda, .. } => vec![scl, sda],
            };
            let who = format!("{} `{}`", b.kind.node_type(), b.name);
            v.extend(
                pins.into_iter()
                    .map(|p| (p.clone(), PinOwner::Other, who.clone())),
            );
        }
        for r in &self.resources {
            let who = format!("{} `{}`", r.kind.node_type(), r.name);
            match &r.kind {
                ResourceKind::Stepper(s) => {
                    for p in [&s.step.pin, &s.dir.pin, &s.enable.pin] {
                        v.push((p.clone(), PinOwner::Other, who.clone()));
                    }
                    if let Some(d) = s.driver.as_ref().and_then(|d| d.diag.as_ref()) {
                        v.push((d.pin.clone(), PinOwner::Other, who.clone()));
                    }
                    if let Some(p) = s.driver.as_ref().and_then(|d| d.comm_pin.as_ref()) {
                        v.push((p.clone(), PinOwner::Other, who.clone()));
                    }
                    if let Some(p) = s
                        .driver
                        .as_ref()
                        .and_then(|d| d.spi.as_ref())
                        .and_then(|s| s.cs.as_ref())
                    {
                        v.push((p.clone(), PinOwner::Other, who.clone()));
                    }
                }
                ResourceKind::Eeprom(d)
                | ResourceKind::SdCard(d)
                | ResourceKind::Accelerometer(d)
                | ResourceKind::Rtd(d) => {
                    if let DeviceBus::Spi { cs, .. } = &d.bus {
                        v.push((cs.clone(), PinOwner::Other, who));
                    }
                }
                ResourceKind::LoadCell(l) => {
                    v.push((l.sck.clone(), PinOwner::Other, who.clone()));
                    v.push((l.dout.clone(), PinOwner::Other, who));
                }
                ResourceKind::Header(_) => {}
                k => {
                    if let Some(p) = k.pin() {
                        v.push((p.clone(), PinOwner::Other, who));
                    }
                }
            }
        }
        v
    }
}

impl Device<'_> {
    /// What uses `pin` on the board with this device's link chosen
    /// (`"input `TWINE_DET`"`, `"link `usb`"`, `"SWDIO"`), or `None` if it
    /// is not in [`Device::reserved_pins`].
    pub fn pin_user(&self, pin: &Pin) -> Option<String> {
        if !self.reserved_pins.contains(pin) {
            return None;
        }
        let users = self.board.pin_users();
        let who = users
            .into_iter()
            .find(|(p, o, _)| p == pin && !matches!(o, PinOwner::Link(n) if *n != self.link.name))
            .map(|u| u.2);
        Some(who.unwrap_or_else(|| "the board".into()))
    }
}

/// Who uses a pin on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinOwner<'a> {
    /// The named link.
    Link(&'a str),
    /// Anything that is always present.
    Other,
}

/// Parses one device-instance jumper setting node:
/// `jumper "X-DIAG" on`, `jumper "X-DIAG" off`, or `jumper "X-DIAG"
/// fitted=#true` / `fitted=#false`. Returns the jumper name and whether it
/// is fitted. Giving both forms on one node is an error.
pub fn parse_jumper_setting(kdl: &str) -> Result<(String, bool), String> {
    let doc = kiseki_kdl::parse_kdl(kdl).map_err(|e| format!("KDL v2 syntax: {e}"))?;
    let [node] = doc.nodes() else {
        return Err("expected exactly one `jumper` node".into());
    };
    if node.name().value() != "jumper" {
        return Err(format!(
            "expected `jumper`, found `{}`",
            node.name().value()
        ));
    }
    let args: Vec<&KdlValue> = node
        .entries()
        .iter()
        .filter(|e| e.name().is_none())
        .map(|e| e.value())
        .collect();
    let mut fitted = None;
    let mut keys: Vec<&str> = Vec::new();
    for e in node.entries() {
        if let Some(k) = e.name().map(|n| n.value()) {
            if keys.contains(&k) {
                return Err(format!("duplicate property `{k}`"));
            }
            keys.push(k);
        }
        match e.name().map(|n| n.value()) {
            None => {}
            Some("fitted") => match e.value() {
                KdlValue::Bool(b) => fitted = Some(*b),
                v => return Err(format!("fitted= takes #true or #false, not `{v}`")),
            },
            Some(k) => return Err(format!("unknown property `{k}` on `jumper`")),
        }
    }
    let name = match args.first() {
        Some(KdlValue::String(s)) => s.clone(),
        _ => return Err("`jumper` needs the jumper name as its first argument".into()),
    };
    let short = match args.get(1) {
        None => None,
        Some(KdlValue::String(s)) if s == "on" => Some(true),
        Some(KdlValue::String(s)) if s == "off" => Some(false),
        Some(v) => return Err(format!("expected `on` or `off`, found `{v}`")),
    };
    if args.len() > 2 {
        return Err("`jumper` takes a name and at most `on`/`off`".into());
    }
    match (short, fitted) {
        (Some(_), Some(_)) => Err(format!(
            "jumper `{name}`: give either `on`/`off` or `fitted=`, not both"
        )),
        (Some(f), None) | (None, Some(f)) => Ok((name, f)),
        (None, None) => Err(format!("jumper `{name}` needs `on`, `off` or `fitted=`")),
    }
}
