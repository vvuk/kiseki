// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stepper driver registers (`driver.reg.*`) and what happens to a motor's
//! position reference ([`crate::Event::motors`]).

use serde::{Deserialize, Serialize};

/// `driver.reg.read` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverRegReadParams {
    /// The stepper's name (`stepper-x`).
    pub motor: String,
    /// The register's address in the driver chip.
    pub reg: u8,
}

/// `driver.reg.write` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverRegWriteParams {
    /// The stepper's name.
    pub motor: String,
    /// The register's address: only 0x60 to 0x69 of a TMC5160.
    pub reg: u8,
    /// The value.
    pub value: u32,
}

/// `driver.reg.read` and `driver.reg.write` -> the register's value and
/// where the motor stands, from one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverRegResult {
    /// The value read, or written.
    pub value: u32,
    /// The whole microsteps the motor stands at (`steppers.<name>.usteps`).
    pub usteps: i64,
    /// `steppers.<name>.reference_epoch`.
    pub reference_epoch: u64,
}

/// What happened to motors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MotorChange {
    /// Energised.
    Enabled,
    /// Released.
    Disabled,
    /// An axis was homed, also one that was homed before.
    Homed,
    /// An axis is not homed any more, or its homing failed.
    Unhomed,
    /// The machine faulted and the devices stopped the motors.
    Faulted,
    /// The machine recovered from a fault: the positions are read from the
    /// devices again.
    Recovered,
    /// The drivers were set up again.
    DriverSetup,
}

/// A motor in a [`MotorsEvent`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotorMark {
    /// The stepper's name.
    pub name: String,
    /// The whole microsteps it stands at; `null` from a fault to the recover
    /// (the device stopped it at a place the host has not read), and when
    /// the session ends.
    pub usteps: Option<i64>,
    /// `steppers.<name>.reference_epoch` from this change on.
    pub reference_epoch: u64,
}

/// Motors whose position reference changed, all by one thing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotorsEvent {
    /// What happened.
    pub change: MotorChange,
    /// The axis (`x`, `y`, `z`) of `homed` and `unhomed`; else `null`.
    pub axis: Option<String>,
    /// The motors, in config order.
    pub motors: Vec<MotorMark>,
}
