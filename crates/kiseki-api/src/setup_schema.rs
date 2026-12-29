// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Wire types of the Setup guidance: `setup.schema` (the vocabulary of
//! printer configs and board files, from the schema files beside their
//! parsers) and `setup.board_resources` (what a printer config can name
//! on one board). See `docs/config.md` "The schema".

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Which file format a schema describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SchemaKind {
    /// Printer configs.
    Printer,
    /// Board files.
    Board,
}

/// Parameters of `setup.schema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupSchemaParams {
    /// The format.
    pub kind: SchemaKind,
}

/// How often a node or value may appear under its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Repeat {
    /// At most once.
    Single,
    /// Repeated, each identified by its first argument (its name).
    Keyed,
    /// Repeated, an ordered list (a later file replaces the whole list).
    List,
}

/// Result of `setup.schema`: every node type of the format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schema {
    /// The format.
    pub kind: SchemaKind,
    /// Version of the schema (changes with the vocabulary).
    pub version: String,
    /// Node types, top-level ones first in file order, each child after
    /// the nodes of its schema file before it.
    pub nodes: Vec<SchemaNode>,
}

/// One node type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchemaNode {
    /// Node name (`stepper`).
    pub name: String,
    /// Path of the parent node type, `/`-separated (`""` the top level,
    /// `"axis"`, `"axis/homing"`).
    pub parent: String,
    /// How often it may appear under its parent.
    pub repeat: Repeat,
    /// One line of help.
    pub help: String,
    /// Where the format's documentation describes it:
    /// `<file under docs/>#<heading anchor>`.
    pub doc: Option<String>,
    /// Arguments, in order (a keyed node's first is its name).
    pub args: Vec<Field>,
    /// Properties.
    pub props: Vec<Field>,
    /// Children that are plain values (`microsteps 16`).
    pub values: Vec<Field>,
    /// Names of the node types that may be its children (each a
    /// [`SchemaNode`] whose `parent` is this node's path).
    pub children: Vec<String>,
    /// KDL text of one such node, to insert as a starting point.
    pub example: String,
    /// The parent needs one.
    pub required: bool,
    /// It also takes children the schema does not list (a plugin's own
    /// settings, from its manifest).
    pub open: bool,
    /// An overlay may change it, with everything in it. Sent only when
    /// true.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub overridable: bool,
}

/// One argument, property or value child.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// The argument's name (help only), the property's key or the value
    /// child's node name.
    pub name: String,
    /// `string`, `name`, `f64`, `i64`, `u32`, `bool`, `enum`, `socket` (a
    /// board resource written `device:NAME`), `ref` (the name of another
    /// node), `pin` (an MCU pin), `duration`, `gcode`, `path`, `expr`, or
    /// several joined by `|` (`f64|enum`: a number or one of the words).
    #[serde(rename = "type")]
    pub ty: String,
    /// For `socket`, `ref` and `pin`: what it names (`stepper`, `heater`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub kind: Option<String>,
    /// Unit of a number (`mm`, `mm/s`, `A`, `C`, `s`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub unit: Option<String>,
    /// The value used when the field is left out.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub default: Option<Value>,
    /// The allowed words of an `enum`.
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none", default)]
    pub options: Option<Vec<String>>,
    /// Allowed range of a number, low and high, either open (`null`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub range: Option<[Option<f64>; 2]>,
    /// The field must be written.
    pub required: bool,
    /// One line of help.
    pub help: String,
    /// A value child's number of arguments (`xy-position 10 20`: 2).
    pub count: u32,
    /// Takes any number of further values (an argument: this and every
    /// later one; a value child: one or more arguments).
    pub many: bool,
    /// How often a value child may appear (`single` for arguments and
    /// properties).
    pub repeat: Repeat,
    /// An overlay may change this property or value child. Sent only when
    /// true.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub overridable: bool,
}

/// Parameters of `setup.board_resources`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardResourcesParams {
    /// The board id (`btt-skr-mini-e3-v3.0`), found as the printer config's
    /// `device board=` would be.
    pub board: String,
}

/// Result of `setup.board_resources`: what a printer config can name on a
/// board, from the loaded board file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardResources {
    /// Board id.
    pub id: String,
    /// The file it was loaded from.
    pub path: String,
    /// Display name (`board { name }`).
    pub name: String,
    /// Vendor.
    pub vendor: String,
    /// Revision.
    pub revision: String,
    /// A simulator-only board.
    pub simulated: bool,
    /// The microcontroller.
    pub mcu: BoardMcu,
    /// Links to the host, the first the default.
    pub links: Vec<BoardLink>,
    /// Stepper sockets.
    pub steppers: Vec<BoardStepper>,
    /// Heater outputs.
    pub heaters: Vec<BoardResource>,
    /// Switched PWM outputs (fans, lights).
    pub pwm_outputs: Vec<BoardResource>,
    /// Thermistor inputs.
    pub thermistors: Vec<BoardThermistor>,
    /// RTD amplifiers (PT100/PT1000).
    pub rtds: Vec<BoardResource>,
    /// Digital inputs (endstops, switches).
    pub inputs: Vec<BoardInput>,
    /// Digital outputs.
    pub outputs: Vec<BoardResource>,
    /// Single LEDs.
    pub leds: Vec<BoardResource>,
    /// Addressable LED outputs.
    pub neopixels: Vec<BoardResource>,
    /// Accelerometers on the board.
    pub accelerometers: Vec<BoardResource>,
    /// EEPROMs and SD card slots.
    pub storage: Vec<BoardResource>,
    /// Dedicated buses (`uart-bus`, `spi-bus`, `i2c-bus`).
    pub buses: Vec<BoardBus>,
    /// Eddy-current probes the board declares.
    pub eddy_probes: Vec<BoardResource>,
    /// Jumpers the printer config sets (`device { jumper }`).
    pub jumpers: Vec<BoardJoin>,
    /// Generic connectors and their pins.
    pub headers: Vec<BoardHeader>,
}

/// The board's microcontroller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardMcu {
    /// Chip (`STM32G0B1RE`).
    pub chip: String,
    /// Firmware build target triple, `null` for a chip without one.
    pub target: Option<String>,
    /// Chip family (`g0`, `h7`, `f1`, `f4`, `rp2040`), `null` for a chip
    /// the firmware does not build for.
    pub family: Option<String>,
    /// Bootloader kind (`katapult`, `none`, ...).
    pub bootloader: String,
    /// Bytes the bootloader takes at the start of flash.
    pub bootloader_offset: u32,
    /// Flash size, KiB.
    pub flash_kib: u32,
}

/// One link to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardLink {
    /// Link name (`usb`, `can`).
    pub name: String,
    /// `usb`, `can` or `uart`.
    pub kind: String,
    /// Connector label.
    pub connector: Option<String>,
}

/// One stepper socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardStepper {
    /// Socket name (`X`).
    pub name: String,
    /// Motor connector label.
    pub connector: String,
    /// Further connectors wired to the same driver.
    pub also_connectors: Vec<String>,
    /// Driver chip (`tmc2209`, `tmc5160`), `null` for a socket without a
    /// fixed driver.
    pub driver: Option<String>,
    /// UART bus of the driver.
    pub uart_bus: Option<String>,
    /// Driver address on its UART bus.
    pub address: Option<u8>,
    /// SPI bus of the driver.
    pub spi_bus: Option<String>,
    /// Sense resistor, ohm.
    pub sense_ohm: Option<f64>,
    /// The DIAG (StallGuard) pin, when wired.
    pub diag: Option<String>,
    /// Jumper that connects the DIAG pin.
    pub diag_jumper: Option<String>,
}

/// A one-pin resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardResource {
    /// Name (silkscreen label).
    pub name: String,
    /// Node type in the board file (`heater`, `eeprom`, ...).
    pub kind: String,
    /// Connector label.
    pub connector: Option<String>,
    /// MCU pin, for a one-pin resource.
    pub pin: Option<String>,
}

/// A thermistor input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardThermistor {
    /// Name.
    pub name: String,
    /// MCU pin.
    pub pin: String,
    /// Pull-up resistor, ohm.
    pub pullup_ohm: u32,
}

/// A digital input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardInput {
    /// Name.
    pub name: String,
    /// Connector label.
    pub connector: Option<String>,
    /// MCU pin.
    pub pin: String,
    /// The MCU pull it is read with (`up`, `down`, `none`).
    pub pull: String,
    /// Pull resistor fitted on the board.
    pub external_pull: String,
}

/// A dedicated bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardBus {
    /// Bus name.
    pub name: String,
    /// `uart-bus`, `spi-bus` or `i2c-bus`.
    pub kind: String,
}

/// A jumper the printer config sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardJoin {
    /// Jumper name.
    pub name: String,
    /// What it connects.
    pub connects: String,
    /// To what.
    pub to: String,
}

/// A generic connector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardHeader {
    /// Name.
    pub name: String,
    /// Silkscreen label, when it differs from the name.
    pub label: Option<String>,
    /// Its pins in file order.
    pub pins: Vec<BoardHeaderPin>,
}

/// One pin of a header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardHeaderPin {
    /// Pin number.
    pub number: u32,
    /// `signal`, `power`, `gnd` or `reset`.
    pub kind: String,
    /// The MCU pin of a signal.
    pub pin: Option<String>,
    /// Label of a signal, rail of a power pin.
    pub label: Option<String>,
}
