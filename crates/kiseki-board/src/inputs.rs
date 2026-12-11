// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The input table: every pin a device image can use as a digital input
//! (trigger source), with a stable index derived from the board file and
//! the chosen link. Host and firmware build compute it with the same code;
//! the board hash and the link reported in identify guard it.
//!
//! Order (PROPOSED, an internal detail): first every `input` resource in
//! board order, then every header signal pin in board order (headers in
//! resource order, pins in file order) whose MCU pin is not used on-board
//! with this link ([`Device::reserved_pins`]) and not already listed. A
//! raw pin reference (`@PC14`) names the slot with that MCU pin; MCU pins
//! the board file does not break out are not in the table (no chip
//! database yet; a board mod adds them through `based-on`).

use crate::model::*;
use crate::{Device, Target};

/// At most this many inputs (the wire's level and configured bitmasks).
pub const MAX_INPUTS: usize = 32;

/// One input slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputSlot {
    /// Board name: the `input` resource (`X-STOP`) or `<header>.<n>`.
    pub name: String,
    /// MCU pin.
    pub pin: Pin,
    /// Pull resistor fitted on the board (a fact).
    pub external_pull: Pull,
    /// Default MCU pull from the board file.
    pub pull: Pull,
    /// `true` for a board `input` resource, `false` for a header pin.
    pub dedicated: bool,
}

impl Device<'_> {
    /// The must-match word of an image for this device (the upper half of
    /// its build hash, [`crate::build_word`]): CPU, flash size or boot2,
    /// bootloader offset, link kind and board-name hash.
    pub fn build_word(&self) -> crate::build_word::Word {
        crate::build_word::Word::new(
            &self.mcu.chip,
            self.mcu.flash_kib,
            &self.mcu.bootloader,
            crate::build_word::LinkCode::of(&self.link.kind),
            &self.board.id,
        )
    }

    /// The base build hash of this device: the must-match word
    /// ([`build_word`](Self::build_word)) over a 32-bit hash of the board
    /// hash and the name of the chosen link. The firmware options, cargo
    /// features and bench terms fold into the lower half on top
    /// (`BuildOptions::image_build_hash`). The input table (and other
    /// indices) depend on the board and the link, so a board-file change or
    /// another link means reflashing.
    pub fn build_hash(&self) -> u64 {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"kiseki-device-hash-v2\n");
        h.update(self.board.hash().to_be_bytes());
        h.update(self.link.name.as_bytes());
        let d = h.finalize();
        let mut b = [0u8; 4];
        b.copy_from_slice(&d[..4]);
        crate::build_word::join(self.build_word().encode(), u32::from_be_bytes(b))
    }

    /// The input table for this device (see the module docs).
    pub fn input_table(&self) -> Vec<InputSlot> {
        let mut v: Vec<InputSlot> = Vec::new();
        for (r, i) in self.board.inputs() {
            v.push(InputSlot {
                name: r.name.clone(),
                pin: i.pin.clone(),
                external_pull: i.external_pull,
                pull: i.pull,
                dedicated: true,
            });
        }
        for r in &self.board.resources {
            let ResourceKind::Header(h) = &r.kind else {
                continue;
            };
            for p in &h.pins {
                let HeaderPinKind::Signal {
                    pin,
                    external_pull,
                    pull,
                    ..
                } = &p.kind
                else {
                    continue;
                };
                if self.reserved_pins.contains(pin) || v.iter().any(|s| &s.pin == pin) {
                    continue;
                }
                v.push(InputSlot {
                    name: format!("{}.{}", r.name, p.number),
                    pin: pin.clone(),
                    external_pull: *external_pull,
                    pull: *pull,
                    dedicated: false,
                });
            }
        }
        v
    }

    /// The input slot a board reference (`X-STOP`, `EXP1.8`, `@PC14`)
    /// names: its index and slot, or why it cannot be an input.
    pub fn input_slot(&self, reference: &str) -> Result<(u8, InputSlot), String> {
        let target = self.board.lookup(reference)?;
        let pin = match &target {
            Target::Resource(r) if matches!(r.kind, ResourceKind::Input(_)) => {
                r.kind.pin().cloned()
            }
            Target::Resource(r) => {
                return Err(format!(
                    "`{reference}` is {}, not an input",
                    kiseki_kdl::a_kind(r.kind.node_type())
                ));
            }
            Target::StepperPin { part, .. } => {
                return Err(format!(
                    "`{reference}` is a stepper {part} pin; DIAG inputs are not supported yet"
                ));
            }
            Target::HeaderPin { .. } | Target::RawPin(_) => target.pin().cloned(),
        };
        let Some(pin) = pin else {
            return Err(format!("`{reference}` is not a signal pin"));
        };
        let table = self.input_table();
        match table.iter().position(|s| s.pin == pin) {
            Some(i) if i < MAX_INPUTS => {
                // `MAX_INPUTS` fits u8.
                Ok((i as u8, table[i].clone()))
            }
            Some(_) => Err(format!(
                "`{reference}` ({}) is beyond the first {MAX_INPUTS} inputs of this board",
                pin.as_str()
            )),
            None if self.reserved_pins.contains(&pin) => Err(format!(
                "`{reference}` ({}) is used on-board (link, bus, SWD, stepper, heater, pwm-output, ...) \
                 and cannot be an input",
                pin.as_str()
            )),
            None => Err(format!(
                "`{reference}` ({}) is not broken out on any header or input of board {}; \
                 describe it in a board file based on it",
                pin.as_str(),
                self.board.id
            )),
        }
    }
}
