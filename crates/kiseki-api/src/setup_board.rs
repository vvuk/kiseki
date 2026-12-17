// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The board editor's chip facts: `setup.chips` (the chips a firmware is
//! built for) and `setup.chip_pins` (what Kiseki's tables know of a
//! chip's pins), and the board part of `setup.validate`'s summary.
//!
//! Only what `kiseki-board`'s tables hold is answered; what they do not
//! know is said in [`ChipPins::unknown`], never filled in.

use serde::{Deserialize, Serialize};

/// The longest chip name `setup.chip_pins` takes.
pub const MAX_CHIP: usize = 64;

/// A chip a firmware crate has a feature for (`kiseki_board::build_target`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipInfo {
    /// The chip name as a board file's `mcu` writes it (`STM32G0B1RE`).
    pub chip: String,
    /// Its family (`g0`, `h7`, `f1`, `f4`, `rp2040`).
    pub family: String,
    /// The firmware crate that builds it.
    pub crate_name: String,
    /// The Rust target.
    pub rust_target: String,
    /// The chip's own cargo feature.
    pub feature: String,
    /// The feature an image is built with (one per die).
    pub build_feature: String,
    /// How the cargo profile follows from the flash size, in words.
    pub profile: String,
    /// Why no image of this chip can be the host's USB-to-CAN bridge
    /// (`null`: one can).
    pub can_bridge: Option<String>,
    /// Why an image of this chip cannot run USB and CAN at once (`null`:
    /// it can).
    pub usb_and_can: Option<String>,
    /// Whether [`ChipPins::pins`] is the chip's whole pin list.
    pub pins_exact: bool,
}

/// `setup.chips`' result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipsResult {
    /// Every chip of the build table, in its order.
    pub chips: Vec<ChipInfo>,
}

/// `setup.chip_pins`' parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipPinsParams {
    /// The chip name (`STM32G0B1RE`; case ignored).
    pub chip: String,
}

/// One function the tables know a pin has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinFunction {
    /// `timer` (a timer output channel, `pwm=` and `neopixel timer=`),
    /// `timer-n` (a complementary output: a `neopixel` data line only),
    /// `pwm-slice` (an RP2040 PWM slice channel), `usb` (a dedicated USB
    /// pin).
    pub kind: String,
    /// As a board file writes it (`TIM3_CH2`, `PWM2_A`), or what it is
    /// (`USB D+`).
    pub name: String,
    /// The GPIO alternate function that selects it, when the table has one.
    pub af: Option<u8>,
    /// Why the firmware does not drive it as a `pwm-output`'s hardware PWM
    /// (`pwm=`) with its default build options: a timer it keeps for
    /// itself, one it does not drive for PWM, a complementary output.
    /// `null`: it does. Set for every `timer` and `timer-n` function.
    pub pwm_refused: Option<String>,
    /// Why the firmware does not drive an addressable LED line (`neopixel
    /// ... timer=`) from it. `null`: it does. Set for every `timer` and
    /// `timer-n` function.
    pub led_refused: Option<String>,
    /// A build option under which the firmware takes this timer for itself
    /// (`step-output "precise-dma"` on an STM32H7), in words.
    pub reserved_when: Option<String>,
}

/// A timer the firmware of a chip uses itself, so no `pwm=` or LED chain
/// may take it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FirmwareTimer {
    /// The timer number (`TIM2` -> 2).
    pub timer: u8,
    /// What the firmware uses it for.
    pub what: String,
    /// The build option under which it is taken; `null`: always.
    pub when: Option<String>,
}

/// One pin of a chip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipPin {
    /// The pin name (`PB5`, `GPIO12`).
    pub name: String,
    /// What the tables know it does (empty: nothing listed).
    pub functions: Vec<PinFunction>,
}

/// `setup.chip_pins`' result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipPins {
    /// The chip as asked.
    pub chip: String,
    /// Whether a firmware is built for it ([`ChipInfo`] in `info`).
    pub known: bool,
    /// Its build facts, when known.
    pub info: Option<ChipInfo>,
    /// Whether `pins` lists every pin of the chip; otherwise only the pins
    /// the tables have something on, and any name in `notation` may be
    /// written.
    pub pins_exact: bool,
    /// How a pin of this chip is written, in words.
    pub notation: String,
    /// The pins the tables know, in table order.
    pub pins: Vec<ChipPin>,
    /// Where the facts come from (document, revision, table).
    pub sources: Vec<String>,
    /// What the tables do not know for this chip (the page falls back to
    /// free text for it).
    pub unknown: Vec<String>,
    /// The timers the firmware uses itself on this chip (empty with no
    /// firmware family).
    pub firmware_timers: Vec<FirmwareTimer>,
}

/// One MCU pin of a board that loads, and who uses it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinUse {
    /// The MCU pin.
    pub pin: String,
    /// Its users as the board's conflict check names them (`X.step`,
    /// ``link `usb` dp``, `HE0`).
    pub users: Vec<String>,
    /// Header pins wired to it (`EXP1.3`).
    pub aliases: Vec<String>,
}

/// One link of a board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkSummary {
    /// Its name.
    pub name: String,
    /// `usb`, `can` or `uart`.
    pub kind: String,
}

/// What a board file that loads comes to (`setup.validate` of a
/// `board:<id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardSummary {
    /// The board id.
    pub id: String,
    /// Its `board` name.
    pub name: String,
    /// Its `mcu` chip.
    pub chip: String,
    /// The build facts of the chip (`null`: no firmware is built for it).
    pub target: Option<ChipInfo>,
    /// The cargo profile for this board's flash size (`null` with no
    /// target).
    pub profile: Option<String>,
    /// `flash-kib`.
    pub flash_kib: u32,
    /// The bootloader kind (`none`).
    pub bootloader: String,
    /// Where the application starts (0 with no bootloader).
    pub app_offset: u32,
    /// The links, the default first.
    pub links: Vec<LinkSummary>,
    /// The board hash, 16 hex digits (the one `ks-device board check`
    /// prints).
    pub hash: String,
    /// The MCU pins the board names, in pin order.
    pub pins: Vec<PinUse>,
    /// The `based-on` bases in chain order (the file's own base first),
    /// each with the file it was found in.
    #[serde(default)]
    pub bases: Vec<BaseSummary>,
}

/// A `based-on` base of a board and where it was found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaseSummary {
    /// The base's id.
    pub id: String,
    /// The file used.
    pub path: String,
    /// Whether that file is beside the file naming it (`false`: found
    /// through the board search).
    pub beside: bool,
    /// The other files of this id it hides (later in the search, or
    /// beside the naming file).
    pub shadows: Vec<String>,
}
