// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Typed model of a resolved board definition.
//!
//! Every type here serializes with serde. The board hash is computed over
//! that serialization (see [`crate::Board::hash`]), so the field order and
//! names of these types are part of the hash definition.

use serde::Serialize;
use std::fmt;

/// A well-formed MCU pin name in vendor notation (`"PA8"`).
///
/// Accepted: STM32-style `P<port><n>` names (port `A`..=`K`, `n` 0..=15),
/// Raspberry Pi RP-series `GPIO<n>` names (`n` 0..=47, no leading zero),
/// and the RP-series dedicated USB pins `USB_DP` and `USB_DM`. Whether the
/// chip actually has the pin is not checked (there is no chip database
/// yet). On a board that is the Linux host (`mcu "linux"`), `CS<n>` (`n`
/// 0..=9): chip select `n` of a spidev bus, the only pins it has.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Pin(String);

impl Pin {
    /// Parses a pin name, returning `None` if it is not well-formed.
    pub fn parse(s: &str) -> Option<Pin> {
        if s == "USB_DP" || s == "USB_DM" {
            return Some(Pin(s.to_string()));
        }
        if let Some(num) = s.strip_prefix("GPIO") {
            if num.is_empty() || num.len() > 2 || (num.len() == 2 && num.starts_with('0')) {
                return None;
            }
            let n: u8 = num.parse().ok()?;
            return (n <= 47).then(|| Pin(s.to_string()));
        }
        if let Some(n) = s.strip_prefix("CS") {
            return matches!(n.as_bytes(), [b'0'..=b'9']).then(|| Pin(s.to_string()));
        }
        let rest = s.strip_prefix('P')?;
        let mut chars = rest.chars();
        let port = chars.next()?;
        if !('A'..='K').contains(&port) {
            return None;
        }
        let num = chars.as_str();
        if num.is_empty() || num.len() > 2 || (num.len() == 2 && num.starts_with('0')) {
            return None;
        }
        let n: u8 = num.parse().ok()?;
        (n <= 15).then(|| Pin(s.to_string()))
    }

    /// Whether a chip of `family` has a pin of this name's notation: the
    /// STM32 families `P<port><n>` names, the RP2040 `GPIO0..=29` and the
    /// USB pins. (Whether the chip's package really has the pin is not
    /// checked.)
    pub fn fits(&self, family: crate::build_target::ChipFamily) -> bool {
        match family {
            crate::build_target::ChipFamily::Rp2040 => match self.0.strip_prefix("GPIO") {
                Some(n) => n.parse::<u8>().is_ok_and(|n| n <= 29),
                None => self.0 == "USB_DP" || self.0 == "USB_DM",
            },
            _ => self.0.starts_with('P'),
        }
    }

    /// The spidev chip select of a `CS<n>` name.
    pub fn chip_select(&self) -> Option<u8> {
        self.0.strip_prefix("CS")?.parse().ok()
    }

    /// The pin name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The `board` node.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoardInfo {
    /// Human-readable name.
    pub name: String,
    /// Vendor.
    pub vendor: String,
    /// Board revision as printed by the vendor.
    pub revision: String,
    /// Board is short of flash or RAM (`constrained #true`).
    pub constrained: bool,
    /// Not a real board: for the simulator only (`simulated #true`). The
    /// firmware build refuses it, the host refuses it on a real link. Left
    /// out of the serialization when false, so existing board hashes stay.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub simulated: bool,
    /// The file still holds placeholder facts (`placeholder "<what>"`):
    /// pins or clocks not yet confirmed from the vendor's schematic. The
    /// firmware build refuses it (unless a test build asks for it
    /// explicitly). Left out of the serialization when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

/// The `mcu` node.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mcu {
    /// Chip name as in the chip database (`"STM32G0B1RE"`).
    pub chip: String,
    /// External crystal frequency; `None` means the internal oscillator.
    pub hse_hz: Option<u32>,
    /// Preinstalled bootloader.
    pub bootloader: Bootloader,
    /// Total flash in KiB, bootloader included (0 on the Linux host).
    pub flash_kib: u32,
    /// SWD pins, if the board exposes them.
    pub swd: Option<Swd>,
    /// Firmware build option `tick-in-ram`: run the motion tick's code
    /// from SRAM (`None`: the firmware's default for the chip family).
    /// Not in the board hash: it changes how the image is built, not what
    /// the board is.
    #[serde(skip)]
    pub tick_in_ram: Option<bool>,
    /// The rate Katapult runs its UART at (`bootloader "katapult"
    /// baud=`), on a board with a UART link; `None`: the link's rate. Only
    /// `ks-fw flash` and `ks-device` use it, to talk to Katapult. Not in
    /// the board hash: it changes neither the image nor what the image
    /// runs on.
    #[serde(skip)]
    pub katapult_baud: Option<u32>,
}

/// The `mcu` chip name of a board that is the Linux host itself: its device
/// is a process (`kiseki-linux`), not an image.
pub const LINUX_CHIP: &str = "linux";

impl Mcu {
    /// Whether the board is the Linux host itself ([`LINUX_CHIP`]).
    pub fn is_linux(&self) -> bool {
        self.chip == LINUX_CHIP
    }

    /// Byte offset of the application image from the start of flash.
    pub fn app_offset(&self) -> u32 {
        match &self.bootloader {
            Bootloader::None => 0,
            Bootloader::Kind { offset, .. } => *offset,
        }
    }

    /// End of the writable flash window, in KiB from the start of flash:
    /// the chip's flash (user decision 2026-12-05: budgets and the window
    /// are measured against the chip's actual flash; a bootloader is
    /// assumed to be built for all of it, `docs/katapult-interface.md`
    /// "STM32H723"). The one source of the writable window: the firmware's
    /// FLASH region and size budget, the `print` plan and the flash step
    /// all use it.
    pub fn window_end_kib(&self) -> u32 {
        self.flash_kib
    }

    /// Size of the writable application window in KiB (rounded down):
    /// [`window_end_kib`](Self::window_end_kib) less the bootloader's
    /// offset.
    pub fn window_kib(&self) -> u32 {
        self.window_end_kib()
            .saturating_sub(self.app_offset() / 1024)
    }
}

/// The `bootloader` child of `mcu`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Bootloader {
    /// `bootloader "none"`.
    None,
    /// `bootloader "<kind>" offset=<bytes>`.
    Kind {
        /// Bootloader kind (`"sd-card"`, `"can"`, ...).
        kind: String,
        /// Bytes reserved for the bootloader at the start of flash.
        offset: u32,
    },
}

/// The `swd` child of `mcu`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Swd {
    /// SWDIO pin.
    pub swdio: Pin,
    /// SWCLK pin.
    pub swclk: Pin,
}

/// A `link` node: one way the board can talk to the host.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    /// Link name (`"usb"`, `"can"`, `"tft-uart"`).
    pub name: String,
    /// Physical layer.
    pub kind: LinkKind,
    /// Reference-only connector label.
    pub connector: Option<String>,
    /// Name of the jumper that fits the bus termination (declares the jumper).
    pub termination_jumper: Option<String>,
}

/// Physical layer of a [`Link`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum LinkKind {
    /// `usb dp= dm=`.
    Usb {
        /// D+ pin.
        dp: Pin,
        /// D- pin.
        dm: Pin,
    },
    /// `can "<periph>" rx= tx=`.
    Can {
        /// Peripheral instance (`"FDCAN2"`).
        periph: String,
        /// RX pin.
        rx: Pin,
        /// TX pin.
        tx: Pin,
    },
    /// `uart "<periph>" tx= rx=`.
    Uart(UartPins),
    /// `process`: the device is a process on the host (`mcu "linux"`).
    Process,
}

/// Peripheral and pins of a UART.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UartPins {
    /// Peripheral instance (`"USART4"`).
    pub periph: String,
    /// TX pin, if wired.
    pub tx: Option<Pin>,
    /// RX pin, if wired.
    pub rx: Option<Pin>,
}

/// A dedicated on-board bus (`uart-bus`, `spi-bus`, `i2c-bus`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bus {
    /// Bus name.
    pub name: String,
    /// Bus type and pins.
    pub kind: BusKind,
    /// `i2c-bus` only: `speed-khz` (100 or 400), `None` when not written
    /// (the printer config's default, 400). Set at run time by the device
    /// (user decision 2026-12-02), so outside the board hash.
    #[serde(skip)]
    pub speed_khz: Option<u16>,
    /// `i2c-bus` only: `internal-pull-ups` (the MCU's pull-ups on SCL and
    /// SDA), `None` when not written (default off). Outside the board hash
    /// like `speed_khz`.
    #[serde(skip)]
    pub internal_pull_ups: Option<bool>,
}

/// Type and pins of a [`Bus`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum BusKind {
    /// `uart-bus`.
    Uart {
        /// Peripheral and pins.
        pins: UartPins,
        /// Wiring mode.
        mode: Option<UartMode>,
        /// How the line is held between datagrams (`idle "driven"`, a
        /// `"single-wire"` bus only): the default leaves it to the USART
        /// and the pull-up; driven holds it high from the MCU and releases
        /// it only for a read's reply, on a board whose line the MCU
        /// pull-up cannot hold high. In the board hash only when driven.
        #[serde(skip_serializing_if = "LineIdle::is_pull_up")]
        idle: LineIdle,
    },
    /// `spi-bus "<n>" peripheral="<periph>" sck= miso= mosi=` (a hardware
    /// SPI) or `peripheral="none"` (plain GPIO pins, bit-banged by the
    /// firmware; only driver register buses use it).
    Spi {
        /// Peripheral instance; `None` for a bit-banged bus. Serialised as
        /// the bare name when present, so boards written before bit-banged
        /// buses existed keep their hash.
        #[serde(skip_serializing_if = "Option::is_none")]
        periph: Option<String>,
        /// SCK pin.
        sck: Pin,
        /// MISO pin.
        miso: Pin,
        /// MOSI pin.
        mosi: Pin,
    },
    /// `spi-bus "<n>" peripheral="spidev<number>"`: SPI bus `number` of the
    /// Linux host, `/dev/spidev<number>.<chip select>`.
    Spidev {
        /// The bus number.
        number: u8,
    },
    /// `i2c-bus`.
    I2c {
        /// Peripheral instance.
        periph: String,
        /// SCL pin.
        scl: Pin,
        /// SDA pin.
        sda: Pin,
    },
}

impl BusKind {
    /// The node type name (`"uart-bus"`, ...).
    pub fn node_type(&self) -> &'static str {
        match self {
            BusKind::Uart { .. } => "uart-bus",
            BusKind::Spi { .. } | BusKind::Spidev { .. } => "spi-bus",
            BusKind::I2c { .. } => "i2c-bus",
        }
    }
}

/// `mode` of a `uart-bus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum UartMode {
    /// `"single-wire"`: one pin carries both directions.
    SingleWire,
    /// `"single-wire-resistor"`: TX joins RX through a resistor.
    SingleWireResistor,
}

/// A named resource: something the printer config can refer to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Resource {
    /// Resource name (silkscreen label).
    pub name: String,
    /// What it is.
    pub kind: ResourceKind,
}

/// The kind of a [`Resource`]; one variant per resource node type.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum ResourceKind {
    /// `stepper`.
    Stepper(Stepper),
    /// `heater`.
    Heater(PowerOutput),
    /// `pwm-output`: a switched, PWM-capable output (a fan or a light in
    /// the printer config).
    PwmOutput(PowerOutput),
    /// `thermistor`.
    Thermistor(Thermistor),
    /// `input`.
    Input(Input),
    /// `output`.
    Output(DigitalOutput),
    /// `led`.
    Led(DigitalOutput),
    /// `neopixel`.
    Neopixel {
        /// Data pin.
        pin: Pin,
        /// The timer output that produces the waveform
        /// (`timer="TIM1_CH1"`); without one the firmware does not drive
        /// the pin. Absent, it is not serialized: boards without it keep
        /// their hash.
        #[serde(skip_serializing_if = "Option::is_none")]
        timer: Option<LedTimer>,
    },
    /// `eeprom`.
    Eeprom(Device),
    /// `sd-card`.
    SdCard(Device),
    /// `accelerometer`.
    Accelerometer(Device),
    /// `rtd`.
    Rtd(Device),
    /// `load-cell`.
    LoadCell(LoadCell),
    /// `header`.
    Header(Header),
}

impl ResourceKind {
    /// The node type name (`"stepper"`, ...).
    pub fn node_type(&self) -> &'static str {
        match self {
            ResourceKind::Stepper(_) => "stepper",
            ResourceKind::Heater(_) => "heater",
            ResourceKind::PwmOutput(_) => "pwm-output",
            ResourceKind::Thermistor(_) => "thermistor",
            ResourceKind::Input(_) => "input",
            ResourceKind::Output(_) => "output",
            ResourceKind::Led(_) => "led",
            ResourceKind::Neopixel { .. } => "neopixel",
            ResourceKind::Eeprom(_) => "eeprom",
            ResourceKind::SdCard(_) => "sd-card",
            ResourceKind::Accelerometer(_) => "accelerometer",
            ResourceKind::Rtd(_) => "rtd",
            ResourceKind::LoadCell(_) => "load-cell",
            ResourceKind::Header(_) => "header",
        }
    }

    /// The single MCU pin of a one-pin resource, else `None`.
    pub fn pin(&self) -> Option<&Pin> {
        match self {
            ResourceKind::Heater(p) | ResourceKind::PwmOutput(p) => Some(&p.pin),
            ResourceKind::Thermistor(t) => Some(&t.pin),
            ResourceKind::Input(i) => Some(&i.pin),
            ResourceKind::Output(o) | ResourceKind::Led(o) => Some(&o.pin),
            ResourceKind::Neopixel { pin, .. } => Some(pin),
            _ => None,
        }
    }
}

/// A stepper port.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stepper {
    /// Motor connector label.
    pub connector: String,
    /// Further connectors wired in parallel (`also-connector`).
    pub also_connectors: Vec<String>,
    /// STEP pin.
    pub step: Signal,
    /// DIR pin.
    pub dir: Signal,
    /// ENABLE pin.
    pub enable: Signal,
    /// Soldered driver or module socket.
    pub driver: Option<Driver>,
}

/// A pin with its active level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Signal {
    /// MCU pin.
    pub pin: Pin,
    /// Active low (`active-low=#true`).
    pub active_low: bool,
}

/// The `driver` child of a `stepper`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Driver {
    /// Driver kind.
    pub kind: DriverKind,
    /// UART bus and address, if the driver is on one.
    pub uart: Option<DriverUart>,
    /// Sense resistor in ohms.
    pub sense_ohm: Option<f64>,
    /// DIAG output, if routed to the MCU.
    pub diag: Option<Diag>,
    /// Dedicated single-wire UART line to this socket (`comm-pin`): one MCU
    /// pin wired to the module's PDN_UART position, no shared addressed
    /// bus. Left out of the hash when absent, so older boards keep theirs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comm_pin: Option<Pin>,
    /// UART address of a soldered TMC2209 on its dedicated line
    /// (`comm-pin "<pin>" address=`): set by the board's MS1/MS2 wiring.
    /// `None` under a socket (the module's, in the printer config). Left
    /// out of the hash when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comm_address: Option<u8>,
    /// Value in ohms of a pull-up resistor the board puts on the comm line
    /// (`comm-pin "<pin>" pull-up-ohm=`), on the MCU side of any level
    /// shifter. It decides what an idle state can do (a strong pull-up
    /// beats the MCU's pull-down, and driving the line low sinks current
    /// through it). Not in the board hash: it adds no pin, only a fact the
    /// idle-state checks read, so boards keep their hashes.
    #[serde(skip)]
    pub comm_pull_up_ohm: Option<u32>,
    /// How the comm line is held between transfers (`comm-pin "<pin>"
    /// idle=`): the MCU pull-up (the default), or driven high by the MCU
    /// and released only for a reply, on a board whose lines the MCU
    /// pull-up cannot hold high (a pull-down on the line).
    /// In the board hash only when driven, so other boards keep theirs.
    #[serde(skip_serializing_if = "LineIdle::is_pull_up")]
    pub comm_idle: LineIdle,
    /// SPI bus (`spi-bus "<bus>" cs=`): a soldered SPI driver's bus and
    /// chip select, or a socket's SPI bus for SPI modules (no `cs=`: the
    /// socket's `comm-pin` is the module's chip select). Left out of the
    /// hash when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spi: Option<DriverSpi>,
}

/// `spi-bus "<bus>" cs=` under a driver.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DriverSpi {
    /// Name of a `spi-bus`.
    pub bus: String,
    /// Chip select (soldered driver); `None` under a socket (its
    /// `comm-pin`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cs: Option<Pin>,
}

/// How a driver's line is held between transfers (`comm-pin "<pin>"
/// idle=` on a driver's own line, `idle` on a single-wire `uart-bus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum LineIdle {
    /// `idle="pull-up"` (the default): an input with the MCU pull-up.
    #[default]
    PullUp,
    /// `idle="driven"`: driven high (push-pull) by the MCU, released only
    /// for the reply window of a read. For a board whose lines the MCU
    /// pull-up cannot hold high (a pull-down on the line).
    Driven,
}

impl LineIdle {
    /// The default (left out of the board hash).
    pub fn is_pull_up(&self) -> bool {
        *self == LineIdle::PullUp
    }
}

/// Driver chip or socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DriverKind {
    /// Soldered TMC2209.
    Tmc2209,
    /// Soldered TMC5160 on a `spi-bus` with its own chip select.
    Tmc5160,
    /// A driver module slot; the printer config names the module.
    Socket,
}

/// `uart-bus "<bus>" address=` under a driver.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DriverUart {
    /// Name of a `uart-bus`.
    pub bus: String,
    /// Driver address on that bus.
    pub address: u8,
}

/// `diag "<pin>" jumper=` under a driver.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diag {
    /// MCU pin.
    pub pin: Pin,
    /// Name of the `jumper` node on the DIAG path, if any.
    pub jumper: Option<String>,
}

/// `heater` / `pwm-output`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PowerOutput {
    /// Gate pin.
    pub pin: Pin,
    /// Connector label.
    pub connector: Option<String>,
    /// Active low.
    pub active_low: bool,
    /// Hardware PWM (`pwm="TIMx_CHy"`, `pwm-output`s only); `None`: software PWM.
    /// Left out of the hash input when absent, so boards without it keep
    /// their hash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pwm: Option<HwPwm>,
}

/// The timer output of a `neopixel` data line (`timer="TIM1_CH2N"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LedTimer {
    /// Timer number (`TIM1` -> 1).
    pub timer: u8,
    /// Channel 1..=4.
    pub channel: u8,
    /// The complementary output (`CHyN`).
    pub n: bool,
}

/// A `pwm-output`'s hardware PWM channel: an STM32 timer channel
/// (`pwm="TIM15_CH2" pwm-hz=100`) or an RP2040 PWM slice channel
/// (`pwm="PWM2_A"`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HwPwm {
    /// Timer number (`TIM15` -> 15); the slice (0..=7) of an RP2040 slice
    /// channel.
    pub timer: u8,
    /// Channel 1..=4; of an RP2040 slice 1 for A, 2 for B.
    pub channel: u8,
    /// PWM frequency in Hz (`pwm-hz=`, default [`HwPwm::DEFAULT_HZ`]).
    pub hz: u32,
    /// An RP2040 PWM slice channel (`PWM<slice>_<A|B>`), not a timer
    /// channel. Not serialised when `false`, so the boards with timer
    /// channels keep their hash.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub slice: bool,
}

impl HwPwm {
    /// The channel as the board file writes it: `"TIM15_CH2"` or
    /// `"PWM2_A"`.
    pub fn name(&self) -> String {
        if self.slice {
            format!(
                "PWM{}_{}",
                self.timer,
                if self.channel == 1 { 'A' } else { 'B' }
            )
        } else {
            format!("TIM{}_CH{}", self.timer, self.channel)
        }
    }

    /// What one frequency is shared by: `"TIM15"` or `"PWM slice 2"`.
    pub fn unit(&self) -> String {
        if self.slice {
            format!("PWM slice {}", self.timer)
        } else {
            format!("TIM{}", self.timer)
        }
    }

    /// Default `pwm-hz`: the software PWM's 100 Hz, so moving an output
    /// to a timer changes its resolution, not its frequency.
    pub const DEFAULT_HZ: u32 = 100;
    /// Accepted `pwm-hz` range.
    pub const HZ_RANGE: core::ops::RangeInclusive<u32> = 10..=50_000;
}

/// `thermistor`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Thermistor {
    /// ADC pin.
    pub pin: Pin,
    /// Pull-up resistor in ohms.
    pub pullup_ohm: u32,
    /// Resistance in series with the sensor, inside the divider (between
    /// the ADC node and the sensor), in ohms; 0 if none. A resistor between
    /// the divider node and the ADC pin carries no DC current and is not
    /// this. Not serialised when 0 (board hashes of files without it stay
    /// unchanged).
    #[serde(skip_serializing_if = "is_zero")]
    pub series_ohm: u32,
    /// Jumpers that change the pull-up (each child declares its jumper).
    pub jumpers: Vec<PullupJumper>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// `jumper "<name>" pullup-ohm=` under a thermistor.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PullupJumper {
    /// Jumper name.
    pub name: String,
    /// Effective pull-up with the jumper fitted.
    pub pullup_ohm: u32,
}

/// `input`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Input {
    /// MCU pin.
    pub pin: Pin,
    /// Pull resistor fitted on the board (`external-pull=`): a fact.
    pub external_pull: Pull,
    /// Default MCU pull (`pull=`, default none): configuration, which the
    /// printer config can override per use.
    pub pull: Pull,
    /// Input filter on the board.
    pub filter: Option<Filter>,
    /// Connector label.
    pub connector: Option<String>,
}

/// A `load-cell`: a load-cell ADC on two GPIOs (`docs/load-cell.md`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LoadCell {
    /// The ADC (`chip=`).
    pub chip: LoadCellChip,
    /// Clock and power-down output (HX711 PD_SCK, `sck=`).
    pub sck: Pin,
    /// Data input (`dout=`).
    pub dout: Pin,
    /// MCU pull on the data input (`dout-pull=`, default none).
    pub dout_pull: Pull,
    /// Conversions per second the board fixes (the HX711's RATE pin:
    /// `rate-sps=` 10 or 80).
    pub rate_sps: u16,
}

/// The ADC of a [`LoadCell`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum LoadCellChip {
    /// `"hx711"`: Avia Semiconductor HX711.
    Hx711,
}

/// A pull direction: `"none"`, `"up"`, `"down"`. Used both for the pull
/// resistor fitted on the board (`external-pull=`) and for the MCU pull
/// (`pull=`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Pull {
    /// `"none"`.
    #[default]
    None,
    /// `"up"`.
    Up,
    /// `"down"`.
    Down,
}

impl Pull {
    /// The spelling in board and printer files.
    pub fn as_str(self) -> &'static str {
        match self {
            Pull::None => "none",
            Pull::Up => "up",
            Pull::Down => "down",
        }
    }

    /// Parses `"none"`, `"up"` or `"down"`.
    pub fn parse(s: &str) -> Option<Pull> {
        match s {
            "none" => Some(Pull::None),
            "up" => Some(Pull::Up),
            "down" => Some(Pull::Down),
            _ => None,
        }
    }

    /// An MCU pull that works against an external pull (up against down).
    pub fn fights(self, external: Pull) -> bool {
        matches!(
            (self, external),
            (Pull::Up, Pull::Down) | (Pull::Down, Pull::Up)
        )
    }
}

/// `filter=` of an `input`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Filter {
    /// `"rc"`: RC low-pass on the board.
    Rc,
}

/// `output` / `led`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DigitalOutput {
    /// MCU pin.
    pub pin: Pin,
    /// Active low.
    pub active_low: bool,
    /// `led` only: `normal="steady"`, the status LED stays on in normal
    /// operation instead of the slow blink.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub steady: bool,
}

/// An on-board bus device (`eeprom`, `sd-card`, `accelerometer`, `rtd`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Device {
    /// Device chip (`"at24c32"`); optional for `sd-card`.
    pub kind: Option<String>,
    /// Bus it sits on.
    pub bus: DeviceBus,
    /// Connector label.
    pub connector: Option<String>,
    /// Card-detect input resource (`sd-card` only).
    pub detect: Option<String>,
    /// Reference resistor in ohms (`rtd` only).
    pub reference_ohm: Option<u32>,
}

/// Bus attachment of a [`Device`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum DeviceBus {
    /// `spi-bus="<bus>" cs="<pin>"`.
    Spi {
        /// Name of an `spi-bus`.
        bus: String,
        /// Chip-select pin.
        cs: Pin,
    },
    /// `i2c-bus="<bus>" address=<n>`.
    I2c {
        /// Name of an `i2c-bus`.
        bus: String,
        /// 7-bit address.
        address: u8,
    },
}

/// `header`: a generic connector.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Header {
    /// Silkscreen label, if it differs from the name.
    pub label: Option<String>,
    /// Pins in file order.
    pub pins: Vec<HeaderPin>,
}

/// `pin <n> ...` under a header.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HeaderPin {
    /// Pin number on the connector.
    pub number: u32,
    /// What the pin carries.
    pub kind: HeaderPinKind,
}

/// What a [`HeaderPin`] carries.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum HeaderPinKind {
    /// An MCU signal, with an optional silkscreen label.
    Signal {
        /// MCU pin.
        pin: Pin,
        /// Label.
        label: Option<String>,
        /// Pull resistor fitted on the board (`external-pull=`, default none).
        external_pull: Pull,
        /// Default MCU pull when used as an input (`pull=`, default none).
        pull: Pull,
    },
    /// A supply rail (`power="5V"`).
    Power(String),
    /// Ground.
    Gnd,
    /// MCU reset.
    Reset,
}

/// `jumper` (user-selectable) or `shared` (fixed wiring) node: two
/// references whose pins are joined on the board.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Join {
    /// Node name.
    pub name: String,
    /// One end (a resource reference).
    pub connects: String,
    /// The other end (a resource reference).
    pub to: String,
}

/// `eddy-probe "<name>" bus="<i2c-bus>" { ... }`: an eddy-current probe
/// fitted to the board.
///
/// A board object, not a printer object: a printer config names it with
/// `eddy-probe "<n>" from="<device>:<name>"`. This crate checks the node
/// line, the bus and the child NAMES (each once, only
/// [`BOARD_EDDY_PROBE_CHILDREN`]); the values are read by the printer
/// config's one eddy-probe parser (`kiseki-config`).
#[derive(Clone, Debug, Serialize)]
pub struct BoardEddyProbe {
    /// Probe name.
    pub name: String,
    /// The `i2c-bus` the chip is on.
    pub bus: String,
    /// The children in a canonical text form (name, then each entry's
    /// value as KDL prints it), for the board hash.
    pub children: Vec<String>,
    /// The node as written, with the file it came from, for the parser.
    #[serde(skip)]
    pub source: BoardNodeSource,
}

/// A board node as written: the board's files and the node, merged from
/// them (spans are offsets in `map`, so each value still names the file
/// and line it was written at: `kiseki_kdl::Ctx::with_map`).
#[derive(Clone, Debug)]
pub struct BoardNodeSource {
    /// The files of the board (the file and its bases).
    pub map: kiseki_kdl::SourceMap,
    /// The node.
    pub node: kdl::KdlNode,
}

/// The children a board `eddy-probe` node may have (user decision
/// 2026-12-02): facts of the board. Every other child is a printer setting.
pub const BOARD_EDDY_PROBE_CHILDREN: &[&str] = &["chip", "reference-clock"];
